# Vendored libpg_query inputs

Copied verbatim from [pganalyze/libpg_query](https://github.com/pganalyze/libpg_query)
at tag `17-6.1.0` (PostgreSQL 17.4), the release bundled by the `pg_query` 6.1.1
crate that `pg-parser-oracle` pins. These files are read by the dev-only generator
in `crates/pg-parser-codegen`; they are never compiled into `pg-parser`.

| File | Upstream path | sha256 |
|---|---|---|
| `pg_query.proto` | `protobuf/pg_query.proto` | `f8382251fd044d5e9465a4bdb26728f06f70e8ed599e1486b394b84596c8557d` |
| `kwlist.h` | `src/postgres/include/parser/kwlist.h` | `8fa117aec8410d483c9fb9e711b1fea7cefc4acc1483c13af40fd24cbd4470bf` |
| `LICENSE` | `LICENSE` | see file |

`kwlist.h` is PostgreSQL source (PostgreSQL License); `pg_query.proto` and
`LICENSE` are libpg_query's (BSD 3-Clause). See `THIRD_PARTY_NOTICES.md`.
Never edit these files; re-copy them from a new tag and update the hashes.
