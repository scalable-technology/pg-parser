//! PostgreSQL 17 keyword classification table.
//!
//! Matches PostgreSQL's `kwlist.h` four-tier keyword taxonomy:
//! - [`KeywordCategory::Unreserved`]
//! - [`KeywordCategory::ColName`]
//! - [`KeywordCategory::TypeFuncName`]
//! - [`KeywordCategory::Reserved`]
//!
//! Milestone 1 will populate the complete PG17 `kwlist.h` table and verify it
//! differentially against `pg_query::scan`.

/// PostgreSQL keyword reservation category (`kwlist.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeywordCategory {
    Unreserved,
    ColName,
    TypeFuncName,
    Reserved,
}

/// A recognized PostgreSQL keyword entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeywordInfo {
    pub name: &'static str,
    pub category: KeywordCategory,
}

/// Seed keyword table (full PG17 `kwlist.h` populated in Milestone 1).
const KEYWORDS: &[KeywordInfo] = &[
    KeywordInfo {
        name: "all",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "alter",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "and",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "as",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "asc",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "begin",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "between",
        category: KeywordCategory::ColName,
    },
    KeywordInfo {
        name: "by",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "case",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "cast",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "commit",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "create",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "default",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "delete",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "desc",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "distinct",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "do",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "drop",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "else",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "end",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "exists",
        category: KeywordCategory::ColName,
    },
    KeywordInfo {
        name: "false",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "from",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "function",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "group",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "having",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "if",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "in",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "inner",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "insert",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "into",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "is",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "join",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "key",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "language",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "lateral",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "left",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "limit",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "merge",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "not",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "null",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "offset",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "on",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "or",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "order",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "outer",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "policy",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "primary",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "returning",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "right",
        category: KeywordCategory::TypeFuncName,
    },
    KeywordInfo {
        name: "rollback",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "select",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "set",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "table",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "then",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "true",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "union",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "update",
        category: KeywordCategory::Unreserved,
    },
    KeywordInfo {
        name: "values",
        category: KeywordCategory::ColName,
    },
    KeywordInfo {
        name: "when",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "where",
        category: KeywordCategory::Reserved,
    },
    KeywordInfo {
        name: "with",
        category: KeywordCategory::Reserved,
    },
];

/// Look up an ASCII case-insensitive PostgreSQL keyword.
pub fn lookup_keyword(ident: &str) -> Option<KeywordInfo> {
    if ident.len() > 64 || !ident.is_ascii() {
        return None;
    }
    let lower = ident.to_ascii_lowercase();
    KEYWORDS
        .binary_search_by_key(&lower.as_str(), |kw| kw.name)
        .ok()
        .map(|idx| KEYWORDS[idx])
}
