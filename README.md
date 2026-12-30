# pg-parser

A **100% pure Rust** PostgreSQL 17.4 SQL and PL/pgSQL parser, scanner,
statement splitter, and deparser. It uses `#![forbid(unsafe_code)]` and has
zero C dependencies.

- Minimum supported Rust version (MSRV) is **1.83** for the library.
- The [dependency allowlist](ci/pg-parser-deps.txt) has exactly **10 crates**
  with all features, including `pg-parser` itself.
- Builds natively for `wasm32-unknown-unknown` with or without default features.

## Usage

```toml
[dependencies]
pg-parser = "0.2"
```

The default build enables three Cargo features.

- `serde` enables serialization and deserialization for SQL trees and tokens.
- `deparse` enables SQL rendering functions and methods.
- `plpgsql` enables the PL/pgSQL routine parser and its JSON output.

Set `default-features = false` for SQL parsing, scanning, splitting, tree
inspection, and compatibility helpers. Add back features as needed.
For example, this enables SQL rendering on its own.

```toml
[dependencies]
pg-parser = { version = "0.2", default-features = false, features = ["deparse"] }
```

The following example uses the `deparse` feature.

```rust
use pg_parser::{normalize, parse, split_with_parser};

fn main() -> pg_parser::Result<()> {
    let sql = "SELECT lower(title) FROM public.notes WHERE id = 42";
    let parsed = parse(sql)?;
    assert_eq!(parsed.tables(), ["public.notes"]);
    assert_eq!(parsed.functions(), ["lower"]);
    assert_eq!(
        normalize(sql)?,
        "SELECT lower(title) FROM public.notes WHERE id = $1",
    );

    let rendered = parsed.deparse()?;
    assert_eq!(parse(&rendered)?.tables(), parsed.tables());
    assert_eq!(split_with_parser("SELECT 1; SELECT 'a;b';")?.len(), 2);
    Ok(())
}
```

## Public API

| API | Returns |
| --- | --- |
| `parse` | A `ParseResult` with the raw `pg_query.proto` tree in `protobuf`. Supports PostgreSQL 17.4 SQL, including DDL and utility statements. |
| `scan` | PostgreSQL tokens with byte offsets and keyword categories, including comments. |
| `split_with_parser`, `split_with_scanner` | Statement slices from the input. Only the parser-based splitter checks SQL syntax. |
| `parse_plpgsql`, `parse_plpgsql_json` *(feature `plpgsql`)* | Routine values for functions, procedures, and anonymous blocks, or the libpg_query JSON array as text. |
| `deparse`, `ParseResult::deparse` *(feature `deparse`)* | SQL for PostgreSQL 17.4 `SELECT`, DML (`INSERT`, `UPDATE`, `DELETE`, `MERGE`), DDL, and utility statements (112 statement kinds). |
| `protobuf::Node::deparse`, `NodeEnum::deparse` *(feature `deparse`)* | SQL for supported statement nodes, expressions, and `TypeName` nodes. |
| `normalize`, `fingerprint` | SQL with literals replaced by parameters, or a `pg_query`-compatible fingerprint. |
| `ParseResult::{tables, select_tables, dml_tables, ddl_tables, cte_names}` | Table and CTE names reported by the reference walk. |
| `ParseResult::{functions, call_functions, ddl_functions, nodes}` | Function names reported by the reference walk, or nodes from the raw tree. |

The reference is `pg_query` 6.1.1, which wraps `libpg_query` 17-6.1.0.
Tree inspection runs on demand. See the [API documentation](https://docs.rs/pg-parser)
for the crate-root entry points, raw tree types, and advanced options such as
`parser::parse_with_options`.

Treat every parse error as a rejection. Unsupported syntax or malformed raw
AST shapes fail closed with `Error::Unsupported`, regardless of whether
PostgreSQL accepts the input. See the [security policy](SECURITY.md) for
guidance on untrusted input.

## PostgreSQL 17.4 parity and benchmarks

`parse` matches the reference trees, including source positions, for
**100% of oracle-accepted statements in PostgreSQL 17.4's regression suite**
(44,209 / 44,209 statements across 222 UTF-8 files after stripping psql
commands). `deparse` round-trips **100% of PostgreSQL 17.4's regression
suite** across SELECT, DML, DDL, and utility statements (22,807 SELECT/DML +
10,463 table/schema DDL + 10,935 routine/security/utility statements, 0
failures).

On an Apple M5, `parse` reached **846,963 statements/s** (74.27 MB/s) versus
**149,150 statements/s** (13.08 MB/s) for `pg_query` 6.1.1 on PostgreSQL 17.4
regress (**5.68×**). Scanning reached **302.93 MB/s** versus **61.05 MB/s**
(**4.96×**), and SELECT/DML deparsing reached **99.80 MB/s** versus
**17.04 MB/s** (**5.86×**). C's AST-free `split_with_parser` was **1.80×** as
fast as Rust's streaming `split_with_parser` (148.54 vs 82.36 MB/s).

See the [full benchmark results](docs/BENCHMARKS.md) for workload counts,
latency, throughput, and the Wasm build settings.

## Verification

The separate `pg-parser-oracle` crate links `libpg_query` to compare results
on the same inputs. It is used for development and CI. The published crate
has no dependency on it. The oracle and [fuzz targets](fuzz/README.md) check
for panics, mismatches, and input that pg-parser accepts and the reference
rejects.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development commands and the
[oracle workflow](docs/ORACLE_WORKFLOW.md) for differential checks.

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

Parts are ports of PostgreSQL and libpg_query. See the
[third-party notices](THIRD_PARTY_NOTICES.md).
