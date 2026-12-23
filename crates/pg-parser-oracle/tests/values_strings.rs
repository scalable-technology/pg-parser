//! M2b-5: plain and dollar-quoted string values match libpg_query.
//!
//! For each generated literal, the value from `values::string_literal` /
//! `values::dollar_quoted_string` must equal the `AConst` `sval` that
//! `pg_query::parse` gives for `SELECT <literal>`. The decoder gets exactly the
//! token text that `pg_parser::scan` cuts out. When the oracle rejects the
//! SQL, pg-parser must not produce a value either.
//!
//! `pg_parser::values` is private (only its parser and lexer use it), so this
//! test compiles the same source file as its own module. `crate::error` in
//! that file resolves to `pg_parser::error` through the `use` below.

use pg_parser::error;
use pg_parser::protobuf::Token;
use pg_query::protobuf::a_const::Val;
use pg_query::NodeEnum;

#[path = "../../pg-parser/src/values/strings.rs"]
#[allow(dead_code)]
mod strings;

/// The `AConst` string of `SELECT <literal>`, or the oracle's error.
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
    if !target.name.is_empty() {
        return Err(format!("{sql:?}: the target has an alias"));
    }
    let Some(NodeEnum::AConst(constant)) = target.val.as_ref().and_then(|v| v.node.as_ref()) else {
        return Err(format!("{sql:?}: expected an AConst"));
    };
    match &constant.val {
        Some(Val::Sval(s)) => Ok(s.sval.clone()),
        other => Err(format!("{sql:?}: expected an Sval, got {other:?}")),
    }
}

/// Decode the one string token after `SELECT ` the way the parser will.
fn decoded(sql: &str) -> Result<String, String> {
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
    if token.token != Token::Sconst as i32 {
        return Err(format!("{sql:?}: {text:?} is not an SCONST token"));
    }
    if text.starts_with('$') {
        strings::dollar_quoted_string(text, start).map_err(|e| e.to_string())
    } else {
        strings::string_literal(text, start).map_err(|e| e.to_string())
    }
}

/// Literal contents: empty, quotes, backslashes (ordinary here), comment
/// starts, dollars, whitespace, NUL-free control bytes and multibyte chars.
const BODIES: [&str; 16] = [
    "",
    "a",
    "'",
    "''",
    "a'b",
    "\\",
    "\\n",
    "\\'",
    "-- c",
    "/* c */",
    "$",
    "$$",
    " \t\n\r\x0b\x0c ",
    "\x01\x7f",
    "é€😀",
    "x$$y",
];

/// Gaps between two `'...'` segments: the first eight continue the literal.
/// No gap makes the two quotes one doubled quote. The rest do not continue:
/// no newline, or a comment, which patch 04 makes a token of its own.
const GAPS: [&str; 14] = [
    "\n",
    "\r",
    "\r\n",
    "\n\n",
    " \t\x0b\x0c\n",
    "\n \t\x0b\x0c\r",
    " \n \n ",
    "\x0c\r\x0b",
    "",
    " ",
    "\t\x0b\x0c",
    " -- c\n",
    "\n-- c\n",
    "\n/* c */ ",
];

/// Dollar tags (without the `$`s): empty, short, long, case, digits after
/// the first char, `_` and non-ASCII bytes.
const TAGS: [&str; 7] = ["", "t", "tag", "TAG", "_x9", "é", "a_b_c_d_e_f_g"];

fn quoted(body: &str) -> String {
    format!("'{}'", body.replace('\'', "''"))
}

/// Bodies that look like tags near `tag`: prefixes, suffixes, other tags,
/// nested `$inner$...$inner$` pairs and the empty tag.
fn dollar_bodies(tag: &str) -> Vec<String> {
    let mut bodies: Vec<String> = BODIES.iter().map(|b| (*b).to_owned()).collect();
    bodies.extend([
        format!("${tag}"),
        format!("{tag}$"),
        format!("$ {tag}$"),
        format!("${tag}x$"),
        format!("$x{tag}$"),
        format!(" $inner$ {tag} $inner$ "),
        "$$ $$".to_owned(),
        format!("$${tag}"),
        format!("{tag}$$"),
        "$1$".to_owned(),
    ]);
    if !tag.is_empty() {
        // The tag nested inside a different, longer tag of the same text.
        bodies.push(format!("${tag}{tag}$"));
        bodies.push(format!("${}$", tag.to_ascii_uppercase()));
    }
    bodies
}

#[test]
fn string_values_match_pg_query() {
    // [cases, accepted by both] for plain literals, then dollar-quoted.
    let mut counts = [[0; 2]; 2];
    let mut differences = Vec::new();
    let mut check = |sql: String| {
        let count = &mut counts[usize::from(sql.starts_with("SELECT $"))];
        count[0] += 1;
        let oracle = oracle_sval(&sql);
        let ours = decoded(&sql);
        match (&oracle, &ours) {
            (Ok(oracle), Ok(ours)) if oracle == ours => count[1] += 1,
            (Err(_), Err(_)) => {}
            _ => differences.push(format!("{sql:?}: oracle {oracle:?}, ours {ours:?}")),
        }
    };

    for body in BODIES {
        check(format!("SELECT {}", quoted(body)));
    }
    for first in BODIES {
        for gap in GAPS {
            for second in ["", "b", "'", "é"] {
                check(format!("SELECT {}{gap}{}", quoted(first), quoted(second)));
            }
        }
    }
    // Three segments, and a doubled quote right after a continuation.
    for gap in GAPS {
        check(format!("SELECT 'a'{gap}''{gap}'b'"));
        check(format!("SELECT 'a'{gap}'''b'"));
        check(format!("SELECT 'a'''{gap}'b'"));
    }
    for tag in TAGS {
        let delimiter = format!("${tag}$");
        for body in dollar_bodies(tag) {
            check(format!("SELECT {delimiter}{body}{delimiter}"));
        }
    }

    let [plain, dollar] = counts;
    eprintln!(
        "string_values_match_pg_query: plain {}/{} accepted, dollar {}/{} accepted, {} differing",
        plain[1],
        plain[0],
        dollar[1],
        dollar[0],
        differences.len()
    );
    assert!(
        differences.is_empty(),
        "{} differing cases; first: {:?}",
        differences.len(),
        differences.first()
    );
    // Every case either decodes to the oracle's value or is rejected by
    // both; these pin how many decode, so a lexer change that rejects
    // everything cannot pass silently.
    assert_eq!(plain, [954, 619]);
    assert_eq!(dollar, [194, 168]);
}
