# Changelog

All notable changes to `pg-parser` are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0]

First release of the pure Rust PostgreSQL 17.4 SQL and PL/pgSQL parser.
The SQL parser matches the trees from libpg_query 17-6.1.0 (`pg_query` 6.1.1)
for 100% of oracle-accepted statements in PostgreSQL 17.4's regression suite.

### Added

- `parse` and `parser::parse_with_options` return the raw `pg_query.proto`
  tree for PostgreSQL 17.4 SQL, including DDL and utility statements.
  Unsupported syntax fails closed with `Error::Unsupported`.
- `scan` returns the PostgreSQL token stream, including comments.
  `split_with_parser` and `split_with_scanner` return statement slices.
- `parse_plpgsql` and `parse_plpgsql_json` parse functions, procedures,
  and anonymous blocks as Rust values or libpg_query-compatible JSON text.
- `deparse` and its methods render `SELECT`, CTEs, `INSERT`, `UPDATE`,
  `DELETE`, `MERGE`, expressions, and type names. DDL and utility
  deparsing return `Error::Unsupported` and are planned for v0.2.0.
- `normalize` and `fingerprint` follow `pg_query` 6.1.1. `ParseResult` provides
  on-demand inspection with `tables`, `select_tables`, `dml_tables`,
  `ddl_tables`, `cte_names`, `functions`, `call_functions`, `ddl_functions`,
  and `nodes`.
- Generated raw tree types and walkers include `NodeEnum`, `NodeRef`,
  `NodeMut`, and `push_children`.
- `ParserOptions::max_depth` bounds SQL nesting. Exceeding the limit
  (256 by default) returns `Error::RecursionLimit`.
- The library builds on Rust 1.83 and targets `wasm32-unknown-unknown`
  with or without the default `serde` feature. It forbids unsafe code and
  has zero C dependencies. The full dependency tree contains 10 crates,
  including `pg-parser`.
- A separate differential oracle and fuzz targets compare results with
  libpg_query.

[Unreleased]: https://github.com/scalable-technology/pg-parser/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/scalable-technology/pg-parser/releases/tag/v0.1.0
