# pg-parser — Agent Instructions (Claude & Codex)

`pg-parser` is a standalone, **MIT-licensed**, **100% pure-Rust PostgreSQL 17 SQL & PL/pgSQL parser, lexer, statement splitter, and deparser**, differentially verified against PostgreSQL 17's `libpg_query`.

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/ORACLE_WORKFLOW.md](docs/ORACLE_WORKFLOW.md) before editing code.

## Non-Negotiable Invariants

1. **Zero C / Zero `unsafe` in `crates/pg-parser`:**
   - `crates/pg-parser` MUST keep `#![forbid(unsafe_code)]`.
   - `crates/pg-parser` MUST NEVER depend on `pg_query`, `cc`, `bindgen`, `libc`, or any C crate — not even in `[dev-dependencies]`.
   - `cargo check -p pg-parser --target wasm32-unknown-unknown` MUST pass on every commit.
2. **Oracle-Driven Truth (`crates/pg-parser-oracle`):**
   - `libpg_query` (PostgreSQL 17) lives ONLY inside `crates/pg-parser-oracle` (`publish = false`).
   - Never guess PostgreSQL 17 lexical, precedence, AST, or PL/pgSQL edge cases. Inspect `libpg_query` via `cargo run -p pg-parser-oracle -- dump-ast|dump-scan|dump-plpgsql <sql>` and assert differential parity.
3. **Zero Panics on Untrusted Input:**
   - Never `.unwrap()` or index unchecked byte offsets on user SQL.
   - Always guard recursive functions with `self.enter()?` / `self.leave()` (`ParserOptions::max_depth`).
   - Invalid SQL rejected by `libpg_query` MUST also be rejected by `pg-parser` (fail-closed).
4. **Parallel-Safe Module Boundaries:**
   - Keep changes scoped to the file(s) owned by your claimed task (see module ownership map in `docs/ARCHITECTURE.md §2`).
   - Work in isolated git worktrees, keep `main` clean, and never commit secrets, internal hostnames, or private fixtures.

## Required Verification Before Offering / Closing a Task

```bash
cargo fmt --all -- --check
cargo test -p pg-parser --all-targets
cargo check -p pg-parser --target wasm32-unknown-unknown
cargo test -p pg-parser-oracle
```

CI runs on GitHub Actions (`.github/workflows/ci.yml` and `.github/workflows/release.yml`).

## Workflow

- Keep PRs focused and record concrete oracle parity counts (`scan=X/Y`, `split=X/Y`, `parse=X/Y`) in PR descriptions; never mark work done without running the verification commands above.
