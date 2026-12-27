# pg-parser

A pure Rust PostgreSQL 17 SQL and PL/pgSQL parser, lexer, statement splitter,
and deparser. The crate forbids unsafe code and has no C dependencies.

```rust
let parsed = pg_parser::parse("SELECT id FROM notes WHERE active")?;
let statements = pg_parser::split_with_parser("SELECT 1; SELECT 2;")?;
# Ok::<(), pg_parser::Error>(())
```

The default `serde` feature adds serialization support. Disable default features
to use the parser without serde.

Run `cargo test` from this directory to test a standalone copy. The repository's
separate `pg-parser-oracle` crate checks parity against `pg_query` 6.1.1
(PostgreSQL 17.4), including the full lexer corpus and upstream grammar rules.

See the [repository](https://github.com/tyrauber/pg-parser) for architecture,
oracle tests, and development instructions.

MIT licensed. See the repository's
[third-party notices](https://github.com/tyrauber/pg-parser/blob/main/THIRD_PARTY_NOTICES.md)
for the PostgreSQL and libpg_query notices.
