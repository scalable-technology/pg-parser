//! M2b-6: escape string values match libpg_query.
//!
//! For each generated `E'...'` token, `values::escape_string` must give the
//! `A_Const` `sval` that `pg_query::parse` gives for `SELECT <token>`, or both
//! must reject it. A value where the oracle rejects (fail-open) is the worst
//! failure. The decoder gets the generated token text itself, so it is tested
//! even where pg-parser's lexer already rejects the token; where the lexer
//! accepts, the test checks that the lexer cuts out that same text.
//!
//! `pg_parser::values` is private (only its parser and lexer use it), so this
//! test compiles the same source file as its own module. `crate::error` in
//! that file resolves to `pg_parser::error` through the `use` below.

use pg_parser::error;
use pg_parser::protobuf::Token;
use pg_query::protobuf::a_const::Val;
use pg_query::NodeEnum;

#[path = "../../pg-parser/src/values/escapes.rs"]
#[allow(dead_code)]
mod escapes;

/// The string constant of `SELECT <token>`, or the oracle's error.
fn oracle_sval(sql: &str) -> Result<String, String> {
    let parsed = pg_query::parse(sql).map_err(|e| e.to_string())?;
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
    match target.val.as_ref().and_then(|v| v.node.as_ref()) {
        Some(NodeEnum::AConst(constant)) => match &constant.val {
            Some(Val::Sval(s)) => Ok(s.sval.clone()),
            other => Err(format!("{sql:?}: expected an sval, got {other:?}")),
        },
        other => Err(format!("{sql:?}: expected an A_Const, got {other:?}")),
    }
}

/// Where pg-parser's lexer accepts `sql`, check that it cuts out `token` as
/// one SCONST after SELECT. Returns whether the lexer accepted.
fn lexer_accepts(sql: &str, token: &str) -> bool {
    let Ok(scanned) = pg_parser::scan(sql) else {
        return false;
    };
    let [select, sconst] = scanned.tokens.as_slice() else {
        panic!("{sql:?}: expected two tokens, got {:?}", scanned.tokens);
    };
    assert_eq!(select.token, Token::Select as i32, "{sql:?}");
    assert_eq!(sconst.token, Token::Sconst as i32, "{sql:?}");
    let text = sql.get(sconst.start as usize..sconst.end as usize);
    assert_eq!(
        text,
        Some(token),
        "{sql:?}: the lexer cut a different token"
    );
    true
}

#[derive(Default)]
struct Sweep {
    cases: usize,
    equal: usize,
    both_reject: usize,
    lexer_rejects: usize,
    differences: Vec<String>,
}

impl Sweep {
    /// Check one token: `E'` + `body` + `'`.
    fn body(&mut self, body: &str) {
        self.token(&format!("E'{body}'"));
    }

    fn token(&mut self, token: &str) {
        self.cases += 1;
        let sql = format!("SELECT {token}");
        let oracle = oracle_sval(&sql);
        let ours = escapes::escape_string(token, 7);
        let lexed = lexer_accepts(&sql, token);
        if !lexed {
            self.lexer_rejects += 1;
        }
        match (&oracle, &ours) {
            (Ok(oracle), Ok(ours)) if oracle == ours => self.equal += 1,
            (Err(_), Err(error::Error::Syntax { .. })) => self.both_reject += 1,
            _ => self.differences.push(format!(
                "{sql:?}: oracle {oracle:?}, ours {ours:?}, lexer accepts {lexed}"
            )),
        }
        // A lexer that accepts what the oracle rejects would hand the
        // decoder a token PostgreSQL never makes; record it as a difference.
        if lexed && oracle.is_err() {
            self.differences
                .push(format!("{sql:?}: the lexer accepts, the oracle rejects"));
        }
    }

    fn finish(self, name: &str, cases: usize) {
        eprintln!(
            "{name}: {} cases, equal={} both-reject={} differing={} (lexer rejects {})",
            self.cases,
            self.equal,
            self.both_reject,
            self.differences.len(),
            self.lexer_rejects
        );
        assert!(
            self.differences.is_empty(),
            "{name}: {} differing cases; first: {:?}",
            self.differences.len(),
            self.differences.first()
        );
        assert_eq!(self.cases, cases, "{name}: case count");
    }
}

