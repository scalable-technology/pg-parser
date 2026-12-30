# Benchmarks

These measurements compare the public Rust APIs of `pg-parser` and `pg_query`
6.1.1, which wraps `libpg_query` 17-6.1.0 (PostgreSQL 17.4).

## Environment

| | |
| --- | --- |
| Parser and corpus revision | `v0.2.0` integration (`goal/pg-parser-v020`) |
| Date | 2026-12-30 |
| Machine | MacBook Air (`Mac17,4`), Apple M5, 4 performance cores, 6 efficiency cores, 32 GiB RAM |
| OS | macOS 26.6.2 (25G83), arm64 |
| Rust | `rustc 1.100.0 (0ef1bc386 2026-11-09)` |
| C compiler | Apple clang 21.0.0 (`clang-2100.1.1.101`) |
| Oracle dependencies | `pg_query = "=6.1.1"`, `prost` resolved to 0.13.5 |

## Reproduce

Run from the repository root with Rust, a C compiler, and libclang installed.
The first build resolves workspace dependencies; the workspace does not track
a lockfile.

```sh
unset CARGO_TARGET_DIR DOCS_RS RUSTC_WRAPPER
export RUSTC_WRAPPER="" CARGO_TARGET_DIR="$PWD/target.noindex"
cargo build --release -p pg-parser-oracle
target.noindex/release/pg-parser-oracle bench --iterations 20 --warmup 2 --mode all corpus/

scripts/fetch-pg17-regress.sh fetch
scripts/fetch-pg17-regress.sh strip \
  .cache/pg17-regress/REL_17_4/src/test/regress/sql \
  .cache/pg17-regress/REL_17_4/stripped
target.noindex/release/pg-parser-oracle bench --iterations 20 --warmup 2 --mode all \
  .cache/pg17-regress/REL_17_4/stripped
```

The fetch script checks the upstream revision and SQL file manifest. For
details on the psql filter and differential tests, see the
[regress baseline](PG17_REGRESS_BASELINE.md).

## Method

- Both APIs must succeed on a unit to enter the timing set. Each split
  benchmark also requires identical output slices from both libraries. The
  tables show timed units and candidates for each row.
- `scan` and both split modes call each API once per file per pass. Scan
  statement counts come from the reference scanner splitter and are estimates.
  The split rows count the returned slices. The in-repo corpus includes
  negative tests, some of which still scan or split successfully.
- The other modes use individual statements. The reference parser splitter
  supplies the slices, with the reference scanner splitter as a fallback when
  the file fails to parse. If both fail, the whole file is excluded from
  statement modes. Every `parse` row requires one reference statement, success
  on both sides, and exact abstract syntax tree (AST) equality after converting
  the oracle tree, including source positions as in `check` mode. Complex
  queries include `MERGE` and SELECT/DML trees with a CTE, join, subquery,
  window, or set operation. DDL uses the
  leading keyword (`CREATE`, `ALTER`, `DROP`, `COMMENT`, `GRANT`, `REVOKE`, or
  `TRUNCATE`). Other SQL contributes to the full corpus row.
- `parse_plpgsql` measures routine-bearing slices in `corpus/plpgsql/`.
  Routines without a source string are excluded because the C API asserts on
  them. `deparse` uses equivalent prebuilt trees from the reference parse of
  SELECT and DML. Its byte denominator uses the original SQL text.
- Each round runs both libraries serially, alternating which goes first.
  Small workloads repeat the same pass until a round has at least 256 calls
  per library. Latency is normalized to one pass through the row's workload.
  The p95 uses nearest rank. Median throughput divides the input bytes or
  statement count by median latency. One MB is 1,000,000 bytes. The throughput
  ratio divides the unrounded C median by the unrounded Rust median.
- Input loading, corpus preparation, and API success and equality checks
  happen outside the timer. The timer includes each public API call and
  disposal of its result. A release rerun with the AST check confirmed that
  the published 20-round measurements use the same parse inputs.

## In-repo corpus

Of 1,649 UTF-8 files, 58 failed both reference splitters during statement
preparation. The PL/pgSQL row measures the single checked-in routine.
In both tables, R is `pg-parser` and C is `pg_query`.

