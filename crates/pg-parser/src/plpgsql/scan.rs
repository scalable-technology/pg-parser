//! Source spans, decoded token values, and line numbers for PL/pgSQL.

use crate::lexer::{tokenize_with_comments, Token, TokenKind};
use crate::values::{escapes, ident, strings, unicode};
use crate::{lookahead, Error, Result};

pub(super) const MAX_DEPTH: usize = 256;

pub(super) struct Scan<'a> {
    pub(super) tokens: Vec<Token>,
    sql: &'a str,
    lines: Vec<usize>,
    unicode: Vec<(usize, String)>,
}

impl<'a> Scan<'a> {
    pub(super) fn new(sql: &'a str) -> Result<Self> {
        let core = tokenize_with_comments(sql)?;
        let mut tokens = Vec::with_capacity(core.len());
        let mut decoded = Vec::new();
        let mut index = 0;
        while let Some(token) = core.get(index) {
            if matches!(token.kind, TokenKind::SqlComment | TokenKind::CComment) {
                index += 1;
                continue;
            }
            let mut next = index + 1;
            let mut token = token.clone();
            let start = token.span.start;
            let text = token.text(sql);
            if matches!(
                token.kind,
                TokenKind::UnicodeQuotedIdent | TokenKind::UnicodeStringLiteral
            ) {
                let clause =
                    lookahead::unicode_escape(&core, index, |token| base_string(token, sql))?;
                if token.kind == TokenKind::UnicodeQuotedIdent {
                    let value = unicode::uident(text, clause.escape, start)?;
                    decoded.push((tokens.len(), value));
                } else {
                    unicode::usconst(text, clause.escape, start)?;
                }
                next += clause.consumed;
                if let Some(last) = core.get(next.saturating_sub(1)) {
                    token.span.end = last.span.end;
                }
            }
            tokens.push(token);
            index = next;
        }

        let mut lines = vec![0];
        lines.extend(
            sql.bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        );
        Ok(Self {
            tokens,
            sql,
            lines,
            unicode: decoded,
        })
    }

    pub(super) fn text(&self, index: usize) -> &'a str {
        self.tokens
            .get(index)
            .map_or("", |token| token.text(self.sql))
    }

    pub(super) fn offset(&self, index: usize) -> usize {
        self.tokens
            .get(index)
            .map_or(self.sql.len(), |token| token.span.start)
    }

    pub(super) fn line(&self, index: usize) -> i64 {
        let offset = self.offset(index);
        self.lines.partition_point(|&line| line <= offset) as i64
    }

    fn decoded(&self, index: usize) -> Option<String> {
        let found = self
            .unicode
            .binary_search_by_key(&index, |(i, _)| *i)
            .ok()?;
        self.unicode.get(found).map(|(_, value)| value.clone())
    }

    pub(super) fn name(&self, index: usize) -> Result<String> {
        let token = self
            .tokens
            .get(index)
            .ok_or_else(|| self.error(index, "expected an identifier"))?;
        let text = token.text(self.sql);
        match token.kind {
            TokenKind::Ident | TokenKind::Keyword { .. } => Ok(ident::ident(text)),
            TokenKind::QuotedIdent => ident::quoted_ident(text, token.span.start),
            TokenKind::UnicodeQuotedIdent => self
                .decoded(index)
                .ok_or_else(|| self.error(index, "invalid Unicode identifier")),
            TokenKind::Param(number) => Ok(format!("${number}")),
            _ => Err(self.error(index, "expected an identifier")),
        }
    }

    pub(super) fn is_sconst(&self, index: usize) -> bool {
        self.tokens.get(index).is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::StringLiteral
                    | TokenKind::EscapeStringLiteral
                    | TokenKind::DollarQuotedString
            )
        })
    }

    pub(super) fn sconst(&self, index: usize) -> Result<String> {
        let token = self
            .tokens
            .get(index)
            .ok_or_else(|| self.error(index, "expected a string literal"))?;
        base_string(token, self.sql)
    }

    pub(super) fn error(&self, index: usize, message: impl Into<String>) -> Error {
        Error::PlPgSql {
            message: message.into(),
            offset: self.offset(index),
        }
    }
}

fn base_string(token: &Token, sql: &str) -> Result<String> {
    let text = token.text(sql);
    let offset = token.span.start;
    match token.kind {
        TokenKind::StringLiteral => strings::string_literal(text, offset),
        TokenKind::EscapeStringLiteral => escapes::escape_string(text, offset),
        TokenKind::DollarQuotedString => strings::dollar_quoted_string(text, offset),
        _ => Err(Error::PlPgSql {
            message: "expected a string literal".into(),
            offset,
        }),
    }
}
