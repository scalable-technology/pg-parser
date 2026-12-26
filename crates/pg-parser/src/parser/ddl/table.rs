//! Table statements (M4a): `CREATE [TEMP|UNLOGGED] TABLE` (not `CREATE
//! TABLE ... AS`, which is Wave 2), `CREATE FOREIGN TABLE`, and `ALTER
//! [FOREIGN] TABLE` (with `ALTER TABLE ALL IN TABLESPACE`): columns,
//! constraints, identity and generated columns, partitions.
//!
//! Not built yet: the entry the router calls (parser/ddl/mod.rs) is
//! Unsupported at the statement's first token.

use super::super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// A table statement at the cursor (its first token, `CREATE` or
    /// `ALTER`).
    pub(in crate::parser) fn parse_table_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        Err(self.unsupported(token, "table statement"))
    }
}
