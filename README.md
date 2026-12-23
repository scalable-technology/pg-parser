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
use pg_parser::{deparse, parse, parse_plpgsql, scan, split};

// 1. Lex SQL with PG17 rules (dollar-quotes, E-strings, nested /* /* */ */ comments, keywords)
let tokens = scan("SELECT $tag$hello;world$tag$::text")?;

// 2. Split multi-statement SQL scripts accurately
let spans = split("SELECT 1; SELECT 'a;b'; /* /* ; */ */ SELECT 2;")?;

// 3. Parse PostgreSQL 17 SQL into a typed Rust AST
let parsed = parse("SELECT id, body->>'tag' FROM notes WHERE active")?;

// 4. Parse PL/pgSQL function bodies / DO blocks
let func = parse_plpgsql(
    "CREATE FUNCTION double_it(x INT) RETURNS INT AS $$ BEGIN RETURN x * 2; END; $$ LANGUAGE plpgsql",
)?;

// 5. Deparse AST back into canonical PostgreSQL SQL
let sql = deparse(&parsed.stmts[0].stmt);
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
- **Milestone 1:** PG17-exact lexer (`scan`) and statement splitter (`split`) with 100% token-for-token parity against `pg_query::scan` + `pg_query::split_with_parser`.
- **Milestone 2:** Core PG17 SQL parser (`SELECT`, `INSERT`/`UPDATE`/`DELETE`/`MERGE`, CTEs, `LATERAL`, expressions, operators, types, casts, `CREATE`/`ALTER`/`DROP`, RLS, `GRANT`/`REVOKE`).
- **Milestone 3:** Full PL/pgSQL parser (`DECLARE`, `BEGIN..EXCEPTION..END`, `IF`, `LOOP`, `FOR`, `RAISE`, `PERFORM`, `RETURN QUERY`, `EXECUTE`, `#variable_conflict`) with 100% parity against `pg_query::parse_plpgsql`.
- **Milestone 4:** Canonical SQL deparser (`deparse`) + security/static-analysis AST walker helpers.
- **Milestone 5:** Zero-diff parity across PG17 `regress`, `everydb` (6,400+ tests), `everyschema/src/model.sql` (33k lines), and `jsml`, followed by v0.1.0 crates.io release.

## License

[MIT](LICENSE) © 2026 Scalable Technology, Inc.
