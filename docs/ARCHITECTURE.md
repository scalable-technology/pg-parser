# `pg-parser` Architecture Specification

`pg-parser` is a **100% pure-Rust, zero-`unsafe`, PostgreSQL 17 SQL & PL/pgSQL parser, lexer, statement splitter, and deparser**, differentially verified against real PostgreSQL 17 (`libpg_query`).

---

## 1. Core Architectural Decisions

### Decision 1 — Canonical PostgreSQL 17 AST (`parsenodes.h` / `pg_query`-aligned)
`pg-parser`'s AST mirrors PostgreSQL 17's canonical `parsenodes.h` / `pg_query` protobuf node taxonomy (`ParseResult`, `RawStmt`, `SelectStmt`, `InsertStmt`, `UpdateStmt`, `DeleteStmt`, `MergeStmt`, `CreateStmt`, `AlterTableStmt`, `AExpr`, `BoolExpr`, `FuncCall`, `TypeCast`, `ColumnRef`, `RangeVar`, `ResTarget`, `TypeName`, `PLpgSQL_function`, etc.) as **idiomatic native Rust structs and enums**:

- **Why not invent an unrelated bespoke AST?**
  1. **Mechanical differential oracle:** `pg-parser-oracle` converts both `libpg_query` (`pg_query::protobuf::ParseResult`) and `pg-parser` (`pg_parser::ast::ParseResult`) into a normalized JSON tree and compares them **field-for-field**. Every missing clause or wrong precedence level surfaces as an exact structural diff — zero guesswork.
  2. **Drop-in migration path:** Consumers currently pinned to C `pg_query.rs` (including `everydb`'s 13k-line `pg_parser.rs`, `plpgsql.rs`, `param_refs.rs`, and `pinned_relation_check.rs`, plus the broader Rust/Postgres ecosystem) can adopt `pg-parser` without rewriting their SQL semantic layers.
  3. **Zero runtime protobuf cost:** `pg-parser` builds native Rust AST nodes directly with zero C heap allocations and zero protobuf encode/decode overhead (`serde` JSON serialization is optional behind the `serde` feature flag).

### Decision 2 — Modular Recursive Descent + Pratt Expression Parser + Exact PG17 `base_yylex` Lookahead
PostgreSQL's `gram.y` is ~19k lines of Bison LALR(1) grammar with 490+ keywords across 4 reservation classes plus a 2-token lookahead filter (`base_yylex` in `src/backend/parser/parser.c`).

Rather than generating giant opaque LALR tables (which bloat WASM and still require porting 15k lines of C semantic actions), `pg-parser` uses:
1. **Exact PG17 `kwlist.h` keyword table** (`keywords.rs`): all ~490 PostgreSQL 17 keywords with their exact 4-tier category (`Unreserved`, `ColName`, `TypeFuncName`, `Reserved`) and exact PG17 token IDs.
2. **Exact PG17 `scan.l` lexer** (`lexer.rs`): 100% faithful lexical rules (nested `/* /* */ */` block comments, `--` comments, `'...'`, `E'...'`, `U&'...'`, `B'...'`, `X'...'`, `N'...'`, `$$...$$` / `$tag$...$tag$`, `"..."`, `U&"..."`, PG17 hex/octal/binary/underscore numeric literals `0xFF_00` / `1_000`, trailing-junk boundaries, operator comment-start hazards `+-/*`, UTF-8 identifiers).
3. **Exact PG17 `parser.c` `base_yylex` lookahead filter** (`lookahead.rs`): combines the exact 2-token lookahead ambiguities PostgreSQL resolves before parsing (`NULLS FIRST/LAST`, `WITH TIME/ORDINALITY`, `NOT IN/LIKE/ILIKE/SIMILAR/BETWEEN`, `FORMAT JSON`, `WITHOUT TIME`, `DEFAULT` lookahead where needed).
4. **Pratt expression parser** (`parser/expr.rs`): implements PostgreSQL 17's exact operator precedence tiers (`a_expr`, `b_expr`, `c_expr`, `func_expr`, postfix `::` / `[]` / `.` / `AT TIME ZONE` / `COLLATE` / `IS [NOT] ...`, custom user operators, `IN`/`ANY`/`ALL`/`SOME`, `BETWEEN`, `SIMILAR TO`, `ESCAPE`, `CASE`, `JSON_*`).
5. **Domain-partitioned recursive descent modules** (`parser/*.rs`): each major SQL statement family lives in its own file so multiple agents can implement and verify grammar domains in parallel with minimal merge contention.

### Decision 3 — Strict Isolation of the C Oracle (`crates/pg-parser-oracle`)
- `crates/pg-parser` has `#![forbid(unsafe_code)]`, **zero C dependencies**, and **never depends on `pg_query`** (not even in `[dev-dependencies]`).
- `crates/pg-parser-oracle` (`publish = false`) is a separate workspace member linking `pg_query = "6.1"` (PostgreSQL 17) strictly for differential testing and corpus benchmarking.
- This guarantees `cargo check -p pg-parser --target wasm32-unknown-unknown` and `aarch64-apple-ios` stay 100% pure Rust forever.

---

## 2. Target Module Layout & File Ownership Map

Designed so up to 6 agents (Claude / Codex) can run in parallel across independent modules without colliding:

```
crates/pg-parser/src/
├── lib.rs                 # Public API facade & PG_VERSION_NUM (170004)
├── error.rs               # Error, Span, Result, PG SQLSTATE mapping
├── keywords.rs            # [M1] Full PG17 kwlist.h (~490 keywords, 4 categories, token IDs)
├── lexer.rs               # [M1] Full PG17 scan.l lexer
├── lookahead.rs           # [M1] PG17 base_yylex 2-token lookahead combiner
├── splitter.rs            # [M1] Statement splitter (100% parity with pg_query::split_with_parser)
├── ast/
│   ├── mod.rs             # [M2] ParseResult, RawStmt, Node enum
│   ├── common.rs          # [M2] RangeVar, ColumnRef, TypeName, ResTarget, Alias, SortBy, WindowDef, LockingClause
│   ├── expr.rs            # [M2] AExpr, BoolExpr, FuncCall, TypeCast, CaseExpr, SubLink, Coalesce, Array, Row, Json*
│   ├── query.rs           # [M3] SelectStmt, WithClause, CTE, JoinExpr, RangeSubselect, RangeFunction, RangeTableFunc
│   ├── dml.rs             # [M3] InsertStmt, UpdateStmt, DeleteStmt, MergeStmt, OnConflictClause, Returning
│   ├── ddl.rs             # [M4] Table, ColumnDef, Constraint, AlterTable, Index, View, Function, Trigger, Policy, Seq, Grant, Role, Schema, Type/Domain
│   └── utility.rs         # [M4] Transaction, Set/Show/Reset, Explain, Copy, Do, Listen/Notify, Truncate, Comment, Lock, Prepare/Execute, Discard, Vacuum/Analyze
├── parser/
│   ├── mod.rs             # [M2] Cursor, recursion guard (MAX_DEPTH), error helpers, top-level stmt dispatch
│   ├── ident.rs           # [M2] ColId, ColLabel, AttrName, qualified_name, any_name, Indirection, TypeName
│   ├── expr.rs            # [M2] Pratt expression parser (a_expr, b_expr, c_expr, func_expr, JSON exprs)
│   ├── select.rs          # [M3] SELECT / VALUES / TABLE / set ops / WITH [RECURSIVE] / FROM / JOIN / LATERAL / GROUPING SETS / WINDOW / ORDER / LIMIT / FETCH / FOR UPDATE
│   ├── dml.rs             # [M3] INSERT / ON CONFLICT / OVERRIDING / UPDATE / DELETE / MERGE / RETURNING
│   ├── ddl_table.rs       # [M4] CREATE/ALTER/DROP TABLE, IDENTITY, GENERATED, PARTITION, CTAS
│   ├── ddl_schema.rs      # [M4] SCHEMA, VIEW, MATERIALIZED VIEW, INDEX, SEQUENCE, TYPE/ENUM/DOMAIN, EXTENSION
│   ├── ddl_func.rs        # [M4] FUNCTION, PROCEDURE, TRIGGER, AGGREGATE, OPERATOR, CAST
│   ├── ddl_security.rs    # [M4] ROLE/USER, GRANT/REVOKE, POLICY (RLS), ALTER DEFAULT PRIVILEGES, SECURITY LABEL
│   └── utility.rs         # [M4] BEGIN/COMMIT/ROLLBACK/SAVEPOINT, SET/SHOW/RESET, EXPLAIN, COPY, DO, TRUNCATE, COMMENT, LISTEN/NOTIFY, PREPARE/EXECUTE, DISCARD, LOCK, VACUUM/ANALYZE, CALL
├── plpgsql/
│   ├── mod.rs             # [M5] parse_plpgsql entry point + canonical PLpgSQL_function AST (matching pg_query::parse_plpgsql JSON)
│   ├── lexer.rs           # [M5] PL/pgSQL scanner (#option/#variable_conflict, <<label>>, :=, SQL sub-slices)
│   └── parser.rs          # [M5] DECLARE (vars, %TYPE/%ROWTYPE, cursors, aliases) + BEGIN..EXCEPTION..END + all PL/pgSQL statements
├── deparse/
│   ├── mod.rs             # [M6] Canonical deparse() entry point
│   ├── expr.rs            # [M6] Expression & TypeName deparser
│   ├── query.rs           # [M6] SELECT / CTE / JOIN / DML deparser
│   └── ddl.rs             # [M6] DDL & Utility deparser
└── compat.rs              # [M6] table/function extractors, normalize(), fingerprint()
```

---

## 3. Anti-DoS & Security Invariants

`pg-parser` parses untrusted SQL on servers, browsers (WASM), and mobile devices:
1. **`#![forbid(unsafe_code)]`** at crate root.
2. **Explicit recursion depth bound** (`ParserOptions::max_depth`, default `256`) enforced on every recursive entry point (`parse_statement`, `parse_expr`, `parse_select`, `parse_type_name`, PL/pgSQL blocks). Never stack-overflow on `((((...))))` or `SELECT 1 + 1 + ...`.
3. **Zero panics on malformed input:** Never `.unwrap()` or unchecked-slice on user input bytes/indices (always respect UTF-8 char boundaries).
4. **Negative differential testing:** Every syntax error `libpg_query` rejects MUST also be rejected cleanly by `pg-parser` (no fail-open parsing of invalid security-sensitive SQL like malformed `CREATE POLICY`, `SET search_path`, or `GRANT`).

---

## 4. Verification Ladder (4 Corpus Tiers)

Every milestone raises the bar monotonically on `pg-parser-oracle`:

| Tier | Corpus | Target Parity |
|---|---|---|
| **Tier 1 (In-repo)** | `corpus/lexer/*.sql`, `corpus/sql/*.sql`, `corpus/plpgsql/*.sql`, negative syntax tests | 100% gate on every commit |
| **Tier 2 (`everydb`)** | All SQL/PL/pgSQL from `everydb`'s 6,400+ tests & `.slt` files | 100% scan, split, parse, plpgsql, deparse |
| **Tier 3 (Real apps)** | `everyschema/src/model.sql` (33,655 lines of dense PG17 DDL/RLS/PL/pgSQL) + `jsml` | 100% scan, split, parse, plpgsql |
| **Tier 4 (Upstream PG17)** | PostgreSQL 17 `src/test/regress/sql/*.sql` (excluding intentionally invalid negative tests, which must both error!) | 100% accept/reject + structural AST parity |
