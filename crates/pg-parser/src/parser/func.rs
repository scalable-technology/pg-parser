//! Function calls: gram.y's `func_application` (third_party/postgresql/gram.y
//! line 15485): `func_name '(' [func_arg_list] [opt_sort_clause] ')'`, with
//! named arguments (`func_arg_expr`, line 16542: `param_name => a_expr`,
//! `param_name := a_expr`), `VARIADIC`, `ALL`, `DISTINCT` and `'*'`; and
//! `func_expr` (line 15574): a call then `within_group_clause` (line 16189),
//! `filter_clause` (line 16194) and `over_clause` (line 16224).
//!
//! Lane: M2e-2 (calls and their arguments) and M2e-3 (ORDER BY in the
//! arguments, with parser/sort.rs; WITHIN GROUP, FILTER, OVER). Not built
//! yet (M2e-0 is the skeleton).
//!
//! A `func_name '('` is read by the typed-literal reader (parser/typename.rs):
//! the arguments are read once, as type modifiers, and the token after the
//! `)` decides; it hands a call here ([`Parser::func_application`]).

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// The `func_name '('` whose `(` is `open`: a function call, which the
    /// typed-literal reader found (`name()`, `name(*)`, or arguments with
    /// no string or `$n` after the `)`).
    ///
    /// Not built yet: Unsupported at the `(`, as before M2e-0.
    #[cold]
    #[inline(never)]
    pub(super) fn func_application(&self, open: &Token) -> Error {
        self.unsupported(open, "function call")
    }
}
