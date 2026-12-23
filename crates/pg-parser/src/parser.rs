//! PostgreSQL 17 recursive-descent + Pratt SQL parser (Milestone 2 scaffold).

use crate::ast::{Expr, Literal, ParseResult, RawStmt, SelectStmt, SelectTarget, Statement};
use crate::error::{Error, Result, Span};
use crate::lexer::{tokenize, Token, TokenKind};
use crate::protobuf::Token as PgToken;
use crate::PG_VERSION_NUM;

/// Configuration options for [`parse_with_options`].
#[derive(Debug, Clone, Copy)]
pub struct ParserOptions {
    /// Maximum AST nesting depth before failing cleanly with [`Error::RecursionLimit`].
    pub max_depth: usize,
}

impl Default for ParserOptions {
    fn default() -> Self {
        Self { max_depth: 256 }
    }
}

/// Parse one or more PostgreSQL 17 SQL statements using default options.
pub fn parse(sql: &str) -> Result<ParseResult> {
    crate::input::reject_nul(sql)?;
    parse_with_options(sql, ParserOptions::default())
}

/// Parse one or more PostgreSQL 17 SQL statements with explicit [`ParserOptions`].
pub fn parse_with_options(sql: &str, opts: ParserOptions) -> Result<ParseResult> {
    crate::input::reject_nul(sql)?;
    let tokens = tokenize(sql)?;
    let mut parser = Parser {
        sql,
        tokens: &tokens,
        pos: 0,
        depth: 0,
        max_depth: opts.max_depth,
    };
    let mut stmts = Vec::new();
    while !parser.at_eof() {
        while parser.eat(TokenKind::Semicolon) {}
        if parser.at_eof() {
            break;
        }
        let start = parser.current_offset();
        let stmt = parser.parse_statement()?;
        let end = parser.prev_end(start);
        stmts.push(RawStmt {
            stmt,
            span: Span::new(start, end),
        });
        if !parser.at_eof() && !parser.eat(TokenKind::Semicolon) {
            return Err(Error::Syntax {
                message: "expected ';' or end of input".into(),
                offset: parser.current_offset(),
            });
        }
    }
    Ok(ParseResult {
        version: PG_VERSION_NUM,
        stmts,
    })
}

struct Parser<'a> {
    sql: &'a str,
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    max_depth: usize,
}

impl<'a> Parser<'a> {
    fn at_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn current_offset(&self) -> usize {
        self.peek().map(|t| t.span.start).unwrap_or(self.sql.len())
    }

