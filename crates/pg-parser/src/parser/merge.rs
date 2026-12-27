//! The `MERGE` statement: gram.y's `MergeStmt`
//! (third_party/postgresql/gram.y line 12428) with `merge_when_list`
//! (12448), `merge_when_clause` (12459), `merge_when_tgt_matched` and
//! `merge_when_tgt_not_matched` (12503, 12508), `opt_merge_when_condition`
//! (12513), and the actions `merge_update` (12518), `merge_delete` (12531),
//! `merge_insert` (12544) with `merge_values_clause` (12592). Its
//! `RETURNING` is parser/dml.rs's `returning_clause`.
//!
//! Lane: M3d-1. Not built yet (M3a-0 is the skeleton): parser/mod.rs's
//! `parse_stmt` routes `MERGE` here ([`Parser::parse_merge_stmt`]).

use super::Parser;
use crate::error::Result;
use crate::lexer::Token;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The `MergeStmt` at `merge` (the cursor, its `MERGE` keyword).
    ///
    /// Not built yet (M3d-1): Unsupported at the `MERGE`, as before M3a-0.
    pub(super) fn parse_merge_stmt(&mut self, merge: &Token) -> Result<Node> {
        Err(self.unsupported(merge, "statement"))
    }
}
