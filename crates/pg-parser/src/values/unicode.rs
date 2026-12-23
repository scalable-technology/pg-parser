//! Unicode escape values (M2b-8): `U&'...'` (`USCONST`) and `U&"..."`
//! (`UIDENT`), with or without a `UESCAPE` clause.
//!
//! Mirrors PostgreSQL 17 with the server encoding UTF8, as libpg_query runs:
//! - `scan.l` `<xus>` and `<xui>` keep the literal as written, except that
//!   `''` (or `""`) becomes one quote and a string continuation (a quote,
//!   whitespace that holds a newline, a quote) adds nothing. The scanner does
//!   no Unicode work and rejects only an empty `U&""`.
//! - `parser.c` `base_yylex` then reads the next token. If it is the keyword
//!   `UESCAPE`, the token after it must be an `SCONST` whose value is one
//!   byte that `check_uescapechar` accepts; that byte is the escape character.
//!   Otherwise the escape character is `\`. Finding that clause is
//!   [`crate::lookahead::unicode_escape`]; this file holds the rest.
//! - `str_udeescape` turns `<esc>XXXX` and `<esc>+XXXXXX` into a character,
//!   joins a UTF-16 surrogate pair, and turns `<esc><esc>` into `<esc>`.
//!   `check_unicode_value` rejects 0 and values above U+10FFFF.
//! - For a `UIDENT`, `truncate_identifier` runs only after the escapes are
//!   decoded, so the 63-byte limit counts decoded bytes.
//!
//! # Use (M2b-13)
//!
//! For the token at `tokens[i]` (comment tokens still in the stream):
//!
//! ```text
//! let esc = lookahead::unicode_escape(tokens, i, |t| <SCONST value of t>)?;
//! let value = match tokens[i].kind {
//!     TokenKind::UnicodeStringLiteral => unicode::usconst(text, esc.escape, start)?, // SCONST
//!     TokenKind::UnicodeQuotedIdent => unicode::uident(text, esc.escape, start)?,    // IDENT
//! };
//! // then skip `esc.consumed` tokens (0, or 2 for `UESCAPE 'x'`).
//! ```
//!
//! `text` is the token's source text and `start` its first byte in the SQL.
//! Errors are [`Error::Syntax`] with PostgreSQL's message text; offsets
//! follow `str_udeescape` (`start + 3 +` the byte index in the literal).

use crate::error::{Error, Result};

/// `NAMEDATALEN` in PostgreSQL 17's `pg_config_manual.h`.
const NAMEDATALEN: usize = 64;

/// The escape character `str_udeescape` uses when there is no `UESCAPE`.
pub const DEFAULT_ESCAPE: char = '\\';

/// The value of a `U&'...'` token (`USCONST`), which becomes an `SCONST`.
///
/// `text` is the token's source text (`U&'...'`, continuations included),
/// `escape` the escape character, and `offset` the token's start byte.
pub fn usconst(text: &str, escape: char, offset: usize) -> Result<String> {
    let literal = literal(text, '\'', offset)?;
    udeescape(&literal, escape, offset)
}

/// The value of a `U&"..."` token (`UIDENT`), which becomes an `IDENT`: the
/// escapes decoded first, then the name cut to 63 bytes.
pub fn uident(text: &str, escape: char, offset: usize) -> Result<String> {
    let literal = literal(text, '"', offset)?;
    if literal.is_empty() {
        return Err(syntax("zero-length delimited identifier", offset));
    }
    let mut name = udeescape(&literal, escape, offset)?;
    truncate_identifier(&mut name);
    Ok(name)
}

/// The escape character a `UESCAPE` string names: `value` is that
/// `SCONST`'s value and `offset` its start byte.
///
/// `base_yylex` needs exactly one byte (`strlen(escstr) == 1`, so one ASCII
/// character under UTF8) that `check_uescapechar` accepts: not a hex digit,
/// `+`, `'`, `"`, or scanner whitespace.
pub fn escape_char(value: &str, offset: usize) -> Result<char> {
    match value.as_bytes() {
        [byte] if check_uescapechar(*byte) => Ok(char::from(*byte)),
        _ => Err(syntax("invalid Unicode escape character", offset)),
    }
}

