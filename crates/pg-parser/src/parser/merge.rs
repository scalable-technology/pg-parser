//! PostgreSQL 17 MERGE and its WHEN actions.

use super::{internal, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, CmdType, MergeMatchKind, MergeStmt, MergeWhenClause, Node, OverridingKind,
    Token as PgToken,
};

impl Parser<'_> {
    #[inline(never)]
    pub(super) fn parse_merge_stmt(&mut self, merge: &Token) -> Result<Box<Node>> {
        // A MERGE inside a CTE retains the statement and action readers
        // across recursion into its source, predicates or values.
        let levels = if self.depth == 0 { 0 } else { 10 };
        self.enter_levels(merge, levels)?;
        let outer = self.subquery.map(|_| self.depth);
        let outer = std::mem::replace(&mut self.subquery, outer);
        self.bump();
        let stmt = self.read_merge(merge)?;
        self.subquery = outer;
        self.depth -= levels;
        if !self.ends_target_list(self.peek()) {
            return Err(self.syntax(self.peek()));
        }
        Ok(Box::new(Node {
            node: Some(node::Node::MergeStmt(stmt)),
        }))
    }

    #[inline(never)]
    fn read_merge(&mut self, merge: &Token) -> Result<Box<MergeStmt>> {
        self.require_keyword(PgToken::Into)?;
        let mut stmt = Box::new(MergeStmt {
            relation: Some(self.read_dml_relation(false)?),
            ..Default::default()
        });
        self.require_keyword(PgToken::Using)?;
        let mut source = self.read_dml_from_list(true)?.into_iter();
        stmt.source_relation =
            Some(Box::new(source.next().ok_or_else(|| {
                internal(merge.span.start, "MERGE without a source relation")
            })?));
        let mut tallest = self.height;
        self.require_keyword(PgToken::On)?;
        stmt.join_condition = Some(self.parse_expr()?);
        tallest = tallest.max(self.height);
        loop {
            let when = self.require_keyword(PgToken::When)?;
            stmt.merge_when_clauses.push(self.read_merge_when(when)?);
            tallest = tallest.max(self.height);
            if !self
                .peek()
                .is_some_and(|t| super::is_keyword(t, PgToken::When))
            {
                break;
            }
        }
        stmt.returning_list = self.read_dml_returning()?;
        self.height = self.checked_height(merge, tallest.max(self.height) + 1)?;
        Ok(stmt)
    }

    #[inline(never)]
    fn read_merge_when(&mut self, when: &Token) -> Result<Node> {
        let kind = if self.eat_keyword(PgToken::Not) {
            self.require_keyword(PgToken::Matched)?;
            if self.eat_keyword(PgToken::By) {
                if self.eat_keyword(PgToken::Source) {
                    MergeMatchKind::MergeWhenNotMatchedBySource
                } else {
                    self.require_keyword(PgToken::Target)?;
                    MergeMatchKind::MergeWhenNotMatchedByTarget
                }
            } else {
                MergeMatchKind::MergeWhenNotMatchedByTarget
            }
        } else {
            self.require_keyword(PgToken::Matched)?;
            MergeMatchKind::MergeWhenMatched
        };
        let mut clause = Box::new(MergeWhenClause {
            match_kind: kind.into(),
            r#override: OverridingKind::OverridingNotSet.into(),
            ..Default::default()
        });
        let mut tallest = 0;
        if self.eat_keyword(PgToken::And) {
            clause.condition = Some(self.parse_expr()?);
            tallest = self.height + 1;
        }
        self.require_keyword(PgToken::Then)?;
        let has_target = kind != MergeMatchKind::MergeWhenNotMatchedByTarget;
        let action = if self.eat_keyword(PgToken::Do) {
            self.require_keyword(PgToken::Nothing)?;
            CmdType::CmdNothing
        } else if has_target && self.eat_keyword(PgToken::Update) {
            self.require_keyword(PgToken::Set)?;
            clause.target_list = self.read_set_list()?;
            tallest = tallest.max(self.height + 1);
            CmdType::CmdUpdate
        } else if has_target && self.eat_keyword(PgToken::DeleteP) {
            CmdType::CmdDelete
        } else if !has_target && self.eat_keyword(PgToken::Insert) {
            self.read_merge_insert(&mut clause)?;
            tallest = tallest.max(self.height);
            CmdType::CmdInsert
        } else {
            return Err(self.syntax(self.peek()));
        };
        clause.command_type = action.into();
        self.height = self.checked_height(when, tallest)?;
        Ok(Node {
            node: Some(node::Node::MergeWhenClause(clause)),
        })
    }

    #[inline(never)]
    fn read_merge_insert(&mut self, clause: &mut MergeWhenClause) -> Result<()> {
        if self.eat_keyword(PgToken::Default) {
            self.require_keyword(PgToken::Values)?;
            self.height = 0;
            return Ok(());
        }
        let mut height = 0;
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            clause.target_list = self.read_insert_columns()?;
            height = self.height + 1;
        }
        clause.r#override = self.read_overriding()?.into();
        self.require_keyword(PgToken::Values)?;
        let open = self.require_kind(TokenKind::LParen)?;
        self.enter(open)?;
        loop {
            clause.values.push(*self.parse_expr()?);
            height = height.max(self.height + 1);
            if !self.eat_kind(TokenKind::Comma) {
                break;
            }
        }
        self.require_kind(TokenKind::RParen)?;
        self.leave();
        self.height = height;
        Ok(())
    }
}
