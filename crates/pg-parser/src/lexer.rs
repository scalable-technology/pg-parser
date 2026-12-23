//! PostgreSQL 17 SQL lexer (`scan`) and statement splitter (`split`).
//!
//! Handles core PostgreSQL lexical rules:
//! - `--` line comments and arbitrarily nested `/* /* */ */` block comments
//! - Standard `'...'` strings with `''` escapes and `E'...'` backslash escapes
//! - Dollar-quoted strings (`$$...$$` and `$tag$...$tag$`)
//! - Double-quoted identifiers (`"..."` with `""` escapes)
//! - Positional parameters (`$1`, `$2`, ...)
//! - Multi-character punctuation (`::`, `..`, `:=`, `=>`) and custom operators

use crate::error::{Error, Result, Span};
use crate::keywords::lookup_keyword;
use crate::protobuf::KeywordKind;

/// Token category emitted by [`scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TokenKind {
    Keyword(KeywordKind),
    Ident,
    QuotedIdent,
    StringLiteral,
    EscapeStringLiteral,
    DollarQuotedString,
    IntegerLiteral,
    FloatLiteral,
    Param(u32),
    Typecast,  // ::
    DotDot,    // ..
    ColonEq,   // :=
    EqualsGt,  // =>
    Operator,  // +, -, ->, ->>, @>, <@, =, <>, !=, etc.
    LParen,    // (
    RParen,    // )
    LBracket,  // [
    RBracket,  // ]
    Comma,     // ,
    Semicolon, // ;
    Dot,       // .
    Colon,     // :
}

/// A single lexical token with its source byte [`Span`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    /// Return the exact source slice for this token.
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.span.start..self.span.end]
    }
}

/// Byte span of one top-level SQL statement returned by [`split`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StatementSpan {
    pub start: usize,
    pub len: usize,
}

impl StatementSpan {
    pub fn slice<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.start..self.start + self.len]
    }
}

