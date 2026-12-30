//! PostgreSQL 17 SQL lexer (`scan`).
//!
//! Handles core PostgreSQL lexical rules:
//! - `--` line comments and arbitrarily nested `/* /* */ */` block comments
//! - Standard `'...'` strings with `''` escapes and `E'...'` backslash escapes
//! - `U&`, `B`, `X`, and `N` prefixes and newline string continuation
//! - Dollar-quoted strings (`$$...$$` and `$tag$...$tag$`)
//! - Double-quoted identifiers (`"..."` with `""` escapes)
//! - Decimal, hex, octal, and binary numbers, underscores, and trailing-junk errors
//! - Positional parameters (`$1`, `$2`, ...)
//! - Multi-character punctuation (`::`, `..`, `:=`, `=>`) and custom operators

use crate::error::{Error, Result, Span};
use crate::keywords::{KeywordInfo, KEYWORDS};
use crate::protobuf::{KeywordKind, ScanResult, ScanToken, Token as PgToken};
use crate::values::numbers;

/// Token category used by the SQL parser's internal lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TokenKind {
    /// A `kwlist.h` keyword: its category and its own protobuf token id.
    Keyword {
        kind: KeywordKind,
        token: PgToken,
    },
    Ident,
    QuotedIdent,
    StringLiteral,
    EscapeStringLiteral,
    UnicodeStringLiteral,
    UnicodeQuotedIdent,
    BitStringLiteral,
    HexStringLiteral,
    NationalChar,
    Dollar,
    DollarQuotedString,
    IntegerLiteral,
    FloatLiteral,
    /// `$n`: the value `ParamRef.number` gets, as scan.l computes it with
    /// `(int) atol(...)`: the digits saturate to `i64`, then wrap to `i32`.
    Param(i32),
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
    /// A remaining ASCII byte, returned verbatim by scan.l's `{other}` rule.
    Other(u8),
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

