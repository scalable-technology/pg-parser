//! M2b-8: `U&'...'` / `U&"..."` values, with and without `UESCAPE`, match
//! libpg_query.
//!
//! Each case is `SELECT <U& token> [UESCAPE <string>]`. The oracle's value is
//! the `A_Const` `sval` (a string) or the `ColumnRef` name (an identifier).
//! Ours scans the SQL with `pg_parser::scan`, runs the `base_yylex` peek
//! (`lookahead::unicode_escape`) on that token stream, and decodes the token
//! with `values::unicode`. Both must give the same value, or both must reject
//! with the same message.
//!
//! `values` and `lookahead` are private to pg-parser (its parser uses them),
//! so this test compiles the same source files as its own modules, as
//! `values_ident.rs` does. The `use` items below make their `crate::` paths
//! resolve to `pg_parser`. The `UESCAPE` string's own value comes from the
//! oracle (`SELECT <string>`), because the plain and `E''` string decoders
//! are other slices.

use pg_parser::protobuf::{KeywordKind, Token as PgToken};
use pg_parser::{error, lexer, protobuf, scan, Result};
use pg_parser::{Error, Span, Token, TokenKind};
use pg_query::NodeEnum;

#[path = "../../pg-parser/src/values"]
mod values {
    // unicode.rs builds its literals with these two decoders.
    #[allow(dead_code)]
    pub mod ident;
    #[allow(dead_code)]
    pub mod strings;
    #[allow(dead_code)]
    pub mod unicode;
}

#[path = "../../pg-parser/src/lookahead.rs"]
#[allow(dead_code)]
mod lookahead;

/// The text of a `pg_query::Error::Parse` without the cursor part, so it
/// can be compared with our `Error::Syntax` message.
fn oracle_message(error: pg_query::Error) -> String {
    let message = match error {
        pg_query::Error::Parse(message) => message,
        other => return format!("not a parse error: {other:?}"),
    };
    let message = message.split(" at or near ").next().unwrap_or_default();
    let message = message.split(" at end of input").next().unwrap_or_default();
    message.to_owned()
}

/// The one target of `SELECT <x>`, or the oracle's error message.
fn oracle_target(sql: &str) -> std::result::Result<NodeEnum, String> {
    let parsed = pg_query::parse(sql).map_err(oracle_message)?;
    let [raw] = parsed.protobuf.stmts.as_slice() else {
        return Err(format!("{sql:?}: expected one statement"));
    };
    let Some(NodeEnum::SelectStmt(select)) = raw.stmt.as_ref().and_then(|s| s.node.as_ref()) else {
        return Err(format!("{sql:?}: expected a SelectStmt"));
    };
    let [target] = select.target_list.as_slice() else {
        return Err(format!("{sql:?}: expected one target"));
    };
    let Some(NodeEnum::ResTarget(target)) = target.node.as_ref() else {
        return Err(format!("{sql:?}: expected a ResTarget"));
    };
    target
        .val
        .as_ref()
        .and_then(|v| v.node.clone())
        .ok_or_else(|| format!("{sql:?}: no target value"))
}

/// The oracle's value for `SELECT <U& token> ...`: a string's `sval` or an
/// identifier's one `ColumnRef` name.
fn oracle_value(sql: &str) -> std::result::Result<String, String> {
    match oracle_target(sql)? {
        NodeEnum::AConst(constant) => match constant.val {
            Some(pg_query::protobuf::a_const::Val::Sval(s)) => Ok(s.sval),
            other => Err(format!("{sql:?}: expected a string, got {other:?}")),
        },
        NodeEnum::ColumnRef(column) => match column.fields.as_slice() {
            [field] => match field.node.as_ref() {
                Some(NodeEnum::String(s)) => Ok(s.sval.clone()),
                other => Err(format!("{sql:?}: expected a name, got {other:?}")),
            },
            fields => Err(format!("{sql:?}: expected one name, got {fields:?}")),
        },
        other => Err(format!("{sql:?}: unexpected target {other:?}")),
    }
}

/// `pg_parser::scan` tokens as lexer [`Token`]s. The peek reads keyword ids,
/// comments, and which tokens are `SCONST`, `USCONST` or `UIDENT`.
fn tokens(sql: &str) -> std::result::Result<Vec<Token>, String> {
    let scanned = pg_parser::scan(sql).map_err(|e| e.to_string())?;
    scanned
        .tokens
        .iter()
        .map(|t| {
            let id = t.token();
            let kind = match KeywordKind::try_from(t.keyword_kind) {
                Ok(KeywordKind::NoKeyword) | Err(_) => match id {
                    PgToken::SqlComment => TokenKind::SqlComment,
                    PgToken::CComment => TokenKind::CComment,
                    PgToken::Sconst => TokenKind::StringLiteral,
                    PgToken::Usconst => TokenKind::UnicodeStringLiteral,
                    PgToken::Uident => TokenKind::UnicodeQuotedIdent,
                    _ => TokenKind::Ident,
                },
                Ok(kind) => TokenKind::Keyword { kind, token: id },
            };
            let start = usize::try_from(t.start).map_err(|e| e.to_string())?;
            let end = usize::try_from(t.end).map_err(|e| e.to_string())?;
            Ok(Token {
                kind,
                span: Span::new(start, end),
            })
        })
        .collect()
}