/// parser.c `check_uescapechar`.
fn check_uescapechar(escape: u8) -> bool {
    !(escape.is_ascii_hexdigit()
        || escape == b'+'
        || escape == b'\''
        || escape == b'"'
        || matches!(escape, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
}

/// parser.c `str_udeescape`: decode the escapes in `literal` (the token's
/// value as the scanner left it). `position` is the token's start byte.
pub fn udeescape(literal: &str, escape: char, position: usize) -> Result<String> {
    // Error offsets as in parser.c: "3 for U&"".
    let at = |i: usize| position.saturating_add(3).saturating_add(i);
    // escape_char only gives ASCII; any other char can never match a byte.
    let escape = u8::try_from(escape)
        .ok()
        .filter(u8::is_ascii)
        .ok_or_else(|| syntax("invalid Unicode escape character", position))?;
    let input = literal.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(input.len());
    let mut pair_first: Option<u32> = None;
    let mut i = 0;
    while let Some(&byte) = input.get(i) {
        if byte != escape {
            if pair_first.is_some() {
                return Err(invalid_pair(at(i)));
            }
            out.push(byte);
            i += 1;
            continue;
        }
        let (code, len) = if input.get(i + 1) == Some(&escape) {
            if pair_first.is_some() {
                return Err(invalid_pair(at(i)));
            }
            out.push(escape);
            i += 2;
            continue;
        } else if let Some(code) = hex(input, i + 1, 4) {
            (code, 5)
        } else if let (Some(b'+'), Some(code)) = (input.get(i + 1), hex(input, i + 2, 6)) {
            (code, 8)
        } else {
            return Err(syntax("invalid Unicode escape", at(i)));
        };
        // check_unicode_value: is_valid_unicode_codepoint.
        if code == 0 || code > 0x10_FFFF {
            return Err(syntax("invalid Unicode escape value", at(i)));
        }
        let code = match pair_first.take() {
            Some(first) if is_surrogate_second(code) => {
                ((first & 0x3FF) << 10) + 0x1_0000 + (code & 0x3FF)
            }
            Some(_) => return Err(invalid_pair(at(i))),
            None if is_surrogate_second(code) => return Err(invalid_pair(at(i))),
            None => code,
        };
        if is_surrogate_first(code) {
            pair_first = Some(code);
        } else {
            // pg_unicode_to_server under UTF8. A surrogate never gets here.
            let ch = char::from_u32(code)
                .ok_or_else(|| syntax("invalid Unicode escape value", at(i)))?;
            let mut buf = [0; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
        i += len;
    }
    // Unfinished surrogate pair?
    if pair_first.is_some() {
        return Err(invalid_pair(at(i)));
    }
    // Only whole ASCII bytes were removed or replaced, so this always holds.
    String::from_utf8(out).map_err(|_| syntax("invalid Unicode escape", position))
}

/// The `n` ASCII hex digits at `input[from..]` as a number, if all are there.
fn hex(input: &[u8], from: usize, n: usize) -> Option<u32> {
    let digits = input.get(from..from.checked_add(n)?)?;
    digits.iter().try_fold(0u32, |value, &digit| {
        let digit = char::from(digit).to_digit(16)?;
        Some((value << 4) | digit)
    })
}

fn is_surrogate_first(code: u32) -> bool {
    (0xD800..=0xDBFF).contains(&code)
}

fn is_surrogate_second(code: u32) -> bool {
    (0xDC00..=0xDFFF).contains(&code)
}

fn invalid_pair(offset: usize) -> Error {
    syntax("invalid Unicode surrogate pair", offset)
}

fn syntax(message: &str, offset: usize) -> Error {
    Error::Syntax {
        message: message.into(),
        offset,
    }
}

/// The literal of a `U&` token as `scan.l` builds it: `quote` doubled is one
/// quote; for `'`, a continuation (a quote, scanner whitespace that holds a
/// newline, a quote) adds nothing. Text that is not one whole token of this
/// kind is an error, never a panic.
fn literal(text: &str, quote: char, offset: usize) -> Result<String> {
    let malformed = || syntax("invalid Unicode escape token", offset);
    let body = text
        .strip_prefix("U&")
        .or_else(|| text.strip_prefix("u&"))
        .and_then(|rest| rest.strip_prefix(quote))
        .ok_or_else(malformed)?;
    let mut value = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != quote {
            value.push(ch);
            continue;
        }
        if chars.next_if_eq(&quote).is_some() {
            value.push(quote);
            continue;
        }
        // A closing quote: the end of the token, or a continuation.
        if chars.peek().is_none() {
            return Ok(value);
        }
        if quote != '\'' {
            return Err(malformed());
        }
        let mut newline = false;
        while let Some(space) =
            chars.next_if(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'))
        {
            newline |= matches!(space, '\n' | '\r');
        }
        if !newline || chars.next_if_eq(&quote).is_none() {
            return Err(malformed());
        }
    }
    // No closing quote.
    Err(malformed())
}

/// scansup.c `truncate_identifier`: keep the longest prefix of at most
/// `NAMEDATALEN - 1` bytes that ends on a character boundary.
///
/// The same rule as `values::ident`, whose copy is private to that file.
fn truncate_identifier(name: &mut String) {
    if name.len() < NAMEDATALEN {
        return;
    }
    let cut = (0..NAMEDATALEN)
        .rev()
        .find(|&i| name.is_char_boundary(i))
        .unwrap_or(0);
    name.truncate(cut);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Result<String> {
        usconst(text, DEFAULT_ESCAPE, 0)
    }

    fn err(message: &str) -> impl Fn(&Result<String>) -> bool + '_ {
        move |r| matches!(r, Err(Error::Syntax { message: m, .. }) if m == message)
    }

    // Each case below was checked with `pg-parser-oracle dump-ast "SELECT <text>"`.

    #[test]
    fn decodes_four_and_six_digit_escapes() {
        assert_eq!(s(r"U&'d\0061t\+000061'"), Ok("data".into()));
        assert_eq!(s(r"u&'\00e9'"), Ok("é".into()));
        assert_eq!(s(r"U&'\+0000D8'"), Ok("Ø".into()));
        assert_eq!(s(r"U&'\+10FFFF'"), Ok("\u{10FFFF}".into()));
        assert_eq!(s(r"U&'\\'"), Ok("\\".into()));
        assert_eq!(s("U&''"), Ok(String::new()));
        assert_eq!(s("U&'it''s'"), Ok("it's".into()));
    }

    #[test]
    fn joins_surrogate_pairs() {
        assert_eq!(s(r"U&'\D83D\DE00'"), Ok("😀".into()));
        assert_eq!(s(r"U&'\+00D83D\+00DE00'"), Ok("😀".into()));
        assert_eq!(s(r"U&'\D83D\+00DE00'"), Ok("😀".into()));
        assert_eq!(s(r"U&'\dbff\dfff'"), Ok("\u{10FFFF}".into()));
    }

    #[test]
    fn rejects_broken_surrogate_pairs() {
        let pair = err("invalid Unicode surrogate pair");
        for text in [
            r"U&'\D83D'",
            r"U&'\DE00'",
            r"U&'\D83Dx'",
            r"U&'\D83D\D83D'",
            r"U&'\D83D\\'",
            r"U&'\D83D\0041'",
        ] {
            assert!(pair(&s(text)), "{text}: {:?}", s(text));
        }
    }

    #[test]
    fn rejects_out_of_range_values() {
        let value = err("invalid Unicode escape value");
        for text in [
            r"U&'\0000'",
            r"U&'\+000000'",
            r"U&'\+110000'",
            r"U&'\+FFFFFF'",
        ] {
            assert!(value(&s(text)), "{text}: {:?}", s(text));
        }
    }

    #[test]
    fn rejects_malformed_escapes() {
        let escape = err("invalid Unicode escape");
        for text in [
            r"U&'\12'",
            r"U&'\+1'",
            r"U&'\x'",
            r"U&'\'",
            r"U&'\+12345'",
            r"U&'\00G1'",
        ] {
            assert!(escape(&s(text)), "{text}: {:?}", s(text));
        }
    }

    #[test]
    fn error_offsets_point_at_the_escape() {
        // position + 3 + index in the literal, as parser.c reports it.
        assert_eq!(
            usconst(r"U&'ab\12'", DEFAULT_ESCAPE, 10),
            Err(syntax("invalid Unicode escape", 15))
        );
    }

    #[test]
    fn continuation_joins_before_decoding() {
        // Oracle: `SELECT U&'\00'\n'41'` is 'A'; on one line it is an error.
        assert_eq!(s("U&'\\00'\n'41'"), Ok("A".into()));
        // Oracle: `U&'a' \t\r\n '''b'` is "a'b"; `U&'a'\n '' 'b'` ends the
        // token after `''`, so it fails at "'b'".
        assert_eq!(s("U&'a' \t\r\n '''b'"), Ok("a'b".into()));
        assert_eq!(s("U&'a'\n ''"), Ok("a".into()));
    }

    #[test]
    fn custom_escape_character() {
        let u = |text, esc| usconst(text, esc, 0);
        assert_eq!(u("U&'d!0061t!+000061'", '!'), Ok("data".into()));
        assert_eq!(u("U&'a!!b'", '!'), Ok("a!b".into()));
        // With another escape, `\` is a plain character.
        assert_eq!(u(r"U&'a\0041'", '!'), Ok(r"a\0041".into()));
        assert!(err("invalid Unicode escape")(&u("U&'a!'", '!')));
        // `g` is not a hex digit, so it is a valid escape.
        assert_eq!(u("U&'x'", 'g'), Ok("x".into()));
        assert!(err("invalid Unicode escape")(&u("U&'xgy'", 'g')));
        // A non-ASCII escape (never produced by escape_char) is an error.
        assert!(udeescape("a", 'é', 0).is_err());
    }

    #[test]
    fn escape_char_follows_check_uescapechar() {
        for ok in ["!", "G", "g", "z", "\u{1}", "\u{7f}", "\\", "&", "$"] {
            assert_eq!(
                escape_char(ok, 0).map(String::from),
                Ok(ok.into()),
                "{ok:?}"
            );
        }
        // Oracle: each fails with "invalid Unicode escape character".
        for bad in [
            "a", "F", "0", "9", "+", "'", "\"", " ", "\t", "\n", "\r", "\u{b}", "\u{c}", "!!", "",
            "é",
        ] {
            assert_eq!(
                escape_char(bad, 5),
                Err(syntax("invalid Unicode escape character", 5)),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn uident_decodes_and_undoubles() {
        let u = |text| uident(text, DEFAULT_ESCAPE, 0);
        assert_eq!(u(r#"U&"d\0061t\+000061""#), Ok("data".into()));
        assert_eq!(u(r#"U&"a""b""#), Ok("a\"b".into()));
        assert_eq!(u(r#"U&"\\""#), Ok("\\".into()));
        // Case is kept: a delimited identifier is never downcased.
        assert_eq!(u(r#"U&"AbC""#), Ok("AbC".into()));
        assert_eq!(uident(r#"U&"d!0061t""#, '!', 0), Ok("dat".into()));
        assert!(err("zero-length delimited identifier")(&u(r#"U&"""#)));
        // A continuation is only for strings.
        assert!(u("U&\"a\"\n\"b\"").is_err());
    }

    #[test]
    fn uident_truncates_after_unescaping() {
        // Escaped text over 63 bytes, decoded under: kept whole.
        let text = format!("U&\"{}\"", r"\0061".repeat(20));
        assert_eq!(text.len(), 104);
        assert_eq!(uident(&text, DEFAULT_ESCAPE, 0), Ok("a".repeat(20)));
        // Decoded over 63: cut at 63 decoded bytes. Cutting the escaped text
        // first would split `\00e9` and fail, or cut too early.
        let text = format!("U&\"{}\\00e9bcd\"", "a".repeat(60));
        assert_eq!(
            uident(&text, DEFAULT_ESCAPE, 0),
            Ok(format!("{}éb", "a".repeat(60)))
        );
        // The cut falls back to a character boundary.
        let text = format!("U&\"{}\\00e9\"", "a".repeat(62));
        assert_eq!(uident(&text, DEFAULT_ESCAPE, 0), Ok("a".repeat(62)));
        // A string is never truncated.
        let text = format!("U&'{}'", r"\0061".repeat(100));
        assert_eq!(s(&text), Ok("a".repeat(100)));
    }

    #[test]
    fn rejects_malformed_token_text() {
        for text in [
            "",
            "U",
            "U&",
            "U&'",
            "'a'",
            "E'a'",
            "U&\"a'",
            "U&'a'b",
            "U&'a' 'b'",
            "U&'a'\n",
            "U&'a'\nb'",
            "U&'a''",
        ] {
            assert!(
                matches!(
                    usconst(text, DEFAULT_ESCAPE, 3),
                    Err(Error::Syntax { offset: 3, .. })
                ),
                "{text:?}"
            );
        }
        for text in ["", "U&\"", "\"a\"", "U&\"a\"b", "U&\"a\"\"", "U&'a'"] {
            assert!(uident(text, DEFAULT_ESCAPE, 3).is_err(), "{text:?}");
        }
    }

    /// xorshift64: a deterministic generator, so a failure always reproduces.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn check_invariants(text: &str) {
        for escape in [DEFAULT_ESCAPE, '!', 'é'] {
            match usconst(text, escape, 0) {
                Ok(_) | Err(Error::Syntax { .. }) => {}
                Err(other) => panic!("{text:?}: {other:?}"),
            }
            match uident(text, escape, 0) {
                Ok(name) => assert!(!name.is_empty() && name.len() < NAMEDATALEN, "{text:?}"),
                Err(Error::Syntax { .. }) => {}
                Err(other) => panic!("{text:?}: {other:?}"),
            }
            let _ = udeescape(text, escape, usize::MAX);
        }
        let _ = escape_char(text, usize::MAX);
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..5_000 {
            let len = rng.below(200);
            let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            check_invariants(&String::from_utf8_lossy(&bytes));
        }
        // Text built from the pieces that matter, so escapes are common.
        const PIECES: [&str; 16] = [
            "\\", "!", "+", "0", "D83D", "DE00", "00e9", "10FFFF", "'", "''", "\"", "\n", "é",
            "😀", "a", "F",
        ];
        for _ in 0..10_000 {
            let len = rng.below(60);
            let body: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            let text = match rng.below(3) {
                0 => format!("U&'{body}'"),
                1 => format!("U&\"{body}\""),
                _ => body,
            };
            check_invariants(&text);
        }
    }
}
