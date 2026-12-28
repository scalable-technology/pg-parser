# pg-parser

A pure-Rust PostgreSQL 17 SQL lexer, statement splitter, SQL parser, PL/pgSQL
parser and deparser. For each construct it supports, it returns the same
tokens, statements and parse trees as `libpg_query` 17-6.1.0 (PostgreSQL 17.4,
through the `pg_query` 6.1.1 crate), and a differential oracle checks that on
every change. Grammar it does not build yet, mostly long-tail DDL, returns
`Error::Unsupported` and never a tree.

- No C, no `build.rs`, no `bindgen`. The crate is `#![forbid(unsafe_code)]`.
- Builds for `wasm32-unknown-unknown`, with and without default features.
- Small dependency tree: `thiserror` and, with the default `serde` feature,
  `serde`. CI pins the full list of crate names (10, counting `pg-parser`
  itself) in [`ci/pg-parser-deps.txt`](ci/pg-parser-deps.txt).
- Minimum Rust: 1.83.

## Why

Every faithful PostgreSQL parser for Rust today wraps `libpg_query`, about
200,000 lines of C extracted from PostgreSQL. That brings a C toolchain and
`libclang` to every build, makes `wasm32-unknown-unknown` and static or
cross-compiled targets hard, and runs C on untrusted SQL. `pg-parser` matches
the patched `libpg_query` reference on supported constructs and drops the C.

## Usage

```toml
[dependencies]
pg-parser = "0.1"
```

The API follows the `pg_query` crate's names and types, so most code moves over
by changing the crate name.

```rust
use pg_parser::protobuf::node::Node as NodeKind;
use pg_parser::{
    deparse, parse, parse_plpgsql, parse_plpgsql_json, scan, split_with_parser,
    split_with_scanner, Error,
};

fn main() -> Result<(), Error> {
    // Lex with PostgreSQL 17 rules. The tokens match pg_query::scan, comments included.
    let scanned = scan("SELECT $tag$hello;world$tag$::text -- note")?;
    assert_eq!(scanned.tokens.len(), 5);

    // Split a script into statements. split_with_parser checks the grammar.
    let stmts = split_with_parser("SELECT 1; SELECT 'a;b'; /* /* ; */ */ SELECT 2;")?;
    assert_eq!(stmts.len(), 3);

    // split_with_scanner matches pg_query exactly, quirks included: it drops a
    // statement with no keyword. Never use it to decide whether SQL is valid.
    assert_eq!(split_with_scanner("SELECT 1; SELECT 2;")?.len(), 2);

    // Parse into the pg_query.proto tree: equal to pg_query::parse(sql)?.protobuf.
    let parsed = parse("SELECT id, body->>'tag' FROM notes WHERE active")?;
    for raw in &parsed.protobuf.stmts {
        if let Some(NodeKind::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) {
            assert_eq!(select.target_list.len(), 2);
        }
    }

    // Deparse a SELECT back to SQL. The text parses to the same tree.
    let sql = parsed.deparse()?;
    assert_eq!(sql, deparse(&parsed.protobuf)?);

    // PL/pgSQL: the functions as Rust values, or pg_query's JSON.
    let body = "CREATE FUNCTION double_it(x int) RETURNS int AS $$ BEGIN RETURN x * 2; END $$ LANGUAGE plpgsql";
    assert_eq!(parse_plpgsql(body)?.len(), 1);
    assert!(parse_plpgsql_json(body)?.starts_with('['));

    // Invalid SQL is an error, never a partial tree.
    assert!(matches!(parse("SELECT 1 1"), Err(Error::Syntax { .. })));
    Ok(())
}
```

### Errors

Every error is a rejection. Never run or trust input that returned one.

| Error | Meaning |
| --- | --- |
| `Error::Syntax`, `Error::Unterminated`, `Error::PlPgSql` | PostgreSQL 17 rejects the input. |
| `Error::RecursionLimit` | The input nests deeper than `ParserOptions::max_depth` (default 256). |
| `Error::Unsupported` | The grammar for this statement is not built yet. It says nothing about validity. |

To set the depth limit, call `pg_parser::parser::parse_with_options` with
`ParserOptions { max_depth }`. See [SECURITY.md](SECURITY.md) for untrusted
input.

## Status (v0.1.0)

Measured on this repository's `main` with the oracle, `pg-parser-oracle check`:

| Corpus | Mode | Result |
| --- | --- | --- |
| PostgreSQL 17.4 regress suite (222 UTF-8 files, psql commands stripped) | `parse` | 25,194 of 25,392 units equal, 198 `Unsupported`, 0 mismatch, 0 fail-open |
| | `scan`, `split` | 222/222 files equal |
| | `plpgsql` | 172/222 files equal; 48 first differ at an `Unsupported` rejection; in 2, `libpg_query` aborts, so there is no reference |
| In-repo corpus (`corpus/`) | `parse` | 6,051 of 6,054 units equal, 3 at the depth limit, 0 mismatch, 0 fail-open |

