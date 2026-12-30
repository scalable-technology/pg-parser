//! Statement splitting with PostgreSQL 17 scanner quirks preserved.

use crate::error::{Error, Result};
use crate::lexer::{tokenize, TokenKind};

/// Split SQL exactly like `pg_query::split_with_scanner`, including its quirks.
///
/// Returned slices keep leading whitespace and comments and omit the separating
/// semicolon. A statement with no keyword, such as `SELEC 2`, is dropped.
/// This scanner miscuts `BEGIN ATOMIC` bodies and stops splitting after an
/// unmatched `)`. Scan errors return an error, and so does input longer than
/// PostgreSQL 17 scans (`0x3ffffffd` bytes), as a Syntax error.
///
/// Never use this function to decide whether SQL is valid or what it does.
/// Use [`split_with_parser`] for checked statement splitting.
pub fn split_with_scanner(sql: &str) -> Result<Vec<&str>> {
    crate::input::reject_nul(sql)?;
    crate::input::reject_oversized(sql)?;
    let tokens = tokenize(sql)?;
    let mut statements = Vec::new();
    let mut stmt_start = 0;
    let mut keyword_before_terminator = false;
    let mut open_parens = 0usize;
    let statement_text = |start, end| {
        sql.get(start..end).ok_or_else(|| Error::Syntax {
            message: "invalid statement byte range".into(),
            offset: start,
        })
    };

    for token in tokens {
        match token.kind {
            // NCHAR is a kwlist.h token even when scan.l synthesizes it from
            // the `N` of N'...', so the C splitter counts it as a keyword.
            TokenKind::Keyword { .. } | TokenKind::NationalChar => keyword_before_terminator = true,
            // libpg_query uses size_t: preserve wrapping in both directions.
            TokenKind::LParen => open_parens = open_parens.wrapping_add(1),
            TokenKind::RParen => open_parens = open_parens.wrapping_sub(1),
            TokenKind::Semicolon if open_parens == 0 => {
                if keyword_before_terminator {
                    statements.push(statement_text(stmt_start, token.span.start)?);
                    keyword_before_terminator = false;
                }
                stmt_start = token.span.end;
            }
            _ => {}
        }
    }

    // The scanner's EOF location includes all trailing whitespace and comments.
    if keyword_before_terminator && open_parens == 0 {
        statements.push(statement_text(stmt_start, sql.len())?);
    }
    Ok(statements)
}

/// Split SQL using the full PostgreSQL 17 parser, matching
/// `pg_query::split_with_parser`.
///
/// Unlike [`split_with_scanner`], this parses the entire input and rejects
/// syntax, lexer, NUL, oversized, and recursion-depth errors before returning
/// the exact byte slices for each parsed `RawStmt`. Each statement is parsed
/// exactly as [`crate::parse`] parses it; its tree is dropped as soon as it
/// is built, so at most one statement's tree is in memory.
pub fn split_with_parser(sql: &str) -> Result<Vec<&str>> {
    let spans = crate::parser::parse_stmt_spans(sql)?;
    let mut statements = Vec::with_capacity(spans.len());
    for (stmt_location, stmt_len) in spans {
        let start = usize::try_from(stmt_location).map_err(|_| Error::Syntax {
            message: "invalid statement start offset".into(),
            offset: 0,
        })?;
        let end = if stmt_len == 0 {
            sql.len()
        } else {
            let len = usize::try_from(stmt_len).map_err(|_| Error::Syntax {
                message: "invalid statement length".into(),
                offset: start,
            })?;
            start.checked_add(len).ok_or_else(|| Error::Syntax {
                message: "invalid statement byte range".into(),
                offset: start,
            })?
        };
        let slice = sql.get(start..end).ok_or_else(|| Error::Syntax {
            message: "invalid statement byte range".into(),
            offset: start,
        })?;
        statements.push(slice);
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_statements_across_dollar_quotes_and_comments() {
        let sql = "CREATE FUNCTION f() RETURNS INT AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql; /* ; */ SELECT 'a;b';";
        let statements = split_with_scanner(sql).unwrap();
        assert_eq!(
            statements,
            [
                "CREATE FUNCTION f() RETURNS INT AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql",
                " /* ; */ SELECT 'a;b'",
            ]
        );
    }
}
