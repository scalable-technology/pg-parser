//! Escape string values (M2b-6): the contents of an `E'...'` token.
//!
//! Mirrors PostgreSQL 17's `scan.l` `<xe>` and `<xeu>` states, with the
//! server encoding UTF8, as libpg_query runs (its patches do not change these
//! rules):
//! - `{xqdouble}` `''` adds one `'`.
//! - `{xeescape}` `\` and any byte but `0`-`7`: `unescape_single_char` maps
//!   `b f n r t v` to their control bytes and keeps every other byte, so `\'`
//!   is a quote (`backslash_quote = safe_encoding` allows it under UTF8) and
//!   `\é` is `é`.
//! - `{xeoctesc}` `\` and 1 to 3 octal digits: one byte, the value mod 256.
//! - `{xehexesc}` `\x` and 1 or 2 hex digits: one byte. `\x` with no hex digit
//!   is `{xeescape}`, so it is `x`.
//! - `{xeunicode}` `\uXXXX` or `\UXXXXXXXX`; fewer digits is
//!   `{xeunicodefail}`, "invalid Unicode escape". A UTF-16 high surrogate
//!   must be followed at once by a `\u` or `\U` low surrogate (`<xeu>`), else
//!   "invalid Unicode surrogate pair"; a lone low surrogate is the same error.
//!   `addunicode` rejects 0 and values above U+10FFFF as "invalid Unicode
//!   escape value".
//! - A quote, then whitespace holding a newline, then a quote, continues the
//!   string (`{quotecontinue}`; libpg_query patch 04 allows no comment there).
//!   The lexer keeps a continued string as one token.
//! - At the end, `pg_verifymbstr` rejects a NUL byte or invalid UTF-8 made by
//!   the escapes: "invalid byte sequence for encoding "UTF8": 0x..".

use crate::error::{Error, Result};

/// The value of an escape string token ([`crate::TokenKind::EscapeStringLiteral`]).
///
/// `text` is the token's source text, from the `E` prefix to the last quote,
/// with any continuation (`E'a'` newline `'b'`) inside it. `offset` is the
/// token's start byte in the SQL; errors point at it, or at the escape that
/// failed. Text that is not one whole escape string token is an error, never
/// a panic.
pub fn escape_string(text: &str, offset: usize) -> Result<String> {
    let syntax = |message: &str, at: usize| Error::Syntax {
        message: message.into(),
        offset: offset.saturating_add(at),
    };
    let malformed = || syntax("invalid escape string token", 0);
    let bytes = text.as_bytes();
    if !matches!(bytes, [b'E' | b'e', b'\'', ..]) {
        return Err(malformed());
    }
    // Every escape makes at most as many bytes as it spans.
    let mut value = Vec::with_capacity(bytes.len());
    let mut i = 2;
    loop {
        let Some(&byte) = bytes.get(i) else {
            return Err(malformed());
        };
        match byte {
            b'\'' if bytes.get(i + 1) == Some(&b'\'') => {
                value.push(b'\'');
                i += 2;
            }
            b'\'' => {
                i += 1;
                match continuation(bytes, i) {
                    Some(next) => i = next,
                    None if i == bytes.len() => break,
                    None => return Err(malformed()),
                }
            }
            b'\\' => {
                let Some(&next) = bytes.get(i + 1) else {
                    return Err(malformed());
                };
                match next {
                    b'u' | b'U' => {
                        let start = i;
                        let (code, end) = unicode_escape(bytes, i).map_err(|m| syntax(m, i))?;
                        let code = if is_high_surrogate(code) {
                            // `<xeu>`: only a low surrogate escape may follow.
                            let (low, low_end) = match bytes.get(end..end + 2) {
                                Some([b'\\', b'u' | b'U']) => {
                                    unicode_escape(bytes, end).map_err(|m| syntax(m, end))?
                                }
                                _ => return Err(syntax(SURROGATE_PAIR, end)),
                            };
                            if !is_low_surrogate(low) {
                                return Err(syntax(SURROGATE_PAIR, end));
                            }
                            i = low_end;
                            0x1_0000 + ((code - 0xd800) << 10) + (low - 0xdc00)
                        } else if is_low_surrogate(code) {
                            return Err(syntax(SURROGATE_PAIR, i));
                        } else {
                            i = end;
                            code
                        };
                        // addunicode: is_valid_unicode_codepoint is 1..=10FFFF;
                        // surrogates never reach here.
                        let ch = char::from_u32(code)
                            .filter(|ch| *ch != '\0')
                            .ok_or_else(|| syntax("invalid Unicode escape value", start))?;
                        let mut utf8 = [0; 4];
                        value.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
                    }
                    b'0'..=b'7' => {
                        // strtoul of up to 3 octal digits, cast to unsigned char.
                        let (code, end) = digits(bytes, i + 1, 3, 8);
                        value.push(code as u8);
                        i = end;
                    }
                    b'x' if bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit) => {
                        let (code, end) = digits(bytes, i + 2, 2, 16);
                        value.push(code as u8);
                        i = end;
                    }
                    _ => {
                        // unescape_single_char. A multibyte char's lead byte
                        // is kept; its other bytes follow as plain text.
                        value.push(match next {
                            b'b' => 0x08,
                            b'f' => 0x0c,
                            b'n' => b'\n',
                            b'r' => b'\r',
                            b't' => b'\t',
                            b'v' => 0x0b,
                            other => other,
                        });
                        i += 2;
                    }
                }
            }
            other => {
                value.push(other);
                i += 1;
            }
        }
    }
    // PostgreSQL runs pg_verifymbstr only when an escape made a NUL or
    // high-bit byte (saw_non_ascii). Without one the value is plain text
    // copied from valid UTF-8 SQL, which passes the check, except for a raw
    // NUL; pg_query refuses SQL with a NUL in it, so checking always is the
    // same verdict on every input the oracle can see, and fails closed.
    verify_utf8(value).map_err(|message| syntax(&message, 0))
}

