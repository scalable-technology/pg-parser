//! Special expressions: gram.y's `case_expr` (third_party/postgresql/gram.y
//! line 16726, with `when_clause_list`, `when_clause`, `case_default` and
//! `case_arg`, lines 16739 to 16762), and the `func_expr_common_subexpr`
//! forms (line 15639) that are no SQL-syntax function of parser/sqlfunc.rs:
//! `COLLATION FOR (a_expr)` (line 15640), `COALESCE`, `NULLIF`, `GREATEST`
//! and `LEAST` (lines 15837 to 15858), `MERGE_ACTION()` (line 16035); the
//! SQL value functions `CURRENT_DATE`, `CURRENT_TIME [(p)]`,
//! `CURRENT_TIMESTAMP [(p)]`, `LOCALTIME [(p)]`, `LOCALTIMESTAMP [(p)]`,
//! `CURRENT_ROLE`, `CURRENT_USER`, `SESSION_USER`, `SYSTEM_USER`, `USER`,
//! `CURRENT_CATALOG` and `CURRENT_SCHEMA` (lines 15647 to 15710); and
//! c_expr's `GROUPING (expr_list)` (line 15475).
//!
//! Lane: M2e-4 (CASE) and M2e-5 (the other forms). Not built yet (M2e-0 is
//! the skeleton). parser/expr.rs routes each start here
//! ([`Parser::parse_c_expr`]).

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The `case_expr`, `func_expr_common_subexpr` form or `GROUPING` at the
    /// cursor (`CASE`; `COALESCE`, `NULLIF`, `GREATEST`, `LEAST`, `GROUPING`
    /// or `MERGE_ACTION` before `(`; `COLLATION FOR`; a SQL value function).
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_special_expr(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
