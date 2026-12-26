//! The `XMLTABLE` FROM item: gram.y's `xmltable`
//! (third_party/postgresql/gram.y line 13970) with `xmltable_column_list`
//! (13996), `xmltable_column_el` (14000) and its options, and
//! `xml_namespace_list` (14105) for `XMLNAMESPACES`; `table_ref`'s
//! `xmltable opt_alias_clause` and `LATERAL_P xmltable opt_alias_clause`
//! (parser/from.rs) lead here.
//!
//! Lane: M3c-4. Not built yet (M3a-0 is the skeleton): parser/from.rs
//! (M3a-2) routes a `table_ref` that starts with `XMLTABLE (` here
//! ([`Parser::unbuilt_xmltable`]).

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// The error for a `table_ref` (or a `LATERAL` item) that starts with
    /// `XMLTABLE (` at `item` (the cursor; parser/from.rs's
    /// `function_item_error`).
    ///
    /// Not built yet (M3c-4): Unsupported at the `XMLTABLE`.
    pub(super) fn unbuilt_xmltable(&self, item: &Token) -> Error {
        self.unsupported(item, "table function in FROM")
    }
}
