//! Names: the value of a name token, and which tokens are names.

use super::expr::{class, Class};
use super::{internal, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::values::ident;

impl Parser<'_> {
    /// Whether the expression that started at token `start` and ended just
    /// before the cursor is one name token, with no parentheses.
    pub(super) fn is_bare_name(&self, start: usize) -> bool {
        self.pos == start + 1
            && self
                .tokens
                .get(start)
                .is_some_and(|t| class(t) == Class::Name)
    }

    /// The name of the [`Class::Name`] token `token` at the cursor, and move
    /// past it.
    pub(super) fn take_name(&mut self, token: &Token) -> Result<String> {
        let name = self.name_value(token)?;
        self.bump();
        Ok(name)
    }

    /// The name a [`Class::Name`] token at the cursor stands for: downcased
    /// if it is not quoted, and cut to 63 bytes ([`ident`],
    /// [`unicode`](crate::values::unicode)).
    pub(super) fn name_value(&self, token: &Token) -> Result<String> {
        let (text, start) = (token.text(self.sql), token.span.start);
        match token.kind {
            TokenKind::Ident => Ok(ident::ident(text)),
            TokenKind::QuotedIdent => ident::quoted_ident(text, start),
            TokenKind::UnicodeQuotedIdent => self.unicode_value(token),
            _ => Err(internal(
                start,
                "a name value of a token that is not a name",
            )),
        }
    }

    /// The value [`base_tokens`](super::base_tokens) decoded for the `U&`
    /// token `token` at the cursor.
    pub(super) fn unicode_value(&self, token: &Token) -> Result<String> {
        self.unicode
            .binary_search_by_key(&self.pos, |(at, _)| *at)
            .ok()
            .and_then(|i| self.unicode.get(i))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| internal(token.span.start, "a U& token with no decoded value"))
    }
}
