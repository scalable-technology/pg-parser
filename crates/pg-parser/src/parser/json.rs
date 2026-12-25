//! SQL/JSON: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) `JSON_OBJECT` (lines 15934 to
//! 15954; `json_name_and_value_list`, `json_name_and_value`,
//! `json_object_constructor_null_clause_opt`,
//! `json_key_uniqueness_constraint_opt`, lines 16992, 16999, 17013 and
//! 16984), `JSON_ARRAY` (lines 15965 to 15995;
//! `json_array_constructor_null_clause_opt`, `json_value_expr_list`, lines
//! 17019 and 17025), `JSON (...)` (line 16007), `JSON_SCALAR` (line 16017),
//! `JSON_SERIALIZE` (line 16026), `JSON_QUERY`, `JSON_EXISTS` and
//! `JSON_VALUE` (lines 16043, 16065 and 16081; `json_passing_clause_opt`,
//! `json_wrapper_behavior`, `json_behavior_clause_opt`,
//! `json_quotes_clause_opt`, lines 16825, 16847, 16878 and 16940); the
//! aggregates `JSON_OBJECTAGG` and `JSON_ARRAYAGG` (`json_aggregate_func`,
//! line 17030; `json_array_aggregate_order_by_clause_opt`, line 17068);
//! their shared `json_value_expr`, `json_format_clause` and
//! `json_returning_clause_opt` (lines 16896, 16905 and 16948); and a_expr's
//! `IS [NOT] JSON` predicate (line 15221; `json_predicate_type_constraint`,
//! line 16971).
//!
//! Lane: M2e-10, M2e-11 and M2e-12. Not built yet (M2e-0 is the skeleton).
//! parser/expr.rs routes each constructor and function start here
//! ([`Parser::parse_c_expr`]); `IS JSON` is still Unsupported in
//! parser/operators.rs (`read_is_form`), where the other `IS` tests are read.

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The SQL/JSON constructor, function or aggregate at the cursor:
    /// `JSON_OBJECT`, `JSON_ARRAY`, `JSON_OBJECTAGG`, `JSON_ARRAYAGG`,
    /// `JSON`, `JSON_SCALAR`, `JSON_SERIALIZE`, `JSON_QUERY`, `JSON_EXISTS`
    /// or `JSON_VALUE`, before `(`.
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_json_expr(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
