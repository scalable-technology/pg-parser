//! Delimiter and incomplete-expression checks for SQL grammar that has not
//! landed in the shared SQL parser yet.

use crate::lexer::tokenize;
use crate::{Error, Result};

use super::scan::MAX_DEPTH;

pub(super) fn check_unsupported(sql: &str) -> Result<()> {
    let tokens = tokenize(sql)?;
    let first = tokens.first().map_or("", |token| token.text(sql));
    let dml = [
        "select", "insert", "update", "delete", "merge", "values", "with",
    ]
    .iter()
    .any(|name| first.eq_ignore_ascii_case(name));
    let mut delimiters = Vec::new();
    let mut previous = "";
    let mut before_previous: &str = "";
    for token in &tokens {
        let text = token.text(sql);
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
        if dml && close && incomplete(previous, before_previous) {
            return Err(syntax("missing SQL operand", token.span.start));
        }
        before_previous = previous;
        previous = text;
    }
    if !delimiters.is_empty() {
        return Err(syntax("unclosed SQL delimiter", sql.len()));
    }
    if dml
        && (incomplete(previous, before_previous)
            || ["where", "having", "on", "from", "set", "returning", "then"]
                .iter()
                .any(|keyword| previous.eq_ignore_ascii_case(keyword)))
    {
        return Err(syntax("incomplete SQL statement", sql.len()));
    }
    Ok(())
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