const SURROGATE_PAIR: &str = "invalid Unicode surrogate pair";

fn is_high_surrogate(code: u32) -> bool {
    (0xd800..=0xdbff).contains(&code)
}

fn is_low_surrogate(code: u32) -> bool {
    (0xdc00..=0xdfff).contains(&code)
}

/// `{quotecontinue}` after the quote that ends at `at`: whitespace holding a
/// newline, then a quote. Returns the index after that quote.
fn continuation(bytes: &[u8], at: usize) -> Option<usize> {
    let mut i = at;
    let mut newline = false;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\n' | b'\r' => newline = true,
            b' ' | b'\t' | 0x0b | 0x0c => {}
            b'\'' if newline => return Some(i + 1),
            _ => return None,
        }
        i += 1;
    }
    None
}

/// Up to `max` digits in `radix` from `at`: their value and the index after
/// them. At most 3 octal or 8 hex digits, so the value fits in a `u32`.
fn digits(bytes: &[u8], at: usize, max: usize, radix: u32) -> (u32, usize) {
    let mut code = 0u32;
    let mut i = at;
    while i - at < max {
        let Some(digit) = bytes.get(i).and_then(|b| char::from(*b).to_digit(radix)) else {
            break;
        };
        code = code.wrapping_mul(radix).wrapping_add(digit);
        i += 1;
    }
    (code, i)
}

/// `{xeunicode}` at `at` (a backslash then `u` or `U`): the code point and
/// the index after it. Fewer than 4 (`\u`) or 8 (`\U`) hex digits is
/// `{xeunicodefail}`.
fn unicode_escape(bytes: &[u8], at: usize) -> std::result::Result<(u32, usize), &'static str> {
    let count = if bytes.get(at + 1) == Some(&b'U') {
        8
    } else {
        4
    };
    let (code, end) = digits(bytes, at + 2, count, 16);
    if end - (at + 2) < count {
        return Err("invalid Unicode escape");
    }
    Ok((code, end))
}

/// pg_verifymbstr for UTF8: the first NUL byte or invalid sequence is an
/// error that shows its bytes as report_invalid_encoding does.
fn verify_utf8(value: Vec<u8>) -> std::result::Result<String, String> {
    let bad = match std::str::from_utf8(&value) {
        Ok(text) => text.find('\0'),
        Err(error) => {
            let valid = value.get(..error.valid_up_to()).unwrap_or_default();
            Some(valid.iter().position(|b| *b == 0).unwrap_or(valid.len()))
        }
    };
    let Some(at) = bad else {
        return String::from_utf8(value).map_err(|_| invalid_encoding(&[]));
    };
    let rest = value.get(at..).unwrap_or_default();
    // pg_utf_mblen of the lead byte, cut to what is left.
    let len = match rest.first() {
        Some(lead) if lead & 0xe0 == 0xc0 => 2,
        Some(lead) if lead & 0xf0 == 0xe0 => 3,
        Some(lead) if lead & 0xf8 == 0xf0 => 4,
        _ => 1,
    };
    Err(invalid_encoding(rest.get(..len).unwrap_or(rest)))
}

