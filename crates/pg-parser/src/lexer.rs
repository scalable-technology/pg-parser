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
use crate::protobuf::{KeywordKind, ScanResult, ScanToken, Token as PgToken};

/// Token category used by the SQL parser's internal lexer.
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
    SqlComment,
    CComment,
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
        sql.get(self.span.start..self.span.end).unwrap_or("")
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

/// Scan SQL into PostgreSQL 17 protobuf tokens, including comments.
///
/// Token offsets are half-open byte ranges into `sql`. Whitespace is omitted;
/// token values and keyword categories match `pg_query::scan`.
pub fn scan(sql: &str) -> Result<ScanResult> {
    i32::try_from(sql.len()).map_err(|_| Error::Syntax {
        message: "SQL input exceeds PostgreSQL's scanner offset range".into(),
        offset: 0,
    })?;
    let tokens = lex(sql, true)?
        .into_iter()
        .map(|token| {
            let text = source_text(sql, token.span.start, token.span.end)?;
            let keyword_kind = match token.kind {
                TokenKind::Keyword(kind) => kind,
                _ => KeywordKind::NoKeyword,
            };
            let value = match token.kind {
                TokenKind::Keyword(_) => {
                    lookup_keyword(text)
                        .ok_or_else(|| Error::Syntax {
                            message: "unknown keyword token".into(),
                            offset: token.span.start,
                        })?
                        .token
                }
                TokenKind::Ident | TokenKind::QuotedIdent => PgToken::Ident,
                TokenKind::StringLiteral
                | TokenKind::EscapeStringLiteral
                | TokenKind::DollarQuotedString => PgToken::Sconst,
                TokenKind::IntegerLiteral => {
                    let value = text.bytes().filter(|b| *b != b'_').try_fold(0i32, |n, b| {
                        n.checked_mul(10)?
                            .checked_add(i32::from(b.checked_sub(b'0')?))
                    });
                    if value.is_some() {
                        PgToken::Iconst
                    } else {
                        PgToken::Fconst
                    }
                }
                TokenKind::FloatLiteral => PgToken::Fconst,
                TokenKind::Param(_) => PgToken::Param,
                TokenKind::Typecast => PgToken::Typecast,
                TokenKind::DotDot => PgToken::DotDot,
                TokenKind::ColonEq => PgToken::ColonEquals,
                TokenKind::EqualsGt => PgToken::EqualsGreater,
                TokenKind::Operator => match text {
                    "<=" => PgToken::LessEquals,
                    ">=" => PgToken::GreaterEquals,
                    "<>" | "!=" => PgToken::NotEquals,
                    "+" => PgToken::Ascii43,
                    "-" => PgToken::Ascii45,
                    "*" => PgToken::Ascii42,
                    "/" => PgToken::Ascii47,
                    "%" => PgToken::Ascii37,
                    "^" => PgToken::Ascii94,
                    "<" => PgToken::Ascii60,
                    ">" => PgToken::Ascii62,
                    "=" => PgToken::Ascii61,
                    _ => PgToken::Op,
                },
                TokenKind::LParen => PgToken::Ascii40,
                TokenKind::RParen => PgToken::Ascii41,
                TokenKind::LBracket => PgToken::Ascii91,
                TokenKind::RBracket => PgToken::Ascii93,
                TokenKind::Comma => PgToken::Ascii44,
                TokenKind::Semicolon => PgToken::Ascii59,
                TokenKind::Dot => PgToken::Ascii46,
                TokenKind::Colon => PgToken::Ascii58,
                TokenKind::SqlComment => PgToken::SqlComment,
                TokenKind::CComment => PgToken::CComment,
            };
            let offset = |value| {
                i32::try_from(value).map_err(|_| Error::Syntax {
                    message: "token offset exceeds PostgreSQL's scanner range".into(),
                    offset: token.span.start,
                })
            };
            Ok(ScanToken {
                start: offset(token.span.start)?,
                end: offset(token.span.end)?,
                token: value as i32,
                keyword_kind: keyword_kind as i32,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ScanResult {
        version: crate::PG_VERSION_NUM as i32,
        tokens,
    })
}

/// Tokenize SQL for the parser, skipping whitespace and comments.
pub(crate) fn tokenize(sql: &str) -> Result<Vec<Token>> {
    lex(sql, false)
}

fn source_text(sql: &str, start: usize, end: usize) -> Result<&str> {
    sql.get(start..end).ok_or_else(|| Error::Syntax {
        message: "invalid token byte range".into(),
        offset: start,
    })
}

fn lex(sql: &str, keep_comments: bool) -> Result<Vec<Token>> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while let Some(&b) = bytes.get(i) {
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comments end before either CR or LF; neither belongs to the token.
        if b == b'-' && i + 1 < len && bytes.get(i + 1) == Some(&b'-') {
            let start = i;
            i += 2;
            while bytes.get(i).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
                i += 1;
            }
            if keep_comments {
                tokens.push(Token {
                    kind: TokenKind::SqlComment,
                    span: Span::new(start, i),
                });
            }
            continue;
        }

        // Nested block comment: /* ... /* ... */ ... */
        if b == b'/' && i + 1 < len && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes.get(i) == Some(&b'/') && i + 1 < len && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes.get(i) == Some(&b'*')
                    && i + 1 < len
                    && bytes.get(i + 1) == Some(&b'/')
                {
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
            if keep_comments {
                tokens.push(Token {
                    kind: TokenKind::CComment,
                    span: Span::new(start, i),
                });
            }
            continue;
        }

        // Escape string literal: E'...' / e'...'
        if (b == b'E' || b == b'e') && i + 1 < len && bytes.get(i + 1) == Some(&b'\'') {
            let start = i;
            i += 2;
            let mut closed = false;
            while i < len {
                if bytes.get(i) == Some(&b'\\') && i + 1 < len {
                    i += 2;
                } else if bytes.get(i) == Some(&b'\'') {
                    if i + 1 < len && bytes.get(i + 1) == Some(&b'\'') {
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
                if bytes.get(i) == Some(&b'\'') {
                    if i + 1 < len && bytes.get(i + 1) == Some(&b'\'') {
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
                if bytes.get(i) == Some(&b'"') {
                    if i + 1 < len && bytes.get(i + 1) == Some(&b'"') {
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
            if i + 1 < len && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
                let num_start = i;
                while i < len && bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                let n: u32 =
                    source_text(sql, num_start, i)?
                        .parse()
                        .map_err(|_| Error::Syntax {
                            message: "parameter number out of range".into(),
                            offset: start,
                        })?;
                tokens.push(Token {
                    kind: TokenKind::Param(n),
                    span: Span::new(start, i),
                });
                continue;
            }
            if let Some((tag_end, tag)) =
                scan_dollar_tag(bytes, i).and_then(|end| bytes.get(i..=end).map(|tag| (end, tag)))
            {
                i = tag_end + 1;
                let mut found = false;
                while i + tag.len() <= len {
                    if bytes.get(i..i + tag.len()) == Some(tag) {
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
        if b.is_ascii_digit()
            || (b == b'.' && i + 1 < len && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            let mut is_float = b == b'.';
            i += 1;
            while i < len
                && (bytes.get(i).is_some_and(u8::is_ascii_digit) || bytes.get(i) == Some(&b'_'))
            {
                i += 1;
            }
            if !is_float
                && i < len
                && bytes.get(i) == Some(&b'.')
                && !(i + 1 < len && bytes.get(i + 1) == Some(&b'.'))
            {
                is_float = true;
                i += 1;
                while i < len
                    && (bytes.get(i).is_some_and(u8::is_ascii_digit) || bytes.get(i) == Some(&b'_'))
                {
                    i += 1;
                }
            }
            if i < len && (bytes.get(i) == Some(&b'e') || bytes.get(i) == Some(&b'E')) {
                is_float = true;
                i += 1;
                if i < len && (bytes.get(i) == Some(&b'+') || bytes.get(i) == Some(&b'-')) {
                    i += 1;
                }
                while i < len
                    && (bytes.get(i).is_some_and(u8::is_ascii_digit) || bytes.get(i) == Some(&b'_'))
                {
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
            // PostgreSQL accepts every high-bit byte in identifiers. Consuming
            // the whole run also preserves UTF-8 boundaries without decoding.
            i += 1;
            while let Some(&nb) = bytes.get(i) {
                if nb.is_ascii_alphanumeric() || nb == b'_' || nb == b'$' {
                    i += 1;
                } else if nb >= 0x80 {
                    i += 1;
                } else {
                    break;
                }
            }
            let kind = match lookup_keyword(source_text(sql, start, i)?) {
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
        if let Some(&next) = bytes.get(i + 1) {
            let pair = (b, next);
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
            while i < len && bytes.get(i).is_some_and(|b| is_op_char(*b)) {
                // Stop before a comment start (-- or /*) embedded in an operator run.
                if (bytes.get(i) == Some(&b'-') && i + 1 < len && bytes.get(i + 1) == Some(&b'-'))
                    || (bytes.get(i) == Some(&b'/')
                        && i + 1 < len
                        && bytes.get(i + 1) == Some(&b'*'))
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
            message: format!("unexpected character '{}'", char::from(b)),
            offset: i,
        });
    }

    Ok(tokens)
}

/// Split a multi-statement SQL script into top-level statement spans, matching
/// PostgreSQL's lexical boundaries (never splitting inside quotes, dollar-quotes,
/// or nested block comments).
pub fn split(sql: &str) -> Result<Vec<StatementSpan>> {
    let tokens = tokenize(sql)?;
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
    if bytes.get(start + 1) == Some(&b'$') {
        return Some(start + 1);
    }
    let first = *bytes.get(start + 1)?;
    if !(first.is_ascii_alphabetic() || first == b'_' || first >= 0x80) {
        return None;
    }
    let mut i = start + 2;
    while let Some(&b) = bytes.get(i) {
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
        let tokens = tokenize(sql).unwrap();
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
