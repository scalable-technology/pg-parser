# Changelog

All notable changes to `pg-parser` are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0]

The first release: a pure-Rust PostgreSQL 17 parser that returns what
libpg_query 17-6.1.0 (`pg_query` 6.1.1, PostgreSQL 17.4) returns.

### Added

- `scan`: the PostgreSQL 17 lexer, with the `pg_query` token stream, comments
  included.
- `split_with_scanner` and `split_with_parser`: statement splitting, equal to
  `pg_query`'s.
- `parse` and `parser::parse_with_options`: the SQL parser. It returns the
  `pg_query.proto` tree (`pg_parser::protobuf`) for `SELECT`, CTEs, joins, set
  operations, windows, `XMLTABLE`, `JSON_TABLE`, `INSERT`, `UPDATE`,
  `DELETE`, `MERGE`, and most DDL and utility statements. Statements not built
  yet return `Error::Unsupported`.
- `parse_plpgsql` and `parse_plpgsql_json`: the PL/pgSQL parser, with
  `pg_query`'s JSON output.
- `deparse`, `ParseResult::deparse` and `Node::deparse`: render `SELECT`
  statements, expressions and type names back to SQL.
- Generated tree types and walkers (`NodeEnum`, `NodeRef`, `NodeMut`,
  `push_children`) with `pg_query`'s names.
- `ParserOptions::max_depth` (default 256): a bound on nesting, so deep input
  is `Error::RecursionLimit`, never a stack overflow.
- Builds for `wasm32-unknown-unknown`. `#![forbid(unsafe_code)]`, no C.
- Optional `serde` feature (on by default).
- A differential oracle (`pg-parser-oracle`, not published) and a differential
  fuzzer that compare pg-parser with libpg_query.

[Unreleased]: https://github.com/tyrauber/pg-parser/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/tyrauber/pg-parser/releases/tag/v0.1.0
