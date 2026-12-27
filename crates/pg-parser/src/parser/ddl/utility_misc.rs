//! The small utility statements (M4a-1): `LISTEN`, `UNLISTEN`, `NOTIFY`
//! (gram.y 10937 to 10975), `LOAD` (gram.y 11260), `CHECKPOINT` (gram.y
//! 2017), `DO` (gram.y 9037), `CALL` (gram.y 1159), `DEALLOCATE` (gram.y
//! 12086), `CLOSE` (gram.y 3299), `FETCH` and `MOVE` (gram.y 7362), and
//! `EXPLAIN`, `PREPARE` and `EXECUTE` (gram.y 11941 to 12076).
//!
//! The trees are the oracle's (`dump-ast`).

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::cte::is_with;
use crate::parser::ddl::common::{
    def_elem_node, keyword_id, make_def_elem, node_of, string_node, type_name_node,
};
use crate::parser::expr::{class, Class};
use crate::parser::indirection::is_star;
use crate::parser::names::is_col_id;
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, CallStmt, CheckPointStmt, ClosePortalStmt, CoercionForm, DeallocateStmt, DoStmt,
    ExecuteStmt, ExplainStmt, FetchDirection, FetchStmt, ListenStmt, LoadStmt, Node, NotifyStmt,
    PrepareStmt, Token as PgToken, UnlistenStmt,
};

/// `FETCH_ALL` (`LONG_MAX`, PostgreSQL's `parsenodes.h`): `howMany` of
/// `FETCH ALL`.
const FETCH_ALL: i64 = i64::MAX;

/// The `howMany` of a `fetch_args` direction keyword.
#[derive(Clone, Copy)]
enum Count {
    /// No count follows: this one (`NEXT` 1, `LAST` -1, `ALL`).
    Fixed(i64),
    /// A `SignedIconst` must follow (`ABSOLUTE`, `RELATIVE`).
    Signed,
    /// A `SignedIconst`, `ALL`, or nothing for 1 (`FORWARD`, `BACKWARD`).
    Optional,
}