/// Scan SQL into PostgreSQL 17 tokens (skipping whitespace and comments).
pub fn scan(sql: &str) -> Result<Vec<Token>> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment: -- ...\n
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comment: /* ... /* ... */ ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(Error::Unterminated {
                    kind: "block comment",
                    offset: start,
                });
            }
            continue;
        }

        // Escape string literal: E'...' / e'...'
        if (b == b'E' || b == b'e') && i + 1 < len && bytes[i + 1] == b'\'' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if !closed {
                return Err(Error::Unterminated {
                    kind: "escape string literal",
                    offset: start,
                });
            }
            tokens.push(Token {
                kind: TokenKind::EscapeStringLiteral,
                span: Span::new(start, i),
            });
            continue;
        }

        // Standard single-quoted string literal: '...'
        if b == b'\'' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if !closed {
                return Err(Error::Unterminated {
                    kind: "string literal",
                    offset: start,
                });
            }
            tokens.push(Token {
                kind: TokenKind::StringLiteral,
                span: Span::new(start, i),
            });
            continue;
        }

        // Double-quoted identifier: "..."
        if b == b'"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if !closed {
                return Err(Error::Unterminated {
                    kind: "quoted identifier",
                    offset: start,
                });
            }
            tokens.push(Token {
                kind: TokenKind::QuotedIdent,
                span: Span::new(start, i),
            });
            continue;
        }

        // Dollar-quoted string ($tag$...$tag$) or positional parameter ($1)
        if b == b'$' {
            let start = i;
            if i + 1 < len && bytes[i + 1].is_ascii_digit() {
                i += 1;
                let num_start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let n: u32 = sql[num_start..i].parse().map_err(|_| Error::Syntax {
                    message: "parameter number out of range".into(),
                    offset: start,
                })?;
                tokens.push(Token {
                    kind: TokenKind::Param(n),
                    span: Span::new(start, i),
                });
                continue;
            }
            if let Some(tag_end) = scan_dollar_tag(bytes, i) {
                let tag = &bytes[i..=tag_end];
                i = tag_end + 1;
                let mut found = false;
                while i + tag.len() <= len {
                    if &bytes[i..i + tag.len()] == tag {
                        i += tag.len();
                        found = true;
                        break;
                    }
                    i += 1;
                }
                if !found {
                    return Err(Error::Unterminated {
                        kind: "dollar-quoted string",
                        offset: start,
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::DollarQuotedString,
                    span: Span::new(start, i),
                });
                continue;
            }
        }

        // Numbers (integers & floats)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            let mut is_float = b == b'.';
            i += 1;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
            if !is_float && i < len && bytes[i] == b'.' && !(i + 1 < len && bytes[i + 1] == b'.') {
                is_float = true;
                i += 1;
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                is_float = true;
                i += 1;
                if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            tokens.push(Token {
                kind: if is_float {
                    TokenKind::FloatLiteral
                } else {
                    TokenKind::IntegerLiteral
                },
                span: Span::new(start, i),
            });
            continue;
        }

        // Unquoted identifier or keyword (including UTF-8 non-ASCII ident chars)
        if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
            let start = i;
            let ch = sql[i..].chars().next().unwrap();
            i += ch.len_utf8();
            while i < len {
                let nb = bytes[i];
                if nb.is_ascii_alphanumeric() || nb == b'_' || nb == b'$' {
                    i += 1;
                } else if nb >= 0x80 {
                    let c = sql[i..].chars().next().unwrap();
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let kind = match lookup_keyword(&sql[start..i]) {
                Some(kw) => TokenKind::Keyword(kw.kind),
                None => TokenKind::Ident,
            };
            tokens.push(Token {
                kind,
                span: Span::new(start, i),
            });
            continue;
        }

        // Two-character punctuation
        if i + 1 < len {
            let pair = (b, bytes[i + 1]);
            let kind = match pair {
                (b':', b':') => Some(TokenKind::Typecast),
                (b'.', b'.') => Some(TokenKind::DotDot),
                (b':', b'=') => Some(TokenKind::ColonEq),
                (b'=', b'>') => Some(TokenKind::EqualsGt),
                _ => None,
            };
            if let Some(kind) = kind {
                tokens.push(Token {
                    kind,
                    span: Span::new(i, i + 2),
                });
                i += 2;
                continue;
            }
        }

        // Single-character punctuation
        let single = match b {
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'[' => Some(TokenKind::LBracket),
            b']' => Some(TokenKind::RBracket),
            b',' => Some(TokenKind::Comma),
            b';' => Some(TokenKind::Semicolon),
            b'.' => Some(TokenKind::Dot),
            b':' => Some(TokenKind::Colon),
            _ => None,
        };
        if let Some(kind) = single {
            tokens.push(Token {
                kind,
                span: Span::new(i, i + 1),
            });
            i += 1;
            continue;
        }

        // PostgreSQL operator characters (~!@#^&|`?+-*/%<>=)
        if is_op_char(b) {
            let start = i;
            while i < len && is_op_char(bytes[i]) {
                // Stop before a comment start (-- or /*) embedded in an operator run.
                if (bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-')
                    || (bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*')
                {
                    break;
                }
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Operator,
                span: Span::new(start, i),
            });
            continue;
        }

        return Err(Error::Syntax {
            message: format!(
                "unexpected character '{}'",
                sql[i..].chars().next().unwrap()
            ),
            offset: i,
        });
    }

    Ok(tokens)
}

/// Split a multi-statement SQL script into top-level statement spans, matching
/// PostgreSQL's lexical boundaries (never splitting inside quotes, dollar-quotes,
/// or nested block comments).
pub fn split(sql: &str) -> Result<Vec<StatementSpan>> {
    let tokens = scan(sql)?;
    let mut out = Vec::new();
    let mut stmt_start: Option<usize> = None;
    let mut stmt_end: usize = 0;

    for tok in &tokens {
        if tok.kind == TokenKind::Semicolon {
            if let Some(start) = stmt_start.take() {
                out.push(StatementSpan {
                    start,
                    len: stmt_end - start,
                });
            }
        } else {
            if stmt_start.is_none() {
                stmt_start = Some(tok.span.start);
            }
            stmt_end = tok.span.end;
        }
    }
    if let Some(start) = stmt_start {
        out.push(StatementSpan {
            start,
            len: stmt_end - start,
        });
    }
    Ok(out)
}

fn scan_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    if start + 1 >= len {
        return None;
    }
    if bytes[start + 1] == b'$' {
        return Some(start + 1);
    }
    let first = bytes[start + 1];
    if !(first.is_ascii_alphabetic() || first == b'_' || first >= 0x80) {
        return None;
    }
    let mut i = start + 2;
    while i < len {
        let b = bytes[i];
        if b == b'$' {
            return Some(i);
        }
        if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 {
            i += 1;
        } else {
            return None;
        }
    }
    None
}

fn is_op_char(b: u8) -> bool {
    matches!(
        b,
        b'~' | b'!'
            | b'@'
            | b'#'
            | b'^'
            | b'&'
            | b'|'
            | b'`'
            | b'?'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'<'
            | b'>'
            | b'='
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_dollar_quotes_nested_comments_and_casts() {
        let sql = "SELECT /* outer /* inner ; */ */ $fn$BEGIN RETURN 1; END;$fn$::text, $1";
        let tokens = scan(sql).unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Keyword(KeywordKind::ReservedKeyword),
                TokenKind::DollarQuotedString,
                TokenKind::Typecast,
                TokenKind::Keyword(KeywordKind::UnreservedKeyword),
                TokenKind::Comma,
                TokenKind::Param(1),
            ]
        );
    }

    #[test]
    fn splits_statements_across_dollar_quotes_and_comments() {
        let sql = "CREATE FUNCTION f() RETURNS INT AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql; /* ; */ SELECT 'a;b';";
        let spans = split(sql).unwrap();
        assert_eq!(spans.len(), 2);
        assert!(spans[0].slice(sql).starts_with("CREATE FUNCTION"));
        assert_eq!(spans[1].slice(sql), "SELECT 'a;b'");
    }

    #[test]
    fn rejects_unterminated_constructs_without_panicking() {
        assert!(matches!(
            scan("SELECT 'unterminated"),
            Err(Error::Unterminated {
                kind: "string literal",
                ..
            })
        ));
        assert!(matches!(
            scan("SELECT /* outer /* inner */"),
            Err(Error::Unterminated {
                kind: "block comment",
                ..
            })
        ));
        assert!(matches!(
            scan("SELECT $tag$never closed"),
            Err(Error::Unterminated {
                kind: "dollar-quoted string",
                ..
            })
        ));
    }
}
