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
  statement modes. The `parse` full corpus row covers every slice that yields
  one reference statement and parses on both sides. The category rows group
  those shared successes. Complex queries include `MERGE` and SELECT/DML
  trees with a CTE, join, subquery, window, or set operation. DDL uses the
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
- Input loading, corpus preparation, and API success checks happen outside
  the timer. The timer includes each public API call and disposal of its
  result. Round latencies describe this single machine and these workloads.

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

- For statements both parsers accepted, Rust was **5.83×** as fast on the in-repo
  corpus and **5.38×** as fast on regress. Rust also led on scan, scanner split,
  and deparse in both runs. The C wrapper crosses the FFI boundary and decodes
  protobuf for scan and parse. Its deparse API encodes the tree before passing
  it to C. The Rust APIs work directly with Rust data structures.
- The C parser-based splitter was **2.25×** as fast in-repo and **2.53×** as
  fast on regress. It uses PostgreSQL's Bison-generated parser and returns
  ranges without producing a serialized tree. Rust's splitter runs the full
  Rust parser, builds an owned AST, and drops it after extracting the ranges.
- The C PL/pgSQL API was **1.39×** as fast on the one routine measured.
  `pg-parser` returns JSON text, and `pg_query` returns a decoded JSON value.
  This fixture is too small to establish a general PL/pgSQL performance trend.

## WASM release library size

The builds target `wasm32-unknown-unknown`. The sizes below are exact byte
counts for Cargo's `libpg_parser.rlib` archive, including its Rust metadata.
A linked application's size depends on which APIs it uses and its link flags.

| Features | `libpg_parser.rlib` bytes |
| --- | ---: |
| Default (`serde`) | 36,957,928 |
| `--no-default-features` | 16,431,844 |

```sh
rustup target add wasm32-unknown-unknown
unset CARGO_TARGET_DIR DOCS_RS RUSTC_WRAPPER
export RUSTC_WRAPPER="" CARGO_TARGET_DIR="$PWD/target.noindex"
cargo build -p pg-parser --target wasm32-unknown-unknown --release
wc -c < target.noindex/wasm32-unknown-unknown/release/libpg_parser.rlib
cargo build -p pg-parser --target wasm32-unknown-unknown --release --no-default-features
wc -c < target.noindex/wasm32-unknown-unknown/release/libpg_parser.rlib
```
