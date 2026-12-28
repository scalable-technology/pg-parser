//! Verify the name rules against the vendored PG17 grammar. The corresponding
//! private predicates are checked against these categories in pg-parser's
//! self-contained unit tests; neither the grammar nor its reader belongs there.

use pg_parser::keywords::{KeywordInfo, KEYWORDS};
use pg_parser::protobuf::{KeywordKind, Token as PgToken};
use std::collections::BTreeSet;

const GRAM: &str = include_str!("../../../third_party/postgresql/gram.y");

const LISTS: [&str; 5] = [
    "unreserved_keyword",
    "col_name_keyword",
    "type_func_name_keyword",
    "reserved_keyword",
    "bare_label_keyword",
];

/// The alternatives of a one-symbol production, with comments and actions
/// removed. Kept with the repository-dependent tests, outside pg-parser.
fn alternatives(name: &str) -> Vec<String> {
    let head = format!("{name}:");
    let starts: Vec<usize> = GRAM
        .lines()
        .enumerate()
        .filter(|(_, line)| line.starts_with(&head))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(starts.len(), 1, "one `{head}` production in gram.y");
    let mut body = String::new();
    for (index, line) in GRAM.lines().enumerate().skip(starts[0]) {
        if line.trim() == ";" {
            break;
        }
        let line = if index == starts[0] {
            &line[head.len()..]
        } else {
            line
        };
        body.push_str(line);
        body.push('\n');
    }
    let mut symbols = String::new();
    let (mut depth, mut chars) = (0usize, body.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
            }
            '{' => depth += 1,
            '}' => depth -= 1,
            _ if depth == 0 => symbols.push(c),
            _ => {}
        }
    }
    symbols
        .split('|')
        .map(|alt| {
            let words: Vec<&str> = alt.split_whitespace().collect();
            assert_eq!(words.len(), 1, "`{name}` alternative {alt:?} is one symbol");
            words[0].to_owned()
        })
        .collect()
}

fn entry_named(token: &str) -> &'static KeywordInfo {
    let id = PgToken::from_str_name(token)
        .unwrap_or_else(|| panic!("gram.y token {token} is a pg_query.proto token"));
    KEYWORDS
        .iter()
        .find(|entry| entry.token == id)
        .unwrap_or_else(|| panic!("gram.y token {token} is a kwlist.h keyword"))
}

fn keyword_list(list: &str) -> Vec<PgToken> {
    alternatives(list)
        .iter()
        .map(|token| entry_named(token).token)
        .collect()
}

#[test]
fn category_lists_match_kwlist() {
    let categories = [
        ("unreserved_keyword", KeywordKind::UnreservedKeyword),
        ("col_name_keyword", KeywordKind::ColNameKeyword),
        ("type_func_name_keyword", KeywordKind::TypeFuncNameKeyword),
        ("reserved_keyword", KeywordKind::ReservedKeyword),
    ];
    let mut seen = BTreeSet::new();
    for (list, kind) in categories {
        for id in keyword_list(list) {
            assert!(
                seen.insert(i32::from(id)),
                "{id:?} is in two category lists"
            );
            let entry = KEYWORDS
                .iter()
                .find(|entry| entry.token == id)
                .expect("listed keyword");
            assert_eq!(entry.kind, kind, "{} is in gram.y's {list}", entry.name);
        }
    }
    assert_eq!(
        seen.len(),
        KEYWORDS.len(),
        "the four lists cover every keyword"
    );

    let bare: BTreeSet<i32> = keyword_list("bare_label_keyword")
        .into_iter()
        .map(i32::from)
        .collect();
    let kwlist_bare: BTreeSet<i32> = KEYWORDS
        .iter()
        .filter(|entry| entry.bare_label)
        .map(|entry| i32::from(entry.token))
        .collect();
    assert_eq!(
        bare, kwlist_bare,
        "bare_label_keyword is kwlist.h's BARE_LABEL set"
    );
}

/// These are exactly the categories exercised for every keyword by
/// parser::names::tests::predicates_match_keyword_categories. Checking the
/// productions here and the private predicates there retains the original
/// exhaustive check without exposing parser internals or requiring gram.y
/// when the pure-Rust crate is copied or packaged by itself.
#[test]
fn predicates_match_gram_y() {
    let rules: [(&str, &[&str]); 5] = [
        (
            "ColId",
            &["IDENT", "unreserved_keyword", "col_name_keyword"],
        ),
        (
            "type_function_name",
            &["IDENT", "unreserved_keyword", "type_func_name_keyword"],
        ),
        (
            "NonReservedWord",
            &[
                "IDENT",
                "unreserved_keyword",
                "col_name_keyword",
                "type_func_name_keyword",
            ],
        ),
        (
            "ColLabel",
            &[
                "IDENT",
                "unreserved_keyword",
                "col_name_keyword",
                "type_func_name_keyword",
                "reserved_keyword",
            ],
        ),
        ("BareColLabel", &["IDENT", "bare_label_keyword"]),
    ];
    for (nonterminal, expected) in rules {
        let actual: BTreeSet<_> = alternatives(nonterminal).into_iter().collect();
        let expected: BTreeSet<_> = expected.iter().map(|symbol| (*symbol).to_owned()).collect();
        assert_eq!(actual, expected, "gram.y's {nonterminal} production");
    }
}

#[test]
fn type_func_name_keywords_match_gram_y() {
    let listed: BTreeSet<i32> = keyword_list("type_func_name_keyword")
        .into_iter()
        .map(i32::from)
        .collect();
    assert_eq!(listed.len(), 23);
    for entry in KEYWORDS {
        assert_eq!(
            entry.kind == KeywordKind::TypeFuncNameKeyword,
            listed.contains(&i32::from(entry.token)),
            "{}",
            entry.name
        );
    }
}

#[test]
fn la_tokens_are_no_name() {
    for la in [
        PgToken::FormatLa,
        PgToken::NotLa,
        PgToken::NullsLa,
        PgToken::WithLa,
        PgToken::WithoutLa,
    ] {
        assert!(KEYWORDS.iter().all(|entry| entry.token != la), "{la:?}");
        for list in LISTS {
            assert!(
                !alternatives(list).iter().any(|t| t == la.as_str_name()),
                "{} is not in {list}",
                la.as_str_name()
            );
        }
    }
}
