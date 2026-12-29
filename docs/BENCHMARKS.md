# Benchmarks

These measurements compare the public Rust APIs of `pg-parser` and `pg_query`
6.1.1, which wraps `libpg_query` 17-6.1.0 (PostgreSQL 17.4).

## Environment

| | |
| --- | --- |
| Parser and corpus revision | `a68a02702e97d4c7564e461022b5ad07eec35949` (`a68a02702`), with the benchmark applied |
| Date | 2026-12-28 |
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
| `scan` | 1591/1649 | 5977 | 279550 | 3.5113 | 12.8365 | 3.8900 | 13.9100 | 79.62 | 21.78 | 1702243 | 465625 | 3.6558 |
| `split_with_scanner` | 1591/1649 | 5977 | 279550 | 3.0445 | 5.3935 | 3.1630 | 5.7363 | 91.82 | 51.83 | 1963226 | 1108177 | 1.7716 |
| `split_with_parser` | 76/1649 | 4477 | 200870 | 10.3223 | 4.5867 | 11.1641 | 5.1613 | 19.46 | 43.79 | 433721 | 976093 | 0.4443 |
| `parse` full corpus | 4494/5977 | 4494 | 200339 | 11.8551 | 69.0580 | 12.5182 | 72.9138 | 16.90 | 2.90 | 379076 | 65076 | 5.8252 |
| `parse` SELECT/DML | 3046/3046 | 3046 | 129331 | 7.9736 | 45.9152 | 9.2221 | 53.7366 | 16.22 | 2.82 | 382011 | 66340 | 5.7584 |
| `parse` DDL | 811/811 | 811 | 43579 | 1.8042 | 7.8797 | 4.5377 | 30.3192 | 24.15 | 5.53 | 449505 | 102923 | 4.3674 |
| `parse` complex queries | 217/217 | 217 | 15721 | 0.9042 | 4.6414 | 1.1586 | 5.2211 | 17.39 | 3.39 | 239989 | 46753 | 5.1331 |
| `parse_plpgsql` | 1/1 | 1 | 503 | 0.0419 | 0.0302 | 0.0805 | 0.0408 | 12.00 | 16.68 | 23849 | 33155 | 0.7193 |
| `deparse` SELECT/DML | 3264/3266 | 3264 | 147879 | 4.5722 | 42.3632 | 5.4073 | 48.2326 | 32.34 | 3.49 | 713875 | 77048 | 9.2653 |

## PostgreSQL 17.4 regress

The stripped corpus has 222 UTF-8 files and one Windows-1252 file, which was
excluded. Three UTF-8 files failed both reference splitters during statement
preparation. The full parse row timed 44,172 of the 44,546 candidate slices.
PL/pgSQL timing uses the in-repo fixture above.

| Operation | Timed / candidate units | Statements | Input bytes | R median ms | C median ms | R p95 ms | C p95 ms | R MB/s | C MB/s | R stmts/s | C stmts/s | R/C throughput |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `scan` | 219/222 | 44556 | 3973080 | 31.0072 | 131.1026 | 35.9219 | 142.0952 | 128.13 | 30.31 | 1436957 | 339856 | 4.2281 |
| `split_with_scanner` | 219/222 | 44556 | 3973080 | 22.7555 | 48.0478 | 25.8903 | 54.1323 | 174.60 | 82.69 | 1958030 | 927326 | 2.1115 |
| `split_with_parser` | 154/222 | 25043 | 2373665 | 132.8394 | 52.4188 | 299.7588 | 111.1373 | 17.87 | 45.28 | 188521 | 477748 | 0.3946 |
| `parse` full corpus | 44172/44546 | 44172 | 3872584 | 143.2819 | 770.9036 | 203.4636 | 1083.6636 | 27.03 | 5.02 | 308287 | 57299 | 5.3803 |
| `parse` SELECT/DML | 20596/20596 | 20596 | 1696414 | 61.5675 | 346.0214 | 76.1088 | 623.6170 | 27.55 | 4.90 | 334527 | 59522 | 5.6202 |
| `parse` DDL | 14078/14078 | 14078 | 1225660 | 29.9529 | 148.7629 | 33.0386 | 172.3847 | 40.92 | 8.24 | 470004 | 94634 | 4.9666 |
| `parse` complex queries | 2211/2211 | 2211 | 455261 | 19.7231 | 105.1892 | 23.7812 | 124.8125 | 23.08 | 4.33 | 112102 | 21019 | 5.3333 |
| `parse_plpgsql` | 0/0 | 0 | 0 | — | — | — | — | — | — | — | — | — |
| `deparse` SELECT/DML | 22806/22807 | 22806 | 2151430 | 38.0519 | 242.4169 | 47.8683 | 265.4365 | 56.54 | 8.87 | 599339 | 94078 | 6.3707 |

## What the measurements show

For statements with identical trees, `pg_parser::parse` was **5.83×** as fast
in-repo and **5.38×** as fast on regress. The public `pg_query::parse` API in
6.1.1 includes three costs beyond the C parser itself.

1. Rust copies the input into a NUL-terminated `CString` and calls C through FFI.
2. C encodes the tree as protobuf. Rust decodes it with `prost`.
3. `pg_query::ParseResult::new` eagerly walks the AST for every statement on
   each successful call. It builds `HashSet`s for tables, CTE names, functions,
   and filter columns, and a `HashMap` for aliases. These collections own their
   strings. It also scans captured stderr for warning lines.

`pg_parser::parse` returns only the parsed tree. Callers analyze it on demand.
The Rust APIs also led on scan, scanner split, and deparse in both runs.

The `split_with_parser` row is the nearest core-to-core comparison of
PostgreSQL's Bison parser and `pg-parser`'s recursive-descent parser.
`libpg_query` was **2.25×** as fast in-repo and **2.53×** as fast on PG17.4
regress. The C splitter returns statement ranges and skips protobuf encoding
and eager tree analysis. `pg_parser::split_with_parser` runs the full Rust
parser, builds an owned AST, and drops it after extracting the ranges.

The C PL/pgSQL API was **1.39×** as fast on the one routine measured.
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
