//! Routine statements (M4a): `CREATE [OR REPLACE] FUNCTION` and
//! `PROCEDURE`; `ALTER` and `DROP` of `FUNCTION`, `PROCEDURE` and
//! `ROUTINE`; aggregates; operators (with operator classes and
//! families); casts; transforms; triggers and constraint triggers; event
//! triggers; languages; rules.
//!
//! Not built yet: the entry the router calls (parser/ddl/mod.rs) is
//! Unsupported at the statement's first token.

use super::super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// A routine statement at the cursor (its first token).
    pub(in crate::parser) fn parse_routine_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        Err(self.unsupported(token, "routine statement"))
    }
}
