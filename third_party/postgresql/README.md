# Vendored PostgreSQL sources (porting references)

Copied verbatim from [postgres/postgres](https://github.com/postgres/postgres) at tag
`REL_17_4`, the PostgreSQL release inside libpg_query 17-6.1.0 (`pg_query` 6.1.1).
They are references for porting the lexer (`scan.l`, `scansup.c`), the
`base_yylex` lookahead filter (`parser.c`), and the grammar (`gram.y`, for the
grammar slices of M2c onwards); they are never compiled.
PostgreSQL License: see `THIRD_PARTY_NOTICES.md`.

Remember that the oracle runs these with libpg_query's patches applied:
see `third_party/libpg_query/patches/`.

| File | Upstream path | sha256 |
|---|---|---|
| `scan.l` | `src/backend/parser/scan.l` | `11729c526c464dab20e0b6a500cfc432243c8fab04e5c2afa45ea5101c924f39` |
| `parser.c` | `src/backend/parser/parser.c` | `210a5341eb2b71300732125b05f58bee100ad782f52c147fcc5e9509676cd5ad` |
| `scansup.c` | `src/backend/parser/scansup.c` | `3db3344a8d61ba8f838508834884b2612d8cec78e8e18cb2b1979c16269a55f7` |
| `gram.y` | `src/backend/parser/gram.y` | `c90376ede0678ee5ffadbf801bfbee701f74d38cda4b701e1c7363745f554c1a` |

Never edit these files; re-copy them from a new tag and update the hashes.
