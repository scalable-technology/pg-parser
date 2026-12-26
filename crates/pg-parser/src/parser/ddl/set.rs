//! The generic `SET` and `RESET` core (M4a-0), shared by the `SET` and
//! `RESET` statements (parser/ddl/utility.rs), `ALTER ROLE ... SET`,
//! `ALTER DATABASE ... SET` (`SetResetClause`) and a function's `SET`
//! options (`FunctionSetResetClause`): gram.y 1663 to 1950.
//!
//! Each builds a `VariableSetStmt` with the `kind`, `name`, `args` and
//! `is_local` the oracle prints. The special forms of `set_rest` and
//! `set_rest_more` (`TIME ZONE`, `CATALOG`, `SCHEMA`, `NAMES`, `ROLE`,
//! `SESSION AUTHORIZATION`, `XML OPTION`, `TRANSACTION ...`, `SESSION
//! CHARACTERISTICS`) are the utility family's
//! ([`Parser::parse_set_special`]).

// The M4a family slices call these; until then only the tests do.
#![cfg_attr(not(test), allow(dead_code))]

use super::super::names::{is_col_id, is_non_reserved_word};
use super::super::{is_keyword, offset_i32, Parser};
use super::common::{is_op, keyword_id};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, Node, ParamRef, String as PgString, Token as PgToken, VariableSetKind,
    VariableSetStmt,
};

/// A `VariableSetStmt` node.
pub(in crate::parser) fn variable_set_node(stmt: VariableSetStmt) -> Node {
    Node {
        node: Some(node::Node::VariableSetStmt(stmt)),
    }
}

/// `makeStringConst(value, location)`: an `A_Const` with `sval`.
pub(in crate::parser) fn string_const(sval: String, location: i32) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Sval(PgString { sval })),
        })),
    }
}

/// A `VariableSetStmt` of `kind` for `name`, with `args`, not local.
pub(in crate::parser) fn variable_set(
    kind: VariableSetKind,
    name: String,
    args: Vec<Node>,
) -> VariableSetStmt {
    VariableSetStmt {
        kind: kind.into(),
        name,
        args,
        is_local: false,
    }
}

/// Whether `token` may follow a `var_name`'s first name in a generic
/// `SET`: `TO`, `=`, `.` or `FROM` (`generic_set`, `var_name FROM
/// CURRENT_P`). LALR(1) reads a keyword that also starts a special form
/// (`SET time TO x`, `SET role = 1`, `SET session FROM current`) as the
/// `var_name` when one of these follows it: the oracle.
fn follows_var_name(sql: &str, token: Option<&Token>) -> bool {
    token.is_some_and(|t| {
        is_keyword(t, PgToken::To)
            || is_keyword(t, PgToken::From)
            || t.kind == TokenKind::Dot
            || is_op(sql, Some(t), "=")
    })
}

/// [`follows_var_name`] for the token `n` past the cursor.
pub(in crate::parser) fn follows_var_name_at(parser: &Parser<'_>, n: usize) -> bool {
    follows_var_name(parser.sql, parser.peek_nth(n))
}

impl<'a> Parser<'a> {
    /// Whether a generic `set_rest_more` starts at the cursor: a `ColId`
    /// and one of the tokens [`follows_var_name`] names.
    pub(in crate::parser) fn at_generic_set(&self) -> bool {
        self.peek().is_some_and(|t| is_col_id(&t.kind)) && follows_var_name_at(self, 1)
    }

