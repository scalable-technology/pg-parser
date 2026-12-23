//! Statement splitting with PostgreSQL 17 scanner quirks preserved.

use crate::error::{Error, Result};
use crate::lexer::{tokenize, TokenKind};

/// Split SQL exactly like `pg_query::split_with_scanner`, including its quirks.
///
/// Returned slices keep leading whitespace and comments and omit the separating
/// semicolon. A statement with no keyword, such as `SELEC 2`, is dropped.
/// This scanner miscuts `BEGIN ATOMIC` bodies and stops splitting after an
/// unmatched `)`. Scan errors return an error.
///
/// Never use this function to decide whether SQL is valid or what it does.
/// `split_with_parser` (planned for a later milestone) is the checked splitter.
pub fn split_with_scanner(sql: &str) -> Result<Vec<&str>> {
    // The pg_query Rust wrapper rejects interior NULs before calling C, even
    // inside comments or quoted text that the lexer would otherwise accept.
    if let Some(offset) = sql.bytes().position(|byte| byte == 0) {
        return Err(Error::Syntax {
            message: "SQL input contains a NUL byte".into(),
            offset,
        });
    }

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
            TokenKind::Keyword(_) => keyword_before_terminator = true,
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
