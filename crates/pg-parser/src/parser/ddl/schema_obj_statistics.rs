//! PG17 CreateStatsStmt, stats_param and AlterStatsStmt. FROM takes the
//! complete from_list grammar, even forms rejected later during execution.

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::from::Step;
use crate::parser::names::is_col_id;
use crate::parser::Parser;
use crate::protobuf::{
    node, AlterStatsStmt, CreateStatsStmt, Node, ObjectType, StatsElem, Token as T,
};

use super::super::common::{integer_node, keyword_id, node_of, AlterForms, AlterTarget};

impl Parser<'_> {
    /// CREATE STATISTICS at STATISTICS. The name is optional except after
    /// IF NOT EXISTS; kinds are arbitrary ColIds in the raw grammar.
    pub(super) fn parse_create_statistics(&mut self) -> Result<Node> {
        self.expect_kw(T::Statistics)?;
        let mut stmt = Box::<CreateStatsStmt>::default();
        stmt.if_not_exists = self.parse_opt_if_not_exists()?;
        if stmt.if_not_exists || self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            stmt.defnames = self.parse_any_name_nodes()?;
        }
        stmt.stat_types = self.parse_opt_column_list()?;
        self.expect_kw(T::On)?;
        loop {
            stmt.exprs.push(self.parse_statistics_element()?);
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                break;
            }
            self.bump();
        }
        self.expect_kw(T::From)?;
        stmt.relations = self.parse_statistics_from()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateStatsStmt(*stmt)))
    }

    /// stats_param: ColId, func_expr_windowless, or '(' a_expr ')'. The
    /// operand's existing windowless mode excludes casts and FILTER/OVER
    /// after the call without restricting any expression inside its arguments.
    fn parse_statistics_element(&mut self) -> Result<Node> {
        let mut elem = Box::<StatsElem>::default();
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            // A subquery needs its own parentheses inside this a_expr.
            if keyword_id(self.peek_nth(1)) == Some(T::Select) {
                return Err(self.syntax(self.peek_nth(1)));
            }
            elem.expr = Some(self.parse_paren_a_expr()?);
        } else if self.at_statistics_function() {
            elem.expr = Some(self.parse_statistics_function()?);
        } else {
            elem.name = self.parse_col_id()?;
        }
        Ok(node_of(node::Node::StatsElem(elem)))
    }

    /// The func_expr_windowless starts from gram.y, shared in shape with
    /// FROM function tables. ROW, GROUPING, EXISTS and ARRAY are c_exprs,
    /// but cannot be unparenthesized statistics elements.
    fn at_statistics_function(&self) -> bool {
        let id = keyword_id(self.peek());
        let paren = self
            .peek_nth(1)
            .is_some_and(|t| t.kind == TokenKind::LParen);
        match id {
            Some(
                T::CurrentCatalog
                | T::CurrentDate
                | T::CurrentRole
                | T::CurrentSchema
                | T::CurrentTime
                | T::CurrentTimestamp
                | T::CurrentUser
                | T::Localtime
                | T::Localtimestamp
                | T::SessionUser
                | T::SystemUser
                | T::User,
            ) => true,
            Some(T::Collation) if keyword_id(self.peek_nth(1)) == Some(T::For) => true,
            Some(
                T::Cast
                | T::Coalesce
                | T::Nullif
                | T::Greatest
                | T::Least
                | T::MergeAction
                | T::Extract
                | T::Normalize
                | T::Overlay
                | T::Position
                | T::Substring
                | T::Treat
                | T::Trim
                | T::Xmlconcat
                | T::Xmlelement
                | T::Xmlexists
                | T::Xmlforest
                | T::Xmlparse
                | T::Xmlpi
                | T::Xmlroot
                | T::Xmlserialize
                | T::Json
                | T::JsonArray
                | T::JsonArrayagg
                | T::JsonExists
                | T::JsonObject
                | T::JsonObjectagg
                | T::JsonQuery
                | T::JsonScalar
                | T::JsonSerialize
                | T::JsonValue,
            ) => paren,
            _ => self
                .func_name_end()
                .and_then(|end| self.tokens.get(end))
                .is_some_and(|t| t.kind == TokenKind::LParen),
        }
    }

    #[inline(never)]
    fn parse_statistics_function(&mut self) -> Result<Box<Node>> {
        let c_expr_at = self.c_expr_at.replace(self.depth);
        let windowless = self.windowless.replace(self.pos);
        let result = self.parse_operand();
        self.c_expr_at = c_expr_at;
        self.windowless = windowless;
        result
    }

    /// Drive the existing FROM state machine, keeping it on the heap while
    /// nested expressions and subqueries use the existing depth guards.
    fn parse_statistics_from(&mut self) -> Result<Vec<Node>> {
        let mut from = self.new_from_list(false);
        while !from.is_done() {
            match self.next_from_part(&mut from)? {
                Some(Step::Subquery) => {
                    let select = self.parse_subquery_operand();
                    self.push_subselect(&mut from, select);
                }
                Some(Step::Function) => self.read_function_part(&mut from),
                Some(Step::Expr) => {
                    if let Some(error) = self.clause_expr_start_error() {
                        return Err(error);
                    }
                    let expr = self.parse_expr()?;
                    self.place_from_expr(&mut from, expr, self.height)?;
                }
                None => {}
            }
        }
        Ok(from.take_items().0)
    }

    /// ALTER STATISTICS after STATISTICS. Only SET STATISTICS permits
    /// IF EXISTS. DEFAULT stores NULL, a signed Iconst an Integer node.
    pub(super) fn parse_alter_statistics(&mut self) -> Result<Node> {
        let mut stmt = Box::<AlterStatsStmt>::default();
        stmt.missing_ok = self.parse_opt_if_exists();
        stmt.defnames = self.parse_any_name_nodes()?;
        if !stmt.missing_ok
            && !matches!(
                (keyword_id(self.peek()), keyword_id(self.peek_nth(1))),
                (Some(T::Set), Some(T::Statistics))
            )
        {
            return self.parse_alter_forms(
                ObjectType::ObjectStatisticExt,
                AlterTarget::AnyName(stmt.defnames),
                AlterForms {
                    rename: true,
                    owner: true,
                    set_schema: true,
                    only: true,
                },
            );
        }
        self.expect_kw(T::Set)?;
        self.expect_kw(T::Statistics)?;
        if !self.eat_keyword(T::Default) {
            stmt.stxstattarget = Some(Box::new(integer_node(self.parse_signed_iconst()?.0)));
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterStatsStmt(stmt)))
    }
}
