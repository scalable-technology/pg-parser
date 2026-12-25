//! Subqueries in expressions: c_expr's `select_with_parens` (a scalar
//! SubLink, third_party/postgresql/gram.y lines 15384 and 15396, with
//! indirection), `EXISTS select_with_parens` (line 15421) and
//! `ARRAY select_with_parens` (line 15433), and a_expr's `IN in_expr`
//! (line 15101; `in_expr`, line 16708) and `subquery_Op sub_type
//! select_with_parens` (line 15145; `sub_type`, line 16462) over a
//! subquery. `select_with_parens` itself is line 12682 (M3 builds the
//! SELECT inside it).
//!
//! Lane: M2e-8. Not built yet (M2e-0 is the skeleton). parser/expr.rs
//! routes `(` before `SELECT`, `TABLE`, `WITH` or `VALUES (`, `EXISTS (`
//! and `ARRAY (` here ([`Parser::parse_c_expr`]); IN and ANY over a
//! subquery are still Unsupported in parser/operators.rs (`open_list`).

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The subquery expression at the cursor: `(` before `SELECT`, `TABLE`,
    /// `WITH` or `VALUES (`; `EXISTS (`; `ARRAY (`.
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_sublink(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
