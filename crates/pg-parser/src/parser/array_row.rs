//! Arrays and rows: c_expr's `ARRAY array_expr` (third_party/postgresql/gram.y
//! line 15445; `array_expr`, `array_expr_list`, lines 16576 and 16590),
//! `explicit_row` (`ROW (expr_list)`, c_expr line 15453, rule line 16455),
//! `implicit_row` (`(expr_list , a_expr)`, c_expr line 15464, rule line
//! 16459), and a_expr's `row OVERLAPS row` (line 14990; `row`, line 16450).
//!
//! Lane: M2e-7. Not built yet (M2e-0 is the skeleton). parser/expr.rs
//! routes `ARRAY` (with no `(` after it: `ARRAY (` is a subquery,
//! parser/sublink.rs) and `ROW (` here ([`Parser::parse_c_expr`]). An
//! implicit row and OVERLAPS start as a parenthesized expression, whose `,`
//! is Unsupported in parser/expr.rs (`close_paren`) until this lane.

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The `ARRAY array_expr` or `ROW (expr_list)` at the cursor.
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_array_or_row(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
