# Vendored libpg_query inputs

Copied verbatim from [pganalyze/libpg_query](https://github.com/pganalyze/libpg_query)
at tag `17-6.1.0` (PostgreSQL 17.4), the release bundled by the `pg_query` 6.1.1
crate that `pg-parser-oracle` pins. `pg_query.proto` and `kwlist.h` are read by the dev-only generator in
`crates/pg-parser-codegen`. The `.c` files and `patches/` are porting references:
the oracle's scanner is upstream `scan.l` with patches 03 (token end location),
04 (comments as tokens) and 09 (param junk) applied, and its grammar has patch 01.
Nothing here is compiled into `pg-parser`.

| File | Upstream path | sha256 |
|---|---|---|
| `pg_query.proto` | `protobuf/pg_query.proto` | `f8382251fd044d5e9465a4bdb26728f06f70e8ed599e1486b394b84596c8557d` |
| `kwlist.h` | `src/postgres/include/parser/kwlist.h` | `8fa117aec8410d483c9fb9e711b1fea7cefc4acc1483c13af40fd24cbd4470bf` |
| `LICENSE` | `LICENSE` | see file |
| `pg_query_scan.c` | `src/pg_query_scan.c` | `5b9a9acf7d086419e3b48f501279392b4ca60efa2390b962a2f510e9e5256ed9` |
| `pg_query_split.c` | `src/pg_query_split.c` | `4ec417b094a2727567e72519987f6128c2ee579fc50a3568ec6c05fbfac5eadc` |
| `patches/*.patch` | `patches/` (all 9 at the tag) | see files |

`kwlist.h` is PostgreSQL source (PostgreSQL License); `pg_query.proto` and
`LICENSE` are libpg_query's (BSD 3-Clause). See `THIRD_PARTY_NOTICES.md`.
Never edit these files; re-copy them from a new tag and update the hashes.
