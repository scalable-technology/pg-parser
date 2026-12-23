//! Error types and source byte spans for `pg-parser`.

use thiserror::Error;

/// Half-open byte range `[start, end)` into the original SQL input string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub const fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// Errors returned by the lexer, splitter, SQL parser, or PL/pgSQL parser.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// The input is not valid PostgreSQL 17 SQL.
    #[error("syntax error at byte {offset}: {message}")]
    Syntax { message: String, offset: usize },

    #[error("unterminated {kind} starting at byte {offset}")]
    Unterminated { kind: &'static str, offset: usize },

    #[error("parser recursion depth limit ({limit}) exceeded at byte {offset}")]
    RecursionLimit { limit: usize, offset: usize },

    /// pg-parser cannot handle this input yet: the grammar for it is not built.
    ///
    /// This never means "this SQL is invalid". It says nothing about whether
    /// PostgreSQL 17 accepts the input. Callers must treat it as a rejection,
    /// exactly like [`Error::Syntax`], and must never run or trust the input.
    /// It is kept apart from `Syntax` so tests can tell "rejected because it is
    /// invalid" from "rejected because the feature is missing": a test that
    /// expects `Syntax` on invalid SQL must not pass only because the grammar
    /// is missing.
    ///
    /// `feature` describes what was not handled; `offset` is the byte offset
    /// of the first token that could not be handled.
    #[error("unsupported PostgreSQL syntax at byte {offset}: {feature}")]
    Unsupported { feature: String, offset: usize },

    #[error("PL/pgSQL syntax error at byte {offset}: {message}")]
    PlPgSql { message: String, offset: usize },
}

pub type Result<T> = std::result::Result<T, Error>;
