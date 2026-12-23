use pg_parser::keywords::{lookup_keyword, KEYWORDS};
use pg_parser::protobuf::{KeywordKind, Token};

const KWLIST: &str = include_str!("../../../third_party/libpg_query/kwlist.h");

#[test]
fn keywords_match_kwlist() {
    let lines: Vec<_> = KWLIST
        .lines()
        .filter(|line| line.trim().starts_with("PG_KEYWORD("))
        .collect();
    assert!(
        !lines.is_empty(),
        "the vendored kwlist must contain keywords"
    );
    assert_eq!(
        KEYWORDS.len(),
        lines.len(),
        "entry count must match kwlist.h"
    );

    for (line, entry) in lines.iter().zip(KEYWORDS) {
        let fields: Vec<_> = line
            .trim()
            .strip_prefix("PG_KEYWORD(")
            .expect("PG_KEYWORD prefix")
            .split_once(')')
            .expect("closing parenthesis")
            .0
            .split(',')
            .map(str::trim)
            .collect();
        let [quoted_name, token_name, kind_name, label] = fields.as_slice() else {
            panic!("invalid kwlist entry: {line}");
        };
        let name = quoted_name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .expect("quoted keyword name");
        assert_eq!(entry.name, name);
        assert_eq!(entry.token.as_str_name(), *token_name, "{name}");
        assert_eq!(entry.kind.as_str_name(), *kind_name, "{name}");
        let bare_label = match *label {
            "BARE_LABEL" => true,
            "AS_LABEL" => false,
            _ => panic!("invalid label status: {line}"),
        };
        assert_eq!(entry.bare_label, bare_label, "{name}");

        let mixed: String = name
            .chars()
            .enumerate()
            .map(|(index, ch)| {
                if index % 2 == 0 {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                }
            })
            .collect();
        for word in [name.to_owned(), name.to_ascii_uppercase(), mixed] {
            let actual = lookup_keyword(&word).expect("every keyword must be present");
            assert!(
                std::ptr::eq(actual, entry),
                "{word}: return the table entry"
            );
            let result = pg_query::scan(&word).expect("oracle scans a keyword");
            assert_eq!(result.tokens.len(), 1, "{word}");
            let oracle = &result.tokens[0];
            assert_eq!(oracle.start, 0, "{word}");
            assert_eq!(oracle.end as usize, word.len(), "{word}");
            assert_eq!(actual.token as i32, oracle.token, "{word}: token");
            assert_eq!(actual.kind as i32, oracle.keyword_kind, "{word}: kind");
        }
    }

    let longest = KEYWORDS
        .iter()
        .max_by_key(|entry| entry.name.len())
        .expect("nonempty keyword table");
    let too_long = format!("{}x", longest.name);
    for word in [
        "selec",
        "selectx",
        "select_",
        "sélect",
        "SELÉCT",
        "ſelect",
        "İN",
        "ın",
        "ＳＥＬＥＣＴ",
        &too_long,
    ] {
        let actual = lookup_keyword(word);
        assert!(actual.is_none(), "{word}: must not match a keyword");
        let result = pg_query::scan(word).expect("oracle scans a near-miss identifier");
        assert_eq!(result.tokens.len(), 1, "{word}");
        let oracle = &result.tokens[0];
        assert_eq!(oracle.token, Token::Ident as i32, "{word}: token");
        assert_eq!(
            oracle.keyword_kind,
            KeywordKind::NoKeyword as i32,
            "{word}: kind"
        );
    }
}
