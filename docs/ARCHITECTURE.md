# `pg-parser` Architecture Specification

`pg-parser` is a **100% pure-Rust, zero-`unsafe`, PostgreSQL 17 SQL & PL/pgSQL parser, lexer, statement splitter, and deparser**, differentially verified against real PostgreSQL 17 (`libpg_query`).

---

## 1. Core Architectural Decisions

### Decision 1 — Generated AST, isomorphic to `pg_query.proto` (Ty, 2026-12-23)
`pg-parser`'s public AST is the same type set the `pg_query` crate (6.1.1) exposes as
`pg_query::protobuf`: every message, field and enum of libpg_query's `pg_query.proto`
(`ParseResult`, `RawStmt`, `Node`, `SelectStmt`, `AExpr`, `ScanResult`, `Token`, ...),
with the names, field types and `i32` enum numbers that prost renders for it.

- **Generated once, committed.** The dev-only crate `crates/pg-parser-codegen` reads
  `third_party/libpg_query/pg_query.proto` and writes `crates/pg-parser/src/protobuf.rs`.
  No `build.rs`, no `protoc`, no prost dependency, no runtime protobuf encode/decode.
- **Walkers and helpers on top.** `NodeEnum` / `NodeRef` walkers match `pg_query`'s, and
  ergonomic helpers (`tables()`, `functions()`, ...) sit above them.
- **`parse()` returns a wrapper, like `pg_query`** (Ty, 2026-12-23, M2b-0): the crate
  root's `ParseResult` is `#[non_exhaustive] pub struct ParseResult { pub protobuf }`,
  so `parse(sql)?.protobuf.stmts` reads as it does with `pg_query`, and later helper
  fields are added without a breaking change. The tree type stays at
  `pg_parser::protobuf::ParseResult`.
- **Why.**
  1. *Exact oracle.* `pg-parser-oracle` compares `pg_parser`'s tree with `pg_query`'s by
     exact equality. There is no hand-written normalizer that could hide a real parse
     differential (see the threat model in §3).
  2. *Drop-in.* `everydb` (`pg_parser.rs`, `plpgsql.rs`, `param_refs.rs`,
     `pinned_relation_check.rs`) and other `pg_query` users switch crates with near
     search-and-replace.
