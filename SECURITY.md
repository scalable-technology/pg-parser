# Security

`pg-parser` is built to parse SQL from people you do not trust. This file says
what it defends against, how to call it safely, and how to report a bug.

## Threat model

**Hostile:** the author of the SQL text given to pg-parser. They must never get: a panic, a stack overflow, or unbounded CPU or memory; acceptance of SQL that the reference rejects; or a result (tokens, statements, tree) that differs from what the reference produces for the same input. A caller such as everydb checks the tree we return, and Postgres executes its own; any difference is a security bug.
**Reference:** PostgreSQL 17 exactly as libpg_query 17-6.1.0 builds it (pg_query 6.1.1, PostgreSQL 17.4), with its whole vendored patch set in third_party/libpg_query/patches. Patches 01, 04 and 09 change which SQL is accepted. Where the reference and stock PostgreSQL 17 differ, pg-parser follows the reference, with no exception buckets.
**Out of scope:** the build machine, the toolchain and the crate's dependencies. Whoever controls them already controls the binary.

So a parser difference is a vulnerability here, not only a bug: if you check
the tree pg-parser returns and PostgreSQL runs the tree it builds itself, any
difference lets SQL past your check.

## Parsing untrusted SQL

- **Every error is a rejection.** `Error::Unsupported` means the grammar is
  not built yet. It says nothing about whether PostgreSQL accepts the input,
  so never run or trust input that returned it.
- **Bound the nesting.** `parse` stops at `ParserOptions::max_depth` levels
  (default 256) with `Error::RecursionLimit`. To lower it, call
  `pg_parser::parser::parse_with_options(sql, ParserOptions { max_depth })`.
  The parser never recurses past the bound. Each recursive path is tested to
  stop there on a 256 KiB stack in a debug build, so run the parser on a
  thread with at least that much stack. `parse_plpgsql` nests at most 256
  levels, and `deparse` at most 1024 tree edges.
- **Bound the length yourself.** There is no `max_input_len` option. The only
  built-in limit is PostgreSQL's own: input longer than `0x3ffffffd` bytes is
  `Error::Syntax`. Work and memory grow with the input, so cap the length
  before you call pg-parser.
- **NUL bytes are rejected** by every entry point, as with `pg_query`.
- **Do not validate with `split_with_scanner`.** It copies `pg_query`'s
  quirks, including dropping a statement with no keyword. Use
  `split_with_parser` or `parse`.
- **Server settings.** Token values assume libpg_query's settings:
  `standard_conforming_strings = on`, `backslash_quote = safe_encoding`, and
  the UTF8 server encoding. A server with other settings can read the same
  SQL differently. Check them before you trust a string's value.

## Memory safety

The `pg-parser` crate is `#![forbid(unsafe_code)]` and has no C code. CI
checks its dependency tree against an exact list of crate names
([`ci/pg-parser-deps.txt`](ci/pg-parser-deps.txt)) and refuses `cc`,
`bindgen`, `libc`, `prost`, `pg_query` and any `-sys` crate. The C reference
lives only in `crates/pg-parser-oracle`, which is never published.

## Fuzzing

The differential fuzzer runs pg-parser and the reference on the same input. It
fails on a panic, a different result, or input pg-parser accepts and the
reference rejects. On stable Rust:

```sh
cargo run --release -p pg-parser-oracle -- fuzz --seconds 300
cargo run --release -p pg-parser-oracle -- fuzz --seconds 60 --mode parse --seed 42
```

With `cargo-fuzz` on nightly, from `fuzz/`:

```sh
cargo +nightly fuzz run fuzz_parse
```

The oracle builds `libpg_query`, so it needs a C compiler and `libclang`. See
[fuzz/README.md](fuzz/README.md) for the modes and result buckets.

## Reporting a vulnerability

Report it privately through GitHub Security Advisories:
<https://github.com/tyrauber/pg-parser/security/advisories/new>.
Do not open a public issue.

Include the SQL input, the `pg-parser` version or commit, the entry point
(`parse`, `scan`, `split_with_parser`, `parse_plpgsql`, `deparse`), and what
the reference (`pg_query` 6.1.1) returns for the same input.

## Supported versions

| Version | Supported |
| --- | --- |
| 0.1.x | Yes |
