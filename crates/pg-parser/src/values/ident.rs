//! Identifier values (M2b-4): the name an identifier token stands for.
//!
//! Mirrors PostgreSQL 17 with the server encoding UTF8, as libpg_query runs:
//! - `scan.l` `{identifier}` calls `downcase_truncate_identifier`
//!   (`scansup.c`). Under a multibyte encoding it lowercases only ASCII
//!   `A`-`Z`; every other byte is kept, so `ÉCOLE` becomes `École`.
//! - `scan.l` `<xd>` (a `"..."` delimited identifier) turns `""` into `"`,
//!   rejects an empty name, and truncates without downcasing.
//! - Truncation (`truncate_identifier`) keeps at most `NAMEDATALEN - 1` = 63
//!   bytes, cut back to a character boundary (`pg_mbcliplen`). PostgreSQL
//!   only emits a NOTICE for it; it is never an error.

use crate::error::{Error, Result};

/// `NAMEDATALEN` in PostgreSQL 17's `pg_config_manual.h`: a name holds at most
/// `NAMEDATALEN - 1` bytes.
pub const NAMEDATALEN: usize = 64;

/// The value of an unquoted identifier token ([`crate::TokenKind::Ident`]).
///
/// `text` is the token's source text. A keyword used as a name (an
/// unreserved keyword as a column name) gets the same value, since every
/// keyword is ASCII and shorter than 63 bytes.
pub fn ident(text: &str) -> String {
    // `str::to_ascii_lowercase` changes only `A`-`Z`, as scansup.c does when
    // the encoding is multibyte; the length stays the same.
    let mut name = text.to_ascii_lowercase();
    truncate_identifier(&mut name);
    name
}

/// The value of a delimited identifier token ([`crate::TokenKind::QuotedIdent`]).
///
/// `text` is the token's source text, quotes included (`"a""b"`); `offset` is
/// the token's start byte in the SQL, used in the error. A zero-length name
/// (`""`) is a syntax error, as in `scan.l`. Text that is not one whole
/// delimited identifier is also an error, never a panic.
pub fn quoted_ident(text: &str, offset: usize) -> Result<String> {
    let mut name = delimited_body(text, offset)?;
    truncate_identifier(&mut name);
    Ok(name)
}

/// scan.l `<xd>` for one `"..."` token: the body with `""` undoubled, not
/// yet truncated. A zero-length body is a syntax error. `U&"..."` uses this
/// too (`values::unicode`), and truncates only after its escapes are decoded.
pub(crate) fn delimited_body(text: &str, offset: usize) -> Result<String> {
    let malformed = || Error::Syntax {
        message: "invalid delimited identifier token".into(),
        offset,
    };
    let body = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .ok_or_else(malformed)?;
    // `<xd>{xddouble}` adds one `"`; a lone `"` would have ended the token.
    let mut name = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '"' && chars.next() != Some('"') {
            return Err(malformed());
        }
        name.push(ch);
    }
    if name.is_empty() {
        return Err(Error::Syntax {
            message: "zero-length delimited identifier".into(),
            offset,
        });
    }
    Ok(name)
}

