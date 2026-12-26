//! Delimiter and incomplete-expression checks for SQL grammar that has not
//! landed in the shared SQL parser yet.

use crate::lexer::{tokenize, Token, TokenKind};
use crate::{Error, Result};

use super::scan::MAX_DEPTH;

pub(super) fn check_statement_start(tokens: &[Token], sql: &str) -> Result<()> {
    // Query contexts (FOR, RETURN QUERY, OPEN, DECLARE CURSOR) allow `TABLE`
    // and parenthesized SELECT/VALUES/TABLE/WITH queries; standalone
    // `stmt_execsql` rejects leading `(` and `TABLE` in `simple_execsql`.
    let mut parens = 0_usize;
    while tokens
        .get(parens)
        .is_some_and(|token| token.kind == TokenKind::LParen)
    {
        if parens == MAX_DEPTH {
            let offset = tokens.get(parens).map_or(sql.len(), |t| t.span.start);
            return Err(Error::RecursionLimit {
                limit: MAX_DEPTH,
                offset,
            });
        }
        parens += 1;
    }
    let Some(token) = tokens.get(parens) else {
        return Err(syntax("expected a SQL statement", sql.len()));
    };
    const QUERY_HEADS: &[&str] = &["select", "table", "values", "with"];
    const HEADS: &[&str] = &[
        "abort",
        "alter",
        "analyse",
        "analyze",
        "begin",
        "call",
        "checkpoint",
        "close",
        "cluster",
        "comment",
        "commit",
        "copy",
        "create",
        "deallocate",
        "declare",
        "delete",
        "discard",
        "do",
        "drop",
        "end",
        "execute",
        "explain",
        "fetch",
        "grant",
        "import",
        "insert",
        "listen",
        "load",
        "lock",
        "merge",
        "move",
        "notify",
        "prepare",
        "reassign",
        "refresh",
        "reindex",
        "release",
        "reset",
        "revoke",
        "rollback",
        "savepoint",
        "security",
        "select",
        "set",
        "show",
        "start",
        "table",
        "truncate",
        "unlisten",
        "update",
        "vacuum",
        "values",
        "with",
    ];
    let allowed = if parens > 0 { QUERY_HEADS } else { HEADS };
    if matches!(token.kind, TokenKind::Keyword { .. })
        && allowed
            .iter()
            .any(|head| token.text(sql).eq_ignore_ascii_case(head))
    {
        Ok(())
    } else {
        Err(syntax("expected a SQL statement", token.span.start))
    }
}

// TODO(post-M3+M4a-merge): remove once crate::parse covers full SQL
pub(super) fn check_unsupported(sql: &str) -> Result<()> {
    let tokens = tokenize(sql)?;
    check_statement_start(&tokens, sql)?;
    let first = tokens
        .iter()
        .find(|token| token.kind != TokenKind::LParen)
        .map_or("", |token| token.text(sql));
    let dml = [
        "select", "insert", "update", "delete", "merge", "values", "table", "with",
    ]
    .iter()
    .any(|name| first.eq_ignore_ascii_case(name));
    let mut delimiters = Vec::new();
    let mut previous = "";
    let mut before_previous: &str = "";
    for token in &tokens {
        let text = token.text(sql);
        // These comparison tokens require an expression on the right. A star
        // cannot start one; AND/OR cannot be its unquoted identifier. Operators
        // in USING and OPERATOR(...) are names, not expression operators.
        if dml
            && comparison(previous)
            && !before_previous.eq_ignore_ascii_case("using")
            && !delimiters
                .last()
                .is_some_and(|&(_, operator_name)| operator_name)
            && (text == "*" || text.eq_ignore_ascii_case("and") || text.eq_ignore_ascii_case("or"))
        {
            return Err(syntax("missing SQL operand", token.span.start));
        }
        let close = match text {
            "(" | "[" => {
                if delimiters.len() == MAX_DEPTH {
                    return Err(Error::RecursionLimit {
                        limit: MAX_DEPTH,
                        offset: token.span.start,
                    });
                }
                delimiters.push((
                    if text == "(" { ")" } else { "]" },
                    previous.eq_ignore_ascii_case("operator"),
                ));
                false
            }
            ")" | "]" => {
                let Some((expected, operator_name)) = delimiters.pop() else {
                    return Err(syntax("unmatched SQL delimiter", token.span.start));
                };
                if text != expected {
                    return Err(syntax("unmatched SQL delimiter", token.span.start));
                }
                !operator_name
            }
            _ => false,
        };
        if dml && (close || text == ";") && unfinished(previous, before_previous) {
            return Err(syntax("missing SQL operand", token.span.start));
        }
        before_previous = previous;
        previous = text;
    }
    if !delimiters.is_empty() {
        return Err(syntax("unclosed SQL delimiter", sql.len()));
    }
    if dml && unfinished(previous, before_previous) {
        return Err(syntax("incomplete SQL statement", sql.len()));
    }
    Ok(())
}

