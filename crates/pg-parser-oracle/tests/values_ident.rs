//! M2b-4: identifier values match libpg_query.
//!
//! For each generated identifier, the value from `values::ident` /
//! `values::quoted_ident` must equal the `ColumnRef` `String` that
//! `pg_query::parse` gives for `SELECT <ident>`. The decoder gets exactly the
//! token text that `pg_parser::scan` cuts out.
//!
//! `pg_parser::values` is private (only its parser and lexer use it), so this
//! test compiles the same source file as its own module. `crate::error` in
//! that file resolves to `pg_parser::error` through the `use` below.

use pg_parser::error;
use pg_parser::protobuf::Token;
use pg_query::NodeEnum;

#[path = "../../pg-parser/src/values/ident.rs"]
#[allow(dead_code)]
mod ident;

/// The `ColumnRef` field names of `SELECT <ident>`, or the oracle's error.
fn oracle_names(sql: &str) -> Result<Vec<String>, String> {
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
    let Some(NodeEnum::ColumnRef(column)) = target.val.as_ref().and_then(|v| v.node.as_ref())
    else {
        return Err(format!("{sql:?}: expected a ColumnRef"));
    };
    column
        .fields
        .iter()
        .map(|field| match field.node.as_ref() {
            Some(NodeEnum::String(s)) => Ok(s.sval.clone()),
            other => Err(format!("{sql:?}: expected a String field, got {other:?}")),
        })
        .collect()
}

/// Decode the one identifier token after `SELECT ` the way the parser will.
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
    if token.token != Token::Ident as i32 {
        return Err(format!("{sql:?}: {text:?} is not an IDENT token"));
    }
    if text.starts_with('"') {
        ident::quoted_ident(text, start).map_err(|e| e.to_string())
    } else {
        Ok(ident::ident(text))
    }
}

/// Characters placed across the 63-byte cut: widths 1 to 4, ASCII upper
/// case, and non-ASCII upper case that PostgreSQL keeps under UTF8.
const CUT_CHARS: [char; 8] = ['b', 'Q', 'é', 'É', '€', 'ẞ', '😀', '𝐀'];

fn generated_names() -> Vec<String> {
    let mut names = vec![
        "foobar".to_owned(),
        "FooBar".to_owned(),
        "FOOBAR".to_owned(),
        "_x$9".to_owned(),
        "ÉCOLE".to_owned(),
        "école".to_owned(),
        "ΣΑΣ".to_owned(),
        "ЖZж".to_owned(),
        "ǅungla".to_owned(),
    ];
    // Mixed-case ASCII filler, so downcasing shows in every long name.
    let filler: String = "aBcD".chars().cycle().take(70).collect();
    for ch in CUT_CHARS {
        let width = ch.len_utf8();
        // The char starts between byte 59 and byte 64, so it ends before,
        // at, or after byte 63: total lengths cover 62 to 65 bytes and more.
        for prefix_len in (60 - width)..=64 {
            let prefix = &filler[..prefix_len];
            for tail in ["", "z", "Zz"] {
                names.push(format!("{prefix}{ch}{tail}"));
            }
        }
    }
    names
}

#[test]
fn identifier_values_match_pg_query() {
    let mut cases = 0;
    let mut differences = Vec::new();
    let mut check = |sql: String| {
        cases += 1;
        let oracle = oracle_names(&sql).and_then(|names| match names.as_slice() {
            [name] => Ok(name.clone()),
            _ => Err(format!("{sql:?}: expected one name, got {names:?}")),
        });
        let ours = decoded(&sql);
        match (&oracle, &ours) {
            (Ok(oracle), Ok(ours)) if oracle == ours => {}
            _ => differences.push(format!("{sql:?}: oracle {oracle:?}, ours {ours:?}")),
        }
    };

    for name in generated_names() {
        assert!(
            pg_parser::lookup_keyword(&name).is_none(),
            "{name}: use non-keyword names"
        );
        check(format!("SELECT {name}"));
        check(format!("SELECT \"{name}\""));
        // `""` inside the quotes, before and after the cut.
        for at in [1, 30, 61, 62, 63] {
            if let Some((head, tail)) = name.split_at_checked(at) {
                check(format!("SELECT \"{head}\"\"{tail}\""));
            }
        }
    }
    for body in ["\"\"", "\"\"\"\"", "a\"\"", "\"\"b"] {
        check(format!("SELECT \"{body}\""));
    }

    eprintln!(
        "identifier_values_match_pg_query: {cases} cases, {} differing",
        differences.len()
    );
    assert_eq!(cases, 1_098);
    assert!(
        differences.is_empty(),
        "{} differing cases; first: {:?}",
        differences.len(),
        differences.first()
    );
}

#[test]
fn zero_length_delimited_identifier_is_rejected_by_both() {
    let sql = "SELECT \"\"";
    let oracle = pg_query::parse(sql);
    assert!(
        matches!(&oracle, Err(pg_query::Error::Parse(message)) if message.contains("zero-length delimited identifier")),
        "{oracle:?}"
    );
    assert!(pg_parser::scan(sql).is_err(), "the lexer rejects it");
    assert!(
        ident::quoted_ident("\"\"", 7).is_err(),
        "the decoder rejects it"
    );
}
