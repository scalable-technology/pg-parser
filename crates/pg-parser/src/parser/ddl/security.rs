//! Security statements (M4a): `CREATE`/`ALTER`/`DROP` of `ROLE`, `USER`
//! (and `USER MAPPING`) and `GROUP`; `GRANT` and `REVOKE` (privileges and
//! role membership); `CREATE`/`ALTER`/`DROP POLICY`; `ALTER DEFAULT
//! PRIVILEGES`; `SECURITY LABEL`; `REASSIGN OWNED`; `DROP OWNED`.
//!
//! Not built yet: the entry the router calls (parser/ddl/mod.rs) is
//! Unsupported at the statement's first token.

use super::super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// A security statement at the cursor (its first token).
    pub(in crate::parser) fn parse_security_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        Err(self.unsupported(token, "security statement"))
    }
}