| Operation | Timed / candidate units | Statements | Input bytes | R median ms | C median ms | R p95 ms | C p95 ms | R MB/s | C MB/s | R stmts/s | C stmts/s | R/C throughput |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `scan` | 1591/1649 | 5977 | 279550 | 1.5164 | 6.8475 | 1.5620 | 6.9632 | 184.36 | 40.83 | 3941692 | 872876 | 4.5158 |
| `split_with_scanner` | 1591/1649 | 5977 | 279550 | 1.2616 | 2.8038 | 1.3081 | 2.8776 | 221.58 | 99.70 | 4737620 | 2131740 | 2.2224 |
| `split_with_parser` | 76/1649 | 4477 | 200870 | 4.0553 | 2.1881 | 4.1200 | 2.2936 | 49.53 | 91.80 | 1103981 | 2046059 | 0.5396 |
| `parse` full corpus | 4494/5977 | 4494 | 200339 | 4.8788 | 29.0794 | 5.3019 | 30.0481 | 41.06 | 6.89 | 921126 | 154543 | 5.9603 |
| `parse` SELECT/DML | 3046/3046 | 3046 | 129331 | 3.4754 | 22.1210 | 3.5645 | 22.5092 | 37.21 | 5.85 | 876437 | 137697 | 6.3650 |
| `parse` DDL | 811/811 | 811 | 43579 | 0.6246 | 3.3626 | 0.7018 | 3.4488 | 69.77 | 12.96 | 1298465 | 241185 | 5.3837 |
| `parse` complex queries | 217/217 | 217 | 15721 | 0.3986 | 2.4095 | 0.4476 | 2.4852 | 39.45 | 6.52 | 544471 | 90061 | 6.0456 |
| `parse_plpgsql` | 1/1 | 1 | 503 | 0.0197 | 0.0152 | 0.0202 | 0.0154 | 25.47 | 33.15 | 50646 | 65896 | 0.7686 |
| `deparse` SELECT/DML | 3266/3266 | 3266 | 148064 | 2.4525 | 24.3430 | 3.0503 | 24.5654 | 60.37 | 6.08 | 1331725 | 134166 | 9.9260 |

## PostgreSQL 17.4 regress

The stripped corpus has 222 UTF-8 files and one Windows-1252 file, which was
excluded. Three UTF-8 files failed both reference splitters during statement
preparation. The full parse row timed all 44,209 oracle-accepted statements.
PL/pgSQL timing uses the in-repo fixture above.

| Operation | Timed / candidate units | Statements | Input bytes | R median ms | C median ms | R p95 ms | C p95 ms | R MB/s | C MB/s | R stmts/s | C stmts/s | R/C throughput |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `scan` | 219/222 | 44556 | 3973080 | 13.1156 | 65.0778 | 13.2130 | 68.7291 | 302.93 | 61.05 | 3397175 | 684658 | 4.9619 |
| `split_with_scanner` | 219/222 | 44556 | 3973080 | 11.2444 | 29.8221 | 11.3336 | 30.9576 | 353.34 | 133.23 | 3962507 | 1494062 | 2.6522 |
| `split_with_parser` | 157/222 | 25327 | 2394109 | 29.0673 | 16.1178 | 39.3288 | 23.8501 | 82.36 | 148.54 | 871323 | 1571373 | 0.5545 |
| `parse` full corpus | 44209/44546 | 44209 | 3876612 | 52.1971 | 296.4057 | 60.6998 | 304.7255 | 74.27 | 13.08 | 846963 | 149150 | 5.6786 |
| `parse` SELECT/DML | 20596/20596 | 20596 | 1696414 | 24.3236 | 139.7915 | 24.9588 | 156.0190 | 69.74 | 12.14 | 846751 | 147334 | 5.7472 |
| `parse` DDL | 14115/14115 | 14115 | 1229688 | 12.3700 | 66.7498 | 12.4975 | 68.5436 | 99.41 | 18.42 | 1141063 | 211461 | 5.3961 |
| `parse` complex queries | 2211/2211 | 2211 | 455261 | 8.1814 | 47.5391 | 9.7011 | 48.3807 | 55.65 | 9.58 | 270246 | 46509 | 5.8106 |
| `parse_plpgsql` | 0/0 | 0 | 0 | — | — | — | — | — | — | — | — | — |
| `deparse` SELECT/DML | 22807/22807 | 22807 | 2151675 | 21.5595 | 126.2652 | 21.8310 | 127.2078 | 99.80 | 17.04 | 1057865 | 180628 | 5.8566 |

## What the measurements show

For statements with identical trees, `pg_parser::parse` was **5.96×** as fast
in-repo and **5.68×** as fast on regress. The public `pg_query::parse` API in
6.1.1 includes three costs beyond the C parser itself.