fn comparison(token: &str) -> bool {
    matches!(token, "=" | "<" | ">" | "<=" | ">=" | "<>" | "!=")
}

fn unfinished(token: &str, previous: &str) -> bool {
    if previous == "." || previous.eq_ignore_ascii_case("as") {
        return false;
    }
    incomplete(token, previous)
        || [
            "where",
            "having",
            "on",
            "from",
            "set",
            "returning",
            "then",
            "limit",
            "offset",
            "join",
            "using",
        ]
        .iter()
        .any(|keyword| token.eq_ignore_ascii_case(keyword))
        || token.eq_ignore_ascii_case("by")
            && (previous.eq_ignore_ascii_case("order") || previous.eq_ignore_ascii_case("group"))
}

fn incomplete(token: &str, previous: &str) -> bool {
    token == ","
        || matches!(
            token,
            "+" | "-" | "/" | "%" | "^" | "=" | "<" | ">" | "<=" | ">=" | "<>" | "!=" | "::"
        ) && !previous.eq_ignore_ascii_case("using")
}

fn syntax(message: &str, offset: usize) -> Error {
    Error::Syntax {
        message: message.into(),
        offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_heads_and_incomplete_clauses() {
        for sql in [
            "",
            "bogus 1",
            "'select' 1",
            "\"select\" 1",
            "(UPDATE t SET x = 1)",
            "(DELETE FROM t)",
            "SELECT x FROM t ORDER BY",
            "SELECT x FROM t GROUP BY",
            "SELECT x FROM t LIMIT",
            "SELECT x FROM t OFFSET",
            "SELECT x FROM t JOIN",
            "DELETE FROM t USING",
            "SELECT x FROM t JOIN u ON",
            "SELECT x HAVING",
            "SELECT x FROM t WHERE x = *",
            "SELECT x FROM t WHERE x = AND true",
            "SELECT x FROM t WHERE x = OR true",
            "SELECT (x FROM t ORDER BY)",
        ] {
            assert!(check_unsupported(sql).is_err(), "accepted {sql:?}");
        }
    }

    #[test]
    fn preserves_stars_operator_names_and_keyword_identifiers() {
        for sql in [
            "SELECT * FROM t",
            "SELECT t.* FROM t",
            "SELECT count(*) FROM t",
            "SELECT x FROM t ORDER BY x USING <",
            "SELECT x FROM t ORDER BY x USING =",
            "SELECT x OPERATOR(pg_catalog.=) y FROM t",
            "SELECT x <@ y FROM t",
            "SELECT x AS limit",
            "SELECT x AS offset",
            "SELECT x AS join",
            "SELECT x AS having",
            "SELECT t.limit FROM t",
            "SELECT t.on FROM t",
            "VALUES (1)",
            "WITH t AS (SELECT 1) SELECT * FROM t",
            "(SELECT 1 FROM t)",
            "((VALUES (1)))",
            "(TABLE t)",
            "TABLE t",
            "SELECT 1;",
        ] {
            assert!(check_unsupported(sql).is_ok(), "rejected {sql:?}");
        }
    }
}
