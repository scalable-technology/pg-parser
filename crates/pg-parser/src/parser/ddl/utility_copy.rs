//! PG17 `CopyStmt` and both generations of COPY options (gram.y 3341–3558).
//! Option names, duplicates and execution-time values are deliberately preserved:
//! the raw grammar accepts them, and COPY execution validates them later.

use super::common::{
    boolean_node, def_elem_node, is_op, keyword_id, list_node, make_def_elem, node_of, string_node,
};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::cte::is_with;
use crate::parser::expr::{class, Class};
use crate::parser::indirection::is_star;
use crate::parser::names::is_non_reserved_word;
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{node, AStar, CopyStmt, Node, Token as T};

impl<'a> Parser<'a> {
    #[inline(never)]
    pub(super) fn parse_copy_stmt(&mut self) -> Result<Node> {
        self.expect_kw(T::Copy)?;
        let mut stmt = Box::<CopyStmt>::default();
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            stmt.query = Some(self.read_copy_query()?);
            self.expect_kw(T::To)?;
        } else {
            if self.at_keyword(T::Binary) {
                stmt.options.push(self.read_copy_legacy_option()?);
            }
            stmt.relation = Some(self.parse_qualified_name()?);
            stmt.attlist = self.parse_opt_column_list()?;
            stmt.is_from = if self.eat_keyword(T::From) {
                true
            } else {
                self.expect_kw(T::To)?;
                false
            };
        }
        stmt.is_program = self.eat_keyword(T::Program);
        let file = self.peek().ok_or_else(|| self.syntax(None))?;
        let stdio = self.eat_keyword(T::Stdin) || self.eat_keyword(T::Stdout);
        if !stdio {
            stmt.filename = self.parse_sconst()?.0;
        }
        // An empty string is a filename too: only STDIN/STDOUT are forbidden.
        if stmt.is_program && stdio {
            return Err(Error::Syntax {
                message: "STDIN/STDOUT not allowed with PROGRAM".into(),
                offset: file.span.start,
            });
        }
        if stmt.query.is_none() && (self.at_keyword(T::Using) || self.at_keyword(T::Delimiters)) {
            self.eat_keyword(T::Using);
            let location = self.expect_kw(T::Delimiters)?;
            let arg = string_node(self.parse_sconst()?.0);
            stmt.options.push(def_elem_node(make_def_elem(
                "delimiter".into(),
                Some(arg),
                location,
            )));
        }
        self.eat_keyword(T::With);
        self.read_copy_options(&mut stmt.options)?;
        if let Some(where_token) = self.peek().filter(|_| self.at_keyword(T::Where)) {
            self.bump();
            if stmt.query.is_some() || !stmt.is_from {
                return Err(Error::Syntax {
                    message: "WHERE clause not allowed with COPY TO".into(),
                    offset: where_token.span.start,
                });
            }
            if let Some(error) = self.clause_expr_start_error() {
                return Err(error);
            }
            stmt.where_clause = Some(self.parse_expr()?);
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::CopyStmt(stmt)))
    }

    /// PreparableStmt in a closing-parenthesis context, including WITH/DML.
    /// The COPY wrapper adds one bounded level; the query readers charge their
    /// own nested frames. Keep large statement values off the debug stack.
    #[inline(never)]
    fn read_copy_query(&mut self) -> Result<Box<Node>> {
        let open = self.require_kind(TokenKind::LParen)?;
        self.enter(open)?;
        let outer = self.subquery.replace(self.depth);
        let query = match self.peek().filter(|t| is_with(t)) {
            Some(with) => self.parse_with_stmt(with)?,
            None => self.read_preparable()?,
        };
        self.require_kind(TokenKind::RParen)?;
        self.subquery = outer;
        self.leave();
        Ok(query)
    }

    fn read_copy_options(&mut self, options: &mut Vec<Node>) -> Result<()> {
        if self.eat_kind(TokenKind::LParen) {
            loop {
                let location = self.cursor_location()?;
                let name = self.parse_col_label()?;
                let arg = self.read_copy_generic_arg()?;
                options.push(def_elem_node(make_def_elem(name, arg, location)));
                if !self.eat_kind(TokenKind::Comma) {
                    self.expect_token(TokenKind::RParen)?;
                    return Ok(());
                }
            }
        }
        while matches!(
            keyword_id(self.peek()),
            Some(
                T::Binary
                    | T::Freeze
                    | T::Delimiter
                    | T::NullP
                    | T::Csv
                    | T::HeaderP
                    | T::Quote
                    | T::Escape
                    | T::Force
                    | T::Encoding
            )
        ) {
            options.push(self.read_copy_legacy_option()?);
        }
        Ok(())
    }

    /// `copy_opt_item`: FORCE uses an unparenthesized columnList, and the
    /// implicit flags use Boolean nodes rather than the generic String args.
    fn read_copy_legacy_option(&mut self) -> Result<Node> {
        let token = self.peek().ok_or_else(|| self.syntax(None))?;
        let location = offset_i32(token.span.start)?;
        let id = keyword_id(Some(token));
        self.bump();
        let (name, arg) = match id {
            Some(T::Binary) => ("format", string_node("binary".into())),
            Some(T::Csv) => ("format", string_node("csv".into())),
            Some(T::Freeze) => ("freeze", boolean_node(true)),
            Some(T::HeaderP) => ("header", boolean_node(true)),
            Some(T::Delimiter | T::NullP | T::Quote | T::Escape | T::Encoding) => {
                let name = match id {
                    Some(T::Delimiter) => "delimiter",
                    Some(T::NullP) => "null",
                    Some(T::Quote) => "quote",
                    Some(T::Escape) => "escape",
                    _ => "encoding",
                };
                if id != Some(T::Encoding) {
                    self.eat_keyword(T::As);
                }
                (name, string_node(self.parse_sconst()?.0))
            }
            Some(T::Force) => {
                let name = if self.eat_keyword(T::Quote) {
                    "force_quote"
                } else if self.eat_keyword(T::Not) {
                    self.expect_kw(T::NullP)?;
                    "force_not_null"
                } else {
                    self.expect_kw(T::NullP)?;
                    "force_null"
                };
                let arg = if self.peek().is_some_and(|t| is_star(self.sql, t)) {
                    self.bump();
                    node_of(node::Node::AStar(AStar {}))
                } else {
                    list_node(self.parse_name_list()?)
                };
                (name, arg)
            }
            _ => return Err(self.syntax(Some(token))),
        };
        Ok(def_elem_node(make_def_elem(
            name.into(),
            Some(arg),
            location,
        )))
    }

    /// `copy_generic_opt_arg`: NumericOnly, '*', DEFAULT, a flat string
    /// list, opt_boolean_or_string, or no arg. No recursive option lists.
    fn read_copy_generic_arg(&mut self) -> Result<Option<Node>> {
        if self.at_numeric_only()
            || is_op(self.sql, self.peek(), "+")
            || is_op(self.sql, self.peek(), "-")
        {
            return Ok(Some(self.parse_numeric_only()?.0.into_node()));
        }
        if self.peek().is_some_and(|t| is_star(self.sql, t)) {
            self.bump();
            return Ok(Some(node_of(node::Node::AStar(AStar {}))));
        }
        if self.eat_keyword(T::Default) {
            return Ok(Some(string_node("default".into())));
        }
        if self.eat_kind(TokenKind::LParen) {
            let mut items = Vec::new();
            loop {
                items.push(self.read_copy_string()?);
                if !self.eat_kind(TokenKind::Comma) {
                    self.expect_token(TokenKind::RParen)?;
                    return Ok(Some(list_node(items)));
                }
            }
        }
        if self
            .peek()
            .is_some_and(|t| matches!(t.kind, TokenKind::Comma | TokenKind::RParen))
        {
            return Ok(None);
        }
        self.read_copy_string().map(Some)
    }

    /// `opt_boolean_or_string` (gram.y 1820), not the wider ColLabel:
    /// DEFAULT is allowed as a standalone arg, but never inside a list.
    fn read_copy_string(&mut self) -> Result<Node> {
        let token = self.peek().ok_or_else(|| self.syntax(None))?;
        if class(token) == Class::String {
            return Ok(string_node(self.parse_sconst()?.0));
        }
        match keyword_id(Some(token)) {
            Some(T::TrueP | T::FalseP | T::On) => self.take_name(token).map(string_node),
            _ if is_non_reserved_word(&token.kind) => self.take_name(token).map(string_node),
            _ => Err(self.syntax(Some(token))),
        }
    }
}
