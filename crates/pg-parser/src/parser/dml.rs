//! Raw INSERT, UPDATE and DELETE statements, including ON CONFLICT.

use super::cte::string_node;
use super::from::Step;
use super::indirection::is_star;
use super::names::{is_col_id, is_col_label, is_reserved_keyword, is_type_function_name};
use super::operators::binary_operator;
use super::sublink::starts_select;
use super::{is_keyword, offset_i32, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, Alias, CurrentOfExpr, DefElem, DefElemAction, DeleteStmt, IndexElem,
    InferClause, InsertStmt, MultiAssignRef, Node, OnConflictAction, OnConflictClause,
    OverridingKind, ParamRef, RangeVar, ResTarget, SortByDir, SortByNulls, Token as PgToken,
    UpdateStmt,
};

impl<'a> Parser<'a> {
    #[inline(never)]
    pub(super) fn parse_dml_stmt(&mut self, token: &'a Token) -> Result<Box<Node>> {
        // A DML reader stays on the stack while its assignments, source,
        // predicates and RETURNING expressions descend into another query.
        let levels = if self.depth == 0 { 0 } else { 8 };
        let outer = self.subquery;
        self.enter_levels(token, levels)?;
        // A CTE's closing ')' still ends this statement's target list at
        // the charged depth. Expression readers use that depth for labels.
        if outer.is_some() {
            self.subquery = Some(self.depth);
        }
        self.bump();
        let stmt = self.read_dml_statement(token)?;
        self.depth -= levels;
        self.subquery = outer;
        let next = self.peek();
        if !self.ends_target_list(next) {
            return Err(self.syntax(next));
        }
        Ok(stmt)
    }

    pub(super) fn enter_dml_frame(
        &mut self,
        token: &Token,
        extra: usize,
    ) -> Result<(usize, Option<usize>)> {
        let levels = if self.depth == 0 { 0 } else { extra };
        let outer = self.subquery;
        self.enter_levels(token, levels)?;
        if outer.is_some() {
            self.subquery = Some(self.depth);
        }
        Ok((levels, outer))
    }

    pub(super) fn leave_dml_frame(&mut self, frame: (usize, Option<usize>)) {
        self.depth -= frame.0;
        self.subquery = frame.1;
    }

    #[inline(never)]
    fn read_dml_statement(&mut self, token: &Token) -> Result<Box<Node>> {
        match token.kind {
            TokenKind::Keyword {
                token: PgToken::Insert,
                ..
            } => self.read_insert(token).map(wrap_insert_stmt),
            TokenKind::Keyword {
                token: PgToken::Update,
                ..
            } => self.read_update(token).map(wrap_update_stmt),
            TokenKind::Keyword {
                token: PgToken::DeleteP,
                ..
            } => self.read_delete(token).map(wrap_delete_stmt),
            _ => Err(self.syntax(Some(token))),
        }
    }

    #[inline(never)]
    fn read_insert(&mut self, insert: &Token) -> Result<Box<InsertStmt>> {
        self.require_keyword(PgToken::Into)?;
        let relation = self.read_dml_relation(true)?;
        let mut stmt = Box::new(InsertStmt {
            relation: Some(relation),
            r#override: OverridingKind::OverridingNotSet.into(),
            ..Default::default()
        });
        let mut tallest = 0;
        if self.eat_keyword(PgToken::Default) {
            self.require_keyword(PgToken::Values)?;
        } else {
            tallest = self.read_insert_source(&mut stmt)?;
        }
        if let Some(on) = self.peek().filter(|t| is_keyword(t, PgToken::On)) {
            self.bump();
            stmt.on_conflict_clause = Some(self.read_conflict(on)?);
            tallest = tallest.max(self.height);
        }
        stmt.returning_list = self.read_dml_returning()?;
        self.height = self.checked_height(insert, tallest.max(self.height) + 1)?;
        Ok(stmt)
    }

