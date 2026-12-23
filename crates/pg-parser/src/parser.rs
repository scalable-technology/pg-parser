//! PostgreSQL 17 SQL parser entry points.
//!
//! [`parse`] returns [`ParseResult`], the `pg_query.proto` tree that
//! `pg_query::parse` returns. The statement grammar is not built yet (it is
//! rebuilt on these types from M2a-8 on): input with no statement gives the
//! empty tree, and any statement gives [`Error::Unsupported`].

use crate::error::{Error, Result};
use crate::lexer::{tokenize, TokenKind};
use crate::protobuf::ParseResult;
use crate::PG_VERSION_NUM;

/// Configuration options for [`parse_with_options`].
#[derive(Debug, Clone, Copy)]
pub struct ParserOptions {
    /// Maximum AST nesting depth before failing cleanly with [`Error::RecursionLimit`].
    pub max_depth: usize,
}

impl Default for ParserOptions {
    fn default() -> Self {
        Self { max_depth: 256 }
    }
}

/// Parse PostgreSQL 17 SQL into a [`ParseResult`] using default options.
///
/// The tree has the shape and values of `pg_query::parse(sql)?.protobuf`.
/// Input with only whitespace, comments and `;` is the empty tree.
///
/// # Errors
///
/// - [`Error::Syntax`] or [`Error::Unterminated`]: the input is not valid
///   SQL. The whole input is lexed first, so a bad token anywhere fails here.
/// - [`Error::Unsupported`]: the input holds a statement that pg-parser cannot
///   parse yet. Treat it as a rejection; it says nothing about validity.
///
/// ```
/// use pg_parser::{parse, Error, ParseResult};
///
/// assert_eq!(
///     parse("-- only a comment\n;"),
///     Ok(ParseResult { version: 170004, stmts: vec![] })
/// );
/// assert!(matches!(parse("SELECT 1"), Err(Error::Unsupported { offset: 0, .. })));
/// assert!(matches!(parse("SELECT 'x"), Err(Error::Unterminated { .. })));
/// ```
pub fn parse(sql: &str) -> Result<ParseResult> {
    parse_with_options(sql, ParserOptions::default())
}

/// Parse PostgreSQL 17 SQL with explicit [`ParserOptions`]. See [`parse`].
pub fn parse_with_options(sql: &str, opts: ParserOptions) -> Result<ParseResult> {
    crate::input::reject_nul(sql)?;
    let tokens = tokenize(sql)?;
    // No statement is parsed yet, so nothing recurses and max_depth has
    // nothing to bound. It applies again when the grammar returns (M2a-8).
    let ParserOptions { max_depth: _ } = opts;
    if let Some(token) = tokens.iter().find(|t| t.kind != TokenKind::Semicolon) {
        return Err(Error::Unsupported {
            feature: format!(
                "statement starting with '{}' (SQL grammar not built yet)",
                token.text(sql)
            ),
            offset: token.span.start,
        });
    }
    Ok(ParseResult {
        version: PG_VERSION_NUM as i32,
        stmts: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::ParseResult;

    fn empty_tree() -> ParseResult {
        ParseResult {
            version: 170004,
            stmts: vec![],
        }
    }

    /// Input with no statement is the empty tree, exactly what pg_query 6.1.1
    /// returns (pinned on the oracle side by `oracle_parse_of_statement_free_input`).
    #[test]
    fn statement_free_input_is_the_empty_tree() {
        for sql in [
            "",
            ";",
            ";;",
            " \t\r\n",
            "-- c\n",
            "-- c",
            "/* c */",
            "/* a /* nested */ b */",
            " ; /* c */ ; -- d\n ; ",
        ] {
            assert_eq!(parse(sql), Ok(empty_tree()), "parse({sql:?})");
            assert_eq!(
                parse_with_options(sql, ParserOptions::default()),
                Ok(empty_tree()),
                "parse_with_options({sql:?})"
            );
        }
    }

    /// Any statement is Unsupported (grammar not built yet), never Syntax and
    /// never Ok. The offset is the first token the parser could not handle.
    #[test]
    fn any_statement_is_unsupported_not_syntax() {
        for (sql, offset) in [
            ("SELECT 1", 0),
            ("SELECT 1;", 0),
            ("  ;\n SELECT 1", 5),
            ("/* c */ SELECT 1 -- d", 8),
            ("; ; select null, TRUE, False", 4),
            ("SELEC 2", 0),
            ("1", 0),
            ("( ;", 0),
            ("\"N\"'x'", 0),
        ] {
            for (name, result) in [
                ("parse", parse(sql)),
                (
                    "parse_with_options",
                    parse_with_options(sql, ParserOptions { max_depth: 1 }),
                ),
            ] {
                assert!(
                    matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                    "{name}({sql:?}) must be Unsupported at byte {offset}: {result:?}"
                );
            }
        }
    }

    /// The whole input is lexed before any statement is looked at, so an
    /// invalid token anywhere stays a lexer error, not Unsupported.
    #[test]
    fn lexer_errors_come_before_unsupported() {
        for sql in [
            "SELECT 'unterminated",
            "SELECT 1; SELECT 'unterminated",
            "/* unterminated",
            "; $$never closed",
            "SELECT 1 \0",
            "\0",
        ] {
            let result = parse(sql);
            assert!(
                matches!(
                    result,
                    Err(Error::Syntax { .. } | Error::Unterminated { .. })
                ),
                "parse({sql:?}) must fail in the lexer: {result:?}"
            );
        }
    }
}
