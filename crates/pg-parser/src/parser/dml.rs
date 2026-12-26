//! The data-modifying statements: gram.y's `InsertStmt`
//! (third_party/postgresql/gram.y line 12131) with `insert_target` (12149),
//! `insert_rest` (12161), `override_kind` (12196), `insert_column_list`
//! and `insert_column_item` (12201, 12208), `opt_on_conflict` (12219) and
//! `opt_conf_expr` (12245); `returning_clause` (12269); `DeleteStmt`
//! (12282) with `using_clause` (12296); and `UpdateStmt` (12352) with
//! `set_clause_list` (12370), `set_clause` (12375), `set_target` (12404)
//! and `set_target_list` (12415). `where_or_current_clause` (13915) is read
//! here too.
//!
//! Lane: M3b-2 (INSERT and RETURNING), M3b-3 (ON CONFLICT), M3b-4 (UPDATE
//! and DELETE) and M3b-5 (WITH before them, with parser/cte.rs). Not built
//! yet (M3a-0 is the skeleton): parser/mod.rs's `parse_stmt` routes
//! `INSERT`, `UPDATE` and `DELETE` here ([`Parser::parse_dml_stmt`]).

use super::Parser;
use crate::error::Result;
use crate::lexer::Token;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The `InsertStmt`, `UpdateStmt` or `DeleteStmt` at `token` (the
    /// cursor: `INSERT`, `UPDATE` or `DELETE`).
    ///
    /// Not built yet (INSERT M3b-2, UPDATE and DELETE M3b-4): Unsupported at
    /// the keyword, as before M3a-0.
    pub(super) fn parse_dml_stmt(&mut self, token: &Token) -> Result<Node> {
        Err(self.unsupported(token, "statement"))
    }
}