/// One char for each byte value that can follow a backslash in valid UTF-8
/// SQL text: every ASCII byte but NUL (pg_query refuses NUL in the input),
/// then one char for each multibyte lead byte, C2 to F4.
fn chars_after_backslash() -> Vec<char> {
    let mut chars: Vec<char> = (1u8..=0x7f).map(char::from).collect();
    for lead in 0xc2u8..=0xf4 {
        let bytes: Vec<u8> = match lead {
            0xc2..=0xdf => vec![lead, 0x80],
            0xe0 => vec![lead, 0xa0, 0x80],
            0xed => vec![lead, 0x80, 0x80],
            0xe1..=0xef => vec![lead, 0x80, 0x80],
            0xf0 => vec![lead, 0x90, 0x80, 0x80],
            0xf4 => vec![lead, 0x80, 0x80, 0x80],
            _ => vec![lead, 0x80, 0x80, 0x80],
        };
        let text = String::from_utf8(bytes).expect("a valid UTF-8 char");
        chars.extend(text.chars());
    }
    chars
}

#[test]
fn every_char_after_a_backslash() {
    let mut sweep = Sweep::default();
    for ch in chars_after_backslash() {
        // Alone, then followed by digits an octal, hex or Unicode escape
        // would take, then by a quote.
        for tail in ["", "41", "7fz", "0041", "0001F600", "'"] {
            sweep.body(&format!("a\\{ch}{tail}"));
        }
    }
    sweep.finish("every_char_after_a_backslash", 178 * 6);
}

/// Code points around every boundary that matters to `\u` and `\U`.
const CODE_POINTS: [u32; 22] = [
    0,
    1,
    0x27,
    0x5c,
    0x7f,
    0x80,
    0x7ff,
    0x800,
    0xd7ff,
    0xd800,
    0xdbff,
    0xdc00,
    0xdfff,
    0xe000,
    0xfffd,
    0xffff,
    0x1_0000,
    0x10_ffff,
    0x11_0000,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
];

#[test]
fn unicode_escape_boundaries() {
    let mut sweep = Sweep::default();
    for cp in CODE_POINTS {
        let mut forms = vec![format!("\\U{cp:08X}"), format!("\\U{cp:08x}")];
        if cp <= 0xffff {
            forms.push(format!("\\u{cp:04X}"));
            forms.push(format!("\\u{cp:04x}"));
        }
        for form in forms {
            sweep.body(&form);
            sweep.body(&format!("x{form}y"));
        }
    }
    // Too few hex digits, including none, in both forms.
    for digits in 0..4 {
        sweep.body(&format!("\\u{}", &"0041"[..digits]));
        sweep.body(&format!("\\u{}g", &"0041"[..digits]));
    }
    for digits in 0..8 {
        sweep.body(&format!("\\U{}", &"0001F600"[..digits]));
        sweep.body(&format!("\\U{} ", &"0001F600"[..digits]));
    }
    sweep.finish("unicode_escape_boundaries", 22 * 4 + 16 * 4 + 8 + 16);
}

