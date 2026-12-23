//! PostgreSQL 17 `base_yylex` lookahead filter (`src/backend/parser/parser.c`).
//!
//! `gram.y` is LALR(1), but five SQL constructs need two tokens of lookahead.
//! `base_yylex` reads one token ahead and replaces the current keyword with an
//! `_LA` token when the next token is a particular keyword:
//!
//! | current   | next                                     | becomes      |
//! |-----------|------------------------------------------|--------------|
//! | `FORMAT`  | `JSON`                                   | `FORMAT_LA`  |
//! | `NOT`     | `BETWEEN`, `IN`, `LIKE`, `ILIKE`, `SIMILAR` | `NOT_LA`  |
//! | `NULLS`   | `FIRST`, `LAST`                          | `NULLS_LA`   |
//! | `WITH`    | `TIME`, `ORDINALITY`                     | `WITH_LA`    |
//! | `WITHOUT` | `TIME`                                   | `WITHOUT_LA` |
//!
//! Both tokens are matched by protobuf token id, never by text: a quoted
//! `"not"` is an identifier, not the `NOT` keyword, so it is never rewritten
//! and never triggers a rewrite.
//!
//! **Comments block the rewrite.** libpg_query's patch
//! `04_lexer_comments_as_tokens` makes `core_yylex` return `SQL_COMMENT` and
//! `C_COMMENT` tokens, and `base_yylex` takes its one-token peek from
//! `core_yylex`. So in `1 NOT /* c */ IN (1)` the token after `NOT` is the
//! comment, `NOT` stays `NOT`, and libpg_query rejects the statement with
//! `syntax error at or near "IN"`. (Unpatched PostgreSQL 17 accepts it.) This
//! filter must therefore run on the token stream that still holds its comment
//! tokens; the caller drops comments afterwards. Run on a stream with the
//! comments already removed, it would accept SQL that libpg_query rejects.
//!
//! The `UIDENT`/`USCONST` `UESCAPE` handling, the other half of `base_yylex`,
//! will be added here in a later slice.

use crate::lexer::{Token, TokenKind};
use crate::protobuf::Token as PgToken;

/// Apply the `base_yylex` `_LA` rewrites to `tokens` in place.
///
/// `tokens` is the core scanner stream with comment tokens kept (see the
/// module docs). Each keyword is checked against the token right after it, as
/// that token was scanned, so the result matches `base_yylex` reading the
/// stream left to right. Only the `token` of a rewritten
/// [`TokenKind::Keyword`] changes; its `kind` and span stay the same.
///
/// One pass, O(n), no recursion, no indexing.
pub(crate) fn apply(tokens: &mut [Token]) {
    // Walk right to left, carrying the scanned id of the token after the
    // current one (`None` for a non-keyword or for end of input).
    let mut next: Option<PgToken> = None;
    for token in tokens.iter_mut().rev() {
        let scanned = match &mut token.kind {
            TokenKind::Keyword { token: id, .. } => {
                let scanned = *id;
                if let Some(rewritten) = next.and_then(|next| rewrite(scanned, next)) {
                    *id = rewritten;
                }
                Some(scanned)
            }
            _ => None,
        };
        next = scanned;
    }
}