    #[inline(never)]
    fn read_insert_source(&mut self, stmt: &mut InsertStmt) -> Result<usize> {
        let mut tallest = 0;
        // A '(' starts a column list unless it starts select_with_parens.
        // VALUES is also a ColId, so it starts a query here only before '('.
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            let next = self.tokens.get(self.pos + 1);
            if !next.is_some_and(|t| t.kind == TokenKind::LParen)
                && !starts_select(next, self.tokens.get(self.pos + 2))
            {
                stmt.cols = self.read_insert_columns()?;
                tallest = self.height;
            }
        }
        stmt.r#override = self.read_overriding()?.into();
        let outer = self.insert_source.replace(self.depth);
        let query = self.read_query();
        self.insert_source = outer;
        stmt.select_stmt = Some(query?);
        Ok(tallest.max(self.height))
    }

    #[inline(never)]
    fn read_update(&mut self, update: &Token) -> Result<Box<UpdateStmt>> {
        let mut stmt = new_update(self.read_dml_relation(false)?);
        self.require_keyword(PgToken::Set)?;
        stmt.target_list = self.read_set_list()?;
        let mut tallest = self.height;
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::From)) {
            self.bump();
            stmt.from_clause = self.read_dml_from_list(false)?;
            tallest = tallest.max(self.height);
        }
        stmt.where_clause = self.read_dml_where(true)?;
        tallest = tallest.max(self.height);
        stmt.returning_list = self.read_dml_returning()?;
        self.height = self.checked_height(update, tallest.max(self.height) + 1)?;
        Ok(stmt)
    }

    #[inline(never)]
    fn read_delete(&mut self, delete: &Token) -> Result<Box<DeleteStmt>> {
        self.require_keyword(PgToken::From)?;
        let relation = self.read_dml_relation(false)?;
        let mut stmt = Box::new(DeleteStmt {
            relation: Some(relation),
            ..Default::default()
        });
        let mut tallest = 0;
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Using)) {
            self.bump();
            stmt.using_clause = self.read_dml_from_list(false)?;
            tallest = self.height;
        }
        stmt.where_clause = self.read_dml_where(true)?;
        tallest = tallest.max(self.height);
        stmt.returning_list = self.read_dml_returning()?;
        self.height = self.checked_height(delete, tallest.max(self.height) + 1)?;
        Ok(stmt)
    }

    pub(super) fn read_insert_columns(&mut self) -> Result<Vec<Node>> {
        self.require_kind(TokenKind::LParen)?;
        let mut cols = Vec::new();
        let mut height = 0;
        loop {
            cols.push(wrap_target(self.read_dml_target()?));
            height = height.max(self.height);
            if !self.eat_kind(TokenKind::Comma) {
                break;
            }
        }
        self.require_kind(TokenKind::RParen)?;
        self.height = height;
        Ok(cols)
    }

    pub(super) fn read_overriding(&mut self) -> Result<OverridingKind> {
        if !self.eat_keyword(PgToken::Overriding) {
            return Ok(OverridingKind::OverridingNotSet);
        }
        let kind = if self.eat_keyword(PgToken::SystemP) {
            OverridingKind::OverridingSystemValue
        } else {
            self.require_keyword(PgToken::User)?;
            OverridingKind::OverridingUserValue
        };
        self.require_keyword(PgToken::ValueP)?;
        Ok(kind)
    }

    pub(super) fn read_dml_relation(&mut self, insert: bool) -> Result<RangeVar> {
        let only = !insert && self.eat_keyword(PgToken::Only);
        let parens = only && self.eat_kind(TokenKind::LParen);
        let mut relation = self.qualified_name(false)?;
        relation.inh = !only;
        if parens {
            self.require_kind(TokenKind::RParen)?;
        }
        if !insert && !only && self.peek().is_some_and(|t| is_star(self.sql, t)) {
            self.bump();
        }
        let bare_alias = !insert
            && self
                .peek()
                .is_some_and(|t| is_col_id(&t.kind) && !is_keyword(t, PgToken::Set));
        if self.eat_keyword(PgToken::As) || bare_alias {
            relation.alias = Some(Alias {
                aliasname: self.read_col_id()?,
                colnames: Vec::new(),
            });
        }
        Ok(relation)
    }

    #[inline(never)]
    pub(super) fn read_dml_from_list(&mut self, single: bool) -> Result<Vec<Node>> {
        let mut from = self.new_from_list(single);
        while !from.is_done() {
            match self.next_from_part(&mut from)? {
                Some(Step::Subquery) => {
                    let result = self.parse_subquery_operand();
                    self.push_subselect(&mut from, result);
                }
                Some(Step::Function) => self.read_function_part(&mut from),
                Some(Step::Expr) => {
                    let expr = self.parse_expr()?;
                    self.place_from_expr(&mut from, expr, self.height)?;
                }
                None => {}
            }
        }
        let (items, height) = from.take_items();
        self.height = height.unwrap_or(0);
        Ok(items)
    }

    #[inline(never)]
    fn read_dml_where(&mut self, allow_cursor: bool) -> Result<Option<Box<Node>>> {
        self.height = 0;
        if !self.eat_keyword(PgToken::Where) {
            return Ok(None);
        }
        if allow_cursor
            && self
                .peek()
                .is_some_and(|t| is_keyword(t, PgToken::CurrentP))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| is_keyword(t, PgToken::Of))
        {
            self.bump();
            self.bump();
            return Ok(Some(wrap_current_of(self.read_col_id()?)));
        }
        self.parse_expr().map(Some)
    }

    #[inline(never)]
    pub(super) fn read_dml_returning(&mut self) -> Result<Vec<Node>> {
        if self.eat_keyword(PgToken::Returning) {
            return self.read_returning_targets();
        }
        self.height = 0;
        Ok(Vec::new())
    }

    #[inline(never)]
    fn read_dml_target(&mut self) -> Result<ResTarget> {
        let first = self.peek().ok_or_else(|| self.syntax(None))?;
        let name = self.read_col_id()?;
        self.height = 0;
        let indirection = if self.at_indirection() {
            self.read_target_indirection()?
        } else {
            Vec::new()
        };
        Ok(ResTarget {
            name,
            indirection,
            val: None,
            location: offset_i32(first.span.start)?,
        })
    }

    /// Reuse the indirection reader with a base that leaves every attribute
    /// in the indirection list, including names before the first subscript.
    #[inline(never)]
    fn read_target_indirection(&mut self) -> Result<Vec<Node>> {
        let token = self.peek().ok_or_else(|| self.syntax(None))?;
        let frame = self.enter_dml_frame(token, 8)?;
        let base = wrap_empty_param();
        let mut ind = self.start_indirection(base);
        while self.indirection_step(&mut ind) {
            let bound = self.parse_expr()?;
            self.push_bound(&mut ind, bound);
        }
        let value = self.finish_indirection(&mut ind);
        self.leave_dml_frame(frame);
        let value = value?;
        if let Some(node::Node::AIndirection(ind)) = value.node {
            return Ok(ind.indirection);
        }
        Err(super::internal(
            self.sql.len(),
            "assignment target with no indirection",
        ))
    }

    #[inline(never)]
    pub(super) fn read_set_list(&mut self) -> Result<Vec<Node>> {
        let mut targets = Vec::new();
        let mut tallest = 0;
        loop {
            let at = self.peek().ok_or_else(|| self.syntax(None))?;
            if self.eat_kind(TokenKind::LParen) {
                self.read_multi_assignment(at, &mut targets)?;
            } else {
                self.read_single_assignment(at, &mut targets)?;
            }
            tallest = tallest.max(self.height);
            if !self.eat_kind(TokenKind::Comma) {
                self.height = tallest;
                return Ok(targets);
            }
        }
    }

    #[inline(never)]
    fn read_single_assignment(&mut self, at: &Token, targets: &mut Vec<Node>) -> Result<()> {
        let mut target = self.read_dml_target()?;
        let height = self.height;
        self.require_equals()?;
        target.val = Some(self.parse_expr()?);
        self.height = self.checked_height(at, height.max(self.height + 1))?;
        push_target(targets, target);
        Ok(())
    }

    #[inline(never)]
    fn read_multi_assignment(&mut self, at: &Token, targets: &mut Vec<Node>) -> Result<()> {
        let mut columns = Vec::new();
        let mut tallest = 0;
        loop {
            columns.push(self.read_dml_target()?);
            tallest = tallest.max(self.height);
            if !self.eat_kind(TokenKind::Comma) {
                break;
            }
        }
        self.require_kind(TokenKind::RParen)?;
        let eq = self.require_equals()?;
        let start = self.pos;
        let before = self.assignment_copies;
        let source = self.parse_expr()?;
        let height = self.checked_height(at, tallest.max(self.height + 2))?;
        let end = self.peek().map_or(self.sql.len(), |t| t.span.start);
        let source_bytes = (end - eq.span.end).saturating_add(self.assignment_copies - before);
        let copies = columns.len().saturating_sub(1);
        let cost = self
            .assignment_copies
            .saturating_add(source_bytes.saturating_mul(copies));
        if cost > self.sql.len().saturating_mul(16).max(64 * 1024) {
            return Err(self.unsupported(at, "multi-column assignment expansion"));
        }

        // The PG raw tree shares one pointer across targets. Replay the
        // bounded source expression for the other targets to avoid deeply
        // recursive Clone calls on the owning Rust tree.
        let ncolumns = offset_i32(columns.len())?;
        let mut first_source = Some(source);
        for (index, target) in columns.into_iter().enumerate() {
            let value = match first_source.take() {
                Some(value) => value,
                None => {
                    self.pos = start;
                    self.assignment_copies = before;
                    self.parse_expr()?
                }
            };
            push_multi_target(targets, target, value, offset_i32(index + 1)?, ncolumns);
        }
        self.height = height;
        self.assignment_copies = cost;
        Ok(())
    }

    fn require_equals(&mut self) -> Result<&'a Token> {
        let token = self.peek();
        match token {
            Some(t) if t.kind == TokenKind::Operator && t.text(self.sql) == "=" => {
                self.bump();
                Ok(t)
            }
            _ => Err(self.syntax(token)),
        }
    }

    #[inline(never)]
    fn read_conflict(&mut self, on: &Token) -> Result<Box<OnConflictClause>> {
        let frame = self.enter_dml_frame(on, 10)?;
        self.require_keyword(PgToken::Conflict)?;
        let mut clause = Box::new(OnConflictClause {
            infer: self.read_conflict_inference()?,
            location: offset_i32(on.span.start)?,
            ..Default::default()
        });
        let mut tallest = self.height;
        self.require_keyword(PgToken::Do)?;
        if self.eat_keyword(PgToken::Nothing) {
            clause.action = OnConflictAction::OnconflictNothing.into();
        } else {
            self.require_keyword(PgToken::Update)?;
            self.require_keyword(PgToken::Set)?;
            // The raw PG17 parser accepts this even without an inference
            // clause. The server checks for a target during parse analysis.
            clause.action = OnConflictAction::OnconflictUpdate.into();
            clause.target_list = self.read_set_list()?;
            tallest = tallest.max(self.height + 1);
            clause.where_clause = self.read_dml_where(false)?;
            tallest = tallest.max(self.height + 1);
        }
        self.leave_dml_frame(frame);
        self.height = self.checked_height(on, tallest)?;
        Ok(clause)
    }

    #[inline(never)]
    fn read_conflict_inference(&mut self) -> Result<Option<Box<InferClause>>> {
        self.height = 0;
        let Some(first) = self.peek() else {
            return Ok(None);
        };
        if self.eat_keyword(PgToken::On) {
            self.require_keyword(PgToken::Constraint)?;
            self.height = 1;
            return Ok(Some(Box::new(InferClause {
                conname: self.read_col_id()?,
                location: offset_i32(first.span.start)?,
                ..Default::default()
            })));
        }
        if !self.eat_kind(TokenKind::LParen) {
            return Ok(None);
        }
        let frame = self.enter_dml_frame(first, 10)?;
        let mut infer = Box::new(InferClause {
            location: offset_i32(first.span.start)?,
            ..Default::default()
        });
        let mut tallest = 0;
        loop {
            infer.index_elems.push(self.read_conflict_elem()?);
            tallest = tallest.max(self.height);
            if !self.eat_kind(TokenKind::Comma) {
                break;
            }
        }
        self.require_kind(TokenKind::RParen)?;
        infer.where_clause = self.read_dml_where(false)?;
        self.leave_dml_frame(frame);
        self.height = self.checked_height(first, tallest.max(self.height) + 2)?;
        Ok(Some(infer))
    }

    #[inline(never)]
    fn read_conflict_elem(&mut self) -> Result<Node> {
        let first = self.peek().ok_or_else(|| self.syntax(None))?;
        let mut elem = Box::new(IndexElem::default());
        self.height = 0;
        if self.eat_kind(TokenKind::LParen) {
            self.enter(first)?;
            elem.expr = Some(self.parse_expr()?);
            self.require_kind(TokenKind::RParen)?;
            self.leave();
        } else if self.at_index_function() {
            elem.expr = Some(self.read_index_function()?);
        } else {
            elem.name = self.read_col_id()?;
        }
        let mut height = if elem.expr.is_some() {
            self.height + 1
        } else {
            0
        };
        if self.eat_keyword(PgToken::Collate) {
            elem.collation = self
                .parse_any_name()?
                .into_iter()
                .map(string_node)
                .collect();
            height = height.max(1);
        }
        if self.peek().is_some_and(|t| {
            is_col_id(&t.kind) && !is_keyword(t, PgToken::Asc) && !is_keyword(t, PgToken::Desc)
        }) {
            elem.opclass = self
                .parse_any_name()?
                .into_iter()
                .map(string_node)
                .collect();
            height = height.max(1);
            if self.eat_kind(TokenKind::LParen) {
                elem.opclassopts = self.read_opclass_options()?;
                height = height.max(self.height + 1);
                self.require_kind(TokenKind::RParen)?;
            }
        }
        elem.ordering = if self.eat_keyword(PgToken::Asc) {
            SortByDir::SortbyAsc
        } else if self.eat_keyword(PgToken::Desc) {
            SortByDir::SortbyDesc
        } else {
            SortByDir::SortbyDefault
        }
        .into();
        elem.nulls_ordering = if self.eat_keyword(PgToken::NullsLa) {
            if self.eat_keyword(PgToken::FirstP) {
                SortByNulls::SortbyNullsFirst
            } else {
                self.require_keyword(PgToken::LastP)?;
                SortByNulls::SortbyNullsLast
            }
        } else {
            SortByNulls::SortbyNullsDefault
        }
        .into();
        self.height = self.checked_height(first, height)?;
        Ok(wrap_index_elem(elem))
    }

    #[inline(never)]
    fn read_index_function(&mut self) -> Result<Box<Node>> {
        let c_expr_at = self.c_expr_at.replace(self.depth);
        let windowless = self.windowless.replace(self.pos);
        let result = self.parse_operand();
        self.c_expr_at = c_expr_at;
        self.windowless = windowless;
        result
    }

    #[inline(never)]
    fn read_opclass_options(&mut self) -> Result<Vec<Node>> {
        let start = self.peek().ok_or_else(|| self.syntax(None))?;
        let frame = self.enter_dml_frame(start, 16)?;
        let mut options = Vec::new();
        let mut tallest = 0;
        loop {
            let first = self.peek().ok_or_else(|| self.syntax(None))?;
            let mut name = self.read_option_label()?;
            let namespace = if self.eat_kind(TokenKind::Dot) {
                std::mem::replace(&mut name, self.read_option_label()?)
            } else {
                String::new()
            };
            let mut arg = None;
            if self
                .peek()
                .is_some_and(|t| t.kind == TokenKind::Operator && t.text(self.sql) == "=")
            {
                self.bump();
                arg = Some(self.read_opclass_option_value()?);
                tallest = tallest.max(self.height + 1);
            }
            push_def_elem(
                &mut options,
                namespace,
                name,
                arg,
                offset_i32(first.span.start)?,
            );
            if !self.eat_kind(TokenKind::Comma) {
                self.leave_dml_frame(frame);
                self.height = tallest;
                return Ok(options);
            }
        }
    }

    fn read_option_label(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_col_label(&t.kind) => self.take_name(t),
            other => Err(self.syntax(other)),
        }
    }

    #[inline(never)]
    fn read_opclass_option_value(&mut self) -> Result<Box<Node>> {
        self.height = 0;
        let first = self.peek().ok_or_else(|| self.syntax(None))?;
        let sign = match first.text(self.sql) {
            "+" | "-"
                if first.kind == TokenKind::Operator
                    && self.tokens.get(self.pos + 1).is_some_and(|t| {
                        matches!(t.kind, TokenKind::IntegerLiteral | TokenKind::FloatLiteral)
                    }) =>
            {
                self.bump();
                first.text(self.sql)
            }
            _ => "",
        };
        let value = self.peek().ok_or_else(|| self.syntax(None))?;
        match value.kind {
            TokenKind::IntegerLiteral
            | TokenKind::FloatLiteral
            | TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString
            | TokenKind::UnicodeStringLiteral => {
                let arg = self.parse_atom(Some(value))?;
                let Some(node::Node::AConst(constant)) = arg.node else {
                    return Err(self.syntax(Some(value)));
                };
                let node = match constant.val {
                    Some(a_const::Val::Ival(mut i)) => {
                        if sign == "-" {
                            i.ival = i
                                .ival
                                .checked_neg()
                                .ok_or_else(|| self.syntax(Some(value)))?;
                        }
                        node::Node::Integer(i)
                    }
                    Some(a_const::Val::Fval(mut f)) => {
                        if sign == "-" {
                            f.fval.insert(0, '-');
                        }
                        node::Node::Float(f)
                    }
                    Some(a_const::Val::Sval(s)) => node::Node::String(s),
                    _ => return Err(self.syntax(Some(value))),
                };
                Ok(Box::new(Node { node: Some(node) }))
            }
            _ if is_reserved_keyword(&value.kind) || is_keyword(value, PgToken::None) => {
                self.take_name(value).map(wrap_string)
            }
            _ if self.at_qual_op() => {
                let names = self.read_qual_op()?;
                self.height = 1;
                Ok(wrap_list(names))
            }
            TokenKind::Operator => {
                let (operator, _) =
                    binary_operator(self.sql, value).ok_or_else(|| self.syntax(Some(value)))?;
                self.bump();
                self.height = 1;
                Ok(wrap_list(vec![operator.to_owned()]))
            }
            _ => self.read_opclass_option_type(),
        }
    }

    #[inline(never)]
    fn read_opclass_option_type(&mut self) -> Result<Box<Node>> {
        let ty = if let Some(first) = self.pct_type_start() {
            let setof = self.eat_keyword(PgToken::Setof);
            let mut names = vec![string_node(self.take_name(first)?)];
            while self.eat_kind(TokenKind::Dot) {
                names.push(string_node(self.read_option_label()?));
            }
            self.bump(); // pct_type_start found '%'.
            self.require_keyword(PgToken::TypeP)?;
            Box::new(crate::protobuf::TypeName {
                names,
                setof,
                pct_type: true,
                typemod: -1,
                location: offset_i32(first.span.start)?,
                ..Default::default()
            })
        } else {
            let (mut ty, modifiers) = self.parse_type_name()?;
            if let Some(open) = self
                .peek()
                .filter(|t| modifiers && t.kind == TokenKind::LParen)
            {
                self.enter(open)?;
                self.bump();
                let mut tallest = 0;
                loop {
                    let value = self.parse_expr()?;
                    tallest = tallest.max(self.height + 1);
                    ty.typmods.push(*value);
                    if !self.eat_kind(TokenKind::Comma) {
                        break;
                    }
                }
                self.require_kind(TokenKind::RParen)?;
                self.leave();
                self.height = self.checked_height(open, tallest)?;
            }
            ty.array_bounds = self.parse_array_bounds()?;
            ty
        };
        self.height = self.height.max(usize::from(
            !ty.typmods.is_empty() || !ty.array_bounds.is_empty(),
        ));
        Ok(wrap_typename(ty))
    }

    /// The first name in func_type's qualified %TYPE form, if present.
    fn pct_type_start(&self) -> Option<&'a Token> {
        let setof = self.peek().is_some_and(|t| is_keyword(t, PgToken::Setof));
        let start = self.pos + usize::from(setof);
        let first = self
            .tokens
            .get(start)
            .filter(|t| is_type_function_name(&t.kind))?;
        let mut end = start + 1;
        while let (Some(dot), Some(label)) = (self.tokens.get(end), self.tokens.get(end + 1)) {
            if dot.kind != TokenKind::Dot || !is_col_label(&label.kind) {
                break;
            }
            end += 2;
        }
        (end > start + 1
            && self
                .tokens
                .get(end)
                .is_some_and(|t| t.kind == TokenKind::Operator && t.text(self.sql) == "%"))
        .then_some(first)
    }
}

