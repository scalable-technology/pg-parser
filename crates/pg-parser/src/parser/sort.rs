//! Sort clauses: gram.y's `opt_sort_clause` and `sort_clause`
//! (third_party/postgresql/gram.y lines 13081 and 13086), `sortby_list`
//! (line 13090) and `sortby` (line 13095): `a_expr [ASC | DESC |
//! USING qual_all_Op] [NULLS FIRST | NULLS LAST]`.
//!
//! Lane: M2e-3, for the `ORDER BY` in a call's arguments
//! (`func_application`, parser/func.rs) and in the aggregate forms
//! (`WITHIN GROUP (ORDER BY ...)`, `JSON_ARRAYAGG`). M3's `SELECT ... ORDER
//! BY` uses the same rules. Not built yet (M2e-0 is the skeleton).

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// `ORDER` (the token `order`) after an argument of a `func_name '('`:
    /// the `opt_sort_clause` of a call's arguments.
    ///
    /// Not built yet: Unsupported at the `ORDER`, as before M2e-0 (it is
    /// the error of a token after a type modifier, parser/typename.rs).
    #[cold]
    #[inline(never)]
    pub(super) fn sort_clause(&self, order: &Token) -> Error {
        self.unsupported(order, "token in type modifiers")
    }
}
