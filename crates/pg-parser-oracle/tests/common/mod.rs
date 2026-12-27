//! Code shared by the oracle sweep tests (M2e-0b).
//!
//! Cargo builds each `tests/*.rs` file as its own test binary, and a file
//! under `tests/common/` only through `mod common;`. Each binary uses part
//! of this module, so dead code is allowed here: an item one binary leaves
//! unused is used by another.
//!
//! - [`sweep`]: the buckets ([`sweep::Counts`]), the ratchet baseline
//!   parser and gate, the big-stack runner and the kwlist.h reader, used by
//!   `keyword_contexts.rs`, `operator_pairs.rs`, `special_forms.rs` and
//!   `statements.rs`.
//! - [`operators`]: the M2d operator form table and its operand slots and
//!   operand kinds, used by `operator_pairs.rs`, `special_forms.rs` and
//!   `statements.rs`.
//! - [`stack`]: the 256 KiB stack checker for nesting shapes (M3a-0b),
//!   which every M3 slice that builds a nesting form calls.

#![allow(dead_code)]

pub mod operators;
pub mod stack;
pub mod sweep;