#[inline(never)]
fn new_update(relation: RangeVar) -> Box<UpdateStmt> {
    Box::new(UpdateStmt {
        relation: Some(relation),
        ..Default::default()
    })
}

#[inline(never)]
fn push_target(targets: &mut Vec<Node>, target: ResTarget) {
    targets.push(wrap_target(target));
}

#[inline(never)]
fn push_multi_target(
    targets: &mut Vec<Node>,
    mut target: ResTarget,
    source: Box<Node>,
    colno: i32,
    ncolumns: i32,
) {
    target.val = Some(Box::new(Node {
        node: Some(node::Node::MultiAssignRef(Box::new(MultiAssignRef {
            source: Some(source),
            colno,
            ncolumns,
        }))),
    }));
    targets.push(wrap_target(target));
}

fn wrap_target(target: ResTarget) -> Node {
    Node {
        node: Some(node::Node::ResTarget(Box::new(target))),
    }
}

#[inline(never)]
fn wrap_insert_stmt(stmt: Box<InsertStmt>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::InsertStmt(stmt)),
    })
}

#[inline(never)]
fn wrap_update_stmt(stmt: Box<UpdateStmt>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::UpdateStmt(stmt)),
    })
}

#[inline(never)]
fn wrap_delete_stmt(stmt: Box<DeleteStmt>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::DeleteStmt(stmt)),
    })
}