/// An `SCONST` token's value, from the oracle.
fn sconst_value(text: &str, offset: usize) -> Result<String> {
    let sql = format!("SELECT {text}");
    match oracle_target(&sql) {
        Ok(NodeEnum::AConst(constant)) => match constant.val {
            Some(pg_query::protobuf::a_const::Val::Sval(s)) => Ok(s.sval),
            _ => Err(Error::Syntax {
                message: "not a string".into(),
                offset,
            }),
        },
        _ => Err(Error::Syntax {
            message: format!("oracle rejects {text:?}"),
            offset,
        }),
    }
}

/// Our value for `SELECT <U& token> [UESCAPE <string>]`, or our message.
fn our_value(sql: &str) -> std::result::Result<String, String> {
    let toks = tokens(sql)?;
    let Some(token) = toks.get(1) else {
        return Err(format!("{sql:?}: no token after SELECT"));
    };
    let message = |e: Error| match e {
        Error::Syntax { message, .. } => message,
        other => format!("not a syntax error: {other:?}"),
    };
    let esc = lookahead::unicode_escape(&toks, 1, |t| sconst_value(t.text(sql), t.span.start))
        .map_err(message)?;
    if toks.len() != 2 + esc.consumed {
        return Err(format!("{sql:?}: tokens left after the U& token"));
    }
    let text = token.text(sql);
    let start = token.span.start;
    match token.kind {
        TokenKind::UnicodeStringLiteral => values::unicode::usconst(text, esc.escape, start),
        TokenKind::UnicodeQuotedIdent => values::unicode::uident(text, esc.escape, start),
        _ => return Err(format!("{sql:?}: {text:?} is not a U& token")),
    }
    .map_err(message)
}

#[derive(Default)]
struct Sweep {
    cases: usize,
    accepted: usize,
    differences: Vec<String>,
}

impl Sweep {
    fn check(&mut self, sql: &str) {
        self.cases += 1;
        let oracle = oracle_value(sql);
        let ours = our_value(sql);
        if oracle.is_ok() {
            self.accepted += 1;
        }
        if oracle != ours {
            self.differences
                .push(format!("{sql:?}: oracle {oracle:?}, ours {ours:?}"));
        }
    }

    fn finish(self, name: &str, cases: usize) {
        eprintln!(
            "{name}: {} cases ({} accepted), {} differing",
            self.cases,
            self.accepted,
            self.differences.len()
        );
        assert!(
            self.differences.is_empty(),
            "{} differing cases; first: {:#?}",
            self.differences.len(),
            self.differences.iter().take(5).collect::<Vec<_>>()
        );
        assert_eq!(self.cases, cases, "{name}: case count");
    }
}

/// Body pieces, written with `\` as the escape character.
const PIECES: [&str; 31] = [
    "",
    "a",
    "Z",
    "é",
    "😀",
    "!",
    "+",
    " ",
    r"\0061",
    r"\00e9",
    r"\20AC",
    r"\FFFF",
    r"\0000",
    r"\D83D",
    r"\DE00",
    r"\dbff",
    r"\DC00",
    r"\+01F600",
    r"\+10FFFF",
    r"\+110000",
    r"\+000000",
    r"\+00D83D",
    r"\+00de00",
    r"\\",
    r"\",
    r"\12",
    r"\+12",
    r"\x",
    r"\00G0",
    r"\+0000G0",
    "QUOTE",
];

/// `SELECT U&'body'` or `SELECT U&"body"`, with `QUOTE` doubled in place.
fn token(body: &str, ident: bool) -> String {
    if ident {
        format!("U&\"{}\"", body.replace("QUOTE", "\"\""))
    } else {
        format!("U&'{}'", body.replace("QUOTE", "''"))
    }
}

#[test]
fn unicode_values_match_pg_query() {
    let mut sweep = Sweep::default();
    for first in PIECES {
        for second in PIECES {
            let body = format!("{first}{second}");
            for ident in [false, true] {
                if ident && body.is_empty() {
                    continue; // zero-length: rejected by the lexer, see below.
                }
                sweep.check(&format!("SELECT {}", token(&body, ident)));
                // The same escapes with `!`, and `\` kept as a plain char.
                let bang = body.replace('\\', "!");
                sweep.check(&format!("SELECT {} UESCAPE '!'", token(&bang, ident)));
                sweep.check(&format!("SELECT {} UESCAPE '!'", token(&body, ident)));
            }
        }
    }
    sweep.finish("unicode_values_match_pg_query", 5_763);
}

#[test]
fn every_ascii_escape_character() {
    let mut sweep = Sweep::default();
    for byte in 1u8..=0x7f {
        let c = char::from(byte);
        for ident in [false, true] {
            let quote = if ident { '"' } else { '\'' };
            let one = if c == quote {
                format!("{c}{c}")
            } else {
                c.to_string()
            };
            // `a`, an escape, the escape doubled, then `b`.
            let body = format!("a{one}0041{one}{one}b");
            let text = if ident {
                format!("U&\"{body}\"")
            } else {
                format!("U&'{body}'")
            };
            sweep.check(&format!("SELECT {text} UESCAPE E'\\x{byte:02x}'"));
        }
    }
    sweep.finish("every_ascii_escape_character", 254);
}