#[test]
fn surrogate_pairs_and_lone_surrogates() {
    let mut sweep = Sweep::default();
    let highs = [0xd800, 0xd83d, 0xdbff];
    let lows = [0xdc00, 0xde00, 0xdfff];
    let form = |cp: u32, long: bool| {
        if long {
            format!("\\U{cp:08X}")
        } else {
            format!("\\u{cp:04X}")
        }
    };
    for high in highs {
        for high_long in [false, true] {
            let high = form(high, high_long);
            for low in lows {
                for low_long in [false, true] {
                    sweep.body(&format!("{high}{}", form(low, low_long)));
                }
            }
            // Anything but a low surrogate after the high one.
            for next in [
                "",
                "x",
                "\n",
                "''",
                "\\x41",
                "\\101",
                "\\n",
                "\\\\",
                "\\u0041",
                "\\uD800",
                "\\uDBFF",
                "\\uE000",
                "\\U0001F600",
                "\\u12",
                "\\U0000DC0",
                "\\u",
            ] {
                sweep.body(&format!("{high}{next}"));
            }
            // A continuation cannot join the halves.
            sweep.token(&format!("E'{high}'\n'\\uDC00'"));
            sweep.token(&format!("E'{high}'\n'x'"));
        }
    }
    for low in lows {
        sweep.body(&form(low, false));
        sweep.body(&format!("a{}", form(low, true)));
        // A low surrogate first, a high one second: not a pair.
        sweep.body(&format!("{}\\uD800", form(low, false)));
    }
    sweep.finish("surrogate_pairs_and_lone_surrogates", 6 * (6 + 16 + 2) + 9);
}

#[test]
fn hex_and_octal_bytes() {
    let mut sweep = Sweep::default();
    // Every byte value, in both escapes, alone and before ASCII.
    for byte in 0u32..=0xff {
        sweep.body(&format!("\\x{byte:02x}"));
        sweep.body(&format!("\\x{byte:02X}z"));
    }
    for value in 0u32..=0o777 {
        sweep.body(&format!("\\{value:03o}"));
    }
    // One- and two-digit forms.
    for value in 0u32..0o100 {
        sweep.body(&format!("\\{value:o}"));
    }
    for value in 0u32..0x10 {
        sweep.body(&format!("\\x{value:x}"));
    }
    sweep.finish("hex_and_octal_bytes", 256 * 2 + 512 + 64 + 16);
}

#[test]
fn escaped_utf8_sequences() {
    let mut sweep = Sweep::default();
    // Bytes that are interesting as a lead, a second or a later byte.
    let probes: [u8; 14] = [
        0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xf4, 0xf5, 0xff,
    ];
    // Every lead byte from 0x80, then one probe byte.
    for lead in 0x80u32..=0xff {
        for second in probes {
            sweep.body(&format!("\\x{lead:02x}\\x{second:02x}"));
        }
    }
    // Three- and four-byte leads with every probe pair after them.
    for lead in [0xe0u32, 0xe1, 0xed, 0xef, 0xf0, 0xf3, 0xf4] {
        for second in probes {
            for third in [0x80u8, 0xbf, 0x41] {
                sweep.body(&format!("\\x{lead:02x}\\x{second:02x}\\x{third:02x}"));
                sweep.body(&format!("\\x{lead:02x}\\x{second:02x}\\x{third:02x}\\x80"));
            }
        }
    }
    // Escapes mixed with raw multibyte text and octal.
    for body in [
        "\\303\\251",
        "\\303é",
        "é\\251",
        "\\xC3\\251",
        "\\342\\202\\254",
        "\\342\\202",
        "\\355\\240\\200",
        "\\360\\237\\230\\200",
        "\\xF0\\x9F\\x98",
        "\\xC3\\u00e9",
        "\\u00e9\\xA9",
        "ok\\x00ok",
        "\\x0",
        "\\0",
        "\\00",
    ] {
        sweep.body(body);
    }
    sweep.finish("escaped_utf8_sequences", 128 * 14 + 7 * 14 * 3 * 2 + 15);
}

#[test]
fn continued_strings() {
    let mut sweep = Sweep::default();
    for gap in ["\n", "\r", "\r\n", " \n\t", "\n \x0b\x0c ", "\n\n"] {
        for (first, second) in [
            ("a", "b"),
            ("", ""),
            ("\\xC3", "\\xA9"),
            ("\\xC3", "x"),
            ("\\\\", "\\'"),
            ("''", "''"),
            ("\\u00e9", "\\U0001F600"),
            ("\\x4", "1"),
            ("\\u004", "1"),
        ] {
            sweep.token(&format!("E'{first}'{gap}'{second}'"));
        }
        sweep.token(&format!("E'a'{gap}'b'{gap}'\\x41'"));
    }
    sweep.finish("continued_strings", 6 * 10);
}