#[inline(never)]
fn wrap_current_of(cursor_name: String) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::CurrentOfExpr(Box::new(CurrentOfExpr {
            cursor_name,
            ..Default::default()
        }))),
    })
}

#[inline(never)]
fn wrap_empty_param() -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::ParamRef(ParamRef::default())),
    })
}

#[inline(never)]
fn wrap_index_elem(elem: Box<IndexElem>) -> Node {
    Node {
        node: Some(node::Node::IndexElem(elem)),
    }
}

#[inline(never)]
fn push_def_elem(
    options: &mut Vec<Node>,
    defnamespace: String,
    defname: String,
    arg: Option<Box<Node>>,
    location: i32,
) {
    options.push(Node {
        node: Some(node::Node::DefElem(Box::new(DefElem {
            defnamespace,
            defname,
            arg,
            defaction: DefElemAction::DefelemUnspec.into(),
            location,
        }))),
    });
}

#[inline(never)]
fn wrap_string(name: String) -> Box<Node> {
    Box::new(string_node(name))
}

#[inline(never)]
fn wrap_list(names: Vec<String>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::List(crate::protobuf::List {
            items: names.into_iter().map(string_node).collect(),
        })),
    })
}

#[inline(never)]
#[allow(clippy::boxed_local)] // keep TypeName off the recursive caller's debug stack frame
fn wrap_typename(ty: Box<crate::protobuf::TypeName>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::TypeName(*ty)),
    })
}