/// Scan SQL into PostgreSQL 17 protobuf tokens, including comments.
///
/// Token offsets are half-open byte ranges into `sql`. Whitespace is omitted;
/// token values and keyword categories match `pg_query::scan`.
/// This uses its default `standard_conforming_strings = true`,
/// `backslash_quote = safe_encoding` (UTF8), and `escape_string_warning = true`.
/// Like PostgreSQL's core scanner, it leaves `U&`/`UESCAPE` and bit/hex
/// string content validation to later parser or type-input stages.
pub fn scan(sql: &str) -> Result<ScanResult> {
    crate::input::reject_nul(sql)?;
    crate::input::reject_oversized(sql)?;
    let tokens = lex(sql, true)?
        .into_iter()
        .map(|token| {
            let text = source_text(sql, token.span.start, token.span.end)?;
            let keyword_kind = match token.kind {
                TokenKind::Keyword { kind, .. } => kind,
                TokenKind::NationalChar => KeywordKind::ColNameKeyword,
                _ => KeywordKind::NoKeyword,
            };
            let value = match token.kind {
                TokenKind::Keyword { token, .. } => token as i32,
                TokenKind::Ident | TokenKind::QuotedIdent => PgToken::Ident as i32,
                TokenKind::StringLiteral
                | TokenKind::EscapeStringLiteral
                | TokenKind::DollarQuotedString => PgToken::Sconst as i32,
                TokenKind::UnicodeStringLiteral => PgToken::Usconst as i32,
                TokenKind::UnicodeQuotedIdent => PgToken::Uident as i32,
                TokenKind::BitStringLiteral => PgToken::Bconst as i32,
                TokenKind::HexStringLiteral => PgToken::Xconst as i32,
                TokenKind::NationalChar => PgToken::Nchar as i32,
                TokenKind::Dollar => PgToken::Ascii36 as i32,
                TokenKind::IntegerLiteral => {
                    // process_integer_literal: ICONST if it fits int32.
                    if numbers::integer(text).is_some() {
                        PgToken::Iconst as i32
                    } else {
                        PgToken::Fconst as i32
                    }
                }
                TokenKind::FloatLiteral => PgToken::Fconst as i32,
                TokenKind::Param(_) => PgToken::Param as i32,
                TokenKind::Typecast => PgToken::Typecast as i32,
                TokenKind::DotDot => PgToken::DotDot as i32,
                TokenKind::ColonEq => PgToken::ColonEquals as i32,
                TokenKind::EqualsGt => PgToken::EqualsGreater as i32,
                TokenKind::Operator => {
                    (match text {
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
                    }) as i32
                }
                TokenKind::LParen => PgToken::Ascii40 as i32,
                TokenKind::RParen => PgToken::Ascii41 as i32,
                TokenKind::LBracket => PgToken::Ascii91 as i32,
                TokenKind::RBracket => PgToken::Ascii93 as i32,
                TokenKind::Comma => PgToken::Ascii44 as i32,
                TokenKind::Semicolon => PgToken::Ascii59 as i32,
                TokenKind::Dot => PgToken::Ascii46 as i32,
                TokenKind::Colon => PgToken::Ascii58 as i32,
                TokenKind::Other(byte) => i32::from(byte),
                TokenKind::SqlComment => PgToken::SqlComment as i32,
                TokenKind::CComment => PgToken::CComment as i32,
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
                token: value,
                keyword_kind: keyword_kind as i32,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ScanResult {
        version: crate::PG_VERSION_NUM as i32,
        tokens,
    })
}

/// The number of a `$digits` parameter, bit for bit as scan.l's `{param}`
/// rule computes it: `yylval->ival = atol(yytext + 1)`. PostgreSQL 17 and
/// pg_query 6.1.1 accept any digit count. On LP64, `atol` is `strtol`, which
/// saturates at `i64::MAX`; assigning that `long` to the `int` field keeps
/// the low 32 bits. So `$2147483648` is `-2147483648`, `$4294967296` is `0`
/// and `$9223372036854775808` is `-1`. One pass, no allocation.
fn param_number(digits: &[u8]) -> i32 {
    let n = digits.iter().fold(0i64, |n, b| {
        n.saturating_mul(10)
            .saturating_add(i64::from(b.wrapping_sub(b'0')))
    });
    // A wrapping cast on purpose: it is C's long-to-int truncation, and
    // callers check ParamRef numbers, so they must equal PostgreSQL's.
    n as i32
}

/// Tokenize SQL for the parser, skipping whitespace and comments.
pub(crate) fn tokenize(sql: &str) -> Result<Vec<Token>> {
    lex(sql, false)
}

/// Tokenize SQL for the parser, skipping whitespace but keeping comments.
///
/// libpg_query's patch 04 makes comments `core_yylex` tokens, so
/// `base_yylex`'s one-token peek sees them: the parser runs the lookahead
/// filter ([`crate::lookahead`]) on this stream and drops comments after.
pub(crate) fn tokenize_with_comments(sql: &str) -> Result<Vec<Token>> {
    lex(sql, true)
}

fn source_text(sql: &str, start: usize, end: usize) -> Result<&str> {
    sql.get(start..end).ok_or_else(|| Error::Syntax {
        message: "invalid token byte range".into(),
        offset: start,
    })
}

fn lex(sql: &str, keep_comments: bool) -> Result<Vec<Token>> {
    let bytes = sql.as_bytes();
    if let Some(offset) = bytes.iter().position(|b| *b == 0) {
        return Err(lexical_error(offset, "SQL contains a zero byte"));
    }
    let len = bytes.len();
    let mut i = 0;
    // The regression corpus averages six bytes a token. Pre-size small inputs
    // up to a fixed cap so typical queries avoid regrowth while large inputs
    // dominated by whitespace, comments, or string literals cannot force a
    // disproportionate upfront allocation (e.g. under tight Wasm memory limits).
    const MAX_INITIAL_TOKEN_CAPACITY: usize = 1024;
    let mut tokens = Vec::with_capacity((len / 8).min(MAX_INITIAL_TOKEN_CAPACITY));

    while let Some(&b) = bytes.get(i) {
        // Whitespace
        if is_scanner_space(b) {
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

        // Prefix rules precede identifiers, exactly as in scan.l. N emits
        // NCHAR by itself; the following quote starts a separate SCONST.
        if matches!(b, b'n' | b'N') && bytes.get(i + 1) == Some(&b'\'') {
            tokens.push(Token {
                kind: TokenKind::NationalChar,
                span: Span::new(i, i + 1),
            });
            i += 1;
            continue;
        }
        let quoted = match (b, bytes.get(i + 1), bytes.get(i + 2)) {
            (b'e' | b'E', Some(b'\''), _) => Some((2, b'\'', TokenKind::EscapeStringLiteral)),
            (b'b' | b'B', Some(b'\''), _) => Some((2, b'\'', TokenKind::BitStringLiteral)),
            (b'x' | b'X', Some(b'\''), _) => Some((2, b'\'', TokenKind::HexStringLiteral)),
            (b'u' | b'U', Some(b'&'), Some(b'\'')) => {
                Some((3, b'\'', TokenKind::UnicodeStringLiteral))
            }
            (b'u' | b'U', Some(b'&'), Some(b'"')) => Some((3, b'"', TokenKind::UnicodeQuotedIdent)),
            (b'\'', _, _) => Some((1, b'\'', TokenKind::StringLiteral)),
            (b'"', _, _) => Some((1, b'"', TokenKind::QuotedIdent)),
            _ => None,
        };
        if let Some((prefix, quote, kind)) = quoted {
            let start = i;
            i = scan_quoted(sql, start, i + prefix, quote, &kind)?;
            tokens.push(Token {
                kind,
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
                tokens.push(Token {
                    kind: TokenKind::Param(param_number(
                        source_text(sql, num_start, i)?.as_bytes(),
                    )),
                    span: Span::new(start, i),
                });
                continue;
            }
            if let Some((tag_end, tag)) =
                scan_dollar_tag(bytes, i).and_then(|end| bytes.get(i..=end).map(|tag| (end, tag)))
            {
                let body = tag_end + 1;
                // str::find uses a linear substring search, including long tags
                // and repeated near-matches supplied by an untrusted caller.
                let delimiter = std::str::from_utf8(tag)
                    .map_err(|_| lexical_error(start, "invalid dollar quote tag"))?;
                let rest = source_text(sql, body, len)?;
                let end = rest.find(delimiter).ok_or(Error::Unterminated {
                    kind: "dollar-quoted string",
                    offset: start,
                })?;
                i = body + end + tag.len();
                tokens.push(Token {
                    kind: TokenKind::DollarQuotedString,
                    span: Span::new(start, i),
                });
                continue;
            }
        }

        // A bare dollar (including a failed dollar tag) is a scanner token.
        if b == b'$' {
            tokens.push(Token {
                kind: TokenKind::Dollar,
                span: Span::new(i, i + 1),
            });
            i += 1;
            continue;
        }

        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            let (end, float) = scan_number(bytes, start)?;
            i = end;
            tokens.push(Token {
                kind: if float {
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
            while bytes.get(i).is_some_and(|&nb| IDENT_CONT[usize::from(nb)]) {
                i += 1;
            }
            let kind = match keyword(source_text(sql, start, i)?.as_bytes()) {
                Some(kw) => TokenKind::Keyword {
                    kind: kw.kind,
                    token: kw.token,
                },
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
            let mut non_sql = false;
            let mut end = start + 1;
            while i < len && bytes.get(i).is_some_and(|b| is_op_char(*b)) {
                // Stop before a comment start (-- or /*) embedded in an operator run.
                if (bytes.get(i) == Some(&b'-') && i + 1 < len && bytes.get(i + 1) == Some(&b'-'))
                    || (bytes.get(i) == Some(&b'/')
                        && i + 1 < len
                        && bytes.get(i + 1) == Some(&b'*'))
                {
                    break;
                }
                if let Some(&c) = bytes.get(i) {
                    // scan.l permits trailing signs only with one of these
                    // non-SQL operator characters in the retained run.
                    non_sql |= matches!(
                        c,
                        b'~' | b'!' | b'@' | b'#' | b'^' | b'&' | b'|' | b'`' | b'?' | b'%'
                    );
                    if !matches!(c, b'+' | b'-') {
                        end = i + 1;
                    }
                }
                i += 1;
            }
            if non_sql {
                end = i;
            }
            // NAMEDATALEN is 64 in PG17. Check after comment truncation and
            // trailing-sign removal, just as scan.l's {operator} action does.
            if end - start >= 64 {
                return Err(lexical_error(start, "operator too long"));
            }
            tokens.push(Token {
                kind: if source_text(sql, start, end)? == "=>" {
                    TokenKind::EqualsGt
                } else {
                    TokenKind::Operator
                },
                span: Span::new(start, end),
            });
            // yyless would rescan this sign-only suffix once per token. Emit
            // it directly so a long alternating +/- run stays linear in size.
            for offset in end..i {
                tokens.push(Token {
                    kind: TokenKind::Operator,
                    span: Span::new(offset, offset + 1),
                });
            }
            continue;
        }

        // scan.l's final {other} rule returns any remaining ASCII byte itself.
        tokens.push(Token {
            kind: TokenKind::Other(b),
            span: Span::new(i, i + 1),
        });
        i += 1;
    }

    Ok(tokens)
}

/// [`is_ident_cont`] by byte, for the identifier loop of [`lex`].
static IDENT_CONT: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0;
    while byte < 256 {
        table[byte] = is_ident_cont(byte as u8);
        byte += 1;
    }
    table
};

/// The slots of [`KEYWORD_TABLE`]: a power of two, about twice the keyword
/// count, so every probe sequence reaches an empty slot within a few steps.
const KEYWORD_SLOTS: usize = 1024;

/// The length of the longest keyword: no longer word is looked up.
const KEYWORD_MAX_LEN: usize = keyword_max_len(KEYWORDS);

/// `KEYWORDS` as an open-addressing hash table, built at compile time: slot
/// [`keyword_hash`]`(name)`, or the next free one after it, holds the
/// entry's index plus one; 0 is an empty slot.
static KEYWORD_TABLE: [u16; KEYWORD_SLOTS] = keyword_table(KEYWORDS);

/// FNV-1a over the word with ASCII `A` through `Z` folded to lowercase, as
/// `lookup_keyword` folds it, reduced to a slot of [`KEYWORD_TABLE`].
const fn keyword_hash(word: &[u8]) -> usize {
    let mut hash: u32 = 0x811c_9dc5;
    let mut rest = word;
    while let [byte, tail @ ..] = rest {
        hash = (hash ^ byte.to_ascii_lowercase() as u32).wrapping_mul(0x0100_0193);
        rest = tail;
    }
    hash as usize & (KEYWORD_SLOTS - 1)
}

const fn keyword_max_len(mut keywords: &[KeywordInfo]) -> usize {
    let mut max = 0;
    while let [entry, rest @ ..] = keywords {
        if entry.name.len() > max {
            max = entry.name.len();
        }
        keywords = rest;
    }
    max
}

/// Runs only at compile time: an index out of range, or a table with no
/// empty slot left, fails the build.
const fn keyword_table(mut keywords: &[KeywordInfo]) -> [u16; KEYWORD_SLOTS] {
    assert!(keywords.len() < KEYWORD_SLOTS / 2 && KEYWORD_SLOTS < u16::MAX as usize);
    let mut table = [0u16; KEYWORD_SLOTS];
    let mut index = 0;
    while let [entry, rest @ ..] = keywords {
        let mut slot = keyword_hash(entry.name.as_bytes());
        while table[slot] != 0 {
            slot = (slot + 1) & (KEYWORD_SLOTS - 1);
        }
        index += 1;
        table[slot] = index as u16;
        keywords = rest;
    }
    table
}

/// [`crate::lookup_keyword`] for the lexer: the same `KEYWORDS` entry for
/// the same word, folding only ASCII `A` through `Z`, in one hash of the
/// word and (almost always) one comparison. The probe loop is bounded by
/// the table size, and the table is never full, so it ends at an empty slot.
fn keyword(word: &[u8]) -> Option<&'static KeywordInfo> {
    if word.len() > KEYWORD_MAX_LEN {
        return None;
    }
    let mut slot = keyword_hash(word);
    for _ in 0..KEYWORD_SLOTS {
        let index = usize::from(*KEYWORD_TABLE.get(slot)?).checked_sub(1)?;
        let entry = KEYWORDS.get(index)?;
        let name = entry.name.as_bytes();
        if name.len() == word.len()
            && name
                .iter()
                .zip(word)
                .all(|(name, byte)| *name == byte.to_ascii_lowercase())
        {
            return Some(entry);
        }
        slot = (slot + 1) & (KEYWORD_SLOTS - 1);
    }
    None
}

fn lexical_error(offset: usize, message: &str) -> Error {
    Error::Syntax {
        message: message.into(),
        offset,
    }
}

// scan.l's space set, deliberately excluding Unicode whitespace.
fn is_scanner_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)
}

const fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

const fn is_ident_cont(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit() || b == b'$'
}

fn digit_value(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some(u32::from(b - b'0')),
        b'a'..=b'f' => Some(u32::from(b - b'a') + 10),
        b'A'..=b'F' => Some(u32::from(b - b'A') + 10),
        _ => None,
    }
}

// decinteger, or the (_?digit)+ portion of a based integer. An underscore
// belongs to the number only when a digit follows it.
fn digit_run(bytes: &[u8], mut i: usize, base: u32, leading_underscore: bool) -> usize {
    if leading_underscore
        && bytes.get(i) == Some(&b'_')
        && bytes
            .get(i + 1)
            .and_then(|b| digit_value(*b))
            .is_some_and(|d| d < base)
    {
        i += 1;
    }
    while bytes
        .get(i)
        .and_then(|b| digit_value(*b))
        .is_some_and(|d| d < base)
    {
        i += 1;
        if bytes.get(i) == Some(&b'_')
            && bytes
                .get(i + 1)
                .and_then(|b| digit_value(*b))
                .is_some_and(|d| d < base)
        {
            i += 1;
        }
    }
    i
}

fn scan_number(bytes: &[u8], start: usize) -> Result<(usize, bool)> {
    let base = match (bytes.get(start), bytes.get(start + 1)) {
        (Some(b'0'), Some(b'x' | b'X')) => Some(16),
        (Some(b'0'), Some(b'o' | b'O')) => Some(8),
        (Some(b'0'), Some(b'b' | b'B')) => Some(2),
        _ => None,
    };
    if let Some(base) = base {
        let end = digit_run(bytes, start + 2, base, true);
        // integer_junk starts with the decimal 0 followed by identifier x/o/b.
        // Therefore every remaining identifier byte (including $ and a digit
        // invalid for this base) makes that rule longer than the integer rule.
        if end == start + 2
            || bytes
                .get(end)
                .is_some_and(|b| is_ident_start(*b) || b.is_ascii_digit() || *b == b'$')
        {
            return Err(lexical_error(
                start,
                "invalid integer or trailing junk after numeric literal",
            ));
        }
        return Ok((end, false));
    }
    let mut i = digit_run(bytes, start, 10, false);
    let mut float = false;
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1) != Some(&b'.') {
        float = true;
        i = digit_run(bytes, i + 1, 10, false);
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        float = true;
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let digits = i;
        i = digit_run(bytes, i, 10, false);
        if i == digits {
            return Err(lexical_error(start, "trailing junk after numeric literal"));
        }
    }
    // Flex chooses the longest rule. A junk identifier can start at an
    // underscore or exponent letter *inside* an otherwise valid number:
    // 1_000$ matches decinteger(1) + identifier(_000$). A dot or exponent
    // sign ends that identifier, so 1_000.5$ and 1e+3$ stay separate tokens.
    let dollar_extends_junk = bytes.get(i) == Some(&b'$')
        && bytes.get(start..i).is_some_and(|number| {
            number
                .iter()
                .rev()
                .take_while(|b| is_ident_cont(**b))
                .any(|b| is_ident_start(*b))
        });
    if dollar_extends_junk || bytes.get(i).is_some_and(|b| is_ident_start(*b)) {
        return Err(lexical_error(start, "trailing junk after numeric literal"));
    }
    Ok((i, float))
}

fn unicode_escape(bytes: &[u8], start: usize) -> Result<(u32, usize)> {
    let count = match (bytes.get(start), bytes.get(start + 1)) {
        (Some(b'\\'), Some(b'u')) => 4,
        (Some(b'\\'), Some(b'U')) => 8,
        _ => return Err(lexical_error(start, "invalid Unicode surrogate pair")),
    };
    let mut value = 0u32;
    for at in start + 2..start + 2 + count {
        let digit = bytes
            .get(at)
            .and_then(|b| digit_value(*b))
            .ok_or_else(|| lexical_error(start, "invalid Unicode escape"))?;
        value = (value << 4) | digit;
    }
    Ok((value, start + 2 + count))
}

fn scan_quoted(
    sql: &str,
    start: usize,
    mut i: usize,
    quote: u8,
    kind: &TokenKind,
) -> Result<usize> {
    let bytes = sql.as_bytes();
    let body = i;
    let escape = *kind == TokenKind::EscapeStringLiteral;
    let doubled = !matches!(
        kind,
        TokenKind::BitStringLiteral | TokenKind::HexStringLiteral
    );
    let mut decoded = Vec::new();
    while let Some(&b) = bytes.get(i) {
        if b == quote {
            if doubled && bytes.get(i + 1) == Some(&quote) {
                if escape {
                    decoded.push(quote);
                }
                i += 2;
                continue;
            }
            if quote == b'"' && i == body {
                return Err(lexical_error(start, "zero-length delimited identifier"));
            }
            i += 1;
            // Patch 04 removes comments from continuation whitespace. A
            // continuation inherits the original string's lexical state.
            if quote == b'\'' {
                let mut next = i;
                let mut newline = false;
                while let Some(&b) = bytes.get(next).filter(|b| is_scanner_space(**b)) {
                    newline |= matches!(b, b'\n' | b'\r');
                    next += 1;
                }
                if newline && bytes.get(next) == Some(&b'\'') {
                    i = next + 1;
                    continue;
                }
            }
            if escape && (decoded.contains(&0) || std::str::from_utf8(&decoded).is_err()) {
                return Err(lexical_error(
                    start,
                    "invalid byte sequence for encoding UTF8",
                ));
            }
            return Ok(i);
        }
        if escape && b == b'\\' {
            let next = *bytes.get(i + 1).ok_or(Error::Unterminated {
                kind: "escape string literal",
                offset: start,
            })?;
            if matches!(next, b'u' | b'U') {
                let (mut value, end) = unicode_escape(bytes, i)?;
                i = end;
                if (0xd800..=0xdbff).contains(&value) {
                    let (low, end) = unicode_escape(bytes, i)?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return Err(lexical_error(i, "invalid Unicode surrogate pair"));
                    }
                    value = 0x10000 + ((value - 0xd800) << 10) + low - 0xdc00;
                    i = end;
                }
                let ch = char::from_u32(value)
                    .filter(|c| *c != '\0')
                    .ok_or_else(|| lexical_error(start, "invalid Unicode escape value"))?;
                let mut utf8 = [0; 4];
                decoded.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
                continue;
            }
            if matches!(next, b'0'..=b'7') {
                i += 1;
                let mut value = 0u32;
                for _ in 0..3 {
                    match bytes.get(i) {
                        Some(b @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(*b - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                decoded.push((value & 255) as u8);
                continue;
            }
            if next == b'x' && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit) {
                i += 2;
                let mut value = 0u32;
                for _ in 0..2 {
                    match bytes.get(i).and_then(|b| digit_value(*b)) {
                        Some(d) => {
                            value = value * 16 + d;
                            i += 1;
                        }
                        None => break,
                    }
                }
                decoded.push(value as u8);
                continue;
            }
            decoded.push(match next {
                b'b' => 8,
                b'f' => 12,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'v' => 11,
                _ => next,
            });
            i += 2;
        } else {
            if escape {
                decoded.push(b);
            }
            i += 1;
        }
    }
    Err(Error::Unterminated {
        kind: if quote == b'"' {
            "quoted identifier"
        } else {
            "string literal"
        },
        offset: start,
    })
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

    /// The lexer's keyword lookup is `lookup_keyword` exactly: every keyword
    /// in every case, near misses either side of it, words longer than any
    /// keyword, and bytes that only look like letters.
    #[test]
    fn keyword_matches_lookup_keyword() {
        use crate::keywords::lookup_keyword;
        assert_eq!(
            KEYWORDS.iter().map(|entry| entry.name.len()).max(),
            Some(KEYWORD_MAX_LEN)
        );
        let mut words: Vec<String> = vec![
            String::new(),
            "_".into(),
            "a".repeat(KEYWORD_MAX_LEN),
            "a".repeat(KEYWORD_MAX_LEN + 1),
            "authorization".repeat(2),
            "selectx".repeat(8),
            "\u{130}n".into(),
            "\u{131}n".into(),
            "\u{212a}ey".into(),
            "s\u{e9}lect".into(),
        ];
        for entry in KEYWORDS {
            let name = entry.name;
            words.push(name.into());
            words.push(name.to_ascii_uppercase());
            words.push(
                name.chars()
                    .enumerate()
                    .map(|(n, c)| {
                        if n % 2 == 0 {
                            c.to_ascii_uppercase()
                        } else {
                            c
                        }
                    })
                    .collect(),
            );
            words.push(format!("{name}_"));
            words.push(format!("{name}a"));
            words.push(format!("_{name}"));
            words.push(name.get(..name.len() - 1).unwrap_or_default().into());
            words.push(format!("{name}\u{e9}"));
            words.push(name.replacen('a', "\u{e0}", 1));
            // A byte next to 'A' or 'Z' that folding must leave alone.
            words.push(name.replacen('a', "@", 1).to_ascii_uppercase());
            words.push(name.replacen('z', "[", 1));
        }
        for word in &words {
            assert_eq!(keyword(word.as_bytes()), lookup_keyword(word), "{word:?}");
        }
        for entry in KEYWORDS {
            assert_eq!(
                keyword(entry.name.to_ascii_uppercase().as_bytes()),
                Some(entry)
            );
        }
    }

    #[test]
    fn operator_scan_tokens_match_pg17() {
        // Expected spans and token values come from pg_query 6.1.1 dump-scan.
        type Case = (&'static str, &'static [(i32, i32, PgToken)]);
        let cases: &[Case] = &[
            (
                "a+-b",
                &[
                    (0, 1, PgToken::Ident),
                    (1, 2, PgToken::Ascii43),
                    (2, 3, PgToken::Ascii45),
                    (3, 4, PgToken::Ident),
                ],
            ),
            ("!=-1", &[(0, 3, PgToken::Op), (3, 4, PgToken::Iconst)]),
            (
                "<>-1",
                &[
                    (0, 2, PgToken::NotEquals),
                    (2, 3, PgToken::Ascii45),
                    (3, 4, PgToken::Iconst),
                ],
            ),
            ("=>>", &[(0, 3, PgToken::Op)]),
            (
                "=>+",
                &[(0, 2, PgToken::EqualsGreater), (2, 3, PgToken::Ascii43)],
            ),
            (
                "=>/*c*/x",
                &[
                    (0, 2, PgToken::EqualsGreater),
                    (2, 7, PgToken::CComment),
                    (7, 8, PgToken::Ident),
                ],
            ),
            ("@--x", &[(0, 1, PgToken::Op), (1, 4, PgToken::SqlComment)]),
            (
                "a*/b",
                &[
                    (0, 1, PgToken::Ident),
                    (1, 3, PgToken::Op),
                    (3, 4, PgToken::Ident),
                ],
            ),
            ("\\", &[(0, 1, PgToken::Ascii92)]),
        ];
        for &(sql, expected) in cases {
            let result = scan(sql).expect("oracle accepts operator case");
            assert_eq!(result.version, 170004);
            let expected: Vec<_> = expected
                .iter()
                .map(|&(start, end, token)| ScanToken {
                    start,
                    end,
                    token: token as i32,
                    keyword_kind: KeywordKind::NoKeyword as i32,
                })
                .collect();
            assert_eq!(result.tokens, expected, "{sql:?}");
        }
    }

    #[test]
    fn operator_signs_and_nested_comments_are_bounded() {
        let mib = 1024 * 1024;
        let sql = "+-".repeat(mib / 2);
        let started = std::time::Instant::now();
        let result = scan(&sql).expect("each alternating sign is a separate token");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(result.tokens.len(), mib);
        for (offset, token) in result.tokens.iter().enumerate() {
            assert_eq!(
                (token.start as usize, token.end as usize),
                (offset, offset + 1)
            );
            let expected = if offset % 2 == 0 {
                PgToken::Ascii43
            } else {
                PgToken::Ascii45
            };
            assert_eq!(token.token, expected as i32);
            assert_eq!(token.keyword_kind, KeywordKind::NoKeyword as i32);
        }

        let sql = "/*".repeat(mib / 2);
        let started = std::time::Instant::now();
        assert!(matches!(
            scan(&sql),
            Err(Error::Unterminated {
                kind: "block comment",
                offset: 0,
            })
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn scans_dollar_quotes_nested_comments_and_casts() {
        let sql = "SELECT /* outer /* inner ; */ */ $fn$BEGIN RETURN 1; END;$fn$::text, $1";
        let tokens = tokenize(sql).unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Keyword {
                    kind: KeywordKind::ReservedKeyword,
                    token: PgToken::Select,
                },
                TokenKind::DollarQuotedString,
                TokenKind::Typecast,
                TokenKind::Keyword {
                    kind: KeywordKind::UnreservedKeyword,
                    token: PgToken::TextP,
                },
                TokenKind::Comma,
                TokenKind::Param(1),
            ]
        );
    }

    /// Lexes `SELECT $<digits>` and returns the Param value and its span.
    /// Each expected value below was read from pg_query 6.1.1 with
    /// `pg-parser-oracle dump-ast` (ParamRef.number), and `dump-scan`
    /// shows the same text as one PARAM token.
    fn param(digits: &str) -> (i32, Span) {
        let sql = format!("SELECT ${digits}");
        let tokens = tokenize(&sql).expect("param lexes");
        assert_eq!(tokens.len(), 2, "{sql:?}");
        let TokenKind::Param(n) = tokens[1].kind else {
            panic!("{sql:?} lexed to {:?}", tokens[1].kind);
        };
        let scanned = scan(&sql).expect("param scans").tokens;
        assert_eq!(scanned[1].token, PgToken::Param as i32, "{sql:?}");
        (n, tokens[1].span)
    }

    #[test]
    fn param_zero() {
        assert_eq!(param("0"), (0, Span::new(7, 9)));
    }

    #[test]
    fn param_one() {
        assert_eq!(param("1"), (1, Span::new(7, 9)));
    }

    #[test]
    fn param_i32_max() {
        assert_eq!(param("2147483647").0, i32::MAX);
    }

    #[test]
    fn param_i32_max_plus_one_wraps_to_i32_min() {
        assert_eq!(param("2147483648").0, i32::MIN);
    }

    #[test]
    fn param_u32_max_wraps_to_minus_one() {
        assert_eq!(param("4294967295").0, -1);
    }

    #[test]
    fn param_two_pow_32_wraps_to_zero() {
        assert_eq!(param("4294967296").0, 0);
    }

    #[test]
    fn param_i64_max_keeps_low_32_bits() {
        assert_eq!(param("9223372036854775807").0, -1);
    }

    #[test]
    fn param_i64_max_plus_one_saturates_then_wraps() {
        assert_eq!(param("9223372036854775808").0, -1);
    }

    #[test]
    fn param_twenty_nines_saturates_then_wraps() {
        assert_eq!(param("99999999999999999999").0, -1);
    }

    #[test]
    fn param_leading_zeros() {
        let digits = "00000000001";
        assert_eq!(param(digits), (1, Span::new(7, 7 + 1 + digits.len())));
    }

    #[test]
    fn param_one_mib_of_digits_is_linear_and_saturates() {
        let digits = "9".repeat(1 << 20);
        let started = std::time::Instant::now();
        assert_eq!(param(&digits).0, -1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn every_keyword_lexes_to_its_own_token_id() {
        let mut checked = 0;
        for kw in crate::keywords::KEYWORDS {
            for word in [kw.name.to_string(), kw.name.to_ascii_uppercase()] {
                let tokens = tokenize(&word).expect("keyword lexes");
                assert_eq!(
                    tokens,
                    vec![Token {
                        kind: TokenKind::Keyword {
                            kind: kw.kind,
                            token: kw.token,
                        },
                        span: Span::new(0, word.len()),
                    }],
                    "{word:?}"
                );
                let scanned = scan(&word).expect("keyword scans").tokens;
                assert_eq!(scanned.len(), 1, "{word:?}");
                assert_eq!(scanned[0].token, kw.token as i32, "{word:?}");
                assert_eq!(scanned[0].keyword_kind, kw.kind as i32, "{word:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, 2 * crate::keywords::KEYWORDS.len());
        assert!(checked > 900);

        let kinds = |sql| {
            tokenize(sql)
                .expect("valid tokens")
                .into_iter()
                .map(|t| t.kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds("selectx"), vec![TokenKind::Ident]);
        assert_eq!(kinds("\"select\""), vec![TokenKind::QuotedIdent]);
        assert_eq!(kinds("\"SELECT\""), vec![TokenKind::QuotedIdent]);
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

    #[test]
    fn literal_scan_tokens_match_pg17() {
        let sql = "N'a' U&'b' U&\"c\" B'10' X'AF' 0xFF 0o17 0b101 1_000 1. .5 1e-3";
        let result = scan(sql).expect("valid PG17 literals");
        let kinds: Vec<_> = result.tokens.iter().map(|t| t.token).collect();
        assert_eq!(
            kinds,
            [
                PgToken::Nchar,
                PgToken::Sconst,
                PgToken::Usconst,
                PgToken::Uident,
                PgToken::Bconst,
                PgToken::Xconst,
                PgToken::Iconst,
                PgToken::Iconst,
                PgToken::Iconst,
                PgToken::Iconst,
                PgToken::Fconst,
                PgToken::Fconst,
                PgToken::Fconst
            ]
            .map(|t| t as i32)
        );
        assert_eq!(
            result
                .tokens
                .first()
                .map(|t| (t.start, t.end, t.keyword_kind)),
            Some((0, 1, KeywordKind::ColNameKeyword as i32))
        );
    }

    #[test]
    fn rejects_negative_literals_without_panicking() {
        // The oracle crate sweeps the full repository corpus. Keep representative
        // cases here so this smoke test also runs in a standalone copy or package.
        for sql in [
            "SELECT 'unterminated",
            "SELECT E'unterminated\\",
            "SELECT $tag$unterminated",
            "SELECT \"\"",
            "SELECT U&\"\"",
            "SELECT 0x",
            "SELECT 1e+",
            r"SELECT E'\u123'",
            r"SELECT E'\uD800'",
            r"SELECT E'\000'",
        ] {
            assert!(scan(sql).is_err(), "accepted {sql:?}");
        }
    }

    #[test]
    fn string_continuation_and_exact_whitespace() {
        let sql = "'a'\n'b'\x0b\x0c1";
        let tokens = scan(sql).expect("continuation and PG whitespace").tokens;
        assert_eq!(tokens.len(), 2);
        assert_eq!((tokens[0].start, tokens[0].end), (0, 7));
        assert_eq!(tokens[0].token, PgToken::Sconst as i32);
        assert_eq!((tokens[1].start, tokens[1].end), (9, 10));
        // Non-ASCII whitespace is an identifier byte, not scanner whitespace.
        let token = scan("\u{a0}").expect("high bytes are identifiers").tokens;
        assert_eq!(token.len(), 1);
        assert_eq!(
            (token[0].start, token[0].end, token[0].token),
            (0, 2, PgToken::Ident as i32)
        );
    }

    #[test]
    fn truncated_utf8_and_large_strings_do_not_panic() {
        let bytes = "'é'".as_bytes();
        assert!(std::str::from_utf8(&bytes[..2]).is_err());
        // The &str API cannot receive invalid UTF8. Test the lossy boundary too.
        assert!(scan(&String::from_utf8_lossy(&bytes[..2])).is_err());
        let mib = 1024 * 1024;
        // Even runs are valid literals. Odd/truncated runs must fail.
        assert!(scan(&"'".repeat(mib)).is_ok());
        assert!(scan(&"'".repeat(mib - 1)).is_err());
        assert!(scan(&"$$".repeat(mib / 2)).is_ok());
        assert!(scan(&"$$".repeat(mib / 2 - 1)).is_err());
    }

    #[test]
    fn whitespace_padded_input_bounds_initial_token_capacity() {
        let mut sql = " ".repeat(1024 * 1024);
        sql.push_str("SELECT 1");
        let tokens = tokenize(&sql).expect("padded SELECT 1");
        assert_eq!(tokens.len(), 2);
        assert!(
            tokens.capacity() <= 1024,
            "unexpected upfront token capacity {} for 2 tokens",
            tokens.capacity()
        );
    }
}
