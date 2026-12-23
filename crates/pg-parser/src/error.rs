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
    #[error("syntax error at byte {offset}: {message}")]
    Syntax { message: String, offset: usize },

    #[error("unterminated {kind} starting at byte {offset}")]
    Unterminated { kind: &'static str, offset: usize },

    #[error("parser recursion depth limit ({limit}) exceeded at byte {offset}")]
    RecursionLimit { limit: usize, offset: usize },

    #[error("unsupported PostgreSQL syntax at byte {offset}: {feature}")]
    Unsupported { feature: String, offset: usize },

    #[error("PL/pgSQL syntax error at byte {offset}: {message}")]
    PlPgSql { message: String, offset: usize },
}

pub type Result<T> = std::result::Result<T, Error>;