fn invalid_encoding(bytes: &[u8]) -> String {
    let shown: Vec<String> = bytes.iter().map(|b| format!("0x{b:02x}")).collect();
    format!(
        "invalid byte sequence for encoding \"UTF8\": {}",
        shown.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax(message: &str, offset: usize) -> Error {
        Error::Syntax {
            message: message.into(),
            offset,
        }
    }

    fn value(text: &str) -> Result<String> {
        escape_string(text, 0)
    }

    #[test]
    fn plain_text_and_doubled_quotes() {
        assert_eq!(value("E''"), Ok(String::new()));
        assert_eq!(value("e'abc'"), Ok("abc".into()));
        assert_eq!(value("E'a''b'"), Ok("a'b".into()));
        assert_eq!(value("E''''"), Ok("'".into()));
        assert_eq!(value("E'é😀'"), Ok("é😀".into()));
    }

    #[test]
    fn single_char_escapes() {
        assert_eq!(
            value(r"E'\b\f\n\r\t\v'"),
            Ok("\u{8}\u{c}\n\r\t\u{b}".into())
        );
        // Any other byte is kept: quote, backslash, letters, newline.
        assert_eq!(value(r"E'\'\\\a\z\q'"), Ok(r"'\azq".into()));
        assert_eq!(value("E'\\\nx'"), Ok("\nx".into()));
        // A multibyte char after a backslash is kept whole.
        assert_eq!(value(r"E'\é\😀'"), Ok("é😀".into()));
        // `\x` with no hex digit is `x`.
        assert_eq!(value(r"E'\x\xg'"), Ok("xxg".into()));
    }

    #[test]
    fn octal_escapes() {
        assert_eq!(value(r"E'\101\60\7'"), Ok("A0\u{7}".into()));
        // At most three digits.
        assert_eq!(value(r"E'\1011'"), Ok("A1".into()));
        // The value is cut to one byte: \501 is 0x141, so 0x41.
        assert_eq!(value(r"E'\501'"), Ok("A".into()));
        assert_eq!(value(r"E'\303\251'"), Ok("é".into()));
    }

    #[test]
    fn hex_escapes() {
        assert_eq!(value(r"E'\x41\x4a\xA'"), Ok("AJ\n".into()));
        // At most two digits.
        assert_eq!(value(r"E'\x414'"), Ok("A4".into()));
        assert_eq!(value(r"E'\xC3\xA9'"), Ok("é".into()));
        assert_eq!(value(r"E'\xF0\x9F\x98\x80'"), Ok("😀".into()));
    }

    #[test]
    fn unicode_escapes() {
        assert_eq!(value(r"E'\u0041\u00e9\U0001F600'"), Ok("Aé😀".into()));
        assert_eq!(value(r"E'\uD7FF\uE000'"), Ok("\u{d7ff}\u{e000}".into()));
        assert_eq!(value(r"E'\U0010FFFF'"), Ok("\u{10ffff}".into()));
        // A fifth hex digit is plain text.
        assert_eq!(value(r"E'\u00411'"), Ok("A1".into()));
    }

    #[test]
    fn surrogate_pairs() {
        for text in [
            r"E'\uD800\uDC00'",
            r"E'\uD800\U0000DC00'",
            r"E'\U0000D800\uDC00'",
        ] {
            assert_eq!(value(text), Ok("\u{10000}".into()), "{text}");
        }
        assert_eq!(value(r"E'\uDBFF\uDFFF'"), Ok("\u{10ffff}".into()));
        assert_eq!(value(r"E'\uD83D\uDE00x'"), Ok("😀x".into()));
    }

    #[test]
    fn bad_surrogates_are_rejected() {
        let pair = "invalid Unicode surrogate pair";
        // A lone low surrogate: the error points at it.
        assert_eq!(escape_string(r"E'a\uDC00'", 10), Err(syntax(pair, 13)));
        assert_eq!(value(r"E'\U0000DFFF'"), Err(syntax(pair, 2)));
        // A high surrogate then anything but a low surrogate: the error
        // points at what follows the high surrogate.
        assert_eq!(value(r"E'\uD800'"), Err(syntax(pair, 8)));
        assert_eq!(value(r"E'\uD800x'"), Err(syntax(pair, 8)));
        assert_eq!(value(r"E'\uD800\u0041'"), Err(syntax(pair, 8)));
        assert_eq!(value(r"E'\uD800\uD800'"), Err(syntax(pair, 8)));
        assert_eq!(value(r"E'\uD800\x41'"), Err(syntax(pair, 8)));
        assert_eq!(value(r"E'\uD800'''"), Err(syntax(pair, 8)));
        // `<xeu>` has no quote rule, so a continuation cannot split a pair.
        assert_eq!(value("E'\\uD800'\n'\\uDC00'"), Err(syntax(pair, 8)));
        // A malformed escape after the high surrogate is that error instead.
        assert_eq!(
            value(r"E'\uD800\u12'"),
            Err(syntax("invalid Unicode escape", 8))
        );
    }

    #[test]
    fn short_unicode_escapes_are_rejected() {
        let short = "invalid Unicode escape";
        for text in [
            r"E'\u'",
            r"E'\u1'",
            r"E'\u12'",
            r"E'\u123'",
            r"E'\u12g4'",
            r"E'\U'",
            r"E'\U0001F60'",
            r"E'\U0041'",
        ] {
            assert_eq!(value(text), Err(syntax(short, 2)), "{text}");
        }
    }

    #[test]
    fn out_of_range_unicode_values_are_rejected() {
        let bad = "invalid Unicode escape value";
        for text in [
            r"E'\u0000'",
            r"E'\U00000000'",
            r"E'\U00110000'",
            r"E'\UFFFFFFFF'",
        ] {
            assert_eq!(value(text), Err(syntax(bad, 2)), "{text}");
        }
    }

    #[test]
    fn invalid_utf8_and_nul_are_rejected() {
        let encoding = |bytes: &str| {
            syntax(
                &format!("invalid byte sequence for encoding \"UTF8\": {bytes}"),
                4,
            )
        };
        let check = |text: &str, bytes: &str| {
            assert_eq!(escape_string(text, 4), Err(encoding(bytes)), "{text}");
        };
        check(r"E'\000'", "0x00");
        check(r"E'\0'", "0x00");
        check(r"E'a\400'", "0x00");
        check(r"E'\x00'", "0x00");
        check(r"E'\xC3'", "0xc3");
        check(r"E'\xff'", "0xff");
        check(r"E'\x80'", "0x80");
        check(r"E'\xC3\x41'", "0xc3 0x41");
        check(r"E'\xE2\x82'", "0xe2 0x82");
        check(r"E'\xC0\x80'", "0xc0 0x80");
        check(r"E'\xED\xA0\x80'", "0xed 0xa0 0x80");
        check(r"E'\xF4\x90\x80\x80'", "0xf4 0x90 0x80 0x80");
        check(r"E'ok\xE2\x82\xACthen\xF0'", "0xf0");
        // The check runs once, over the whole continued string.
        assert_eq!(value("E'\\xC3'\n'\\xA9'"), Ok("é".into()));
    }

    #[test]
    fn continuation() {
        assert_eq!(value("E'a'\n'b'"), Ok("ab".into()));
        assert_eq!(value("E'a' \t\r\n\x0b\x0c 'b'\r'c'"), Ok("abc".into()));
        assert_eq!(value("E'a\\''\n'\\x41'"), Ok("a'A".into()));
        assert_eq!(value("E'a'''\n''''"), Ok("a''".into()));
    }

    #[test]
    fn malformed_token_text_is_rejected() {
        for text in [
            "",
            "E",
            "E'",
            "'a'",
            "U&'a'",
            "E'a",
            "E'a\\'",
            "E'\\",
            "E'a'b",
            "E'a' 'b'",
            "E'a'\n",
            "E'a'\n'b",
            "E'a'\n--c\n'b'",
            "E'a'x",
        ] {
            let result = escape_string(text, 3);
            assert!(
                matches!(result, Err(Error::Syntax { offset: 3, .. })),
                "{text:?}: {result:?}"
            );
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
        match escape_string(text, 5) {
            Ok(value) => {
                assert!(!value.contains('\0'), "{text:?}");
                // Every escape is at least as long as what it makes.
                assert!(value.len() <= text.len(), "{text:?}");
            }
            Err(Error::Syntax { offset, .. }) => {
                assert!((5..=5 + text.len()).contains(&offset), "{text:?}");
            }
            Err(other) => panic!("{text:?}: {other:?}"),
        }
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        // Raw bytes, made into text the way a caller would, with and without
        // the `E'` prefix and closing quote.
        for _ in 0..5_000 {
            let len = rng.below(200);
            let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            let text = String::from_utf8_lossy(&bytes);
            check_invariants(&text);
            check_invariants(&format!("E'{text}'"));
        }
        // Text built from the pieces that matter here, so escapes, quotes,
        // continuations and multibyte chars are common.
        const PIECES: [&str; 24] = [
            "a", "'", "''", "\\", "\\'", "\\\\", "\\u", "\\U", "\\x", "\\0", "\\7", "\\n", "D800",
            "DC00", "0000", "00", "1", "f", "F", "C3", "é", "😀", "\n", " ",
        ];
        for _ in 0..20_000 {
            let len = rng.below(40);
            let body: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            check_invariants(&body);
            check_invariants(&format!("E'{body}'"));
        }
    }
}
