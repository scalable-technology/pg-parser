//! `CREATE [OR REPLACE] RULE` (Wave 3 W3-d): `RuleStmt`, gram.y 10864.
//!
//! `CREATE opt_or_replace RULE name AS ON event TO qualified_name
//! where_clause DO opt_instead RuleActionList`, where `event` is `SELECT`,
//! `UPDATE`, `DELETE` or `INSERT` and `RuleActionList` (gram.y 10881) is
//! `NOTHING` (no actions), one `RuleActionStmt`, or `'(' RuleActionMulti
//! ')'`: `RuleActionStmt`s or empty statements joined by `;`, the empty
//! ones dropped. A `RuleActionStmt` (gram.y 10905) is a `SelectStmt`,
//! `InsertStmt`, `UpdateStmt`, `DeleteStmt` (each with an optional `WITH`
//! clause) or `NotifyStmt`; `MERGE` and every other statement are syntax
//! errors.
//!
//! **The parenthesized list.** Each action in it ends at the first `;` or
//! `)` outside its own parentheses. It is read by the statement readers
//! with the token list cut there ([`Parser::parse_bounded_rule_action`]),
//! so for them the action is a whole input; a `;` or `)` inside its
//! parentheses stays in it, where the readers reject it as PostgreSQL does
//! (`(SELECT (1;2))`). The cut is found by one scan of the action's
//! tokens, so the list is read in linear time.
//!
//! **`(` before a `SELECT`.** After `DO`, a `(` can also open a
//! `select_with_parens`, which a set operation or `ORDER BY`, `LIMIT` and
//! the other select options may follow (the oracle: `DO INSTEAD (SELECT 1)
//! UNION SELECT 2`). gram.y takes the `)` after a lone `SELECT` as the
//! `select_with_parens`'s; either reading gives the same tree when the
//! statement ends there. So when a list holds one `SELECT` and no `;`,
//! and something other than the statement's end follows its `)`, the
//! action is read again from the `(` as one `SelectStmt`.

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{keyword_id, node_of};
use crate::parser::Parser;
use crate::protobuf::{node, CmdType, Node, RuleStmt, Token as PgToken};

/// Whether `node` is a `SelectStmt`.
fn is_select(node: &Node) -> bool {
    matches!(node.node, Some(node::Node::SelectStmt(_)))
}

