# pg-parser fuzzing

Two ways to fuzz `pg-parser` against the PostgreSQL 17 reference
(`libpg_query` through `pg-parser-oracle`). Both use the same engine,
`pg_parser_oracle::fuzz`, and the same checks.

## 1. Stable Rust: the built-in differential fuzzer

No extra tools, no extra dependencies. A seeded xoshiro256** generator mutates
the real corpus (`corpus/lexer`, `sql`, `plpgsql`, `negative`) and builds
adversarial shapes: deep nesting, NUL bytes, broken quotes, comments and
escapes, multi-byte UTF-8, keyword and operator swaps.

```sh
cargo run --release -p pg-parser-oracle -- fuzz --seconds 300
cargo run --release -p pg-parser-oracle -- fuzz --seconds 60 --mode parse --seed 42
```

- `--mode all|parse|scan|split|plpgsql|deparse|normalize|fingerprint`
  (default `all`; `split` is both `split_with_scanner` and
  `split_with_parser`).
- `deparse` round-trips the oracle's SELECT, INSERT, UPDATE, DELETE and MERGE
  trees through `pg_parser::deparse` and back through PG17.
- `normalize` and `fingerprint` require the exact `pg_query::normalize`
  string and the exact `pg_query::fingerprint` value and hex, and the same
  accept/reject verdict.
- `--seed <u64>`: the same seed gives the same inputs, so a failure replays.
- A progress line each second on stderr; the bucket table on stdout at the end.
- Exit 0: no failure. Exit 1: a panic, mismatch, fail-open or oracle error.
  Every distinct failure is listed with its seed, iteration, input and a
  deletion-reduced input. Exit 2: bad options.

`cargo test -p pg-parser-oracle --test fuzz_diff` runs a fixed-seed 5,004-case
campaign plus the exhaustive anti-DoS families on every test run.

## 2. Nightly: libFuzzer with coverage (`cargo-fuzz`)

This folder is its own Cargo workspace, excluded from the root one, so stable
builds and `ci/pg-parser-deps.txt` never see `libfuzzer-sys`.

```sh
cargo install cargo-fuzz
cargo +nightly fuzz run fuzz_parse
cargo +nightly fuzz run fuzz_scan -- -max_len=4096
cargo +nightly fuzz run fuzz_split corpus/fuzz_split ../corpus/sql ../corpus/negative
```

Targets: `fuzz_parse`, `fuzz_scan`, `fuzz_split`, `fuzz_plpgsql`,
`fuzz_deparse`, `fuzz_normalize`, `fuzz_fingerprint`. Pass the repo's `corpus/` folders as extra seed folders, after a
writable one: libFuzzer writes new inputs into the first folder.

Inputs over `MAX_INPUT_BYTES` (4096) are skipped, because long `+` chains abort
the C reference itself (report oj01zo). Bytes that are not UTF-8 count as
`invalid-utf8`: every pg-parser API takes `&str`.

## Buckets

| bucket | meaning | failure |
| --- | --- | --- |
| `equal` | both accept, with the same tokens, statements, tree or JSON | no |
| `rejected` | both reject, each with a verdict (the oracle's parse or split error, a NUL byte; pg-parser's syntax or lexer error) | no |
| `unsupported` | pg-parser returned `Unsupported`: a grammar gap, counted | no |
| `depth` | pg-parser hit `max_depth`, and the input is proven that deep, or both reject and pg-parser with no bound rejects too | no |
| `known-gap` | report jtlkpl: PG17 folds `- - ... - 1` into one constant; pg-parser charges a depth level per minus. Only a run of more than `max_depth` prefix signs on a numeric constant; any other premature depth limit is a `mismatch` | no |
| `not-candidate` | deparse: the oracle rejects the input, or it is not all SELECT, INSERT, UPDATE, DELETE or MERGE | no |
| `oracle-abort` | plpgsql: `CREATE FUNCTION`/`PROCEDURE` or `DO` with no `AS` string aborts the C reference (reports lnm1hs, ch02y1); pg-parser is still run, for panics | no |
| `invalid-utf8` | libFuzzer bytes that are not UTF-8 | no |
| `mismatch`, `fail-open`, `oracle-error`, `panic` | a bug | yes |

A stack overflow cannot be caught in-process. `tests/fuzz_diff.rs` parses deep
nesting in child processes on a 256 KiB stack for that reason.
