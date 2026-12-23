# Differential Oracle Workflow (for Claude & Codex)

`libpg_query` (PostgreSQL 17) is the **ground-truth specification** for `pg-parser`. Never guess PostgreSQL grammar edge cases — ask the oracle.

## The Tight Development Loop

For every task you claim:

1. **Read the task's `check` condition** and identify which grammar domain / file you own (see `docs/ARCHITECTURE.md §2`).
2. **Add representative SQL cases first** to `corpus/` (both valid statements AND invalid/edge-case syntax) and verify how `libpg_query` parses them using `pg-parser-oracle`:
   ```bash
   # Inspect exact libpg_query tokens or AST JSON for any SQL snippet:
   cargo run -p pg-parser-oracle -- dump-scan "SELECT 1::int4"
   cargo run -p pg-parser-oracle -- dump-ast "SELECT a, b FROM t WHERE a = $1"
   cargo run -p pg-parser-oracle -- dump-plpgsql "CREATE FUNCTION f() RETURNS INT AS \$\$ BEGIN RETURN 1; END; \$\$ LANGUAGE plpgsql"
   ```
3. **Run the differential oracle** against the corpus to see the exact failing diffs:
   ```bash
   cargo run -p pg-parser-oracle -- check --mode scan corpus/lexer
   cargo run -p pg-parser-oracle -- check --mode split corpus/sql
   cargo run -p pg-parser-oracle -- check --mode parse corpus/sql/core_select.sql
   cargo run -p pg-parser-oracle -- check --mode plpgsql corpus/plpgsql
   cargo run -p pg-parser-oracle -- check --mode deparse corpus/sql/core_select.sql
   ```
4. **Implement in `crates/pg-parser`** (strictly pure Rust, `#![forbid(unsafe_code)]`, zero `.unwrap()` on untrusted input, recursion guard enforced).
5. **Verify all three gates before marking done:**
   ```bash
   cargo fmt --all -- --check
   cargo test -p pg-parser --all-targets
   cargo check -p pg-parser --target wasm32-unknown-unknown
   cargo test -p pg-parser-oracle
   ```

## Exact Comparisons (no normalizer)

`pg-parser`'s output types are isomorphic to `pg_query`'s (`docs/ARCHITECTURE.md`, Decision 1),
so `crates/pg-parser-oracle` compares them by **exact equality**:
- `scan`: `version` and every `ScanToken` field (`start`, `end`, `token`, `keyword_kind`).
- `split_with_scanner` / `split_with_parser`: every statement string, untrimmed.
- `parse`: the whole tree, `location` fields included. There is no `--ignore-locations`.
- A statement that `libpg_query` **rejects** MUST ALSO be rejected by `pg-parser` (fail-closed parity).

If a comparison seems to need normalizing, the output type is wrong: fix the type, never the comparison.

## Running Against External Real-World Corpora (Local Checkouts)

Never commit private external repos into `pg-parser`. Run the oracle CLI directly against local paths:
```bash
# Example: benchmark lexer/splitter/parser against everydb SLT suite or everyschema/src/model.sql
cargo run -p pg-parser-oracle -- check --mode split ../everydb/crates/everydb-core/tests/slt
```
