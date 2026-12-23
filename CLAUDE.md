# pg-parser — Engineering Conventions

## Non-Negotiable Invariants

1. **Zero C / Zero `unsafe` in `crates/pg-parser`:**
   - `crates/pg-parser` MUST remain 100% pure Rust with `#![forbid(unsafe_code)]`.
   - `crates/pg-parser` MUST NEVER depend on `pg_query`, `cc`, `bindgen`, `libc`, or any C library — not even in `[dev-dependencies]`.
   - `cargo check -p pg-parser --target wasm32-unknown-unknown` MUST always pass with zero warnings.
2. **PostgreSQL 17 Ground Truth (`crates/pg-parser-oracle`):**
   - `libpg_query` (PostgreSQL 17) is the oracle, isolated strictly inside `crates/pg-parser-oracle` (`publish = false`).
   - Every lexer rule, keyword classification (`Unreserved` / `ColName` / `TypeFuncName` / `Reserved`), operator precedence level, SQL grammar production, and PL/pgSQL construct is verified differentially against `libpg_query` — never by guesswork.
3. **Zero Panics on Untrusted Input:**
   - Malformed, deeply nested, truncated, or adversarial SQL MUST return `Err(pg_parser::Error)` cleanly (never stack-overflow or panic). Enforce explicit recursion-depth limits.
4. **Always Release-Ready:**
   - MIT licensed (`LICENSE` + `Cargo.toml`), clean public rustdoc, zero internal hostnames or secrets anywhere in the repo.
   - CI runs on `everybuild` (`everybuild.yml`), keeping GitHub Actions compute at \$0.
