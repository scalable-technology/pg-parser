//! M2b-7: number and bit string values match libpg_query.
//!
//! For each generated literal, the value from `values::number` /
//! `values::bit_string` must equal the `A_Const` value (`ival`, `fval` or
//! `bsval`) that `pg_query::parse` gives for `SELECT <literal>`, or both
//! must reject it. The decoder gets exactly the token text that
//! `pg_parser::scan` cuts out, and the token's kind must agree with the
//! value (`ICONST` for an integer, `FCONST` for a float, and so on).
//!
//! `pg_parser::values` is private (only its parser and lexer use it), so this
//! test compiles the same source file as its own module. `crate::error` in
//! that file resolves to `pg_parser::error` through the `use` below.

use pg_parser::error;
use pg_parser::protobuf::Token;
use pg_query::protobuf::a_const::Val;
use pg_query::NodeEnum;

#[path = "../../pg-parser/src/values/numbers.rs"]
#[allow(dead_code)]
mod numbers;

use numbers::ConstValue;

/// The one target of `SELECT <literal>` as an `A_Const`, or the oracle's error.
fn oracle_const(sql: &str) -> Result<pg_query::protobuf::AConst, String> {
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
        Some(NodeEnum::AConst(value)) => Ok(value.clone()),
        other => Err(format!("{sql:?}: expected an AConst, got {other:?}")),
    }
}

/// The oracle's value for `SELECT <literal>`, in the decoder's type.
fn oracle_value(sql: &str) -> Result<ConstValue, String> {
    let value = oracle_const(sql)?;
    match value.val {
        Some(Val::Ival(i)) if !value.isnull => Ok(ConstValue::Integer(i.ival)),
        Some(Val::Fval(f)) if !value.isnull => Ok(ConstValue::Float(f.fval)),
        Some(Val::Bsval(b)) if !value.isnull => Ok(ConstValue::BitString(b.bsval)),
        other => Err(format!("{sql:?}: unexpected A_Const value {other:?}")),
    }
}

/// Decode the one literal token after `SELECT ` the way the parser will.
fn decoded(sql: &str) -> Result<ConstValue, String> {
    let scanned = pg_parser::scan(sql).map_err(|e| format!("pg-parser scan: {e}"))?;
    let [select, token] = scanned.tokens.as_slice() else {
        return Err(format!("{sql:?}: expected two tokens"));
    };
    if select.token != Token::Select as i32 {
        return Err(format!("{sql:?}: first token is not SELECT"));
    }
    let (start, end) = (token.start as usize, token.end as usize);
    let text = sql
        .get(start..end)
        .ok_or_else(|| format!("{sql:?}: bad token span"))?;
    let kind = token.token;
    let value = if kind == Token::Iconst as i32 || kind == Token::Fconst as i32 {
        numbers::number(text)
    } else if kind == Token::Bconst as i32 || kind == Token::Xconst as i32 {
        numbers::bit_string(text, start).map_err(|e| e.to_string())?
    } else {
        return Err(format!("{sql:?}: {text:?} is not a literal token"));
    };
    // The scanner's token kind and the decoded value must agree.
    let agrees = match &value {
        ConstValue::Integer(_) => kind == Token::Iconst as i32,
        ConstValue::Float(_) => kind == Token::Fconst as i32,
        ConstValue::BitString(s) if s.starts_with('b') => kind == Token::Bconst as i32,
        ConstValue::BitString(s) => s.starts_with('x') && kind == Token::Xconst as i32,
    };
    if !agrees {
        return Err(format!("{sql:?}: token {kind} disagrees with {value:?}"));
    }
    Ok(value)
}

/// Values at and around the `int32` bound, and past it.
const EDGES: [u64; 22] = [
    0,
    1,
    2,
    7,
    8,
    9,
    10,
    15,
    16,
    255,
    1_000,
    0x7FFF,
    0x8000,
    0x7FFF_FFFE,
    0x7FFF_FFFF,
    0x8000_0000,
    0x8000_0001,
    0xFFFF_FFFF,
    0x1_0000_0000,
    0x1_0000_0001,
    i64::MAX as u64,
    u64::MAX,
];

/// `digits` with `_` placed after every `every` digits, counted from the left.
fn grouped(digits: &str, every: usize) -> String {
    let mut out = String::with_capacity(digits.len() * 2);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && i % every == 0 {
            out.push('_');
        }
        out.push(ch);
    }
    out
}

fn integer_literals() -> Vec<String> {
    let mut literals = Vec::new();
    for value in EDGES {
        let spellings = [
            ("", format!("{value}")),
            ("0x", format!("{value:x}")),
            ("0X", format!("{value:X}")),
            ("0o", format!("{value:o}")),
            ("0O", format!("{value:o}")),
            ("0b", format!("{value:b}")),
            ("0B", format!("{value:b}")),
        ];
        for (prefix, digits) in spellings {
            literals.push(format!("{prefix}{digits}"));
            literals.push(format!("{prefix}000{digits}"));
            for every in [1, 3, 4] {
                literals.push(format!("{prefix}{}", grouped(&digits, every)));
            }
            if !prefix.is_empty() {
                literals.push(format!("{prefix}_{digits}"));
            }
        }
    }
    // Long digit strings: overflow, and leading zeros that still fit.
    literals.push("9".repeat(5_000));
    literals.push(format!("{}2147483647", "0".repeat(5_000)));
    literals.push(format!("0x{}7FFFFFFF", "0".repeat(5_000)));
    literals.push(format!("0b{}", "1_".repeat(2_000) + "1"));
    literals
}

