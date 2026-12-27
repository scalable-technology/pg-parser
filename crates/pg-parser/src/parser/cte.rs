//! WITH clauses and the preparable statements inside CTE bodies.

use super::names::is_col_id;
use super::select::starts_simple_select;
use super::{is_keyword, offset_i32, stmt_start, Parser, Start};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, Boolean, CommonTableExpr, CteCycleClause, CteMaterialize,
    CteSearchClause, Node, String as PgString, Token as PgToken, WithClause,
};

pub(super) fn is_with(token: &Token) -> bool {
    is_keyword(token, PgToken::With) || is_keyword(token, PgToken::WithLa)
}

pub(super) fn string_node(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

fn cycle_flag(boolval: bool) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::AConst(AConst {
            val: Some(a_const::Val::Boolval(Boolean { boolval })),
            location: -1,
            isnull: false,
        })),
    })
}

impl<'a> Parser<'a> {
    #[inline(never)]
    pub(super) fn parse_with_stmt(&mut self, with: &'a Token) -> Result<Box<Node>> {
        let (clause, height) = self.read_with_clause()?;
        let mut stmt = self.read_preparable()?;
        self.attach_with(&mut stmt, clause, height, with)?;
        Ok(stmt)
    }

    /// The bodies of CTEs take PreparableStmt, which excludes utility and DDL.
    #[inline(never)]
    fn read_preparable(&mut self) -> Result<Box<Node>> {
        let token = self.peek().ok_or_else(|| self.syntax(None))?;
        match stmt_start(token) {
            Some(Start::Select) if !is_with(token) => self.read_query(),
            Some(Start::Dml) => self.parse_dml_stmt(token),
            Some(Start::Merge) => self.parse_merge_stmt(token).map(Box::new),
            _ => Err(self.syntax(Some(token))),
        }
    }

