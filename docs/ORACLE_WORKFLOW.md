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

## `check --mode parse`: Buckets and the Unsupported Baseline

"Rejected by both" passes even with no grammar at all, so `--mode parse` does
not print one pass count. It sorts every **unit** into a bucket:

- A **unit** is one statement: if `pg_query::split_with_parser(block)` succeeds
  with at least one statement, each statement's text is a unit, and both
  parsers parse that same text. Otherwise (the oracle rejects the block, or it
  holds only comments and `;`) the whole block is one unit. A `.sql` file is one
  block; an `.slt` file gives one block per record.
- Buckets (`pg_parser_oracle::classify`, checked in this order):

| Bucket | When | Fails the run |
| --- | --- | --- |
| `oracle-error` | pg_query failed without a PostgreSQL verdict (any error but `Error::Parse`, e.g. `Error decoding result`) | yes |
| `unsupported` | pg-parser returned `Error::Unsupported` (grammar not built), whatever the oracle did | only via the baseline |
| `depth` | pg-parser returned `Error::RecursionLimit`, and the oracle rejects, or its tree nests more `Node`s than `ParserOptions::default().max_depth`, or the unit's brackets (`(` `)` `[` `]` from `pg_query::scan` tokens) nest deeper than it. Parentheses make no `Node`, so deep parens are a shallow tree. | no |
| `equal` | both accept with exactly equal trees ([`compare_trees`](#exact-comparisons-no-normalizer)), or both reject (pg-parser with a syntax or lexer error) | no |
| `mismatch` | trees differ; or the oracle accepts and pg-parser rejects (a syntax/lexer error, or `RecursionLimit` on a tree and brackets no deeper than the bound) | yes |
| `fail-open` | the oracle rejects and pg-parser accepts: the worst bucket | yes |

Output is one summary line plus one `ERR [parse] <bucket> <file[:line]> unit <i>: <detail>`
line per failing unit:

```text
oracle[parse]: equal=58 unsupported=22 mismatch=0 fail-open=0 depth=0 oracle-error=0 (80 units, 65 files, 0 skipped records)
```

The run exits 1 if `mismatch + fail-open + oracle-error > 0`.

**The baseline.** `--baseline <file>` names a file with one integer. The run
exits 1 unless `unsupported` equals it exactly, and prints
`unsupported=U but baseline=B: update <file>`. CI runs:

```bash
cargo run -p pg-parser-oracle -- check --mode parse --baseline corpus/parse-unsupported.txt corpus/
```

So every grammar slice lowers `corpus/parse-unsupported.txt` in the same commit
that makes statements parse, and the count can never drift up unnoticed. A
slice that adds corpus files updates it too. Without `--baseline` there is no
ratchet (use that for external corpora).

## Running Against External Real-World Corpora (Local Checkouts)

Never commit private external repos into `pg-parser`. Run the oracle CLI directly against local paths:
```bash
# Example: benchmark lexer/splitter/parser against everydb SLT suite or everyschema/src/model.sql
cargo run -p pg-parser-oracle -- check --mode split ../everydb/crates/everydb-core/tests/slt
```
