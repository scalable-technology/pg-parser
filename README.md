# pg-parser

A 100% pure-Rust **PostgreSQL 17** SQL & PL/pgSQL parser, lexer, statement splitter, and deparser — differentially verified against `libpg_query`.

## Why `pg-parser`?

Today, every faithful PostgreSQL parser in Rust (`pg_query`, `pg_parse`, `postgres-parser`, `libpg_query-sys`) wraps ~200,000 lines of C extracted from PostgreSQL (`libpg_query`). That C dependency forces:

- `libclang` / `bindgen` headaches on static `musl` and cross-compiled targets (`linux-arm64`, `darwin-arm64`)
- Emscripten + two-module bridges + Wasm Exception Handling for `sigsetjmp`/`siglongjmp` on `wasm32-unknown-unknown`
- Apple SDK / Xcode dependencies just to compile static libraries for iOS (`aarch64-apple-ios`)
- Protobuf serialize/deserialize overhead on every query and C memory-safety / `abort()` exposure on untrusted SQL

**`pg-parser` eliminates all of it:**

- **Zero C code, zero `build.rs` C compilation, zero `libclang`, zero `unsafe`** in the `pg-parser` crate.
- **Compiles anywhere Rust compiles:** `x86_64` / `aarch64` Linux (glibc & static musl), macOS, Windows, `wasm32-unknown-unknown`, iOS, Android.
- **Built for PostgreSQL 17 semantics first** — not a lowest-common-denominator multi-dialect SQL parser.
- **Differentially verified against `libpg_query` (PG 17):** `crates/pg-parser-oracle` (dev-only, never linked into `pg-parser`) runs `pg-parser` side-by-side against real PostgreSQL 17's parser across the PG17 regression corpus and real-world SQL/PL/pgSQL suites.

## Planned Public API

```rust
// Same names and types as the `pg_query` crate (6.1.1): swap the crate, keep the code.
use pg_parser::{deparse, parse, parse_plpgsql, scan, split_with_parser, split_with_scanner};

// 1. Lex SQL with PG17 rules into a protobuf::ScanResult (tokens include comments)
let tokens = scan("SELECT $tag$hello;world$tag$::text")?;

// 2. Split multi-statement SQL scripts. split_with_parser checks the grammar;
//    split_with_scanner matches pg_query exactly, quirks included (it drops a
//    statement that has no keyword), so never use it to validate SQL.
let stmts = split_with_parser("SELECT 1; SELECT 'a;b'; /* /* ; */ */ SELECT 2;")?;
let fast = split_with_scanner("SELECT 1; SELECT 2;")?;

// 3. Parse PostgreSQL 17 SQL into a pg_parser::ParseResult, the same shape as
//    pg_query::ParseResult. Its `protobuf` field is the pg_query.proto tree
//    (pg_parser::protobuf), equal to pg_query::parse(sql)?.protobuf, so
//    `parsed.protobuf.stmts` reads as it does with pg_query.
//    The grammar includes SELECT with set operations, query limits, row locks
//    and windows, plus CTEs and INSERT, UPDATE, DELETE and MERGE.
//    Treat Error::Unsupported as a rejection.
let parsed = parse("SELECT id, body->>'tag' FROM notes WHERE active")?;
let count = parsed.protobuf.stmts.len();

// 4. Parse PL/pgSQL function bodies / DO blocks
let func = parse_plpgsql(
    "CREATE FUNCTION double_it(x INT) RETURNS INT AS $$ BEGIN RETURN x * 2; END; $$ LANGUAGE plpgsql",
)?;

// 5. Deparse back into canonical PostgreSQL SQL, as with pg_query: the whole
//    result, its tree, or one node. Each returns Error::Unsupported until the
//    deparser is built.
let sql = parsed.deparse()?;
let same = deparse(&parsed.protobuf)?;
for raw in &parsed.protobuf.stmts {
    if let Some(node) = &raw.stmt {
        let one = node.deparse()?;
    }
}
```

## Workspace Structure

```
pg-parser/
├── crates/
│   ├── pg-parser/          # 100% pure-Rust PG17 lexer, splitter, SQL parser, PL/pgSQL parser, deparser
│   └── pg-parser-oracle/   # Dev-only differential oracle harness comparing pg-parser vs libpg_query (PG17)
├── everybuild.yml          # Remote CI pipeline (pure-Rust tests, wasm32 check, differential oracle)
├── CLAUDE.md               # Architecture invariants and verification discipline
└── LICENSE                 # MIT
```

## Roadmap

- **Milestone 0 (Current):** Crate scaffold + differential oracle harness (`pg-parser-oracle`) against `libpg_query` (PG17).
- **Milestone 1:** PG17-exact lexer (`scan`) and `split_with_scanner`, equal to `pg_query` 6.1.1's `scan` and `split_with_scanner` on every corpus (`split_with_parser` follows once `parse` covers the corpus).
- **Milestone 2:** Core PG17 SQL parser (`SELECT`, `INSERT`/`UPDATE`/`DELETE`/`MERGE`, CTEs, `LATERAL`, expressions, operators, types, casts, `CREATE`/`ALTER`/`DROP`, RLS, `GRANT`/`REVOKE`).
- **Milestone 3:** Full PL/pgSQL parser (`DECLARE`, `BEGIN..EXCEPTION..END`, `IF`, `LOOP`, `FOR`, `RAISE`, `PERFORM`, `RETURN QUERY`, `EXECUTE`, `#variable_conflict`) with 100% parity against `pg_query::parse_plpgsql`.
- **Milestone 4:** Canonical SQL deparser (`deparse`) + security/static-analysis AST walker helpers.
- **Milestone 5:** Zero-diff parity across PG17 `regress`, `everydb` (6,400+ tests), `everyschema/src/model.sql` (33k lines), and `jsml`, followed by v0.1.0 crates.io release.

## License

[MIT](LICENSE) © 2026 Scalable Technology, Inc.

Ports of PostgreSQL and libpg_query code carry their own notices: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
