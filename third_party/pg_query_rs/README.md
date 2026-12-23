# Vendored pg_query.rs sources (name reference only)

Copied verbatim from the `pg_query` crate, version `6.1.1`, the version
`pg-parser-oracle` pins. The repository has no `v6.1.1` tag, so the source is
the published crate:

- URL: https://static.crates.io/crates/pg_query/pg_query-6.1.1.crate
- sha256 of the `.crate`: `6ca6fdb8f9d32182abf17328789f87f305dd8c8ce5bf48c5aa2b5cffc94e1c04`
  (equal to the `cksum` for `6.1.1` in https://index.crates.io/pg/_q/pg_query)

These files are a NAME REFERENCE only. They are not compiled, and no crate
includes them. A test in `crates/pg-parser-codegen` reads them, so that the
generated `crates/pg-parser/src/nodes.rs` keeps pg_query's `NodeRef` and
`NodeMut` variant names, order and types, and its `to_ref()`/`to_mut()` set.
`parse_result.rs` is kept to compare `pg_query::ParseResult` with
`pg_parser::ParseResult`.

One divergence is on purpose: pg_query's `NodeMut` holds raw pointers
(`*mut T`); ours holds `&'a mut T`, because `pg-parser` forbids `unsafe`.

| File | Crate path | sha256 |
|---|---|---|
| `node_enum.rs` | `src/node_enum.rs` | `1dcf13ce291d97af7d0ca4bc882da26bf156c9937e29d24b64ebd4dc52be50bb` |
| `node_mut.rs` | `src/node_mut.rs` | `3110bc9845644fd95677e0f52782aba591d210e334e5048f2a6600a0300631e0` |
| `node_ref.rs` | `src/node_ref.rs` | `5ce1272d672b3f02dea80a982199b31030817213d61c2be15c068a98ca368357` |
| `node_structs.rs` | `src/node_structs.rs` | `de9a55a36613789ecb2638f5cc8357fcb26d7e7e0011d814175aea048f70a513` |
| `parse_result.rs` | `src/parse_result.rs` | `e2c6ede971581268a40cc36d498cef3d148b420069715d81892bf8e5fae99d40` |
| `LICENSE` | not in the crate; see below | `39fac7e7daa7cf3173d96f9e8a167f980b93b90386b83c342de70db3bc7bbb68` |

The crate declares `license = "MIT"` but ships no LICENSE file. `LICENSE` here
is the MIT text from the repository at the nearest tag,
https://github.com/pganalyze/pg_query.rs/blob/v6.1.0/LICENSE. See
`THIRD_PARTY_NOTICES.md`. Never edit these files; re-copy them from a new
crate version and update the hashes.
