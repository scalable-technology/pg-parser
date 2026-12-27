# PostgreSQL 17.4 regress baseline

The differential sweep of pg-parser against PostgreSQL's own regression SQL
suite. Measured 2026-12-27 on `main` at `22344b248`. The oracle is
libpg_query 17-6.1.0 (pg_query 6.1.1, PostgreSQL 17.4), as everywhere else in
this repo.

**Headline.** On 44,546 regress statements, `parse` has **0 mismatch and
0 fail-open**. `scan` and `split` match on every file. `deparse` round-trips
every SELECT it can render. PL/pgSQL has **11 mismatches from 4 root causes**,
one of which returns a different tree. libpg_query itself aborts on 20
statements in PL/pgSQL mode.

## Source

| | |
| --- | --- |
| Tag | `REL_17_4` (lightweight tag) |
| Commit | `f8554dee417ffc4540c94cf357f7bf7d4b6e5d80` |
| Tarball | `https://github.com/postgres/postgres/archive/refs/tags/REL_17_4.tar.gz` |
| Files | 223 `src/test/regress/sql/*.sql`: 106,784 lines (106,369 in the 222 UTF-8 files, 415 in `collate.windows.win1252.sql`) |
| Manifest | `ba8c449ca94df9dbd6f55a576e8b31caea1ab8f0ec13c8be0157898c87275944` |

GitHub builds tarballs on demand, so the script does not pin the tarball's
own sha256. It checks the commit the tarball embeds (`git get-tar-commit-id`),
the file count, and the manifest. The manifest is the sha256 of the sorted
`shasum -a 256 *.sql` listing. Nothing fetched is committed: `.cache/` is
gitignored.

One file, `collate.windows.win1252.sql`, is not UTF-8. pg-parser takes
`&str`, so that input cannot reach it. Every mode skips the file and reports
it as a read error, so the file-level counts below are out of 222.

## Reproduce

```bash
scripts/fetch-pg17-regress.sh            # fetch + verify into .cache/pg17-regress/REL_17_4/...
scripts/fetch-pg17-regress.sh sweep      # strip, build the oracle (--release), run every mode
scripts/fetch-pg17-regress.sh inventory .cache/pg17-regress/REL_17_4/stripped > stripped.tsv
scripts/fetch-pg17-regress.sh inventory .cache/pg17-regress/REL_17_4/src/test/regress/sql > raw.tsv
```

`sweep` runs, for each pass (`raw`, `stripped`):

```bash
target.noindex/release/pg-parser-oracle check --mode <scan|split|parse|deparse> <dir>
target.noindex/release/pg-parser-oracle check --mode plpgsql <file>   # one process per file
```

PL/pgSQL runs one file per process because libpg_query aborts the process
on some input (see O1 below). Logs go to `.cache/pg17-regress/logs/`.

### The psql filter (`stripped` pass)

The regress files are psql scripts. The raw files hold metacommands, COPY
data and psql variables, which the server never sees. The `stripped` pass
removes what psql consumes itself. The filter is `strip_psql` in
`scripts/fetch-pg17-regress.sh`. It is line-based and deterministic:

1. A line whose first non-blank character is `\` is dropped (`\set`, `\d`,
   `\if`, `\copy`, ...). Both branches of an `\if` stay in as SQL.
2. `\;` becomes `;`.
3. A trailing `\g`, `\gx`, `\gset`, `\gexec`, `\gdesc`, `\crosstabview`,
   `\watch`, `\bind`, `\bind_named`, `\parse` or `\close` becomes `;`.
4. COPY data. Each `FROM stdin` on a non-comment line opens one data block
   after its statement ends. The block runs to the next line that is exactly
   `\.`, but only if that line comes before the next `FROM stdin`. If not,
   the COPY failed in the test and psql read no data, so nothing is dropped.

psql variables (`:var`, `:'var'`) are left in. The oracle rejects them, so
they show up as rejected units (see U-syntax below).

### Units, and the statement-level view

`check --mode parse` cuts a file with `pg_query::split_with_parser`. If the
oracle cannot parse the file, the **whole file is one unit**. In the regress
suite that hides a lot: 65 stripped files (110 raw) contain at least one
deliberate syntax error or a psql variable. Examples are `errors.sql`,
`alter_table.sql` and `foreign_key.sql`. Each becomes one "both reject =
equal" unit.

The `inventory` helper keeps that CLI view and adds a statement-level one.
When the parser split fails, it also cuts the file with
`pg_query::split_with_scanner` and compares each piece. It then runs `parse`,
`plpgsql` and `deparse` on every unit. The helper is built from a heredoc in
the script, into `.cache/`, and is never committed.

## Parity summary: CLI (`pg-parser-oracle check`)

`parse` counts units. The other modes count whole files: one difference
anywhere fails the file. The per-file PL/pgSQL count covers all 223 files,
so its `failed` includes the non-UTF-8 file's read error.

| Pass | scan | split | parse | deparse | plpgsql (per file) |
| --- | --- | --- | --- | --- | --- |
| raw | 222/222 | 222/222 | equal=12681 unsupported=285 mismatch=0 fail-open=0 depth=0 oracle-error=0 (12966 units) | 6/222 | passed=159 failed=63 oracle-aborted=1 |
| stripped | 222/222 | 222/222 | equal=24791 unsupported=601 mismatch=0 fail-open=0 depth=0 oracle-error=0 (25392 units) | 10/222 | passed=133 failed=88 oracle-aborted=2 |

Whole-file `deparse` and `plpgsql` failures are almost all "unsupported".
Stripped deparse: 147 files hold a non-SELECT statement, and 65 the oracle
rejects. Stripped plpgsql: 85 files hit an Unsupported statement and 2 hit a
mismatch (P2, P3). The statement-level table separates them.

## Parity summary: statement level (`inventory`)

Units from the parser split plus the scanner split of unsplittable files.
`accept` and `reject` are the oracle's verdict.

| Pass | Mode | Units | equal | unsupported | mismatch | fail-open | depth | oracle-error | oracle-abort | accept / reject |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| stripped | parse | 44546 | 42537 | 2009 | **0** | **0** | 0 | 0 | | 44209 / 337 |
| stripped | plpgsql, routines | 972 | 948 | 0 | **4** | 0 | 0 | 0 | 20 | 972 / 0 |
| stripped | plpgsql, other units | 43574 | 41578 | 1989 | **7** | 0 | 0 | 0 | | 43237 / 337 |
| stripped | deparse | 44209 | 16198 | 28011 | **0** | | | | | 44209 / 0 |
| raw | parse | 44167 | 42366 | 1801 | **0** | **0** | 0 | 0 | | 42931 / 1236 |
| raw | plpgsql, routines | 957 | 936 | 0 | **3** | 0 | 0 | 0 | 18 | 957 / 0 |
| raw | plpgsql, other units | 43210 | 41421 | 1782 | **7** | 0 | 0 | 0 | | 41974 / 1236 |
| raw | deparse | 42931 | 15917 | 27014 | **0** | | | | | 42931 / 0 |

- "Routines" are units whose oracle tree holds a `CreateFunctionStmt` or
  `DoStmt`. PL/pgSQL mode also runs on every other unit, where both sides must
  return `[]` or both reject.
- `deparse` runs on oracle-accepted units. Of 28,011 unsupported, 28,010 are
  "deparse statement kind": the deparser renders only SELECT so far (M6).
  Of the 16,199 SELECT units, 16,198 round-trip exactly and 1 is unsupported
  (D1). No deparse output was rejected by the oracle or reparsed to a
  different tree.
- Of the 337 units the oracle rejects (stripped), pg-parser rejects all of
  them: 122 with a syntax error, 215 with Unsupported. So across all 44,546
  statements there are zero fail-opens and zero mismatches. Of the 44,209
  the oracle accepts, the 42,415 that pg-parser supports match exactly, and
  the other 1,794 fail closed with `Error::Unsupported`.

## Every mismatch and fail-open

There are no fail-opens in any mode. The 11 mismatches (union of both
passes) are all in PL/pgSQL mode. Only P1 returns a different result; P2 to
P4 reject SQL that the oracle accepts.

| Id | Units | Root cause | Target module | Minimal repro |
| --- | --- | --- | --- | --- |
| **P1** | 1 (`mvcc.sql`) | A condition name with two SQLSTATEs gives one `PLpgSQL_condition`; the oracle gives two. Three names in `plerrcodes.h` repeat: `modifying_sql_data_not_permitted`, `prohibited_sql_statement_attempted`, `reading_sql_data_not_permitted` (2F00x and 38002 to 38004). | `plpgsql/parse/conditions.rs` | `DO $$ BEGIN NULL; EXCEPTION WHEN reading_sql_data_not_permitted THEN NULL; END $$;` |
| **P2** | 7 (`copydml.sql` ×3, `rules.sql` ×3, `with.sql` ×1) | The routine envelope rejects a `;` inside a parenthesized multi-action rule with a syntax error. The oracle accepts and returns `[]`. | `plpgsql/envelope.rs` | `CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a; NOTIFY b);` |
| **P3** | 2 (`select_parallel.sql`) | The envelope rejects `SET role = <name>` as a routine option. `SET work_mem = x` and `SET search_path = public` pass. | `plpgsql/envelope.rs` | `CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql SET role = x;` |
| **P4** | 1 (`create_function_sql.sql`) | The envelope rejects `AS ... RETURN expr`. The raw grammar accepts both bodies; PostgreSQL rejects them later, in CREATE FUNCTION itself. | `plpgsql/envelope.rs` | `CREATE FUNCTION f(x int) RETURNS int LANGUAGE sql AS $$ SELECT x $$ RETURN x;` |

Each repro was run through the inventory helper: the oracle accepts, and
pg-parser gives the result in the table.

### Reference limitations (not pg-parser mismatches)

| Id | Units | What happens | pg-parser today |
| --- | --- | --- | --- |
| **O1** | 20 stripped, 18 raw (`create_function_sql.sql`, `create_procedure.sql`) | `pg_query::parse_plpgsql` aborts the process on a `CREATE FUNCTION` or `CREATE PROCEDURE` with no `AS` option, any language (`assert(proc_source != NULL)` in `pg_query_parse_plpgsql.c`). Repro: `CREATE FUNCTION f(x int) RETURNS int LANGUAGE sql RETURN x;` | Returns a syntax error, no panic. There is no reference verdict, so parity is undefined. This needs a ruling. |
| **D1** | 1 (`with.sql`) | Deparse: a CTE `CYCLE ... SET c TO <typed literal>` mark is a `TypeCast`, not an `A_Const`. | `deparse/mod.rs` returns Unsupported ("expected CYCLE constant"). It fails closed. Repro: `WITH RECURSIVE s(a) AS (SELECT 1 UNION ALL SELECT a FROM s) CYCLE a SET c TO point '(1,1)' DEFAULT point '(0,0)' USING p SELECT * FROM s;` |

## Unsupported inventory: PG 17.4 regress

These are stripped, statement-level, parse-mode units. "Accept" means the
oracle accepts the unit, so it is a real grammar gap. "Reject" means both
sides reject, but pg-parser says Unsupported where the oracle says syntax
error. Total: 2,009 units (1,794 accept, 215 reject).

| Construct | Accept | Reject | Owner today | Suggested file |
| --- | --- | --- | --- | --- |
| `COPY` (incl. `COPY BINARY`) | 284 | 41 | none (router: `ddl/mod.rs`) | new `ddl/utility_copy.rs` |
| `CREATE/ALTER/DROP PUBLICATION` | 229 | 9 | none | new `ddl/schema_obj_publication.rs` |
| `CREATE [OR REPLACE]/ALTER/DROP AGGREGATE`, `COMMENT ON AGGREGATE` | 167 | 3 | `ddl/routine.rs` (Unsupported) | new `ddl/routine_aggregate.rs` |
| `CREATE/ALTER/DROP OPERATOR`, `COMMENT ON OPERATOR` | 263 | 11 | `ddl/routine.rs` (Unsupported) | new `ddl/routine_operator.rs` |
| `CREATE [OR REPLACE] RULE` | 131 | 0 | `ddl/routine.rs` (Unsupported) | new `ddl/routine_rule.rs` |
| `DECLARE ... CURSOR` (incl. under `EXPLAIN`) | 108 | 0 | `ddl/utility_misc.rs` (owns FETCH, CLOSE) | `ddl/utility_misc.rs` |
| `CREATE/ALTER STATISTICS` (incl. `IF EXISTS`) | 95 | 5 | none | new `ddl/schema_obj_statistics.rs` |
| `JSON_TABLE` in FROM | 86 | 4 | `json_table.rs` (M3c-5) | `json_table.rs` |
| `XMLTABLE` in FROM | 36 | 0 | `xmltable.rs` (M3c-4, in flight) | `xmltable.rs` |
| `CREATE/ALTER SERVER`, `CREATE/ALTER FOREIGN DATA WRAPPER`, `CREATE/ALTER/DROP USER MAPPING`, `IMPORT FOREIGN SCHEMA` | 139 | 0 | `ddl/security.rs` (user mappings: Unsupported) | new `ddl/foreign.rs` |
| `ALTER DOMAIN` (ADD/DROP/SET/VALIDATE/RENAME) | 47 | 0 | `ddl/schema_obj_type.rs` | `ddl/schema_obj_type.rs` |
| `ALTER TYPE` (ADD/DROP/ALTER/SET ATTRIBUTE) | 36 | 0 | `ddl/schema_obj_type.rs` | `ddl/schema_obj_type.rs` |
| `CREATE SCHEMA` schema elements | 36 | 1 | `ddl/schema_obj.rs` | `ddl/schema_obj.rs` |
| `EXCLUDE` constraint (CREATE/ALTER TABLE) | 30 | 0 | `ddl/table_column.rs` (no EXCLUDE) | `ddl/table_column.rs` |
| `CREATE/DROP CAST`, `CREATE TRANSFORM`, `CREATE LANGUAGE` | 34 | 0 | `ddl/routine.rs` (Unsupported) | `ddl/routine_operator.rs` or its own file |
| Partition key expression `PARTITION BY ... (expr)` | 19 | 0 | `ddl/table.rs` | `ddl/table.rs` |
| `ALTER TEXT SEARCH ...`, `ALTER COLLATION ... REFRESH VERSION` | 19 | 0 | `ddl/schema_obj.rs` | `ddl/schema_obj.rs` |
| Tablespaces: `CREATE/ALTER TABLESPACE`, `ALTER ... ALL IN TABLESPACE` | 15 | 0 | `ddl/schema_obj_drop.rs` (DROP), `ddl/table_alter.rs` | new `ddl/tablespace.rs` |
| `BEGIN ATOMIC` routine body | 9 | 4 | `ddl/routine_function.rs` (Wave 2 note) | `ddl/routine_function.rs` |
| `SECURITY LABEL` | 8 | 0 | `ddl/security.rs` | `ddl/security.rs` |
| `CREATE DATABASE`, `ALTER LARGE OBJECT` | 3 | 0 | various | with the nearest slice |
| **U-syntax:** a stray `:` (psql variable left in) | 0 | 132 | `expr.rs` (`expression` entry) | `expr.rs` |
| Scanner-split fragments (`DROP`, `NOT`, `CREATE` heads) | 0 | 5 | n/a | none: miscut units |

The raw pass gives the same constructs. Its 1,801 unsupported are fewer only
because more raw files collapse to one unit.

U-syntax matters for the CHECK on this task ("exact fail-closed parity on
negative tests"). Those units are already rejected. They count as
`unsupported` and not `equal` until pg-parser reports a syntax error for a
`:` that cannot start an expression.

## Private application corpus

A local, private application corpus: 31 `.sql` files in two directories,
swept in place and read-only. Only aggregate counts and generic PostgreSQL
statement kinds appear here. The helper's `--private` mode builds every
category from keywords, token kinds and pg-parser's own fixed messages, never
from the corpus text.

| Pass | scan | split | parse (CLI) | deparse | plpgsql (per file) |
| --- | --- | --- | --- | --- | --- |
| raw | 31/31 | 31/31 | equal=221 unsupported=1 mismatch=0 fail-open=0 depth=0 oracle-error=0 (222 units) | 1/31 | passed=30 failed=1 aborted=0 |
| stripped | 31/31 | 31/31 | equal=845 unsupported=9 mismatch=0 fail-open=0 depth=0 oracle-error=0 (854 units) | 4/31 | passed=27 failed=4 aborted=0 |

Statement level (stripped): parse 932 units (923 equal, 9 unsupported, **0
mismatch, 0 fail-open**). PL/pgSQL: 448 routine units, all equal. Deparse:
929 units, 18 SELECT units equal, 911 non-SELECT ("deparse statement kind").

Unsupported, by construct:

| Construct | Units | Oracle | Suggested file |
| --- | --- | --- | --- |
| `CREATE/ALTER AGGREGATE` | 6 | accept | `ddl/routine_aggregate.rs` |
| A stray `:` (psql variable left in) | 3 stripped, 6 raw | reject | `expr.rs` (U-syntax) |

The corpus is mostly `DO` blocks, `CREATE [OR REPLACE] FUNCTION`, `INSERT`,
`GRANT`/`REVOKE`, `SET ROLE`/`RESET ROLE`, savepoints, and `CREATE
TABLE/SCHEMA/SEQUENCE/INDEX`. pg-parser already parses all of these at
parity.

## Wave 3: file-disjoint slices

In order of units unblocked. Each slice owns the files named. A new file
needs one routing arm in `ddl/mod.rs` or `ddl/routine.rs`. Those arms touch
the same file, so land them one slice at a time, or pre-land the stubs in
one small commit.

| Slice | Files | Accept units |
| --- | --- | --- |
| W3-a COPY | `ddl/utility_copy.rs` | 284 |
| W3-b Operators, casts, transforms, languages | `ddl/routine_operator.rs`, `utility_comment.rs` (COMMENT ON OPERATOR) | 297 |
| W3-c Publications | `ddl/schema_obj_publication.rs` | 229 |
| W3-d Aggregates | `ddl/routine_aggregate.rs`, `utility_comment.rs` (COMMENT ON AGGREGATE) | 167 |
| W3-e Foreign data (servers, FDWs, user mappings, IMPORT) | `ddl/foreign.rs`, `security.rs` routing | 139 |
| W3-f Rules | `ddl/routine_rule.rs` | 131 |
| W3-g Cursors | `ddl/utility_misc.rs` | 108 |
| W3-h Statistics | `ddl/schema_obj_statistics.rs` | 95 |
| W3-i Domains and types | `ddl/schema_obj_type.rs` | 83 |
| W3-j Table gaps: EXCLUDE, partition key expressions | `ddl/table_column.rs`, `ddl/table.rs` | 49 |
| W3-k Schema and catalog: schema elements, TEXT SEARCH, COLLATION, tablespaces, SECURITY LABEL, CREATE DATABASE, ALTER LARGE OBJECT | `ddl/schema_obj.rs`, new `ddl/tablespace.rs`, `ddl/security.rs` | 81 |
| W3-l BEGIN ATOMIC | `ddl/routine_function.rs` | 9 |
| W3-m U-syntax for `:` | `expr.rs` | 0 (132 rejects become syntax errors) |
| W3-p PL/pgSQL P1 | `plpgsql/parse/conditions.rs` | P1: a different tree, so first |
| W3-q PL/pgSQL P2 to P4 | `plpgsql/envelope.rs` | 10 mismatches |
| (in flight) JSON_TABLE, XMLTABLE | `json_table.rs`, `xmltable.rs` | 122 |

Two items need a ruling before a slice: O1 (what `parse_plpgsql` should
return where the reference aborts) and D1 (it belongs to the M6 deparser).