/// The `_LA` token `cur` becomes when the token after it is `next`, if any.
///
/// One arm per `case` in the second `switch (cur_token)` of `base_yylex`.
fn rewrite(cur: PgToken, next: PgToken) -> Option<PgToken> {
    use PgToken as T;
    match (cur, next) {
        // FORMAT_LA: parser.c "Replace FORMAT by FORMAT_LA if it's followed by JSON"
        (T::Format, T::Json) => Some(T::FormatLa),
        // NOT_LA: parser.c "Replace NOT by NOT_LA if it's followed by BETWEEN, IN, etc"
        (T::Not, T::Between) => Some(T::NotLa),
        (T::Not, T::InP) => Some(T::NotLa),
        (T::Not, T::Like) => Some(T::NotLa),
        (T::Not, T::Ilike) => Some(T::NotLa),
        (T::Not, T::Similar) => Some(T::NotLa),
        // NULLS_LA: parser.c "Replace NULLS_P by NULLS_LA if it's followed by FIRST or LAST"
        (T::NullsP, T::FirstP) => Some(T::NullsLa),
        (T::NullsP, T::LastP) => Some(T::NullsLa),
        // WITH_LA: parser.c "Replace WITH by WITH_LA if it's followed by TIME or ORDINALITY"
        (T::With, T::Time) => Some(T::WithLa),
        (T::With, T::Ordinality) => Some(T::WithLa),
        // WITHOUT_LA: parser.c "Replace WITHOUT by WITHOUT_LA if it's followed by TIME"
        (T::Without, T::Time) => Some(T::WithoutLa),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::apply;
    use crate::error::Span;
    use crate::lexer::{Token, TokenKind};
    use crate::protobuf::{KeywordKind, Token as PgToken};

    /// Lexer tokens for `sql`, built from real `scan()` output (comments kept).
    ///
    /// The filter reads only keyword ids and the position of every other
    /// token, so a non-keyword that is not a comment becomes `Ident`.
    fn tokens(sql: &str) -> Vec<Token> {
        let scanned = crate::scan(sql).expect("test SQL scans");
        scanned
            .tokens
            .iter()
            .map(|t| {
                let id = t.token();
                let kind = match KeywordKind::try_from(t.keyword_kind) {
                    Ok(KeywordKind::NoKeyword) | Err(_) => match id {
                        PgToken::SqlComment => TokenKind::SqlComment,
                        PgToken::CComment => TokenKind::CComment,
                        _ => TokenKind::Ident,
                    },
                    Ok(kind) => TokenKind::Keyword { kind, token: id },
                };
                let start = usize::try_from(t.start).expect("start fits usize");
                let end = usize::try_from(t.end).expect("end fits usize");
                Token {
                    kind,
                    span: Span::new(start, end),
                }
            })
            .collect()
    }

    /// `(source text, new token)` for each token `apply` changed.
    fn changes(sql: &str) -> Vec<(&str, PgToken)> {
        let before = tokens(sql);
        let mut after = before.clone();
        apply(&mut after);
        assert_eq!(before.len(), after.len());
        before
            .iter()
            .zip(&after)
            .filter(|(b, a)| b != a)
            .map(|(b, a)| {
                assert_eq!(b.span, a.span, "a rewrite keeps the span");
                match (&b.kind, &a.kind) {
                    (
                        TokenKind::Keyword { kind: bk, .. },
                        TokenKind::Keyword { kind: ak, token },
                    ) => {
                        assert_eq!(bk, ak, "a rewrite keeps the keyword kind");
                        (b.text(sql), *token)
                    }
                    other => panic!("only keyword ids change, got {other:?}"),
                }
            })
            .collect()
    }

    // One test per parser.c row.

    #[test]
    fn format_before_json() {
        assert_eq!(
            changes("SELECT JSON_OBJECT('a': '1' FORMAT JSON)"),
            [("FORMAT", PgToken::FormatLa)]
        );
    }

    #[test]
    fn not_before_between() {
        assert_eq!(
            changes("SELECT 1 NOT BETWEEN 0 AND 2"),
            [("NOT", PgToken::NotLa)]
        );
    }

    #[test]
    fn not_before_in() {
        assert_eq!(changes("SELECT 1 NOT IN (1)"), [("NOT", PgToken::NotLa)]);
    }

    #[test]
    fn not_before_like() {
        assert_eq!(
            changes("SELECT 'a' NOT LIKE 'b'"),
            [("NOT", PgToken::NotLa)]
        );
    }

    #[test]
    fn not_before_ilike() {
        assert_eq!(
            changes("SELECT 'a' NOT ILIKE 'b'"),
            [("NOT", PgToken::NotLa)]
        );
    }

    #[test]
    fn not_before_similar() {
        assert_eq!(
            changes("SELECT 'a' NOT SIMILAR TO 'b'"),
            [("NOT", PgToken::NotLa)]
        );
    }

    #[test]
    fn nulls_before_first() {
        assert_eq!(
            changes("SELECT 1 ORDER BY 1 NULLS FIRST"),
            [("NULLS", PgToken::NullsLa)]
        );
    }

    #[test]
    fn nulls_before_last() {
        assert_eq!(
            changes("SELECT 1 ORDER BY 1 NULLS LAST"),
            [("NULLS", PgToken::NullsLa)]
        );
    }

    #[test]
    fn with_before_time() {
        assert_eq!(
            changes("SELECT CAST(x AS timestamp WITH TIME ZONE)"),
            [("WITH", PgToken::WithLa)]
        );
    }

    #[test]
    fn with_before_ordinality() {
        assert_eq!(
            changes("SELECT * FROM generate_series(1, 2) WITH ORDINALITY"),
            [("WITH", PgToken::WithLa)]
        );
    }

    #[test]
    fn without_before_time() {
        assert_eq!(
            changes("SELECT CAST(x AS time WITHOUT TIME ZONE)"),
            [("WITHOUT", PgToken::WithoutLa)]
        );
    }

    // Non-rewrite cases.

    #[test]
    fn trigger_before_another_keyword_is_not_rewritten() {
        for sql in [
            "SELECT NOT EXISTS (SELECT 1)",
            "WITH RECURSIVE t AS (SELECT 1) SELECT * FROM t",
            "CREATE TABLE t (a int UNIQUE NULLS NOT DISTINCT)",
            "CREATE TABLE t () WITHOUT OIDS",
            // WITHOUT is rewritten only before TIME, not before ORDINALITY.
            "SELECT * FROM f() WITHOUT ORDINALITY",
            // NULLS is rewritten only before FIRST or LAST.
            "SELECT 1 NULLS IN (1)",
        ] {
            assert_eq!(changes(sql), [], "{sql}");
        }
    }

    #[test]
    fn trigger_before_a_non_keyword_is_not_rewritten() {
        for sql in [
            "COPY t TO STDOUT WITH (FORMAT csv)",
            "SELECT 1 FORMAT 'json'",
            "SELECT NOT (1 IN (1))",
            "SELECT 1 NOT = 2",
        ] {
            assert_eq!(changes(sql), [], "{sql}");
        }
    }

    #[test]
    fn trigger_at_end_of_input_is_not_rewritten() {
        for sql in [
            "SELECT 1 NOT",
            "SELECT FORMAT",
            "ORDER BY 1 NULLS",
            "WITH",
            "x WITHOUT",
        ] {
            assert_eq!(changes(sql), [], "{sql}");
        }
    }

    #[test]
    fn matched_by_token_id_not_text() {
        // A quoted word is an identifier: it neither triggers nor is rewritten.
        for sql in [
            "SELECT 1 \"NOT\" IN (1)",
            "SELECT 1 NOT \"IN\" (1)",
            "SELECT 1 ORDER BY 1 NULLS \"FIRST\"",
            "SELECT 1 \"WITH\" TIME",
        ] {
            assert_eq!(changes(sql), [], "{sql}");
        }
        // Keywords are case-insensitive, so lower case still rewrites.
        assert_eq!(
            changes("select json_object('a': '1' format json)"),
            [("format", PgToken::FormatLa)]
        );
    }

    #[test]
    fn comment_between_the_pair_blocks_the_rewrite() {
        // Oracle (libpg_query 17, patch 04_lexer_comments_as_tokens):
        // `SELECT 1 NOT /* c */ IN (1)` and `SELECT 1 NOT -- c\nIN (1)` fail
        // with `syntax error at or near "IN"`; `... WITH /* c */ ORDINALITY`
        // fails at "WITH"; `... NULLS /*c*/ FIRST` fails at "NULLS".
        for sql in [
            "SELECT 1 NOT /* c */ IN (1)",
            "SELECT 1 NOT -- c\nIN (1)",
            "SELECT * FROM generate_series(1, 2) WITH /* c */ ORDINALITY",
            "SELECT 1 ORDER BY 1 NULLS /*c*/ FIRST",
            "SELECT JSON_OBJECT('a': '1' FORMAT /* c */ JSON)",
            "SELECT CAST(x AS time WITHOUT -- c\nTIME ZONE)",
        ] {
            assert_eq!(changes(sql), [], "{sql}");
        }
    }

    #[test]
    fn comment_before_the_pair_still_rewrites() {
        // Oracle: `SELECT 1 /*c*/ NOT IN (1)` parses.
        assert_eq!(
            changes("SELECT 1 /*c*/ NOT IN (1)"),
            [("NOT", PgToken::NotLa)]
        );
        assert_eq!(
            changes("SELECT 1 -- c\nNOT IN (1)"),
            [("NOT", PgToken::NotLa)]
        );
    }

    #[test]
    fn each_token_is_checked_against_the_scanned_next_token() {
        // The first NOT sees NOT, the second sees IN.
        assert_eq!(
            changes("SELECT 1 NOT NOT IN (1)"),
            [("NOT", PgToken::NotLa)]
        );
        let sql = "SELECT 1 NOT NOT IN (1)";
        let mut toks = tokens(sql);
        apply(&mut toks);
        let ids: Vec<_> = toks
            .iter()
            .filter_map(|t| match t.kind {
                TokenKind::Keyword { token, .. } => Some(token),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            [PgToken::Select, PgToken::Not, PgToken::NotLa, PgToken::InP]
        );
        // Adjacent rows each fire on their own next token.
        assert_eq!(
            changes("SELECT 1 NOT IN (1) ORDER BY 1 NULLS LAST"),
            [("NOT", PgToken::NotLa), ("NULLS", PgToken::NullsLa)]
        );
    }

    #[test]
    fn empty_and_single_token_inputs() {
        apply(&mut []);
        assert_eq!(changes("NOT"), []);
        assert_eq!(changes("IN"), []);
    }

    #[test]
    fn applying_twice_changes_nothing_more() {
        let sql = "SELECT 1 NOT IN (1) FORMAT JSON WITH TIME WITHOUT TIME NULLS FIRST";
        let mut once = tokens(sql);
        apply(&mut once);
        let mut twice = once.clone();
        apply(&mut twice);
        assert_eq!(once, twice);
    }
}
