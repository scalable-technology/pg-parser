# pg-parser — Agent Instructions

`pg-parser` is a standalone, **MIT-licensed**, **100% pure-Rust PostgreSQL 17 SQL & PL/pgSQL parser, lexer, statement splitter, and deparser**, differentially verified against PostgreSQL 17's `libpg_query`.

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/ORACLE_WORKFLOW.md](docs/ORACLE_WORKFLOW.md) before making changes.

## Hard Rules

1. **`crates/pg-parser` is 100% pure Rust (`#![forbid(unsafe_code)]`, zero C deps, even in dev-deps).** `cargo check -p pg-parser --target wasm32-unknown-unknown` must pass on every commit.
2. **Oracle is ground truth:** `crates/pg-parser-oracle` (`publish = false`) runs `libpg_query` (PG17) side-by-side. Always verify new grammar/lexer/PL/pgSQL rules differentially against `libpg_query` (`cargo run -p pg-parser-oracle -- dump-ast|dump-scan|dump-plpgsql <sql>`) rather than guessing.
3. **Zero panics / fail-closed on untrusted SQL:** No `.unwrap()` or unchecked byte slicing on user input, enforce recursion depth bounds (`ParserOptions::max_depth`), and reject invalid SQL that `libpg_query` rejects.
4. **Stay inside your task's module boundary** (see `docs/ARCHITECTURE.md §2`) and work in isolated git worktrees so sibling agents can work in parallel without merge conflicts.
5. **Public-release hygiene:** MIT licensed, no secrets, no internal hostnames, no private repo fixtures committed to `origin`.

## Verification Commands (All Must Pass)

```bash
cargo fmt --all -- --check
cargo test -p pg-parser --all-targets
cargo check -p pg-parser --target wasm32-unknown-unknown
cargo test -p pg-parser-oracle
```

CI runs on GitHub Actions (`.github/workflows/ci.yml` and `.github/workflows/release.yml`).
