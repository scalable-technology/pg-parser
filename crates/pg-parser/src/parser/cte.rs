//! Common table expressions: gram.y's `with_clause`
//! (third_party/postgresql/gram.y line 12866: `WITH`, `WITH_LA` and
//! `WITH RECURSIVE`), `cte_list` (12890), `common_table_expr` (12895) with
//! `opt_materialized` (12910), `opt_search_clause` (12916, `SEARCH DEPTH |
//! BREADTH FIRST BY ... SET`) and `opt_cycle_clause` (12943, `CYCLE ... SET
//! ... USING`), and `opt_with_clause` (12974) before DML.
//!
//! Lane: M3b-1 (CTEs at a statement's start and in every parenthesized
//! subquery) and M3b-5 (data-modifying CTEs, and WITH before INSERT,
//! UPDATE, DELETE and MERGE). Not built yet (M3a-0 is the skeleton):
//! parser/select.rs routes a statement that starts with `WITH` or `WITH_LA`
//! here ([`Parser::parse_with_stmt`]).

use super::Parser;
use crate::error::Result;
use crate::lexer::Token;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The statement whose `with_clause` starts at `with` (the cursor, a
    /// `WITH` or `WITH_LA` keyword), from parser/select.rs
    /// ([`Parser::parse_select_stmt`]).
    ///
    /// Not built yet (M3b-1): Unsupported at the `WITH`, as before M3a-0.
    pub(super) fn parse_with_stmt(&mut self, with: &Token) -> Result<Node> {
        Err(self.unsupported(with, "statement"))
    }
}