    /// `var_name: ColId | var_name '.' ColId` (gram.y 1799): the names
    /// joined by `.` (`psprintf("%s.%s")`), each its value (`"A"` is `A`).
    /// After a `.` only a `ColId` may follow (the oracle: `SET a.select`
    /// at `select`, `SET a.*` at `*`, `SET a. TO` at `TO`).
    pub(in crate::parser) fn parse_var_name(&mut self) -> Result<String> {
        let mut name = self.parse_col_id()?;
        while self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            self.bump();
            name.push('.');
            name.push_str(&self.parse_col_id()?);
        }
        Ok(name)
    }

    /// `var_value` (gram.y 1808, with libpg_query's patch 01):
    /// - `opt_boolean_or_string` (gram.y 1820): `TRUE`, `FALSE`, `ON`, a
    ///   `NonReservedWord` (`off`, `none`, `int`, `trim`, `"Q"`) or a
    ///   `Sconst`, a string `A_Const` of its value (`true`, `false`,
    ///   `on`) at the token;
    /// - `NumericOnly`: an `A_Const` with `ival` or `fval` at its first
    ///   token ([`Parser::parse_numeric_only`]);
    /// - `PARAM` (patch 01): a `ParamRef` (`SET a TO $1`).
    ///
    /// Anything else is a syntax error at it (the oracle: `null`, `all`,
    /// `current_user`, `B'1'`, `DEFAULT` after a `,`, the end of input).
    pub(in crate::parser) fn parse_var_value(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        if self.at_numeric_only()
            || is_op(self.sql, Some(token), "+")
            || is_op(self.sql, Some(token), "-")
        {
            let (value, location) = self.parse_numeric_only()?;
            return Ok(value.into_a_const(location));
        }
        let word = match token.kind {
            TokenKind::Param(number) => {
                self.bump();
                return Ok(Node {
                    node: Some(node::Node::ParamRef(ParamRef { number, location })),
                });
            }
            _ if matches!(
                token.kind,
                TokenKind::StringLiteral
                    | TokenKind::EscapeStringLiteral
                    | TokenKind::DollarQuotedString
                    | TokenKind::UnicodeStringLiteral
            ) =>
            {
                self.parse_sconst()?.0
            }
            _ => match keyword_id(Some(token)) {
                Some(PgToken::TrueP) => self.keyword_word("true"),
                Some(PgToken::FalseP) => self.keyword_word("false"),
                Some(PgToken::On) => self.keyword_word("on"),
                _ if is_non_reserved_word(&token.kind) => self.take_name(token)?,
                _ => return Err(self.syntax(Some(token))),
            },
        };
        Ok(string_const(word, location))
    }

    /// Move past the keyword at the cursor; `word` as a `String`.
    fn keyword_word(&mut self, word: &str) -> String {
        self.bump();
        word.to_owned()
    }

    /// `var_list: var_value | var_list ',' var_value` (gram.y 1804).
    pub(in crate::parser) fn parse_var_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![self.parse_var_value()?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(self.parse_var_value()?);
        }
        Ok(list)
    }

    /// The generic forms of `set_rest_more` (gram.y 1700) at the cursor:
    /// `generic_set` (gram.y 1663: `var_name TO|'=' var_list`,
    /// `VAR_SET_VALUE`; `var_name TO|'=' DEFAULT`, `VAR_SET_DEFAULT`) and
    /// `var_name FROM CURRENT_P` (`VAR_SET_CURRENT`). Not local
    /// (`is_local` is the caller's). `DEFAULT` is only the whole value
    /// (the oracle: `SET a TO DEFAULT, 1` at `,`; `SET a TO 1, DEFAULT` at
    /// `DEFAULT`), which the caller sees next.
    pub(in crate::parser) fn parse_generic_set_rest(&mut self) -> Result<VariableSetStmt> {
        let name = self.parse_var_name()?;
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if is_keyword(token, PgToken::From) {
            self.bump();
            self.expect_kw(PgToken::CurrentP)?;
            return Ok(variable_set(
                VariableSetKind::VarSetCurrent,
                name,
                Vec::new(),
            ));
        }
        if !(is_keyword(token, PgToken::To) || is_op(self.sql, Some(token), "=")) {
            return Err(self.syntax(Some(token)));
        }
        self.bump();
        if self.eat_keyword(PgToken::Default) {
            return Ok(variable_set(
                VariableSetKind::VarSetDefault,
                name,
                Vec::new(),
            ));
        }
        let args = self.parse_var_list()?;
        Ok(variable_set(VariableSetKind::VarSetValue, name, args))
    }

    /// `reset_rest` (gram.y 1894) at the cursor: `TIME ZONE` (`timezone`),
    /// `TRANSACTION ISOLATION LEVEL` (`transaction_isolation`), `SESSION
    /// AUTHORIZATION` (`session_authorization`), each `VAR_RESET`; or
    /// `generic_reset` (gram.y 1922): `var_name` (`VAR_RESET`) or `ALL`
    /// (`VAR_RESET_ALL`, no name). The keyword pairs win only with their
    /// second keyword after them: `RESET time`, `RESET session` and
    /// `RESET transaction` are `var_name`s (the oracle). `"all"` is the
    /// variable `all`.
    pub(in crate::parser) fn parse_reset_rest(&mut self) -> Result<VariableSetStmt> {
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let special = match (first, second) {
            (Some(PgToken::Time), Some(PgToken::Zone)) => Some("timezone"),
            (Some(PgToken::Session), Some(PgToken::Authorization)) => Some("session_authorization"),
            (Some(PgToken::Transaction), Some(PgToken::Isolation)) => Some("transaction_isolation"),
            _ => None,
        };
        if let Some(name) = special {
            self.pos += 2;
            if name == "transaction_isolation" {
                self.expect_kw(PgToken::Level)?;
            }
            return Ok(variable_set(
                VariableSetKind::VarReset,
                name.into(),
                Vec::new(),
            ));
        }
        if self.eat_keyword(PgToken::All) {
            return Ok(variable_set(
                VariableSetKind::VarResetAll,
                String::new(),
                Vec::new(),
            ));
        }
        let name = self.parse_var_name()?;
        Ok(variable_set(VariableSetKind::VarReset, name, Vec::new()))
    }

    /// `SetResetClause: SET set_rest | VariableResetStmt` (gram.y 1941) at
    /// the cursor (`SET` or `RESET`), for `ALTER ROLE` and `ALTER
    /// DATABASE`. A special form of `set_rest` is the utility family's
    /// ([`Parser::parse_set_rest`]).
    pub(in crate::parser) fn parse_set_reset_clause(&mut self) -> Result<VariableSetStmt> {
        self.read_set_reset_clause(false)
    }

    /// `FunctionSetResetClause: SET set_rest_more | VariableResetStmt`
    /// (gram.y 1947), for a function's options: as
    /// [`Parser::parse_set_reset_clause`], with no `TRANSACTION` mode list
    /// and no `SESSION CHARACTERISTICS`.
    pub(in crate::parser) fn parse_function_set_reset_clause(&mut self) -> Result<VariableSetStmt> {
        self.read_set_reset_clause(true)
    }

    fn read_set_reset_clause(&mut self, more_only: bool) -> Result<VariableSetStmt> {
        if self.eat_keyword(PgToken::Reset) {
            return self.parse_reset_rest();
        }
        self.expect_kw(PgToken::Set)?;
        self.parse_set_rest(more_only)
    }
}
