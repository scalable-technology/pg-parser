//! Token values: pure functions from a token's source text to the value
//! PostgreSQL 17's scanner puts in `yylval` for it.
//!
//! The lexer ([`crate::lexer`]) only finds token boundaries. These functions
//! turn a token's text into its value (an identifier's name, a string's
//! contents, a number's spelling) exactly as `scan.l` and `scansup.c` do, with
//! the server encoding UTF8, as libpg_query runs. Each file is one decoder
//! slice, so the slices stay file-disjoint. The parser starts using them in
//! M2b-13.

pub mod escapes;
pub mod ident;
pub mod numbers;
pub mod strings;
pub mod unicode;
