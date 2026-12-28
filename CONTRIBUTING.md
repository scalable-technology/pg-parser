# Contributing

Thanks for helping. `pg-parser` has one standard: it must give the same answer
as PostgreSQL 17 (libpg_query 17-6.1.0, `pg_query` 6.1.1) for every input. Read
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/ORACLE_WORKFLOW.md](docs/ORACLE_WORKFLOW.md) before you change code.

## Rules for `crates/pg-parser`

- No `unsafe`. The crate keeps `#![forbid(unsafe_code)]`.
- No C, and no crate that builds or links C (`cc`, `bindgen`, `libc`,
  `pg_query`, `prost`, any `-sys` crate), not even as a dev-dependency.
- No panic on any input. No `.unwrap()` or unchecked index on user SQL. Every
  recursive path goes through the depth guard (`ParserOptions::max_depth`).
- Reject everything the reference rejects. An input pg-parser cannot handle yet
  returns `Error::Unsupported`, never a partial or guessed tree.
- It must build for `wasm32-unknown-unknown`.

## The oracle workflow

Never guess PostgreSQL's behaviour. Ask the reference:

```sh
cargo run -p pg-parser-oracle -- dump-scan "SELECT 1::int4"
cargo run -p pg-parser-oracle -- dump-ast "SELECT a FROM t WHERE a = \$1"
cargo run -p pg-parser-oracle -- dump-plpgsql "CREATE FUNCTION f() RETURNS int AS \$\$ BEGIN RETURN 1; END \$\$ LANGUAGE plpgsql"
```

Then add the SQL to `corpus/` and compare:

```sh
cargo run -p pg-parser-oracle -- check --mode parse corpus/sql/core_select.sql
cargo run -p pg-parser-oracle -- check --mode parse --baseline corpus/parse-unsupported.txt corpus/
```

`corpus/parse-unsupported.txt` holds the exact count of `Unsupported` units.
A change that makes statements parse lowers it in the same commit. A change
that adds corpus files updates it too. See the oracle workflow doc for the
result buckets.

The oracle builds `libpg_query`, so it needs a C compiler and `libclang`.
`pg-parser` itself needs neither.

### Generated code

`crates/pg-parser-codegen` generates the tree types, the keyword table, the
node walkers and the oracle's converters from `pg_query.proto`. Do not edit
generated files by hand. Change the generator, then run:

```sh
cargo run -p pg-parser-codegen
```

CI fails if the committed files differ from the generator's output.

## Before you open a pull request

Run these. CI runs the same checks.

```sh
cargo fmt --all -- --check
cargo clippy -p pg-parser --all-targets -- -D warnings
cargo test -p pg-parser --all-targets
cargo test -p pg-parser --no-default-features --all-targets
cargo test -p pg-parser --doc
cargo test -p pg-parser --no-default-features --doc
RUSTDOCFLAGS="-D warnings" cargo doc -p pg-parser --no-deps
cargo check -p pg-parser --target wasm32-unknown-unknown
cargo check -p pg-parser --no-default-features --target wasm32-unknown-unknown
cargo test -p pg-parser-codegen && cargo run -p pg-parser-codegen && git diff --exit-code
cargo test -p pg-parser-oracle
cargo run -p pg-parser-oracle -- check --mode parse --baseline corpus/parse-unsupported.txt corpus/
```

The dependency check compares `pg-parser`'s crate names with
[`ci/pg-parser-deps.txt`](ci/pg-parser-deps.txt). A new dependency fails it
until a reviewed commit updates the list:

```sh
cargo tree -p pg-parser --all-features --target all -e normal,build,dev --prefix none --format '{p}' \
  | awk '{print $1}' | LC_ALL=C sort -u | diff -u ci/pg-parser-deps.txt -
```

The library builds on Rust 1.83 (`rust-version`). Its tests need a newer
stable compiler.

## Pull requests

- One change per pull request, small enough to review from its diff.
- Tests first. Show the test fail without the change.
- Every new grammar form comes with corpus SQL that the oracle checks, and
  with invalid neighbours that both parsers must reject.
- Every new recursive path comes with a depth test.
- Say in the description what the oracle reported (for example
  `parse: equal=N unsupported=M mismatch=0 fail-open=0`).

## Test data

Commit only SQL you have the right to publish: your own, PostgreSQL's
regression suite, or other openly licensed sources, with the source named.
Never commit SQL from private projects, customer schemas, credentials or
internal hostnames. To test against a private corpus, run the oracle on your
local checkout and keep the files out of this repository:

```sh
cargo run -p pg-parser-oracle -- check --mode parse path/to/your/sql
```

## Security bugs

Do not open a public issue. See [SECURITY.md](SECURITY.md).

## License

By contributing, you agree that your contribution is licensed under the
[MIT License](LICENSE).
