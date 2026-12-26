//! The `FROM` clause: gram.y's `from_clause` and `from_list`
//! (third_party/postgresql/gram.y lines 13433, 13438), `table_ref` (13446),
//! `joined_table` (13554) with `join_type` (13723) and `join_qual` (13746),
//! `alias_clause`, `opt_alias_clause` and `func_alias_clause` (13645,
//! 13670, 13694), `relation_expr` (13757), `relation_expr_list` (13796),
//! `relation_expr_opt_alias` (13811), `tablesample_clause` (13836) with
//! `opt_repeatable_clause` (13850), and `func_table` (13867) with
//! `rowsfrom_item`, `rowsfrom_list`, `opt_col_def_list` and
//! `opt_ordinality` (13891 to 13904). The `xmltable` and `json_table` FROM
//! items are parser/xmltable.rs's and parser/json_table.rs's.
//!
//! Lane: M3a-2 (relations, aliases, TABLESAMPLE, subqueries, LATERAL),
//! M3a-3 (joins) and M3a-4 (function tables). Not built yet (M3a-0 is the
//! skeleton): parser/select.rs routes a `FROM` after a target list here
//! ([`Parser::unbuilt_from_clause`]).

use super::{is_keyword, Parser};
use crate::error::Error;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::Token as PgToken;

impl Parser<'_> {
    /// The error for the `from_clause` at `from` (its `FROM` keyword, the
    /// cursor) after a whole target, with a token after it
    /// ([`Parser::unbuilt_clause`]). Its first `table_ref` routes by its
    /// start: `XMLTABLE (` to parser/xmltable.rs
    /// ([`Parser::unbuilt_xmltable`]), `JSON_TABLE (` to
    /// parser/json_table.rs ([`Parser::unbuilt_json_table`]).
    ///
    /// Not built yet (M3a-2): Unsupported at the `FROM`, as before M3a-0.
    pub(super) fn unbuilt_from_clause(&self, from: &Token) -> Error {
        let item = self.tokens.get(self.pos + 1);
        if self
            .tokens
            .get(self.pos + 2)
            .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            if item.is_some_and(|t| is_keyword(t, PgToken::Xmltable)) {
                return self.unbuilt_xmltable(from);
            }
            if item.is_some_and(|t| is_keyword(t, PgToken::JsonTable)) {
                return self.unbuilt_json_table(from);
            }
        }
        self.unsupported(from, "token after a target")
    }
}
