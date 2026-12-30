# PostgreSQL 17.4 regress baseline

In v0.1.0, pg-parser reached **100.000% SQL parse parity** with libpg_query
17-6.1.0 (`pg_query` 6.1.1, PostgreSQL 17.4) on 222 UTF-8 regression SQL
files after stripping psql commands and COPY data.

| Check | Equal | Unsupported | Mismatch | Fail-open |
| --- | ---: | ---: | ---: | ---: |
| CLI parse units | 25,392 / 25,392 | 0 | 0 | 0 |
| Statement-level parse, oracle-accepted units | 44,209 / 44,209 | 0 | 0 | 0 |
| Deparse round-trip (SELECT/DML + table/schema DDL + routine/security/utility DDL) | 44,205 / 44,205 | 0 | 0 | 0 |

Equal parse trees include source positions. The CLI count also includes
units that both parsers rejected. The statement-level inventory checks
individual statements inside files with deliberate syntax errors.

In v0.2.0, `deparse` covers all 112 PostgreSQL 17.4 statement kinds
(`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `MERGE`, plus 107 DDL and utility
statement kinds), round-tripping 22,807/22,807 SELECT/DML statements,
10,463/10,463 table/schema DDL statements, and 10,935/10,935 routine/security/
utility statements (157/157 whole valid regress files, 0 failures). PL/pgSQL
and deparse use separate oracle checks.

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

The baseline excludes `collate.windows.win1252.sql` because the parser takes
UTF-8 `&str` input. The upstream manifest still covers all 223 files.

## Reproduce

From the repository root, fetch and strip the corpus, then run the CLI parse check.

```bash
scripts/fetch-pg17-regress.sh fetch
scripts/fetch-pg17-regress.sh strip \
  .cache/pg17-regress/REL_17_4/src/test/regress/sql \
  .cache/pg17-regress/REL_17_4/stripped

unset CARGO_TARGET_DIR DOCS_RS RUSTC_WRAPPER
export RUSTC_WRAPPER="" CARGO_TARGET_DIR="$PWD/target.noindex"
find .cache/pg17-regress/REL_17_4/stripped -name '*.sql' \
  ! -name collate.windows.win1252.sql \
  -exec cargo run --release -p pg-parser-oracle -- check --mode parse {} +
```

The sweep runs all modes on raw and stripped files and writes logs under
`.cache/pg17-regress/logs/`. The inventory reports per-statement buckets.

```bash
scripts/fetch-pg17-regress.sh sweep
scripts/fetch-pg17-regress.sh inventory .cache/pg17-regress/REL_17_4/stripped > stripped.tsv
```

The sweep runs PL/pgSQL mode one file per process. The reference can abort
on a routine with a SQL body and no `AS` source string. The inventory
marks those units as `oracle-abort`.

### The psql filter (`stripped` pass)

The regress files are psql scripts. The line-based filter in
`scripts/fetch-pg17-regress.sh` prepares them for the oracle.

1. Drop lines that start with a psql metacommand after leading whitespace.
   Retain SQL from both branches of `\if`.
2. Replace `\;` and trailing execution commands such as `\g` with `;`.
3. Remove data after `COPY ... FROM stdin` or `\copy ... FROM stdin` when
   its `\.` terminator comes before the next `FROM stdin`.

The filter leaves psql variables such as `:var` and `:'var'` in place.
The oracle rejects those fragments as SQL.

### CLI units and statement-level units

`check --mode parse` uses `pg_query::split_with_parser`. If the oracle
cannot split the file, the CLI compares the whole file as one unit.
For example, a deliberate syntax error in `errors.sql` can make the CLI
count the whole file as one equal rejected unit.

The inventory also uses `pg_query::split_with_scanner` on those files to
compare their statements individually. It reports the resulting parse,
PL/pgSQL, and deparse buckets by oracle verdict. The script builds the
inventory helper in `.cache/`.

## Earlier baseline

The initial sweep at `22344b248` measured 24,791 equal CLI parse units and
601 unsupported on the stripped corpus. At statement level, 1,794 of the
44,209 oracle-accepted units were unsupported. That inventory guided the
work on COPY, cursors, foreign data, routines, and catalog statements
before v0.1.0.