impl<'a> Parser<'a> {
    /// `RuleStmt` (gram.y 10864) with the cursor at `RULE` (`replace` is
    /// `opt_or_replace`). The `WHERE` expression ends at `DO`, which is
    /// reserved; anything else after it is [`Parser::expr_follow_error`]'s.
    pub(super) fn parse_create_rule(&mut self, replace: bool) -> Result<Node> {
        self.bump();
        let mut stmt = Box::new(RuleStmt {
            replace,
            ..RuleStmt::default()
        });
        stmt.rulename = self.parse_col_id()?;
        self.expect_kw(PgToken::As)?;
        self.expect_kw(PgToken::On)?;
        let event = match keyword_id(self.peek()) {
            Some(PgToken::Select) => CmdType::CmdSelect,
            Some(PgToken::Update) => CmdType::CmdUpdate,
            Some(PgToken::DeleteP) => CmdType::CmdDelete,
            Some(PgToken::Insert) => CmdType::CmdInsert,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        stmt.event = event.into();
        self.expect_kw(PgToken::To)?;
        stmt.relation = Some(self.parse_qualified_name()?);
        if self.eat_keyword(PgToken::Where) {
            stmt.where_clause = Some(self.parse_expr()?);
            if !self.at_keyword(PgToken::Do) {
                return Err(self.expr_follow_error(self.peek()));
            }
        }
        self.expect_kw(PgToken::Do)?;
        if self.eat_keyword(PgToken::Instead) {
            stmt.instead = true;
        } else {
            self.eat_keyword(PgToken::Also);
        }
        stmt.actions = self.parse_rule_action_list()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::RuleStmt(stmt)))
    }

    /// `RuleActionList` (gram.y 10881) at the cursor: `NOTHING`, `'('
    /// RuleActionMulti ')'` ([`Parser::parse_rule_action_multi`]), or one
    /// `RuleActionStmt`, which ends the statement.
    #[inline(never)]
    fn parse_rule_action_list(&mut self) -> Result<Vec<Node>> {
        match self.peek() {
            Some(t) if keyword_id(Some(t)) == Some(PgToken::Nothing) => {
                self.bump();
                Ok(Vec::new())
            }
            Some(t) if t.kind == TokenKind::LParen => self.parse_rule_action_multi(),
            _ => Ok(vec![self.parse_rule_action_stmt()?]),
        }
    }

    /// `'(' RuleActionMulti ')'` (gram.y 10888) with the cursor at the
    /// `(`: each action read by [`Parser::parse_bounded_rule_action`], the
    /// empty ones dropped. A lone `SELECT` with something after the `)`
    /// is a `select_with_parens` instead (module docs).
    fn parse_rule_action_multi(&mut self) -> Result<Vec<Node>> {
        let open = self.pos;
        self.bump();
        let mut actions = Vec::new();
        let mut separated = false;
        loop {
            let stop = self.rule_action_end();
            if let Some(action) = self.parse_bounded_rule_action(stop)? {
                actions.push(action);
            }
            match self.peek() {
                Some(t) if t.kind == TokenKind::Semicolon => {
                    self.bump();
                    separated = true;
                }
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                t => return Err(self.syntax(t)),
            }
        }
        if !separated && actions.len() == 1 && actions.iter().all(is_select) && !self.at_stmt_end()
        {
            self.pos = open;
            return Ok(vec![self.parse_rule_action_stmt()?]);
        }
        Ok(actions)
    }

    /// The index of the token that ends the rule action at the cursor in
    /// a parenthesized list: the first `;` or `)` outside the action's own
    /// parentheses, or the end of input.
    fn rule_action_end(&self) -> usize {
        let mut depth = 0usize;
        let mut at = self.pos;
        while let Some(t) = self.tokens.get(at) {
            match t.kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen if depth == 0 => return at,
                TokenKind::RParen => depth -= 1,
                TokenKind::Semicolon if depth == 0 => return at,
                _ => {}
            }
            at += 1;
        }
        at
    }

    /// One `RuleActionStmtOrEmpty` (gram.y 10917) of a parenthesized list:
    /// the tokens from the cursor to `stop` ([`Parser::rule_action_end`]),
    /// `None` if there are none. The readers see the token list cut at
    /// `stop`, so the action must end there; a syntax error at that end
    /// is reported at the `;` or `)` that is there. On success the cursor
    /// is at `stop`.
    #[inline(never)]
    fn parse_bounded_rule_action(&mut self, stop: usize) -> Result<Option<Node>> {
        if self.pos >= stop {
            return Ok(None);
        }
        let full = self.tokens;
        self.tokens = full.get(..stop).unwrap_or(full);
        let action = self.parse_rule_action_stmt();
        let ended = self.peek().is_none();
        self.tokens = full;
        match action {
            Err(Error::Syntax { offset, .. }) if offset == self.sql.len() && stop < full.len() => {
                Err(self.syntax(full.get(stop)))
            }
            Err(e) => Err(e),
            Ok(_) if !ended => Err(self.syntax(self.peek())),
            Ok(action) => Ok(Some(action)),
        }
    }

    /// `RuleActionStmt` (gram.y 10905) at the cursor, read by the
    /// statement readers ([`Parser::parse_stmt`]: on success the cursor is
    /// at the `;` that ends it or at the end of input). Only a `SELECT`
    /// (`SELECT`, `VALUES`, `TABLE`, `(`), `INSERT`, `UPDATE`, `DELETE`,
    /// a `WITH` before one of those, or `NOTIFY` starts one; a `WITH`
    /// before `MERGE` is a syntax error.
    fn parse_rule_action_stmt(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let starts = first.kind == TokenKind::LParen
            || matches!(
                keyword_id(Some(first)),
                Some(
                    PgToken::Select
                        | PgToken::Values
                        | PgToken::Table
                        | PgToken::With
                        | PgToken::WithLa
                        | PgToken::Insert
                        | PgToken::Update
                        | PgToken::DeleteP
                        | PgToken::Notify
                )
            );
        if !starts {
            return Err(self.syntax(Some(first)));
        }
        let stmt = self.parse_stmt(first)?;
        if matches!(stmt.node, Some(node::Node::MergeStmt(_))) {
            return Err(self.syntax(Some(first)));
        }
        Ok(stmt)
    }
}