    fn prev_end(&self, fallback: usize) -> usize {
        self.pos
            .checked_sub(1)
            .and_then(|idx| self.tokens.get(idx))
            .map(|t| t.span.end)
            .unwrap_or(fallback)
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.peek().is_some_and(|t| t.kind == kind) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Consume the next token if it is the keyword with protobuf id `kw`.
    ///
    /// Matches by token id only. A quoted identifier is never a keyword.
    fn eat_kw(&mut self, kw: PgToken) -> bool {
        if self
            .peek()
            .is_some_and(|t| matches!(t.kind, TokenKind::Keyword { token, .. } if token == kw))
        {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: self.current_offset(),
            });
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_statement(&mut self) -> Result<Statement> {
        self.enter()?;
        let res = if self.eat_kw(PgToken::Select) {
            self.parse_select().map(Statement::Select)
        } else {
            Err(Error::Unsupported {
                feature: format!(
                    "statement starting with '{}'",
                    self.peek().map(|t| t.text(self.sql)).unwrap_or("<eof>")
                ),
                offset: self.current_offset(),
            })
        };
        self.leave();
        res
    }

    fn parse_select(&mut self) -> Result<SelectStmt> {
        let mut target_list = Vec::new();
        loop {
            let expr = self.parse_atom()?;
            let alias = if self.eat_kw(PgToken::As) {
                Some(self.parse_ident()?)
            } else {
                None
            };
            target_list.push(SelectTarget { expr, alias });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        Ok(SelectStmt { target_list })
    }

    fn parse_ident(&mut self) -> Result<String> {
        let tok = self.peek().ok_or_else(|| Error::Syntax {
            message: "expected identifier".into(),
            offset: self.current_offset(),
        })?;
        match tok.kind {
            TokenKind::Ident | TokenKind::QuotedIdent => {
                let s = tok.text(self.sql).to_string();
                self.pos += 1;
                Ok(s)
            }
            _ => Err(Error::Syntax {
                message: format!("expected identifier, found '{}'", tok.text(self.sql)),
                offset: tok.span.start,
            }),
        }
    }

    fn parse_atom(&mut self) -> Result<Expr> {
        let tok = self.peek().ok_or_else(|| Error::Syntax {
            message: "expected expression".into(),
            offset: self.current_offset(),
        })?;
        let text = tok.text(self.sql);
        match &tok.kind {
            TokenKind::IntegerLiteral => {
                let s = text.to_string();
                self.pos += 1;
                Ok(Expr::Literal(Literal::Integer(s)))
            }
            TokenKind::FloatLiteral => {
                let s = text.to_string();
                self.pos += 1;
                Ok(Expr::Literal(Literal::Float(s)))
            }
            TokenKind::StringLiteral => {
                let s = text[1..text.len() - 1].replace("''", "'");
                self.pos += 1;
                Ok(Expr::Literal(Literal::String(s)))
            }
            TokenKind::Param(n) => {
                let n = *n;
                self.pos += 1;
                Ok(Expr::Param(n))
            }
            TokenKind::Keyword {
                token: PgToken::NullP,
                ..
            } => {
                self.pos += 1;
                Ok(Expr::Literal(Literal::Null))
            }
            TokenKind::Keyword {
                token: PgToken::TrueP,
                ..
            } => {
                self.pos += 1;
                Ok(Expr::Literal(Literal::Bool(true)))
            }
            TokenKind::Keyword {
                token: PgToken::FalseP,
                ..
            } => {
                self.pos += 1;
                Ok(Expr::Literal(Literal::Bool(false)))
            }
            TokenKind::Ident | TokenKind::QuotedIdent => {
                let first = text.to_string();
                self.pos += 1;
                let mut parts = vec![first];
                while self.eat(TokenKind::Dot) {
                    parts.push(self.parse_ident()?);
                }
                Ok(Expr::ColumnRef(parts))
            }
            _ => Err(Error::Unsupported {
                feature: format!("expression token '{text}'"),
                offset: tok.span.start,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_select_literals() {
        let res = parse("SELECT 1 AS one, 'hi', NULL, $1").unwrap();
        assert_eq!(res.version, PG_VERSION_NUM);
        assert_eq!(res.stmts.len(), 1);
    }

    #[test]
    fn eat_kw_matches_token_id_not_text() {
        let sql = "SeLeCt \"as\" As";
        let tokens = tokenize(sql).unwrap();
        let mut parser = Parser {
            sql,
            tokens: &tokens,
            pos: 0,
            depth: 0,
            max_depth: 8,
        };
        assert!(!parser.eat_kw(PgToken::As));
        assert!(parser.eat_kw(PgToken::Select));
        // A quoted identifier is never a keyword, whatever its text.
        assert!(!parser.eat_kw(PgToken::As));
        assert_eq!(parser.parse_ident().unwrap(), "\"as\"");
        assert!(!parser.eat_kw(PgToken::Select));
        assert!(parser.eat_kw(PgToken::As));
        assert!(parser.at_eof());
        assert!(!parser.eat_kw(PgToken::As));
    }

    #[test]
    fn keyword_literals_match_by_token_id() {
        let res = parse("select null, TRUE, False").unwrap();
        let Statement::Select(select) = &res.stmts[0].stmt;
        let exprs: Vec<_> = select.target_list.iter().map(|t| &t.expr).collect();
        assert_eq!(
            exprs,
            [
                &Expr::Literal(Literal::Null),
                &Expr::Literal(Literal::Bool(true)),
                &Expr::Literal(Literal::Bool(false)),
            ]
        );
    }
}