#[cfg(test)]
mod tests {
    use crate::{parse, Error};

    const STACK: usize = 256 * 1024;
    const PROBE: &str = "PG_PARSER_M3B_STACK_PROBE";
    const SHAPES: &[(&str, usize)] = &[
        ("cte", 16),
        ("dml-cte", 16),
        ("dml-cte-rhs", 16),
        ("scalar", 16),
        ("insert", 16),
        ("update", 16),
        ("delete", 16),
        ("copy", 16),
        ("conflict-opclass", 4),
        ("conflict-paren", 6),
        ("conflict-func", 6),
        ("conflict-where", 6),
        ("conflict-update-multi", 6),
        ("conflict-update-single", 6),
        ("cte-cycle-typmod", 8),
    ];

    fn nested(shape: &str, levels: usize) -> String {
        let layers = |before: &str, inner: &str, after: &str| {
            format!("{}{inner}{}", before.repeat(levels), after.repeat(levels))
        };
        match shape {
            "cte" => layers("WITH a AS (", "SELECT 1", ") SELECT 1"),
            "dml-cte" => layers(
                "WITH a AS (",
                "DELETE FROM t RETURNING *",
                ") UPDATE t SET a = 1 RETURNING *",
            ),
            "dml-cte-rhs" => layers(
                "UPDATE t SET a = (WITH a AS (",
                "DELETE FROM t RETURNING *",
                ") SELECT 1)",
            ),
            "scalar" => format!("SELECT {}", layers("(SELECT ", "1", ")")),
            "insert" => format!("INSERT INTO t SELECT {}", layers("(SELECT ", "1", ")")),
            "update" => format!("UPDATE t SET a = {}", layers("(SELECT ", "1", ")")),
            "delete" => format!("DELETE FROM t WHERE {}", layers("(SELECT ", "1", ")")),
            "set-chain" => format!("SELECT 1{}", " UNION SELECT 1".repeat(levels)),
            "set-parens" => layers("(SELECT 0 UNION (SELECT ", "1", "))"),
            "over" => format!("SELECT {}", layers("f() OVER (PARTITION BY ", "1", ")")),
            "window" => format!(
                "SELECT {}",
                layers("(SELECT 1 WINDOW w AS (ORDER BY ", "1", "))")
            ),
            "limit" => format!("SELECT {}", layers("(SELECT 1 LIMIT ", "1", ")")),
            "merge-source" => format!(
                "SELECT {}",
                layers(
                    "(WITH m AS (MERGE INTO t USING (SELECT ",
                    "1",
                    ") s ON true WHEN MATCHED THEN DELETE RETURNING *) SELECT * FROM m)",
                ),
            ),
            "copy" => format!("UPDATE t SET (a,b) = x{}", "::int".repeat(levels)),
            "conflict-opclass" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (a op(k = numeric((",
                "SELECT 1",
                ")))) DO NOTHING) SELECT 1",
            ),
            "conflict-paren" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (((",
                "SELECT 1",
                "))) DO NOTHING) SELECT 1",
            ),
            "conflict-func" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (f((",
                "SELECT 1",
                "))) DO NOTHING) SELECT 1",
            ),
            "conflict-where" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (a) WHERE (",
                "SELECT 1",
                ") DO NOTHING) SELECT 1",
            ),
            "conflict-update-multi" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET (a[(",
                "SELECT 1",
                ")], b) = (1, 2) RETURNING 1) SELECT 1",
            ),
            "conflict-update-single" => layers(
                "WITH q AS (INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET a[(",
                "SELECT 1",
                ")] = 1 RETURNING 1) SELECT 1",
            ),
            "cte-cycle-typmod" => layers(
                "WITH a(x) AS (SELECT 1) CYCLE x SET m TO numeric((",
                "SELECT 1",
                ")) 'Y' DEFAULT 'N' USING p SELECT * FROM a",
            ),
            _ => panic!("unknown shape {shape}"),
        }
    }

    #[test]
    fn m3b_stack_probe_child() {
        let Ok(case) = std::env::var(PROBE) else {
            return;
        };
        let fields: Vec<_> = case.split_whitespace().collect();
        let [shape, levels, bytes] = fields.as_slice() else {
            panic!("invalid probe {case}");
        };
        let sql = nested(shape, levels.parse().expect("levels"));
        let outcome = std::thread::Builder::new()
            .stack_size(bytes.parse().expect("stack bytes"))
            .spawn(move || match parse(&sql) {
                Ok(tree) => {
                    drop(tree);
                    "ok"
                }
                Err(Error::RecursionLimit { .. }) => "depth",
                Err(err) => panic!("{err:?}"),
            })
            .expect("spawn probe")
            .join()
            .expect("join probe");
        println!("OUTCOME {outcome}");
    }

    fn probe(shape: &str, levels: usize, bytes: usize) -> Option<String> {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::dml::tests::m3b_stack_probe_child",
                "--nocapture",
            ])
            .env(PROBE, format!("{shape} {levels} {bytes}"))
            .output()
            .expect("run probe");
        output.status.success().then(|| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
                .unwrap_or_else(|| {
                    panic!("{shape} at {levels} levels on {bytes} bytes: no child outcome")
                })
                .to_owned()
        })
    }

    fn deepest(shape: &str) -> usize {
        let mut low = 0;
        let mut high = 257;
        while high - low > 1 {
            let mid = (high + low) / 2;
            match probe(shape, mid, STACK).as_deref() {
                Some("ok") => low = mid,
                Some("depth") => high = mid,
                other => panic!("{shape} at {mid} levels on 256 KiB: {other:?}"),
            }
        }
        low
    }

    #[test]
    fn m3b_nested_statements_parse_and_drop_on_256_kib() {
        for &(shape, min_levels) in SHAPES {
            let levels = deepest(shape);
            assert!(
                levels >= min_levels,
                "{shape} parsed only {levels} levels (need >= {min_levels})"
            );
            assert_eq!(
                probe(shape, levels, STACK).as_deref(),
                Some("ok"),
                "{shape}"
            );
            assert_eq!(
                probe(shape, levels + 1, STACK).as_deref(),
                Some("depth"),
                "{shape}"
            );
            assert_eq!(
                probe(shape, 10_000, STACK).as_deref(),
                Some("depth"),
                "{shape}"
            );
        }
    }

    #[test]
    fn m3cd_queries_parse_and_drop_on_256_kib_stack() {
        for shape in [
            "set-chain",
            "set-parens",
            "over",
            "window",
            "limit",
            "merge-source",
        ] {
            let levels = deepest(shape);
            assert!(levels >= 6, "{shape} parsed only {levels} levels");
            assert_eq!(
                probe(shape, levels, STACK).as_deref(),
                Some("ok"),
                "{shape}"
            );
            assert_eq!(
                probe(shape, levels + 1, STACK).as_deref(),
                Some("depth"),
                "{shape}"
            );
            assert_eq!(
                probe(shape, 10_000, STACK).as_deref(),
                Some("depth"),
                "{shape}"
            );
        }
    }

    #[test]
    #[ignore = "measure debug stack with one subprocess per probe"]
    fn m3b_stack_measurements() {
        for &(shape, _) in SHAPES {
            let levels = deepest(shape);
            let mut low = 0;
            let mut high = STACK / 4096;
            while high - low > 1 {
                let mid = (high + low) / 2;
                if probe(shape, levels, mid * 4096).as_deref() == Some("ok") {
                    high = mid;
                } else {
                    low = mid;
                }
            }
            println!("{shape}: {levels} levels, {} KiB requested stack", high * 4);
        }
    }

    #[test]
    fn m3b_with_parenthesized_queries_fail_closed_on_256_kib() {
        let sql = format!(
            "{}SELECT 1{}",
            "WITH a AS (SELECT 1) (".repeat(10_000),
            ")".repeat(10_000),
        );
        let result = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || parse(&sql))
            .expect("spawn parenthesized WITH test")
            .join()
            .expect("join parenthesized WITH test");
        assert!(matches!(result, Err(Error::RecursionLimit { .. })));
    }

    #[test]
    fn m3b_multi_assign_expansion_is_bounded() {
        let sql = format!(
            "{}SELECT 1{}",
            "UPDATE t SET (a, b, c) = (WITH q AS (".repeat(12),
            ") SELECT 1)".repeat(12),
        );
        assert!(matches!(
            parse(&sql),
            Err(Error::Unsupported { feature, .. }) if feature.starts_with("multi-column assignment expansion")
        ));
    }

    #[test]
    fn m3b_ten_thousand_ctes_are_flat() {
        let sql = format!(
            "WITH {}z AS (SELECT 1) SELECT 1",
            "a AS (SELECT 1), ".repeat(9_999)
        );
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                let tree = parse(&sql).expect("flat CTE list");
                let statement = tree
                    .protobuf
                    .stmts
                    .first()
                    .and_then(|raw| raw.stmt.as_deref());
                let Some(super::node::Node::SelectStmt(select)) =
                    statement.and_then(|n| n.node.as_ref())
                else {
                    panic!("expected SELECT");
                };
                assert_eq!(
                    select.with_clause.as_ref().expect("WITH").ctes.len(),
                    10_000
                );
            })
            .expect("spawn flat CTE test")
            .join()
            .expect("join flat CTE test");
    }
}
