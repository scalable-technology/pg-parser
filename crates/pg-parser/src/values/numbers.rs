//! Number and bit string values (M2b-7): the `A_Const` value that an
//! integer, float, `B'...'` or `X'...'` token stands for.
//!
//! Mirrors PostgreSQL 17's `scan.l` and `gram.y`:
//! - `{decinteger}`, `{hexinteger}`, `{octinteger}` and `{bininteger}` call
//!   `process_integer_literal`. It runs `pg_strtoint32_safe`, which reads the
//!   `0x`/`0o`/`0b` prefix itself (either case) and skips each `_` between
//!   digits. A value that fits `int32` is an `ICONST` (`A_Const.ival`). Any
//!   failure, overflow above `2147483647` included, makes the token an
//!   `FCONST` whose string is the source text verbatim (`A_Const.fval`), so
//!   `0x8000_0000` keeps its prefix and underscores.
//! - `{numeric}` and `{real}` (`1.5`, `.5`, `1.`, `1e5`) are `FCONST` with the
//!   source text verbatim, underscores included (`1_000.5_0`).
//! - `{xbstart}` and `{xhstart}` start the literal buffer with a lowercase
//!   `b` or `x` and add every byte up to the closing quote, unchecked; the
//!   `bit` type's input function checks the digits later, so `B'12'` and
//!   `X'G'` are valid here. A quote that a newline-holding run of whitespace
//!   follows, then another quote, continues the literal (`{quotecontinue}`;
//!   libpg_query's patch 04 allows no comments in that run).
//!
//! No token holds a sign: `-1` is `-` and `1`, and the grammar negates the
//! constant (M2d).

use crate::error::{Error, Result};

/// The `val` of the `A_Const` that a number or bit string token makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstValue {
    /// `ICONST`: `A_Const.ival`.
    Integer(i32),
    /// `FCONST`: `A_Const.fval`, the token's source text verbatim.
    Float(String),
    /// `BCONST` or `XCONST`: `A_Const.bsval`, `b` or `x` then the digits.
    BitString(String),
}

/// The value of a number token ([`crate::TokenKind::IntegerLiteral`] or
/// [`crate::TokenKind::FloatLiteral`]), as `process_integer_literal` gives it.
///
/// `text` is the token's source text. A float's text never parses as an
/// integer (it holds `.` or an exponent), so it comes back as
/// [`ConstValue::Float`] unchanged, exactly as `scan.l` copies it.
pub fn number(text: &str) -> ConstValue {
    match integer(text) {
        Some(value) => ConstValue::Integer(value),
        None => ConstValue::Float(text.to_owned()),
    }
}

