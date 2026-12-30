# Changelog

All notable changes to `pg-parser` are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-30

Full PostgreSQL 17.4 DDL & utility deparser, optional `deparse` and `plpgsql`
Cargo features, and streaming `split_with_parser` + lexer speedups.

### Added

- **Full PostgreSQL 17.4 DDL and utility deparser** (`107` new statement kinds;
  `112` total including `SELECT`/`INSERT`/`UPDATE`/`DELETE`/`MERGE`):
  - Tables, foreign tables, `ALTER TABLE`, `ALTER TABLE ... ALL IN TABLESPACE`,
    indexes, views, materialized views (`CREATE TABLE AS` / `REFRESH`),
    schemas (including inline elements), sequences, composite/enum/range/base
    types, domains, collations, text search parsers/dictionaries/templates/configs,
    extensions, tablespaces, access methods, conversions, and generic
    `DROP`/`RENAME`/`OWNER TO`/`SET SCHEMA`/`DEPENDS ON EXTENSION`.
  - Functions & procedures (including PG14+ `RETURN` and `BEGIN ATOMIC ... END`
    SQL bodies), triggers, event triggers, rules, casts, transforms, languages,
    operators, operator classes/families, aggregates, RLS policies,
    `GRANT`/`REVOKE` (objects, roles, default privileges), roles, `REASSIGN`/`DROP
    OWNED`, security labels, transactions, `SET`/`RESET`/`SHOW`/`DISCARD`/`ALTER
    SYSTEM`, `EXPLAIN`, `COPY`, `DO`, `CALL`, `COMMENT`, `TRUNCATE`, `LOCK`,
    `VACUUM`/`ANALYZE`, `REINDEX`, `CLUSTER`, cursors (`DECLARE`/`FETCH`/`MOVE`/
    `CLOSE`), prepared statements (`PREPARE`/`EXECUTE`/`DEALLOCATE`),
    `LISTEN`/`UNLISTEN`/`NOTIFY`, `LOAD`, `CHECKPOINT`, databases, FDW/servers/
    user mappings/`IMPORT FOREIGN SCHEMA`, publications, subscriptions, and
    extended statistics.
  - All new DDL/utility renderers queue child nodes on the existing iterative
    heap worklist (`MAX_DEPTH = 1024`), staying 256 KiB debug-stack safe and
    failing closed with `Error::Unsupported` on malformed raw ASTs.
  - Verified against PostgreSQL 17.4's regression suite with **0 failures**
    across SELECT/DML (22,807/22,807), table/schema DDL (10,463/10,463), and
    routine/security/utility DDL (10,935/10,935), plus 157/157 whole valid
    regress files.
- **Optional default-enabled Cargo features** `deparse` and `plpgsql` alongside
  `serde` (`default = ["serde", "deparse", "plpgsql"]`). Default builds remain
  100% backwards-compatible; callers using `default-features = false` get
  parse, scan, split, tree inspection, `normalize`, and `fingerprint` without
  compiling the deparser or PL/pgSQL parser.

### Changed

- **Streaming `split_with_parser` & lexer optimizations:**
  - `split_with_parser` now drops each statement AST immediately after
    recording its span (O(single statement) peak memory), increasing PG17.4
    regress throughput from 57.89 MB/s to **82.36 MB/s** (+42%, reducing C's
    lead from 2.53× to 1.80×).
  - Replaced binary search in the lexer with a compile-time keyword hash table,
    added an ASCII identifier byte table, bounded upfront token capacity at
    1024 tokens (preventing Wasm OOM on large whitespace-padded inputs), and
    compacted comments in place without allocating a second token `Vec` —
    lifting `scan` to **302.93 MB/s (4.96× C)** and `parse` to **74.27 MB/s
    (5.68× C)**.
- Extended CI (`pure-rust`, `msrv`, `wasm32`) to check all feature combinations
  and extended differential deparse fuzzing (`pg-parser-oracle fuzz`) to cover
  all SQL statement kinds.

### Fixed

- Grouped `SetToDefault` (`DEFAULT`) centrally in `Render::expr`, fixing
  sub-expression `b_expr` positions such as `POSITION((DEFAULT) IN x)`,
  `(DEFAULT) + 1`, and column/domain `DEFAULT (DEFAULT)`.

## [0.1.1] - 2026-12-29

Defense-in-depth stack hardening, 100% PG17.4 SELECT/DML deparse parity, and
zero-mismatch differential fuzzing.

### Fixed

- `NodeRef::to_enum()` now copies AST trees iteratively on an explicit heap
  worklist (fixed 4 KiB debug stack at any tree depth) instead of derived
  recursive `Clone`.
- Reduced debug stack frame sizes in `parser/json.rs` and `parser/ddl/common.rs`
  (`parse_def_arg`, `parse_reloptions`) so `JSON_SCALAR`/`JSON_ARRAY` DDL shapes
  fit inside the 224 KiB canary stack without changing `max_depth` limits.
- `deparse()` now round-trips typed `CYCLE` mark/default literals (`date '…'`,
  `INTERVAL '…' DAY`, etc.), `(SELECT … FETCH FIRST … WITH TIES) FOR … SKIP
  LOCKED`, and trailing `.*` in `UPDATE`/`ON CONFLICT`/`MERGE` write targets
  while rejecting invalid bare `*` in type modifiers — reaching **22,807 /
  22,807 (100%)** PG17.4 regress SELECT/DML deparse parity.
- Prefix unary minus runs on numeric constants fold at 1 nesting level per 16
  signs in O(1) float allocations (bounded well below PostgreSQL's `YYMAXDEPTH`
  limit).

### Changed

- Tightened 284 obsolete `Unsupported` ratchet baselines across 16 corpus files
  and guarded SQL-body routines in `pg-parser-oracle check --mode plpgsql`.
- Upgraded GitHub Actions `actions/checkout` to `v7.0.1` (Node 24 native),
  switched release publishing to `crates.io` OIDC Trusted Publishing, added a
  weekly seeded differential fuzz workflow and Dependabot configuration, and
  refreshed `docs/PG17_REGRESS_BASELINE.md` and `docs/ARCHITECTURE.md`.

## [0.1.0] - 2026-12-29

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

[Unreleased]: https://github.com/scalable-technology/pg-parser/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/scalable-technology/pg-parser/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/scalable-technology/pg-parser/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/scalable-technology/pg-parser/releases/tag/v0.1.0
