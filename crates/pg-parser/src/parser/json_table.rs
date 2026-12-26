//! The `JSON_TABLE` FROM item: gram.y's `json_table`
//! (third_party/postgresql/gram.y line 14131) with
//! `json_table_column_definition_list` (14164) and
//! `json_table_column_definition` (14171), whose `NESTED [PATH]` columns
//! recurse; `table_ref`'s `json_table opt_alias_clause` and
//! `LATERAL_P json_table opt_alias_clause` (parser/from.rs) lead here. The
//! SQL/JSON clauses it shares with `JSON_QUERY` (`PASSING`, `ON EMPTY`,
//! `ON ERROR`) are parser/json.rs's.
//!
//! Lane: M3c-5. Not built yet (M3a-0 is the skeleton): parser/from.rs
//! (M3a-2) routes a `table_ref` that starts with `JSON_TABLE (` here
//! ([`Parser::unbuilt_json_table`]).

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// The error for a `table_ref` (or a `LATERAL` item) that starts with
    /// `JSON_TABLE (` at `item` (the cursor; parser/from.rs's
    /// `function_item_error`).
    ///
    /// Not built yet (M3c-5): Unsupported at the `JSON_TABLE`.
    pub(super) fn unbuilt_json_table(&self, item: &Token) -> Error {
        self.unsupported(item, "table function in FROM")
    }
}