- **Rejected:** an idiomatic bespoke AST plus a normalizer, because the normalizer can
  hide exactly the difference the threat model forbids, and every consumer would have to
  rewrite its semantic layer.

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
- `crates/pg-parser-oracle` (`publish = false`) is a separate workspace member linking `pg_query = "=6.1.1"` (libpg_query 17-6.1.0, PostgreSQL 17.4, the release `everydb` ships) strictly for differential testing and corpus benchmarking.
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
├── lookahead.rs           # [M2] PG17 base_yylex 2-token lookahead combiner
├── splitter.rs            # [M1] split_with_scanner (exact pg_query parity, quirks included); split_with_parser once parse covers the corpus
├── protobuf.rs           # [M1→M2] @generated by pg-parser-codegen from pg_query.proto: enums + ScanResult (M1), every message (M2)
├── nodes.rs              # [M2] @generated by pg-parser-codegen: NodeEnum / NodeRef / NodeMut (names checked against third_party/pg_query_rs/), push_children
├── parser/
│   ├── mod.rs             # [M2] Cursor, recursion guard (ParserOptions::max_depth), error helpers, top-level stmt dispatch
│   ├── names.rs           # [M2] name values, ColId, ColLabel, AttrName, qualified_name, any_name
│   ├── indirection.rs     # [M2c] columnref / PARAM / '(' a_expr ')' indirection (`.name`, `.*`, `[i]`, `[a:b]`)
│   ├── typename.rs        # [M2c] TypeName (GenericType, Numeric, Bit, Character, datetime, INTERVAL, JSON, SETOF, array bounds), the postfix `::` cast and `CAST(expr AS type)`
│   ├── operators.rs       # [M2d] gram.y's precedence table as data; the explicit-stack a_expr operator loop, doNegate, the operator height bound
│   ├── expr.rs            # [M2] Pratt expression parser (a_expr, b_expr, c_expr, func_expr, JSON exprs); routes each c_expr start below to its module (M2e-0)
│   ├── func.rs            # [M2e-2/M2e-3] func_application (gram.y 15485), func_arg_expr (16542), func_expr's WITHIN GROUP / FILTER / OVER (15574, 16189, 16194, 16224)
│   ├── sort.rs            # [M2e-3] opt_sort_clause, sort_clause, sortby_list, sortby (gram.y 13081 to 13095)
│   ├── special.rs         # [M2e-4/M2e-5] case_expr (gram.y 16726); COALESCE, NULLIF, GREATEST, LEAST, GROUPING, COLLATION FOR, MERGE_ACTION, SQL value functions (15475, 15640 to 15710, 15837 to 15858, 16035)
│   ├── sqlfunc.rs         # [M2e-6] EXTRACT, NORMALIZE, OVERLAY, POSITION, SUBSTRING, TREAT, TRIM (gram.y 15716 to 15830)
│   ├── array_row.rs       # [M2e-7] ARRAY array_expr (gram.y 15445, 16576), explicit_row / implicit_row (16455, 16459), row OVERLAPS row (14990)
│   ├── sublink.rs         # [M2e-8] select_with_parens in c_expr, EXISTS, ARRAY (SELECT) (gram.y 15384 to 15433), IN in_expr and sub_type over a subquery (15101, 15145)
│   ├── xml.rs             # [M2e-9] XMLCONCAT, XMLELEMENT, XMLEXISTS, XMLFOREST, XMLPARSE, XMLPI, XMLROOT, XMLSERIALIZE (gram.y 15867 to 15923)
│   ├── json.rs            # [M2e-10/11/12] JSON_OBJECT, JSON_ARRAY, json_aggregate_func, JSON(), JSON_SCALAR, JSON_SERIALIZE, JSON_QUERY/EXISTS/VALUE (gram.y 15934 to 16081, 17030), IS JSON (15221)
│   ├── select.rs          # [M3a-1/M3a-5/M3c-1/M3c-2] SelectStmt, select_with_parens, select_no_parens, select_clause, simple_select and its target list (gram.y 12678 to 12790, 17079 to 17088), distinct_clause, into_clause, where_clause, group_clause, having_clause, set operations, sort_clause placement, select_limit, for_locking_clause, values_clause, TABLE (12979, 13066, 13086, 13116, 13291, 13357, 13362, 13407, 13909); entry for SELECT / VALUES / TABLE / WITH / WITH_LA / '(' (M3a-0)
│   ├── from.rs            # [M3a-2/M3a-3/M3a-4] from_clause, from_list, table_ref, joined_table, alias clauses, relation_expr, tablesample_clause, func_table, ROWS FROM (gram.y 13433 to 13904)
│   ├── window.rs          # [M3c-3] window_clause, window_definition, over_clause, window_specification, opt_frame_clause, frame_extent, frame_bound, EXCLUDE (gram.y 16203 to 16431)
│   ├── cte.rs             # [M3b-1/M3b-5] with_clause (WITH, WITH_LA, RECURSIVE), cte_list, common_table_expr, MATERIALIZED, SEARCH, CYCLE, opt_with_clause (gram.y 12866 to 12974)
│   ├── dml.rs             # [M3b-2/M3b-3/M3b-4] InsertStmt, insert_rest, OVERRIDING, opt_on_conflict, returning_clause, DeleteStmt, using_clause, UpdateStmt, set_clause_list (gram.y 12131 to 12415), where_or_current_clause (13915); entry for INSERT / UPDATE / DELETE (M3a-0)
│   ├── merge.rs           # [M3d-1] MergeStmt, merge_when_clause and its actions (gram.y 12428 to 12592); entry for MERGE (M3a-0)
│   ├── xmltable.rs        # [M3c-4] xmltable, xmltable_column_list, xmltable_column_el, XMLNAMESPACES (gram.y 13970 to 14105)
│   ├── json_table.rs      # [M3c-5] json_table, json_table_column_definition_list, json_table_column_definition incl. NESTED [PATH] (gram.y 14131 to 14171)
│   └── ddl/               # [M4a] every statement but SELECT/DML/MERGE; parse_stmt routes here
│       ├── mod.rs                # [M4a-0] router by leading keywords, the fail-closed contract (Ok only at `;` or end)
│       ├── common.rs             # [M4a-0/6a] shared: tokens, node/RenameStmt/DropStmt builders, CREATE head, names, RangeVar, RoleSpec, constants, DefElem and column lists, Typename, ConstraintAttributeSpec, RENAME/OWNER/SET SCHEMA/DEPENDS forms, '(' a_expr ')', DEFAULT b_expr
│       ├── signature.rs          # [M4a-0] shared: func_name, func_args, func_arg, func_args_with_defaults, function_with_argtypes (ObjectWithArgs)
│       ├── set.rs                # [M4a-0] shared: generic SET/RESET core (var_name, var_list, SetResetClause, FunctionSetResetClause)
│       ├── seqopt.rs             # [M4a-0/3] shared: SeqOptList/SeqOptElem (CREATE/ALTER SEQUENCE, identity columns), SimpleTypename
│       ├── tests.rs              # [M4a-0] unit tests of the shared helpers on the oracle's trees, depth on a small stack
│       ├── utility.rs            # [M4a-1] entry; SET/RESET/SHOW (special SET forms), DISCARD, SET CONSTRAINTS, ALTER SYSTEM
│       ├── utility_txn.rs        # [M4a-1] TransactionStmt (BEGIN/START/COMMIT/ROLLBACK/SAVEPOINT/PREPARE TRANSACTION...), transaction_mode_list
│       ├── utility_misc.rs       # [M4a-1/Wave 2] LISTEN/UNLISTEN/NOTIFY, LOAD, CHECKPOINT, DO, CALL, DEALLOCATE, CLOSE, FETCH/MOVE, EXPLAIN, PREPARE, EXECUTE
│       ├── utility_maint.rs      # [M4a-1] LOCK, TRUNCATE, VACUUM/ANALYZE, REINDEX, CLUSTER, utility_option_list
│       ├── utility_comment.rs    # [M4a-1] COMMENT ON (every object but AGGREGATE and OPERATOR)
│       ├── security.rs           # [M4a-2] entry; ROLE/USER/GROUP, POLICY (RLS), ALTER DATABASE, REASSIGN/DROP OWNED (SECURITY LABEL, user mappings: Unsupported)
│       ├── security_grant.rs     # [M4a-2] GRANT/REVOKE (privileges, role membership), ALTER DEFAULT PRIVILEGES
│       ├── security_tests.rs     # [M4a-2] unit tests: policy depth bound, action errors
│       ├── schema_obj.rs         # [M4a-3] entry; SCHEMA, SEQUENCE (ALTER SEQUENCE alter_table_cmds via table_alter.rs), EXTENSION, SUBSCRIPTION, COLLATION, CONVERSION, TEXT SEARCH, ACCESS METHOD, REFRESH, catalog RENAME/OWNER/SET SCHEMA
│       ├── schema_obj_type.rs    # [M4a-3] CREATE/ALTER TYPE (enum, range, composite), CREATE/ALTER DOMAIN
│       ├── schema_obj_index.rs   # [M4a-3] CREATE INDEX (index_params, WHERE), its depth test
│       ├── schema_obj_drop.rs    # [M4a-3] every generic DROP (DropStmt), DROP SUBSCRIPTION/TABLESPACE/DATABASE
│       ├── table.rs              # [M4a-4] entry; CREATE [FOREIGN] TABLE, PARTITION BY, PartitionBoundSpec
│       ├── view.rs               # [Wave 2] CREATE VIEW, CREATE MATERIALIZED VIEW, CREATE TABLE AS SELECT/EXECUTE
│       ├── table_column.rs       # [M4a-4] columnDef, ColQualList, TableConstraint (no EXCLUDE), foreign keys, LIKE, generic OPTIONS
│       ├── table_alter.rs        # [M4a-4] ALTER [FOREIGN] TABLE/INDEX/[MATERIALIZED] VIEW: alter_table_cmds, partition cmds, RENAME/SET SCHEMA/DEPENDS
│       ├── table_tests.rs        # [M4a-4] unit tests: depth on a small stack, wide statements
│       ├── routine.rs            # [M4a-5] entry; ALTER/DROP FUNCTION/PROCEDURE/ROUTINE, ALTER/DROP TRIGGER and RULE (aggregates, operators, casts, transforms, CREATE LANGUAGE/RULE: Unsupported)
│       ├── routine_function.rs   # [M4a-5] CREATE FUNCTION/PROCEDURE, createfunc_opt_item, RETURN body (BEGIN ATOMIC is Wave 2)
│       ├── routine_trigger.rs    # [M4a-5] CREATE [CONSTRAINT] TRIGGER
│       ├── routine_event.rs      # [M4a-5] CREATE/ALTER/DROP EVENT TRIGGER, ALTER/DROP [PROCEDURAL] LANGUAGE
│       └── routine_tests.rs      # [M4a-5] unit tests: action-code values, depth on a small stack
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