"Fail-open" means the reference rejects input that pg-parser accepts. A
mismatch is a different tree. Both are security bugs here, and the oracle
counts both. A `parse` unit is one statement of
`pg_query::split_with_parser`. If the oracle rejects a whole file (65 regress
files hold a deliberate syntax error or a psql variable), that file is one
unit. The 2 aborts are `CREATE FUNCTION` and `CREATE PROCEDURE` with no `AS`
clause, where `pg_query::parse_plpgsql` fails an assertion (O1 in the baseline;
pg-parser returns an error). [docs/PG17_REGRESS_BASELINE.md](docs/PG17_REGRESS_BASELINE.md)
has the method, the psql filter and the statement-level tables.

What v0.1.0 does not do yet:

- **Long-tail DDL** (for example `SECURITY LABEL`, user mappings) returns
  `Error::Unsupported`. It fails closed: it never returns a tree.
- **`deparse`** renders `SELECT` (with CTEs, joins, set operations and
  windows), expressions and type names. `INSERT`, `UPDATE`, `DELETE`, `MERGE`
  and DDL return `Error::Unsupported`. The oracle reparses the output with
  `libpg_query` and compares the tree to the original. Before it compares, it
  removes the four source-position fields (`location`, `stmt_location`,
  `stmt_len` and `name_location`) from both trees. The text can differ from
  `pg_query::deparse`.
- **pg_query helpers** such as `normalize`, `fingerprint` and the table and
  function lists are not built.

## Benchmarks

On an Apple M5, `pg-parser` reached **308,287 statements/s** versus
**57,299 statements/s** for `pg_query` 6.1.1 (**5.38×** as fast) on PostgreSQL
17.4 regress statements with identical parse trees. It scanned at **128.13 MB/s**
versus **30.31 MB/s**. The C parser-based splitter was **2.53×** as fast as Rust.

The **5.4×–5.8×** `parse` speedup compares `pg_parser::parse` against the full public `pg_query` Rust API, including the `CString` copy, C FFI call, protobuf encode/decode, and eager `ParseResult` analysis.

```sh
cargo run --release -p pg-parser-oracle -- bench --iterations 20 corpus/
```

See the [full results and reproduction steps](docs/BENCHMARKS.md) for both
corpora, latency, and linked Wasm module sizes.

## Verification

`crates/pg-parser-oracle` links the real `libpg_query` and compares the two
parsers on every corpus. It is dev-only (`publish = false`) and never a
dependency of `pg-parser`. A differential fuzzer (`pg-parser-oracle fuzz`,
and `cargo-fuzz` targets in [`fuzz/`](fuzz/README.md)) mutates the corpus and
builds deep, broken and multi-byte inputs, and fails on any panic, mismatch or
fail-open. Each recursive path is tested to stop at `max_depth` on a 256 KiB
stack.

See [CONTRIBUTING.md](CONTRIBUTING.md) to run it, and
[docs/ORACLE_WORKFLOW.md](docs/ORACLE_WORKFLOW.md) for the workflow.

## Roadmap

| Milestone | Scope | State |
| --- | --- | --- |
| M1 | Lexer (`scan`), keyword table, `split_with_scanner` | Done |
| M2 | Generated `pg_query.proto` tree, identifiers, type names, operators, special expressions | Done |
| M3 | `SELECT`, CTEs, joins, set operations, windows, `INSERT`/`UPDATE`/`DELETE`/`MERGE` | Built; corpus gates open |
| M4 | DDL and utility statements | In progress; the long tail is `Unsupported` |
| M5 | PL/pgSQL parser (`parse_plpgsql`) | Done |
| M6 | Deparser for every statement, `normalize`, `fingerprint`, pg_query helpers | `SELECT` and expressions done |
| M7 | Full regress and real-world parity, fuzzing, crates.io release | In progress |

## Repository layout

```
crates/pg-parser/          the published crate
crates/pg-parser-oracle/   differential oracle against libpg_query (dev-only)
crates/pg-parser-codegen/  generates the tree types, keywords and walkers from pg_query.proto
corpus/                    in-repo SQL and PL/pgSQL corpus and baselines
fuzz/                      cargo-fuzz targets (its own workspace)
third_party/               PostgreSQL and libpg_query sources the port follows
docs/                      architecture, oracle workflow, regress baseline
```

## License

[MIT](LICENSE) © 2026 Scalable Technology, Inc.

Parts are ports of PostgreSQL and libpg_query. Their notices are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
