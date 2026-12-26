//! Sequence options (gram.y `SeqOptList`, `SeqOptElem`), shared by
//! `CREATE SEQUENCE` / `ALTER SEQUENCE` (schema_obj.rs) and identity
//! columns (table.rs: `GENERATED ... AS IDENTITY (seq_opts)`, `ALTER
//! COLUMN ... SET seq_opt`).
//!
//! Not built yet (M4a-0 hook): schema_obj.rs's slice fills both entry
//! functions; until then each is Unsupported at the cursor, so a caller
//! fails closed. The `dead_code` allow goes when table.rs calls them.
#![allow(dead_code)]

use super::super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// `SeqOptList: SeqOptElem+` at the cursor: one `DefElem` per element,
    /// read until a token that starts no `SeqOptElem`. At least one.
    pub(in crate::parser) fn parse_seq_opt_list(&mut self) -> Result<Vec<Node>> {
        Ok(vec![self.parse_seq_opt_elem()?])
    }

    /// One `SeqOptElem` at the cursor, as its `DefElem` node.
    pub(in crate::parser) fn parse_seq_opt_elem(&mut self) -> Result<Node> {
        Err(match self.peek() {
            Some(token) => self.unsupported(token, "sequence option"),
            None => self.syntax(None),
        })
    }
}
