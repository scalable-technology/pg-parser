//! Catalog object statements (M4a): `CREATE` and `ALTER` of schemas,
//! indexes, sequences, types, domains, extensions, collations,
//! conversions, text search objects, statistics, access methods, foreign
//! data wrappers, servers, publications, subscriptions, tablespaces,
//! databases and large objects; `IMPORT FOREIGN SCHEMA`; `REFRESH
//! MATERIALIZED VIEW`; `ALTER VIEW` and `ALTER MATERIALIZED VIEW`; and
//! every generic `DROP` (`DropStmt`: tables, views, indexes, sequences,
//! schemas, types, ...).
//!
//! Not built yet: the entry the router calls (parser/ddl/mod.rs) is
//! Unsupported at the statement's first token.

use super::super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// A catalog object statement at the cursor (its first token).
    pub(in crate::parser) fn parse_schema_obj_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        Err(self.unsupported(token, "catalog object statement"))
    }
}