1. Rust copies the input into a NUL-terminated `CString` and calls C through FFI.
2. C encodes the tree as protobuf. Rust decodes it with `prost`.
3. `pg_query::ParseResult::new` eagerly walks the AST for every statement on
   each successful call. It builds `HashSet`s for tables, CTE names, functions,
   and filter columns, and a `HashMap` for aliases. These collections own their
   strings. It also scans captured stderr for warning lines.

`pg_parser::parse` returns only the parsed tree. Callers analyze it on demand.
The Rust APIs also led on scan (4.96× regress), scanner split (2.65× regress),
and deparse (5.86× regress, 9.93× in-repo) in both runs.

The `split_with_parser` row is the nearest core-to-core comparison of
PostgreSQL's Bison parser and `pg-parser`'s recursive-descent parser.
`libpg_query` was **1.85×** as fast in-repo and **1.80×** as fast on PG17.4
regress (down from 2.53× in v0.1.0). The C splitter returns statement ranges
and skips protobuf encoding and eager tree analysis. `pg_parser::split_with_parser`
streams each statement through the full Rust parser and drops each statement
tree immediately after recording its span.

The C PL/pgSQL API was **1.30×** as fast on the one routine measured.
`pg-parser` returns JSON text, and `pg_query` returns a decoded JSON value.
This fixture is too small to establish a general PL/pgSQL performance trend.

## Linked Wasm release size

These are byte counts for a linked `cdylib` targeting `wasm32-unknown-unknown`.
The release build uses `opt-level = "s"`, LTO, and symbol stripping. The module
exports `parse(ptr, len)`, which accepts UTF-8 SQL in linear memory and returns
the statement count or `-1` on error. The sizes cover this parse-only interface.

| `pg-parser` features | Raw `.wasm` bytes | `gzip -9 -n` bytes |
| --- | ---: | ---: |
| Default (`serde,deparse,plpgsql`) | 1,290,180 | 337,376 |
| `--no-default-features` | 1,382,101 | 345,234 |
| `--no-default-features --features deparse` | 1,352,977 | 341,907 |

The default profile produced the smallest artifact with rustc 1.100.0
(`0ef1bc386`). The parse-only interface lets the linker discard unused
code. Measure the exports and feature profile your application uses to
determine its linked size.

Run from the repository root with Python 3 and gzip. The script builds all
three profiles in a temporary directory under `/tmp` and removes it on exit.

```sh
rustup target add wasm32-unknown-unknown
python3 - <<'PY'
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

pg_parser_crate = json.dumps(str(Path.cwd() / "crates/pg-parser"), ensure_ascii=False)
with TemporaryDirectory(prefix="pg-parser-wasm.", dir="/tmp") as work:
    root = Path(work)
    (root / "src").mkdir()
    (root / "Cargo.toml").write_text(f"""\
[package]
name = "pg-parser-wasm-size"
version = "0.0.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[features]
default = ["pg-parser/default"]
deparse = ["pg-parser/deparse"]

[dependencies]
pg-parser = {{ path = {pg_parser_crate}, default-features = false }}

[profile.release]
opt-level = "s"
lto = true
strip = true
""")
    (root / "src/lib.rs").write_text("""\
/// Returns the statement count, or -1 for invalid UTF-8 or SQL.
///
/// # Safety
/// `ptr` must be non-null and point to `len` initialized bytes in one
/// Wasm allocation. `len` must fit in an `isize`. The bytes must remain
/// valid and unchanged during the call.
#[no_mangle]
pub unsafe extern "C" fn parse(ptr: *const u8, len: usize) -> i32 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Ok(sql) = std::str::from_utf8(bytes) else {
        return -1;
    };
    pg_parser::parse(sql).map_or(-1, |parsed| parsed.protobuf.stmts.len() as i32)
}
""")
    env = os.environ.copy()
    env.pop("CARGO_TARGET_DIR", None)
    env.pop("DOCS_RS", None)
    env.pop("RUSTC_WRAPPER", None)
    target = root / "target.noindex"
    env.update(RUSTC_WRAPPER="", CARGO_TARGET_DIR=str(target))
    wasm = target / "wasm32-unknown-unknown/release/pg_parser_wasm_size.wasm"
    profiles = (
        ("default", []),
        ("no default features", ["--no-default-features"]),
        ("deparse only", ["--no-default-features", "--features", "deparse"]),
    )
    for profile, features in profiles:
        subprocess.run(
            ["cargo", "build", "--release", "--target", "wasm32-unknown-unknown", *features],
            cwd=root, env=env, check=True,
        )
        with wasm.open("rb") as module:
            compressed = subprocess.check_output(["gzip", "-9", "-n"], stdin=module)
        print(profile, wasm.stat().st_size, len(compressed), flush=True)
PY
```
