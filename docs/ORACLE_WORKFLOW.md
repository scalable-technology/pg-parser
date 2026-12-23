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

## Normalizing AST Comparisons

When comparing `pg-parser` AST against `libpg_query` protobuf JSON in `crates/pg-parser-oracle`:
- Default mode compares **accept/reject parity + normalized structural AST** (exact node kinds, operator names, identifiers, types, clauses, flags, and child ordering).
- Byte `location` fields may be normalized (`--ignore-locations` in early milestones, then exact byte-offset parity enforced in Milestone 7 hardening).
- A statement that `libpg_query` **rejects** MUST ALSO be rejected by `pg-parser` (fail-closed parity).

## Running Against External Real-World Corpora (Local Checkouts)

Never commit private external repos into `pg-parser`. Run the oracle CLI directly against local paths:
```bash
# Example: benchmark lexer/splitter/parser against everydb SLT suite or everyschema/src/model.sql
cargo run -p pg-parser-oracle -- check --mode split ../everydb/crates/everydb-core/tests/slt
```