    #[inline(never)]
    pub(super) fn read_with_clause(&mut self) -> Result<(WithClause, usize)> {
        let with = self.peek().ok_or_else(|| self.syntax(None))?;
        self.bump();
        // RECURSIVE is also a valid CTE name. AS or a column list after
        // it makes it a name; the modifier must be followed by a ColId.
        let recursive = is_keyword(with, PgToken::With)
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| is_col_id(&t.kind))
            && self.eat_keyword(PgToken::Recursive);
        let mut ctes = Vec::new();
        let mut tallest = 0;
        loop {
            self.read_common_table_expr(&mut ctes)?;
            tallest = tallest.max(self.height);
            if !self.eat_kind(TokenKind::Comma) {
                break;
            }
        }
        let height = self.checked_height(with, tallest + 1)?;
        Ok((
            WithClause {
                ctes,
                recursive,
                location: offset_i32(with.span.start)?,
            },
            height,
        ))
    }

    #[inline(never)]
    fn read_common_table_expr(&mut self, ctes: &mut Vec<Node>) -> Result<()> {
        let first = self.peek().ok_or_else(|| self.syntax(None))?;
        let mut cte = self.start_common_table_expr(first)?;
        cte.ctequery = Some(self.read_cte_body()?);
        self.finish_common_table_expr(first, cte, ctes)
    }

    #[inline(never)]
    fn start_common_table_expr(&mut self, first: &Token) -> Result<Box<CommonTableExpr>> {
        let ctename = self.read_col_id()?;
        let aliascolnames = if self.eat_kind(TokenKind::LParen) {
            let list = self.read_column_names()?;
            self.require_kind(TokenKind::RParen)?;
            list
        } else {
            Vec::new()
        };
        self.require_keyword(PgToken::As)?;
        let ctematerialized = if self.eat_keyword(PgToken::Materialized) {
            CteMaterialize::Always
        } else if self.eat_keyword(PgToken::Not) {
            self.require_keyword(PgToken::Materialized)?;
            CteMaterialize::Never
        } else {
            CteMaterialize::Default
        };
        Ok(Box::new(CommonTableExpr {
            ctename,
            aliascolnames,
            ctematerialized: ctematerialized.into(),
            location: offset_i32(first.span.start)?,
            ..Default::default()
        }))
    }

    #[inline(never)]
    fn finish_common_table_expr(
        &mut self,
        first: &Token,
        mut cte: Box<CommonTableExpr>,
        ctes: &mut Vec<Node>,
    ) -> Result<()> {
        let query_height = self.height;
        cte.search_clause = self.read_cte_search()?;
        let (cycle_clause, cycle_height) = self.read_cte_cycle()?;
        cte.cycle_clause = cycle_clause;
        self.height = self.checked_height(first, query_height.max(cycle_height) + 1)?;
        ctes.push(Node {
            node: Some(node::Node::CommonTableExpr(cte)),
        });
        Ok(())
    }

    #[inline(never)]
    fn read_cte_body(&mut self) -> Result<Box<Node>> {
        let open = self.require_kind(TokenKind::LParen)?;
        // A CTE body retains the WITH reader and a statement reader across
        // recursion. Charge those frames as well as the opening parenthesis.
        const BODY_LEVELS: usize = 6;
        self.enter_levels(open, BODY_LEVELS)?;
        let outer = self.subquery.replace(self.depth);
        let body = match self.peek().filter(|t| is_with(t)) {
            Some(with) => self.parse_with_stmt(with)?,
            None => self.read_preparable()?,
        };
        self.require_kind(TokenKind::RParen)?;
        self.subquery = outer;
        self.depth -= BODY_LEVELS;
        Ok(body)
    }

    fn read_column_names(&mut self) -> Result<Vec<Node>> {
        let mut names = Vec::new();
        loop {
            names.push(string_node(self.read_col_id()?));
            if !self.eat_kind(TokenKind::Comma) {
                return Ok(names);
            }
        }
    }

    #[inline(never)]
    fn read_cte_search(&mut self) -> Result<Option<CteSearchClause>> {
        let Some(search) = self.peek().filter(|t| is_keyword(t, PgToken::Search)) else {
            return Ok(None);
        };
        self.bump();
        let search_breadth_first = self.eat_keyword(PgToken::Breadth);
        if !search_breadth_first {
            self.require_keyword(PgToken::Depth)?;
        }
        self.require_keyword(PgToken::FirstP)?;
        self.require_keyword(PgToken::By)?;
        let search_col_list = self.read_column_names()?;
        self.require_keyword(PgToken::Set)?;
        Ok(Some(CteSearchClause {
            search_col_list,
            search_breadth_first,
            search_seq_column: self.read_col_id()?,
            location: offset_i32(search.span.start)?,
        }))
    }

    #[inline(never)]
    fn read_cte_cycle(&mut self) -> Result<(Option<Box<CteCycleClause>>, usize)> {
        let Some(cycle) = self.peek().filter(|t| is_keyword(t, PgToken::Cycle)) else {
            return Ok((None, 0));
        };
        let levels = if self.depth == 0 { 0 } else { 14 };
        let outer = self.subquery;
        self.enter_levels(cycle, levels)?;
        if outer.is_some() {
            self.subquery = Some(self.depth);
        }
        self.bump();
        let cycle_col_list = self.read_column_names()?;
        self.require_keyword(PgToken::Set)?;
        let cycle_mark_column = self.read_col_id()?;
        let (mark, default, height) = if self.eat_keyword(PgToken::To) {
            let mark = self.read_cycle_constant()?;
            let height = self.height;
            self.require_keyword(PgToken::Default)?;
            let default = self.read_cycle_constant()?;
            (mark, default, height.max(self.height))
        } else {
            (cycle_flag(true), cycle_flag(false), 0)
        };
        self.require_keyword(PgToken::Using)?;
        let cycle_path_column = self.read_col_id()?;
        self.depth -= levels;
        self.subquery = outer;
        Ok((
            Some(Box::new(CteCycleClause {
                cycle_col_list,
                cycle_mark_column,
                cycle_mark_value: Some(mark),
                cycle_mark_default: Some(default),
                cycle_path_column,
                location: offset_i32(cycle.span.start)?,
                ..Default::default()
            })),
            height + 1,
        ))
    }

    #[inline(never)]
    fn read_cycle_constant(&mut self) -> Result<Box<Node>> {
        let token = self.peek();
        if self.at_typed_literal() {
            let c_expr_at = self.c_expr_at.replace(self.depth);
            let result = self.parse_const_typed_literal();
            self.c_expr_at = c_expr_at;
            return result;
        }
        if token.is_some_and(|t| {
            matches!(
                t.kind,
                TokenKind::IntegerLiteral
                    | TokenKind::FloatLiteral
                    | TokenKind::BitStringLiteral
                    | TokenKind::HexStringLiteral
                    | TokenKind::StringLiteral
                    | TokenKind::EscapeStringLiteral
                    | TokenKind::DollarQuotedString
                    | TokenKind::UnicodeStringLiteral
            ) || [PgToken::TrueP, PgToken::FalseP, PgToken::NullP]
                .iter()
                .any(|&id| is_keyword(t, id))
        }) {
            self.height = 0;
            return self.parse_atom(token);
        }
        Err(self.syntax(token))
    }

    /// Attach WITH to a query or DML statement. A parenthesized SELECT may
    /// already carry a WITH, which insertSelectOptions rejects.
    #[inline(never)]
    pub(super) fn attach_with(
        &mut self,
        stmt: &mut Node,
        clause: WithClause,
        height: usize,
        with: &Token,
    ) -> Result<()> {
        let field = match stmt.node.as_mut() {
            Some(node::Node::SelectStmt(stmt)) => &mut stmt.with_clause,
            Some(node::Node::InsertStmt(stmt)) => &mut stmt.with_clause,
            Some(node::Node::UpdateStmt(stmt)) => &mut stmt.with_clause,
            Some(node::Node::DeleteStmt(stmt)) => &mut stmt.with_clause,
            _ => return Err(self.syntax(Some(with))),
        };
        if field.is_some() {
            return Err(Error::Syntax {
                message: "multiple WITH clauses not allowed".into(),
                offset: with.span.start,
            });
        }
        self.height = self.checked_height(with, self.height.max(height + 1))?;
        *field = Some(clause);
        Ok(())
    }

    pub(super) fn read_col_id(&mut self) -> Result<String> {
        match self.peek() {
            Some(token) if is_col_id(&token.kind) => self.take_name(token),
            other => Err(self.syntax(other)),
        }
    }

    /// SelectStmt in a CTE or INSERT source, including select_with_parens.
    #[inline(never)]
    pub(super) fn read_query(&mut self) -> Result<Box<Node>> {
        let token = self.peek().ok_or_else(|| self.syntax(None))?;
        if token.kind == TokenKind::LParen {
            return self.read_parenthesized_query();
        }
        if starts_simple_select(token) || is_with(token) {
            return self.read_query_node();
        }
        Err(self.syntax(Some(token)))
    }
}
