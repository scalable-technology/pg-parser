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
pg-parser = "0.1"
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
pg-parser = { version = "0.1", default-features = false, features = ["deparse"] }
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

## v0.1.0 API

| API | Returns |
| --- | --- |
| `parse` | A `ParseResult` with the raw `pg_query.proto` tree in `protobuf`. Supports PostgreSQL 17.4 SQL, including DDL and utility statements. |
| `scan` | PostgreSQL tokens with byte offsets and keyword categories, including comments. |
| `split_with_parser`, `split_with_scanner` | Statement slices from the input. Only the parser-based splitter checks SQL syntax. |
| `parse_plpgsql`, `parse_plpgsql_json` | Routine values for functions, procedures, and anonymous blocks, or the libpg_query JSON array as text. |
| `deparse`, `ParseResult::deparse` | SQL for `SELECT` with common table expressions (CTEs), joins, set operations, and windows, plus `INSERT`, `UPDATE`, `DELETE`, and `MERGE`. |
| `protobuf::Node::deparse`, `NodeEnum::deparse` | SQL for supported statement nodes, expressions, and `TypeName` nodes. |
| `normalize`, `fingerprint` | SQL with literals replaced by parameters, or a `pg_query`-compatible fingerprint. |
| `ParseResult::{tables, select_tables, dml_tables, ddl_tables, cte_names}` | Table and CTE names reported by the reference walk. |
| `ParseResult::{functions, call_functions, ddl_functions, nodes}` | Function names reported by the reference walk, or nodes from the raw tree. |

The reference is `pg_query` 6.1.1, which wraps `libpg_query` 17-6.1.0.
Tree inspection runs on demand. See the [API documentation](https://docs.rs/pg-parser)
for the crate-root entry points, raw tree types, and advanced options such as
`parser::parse_with_options`.

Treat every parse error as a rejection. Unsupported syntax fails closed with
`Error::Unsupported`, regardless of whether PostgreSQL accepts the input.
Deparsing DDL and utility statements also returns `Error::Unsupported`.
DDL and utility deparsing are planned for v0.2.0. See the
[security policy](SECURITY.md) for guidance on untrusted input.

## PostgreSQL 17.4 parity and benchmarks

`parse` matches the reference trees, including source positions, for
**100% of oracle-accepted statements in PostgreSQL 17.4's regression suite**.
The regression check covers 222 UTF-8 SQL files after stripping psql commands.

On an Apple M5, the public `parse` API reached **308,287 statements/s** versus
**57,299 statements/s** for `pg_query` 6.1.1 on regress statements with identical
parse trees (**5.38×**). The in-repo parse workload measured **5.83×**. On the
regress workload, scanning reached **128.13 MB/s** versus **30.31 MB/s**. The
C parser-based splitter was **2.53×** as fast as the Rust parser-based splitter.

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
