//! The `XMLTABLE` FROM item: gram.y's `xmltable`
//! (third_party/postgresql/gram.y line 13970) with `xmltable_column_list`
//! (13996), `xmltable_column_el` (14000) and its options, and
//! `xml_namespace_list` (14105) for `XMLNAMESPACES`; `table_ref`'s
//! `xmltable opt_alias_clause` and `LATERAL_P xmltable opt_alias_clause`
//! (parser/from.rs) lead here.
//!
//! Lane: M3c-4. Not built yet (M3a-0 is the skeleton): parser/from.rs
//! routes a first `table_ref` that starts with `XMLTABLE (` here
//! ([`Parser::unbuilt_xmltable`]).

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// The error for a `FROM` (`from`, the cursor) whose first `table_ref`
    /// is `XMLTABLE (` ([`Parser::unbuilt_from_clause`]).
    ///
    /// Not built yet (M3c-4; the FROM clause itself is M3a-2): Unsupported
    /// at the `FROM`, as before M3a-0.
    pub(super) fn unbuilt_xmltable(&self, from: &Token) -> Error {
        self.unsupported(from, "token after a target")
    }
}