## 3. Threat Model & Security Invariants

**Hostile:** the author of the SQL text given to pg-parser. They must never get: a panic, a stack overflow, or unbounded CPU or memory; acceptance of SQL that the reference rejects; or a result (tokens, statements, tree) that differs from what the reference produces for the same input. A caller such as everydb checks the tree we return, and Postgres executes its own; any difference is a security bug.
**Reference:** PostgreSQL 17 exactly as libpg_query 17-6.1.0 builds it (pg_query 6.1.1, PostgreSQL 17.4), with its whole vendored patch set in third_party/libpg_query/patches. Patches 01, 04 and 09 change which SQL is accepted. Where the reference and stock PostgreSQL 17 differ, pg-parser follows the reference, with no exception buckets.
**Out of scope:** the build machine, the toolchain and the crate's dependencies. Whoever controls them already controls the binary.

(Approved by Ty, 2026-12-23; the Reference line was added by his ruling the same day, after the M2b review found that libpg_query's patch 04 accepts `SELECT U&'x' /* c */ UESCAPE`, which stock PostgreSQL 17 likely rejects. Every builder and reviewer brief copies these three lines word for word.)

### Invariants

`pg-parser` parses untrusted SQL on servers, browsers (WASM), and mobile devices:
1. **`#![forbid(unsafe_code)]`** at crate root.
2. **Explicit recursion depth bound** (`ParserOptions::max_depth`, default `256`) enforced on every recursive path (today `parse_expr` with parentheses, `parse_typecasts` with type modifiers, and `parse_cast_expr` with `CAST(...)`; later statement and PL/pgSQL nesting). Never stack-overflow on `((((...))))`, nested type modifiers or `SELECT 1 + 1 + ...`: every mix up to `max_depth` returns Ok or `RecursionLimit` on a 256 KiB thread in a debug build, tested in a child process.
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