fn float_literals() -> Vec<String> {
    let mut literals: Vec<String> = [
        "1.5",
        ".5",
        "1.",
        "1.e5",
        "1.5e10",
        "1e5",
        "1E+05",
        "1e-5",
        "0.0",
        "00.00",
        "1_000.5_0",
        ".5_5",
        "1_0e1_0",
        "1.5E-1_0",
        "2147483647.0",
        "2147483648.",
        "1e0",
        "0e0",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    literals.push(format!("{}.5", "1".repeat(5_000)));
    literals.push(format!(".{}", "1_".repeat(2_000) + "1"));
    literals
}

fn bit_string_literals() -> Vec<String> {
    let mut literals = Vec::new();
    for prefix in ["B", "b", "X", "x"] {
        for body in [
            "", "0", "1", "101", "1F", "1f", "12", "G", "abc", "é", "€ z", " ", "a\nb",
        ] {
            literals.push(format!("{prefix}'{body}'"));
        }
        for sep in ["\n", "\r\n", " \n ", "\t\r", "\n\n"] {
            literals.push(format!("{prefix}'1'{sep}'0'"));
            literals.push(format!("{prefix}''{sep}''{sep}'A'"));
        }
        literals.push(format!("{prefix}'{}'", "10".repeat(2_500)));
    }
    literals
}

/// Literals both parsers must reject (each one is a scan error in PG17).
const REJECTED: [&str; 18] = [
    "1e", "1e+", "1.5e", "0.5e", "1__0", "1_", "1_.5", "1._5", "0x", "0x_", "0o_", "0b_", "0b2",
    "0xG", "0o8", "B'1", "X'1", "123abc",
];

#[test]
fn number_and_bit_string_values_match_pg_query() {
    let mut cases = 0;
    let mut accepted = 0;
    let mut differences = Vec::new();
    let mut check = |literal: &str| {
        cases += 1;
        let sql = format!("SELECT {literal}");
        let oracle = oracle_value(&sql);
        let ours = decoded(&sql);
        match (&oracle, &ours) {
            (Ok(oracle), Ok(ours)) if oracle == ours => accepted += 1,
            (Err(_), Err(_)) => {}
            _ => differences.push(format!("{sql:?}: oracle {oracle:?}, ours {ours:?}")),
        }
    };

    for literal in integer_literals() {
        check(&literal);
    }
    for literal in float_literals() {
        check(&literal);
    }
    for literal in bit_string_literals() {
        check(&literal);
    }
    for literal in REJECTED {
        check(literal);
    }

    eprintln!(
        "number_and_bit_string_values_match_pg_query: {cases} cases, {accepted} accepted by both, {} differing",
        differences.len()
    );
    assert!(
        differences.is_empty(),
        "{} differing cases; first: {:?}",
        differences.len(),
        differences.first()
    );
    assert_eq!(cases, 1_040);
    assert_eq!(accepted, 1_022);
}

#[test]
fn ty_reported_oracle_facts_hold() {
    let fact = |literal: &str, value: ConstValue| {
        let sql = format!("SELECT {literal}");
        assert_eq!(oracle_value(&sql), Ok(value.clone()), "oracle: {sql}");
        assert_eq!(decoded(&sql), Ok(value), "ours: {sql}");
    };
    fact("B'12'", ConstValue::BitString("b12".into()));
    fact("X'G'", ConstValue::BitString("xG".into()));
    fact("1_000.5_0", ConstValue::Float("1_000.5_0".into()));
    fact("0x8000_0000", ConstValue::Float("0x8000_0000".into()));
}

/// Facts for later slices, pinned so a libpg_query upgrade that changes them
/// fails here: TRUE, FALSE and NULL are keyword constants with fixed trees
/// (M2b-13), and a minus sign folds into the constant (M2d).
#[test]
fn keyword_constants_and_negation_in_the_oracle() {
    let tree = |literal: &str| oracle_const(&format!("SELECT {literal}"));
    for (literal, boolval) in [("TRUE", true), ("FALSE", false)] {
        let value = tree(literal).expect(literal);
        assert!(!value.isnull, "{literal}");
        assert_eq!(value.location, 7, "{literal}");
        assert!(
            matches!(value.val, Some(Val::Boolval(ref b)) if b.boolval == boolval),
            "{literal}: {value:?}"
        );
    }
    let null = tree("NULL").expect("NULL");
    assert!(
        null.isnull && null.val.is_none() && null.location == 7,
        "{null:?}"
    );

    let value = |literal: &str| oracle_value(&format!("SELECT {literal}"));
    assert_eq!(value("-1"), Ok(ConstValue::Integer(-1)));
    assert_eq!(value("- 1"), Ok(ConstValue::Integer(-1)));
    assert_eq!(value("-0x10"), Ok(ConstValue::Integer(-16)));
    // 2147483648 is an FCONST, so its negation stays a Float.
    assert_eq!(
        value("-2147483648"),
        Ok(ConstValue::Float("-2147483648".into()))
    );
    assert_eq!(value("-.5"), Ok(ConstValue::Float("-.5".into())));
}