#[test]
fn uescape_string_spellings() {
    let mut sweep = Sweep::default();
    for string in [
        "'!'",
        "E'!'",
        "$$!$$",
        "$t$!$t$",
        "'!'\n''",
        "''\n'!'",
        "'!'\n'!'",
        "''",
        "'!!'",
        "'é'",
        "E'\\x21'",
        "E'\\041'",
        "E'\\u0021'",
        "E'\\t'",
        "U&'!'",
        "N'!'",
        "B'1'",
        "X'1'",
        "1",
        "x",
        "/* c */ '!'",
        "-- c\n'!'",
        "",
    ] {
        for text in ["U&'a!0041'", "U&\"a!0041\""] {
            sweep.check(&format!("SELECT {text} UESCAPE {string}"));
            sweep.check(&format!("SELECT {text} uescape {string}"));
        }
    }
    sweep.finish("uescape_string_spellings", 92);
}

#[test]
fn identifiers_truncate_after_unescaping() {
    let mut sweep = Sweep::default();
    let escapes = [r"\0061", r"\00e9", r"\20AC", r"\+01F600", r"\D83D\DE00"];
    for prefix in 55..=66 {
        let prefix = "a".repeat(prefix);
        for escape in escapes {
            for tail in ["", "b", "bcd"] {
                let body = format!("{prefix}{escape}{tail}");
                sweep.check(&format!("SELECT {}", token(&body, true)));
                let bang = body.replace('\\', "!");
                sweep.check(&format!("SELECT {} UESCAPE '!'", token(&bang, true)));
            }
        }
    }
    // Escaped text far over 63 bytes whose value is under, at or over 63.
    for escape in escapes {
        for n in 10..=22 {
            sweep.check(&format!("SELECT {}", token(&escape.repeat(n), true)));
        }
    }
    sweep.finish("identifiers_truncate_after_unescaping", 425);
}

#[test]
fn truncation_happens_after_unescaping() {
    // Escaped text 104 bytes long, decoded 20 bytes: kept whole.
    let sql = format!("SELECT U&\"{}\"", r"\0061".repeat(20));
    assert_eq!(oracle_value(&sql), Ok("a".repeat(20)));
    assert_eq!(our_value(&sql), Ok("a".repeat(20)));
    // Decoded 65 bytes: cut to 63 decoded bytes. Cutting the escaped text
    // at 63 bytes first would split `\00e9`.
    let sql = format!("SELECT U&\"{}\\00e9bcd\"", "a".repeat(60));
    let want = format!("{}éb", "a".repeat(60));
    assert_eq!(oracle_value(&sql), Ok(want.clone()));
    assert_eq!(our_value(&sql), Ok(want));
}

#[test]
fn zero_length_unicode_identifier_is_rejected_by_both() {
    let sql = "SELECT U&\"\"";
    assert_eq!(
        oracle_value(sql),
        Err("zero-length delimited identifier".into())
    );
    assert!(pg_parser::scan(sql).is_err(), "the lexer rejects it");
    assert!(values::unicode::uident("U&\"\"", '\\', 7).is_err());
}

#[test]
fn comment_before_uescape_blocks_the_clause() {
    // The oracle does not take a UESCAPE after a comment: the U& token is
    // decoded with `\`, and `uescape` is a column label.
    for (sql, value) in [
        ("SELECT U&'\\0061!0062' /* c */ uescape", "a!0062"),
        ("SELECT U&'\\0061!0062' -- c\nuescape", "a!0062"),
        ("SELECT U&\"\\0061!0062\" /* c */ uescape", "a!0062"),
    ] {
        assert_eq!(oracle_value(sql), Ok(value.to_owned()), "{sql}");
        let toks = tokens(sql).expect("scans");
        let esc = lookahead::unicode_escape(&toks, 1, |_| unreachable!());
        assert_eq!(
            esc,
            Ok(lookahead::UnicodeEscape {
                escape: '\\',
                consumed: 0
            }),
            "{sql}"
        );
        let text = toks[1].text(sql);
        let ours = if text.starts_with("U&'") {
            values::unicode::usconst(text, '\\', 7)
        } else {
            values::unicode::uident(text, '\\', 7)
        };
        assert_eq!(ours, Ok(value.to_owned()), "{sql}");
    }
    // Without the comment, the clause needs its string.
    let sql = "SELECT U&'\\0061!0062' uescape";
    assert_eq!(
        oracle_value(sql),
        Err("UESCAPE must be followed by a simple string literal".into())
    );
    assert_eq!(
        our_value(sql),
        Err("UESCAPE must be followed by a simple string literal".into())
    );
    // The oracle rejects a comment before UESCAPE '!' at the grammar ("'!'").
    let sql = "SELECT U&'x' /* c */ UESCAPE '!'";
    assert_eq!(oracle_value(sql), Err("syntax error".into()));
}
