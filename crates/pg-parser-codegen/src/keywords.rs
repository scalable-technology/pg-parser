//! Generate keyword metadata from PostgreSQL's verbatim kwlist.h.

use pg_parser::protobuf::{KeywordKind, Token};
use std::fmt::Write;

pub fn generate(source: &str) -> Result<String, String> {
    let mut entries = String::new();
    let mut previous = None;
    let mut longest = 0;
    for (index, line) in source.lines().enumerate() {
        let line = line.trim();
        if !line.starts_with("PG_KEYWORD") {
            continue;
        }
        let error = |message: &str| format!("kwlist.h:{}: {message}: {line}", index + 1);
        let (fields, suffix) = line
            .strip_prefix("PG_KEYWORD(")
            .and_then(|line| line.split_once(')'))
            .ok_or_else(|| error("malformed PG_KEYWORD entry"))?;
        if !suffix.trim().is_empty()
            && !(suffix.trim().starts_with("/*") && suffix.trim().ends_with("*/"))
        {
            return Err(error("unexpected text after PG_KEYWORD entry"));
        }
        let fields: Vec<_> = fields.split(',').map(str::trim).collect();
        let [name, token, kind, label] = fields.as_slice() else {
            return Err(error("expected name, token, category, label"));
        };
        let name = name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .filter(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .ok_or_else(|| error("expected a quoted lowercase ASCII keyword"))?;
        if previous.is_some_and(|previous| previous >= name) {
            return Err(error("keywords must be strictly sorted"));
        }
        previous = Some(name);
        longest = longest.max(name.len());
        let token = Token::from_str_name(token)
            .ok_or_else(|| error("TOKEN has no protobuf::Token value"))?;
        let kind = KeywordKind::from_str_name(kind)
            .filter(|kind| *kind != KeywordKind::NoKeyword)
            .ok_or_else(|| error("unknown keyword category"))?;
        let bare_label = match *label {
            "BARE_LABEL" => true,
            "AS_LABEL" => false,
            _ => return Err(error("unknown bare-label status")),
        };
        writeln!(
            entries,
            "    KeywordInfo {{\n        name: {name:?},\n        token: Token::{token:?},\n        kind: KeywordKind::{kind:?},\n        bare_label: {bare_label},\n    }},"
        )
        .expect("writing to a String cannot fail");
    }
    if previous.is_none() {
        return Err("kwlist.h has no PG_KEYWORD entries".into());
    }
    Ok(include_str!("keywords.rs.in")
        .replace("__KEYWORDS__", &entries)
        .replace("__MAX_KEYWORD_LEN__", &longest.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "PG_KEYWORD(\"abort\", ABORT_P, UNRESERVED_KEYWORD, BARE_LABEL)";

    #[test]
    fn maps_protobuf_names_and_label_flags() {
        let generated = generate(ENTRY).unwrap();
        assert!(generated.contains("token: Token::AbortP,"));
        assert!(generated.contains("kind: KeywordKind::UnreservedKeyword,"));
        assert!(generated.contains("bare_label: true,"));
        assert!(generated.contains("const MAX_KEYWORD_LEN: usize = 5;"));
        let generated = generate(&ENTRY.replace("BARE_LABEL", "AS_LABEL")).unwrap();
        assert!(generated.contains("bare_label: false,"));
    }

    #[test]
    fn rejects_unknown_metadata_and_malformed_entries() {
        for (from, to, expected) in [
            ("ABORT_P", "NOT_A_TOKEN", "TOKEN has no protobuf::Token"),
            ("UNRESERVED_KEYWORD", "UNKNOWN", "unknown keyword category"),
            (
                "UNRESERVED_KEYWORD",
                "NO_KEYWORD",
                "unknown keyword category",
            ),
            ("BARE_LABEL", "UNKNOWN", "unknown bare-label status"),
            (", BARE_LABEL", "", "expected name, token, category, label"),
            ("PG_KEYWORD(", "PG_KEYWORD ", "malformed PG_KEYWORD entry"),
        ] {
            let error = generate(&ENTRY.replace(from, to)).unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(error.contains("kwlist.h:1:"), "{error}");
        }
        assert!(generate("/* no keywords */").is_err());
    }

    #[test]
    fn rejects_duplicate_or_unsorted_keywords() {
        for second in [ENTRY.to_owned(), ENTRY.replace("abort", "aardvark")] {
            let error = generate(&format!("{ENTRY}\n{second}")).unwrap_err();
            assert!(error.contains("kwlist.h:2: keywords must be strictly sorted"));
        }
    }
}
