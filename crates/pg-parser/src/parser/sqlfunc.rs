//! SQL-syntax functions: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) whose arguments have SQL
//! syntax, each a `FuncCall` (`COERCE_SQL_SYNTAX`, or `COERCE_EXPLICIT_CALL`
//! for the plain-argument forms): `EXTRACT (extract_list)` (line 15716;
//! `extract_list`, `extract_arg`, lines 16595 and 16605), `NORMALIZE`
//! (lines 15723 and 15730; `unicode_normal_form`, line 16616), `OVERLAY`
//! (lines 15737 and 15744; `overlay_list`, line 16624), `POSITION`
//! (line 15755; `position_list`, line 16638), `SUBSTRING` (lines 15769 and
//! 15779; `substr_list`, line 16659), `TREAT (a_expr AS Typename)`
//! (line 15790) and `TRIM` (lines 15806 to 15830; `trim_list`, line 16703).
//!
//! Lane: M2e-6. Not built yet (M2e-0 is the skeleton). parser/expr.rs
//! routes each start here ([`Parser::parse_c_expr`]).

use super::Parser;
use crate::error::Result;
use crate::protobuf::Node;

impl Parser<'_> {
    /// The SQL-syntax function at the cursor: `EXTRACT`, `NORMALIZE`,
    /// `OVERLAY`, `POSITION`, `SUBSTRING`, `TREAT` or `TRIM`, before `(`.
    ///
    /// Not built yet: read as before M2e-0
    /// ([`Parser::parse_unbuilt_c_expr`], parser/expr.rs), so the error
    /// is the one the parser gave for this start before the module existed.
    #[inline(never)]
    pub(super) fn parse_sql_syntax_func(&mut self) -> Result<Box<Node>> {
        self.parse_unbuilt_c_expr()
    }
}