impl<'a> Parser<'a> {
    #[inline(never)]
    pub(super) fn parse_explain_stmt(&mut self) -> Result<Node> {
        self.expect_kw(PgToken::Explain)?;
        let options = self.read_explain_options()?;
        let query = self.read_explainable()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::ExplainStmt(Box::new(ExplainStmt {
            query: Some(query),
            options,
        }))))
    }

    fn read_explain_options(&mut self) -> Result<Vec<Node>> {
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen)
            && !self.explain_starts_parenthesized_select()
        {
            return self.parse_paren_utility_options();
        }
        let mut options = Vec::new();
        if matches!(
            keyword_id(self.peek()),
            Some(PgToken::Analyze | PgToken::Analyse)
        ) {
            let location = self.cursor_location()?;
            self.bump();
            options.push(def_elem_node(make_def_elem(
                "analyze".into(),
                None,
                location,
            )));
        }
        if self.at_keyword(PgToken::Verbose) {
            let location = self.expect_kw(PgToken::Verbose)?;
            options.push(def_elem_node(make_def_elem(
                "verbose".into(),
                None,
                location,
            )));
        }
        Ok(options)
    }

    /// SELECT, TABLE and WITH cannot name an option. VALUES can, so
    /// distinguish its query form by the opening parenthesis of its row.
    fn explain_starts_parenthesized_select(&self) -> bool {
        let next = self.peek_nth(1);
        next.is_some_and(|t| t.kind == TokenKind::LParen || is_with(t))
            || matches!(keyword_id(next), Some(PgToken::Select | PgToken::Table))
            || (keyword_id(next) == Some(PgToken::Values)
                && self
                    .peek_nth(2)
                    .is_some_and(|t| t.kind == TokenKind::LParen))
    }

    #[inline(never)]
    fn read_explainable(&mut self) -> Result<Box<Node>> {
        match keyword_id(self.peek()) {
            Some(PgToken::Create) => self.read_explain_create(),
            Some(PgToken::Refresh) => self.parse_refresh_mat_view().map(Box::new),
            Some(PgToken::Execute) => self.read_execute(),
            Some(PgToken::Declare) => self.parse_declare_cursor_inner().map(Box::new),
            _ => self.read_prepared_query(),
        }
    }

    #[inline(never)]
    pub(super) fn parse_prepare_stmt(&mut self) -> Result<Node> {
        self.expect_kw(PgToken::Prepare)?;
        let name = self.parse_col_id()?;
        let argtypes = self.read_prepare_types()?;
        self.expect_kw(PgToken::As)?;
        let query = self.read_prepared_query()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::PrepareStmt(Box::new(PrepareStmt {
            name,
            argtypes,
            query: Some(query),
        }))))
    }

    #[inline(never)]
    fn read_prepare_types(&mut self) -> Result<Vec<Node>> {
        let mut types = Vec::new();
        if self.eat_kind(TokenKind::LParen) {
            loop {
                types.push(type_name_node(self.parse_typename()?));
                if !self.eat_kind(TokenKind::Comma) {
                    break;
                }
            }
            self.expect_token(TokenKind::RParen)?;
        }
        Ok(types)
    }

    /// PreparableStmt also forms the query and DML branches of ExplainableStmt.
    #[inline(never)]
    fn read_prepared_query(&mut self) -> Result<Box<Node>> {
        match self.peek().filter(|t| is_with(t)) {
            Some(with) => self.parse_with_stmt(with),
            None => self.read_preparable(),
        }
    }

    #[inline(never)]
    pub(super) fn parse_execute_stmt(&mut self) -> Result<Node> {
        let stmt = self.read_execute()?;
        self.finish_stmt()?;
        Ok(*stmt)
    }

    /// The EXECUTE form shared by standalone SQL, EXPLAIN and CTAS.
    #[inline(never)]
    pub(in crate::parser::ddl) fn read_execute(&mut self) -> Result<Box<Node>> {
        self.expect_kw(PgToken::Execute)?;
        let name = self.parse_col_id()?;
        let params = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.parse_paren_expr_list()?
        } else {
            Vec::new()
        };
        Ok(Box::new(node_of(node::Node::ExecuteStmt(ExecuteStmt {
            name,
            params,
        }))))
    }

    /// One of this file's statements at the cursor (its first keyword),
    /// built whole.
    pub(in crate::parser) fn parse_misc_utility_stmt(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let id = keyword_id(Some(first));
        self.bump();
        let stmt = match id {
            Some(PgToken::Listen) => node::Node::ListenStmt(ListenStmt {
                conditionname: self.parse_col_id()?,
            }),
            Some(PgToken::Unlisten) => {
                // `UNLISTEN '*'`: no condition name (the oracle prints "").
                let conditionname = if self.peek().is_some_and(|t| is_star(self.sql, t)) {
                    self.bump();
                    String::new()
                } else {
                    self.parse_col_id()?
                };
                node::Node::UnlistenStmt(UnlistenStmt { conditionname })
            }
            Some(PgToken::Notify) => {
                let conditionname = self.parse_col_id()?;
                // `notify_payload: ',' Sconst | EMPTY`.
                let payload = if self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                    self.bump();
                    self.parse_sconst()?.0
                } else {
                    String::new()
                };
                node::Node::NotifyStmt(NotifyStmt {
                    conditionname,
                    payload,
                })
            }
            Some(PgToken::Load) => node::Node::LoadStmt(LoadStmt {
                filename: self.parse_sconst()?.0,
            }),
            Some(PgToken::Checkpoint) => node::Node::CheckPointStmt(CheckPointStmt {}),
            Some(PgToken::Do) => node::Node::DoStmt(DoStmt {
                args: self.parse_dostmt_opt_list()?,
            }),
            Some(PgToken::Call) => node::Node::CallStmt(Box::new(self.parse_call_rest()?)),
            Some(PgToken::Deallocate) => node::Node::DeallocateStmt(self.parse_deallocate_rest()?),
            Some(PgToken::Close) => {
                let portalname = if self.eat_keyword(PgToken::All) {
                    String::new()
                } else {
                    self.parse_col_id()?
                };
                node::Node::ClosePortalStmt(ClosePortalStmt { portalname })
            }
            Some(PgToken::Fetch) => node::Node::FetchStmt(self.parse_fetch_args(false)?),
            Some(PgToken::Move) => node::Node::FetchStmt(self.parse_fetch_args(true)?),
            _ => return Err(self.unsupported(first, "utility statement")),
        };
        self.finish_stmt()?;
        Ok(Node { node: Some(stmt) })
    }

    /// `dostmt_opt_list` (gram.y 9046): one or more `dostmt_opt_item`s, in
    /// any order and number: a `Sconst` (`DefElem` `as`, the code as a
    /// `String`, at the string) or `LANGUAGE NonReservedWord_or_Sconst`
    /// (`language`, at `LANGUAGE`). The oracle accepts `DO 'a' 'b'` and
    /// `DO LANGUAGE plpgsql` (the checks are the executor's).
    fn parse_dostmt_opt_list(&mut self) -> Result<Vec<Node>> {
        let mut args = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            if class(token) == Class::String {
                let (code, _) = self.parse_sconst()?;
                args.push(def_elem_node(make_def_elem(
                    "as".into(),
                    Some(string_node(code)),
                    location,
                )));
            } else if keyword_id(Some(token)) == Some(PgToken::Language) {
                self.bump();
                let language = self.parse_non_reserved_word_or_sconst()?;
                args.push(def_elem_node(make_def_elem(
                    "language".into(),
                    Some(string_node(language)),
                    location,
                )));
            } else {
                break;
            }
        }
        if args.is_empty() {
            return Err(self.syntax(self.peek()));
        }
        Ok(args)
    }

    /// `CALL func_application` (gram.y 1159) after `CALL`: a `CallStmt`
    /// whose `funccall` is the `FuncCall`.
    ///
    /// `func_application` is `func_name '(' ... ')'`, with `func_name` a
    /// `type_function_name` or a `ColId` with `.attr_name`s
    /// ([`Parser::func_name_end`]); anything else there is a syntax error
    /// at the token after the name (the oracle: `CALL int(1)` at `(`,
    /// `CALL f` at the end). The call is read by [`Parser::parse_expr`],
    /// which builds the same `FuncCall` for a `func_application` in an
    /// expression. What `func_expr` adds to a call (`FILTER`, `OVER`,
    /// `WITHIN GROUP`) and anything an expression adds after it (`::`, an
    /// operator, `[`, `.`, `AND`) is no `func_application`: the oracle's
    /// syntax error at the first token after the call's `)`.
    ///
    /// `OPERATOR '('` starts a `qual_Op` in an expression, but after `CALL`
    /// it is the function `operator` (the oracle): Unsupported.
    fn parse_call_rest(&mut self) -> Result<CallStmt> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        if keyword_id(Some(first)) == Some(PgToken::Operator)
            && self
                .peek_nth(1)
                .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            return Err(self.unsupported(first, "CALL of a function named operator"));
        }
        // A ColId that is no `type_function_name` (a col_name keyword:
        // `int`, `substring`, `coalesce`) is a `func_name` only with
        // `.attr_name`s, so with none the oracle rejects the token after
        // it (`CALL substring('a', 1)` at `(`), though an expression would
        // read it as a call.
        let open = match self.func_name_end() {
            Some(end) => end,
            None if is_col_id(&first.kind) => return Err(self.syntax(self.peek_nth(1))),
            None => return Err(self.syntax(Some(first))),
        };
        match self.tokens.get(open) {
            Some(t) if t.kind == TokenKind::LParen => {}
            t => return Err(self.syntax(t)),
        }
        let call_end = self.matching_paren(open);
        // Nothing follows a `func_application` in a `CallStmt`, so a token
        // after the call's `)` is the oracle's syntax error (at it, or at
        // an earlier error inside the call): checked before the call is
        // read, so a clause the expression parser has not built (`OVER`)
        // cannot make it Unsupported.
        if let Some(t) = call_end
            .and_then(|end| self.tokens.get(end + 1))
            .filter(|t| t.kind != TokenKind::Semicolon)
        {
            return Err(self.syntax(Some(t)));
        }
        let expr = self.parse_expr()?;
        let after = self.peek();
        let funccall = match expr.node {
            Some(node::Node::FuncCall(call))
                if call.funcformat == i32::from(CoercionForm::CoerceExplicitCall)
                    && call.agg_filter.is_none()
                    && call.over.is_none()
                    && !call.agg_within_group
                    && call_end.is_some_and(|end| end + 1 == self.pos) =>
            {
                call
            }
            _ => {
                return Err(match call_end.and_then(|end| self.tokens.get(end + 1)) {
                    Some(t) if t.kind != TokenKind::Semicolon => self.syntax(Some(t)),
                    _ => self.unsupported(first, "CALL of an expression"),
                })
            }
        };
        // Nothing follows a `func_application` in a `CallStmt`, so any
        // token left after the call is the oracle's syntax error at it
        // (`CALL p() )`, `CALL p() ON x`).
        if !self.at_stmt_end() {
            return Err(self.syntax(after));
        }
        Ok(CallStmt {
            funccall: Some(funccall),
            funcexpr: None,
            outargs: Vec::new(),
        })
    }

    /// The token index of the `)` that closes the `(` at token `open`, by
    /// counting `(` and `)`; `None` if none does before a `;` or the end
    /// (no `;` is inside a call's parentheses).
    fn matching_paren(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (i, t) in self.tokens.iter().enumerate().skip(open) {
            match t.kind {
                TokenKind::Semicolon => return None,
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// `DeallocateStmt` (gram.y 12086) after `DEALLOCATE`: `[PREPARE]
    /// name` (`name` at its location) or `[PREPARE] ALL` (`isall`, location
    /// -1). `PREPARE` is an unreserved keyword: with nothing after it, it
    /// is the name (`DEALLOCATE PREPARE` deallocates `prepare`: the
    /// oracle).
    fn parse_deallocate_rest(&mut self) -> Result<DeallocateStmt> {
        if self.at_keyword(PgToken::Prepare)
            && self
                .peek_nth(1)
                .is_some_and(|t| is_col_id(&t.kind) || keyword_id(Some(t)) == Some(PgToken::All))
        {
            self.bump();
        }
        if self.eat_keyword(PgToken::All) {
            return Ok(DeallocateStmt {
                name: String::new(),
                isall: true,
                location: -1,
            });
        }
        let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
        Ok(DeallocateStmt {
            name: self.parse_col_id()?,
            isall: false,
            location,
        })
    }

    /// `fetch_args` (gram.y 7376) after `FETCH` or `MOVE` (`ismove`):
    /// - `cursor_name`, `from_in cursor_name`: forward 1;
    /// - `NEXT`, `PRIOR` (backward 1), `FIRST_P` (absolute 1), `LAST_P`
    ///   (absolute -1), each then `opt_from_in cursor_name`;
    /// - `ABSOLUTE_P` / `RELATIVE_P SignedIconst opt_from_in cursor_name`;
    /// - `SignedIconst`, `ALL` (`FETCH_ALL`), each forward;
    /// - `FORWARD` / `BACKWARD` `[SignedIconst | ALL] opt_from_in
    ///   cursor_name`.
    ///
    /// The direction keywords are unreserved, so names too: one with the
    /// end of the statement right after it is the cursor's name (the
    /// oracle: `FETCH next` fetches from `next`, `FETCH next next` from
    /// the second).
    fn parse_fetch_args(&mut self, ismove: bool) -> Result<FetchStmt> {
        let mut stmt = FetchStmt {
            direction: FetchDirection::FetchForward.into(),
            how_many: 1,
            portalname: String::new(),
            ismove,
        };
        let id = keyword_id(self.peek());
        let named_cursor = self
            .peek_nth(1)
            .is_none_or(|t| t.kind == TokenKind::Semicolon);
        let set = |stmt: &mut FetchStmt, direction: FetchDirection, how_many: i64| {
            stmt.direction = direction.into();
            stmt.how_many = how_many;
        };
        let direction = match id {
            Some(PgToken::From | PgToken::InP) => {
                self.bump();
                stmt.portalname = self.parse_col_id()?;
                return Ok(stmt);
            }
            _ if named_cursor && self.peek().is_some_and(|t| is_col_id(&t.kind)) => {
                stmt.portalname = self.parse_col_id()?;
                return Ok(stmt);
            }
            Some(PgToken::Next) => Some((FetchDirection::FetchForward, Count::Fixed(1))),
            Some(PgToken::Prior) => Some((FetchDirection::FetchBackward, Count::Fixed(1))),
            Some(PgToken::FirstP) => Some((FetchDirection::FetchAbsolute, Count::Fixed(1))),
            Some(PgToken::LastP) => Some((FetchDirection::FetchAbsolute, Count::Fixed(-1))),
            Some(PgToken::AbsoluteP) => Some((FetchDirection::FetchAbsolute, Count::Signed)),
            Some(PgToken::RelativeP) => Some((FetchDirection::FetchRelative, Count::Signed)),
            Some(PgToken::All) => Some((FetchDirection::FetchForward, Count::Fixed(FETCH_ALL))),
            Some(PgToken::Forward) => Some((FetchDirection::FetchForward, Count::Optional)),
            Some(PgToken::Backward) => Some((FetchDirection::FetchBackward, Count::Optional)),
            _ => None,
        };
        match direction {
            None if self.at_signed_iconst() => {
                let (count, _) = self.parse_signed_iconst()?;
                set(&mut stmt, FetchDirection::FetchForward, i64::from(count));
            }
            None => {
                stmt.portalname = self.parse_col_id()?;
                return Ok(stmt);
            }
            Some((direction, count)) => {
                self.bump();
                let count = match count {
                    Count::Fixed(count) => count,
                    Count::Signed => i64::from(self.parse_signed_iconst()?.0),
                    Count::Optional if self.at_signed_iconst() => {
                        i64::from(self.parse_signed_iconst()?.0)
                    }
                    Count::Optional if self.eat_keyword(PgToken::All) => FETCH_ALL,
                    Count::Optional => 1,
                };
                set(&mut stmt, direction, count);
            }
        }
        if !self.eat_keyword(PgToken::From) {
            self.eat_keyword(PgToken::InP);
        }
        stmt.portalname = self.parse_col_id()?;
        Ok(stmt)
    }

    /// Whether a `SignedIconst` starts at the cursor: an integer, or `+`
    /// or `-` and an integer.
    fn at_signed_iconst(&self) -> bool {
        let int = |t: Option<&crate::lexer::Token>| {
            t.is_some_and(|t| t.kind == TokenKind::IntegerLiteral)
        };
        let sign = self.peek().is_some_and(|t| {
            t.kind == TokenKind::Operator && matches!(t.text(self.sql), "+" | "-")
        });
        int(self.peek()) || (sign && int(self.peek_nth(1)))
    }
}