/// `pg_strtoint32_safe` on an unsigned token: an optional `0x`/`0o`/`0b`
/// prefix (either case), then digits of that base, each `_` followed by a
/// digit. `None` if the text is anything else or the value exceeds
/// `i32::MAX`. One pass that stops at the first overflow, so a long digit
/// string costs only its length.
pub(crate) fn integer(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    let (radix, digits) = match bytes {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        [b'0', b'o' | b'O', rest @ ..] => (8, rest),
        [b'0', b'b' | b'B', rest @ ..] => (2, rest),
        _ => (10, bytes),
    };
    // A decimal number starts with a digit; a prefix may be followed by `_`.
    let digits = match digits {
        [b'_', rest @ ..] if radix != 10 => rest,
        _ => digits,
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i32 = 0;
    let mut after_digit = false;
    for &b in digits {
        if b == b'_' {
            // An underscore must sit between two digits.
            if !after_digit {
                return None;
            }
            after_digit = false;
            continue;
        }
        let digit = char::from(b).to_digit(radix)?;
        value = value.checked_mul(radix as i32)?.checked_add(digit as i32)?;
        after_digit = true;
    }
    after_digit.then_some(value)
}

/// The value of a bit string token ([`crate::TokenKind::BitStringLiteral`] or
/// [`crate::TokenKind::HexStringLiteral`]).
///
/// `text` is the token's source text, prefix and quotes included, with any
/// continuation segments (`B'10'\n'01'`); `offset` is the token's start byte
/// in the SQL, used in the error. Text that is not one whole bit string token
/// is an error, never a panic.
pub fn bit_string(text: &str, offset: usize) -> Result<ConstValue> {
    let malformed = || Error::Syntax {
        message: "invalid bit string token".into(),
        offset,
    };
    let (marker, mut rest) = if let Some(rest) = text.strip_prefix(['b', 'B']) {
        ('b', rest)
    } else if let Some(rest) = text.strip_prefix(['x', 'X']) {
        ('x', rest)
    } else {
        return Err(malformed());
    };
    let mut value = String::with_capacity(text.len());
    value.push(marker);
    // Each pass reads one `'...'` segment; `xbinside` and `xhinside` hold no
    // quote. Between segments only scanner whitespace with a newline may
    // appear. Every step is a linear scan of bytes it then moves past, so
    // the whole decode is too.
    loop {
        let body = rest.strip_prefix('\'').ok_or_else(malformed)?;
        let (contents, after) = body.split_once('\'').ok_or_else(malformed)?;
        value.push_str(contents);
        if after.is_empty() {
            return Ok(ConstValue::BitString(value));
        }
        let next = after.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        // `next` is a suffix of `after`, so the gap is cut by length; a
        // suffix compare would read the whole rest of the token each pass.
        let space = after
            .get(..after.len() - next.len())
            .ok_or_else(malformed)?;
        if next.is_empty() || !space.contains(['\n', '\r']) {
            return Err(malformed());
        }
        rest = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(value: i32) -> ConstValue {
        ConstValue::Integer(value)
    }

    fn float(text: &str) -> ConstValue {
        ConstValue::Float(text.into())
    }

    fn bits(text: &str) -> ConstValue {
        ConstValue::BitString(text.into())
    }

    #[test]
    fn decimal_integers_up_to_i32_max() {
        assert_eq!(number("0"), int(0));
        assert_eq!(number("7"), int(7));
        assert_eq!(number("007"), int(7));
        assert_eq!(number("2147483647"), int(i32::MAX));
        assert_eq!(number("00000000000000000000000002147483647"), int(i32::MAX));
        assert_eq!(number("2147483648"), float("2147483648"));
        assert_eq!(number("4294967296"), float("4294967296"));
        let huge = "9".repeat(10_000);
        assert_eq!(number(&huge), float(&huge));
        let zeros = format!("{}1", "0".repeat(10_000));
        assert_eq!(number(&zeros), int(1));
    }

    #[test]
    fn underscores_are_skipped_for_ival_and_kept_in_fval() {
        assert_eq!(number("1_000"), int(1000));
        assert_eq!(number("1_2_3"), int(123));
        assert_eq!(number("2_147_483_647"), int(i32::MAX));
        assert_eq!(number("2_147_483_648"), float("2_147_483_648"));
        assert_eq!(number("1_000_000_000_0"), float("1_000_000_000_0"));
    }

    #[test]
    fn prefixed_integers_in_either_case() {
        assert_eq!(number("0x1F"), int(31));
        assert_eq!(number("0X1f"), int(31));
        assert_eq!(number("0x1e5"), int(485));
        assert_eq!(number("0o17"), int(15));
        assert_eq!(number("0O17"), int(15));
        assert_eq!(number("0b101"), int(5));
        assert_eq!(number("0B101"), int(5));
        // An underscore may follow the prefix.
        assert_eq!(number("0x_1"), int(1));
        assert_eq!(number("0o_7"), int(7));
        assert_eq!(number("0B_1"), int(1));
        assert_eq!(number("0x7FFF_FFFF"), int(i32::MAX));
        assert_eq!(number("0x7FFFFFFF"), int(i32::MAX));
        assert_eq!(number("0x80000000"), float("0x80000000"));
        assert_eq!(number("0x8000_0000"), float("0x8000_0000"));
        assert_eq!(number("0xFFFFFFFF"), float("0xFFFFFFFF"));
        assert_eq!(number("0o17777777777"), int(i32::MAX));
        assert_eq!(number("0o20000000000"), float("0o20000000000"));
        let max = format!("0b{}", "1".repeat(31));
        assert_eq!(number(&max), int(i32::MAX));
        let over = format!("0b1{}", "0".repeat(31));
        assert_eq!(number(&over), float(&over));
        let zeros = format!("0x{}7FFFFFFF", "0".repeat(10_000));
        assert_eq!(number(&zeros), int(i32::MAX));
    }

    #[test]
    fn floats_are_verbatim() {
        for text in [
            "1.5",
            ".5",
            "1.",
            "1.e5",
            "1.5e10",
            "1e5",
            "1E+05",
            "1e-5",
            "0.0",
            "1_000.5_0",
            ".5_5",
            "1_0e1_0",
            "1.5E-1_0",
        ] {
            assert_eq!(number(text), float(text), "{text}");
        }
    }

    #[test]
    fn text_that_is_no_integer_is_a_verbatim_float() {
        // process_integer_literal: any pg_strtoint32_safe failure is FCONST.
        for text in [
            "", "_", "1_", "1__0", "_1", "0x", "0x_", "0x__1", "0x1_", "0xG", "0b2", "0o8", "x1",
            "-1", "+1", " 1", "1 ", "1e", "é",
        ] {
            assert_eq!(number(text), float(text), "{text:?}");
        }
    }

    #[test]
    fn bit_strings_keep_every_char_after_a_lowercase_prefix() {
        assert_eq!(bit_string("B'101'", 0), Ok(bits("b101")));
        assert_eq!(bit_string("b'0'", 0), Ok(bits("b0")));
        assert_eq!(bit_string("X'1F'", 0), Ok(bits("x1F")));
        assert_eq!(bit_string("x'1f'", 0), Ok(bits("x1f")));
        assert_eq!(bit_string("B''", 0), Ok(bits("b")));
        assert_eq!(bit_string("X''", 0), Ok(bits("x")));
        // The digits are checked by the bit type's input function, not here.
        assert_eq!(bit_string("B'12'", 0), Ok(bits("b12")));
        assert_eq!(bit_string("X'G'", 0), Ok(bits("xG")));
        assert_eq!(bit_string("X'€ z'", 0), Ok(bits("x€ z")));
        assert_eq!(bit_string("B'a\nb'", 0), Ok(bits("ba\nb")));
    }

    #[test]
    fn bit_string_continuation_joins_segments() {
        assert_eq!(bit_string("B'1'\n'0'", 0), Ok(bits("b10")));
        assert_eq!(bit_string("B'1'\r\n'0'", 0), Ok(bits("b10")));
        assert_eq!(bit_string("X'a' \n 'B'", 0), Ok(bits("xaB")));
        assert_eq!(bit_string("X'a'\t\x0b\x0c\r'B'\n''", 0), Ok(bits("xaB")));
        assert_eq!(bit_string("B''\n''\n'1'", 0), Ok(bits("b1")));
    }

    #[test]
    fn bit_string_two_mib_of_continuations_is_linear() {
        // Each segment once compared the whole rest of the token, so this
        // took about 13 s in a debug build.
        let text = format!("B''{}", "\n''".repeat((2 << 20) / 3 + 1));
        assert!(text.len() >= 2 << 20);
        let started = std::time::Instant::now();
        assert_eq!(bit_string(&text, 0), Ok(bits("b")));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn bit_string_rejects_malformed_token_text() {
        for text in [
            "",
            "B",
            "B'",
            "B'1",
            "'1'",
            "E'1'",
            "BB'1'",
            "B'1'x",
            "B'1' '0'",
            "B'1''0'",
            "B'1'\n",
            "B'1'\n'0",
            "B'1'\n-- c\n'0'",
        ] {
            let result = bit_string(text, 4);
            assert!(
                matches!(result, Err(Error::Syntax { offset: 4, .. })),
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
        match number(text) {
            ConstValue::Integer(value) => {
                assert!(value >= 0, "{text:?}");
                assert!(text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            }
            ConstValue::Float(value) => assert_eq!(value, text),
            ConstValue::BitString(_) => panic!("{text:?}: a number gave a bit string"),
        }
        match bit_string(text, 9) {
            Ok(ConstValue::BitString(value)) => {
                assert!(value.starts_with(['b', 'x']), "{text:?}");
                assert!(value.len() < text.len(), "{text:?}");
            }
            Err(Error::Syntax { offset: 9, .. }) => {}
            other => panic!("{text:?}: {other:?}"),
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
        // Text built from the characters that matter here, so prefixes,
        // underscores, quotes and newlines are common.
        const PIECES: [&str; 20] = [
            "0", "1", "7", "9", "F", "f", "x", "X", "o", "b", "B", "_", ".", "e", "+", "'", "\n",
            " ", "é", "-",
        ];
        for _ in 0..20_000 {
            let len = rng.below(60);
            let text: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            check_invariants(&text);
            check_invariants(&format!("0x{text}"));
            check_invariants(&format!("B'{text}'"));
        }
    }
}
