//! String constant values (M2b-5): the contents of a `'...'` or
//! `$tag$...$tag$` token, as PostgreSQL 17's scanner puts them in `yylval`.
//!
//! Mirrors `scan.l` with libpg_query's patches and the server settings in the
//! crate docs (`standard_conforming_strings = on`):
//! - `<xq>`: inside `'...'` a backslash is an ordinary character; `''`
//!   (`xqdouble`) adds one `'`; every other byte is kept as written.
//! - `<xqs>` `{quotecontinue}`: after a closing quote, whitespace that holds
//!   at least one newline and then another `'` continues the same literal.
//!   Nothing is added for the gap. libpg_query patch 04 makes comments
//!   tokens, so a `--` or `/* */` comment in the gap ends the literal instead.
//! - `<xdolq>`: a dollar-quoted body is kept exactly, with no undoubling and
//!   no escapes. The literal ends at the first copy of its opening tag.
//!
//! `E'...'` is `escapes.rs`, `U&'...'` is `unicode.rs`, `B'...'` and `X'...'`
//! are `numbers.rs`. `N'...'` is an `NCHAR` token and then a plain `'...'`
//! token, decoded here.

use crate::error::{Error, Result};

/// The value of a plain string literal token ([`crate::TokenKind::StringLiteral`]).
///
/// `text` is the token's source text, quotes included (`'a''b'`), and may
/// hold continuations (`'a'` newline `'b'`); `offset` is the token's start
/// byte in the SQL, used in the error. Text that is not one whole literal is
/// an error, never a panic.
pub fn string_literal(text: &str, offset: usize) -> Result<String> {
    let malformed = || Error::Syntax {
        message: "invalid string literal token".into(),
        offset,
    };
    let mut start = match text.as_bytes().first() {
        Some(b'\'') => 1,
        _ => return Err(malformed()),
    };
    let mut value = String::with_capacity(text.len());
    loop {
        // `<xq>{xqinside}`: every byte up to the next quote is kept. The
        // quote is ASCII, so both ends of the slice are char boundaries.
        let rest = text.get(start..).ok_or_else(malformed)?;
        let quote = start + rest.find('\'').ok_or_else(malformed)?;
        value.push_str(text.get(start..quote).ok_or_else(malformed)?);
        let after = quote + 1;
        if text.as_bytes().get(after) == Some(&b'\'') {
            // `{xqdouble}` is longer than `{quote}`, so flex takes it first.
            value.push('\'');
            start = after + 1;
        } else if after == text.len() {
            return Ok(value);
        } else {
            // `<xqs>`: only a continuation may follow inside one token.
            start = quote_continue(text, after).ok_or_else(malformed)?;
        }
    }
}

/// The value of a dollar-quoted string token
/// ([`crate::TokenKind::DollarQuotedString`]): the body between the opening
/// and closing tag, unchanged.
///
/// `text` is the token's source text, both tags included (`$tag$...$tag$`);
/// `offset` is the token's start byte in the SQL, used in the error. Text
/// that is not one whole dollar-quoted string is an error, never a panic.
pub fn dollar_quoted_string(text: &str, offset: usize) -> Result<String> {
    let malformed = || Error::Syntax {
        message: "invalid dollar-quoted string token".into(),
        offset,
    };
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'$') {
        return Err(malformed());
    }
    // `{dolqdelim}` is `\$({dolq_start}{dolq_cont}*)?\$`.
    let tag_end = 1 + bytes
        .get(1..)
        .and_then(|rest| rest.iter().position(|&b| b == b'$'))
        .ok_or_else(malformed)?;
    let tag = text.get(..=tag_end).ok_or_else(malformed)?;
    let name = bytes.get(1..tag_end).ok_or_else(malformed)?;
    let valid_name = match name.split_first() {
        None => true,
        Some((first, rest)) => {
            is_dolq_start(*first) && rest.iter().all(|b| is_dolq_start(*b) || b.is_ascii_digit())
        }
    };
    if !valid_name {
        return Err(malformed());
    }
    // `<xdolq>` ends the literal at the first copy of the opening tag, and
    // that copy must be the end of this token.
    let rest = text.get(tag_end + 1..).ok_or_else(malformed)?;
    let body_len = rest.find(tag).ok_or_else(malformed)?;
    if body_len + tag.len() != rest.len() {
        return Err(malformed());
    }
    rest.get(..body_len)
        .map(str::to_owned)
        .ok_or_else(malformed)
}