/// scansup.c `truncate_identifier`: keep the longest prefix of at most
/// `NAMEDATALEN - 1` bytes that ends on a character boundary (`pg_mbcliplen`).
pub(crate) fn truncate_identifier(name: &mut String) {
    if name.len() < NAMEDATALEN {
        return;
    }
    // Byte 0 is always a boundary, so the search always finds one.
    let cut = (0..NAMEDATALEN)
        .rev()
        .find(|&i| name.is_char_boundary(i))
        .unwrap_or(0);
    name.truncate(cut);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zero_length(offset: usize) -> Error {
        Error::Syntax {
            message: "zero-length delimited identifier".into(),
            offset,
        }
    }

    #[test]
    fn unquoted_downcases_ascii_only() {
        assert_eq!(ident("FooBar"), "foobar");
        assert_eq!(ident("_X$9"), "_x$9");
        // Under UTF8 only ASCII A-Z change (scansup.c enc_is_single_byte).
        assert_eq!(ident("ÉCOLE"), "École");
        assert_eq!(ident("ΣΑΣ"), "ΣΑΣ");
        assert_eq!(ident("ЖZ"), "Жz");
    }

    #[test]
    fn unquoted_truncates_to_63_bytes() {
        let a63 = "A".repeat(63);
        assert_eq!(ident(&a63), "a".repeat(63));
        assert_eq!(ident(&"A".repeat(64)), "a".repeat(63));
        assert_eq!(ident(&"a".repeat(1000)), "a".repeat(63));
    }

    #[test]
    fn truncation_cuts_back_to_a_char_boundary() {
        // A 2-, 3- and 4-byte char that crosses byte 63 is dropped whole.
        for ch in ['é', '€', '😀'] {
            let width = ch.len_utf8();
            let prefix = "a".repeat(63 - width + 1);
            let name = format!("{prefix}{ch}x");
            assert_eq!(ident(&name), prefix, "{ch}");
            // The same char ending exactly at byte 63 is kept.
            let prefix = "a".repeat(63 - width);
            let name = format!("{prefix}{ch}x");
            assert_eq!(ident(&name), format!("{prefix}{ch}"), "{ch}");
            assert_eq!(ident(&name).len(), 63);
        }
    }

    #[test]
    fn quoted_keeps_case_and_undoubles() {
        assert_eq!(quoted_ident("\"FooBar\"", 0), Ok("FooBar".into()));
        assert_eq!(quoted_ident("\"a\"\"b\"", 0), Ok("a\"b".into()));
        assert_eq!(quoted_ident("\"\"\"\"", 0), Ok("\"".into()));
        assert_eq!(quoted_ident("\"select\"", 0), Ok("select".into()));
        assert_eq!(quoted_ident("\" \"", 0), Ok(" ".into()));
    }

    #[test]
    fn quoted_rejects_zero_length() {
        assert_eq!(quoted_ident("\"\"", 7), Err(zero_length(7)));
    }

    #[test]
    fn quoted_truncates_after_undoubling() {
        let prefix = "A".repeat(62);
        // 62 bytes + `""` (one byte once undoubled) + more: cut at 63.
        let text = format!("\"{prefix}\"\"xyz\"");
        assert_eq!(quoted_ident(&text, 0), Ok(format!("{prefix}\"")));
        let text = format!("\"{prefix}é\"");
        assert_eq!(quoted_ident(&text, 0), Ok(prefix));
    }

    #[test]
    fn quoted_rejects_malformed_token_text() {
        for text in ["", "\"", "a", "\"a", "a\"", "\"a\"b\"", "\"a\"\"", "'a'"] {
            let result = quoted_ident(text, 3);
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
        let value = ident(text);
        assert!(value.len() < NAMEDATALEN, "{text:?}");
        assert!(text.to_ascii_lowercase().starts_with(&value), "{text:?}");
        match quoted_ident(text, 0) {
            Ok(value) => {
                assert!(!value.is_empty() && value.len() < NAMEDATALEN, "{text:?}");
            }
            Err(Error::Syntax { offset: 0, .. }) => {}
            Err(other) => panic!("{text:?}: {other:?}"),
        }
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        // Raw bytes, made into text the way a caller would.
        for _ in 0..5_000 {
            let len = rng.below(200);
            let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            check_invariants(&String::from_utf8_lossy(&bytes));
        }
        // Text built from the characters that matter here, so quotes,
        // multibyte chars and long names are common.
        const PIECES: [&str; 9] = ["a", "Z", "\"", "\"\"", "é", "€", "😀", "\0", " "];
        for _ in 0..5_000 {
            let len = rng.below(120);
            let mut text: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            if rng.below(2) == 0 {
                text = format!("\"{text}\"");
            }
            check_invariants(&text);
        }
    }
}
