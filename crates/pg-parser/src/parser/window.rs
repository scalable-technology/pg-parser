//! Windows: gram.y's `window_clause` (third_party/postgresql/gram.y line
//! 16203) with `window_definition_list` and `window_definition` (16208,
//! 16214), `over_clause` (16224), `window_specification` (16244) with
//! `opt_existing_window_name` (16272) and `opt_partition_clause` (16276),
//! and the frames: `opt_frame_clause` (16284), `frame_extent` (16320),
//! `frame_bound` (16383) and `opt_window_exclusion_clause` (16431).
//!
//! Lane: M3c-3. Not built yet (M3a-0 is the skeleton): parser/select.rs
//! routes a `WINDOW` after a target list here
//! ([`Parser::unbuilt_window_clause`]). An `OVER` after a call is still
//! parser/func.rs's error (and after a JSON aggregate parser/json.rs's);
//! M3c-3 hooks both here.

use super::Parser;
use crate::error::Error;
use crate::lexer::Token;

impl Parser<'_> {
    /// The error for the `window_clause` at `window` (its `WINDOW` keyword,
    /// the cursor) after a whole target, with a token after it
    /// ([`Parser::unbuilt_clause`]).
    ///
    /// Not built yet (M3c-3): Unsupported at the `WINDOW`, as before M3a-0.
    pub(super) fn unbuilt_window_clause(&self, window: &Token) -> Error {
        self.unsupported(window, "token after a target")
    }
}