/// `{dolq_start}`: `[A-Za-z\200-\377_]`. Every byte of a non-ASCII char is
/// in `\200-\377`, so a tag may hold any non-ASCII char.
fn is_dolq_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// `{quotecontinue}` with patch 04: if `text[at..]` starts with whitespace
/// that holds a newline and then a `'`, the index just past that `'`.
///
/// `{whitespace_with_newline}` is `[ \t\f\v]* [\n\r] [ \t\n\r\f\v]*`, which
/// is any run of `scan.l` `{space}` bytes with at least one newline in it.
pub fn quote_continue(text: &str, at: usize) -> Option<usize> {
    let gap = text.as_bytes().get(at..)?;
    let len = gap.iter().take_while(|b| is_space(**b)).count();
    let newline = gap.get(..len)?.iter().any(|b| matches!(b, b'\n' | b'\r'));
    (newline && gap.get(len) == Some(&b'\'')).then_some(at + len + 1)
}

/// `scan.l` `{space}`: `[ \t\n\r\f\v]`.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn malformed(text: &str) -> bool {
        matches!(
            string_literal(text, 5),
            Err(Error::Syntax { offset: 5, .. })
        )
    }

    #[test]
    fn plain_literal_keeps_its_bytes() {
        assert_eq!(string_literal("''", 0), Ok(String::new()));
        assert_eq!(string_literal("'abc'", 0), Ok("abc".into()));
        assert_eq!(string_literal("'é€😀'", 0), Ok("é€😀".into()));
        assert_eq!(string_literal("' \t\n '", 0), Ok(" \t\n ".into()));
        assert_eq!(string_literal("'$$ -- /* */'", 0), Ok("$$ -- /* */".into()));
        assert_eq!(string_literal("'a\0b'", 0), Ok("a\0b".into()));
    }

    #[test]
    fn backslash_is_ordinary_with_standard_conforming_strings() {
        assert_eq!(string_literal(r"'a\nb'", 0), Ok(r"a\nb".into()));
        assert_eq!(string_literal(r"'\'", 0), Ok(r"\".into()));
        assert_eq!(string_literal(r"'\\'", 0), Ok(r"\\".into()));
        // `\'` does not escape the quote: `'\''` is `\` then `''` undoubled.
        assert_eq!(string_literal(r"'\'''", 0), Ok(r"\'".into()));
    }

    #[test]
    fn doubled_quote_is_one_quote() {
        assert_eq!(string_literal("'a''b'", 0), Ok("a'b".into()));
        assert_eq!(string_literal("''''", 0), Ok("'".into()));
        assert_eq!(string_literal("''''''", 0), Ok("''".into()));
        assert_eq!(string_literal("'''a'''", 0), Ok("'a'".into()));
    }

    #[test]
    fn continuation_joins_segments_with_nothing_between() {
        assert_eq!(string_literal("'a'\n'b'", 0), Ok("ab".into()));
        assert_eq!(string_literal("'a'\r'b'", 0), Ok("ab".into()));
        assert_eq!(string_literal("'a'\r\n'b'", 0), Ok("ab".into()));
        assert_eq!(
            string_literal("'a' \t\x0b\x0c\n \x0b\x0c\t\n'b'", 0),
            Ok("ab".into())
        );
        assert_eq!(string_literal("'a'\n''\n'b'", 0), Ok("ab".into()));
        assert_eq!(string_literal("'a'\n'''b'", 0), Ok("a'b".into()));
        assert_eq!(string_literal("'a'''\n'b'", 0), Ok("a'b".into()));
        assert_eq!(string_literal("'a'\n''", 0), Ok("a".into()));
        assert_eq!(string_literal("''\n''\n''", 0), Ok(String::new()));
    }

    #[test]
    fn continuation_needs_a_newline_and_no_comment() {
        for text in [
            "'a' 'b'",
            "'a'\t\x0b\x0c'b'",
            "'a' -- c\n'b'",
            "'a'\n-- c\n'b'",
            "'a' /* c */\n'b'",
            "'a'\n/* c */'b'",
            "'a'\nb'",
            "'a'\n",
            "'a' ",
        ] {
            assert!(malformed(text), "{text:?}");
        }
    }

    #[test]
    fn plain_literal_rejects_malformed_token_text() {
        for text in [
            "", "'", "a", "'a", "a'", "'a'b'", "'a'''b", "\"a\"", "E'a'", "$$a$$", "'a'\n'",
            "'a'\n'b",
        ] {
            assert!(malformed(text), "{text:?}");
        }
    }

    #[test]
    fn quote_continue_finds_the_reopening_quote() {
        assert_eq!(quote_continue("'a'\n'b'", 3), Some(5));
        assert_eq!(quote_continue("\r\n\t'", 0), Some(4));
        assert_eq!(quote_continue(" '", 0), None);
        assert_eq!(quote_continue("\n", 0), None);
        assert_eq!(quote_continue("\nx'", 0), None);
        assert_eq!(quote_continue("", 0), None);
        assert_eq!(quote_continue("\n'", 9), None);
    }

    #[test]
    fn dollar_body_is_kept_exactly() {
        assert_eq!(dollar_quoted_string("$$$$", 0), Ok(String::new()));
        assert_eq!(dollar_quoted_string("$$a''b$$", 0), Ok("a''b".into()));
        assert_eq!(dollar_quoted_string(r"$$a\nb$$", 0), Ok(r"a\nb".into()));
        assert_eq!(dollar_quoted_string("$t$x$$y$t$", 0), Ok("x$$y".into()));
        assert_eq!(dollar_quoted_string("$tag$$tag$", 0), Ok(String::new()));
        assert_eq!(
            dollar_quoted_string("$_x9$ $ $_x$_x9$", 0),
            Ok(" $ $_x".into())
        );
        assert_eq!(dollar_quoted_string("$é$ü$é$", 0), Ok("ü".into()));
        assert_eq!(dollar_quoted_string("$a$$b$a$", 0), Ok("$b".into()));
        assert_eq!(
            dollar_quoted_string("$a$ $b$ inner $b$ $a$", 0),
            Ok(" $b$ inner $b$ ".into())
        );
        assert_eq!(
            dollar_quoted_string("$A$ $a$ $A$", 0),
            Ok(" $a$ ".into()),
            "tags are case sensitive"
        );
    }

    #[test]
    fn dollar_rejects_malformed_token_text() {
        for text in [
            "",
            "$",
            "$$",
            "$$$",
            "$a$",
            "$a$a$",
            "$a$$a$x",
            "$a$$a$$a$",
            "$$a$$b$$",
            "$1$$1$",
            "$a b$$a b$",
            "'a'",
            "$a$x$b$",
        ] {
            let result = dollar_quoted_string(text, 4);
            assert!(
                matches!(result, Err(Error::Syntax { offset: 4, .. })),
                "{text:?}: {result:?}"
            );
        }
    }

    #[test]
    fn long_literals_decode_in_linear_time() {
        let body = "''".repeat(200_000);
        let value = string_literal(&format!("'{body}'"), 0);
        assert_eq!(value.map(|v| v.len()), Ok(200_000));
        let text = "'a'\n".repeat(100_000) + "''";
        assert_eq!(string_literal(&text, 0).map(|v| v.len()), Ok(100_000));
        let tag = format!("${}$", "t".repeat(1_000));
        let text = format!("{tag}{}{tag}", "$t".repeat(100_000));
        let value = dollar_quoted_string(&text, 0);
        assert_eq!(value.map(|v| v.len()), Ok(200_000));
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
        match string_literal(text, 0) {
            // Only quote bytes and continuation gaps are dropped.
            Ok(value) => assert!(value.len() + 2 <= text.len(), "{text:?}"),
            Err(Error::Syntax { offset: 0, .. }) => {}
            Err(other) => panic!("{text:?}: {other:?}"),
        }
        match dollar_quoted_string(text, 0) {
            Ok(value) => {
                assert!(value.len() + 4 <= text.len(), "{text:?}");
                assert!(text.contains(&value), "{text:?}");
            }
            Err(Error::Syntax { offset: 0, .. }) => {}
            Err(other) => panic!("{text:?}: {other:?}"),
        }
        for at in [0, 1, text.len() / 2, text.len(), text.len() + 1] {
            if let Some(end) = quote_continue(text, at) {
                assert!(end > at && end <= text.len(), "{text:?} at {at}");
            }
        }
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        // Raw bytes, made into text the way a caller would.
        for _ in 0..5_000 {
            let len = rng.below(200);
            let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            check_invariants(&String::from_utf8_lossy(&bytes));
        }
        // Text built from the pieces that matter here, so quotes, tags,
        // newlines and multibyte chars are common.
        const PIECES: [&str; 14] = [
            "a", "'", "''", "$", "$$", "$a$", "\n", "\r", " ", "\x0b", "é", "😀", "\\", "--",
        ];
        for _ in 0..10_000 {
            let len = rng.below(60);
            let mut text: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            match rng.below(3) {
                0 => text = format!("'{text}'"),
                1 => text = format!("$a${text}$a$"),
                _ => {}
            }
            check_invariants(&text);
        }
    }
}
