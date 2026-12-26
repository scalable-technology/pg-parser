//! Function calls: gram.y's `func_application` (third_party/postgresql/gram.y
//! line 15485): `func_name '(' [func_arg_list] [opt_sort_clause] ')'`, with
//! named arguments (`func_arg_expr`, line 16542: `param_name => a_expr`,
//! `param_name := a_expr`), `VARIADIC`, `ALL`, `DISTINCT` and `'*'`; and
//! `func_expr` (line 15574): a call then `within_group_clause` (line 16189),
//! `filter_clause` (line 16194) and `over_clause` (line 16224).
//!
//! Lane: M2e-2 (calls and their arguments) and M2e-3 (the decorations, with
//! parser/sort.rs).
//!
//! **Built (M2e-2).** `func_name '(' ')'`, `func_name '(' func_arg_list ')'`
//! with positional `a_expr` arguments, `func_name '(' '*' ')'` and
//! `func_name '(' ALL func_arg_list ')'`: `makeFuncCall(name, args,
//! COERCE_EXPLICIT_CALL, @1)`, a `FuncCall` at the name's first token, with
//! `agg_star` for `*`. `ALL` changes nothing in the tree. The `func_name` is
//! `type_function_name` or `ColId indirection` ([`Parser::func_name_end`]):
//! `f`, `"F"`, `left`, `a.b.f`, `int.f`, `a.select`.
//!
//! **Built (M2e-3).** The decorations, each alone or together:
//!
//! - named arguments, `param_name => a_expr` and `param_name := a_expr`
//!   (`param_name` is a `type_function_name`): a `NamedArgExpr` (`name`,
//!   `arg`, `argnumber` -1, `location` the name's), before or after
//!   positional ones (gram.y takes `f(a => 1, 2)`; parse analysis rejects
//!   it, not the parser);
//! - `VARIADIC func_arg_expr` as the first or the last argument
//!   (`func_variadic`), never after `ALL` or `DISTINCT`, never followed by
//!   `,`;
//! - `DISTINCT func_arg_list` (`agg_distinct`);
//! - `ORDER BY sortby_list` after the arguments (`agg_order`, parser/sort.rs),
//!   with any of them but `*` and `()`;
//! - `WITHIN GROUP '(' ORDER BY sortby_list ')'` after the `)` (`agg_order`
//!   and `agg_within_group`), then `FILTER '(' WHERE a_expr ')'`
//!   (`agg_filter`), each at most once and in that order.
//!
//! The `func_expr` action's own errors, at the `WITHIN` (`@2`), after the
//! FILTER clause is read and before any token after it is checked: "cannot
//! use multiple ORDER BY clauses with WITHIN GROUP", "cannot use DISTINCT
//! with WITHIN GROUP", "cannot use VARIADIC with WITHIN GROUP", in that
//! order. `f(*)` takes WITHIN GROUP and FILTER (`count(*) WITHIN GROUP
//! (ORDER BY a)` is accepted).
//!
//! **Not built (Unsupported, never Ok).** `OVER` (M3), after the `)`, the
//! WITHIN GROUP or the FILTER clause, once the token after it can start the
//! window ([`Parser::over_error`]).
//!
//! **Where the arguments are read.** A `func_name '('` is read by the
//! typed-literal reader (parser/typename.rs), since gram.y's `AexprConst`
//! has `func_name '(' func_arg_list opt_sort_clause ')' Sconst` too: the
//! arguments are read once, each a whole `a_expr` ([`Parser::parse_expr`],
//! as every type modifier is), and the token after the `)` decides. A
//! string or `$n` there makes a typed literal; anything else makes a call,
//! which [`Parser::start_func_expr`] builds. `()`, `*`, `ALL`, `DISTINCT`
//! and `VARIADIC` are only a call's, so a string or `$n` after them is a
//! syntax error; a named argument or `ORDER BY` in a typed literal is the
//! `AexprConst` action's error once the string is read.
//!
//! **Depth and stack.** A call is one node higher than its tallest
//! argument, `SortBy` or FILTER expression ([`Parser::height`]); a
//! `NamedArgExpr` and a `SortBy` are each one node higher than their
//! expression. Past `max_depth` the call is RecursionLimit at its first
//! token. Its `(`, the WITHIN GROUP's `(` and the FILTER's `(` each open
//! one nesting level. Every expression of a call (an argument, a `sortby`,
//! the FILTER's) is one [`Parser::parse_expr`] from the typed-literal
//! reader's loop, so one level of any of them is that frame and one
//! `parse_expr`, as a plain argument's is; all the work between them is in
//! [`Parser::call_step`] and the steps of parser/sort.rs, never on the
//! recursion, and the clauses' state is on the heap ([`CallClauses`]).
//! Measured (debug, aarch64): the deepest nesting that parses and drops on
//! a 256 KiB thread with the depth bound lifted, bisected, one child process
//! a probe (`tests::probe_call_stack`). At M2e-2: 428 levels for
//! `f(f(...))`, `f(1, f(1, ...))` and `f(ALL f(ALL ...))` (about 612 bytes
//! a level), 394 for `f(f(...)::a)::a`, 421 for nested typed literals and
//! 369 for parentheses. At M2e-3: 424 for `f(f(...))` (618 B a level), 427
//! for nested FILTER (613 B), 394 for nested ORDER BY in the arguments, a
//! decorated `sortby` list, WITHIN GROUP and named arguments (665 B; each
//! level is two nodes there, so 128 levels reach `max_depth`). So each
//! opens one level (decision D-c: under 1000 B a level).

use super::names::is_col_id;
use super::sort::SortList;
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{node, CoercionForm, FuncCall, NamedArgExpr, Node, Token as PgToken};

use super::expr::ends_expression;

/// A `func_application` whose `)` was just read (parser/typename.rs reads
/// it): what [`Parser::start_func_expr`] builds the `FuncCall` from.
pub(super) struct Call {
    /// The `func_name`'s `String` nodes.
    pub(super) funcname: Vec<Node>,
    /// The arguments, in order (a named one a `NamedArgExpr`).
    pub(super) args: Vec<Node>,
    /// The height of the tallest argument.
    pub(super) args_height: usize,
    /// `func_name '(' '*' ')'`.
    pub(super) agg_star: bool,
    /// `func_name '(' DISTINCT func_arg_list ...`.
    pub(super) agg_distinct: bool,
    /// A `VARIADIC` argument.
    pub(super) func_variadic: bool,
    /// The token index of the name's first token.
    pub(super) first: usize,
}

/// Where [`Parser::call_step`] is in a call's decorations.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    /// In the arguments' `ORDER BY` (the `(` is open): each item is a
    /// `sortby`'s expression.
    #[default]
    ArgumentOrder,
    /// In `WITHIN GROUP (ORDER BY ...)`: each item is a `sortby`'s.
    WithinGroup,
    /// In `FILTER (WHERE ...)`: the item is the filter.
    Filter,
    /// After the `)` of the call or of a clause; `after` says which.
    Clauses,
}

/// Which part of a `func_expr` was read last.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum After {
    /// The call's `)`: WITHIN GROUP, FILTER or OVER may follow.
    #[default]
    Call,
    /// The WITHIN GROUP clause: FILTER or OVER may follow.
    WithinGroup,
    /// The FILTER clause: only OVER may follow.
    Filter,
}

/// The decorations of a call being read, on the heap
/// (parser/typename.rs keeps it beside the call's type-modifier state).
#[derive(Default)]
pub(super) struct CallClauses {
    stage: Stage,
    after: After,
    /// The `SortBy` nodes of the arguments' `ORDER BY` or of WITHIN GROUP.
    order: SortList,
    /// The byte offset of the arguments' `ORDER`, if any.
    order_at: Option<usize>,
    /// The byte offset of `WITHIN`, if any.
    within_at: Option<usize>,
    /// The FILTER clause's expression and its height.
    filter: Option<(Box<Node>, usize)>,
    /// The call, once its `)` is read.
    call: Option<Call>,
}

impl CallClauses {
    /// The byte offset of the arguments' `ORDER`, if they have one.
    pub(super) fn order_at(&self) -> Option<usize> {
        self.order_at
    }

    /// Whether the `(` of the call is still open (its `ORDER BY` is being
    /// read).
    pub(super) fn in_arguments(&self) -> bool {
        self.stage == Stage::ArgumentOrder
    }
}

impl Parser<'_> {
    /// `ORDER` at the cursor, after an argument of a call: the arguments'
    /// `opt_sort_clause`. Move past `ORDER BY` and make the state for its
    /// `sortby_list`.
    #[inline(never)]
    pub(super) fn open_argument_order(&mut self, order: &Token) -> Result<Box<CallClauses>> {
        let mut clauses = Box::<CallClauses>::default();
        clauses.order_at = Some(order.span.start);
        self.open_sort_clause(&mut clauses.order)?;
        Ok(clauses)
    }

    /// After a `sortby` expression of the arguments' `ORDER BY`: its
    /// decorations, then `true` when a `,` and another one follow, or
    /// `false` at the `)` (the caller reads it). Any other token is an
    /// error ([`Parser::after_sortby`]).
    #[inline(never)]
    pub(super) fn argument_order_step(&mut self, clauses: &mut CallClauses) -> Result<bool> {
        if self.sortby_step(&mut clauses.order)? {
            return Ok(true);
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => Ok(false),
            t => Err(self.after_sortby(&clauses.order, t)),
        }
    }

    /// Add `item`, an expression of a call's decorations that
    /// [`Parser::parse_expr`] just returned (so [`Parser::height`] is its
    /// height).
    #[inline(never)]
    pub(super) fn push_call_item(&self, clauses: &mut CallClauses, item: Box<Node>) -> Result<()> {
        match clauses.stage {
            Stage::ArgumentOrder | Stage::WithinGroup => {
                self.push_sortby(&mut clauses.order, item);
                Ok(())
            }
            Stage::Filter => {
                clauses.filter = Some((item, self.height));
                Ok(())
            }
            Stage::Clauses => Err(super::internal(
                self.sql.len(),
                "a call took an expression after its clauses",
            )),
        }
    }

    /// `param_name => a_expr` (or `:=`) whose name is token `name_at` and
    /// whose expression is `arg`: `makeNode(NamedArgExpr)` with `argnumber`
    /// -1 ("until determined") at the name. Never inlined: the `Node` it
    /// builds is 584 bytes.
    #[inline(never)]
    pub(super) fn named_arg(&self, name_at: usize, arg: Box<Node>) -> Result<Box<Node>> {
        let Some(name) = self.tokens.get(name_at) else {
            return Err(super::internal(
                self.sql.len(),
                "a named argument lost its name",
            ));
        };
        Ok(Box::new(Node {
            node: Some(node::Node::NamedArgExpr(Box::new(NamedArgExpr {
                xpr: None,
                arg: Some(arg),
                name: self.name_value(name)?,
                argnumber: -1,
                location: offset_i32(name.span.start)?,
            }))),
        }))
    }

    /// `call`, whose `)` was just read, with the decorations read so far
    /// (`clauses`, the arguments' `ORDER BY`): the whole `func_expr` and
    /// its height when nothing can follow, else `None`, and `clauses` holds
    /// the call for [`Parser::call_step`].
    #[inline(never)]
    pub(super) fn start_func_expr(
        &mut self,
        call: Call,
        clauses: &mut Option<Box<CallClauses>>,
    ) -> Result<Option<(Box<Node>, usize)>> {
        // A FROM function table's call takes no clause (parser/from.rs).
        let windowless = self.windowless == Some(call.first);
        let clause_next = !windowless
            && self.peek().is_some_and(|t| {
                is_keyword(t, PgToken::Within)
                    || is_keyword(t, PgToken::Filter)
                    || is_keyword(t, PgToken::Over)
            });
        if windowless && clauses.is_some() {
            return self.finish_windowless(call, clauses).map(Some);
        }
        if clauses.is_none() && !clause_next {
            let mut plain = CallClauses {
                call: Some(call),
                ..CallClauses::default()
            };
            return self.finish_func_expr(&mut plain).map(Some);
        }
        let state = clauses.get_or_insert_with(Box::default);
        state.call = Some(call);
        state.stage = Stage::Clauses;
        state.after = After::Call;
        Ok(None)
    }

    /// `call`, whose arguments had an `ORDER BY` (`clauses`), as a FROM
    /// function table's `func_application` (parser/from.rs): whole at its
    /// `)`.
    #[cold]
    #[inline(never)]
    fn finish_windowless(
        &mut self,
        call: Call,
        clauses: &mut Option<Box<CallClauses>>,
    ) -> Result<(Box<Node>, usize)> {
        let mut state = clauses.take().unwrap_or_default();
        state.call = Some(call);
        self.finish_func_expr(&mut state)
    }

    /// Read on through a call's clauses up to the next expression (`true`:
    /// the caller parses it and hands it to [`Parser::push_call_item`]), or
    /// to the end of the `func_expr` (`false`: the caller builds it with
    /// [`Parser::finish_func_expr`]).
    ///
    /// gram.y has `%expect 0`, and after the call's `)` each of `WITHIN`,
    /// `FILTER` and `OVER` is shifted into its clause, never read as a
    /// label (none is a `BareColLabel`: the oracle rejects `SELECT 1
    /// filter`), so the tokens after it are checked here: the oracle
    /// rejects `SELECT f(1) filter`, `f(1) FILTER (x)`, `f(1) within group
    /// x`, `f(1) WITHIN GROUP ()`, `f(1) WITHIN GROUP (ORDER a)` and
    /// `f(1) over left` at the token that cannot go on.
    #[inline(never)]
    pub(super) fn call_step(&mut self, clauses: &mut CallClauses) -> Result<bool> {
        loop {
            match clauses.stage {
                Stage::WithinGroup => {
                    if self.sortby_step(&mut clauses.order)? {
                        return Ok(true);
                    }
                    match self.peek() {
                        Some(t) if t.kind == TokenKind::RParen => {}
                        t => return Err(self.after_sortby(&clauses.order, t)),
                    }
                    self.bump();
                    self.leave();
                    clauses.stage = Stage::Clauses;
                    clauses.after = After::WithinGroup;
                }
                Stage::Filter => {
                    match self.peek() {
                        Some(t) if t.kind == TokenKind::RParen => {}
                        t => return Err(self.after_filter(t)),
                    }
                    self.bump();
                    self.leave();
                    clauses.stage = Stage::Clauses;
                    clauses.after = After::Filter;
                }
                Stage::ArgumentOrder => {
                    return Err(super::internal(
                        self.sql.len(),
                        "a call's clauses before its ')'",
                    ))
                }
                Stage::Clauses => {
                    let Some(token) = self.peek() else {
                        return Ok(false);
                    };
                    if clauses.after == After::Call && is_keyword(token, PgToken::Within) {
                        self.open_within_group(clauses, token)?;
                        return Ok(true);
                    }
                    if clauses.after != After::Filter && is_keyword(token, PgToken::Filter) {
                        self.open_filter(clauses)?;
                        return Ok(true);
                    }
                    if is_keyword(token, PgToken::Over) {
                        return Err(self.over_error(token));
                    }
                    return Ok(false);
                }
            }
        }
    }

    /// `WITHIN GROUP_P '(' ORDER BY` at the cursor (`within`): move past
    /// them into the `sortby_list`, the `(` one nesting level deeper; else a
    /// syntax error at the first token that cannot go on.
    fn open_within_group(&mut self, clauses: &mut CallClauses, within: &Token) -> Result<()> {
        self.bump();
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::GroupP) => self.bump(),
            t => return Err(self.syntax(t)),
        }
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(self.peek()));
        };
        self.enter(open)?;
        self.bump();
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Order) => {}
            t => return Err(self.syntax(t)),
        }
        self.open_sort_clause(&mut clauses.order)?;
        clauses.within_at = Some(within.span.start);
        clauses.stage = Stage::WithinGroup;
        Ok(())
    }

    /// `FILTER '(' WHERE` at the cursor: move past them to the filter's
    /// `a_expr`, the `(` one nesting level deeper; else a syntax error at
    /// the first token that cannot go on.
    fn open_filter(&mut self, clauses: &mut CallClauses) -> Result<()> {
        self.open_filter_clause()?;
        clauses.stage = Stage::Filter;
        Ok(())
    }

    /// [`Parser::open_filter`] without the call's state: `FILTER '('
    /// WHERE` at the cursor, the `(` one nesting level deeper (also the
    /// `filter_clause` of the SQL/JSON aggregates, parser/json.rs).
    pub(super) fn open_filter_clause(&mut self) -> Result<()> {
        self.bump();
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(self.peek()));
        };
        self.enter(open)?;
        self.bump();
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Where) => self.bump(),
            t => return Err(self.syntax(t)),
        }
        self.expect_expression_start()
    }

    /// The error for `token`, after the FILTER clause's expression, when it
    /// is no `)`: a syntax error at `,`, `;`, `]`, the end, or a token no
    /// expression is followed by (the oracle: `FILTER (WHERE a, b)`,
    /// `FILTER (WHERE a b)`); anything else may go on with an expression
    /// not built yet, so it is Unsupported.
    #[cold]
    #[inline(never)]
    pub(super) fn after_filter(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Comma | TokenKind::Semicolon | TokenKind::RBracket
                ) || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in a FILTER clause"),
            None => self.syntax(None),
        }
    }

    /// `OVER` at `token`, the cursor, after a call or its clauses: the
    /// `over_clause` (M3), Unsupported once the token after it can start
    /// it, `OVER window_specification` (`'('`) or `OVER ColId`; else a
    /// syntax error at that token (the oracle: `SELECT f(1) over`,
    /// `f(1) over FROM t`, `f(1) over left`).
    #[cold]
    #[inline(never)]
    pub(super) fn over_error(&self, token: &Token) -> Error {
        match self.tokens.get(self.pos + 1) {
            Some(t) if t.kind == TokenKind::LParen || is_col_id(&t.kind) => {
                self.unsupported(token, "call clause")
            }
            t => self.syntax(t),
        }
    }

    /// The whole `func_expr` of `clauses` and its height: the height bound,
    /// the `func_expr` action's errors, the check of the token after it,
    /// and the `FuncCall`.
    ///
    /// `func_expr` is a `c_expr` with no indirection, so `.`, `[` and `(`
    /// after it are syntax errors at them (the oracle: `SELECT f(1).a`,
    /// `SELECT f(1)[1]`, `SELECT f(1)(2)`, `f(1) FILTER (WHERE a).b`); in
    /// parentheses a call takes indirection (`(f(1)).a`). So are `WITHIN`
    /// and `FILTER` where no clause of theirs may be (`f(1) FILTER (WHERE
    /// a) FILTER`, `f(1) WITHIN GROUP (ORDER BY a) within`): no rule but
    /// theirs takes them. Bison reduces `func_expr` (and runs its action)
    /// before it reads on, so the action's errors come first (the oracle:
    /// `SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b)(1)` is "cannot use
    /// DISTINCT with WITHIN GROUP").
    #[inline(never)]
    pub(super) fn finish_func_expr(
        &mut self,
        clauses: &mut CallClauses,
    ) -> Result<(Box<Node>, usize)> {
        let Some(call) = clauses.call.take() else {
            return Err(super::internal(self.sql.len(), "a call lost its name"));
        };
        let Some(first) = self.tokens.get(call.first) else {
            return Err(super::internal(self.sql.len(), "a call lost its name"));
        };
        let filter_height = clauses.filter.as_ref().map_or(0, |(_, h)| *h);
        let height = call
            .args_height
            .max(clauses.order.height)
            .max(filter_height)
            + 1;
        if height > self.max_depth {
            return Err(self.recursion_limit(first));
        }
        if let Some(offset) = clauses.within_at {
            let message = if clauses.order_at.is_some() {
                Some("cannot use multiple ORDER BY clauses with WITHIN GROUP")
            } else if call.agg_distinct {
                Some("cannot use DISTINCT with WITHIN GROUP")
            } else if call.func_variadic {
                Some("cannot use VARIADIC with WITHIN GROUP")
            } else {
                None
            };
            if let Some(message) = message {
                return Err(Error::Syntax {
                    message: message.into(),
                    offset,
                });
            }
        }
        // In a FROM function table, WITHIN and FILTER are aliases.
        let windowless = self.windowless == Some(call.first);
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) || (!windowless
                && (is_keyword(next, PgToken::Within) || is_keyword(next, PgToken::Filter)))
            {
                return Err(self.syntax(Some(next)));
            }
        }
        let location = offset_i32(first.span.start)?;
        Ok((func_call(call, clauses, location), height))
    }
}

/// `makeFuncCall(funcname, args, COERCE_EXPLICIT_CALL, location)` with the
/// decorations of `clauses`. Never inlined: the `Node` it builds is 584
/// bytes, and this frame must not sit on the recursion.
#[inline(never)]
fn func_call(call: Call, clauses: &mut CallClauses, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::FuncCall(Box::new(FuncCall {
            funcname: call.funcname,
            args: call.args,
            agg_order: std::mem::take(&mut clauses.order.items),
            agg_filter: clauses.filter.take().map(|(filter, _)| filter),
            agg_within_group: clauses.within_at.is_some(),
            agg_star: call.agg_star,
            agg_distinct: call.agg_distinct,
            func_variadic: call.func_variadic,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            location,
            ..FuncCall::default()
        }))),
    })
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::typename::tests::outcome_in_child;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, CoercionForm, ColumnRef, Float, FuncCall, Integer,
        NamedArgExpr, Node, ResTarget, SelectStmt, SortBy, SortByDir, SortByNulls,
        String as PgString,
    };

    /// The value of the one target of the one `SELECT` in `sql`.
    fn target_value(sql: &str) -> Result<Node, Error> {
        let tree = parse(sql)?.protobuf;
        let [raw] = tree.stmts.as_slice() else {
            panic!("{sql:?}: one statement");
        };
        let Some(node::Node::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref())
        else {
            panic!("{sql:?}: a SelectStmt");
        };
        let SelectStmt { target_list, .. } = select.as_ref();
        let [Node {
            node: Some(node::Node::ResTarget(target)),
        }] = target_list.as_slice()
        else {
            panic!("{sql:?}: one target");
        };
        let ResTarget { val, .. } = target.as_ref();
        Ok(*val.clone().expect("a target value"))
    }

    fn string(sval: &str) -> Node {
        Node {
            node: Some(node::Node::String(PgString { sval: sval.into() })),
        }
    }

    fn int(ival: i32, location: i32) -> Node {
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Ival(Integer { ival })),
            })),
        }
    }

    fn column(name: &str, location: i32) -> Node {
        Node {
            node: Some(node::Node::ColumnRef(ColumnRef {
                fields: vec![string(name)],
                location,
            })),
        }
    }

    /// `makeFuncCall(names, args, COERCE_EXPLICIT_CALL, location)`, with
    /// `agg_star` for `func_name '(' '*' ')'`.
    fn call(names: &[&str], args: Vec<Node>, agg_star: bool, location: i32) -> Node {
        Node {
            node: Some(node::Node::FuncCall(Box::new(FuncCall {
                funcname: names.iter().map(|n| string(n)).collect(),
                args,
                agg_star,
                funcformat: CoercionForm::CoerceExplicitCall.into(),
                location,
                ..FuncCall::default()
            }))),
        }
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every call in corpus/sql/m2e/function_calls.sql and
    /// the func lane of tests/special_forms.rs.
    #[test]
    fn call_trees_match_the_oracle_dump() {
        let plus = Node {
            node: Some(node::Node::AExpr(Box::new(AExpr {
                kind: AExprKind::AexprOp.into(),
                name: vec![string("+")],
                lexpr: Some(Box::new(column("b", 12))),
                rexpr: Some(Box::new(int(1, 16))),
                location: 14,
            }))),
        };
        for (sql, tree) in [
            ("SELECT f()", call(&["f"], vec![], false, 7)),
            ("SELECT f(1)", call(&["f"], vec![int(1, 9)], false, 7)),
            (
                "SELECT f(a, b + 1)",
                call(&["f"], vec![column("a", 9), plus], false, 7),
            ),
            (
                "SELECT a.b.f(1)",
                call(&["a", "b", "f"], vec![int(1, 13)], false, 7),
            ),
            (
                "SELECT left(a, 1)",
                call(&["left"], vec![column("a", 12), int(1, 15)], false, 7),
            ),
            ("SELECT \"F\"(1)", call(&["F"], vec![int(1, 11)], false, 7)),
            ("SELECT count(*)", call(&["count"], vec![], true, 7)),
            // `ALL` is only noise: makeFuncCall as without it.
            (
                "SELECT f(ALL a)",
                call(&["f"], vec![column("a", 13)], false, 7),
            ),
            (
                "SELECT f(ALL a, 1)",
                call(&["f"], vec![column("a", 13), int(1, 16)], false, 7),
            ),
            // A col_name keyword or a reserved one in a qualified name.
            (
                "SELECT int.f(1)",
                call(&["int", "f"], vec![int(1, 13)], false, 7),
            ),
            (
                "SELECT a.select(1)",
                call(&["a", "select"], vec![int(1, 16)], false, 7),
            ),
            // Calls as arguments.
            (
                "SELECT f(f(), count(*))",
                call(
                    &["f"],
                    vec![
                        call(&["f"], vec![], false, 9),
                        call(&["count"], vec![], true, 14),
                    ],
                    false,
                    7,
                ),
            ),
        ] {
            assert_eq!(target_value(sql), Ok(tree), "{sql}");
        }
    }

    /// A call is a `c_expr`: operators, casts, `COLLATE` and the IS tests
    /// take it as an operand, and a typed literal still wins when a string
    /// or `$n` follows the `)`.
    #[test]
    fn calls_are_operands() {
        for sql in [
            "SELECT f(1)::int",
            "SELECT f(*)::int[]",
            "SELECT 1 + f(1) * g()",
            "SELECT - f(1)",
            "SELECT f(1) IS NULL",
            "SELECT f(1) COLLATE c",
            "SELECT a BETWEEN f(1) AND g(2)",
            "SELECT f(a.*)",
            "SELECT f(DEFAULT)",
            "SELECT f(1) AS filter",
            "SELECT f(1) x",
            "SELECT (f(1)).a",
            "SELECT f(1) 'x'",
            "SELECT a.b(1) $1",
            "SELECT a(a(1)) 'x'",
            "SELECT 1::numeric(1 + 2)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""`.
    #[test]
    fn invalid_calls_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT f(*, 1)", ","),
            ("SELECT f(1,)", ")"),
            ("SELECT f(,1)", ","),
            ("SELECT count(* 1)", "1"),
            ("SELECT count(*", ""),
            ("SELECT f(1", ""),
            ("SELECT f(ALL)", ")"),
            ("SELECT f(ALL *)", "*"),
            // Only a call takes `()`, `*` and `ALL`: no string after them.
            ("SELECT a() 'x'", "'x'"),
            ("SELECT count(*) 'x'", "'x'"),
            ("SELECT f(ALL a) 'x'", "'x'"),
            ("SELECT f(ALL a => 1) 'x'", "'x'"),
            // func_expr takes no indirection.
            ("SELECT f(1).a", "."),
            ("SELECT f(1)[1]", "["),
            ("SELECT f(1)(2)", "("),
            ("SELECT count(*).a", "."),
            // FILTER, WITHIN and OVER after a call start their clause.
            ("SELECT f(1) filter", ""),
            ("SELECT f(1) filter FROM t", "FROM"),
            ("SELECT f(1) FILTER, 1", ","),
            ("SELECT f(1) filter (x)", "x"),
            ("SELECT count(*) filter", ""),
            ("SELECT f(1) within", ""),
            ("SELECT f(1) within, 1", ","),
            ("SELECT f(1) within group", ""),
            ("SELECT f(1) within group x", "x"),
            ("SELECT f(1) over", ""),
            ("SELECT f(1) over FROM t", "FROM"),
            ("SELECT f(1) over nulls first", "nulls"),
            ("SELECT f(1) over left", "left"),
            ("SELECT f(1) over select", "select"),
            // After a cast or a `)` they are no call's clause.
            ("SELECT f(1)::int over", "over"),
            ("SELECT (f(1)) over", "over"),
            ("SELECT a BETWEEN f(1) IS JSON AND c", "JSON"),
        ] {
            let offset = if at.is_empty() {
                sql.len()
            } else {
                sql.rfind(at).expect("the token is in the SQL")
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// `OVER` (M3) stays Unsupported, never Ok, after the call's `)`, after
    /// its WITHIN GROUP and after its FILTER, once the token after it can
    /// start the window; whatever decorations the arguments have.
    #[test]
    fn over_stays_unsupported() {
        for sql in [
            "SELECT f(1) OVER ()",
            "SELECT count(*) OVER w",
            "SELECT f(1) over int",
            "SELECT f(1) over over",
            "SELECT f(a => 1) OVER ()",
            "SELECT count(DISTINCT a ORDER BY b) OVER w",
            "SELECT f(VARIADIC a) OVER ()",
            "SELECT f(1) FILTER (WHERE a) OVER ()",
            "SELECT count(*) FILTER (WHERE a > 1) OVER w",
            "SELECT p(1) WITHIN GROUP (ORDER BY a) OVER ()",
            "SELECT p(1) WITHIN GROUP (ORDER BY a) FILTER (WHERE b) OVER w",
            "SELECT a BETWEEN f(b) FILTER (WHERE c) OVER () AND d",
        ] {
            let offset = sql
                .rfind("OVER")
                .or_else(|| sql.rfind("over"))
                .expect("OVER");
            let offset = if sql.ends_with("over over") {
                sql.find("over").expect("over")
            } else {
                offset
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    fn named(name: &str, arg: Node, location: i32) -> Node {
        Node {
            node: Some(node::Node::NamedArgExpr(Box::new(NamedArgExpr {
                xpr: None,
                arg: Some(Box::new(arg)),
                name: name.into(),
                argnumber: -1,
                location,
            }))),
        }
    }

    fn sort_by(expr: Node, dir: SortByDir, nulls: SortByNulls, op: &[&str], at: i32) -> Node {
        Node {
            node: Some(node::Node::SortBy(Box::new(SortBy {
                node: Some(Box::new(expr)),
                sortby_dir: dir.into(),
                sortby_nulls: nulls.into(),
                use_op: op.iter().map(|n| string(n)).collect(),
                location: at,
            }))),
        }
    }

    /// The call `call(...)` builds, with `edit` applied to its `FuncCall`.
    fn decorated(base: Node, edit: impl FnOnce(&mut FuncCall)) -> Node {
        let Node {
            node: Some(node::Node::FuncCall(mut func)),
        } = base
        else {
            panic!("a FuncCall");
        };
        edit(&mut func);
        Node {
            node: Some(node::Node::FuncCall(func)),
        }
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every case of corpus/sql/m2e/call_decorations.sql and
    /// the func lane of tests/special_forms.rs.
    #[test]
    fn decorated_call_trees_match_the_oracle_dump() {
        use SortByDir::{SortbyDefault, SortbyDesc, SortbyUsing};
        use SortByNulls::{SortbyNullsDefault, SortbyNullsFirst, SortbyNullsLast};
        let sconst = |sval: &str, location| Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Sval(PgString { sval: sval.into() })),
            })),
        };
        let fconst = |fval: &str, location| Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Fval(Float { fval: fval.into() })),
            })),
        };
        let greater = Node {
            node: Some(node::Node::AExpr(Box::new(AExpr {
                kind: AExprKind::AexprOp.into(),
                name: vec![string(">")],
                lexpr: Some(Box::new(column("a", 30))),
                rexpr: Some(Box::new(int(1, 34))),
                location: 32,
            }))),
        };
        for (sql, tree) in [
            (
                "SELECT f(x := 1)",
                call(&["f"], vec![named("x", int(1, 14), 9)], false, 7),
            ),
            (
                "SELECT f(a => 1, VARIADIC b)",
                decorated(
                    call(
                        &["f"],
                        vec![named("a", int(1, 14), 9), column("b", 26)],
                        false,
                        7,
                    ),
                    |f| f.func_variadic = true,
                ),
            ),
            // A positional argument after a named one: gram.y takes it
            // (parse analysis rejects it).
            (
                "SELECT f(a => 1, 2)",
                call(
                    &["f"],
                    vec![named("a", int(1, 14), 9), int(2, 17)],
                    false,
                    7,
                ),
            ),
            (
                "SELECT string_agg(DISTINCT a, ',' ORDER BY b DESC NULLS LAST)",
                decorated(
                    call(
                        &["string_agg"],
                        vec![column("a", 27), sconst(",", 30)],
                        false,
                        7,
                    ),
                    |f| {
                        f.agg_distinct = true;
                        f.agg_order = vec![sort_by(
                            column("b", 43),
                            SortbyDesc,
                            SortbyNullsLast,
                            &[],
                            -1,
                        )];
                    },
                ),
            ),
            (
                "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a)",
                decorated(
                    call(&["percentile_cont"], vec![fconst("0.5", 23)], false, 7),
                    |f| {
                        f.agg_within_group = true;
                        f.agg_order = vec![sort_by(
                            column("a", 51),
                            SortbyDefault,
                            SortbyNullsDefault,
                            &[],
                            -1,
                        )];
                    },
                ),
            ),
            (
                "SELECT count(*) FILTER (WHERE a > 1)",
                decorated(call(&["count"], vec![], true, 7), |f| {
                    f.agg_filter = Some(Box::new(greater));
                }),
            ),
            (
                "SELECT f(a ORDER BY a USING <)",
                decorated(call(&["f"], vec![column("a", 9)], false, 7), |f| {
                    f.agg_order = vec![sort_by(
                        column("a", 20),
                        SortbyUsing,
                        SortbyNullsDefault,
                        &["<"],
                        28,
                    )];
                }),
            ),
            (
                "SELECT f(a ORDER BY a USING OPERATOR(pg_catalog.<) NULLS FIRST, b)",
                decorated(call(&["f"], vec![column("a", 9)], false, 7), |f| {
                    f.agg_order = vec![
                        sort_by(
                            column("a", 20),
                            SortbyUsing,
                            SortbyNullsFirst,
                            &["pg_catalog", "<"],
                            28,
                        ),
                        sort_by(column("b", 64), SortbyDefault, SortbyNullsDefault, &[], -1),
                    ];
                }),
            ),
            // `!=` is named `<>`, as in an A_Expr.
            (
                "SELECT f(a ORDER BY a USING !=)",
                decorated(call(&["f"], vec![column("a", 9)], false, 7), |f| {
                    f.agg_order = vec![sort_by(
                        column("a", 20),
                        SortbyUsing,
                        SortbyNullsDefault,
                        &["<>"],
                        28,
                    )];
                }),
            ),
        ] {
            assert_eq!(target_value(sql), Ok(tree), "{sql}");
        }
    }

    /// A `U&` identifier is an IDENT, so a `param_name`; the `NamedArgExpr`
    /// takes its decoded value (its `UESCAPE`, the cut to 63 bytes), read
    /// when the argument is done and the cursor is past the name. The trees
    /// `dump-ast` prints (pg_query 6.1.1); the oracle side compares
    /// corpus/sql/m2e/unicode_names.sql and the func lane's
    /// `call-named-unicode` rows.
    #[test]
    fn unicode_param_names_match_the_oracle_dump() {
        let long = "a".repeat(70);
        let cut = "a".repeat(63);
        let long_sql = format!("SELECT f(U&\"{long}\" => 1)");
        for (sql, tree) in [
            (
                "SELECT f(U&\"q\" => a)",
                call(&["f"], vec![named("q", column("a", 18), 9)], false, 7),
            ),
            (
                "SELECT f(U&\"q\" := a)",
                call(&["f"], vec![named("q", column("a", 18), 9)], false, 7),
            ),
            (
                "SELECT f(b, U&\"a!0062\" UESCAPE '!' := a)",
                call(
                    &["f"],
                    vec![column("b", 9), named("ab", column("a", 38), 12)],
                    false,
                    7,
                ),
            ),
            (
                "SELECT substring(U&\"q\" => a)",
                call(
                    &["substring"],
                    vec![named("q", column("a", 26), 17)],
                    false,
                    7,
                ),
            ),
            (
                long_sql.as_str(),
                call(&["f"], vec![named(&cut, int(1, 87), 9)], false, 7),
            ),
        ] {
            assert_eq!(target_value(sql), Ok(tree), "{sql}");
        }
    }

    /// Each decoration alone and together, in the contexts a call is in.
    /// The oracle accepts each (corpus/sql/m2e/call_decorations.sql).
    #[test]
    fn decorated_calls_parse() {
        for sql in [
            "SELECT f(VARIADIC a)",
            "SELECT f(VARIADIC a => 1)",
            "SELECT f(a, VARIADIC b := 1)",
            "SELECT f(VARIADIC a ORDER BY b, c)",
            "SELECT f(DISTINCT a => 1, b)",
            "SELECT f(DISTINCT a ORDER BY a)",
            "SELECT f(ALL a ORDER BY a)",
            "SELECT f(left => 1, filter => 2, \"A\" := 3)",
            "SELECT f(a => DEFAULT, b => a.*)",
            "SELECT f(a ORDER BY a.*, DEFAULT, b COLLATE c, c::int DESC)",
            "SELECT f(a ORDER BY a NULLS FIRST, b ASC NULLS LAST)",
            "SELECT f(a ORDER BY a USING OPERATOR(a.b.<) NULLS LAST)",
            "SELECT f(a ORDER BY a USING <<)",
            "SELECT f() WITHIN GROUP (ORDER BY a)",
            "SELECT count(*) WITHIN GROUP (ORDER BY a)",
            "SELECT f(a) WITHIN GROUP (ORDER BY a USING <) FILTER (WHERE b)",
            "SELECT f(*) WITHIN GROUP (ORDER BY a) FILTER (WHERE b)",
            "SELECT f() FILTER (WHERE a)",
            "SELECT f(a, b ORDER BY c) FILTER (WHERE d)",
            "SELECT f(a) FILTER (WHERE x)::int",
            "SELECT f(a) FILTER (WHERE a) AS x, f(a) WITHIN GROUP (ORDER BY a) x",
            "SELECT a BETWEEN f(b) FILTER (WHERE c) AND d",
            "SELECT a BETWEEN p(b) WITHIN GROUP (ORDER BY c) AND d",
            "SELECT a BETWEEN f(b => 1) AND f(VARIADIC c)",
            "SELECT (f(a) FILTER (WHERE b)).c",
            "SELECT a.b(1, c => b 'x'), a(a(b => 1)) 'x'",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""`.
    #[test]
    fn invalid_decorations_are_syntax_errors() {
        for (sql, at) in [
            // Named arguments: a `type_function_name`, then `=>` or `:=`.
            ("SELECT f(order => 1)", "order"),
            ("SELECT f(int => 1)", "=>"),
            ("SELECT f(a.b => 1)", "=>"),
            ("SELECT f(a => )", ")"),
            ("SELECT f(a => b => 1)", "=>"),
            ("SELECT f(a := b := 1)", ":="),
            ("SELECT f(a => ALL)", "ALL"),
            ("SELECT f(a => VARIADIC b)", "VARIADIC"),
            ("SELECT f(a => DISTINCT b)", "DISTINCT"),
            // VARIADIC: first or last, never after ALL or DISTINCT.
            ("SELECT f(VARIADIC a, b)", ","),
            ("SELECT f(VARIADIC a, VARIADIC b)", ","),
            ("SELECT f(VARIADIC)", ")"),
            ("SELECT f(a, VARIADIC)", ")"),
            ("SELECT f(VARIADIC *)", "*"),
            ("SELECT f(VARIADIC VARIADIC a)", "VARIADIC"),
            ("SELECT f(VARIADIC ALL a)", "ALL"),
            ("SELECT f(ALL VARIADIC a)", "VARIADIC"),
            ("SELECT f(DISTINCT VARIADIC a)", "VARIADIC"),
            ("SELECT f(DISTINCT a, VARIADIC b)", "VARIADIC"),
            ("SELECT f(ALL a, VARIADIC b)", "VARIADIC"),
            ("SELECT f(a ORDER BY a, VARIADIC b)", "VARIADIC"),
            ("SELECT f(a ORDER BY VARIADIC b)", "VARIADIC"),
            ("SELECT f(a ORDER BY DISTINCT b)", "DISTINCT"),
            ("SELECT f(a ORDER BY ALL)", "ALL"),
            ("SELECT f(a) FILTER (WHERE VARIADIC b)", "VARIADIC"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY VARIADIC b)", "VARIADIC"),
            ("SELECT f(VARIADIC a b)", "b"),
            // DISTINCT and ALL: right after the `(`.
            ("SELECT f(DISTINCT)", ")"),
            ("SELECT f(DISTINCT *)", "*"),
            ("SELECT f(DISTINCT ALL a)", "ALL"),
            ("SELECT f(ALL DISTINCT a)", "DISTINCT"),
            ("SELECT f(DISTINCT DISTINCT a)", "DISTINCT"),
            ("SELECT f(ALL ALL a)", "ALL"),
            ("SELECT f(a, ALL b)", "ALL"),
            ("SELECT f(a, DISTINCT b)", "DISTINCT"),
            ("SELECT f(DISTINCT a, ALL b)", "ALL"),
            ("SELECT f(DISTINCT a b)", "b"),
            // ORDER BY in the arguments.
            ("SELECT f(ORDER BY a)", "ORDER"),
            ("SELECT f(a, ORDER BY b)", "ORDER"),
            ("SELECT f(ALL ORDER BY a)", "ORDER"),
            ("SELECT f(* ORDER BY a)", "ORDER"),
            ("SELECT f(a ORDER a)", "a"),
            ("SELECT f(a ORDER BY)", ")"),
            ("SELECT f(a ORDER BY a,)", ")"),
            ("SELECT f(a ORDER BY *)", "*"),
            ("SELECT f(a ORDER BY a b)", "b"),
            ("SELECT f(a ORDER BY a ASC DESC)", "DESC"),
            ("SELECT f(a ORDER BY a DESC b)", "b"),
            ("SELECT f(a ORDER BY a DESC USING <)", "USING"),
            ("SELECT f(a ORDER BY a NULLS)", "NULLS"),
            ("SELECT f(a ORDER BY a NULLS x)", "NULLS"),
            ("SELECT f(a ORDER BY a NULLS FIRST LAST)", "LAST"),
            ("SELECT f(a ORDER BY a NULLS LAST DESC)", "DESC"),
            ("SELECT f(a ORDER BY a NULLS FIRST b)", "b"),
            ("SELECT f(a ORDER BY a ORDER BY b)", "ORDER"),
            ("SELECT f(a ORDER BY a ORDER)", "ORDER"),
            ("SELECT f(a ORDER BY a => 1)", "=>"),
            ("SELECT f(a ORDER BY b := 1)", ":="),
            ("SELECT f(a ORDER BY a USING)", ")"),
            ("SELECT f(a ORDER BY a USING x)", "x"),
            ("SELECT f(a ORDER BY a USING ASC)", "ASC"),
            ("SELECT f(a ORDER BY a USING =>)", "=>"),
            ("SELECT f(a ORDER BY a USING ::)", "::"),
            ("SELECT f(a ORDER BY a USING < DESC)", "DESC"),
            ("SELECT f(a ORDER BY a USING < b)", "b"),
            ("SELECT f(a ORDER BY a USING ~ b)", "b"),
            ("SELECT f(a ORDER BY a USING operator)", ")"),
            ("SELECT f(a ORDER BY a USING OPERATOR(+ +))", "+"),
            (
                "SELECT f(a ORDER BY a USING OPERATOR(pg_catalog.<) DESC)",
                "DESC",
            ),
            // Only a call has DISTINCT, VARIADIC and ALL: no string after.
            ("SELECT a(VARIADIC b) 'x'", "'x'"),
            ("SELECT f(a, VARIADIC b) 'x'", "'x'"),
            ("SELECT f(VARIADIC a ORDER BY b) 'x'", "'x'"),
            ("SELECT a(DISTINCT b) 'x'", "'x'"),
            ("SELECT a(ALL b ORDER BY c) 'x'", "'x'"),
            // A cast's modifiers and a ConstTypename's take no ORDER BY.
            ("SELECT 1::t(a ORDER BY b)", "ORDER"),
            ("SELECT numeric(1 ORDER BY 2) '1'", "ORDER"),
            ("SELECT CAST(1 AS t(a ORDER BY b))", "ORDER"),
            // WITHIN GROUP.
            ("SELECT f(a) WITHIN GROUP ()", ")"),
            ("SELECT f(a) WITHIN GROUP (a)", "a"),
            ("SELECT f(a) WITHIN GROUP (ORDER a)", "a"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a,)", ")"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a", ""),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a b)", "b"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a DESC b)", "b"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a) filter", ""),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a) over", ""),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a) within", "within"),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a).x", "."),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a)[1]", "["),
            ("SELECT f(a) WITHIN GROUP (ORDER BY a)(1)", "("),
            ("SELECT f(a) WITHIN x", "x"),
            // FILTER.
            ("SELECT f(a) FILTER (WHERE)", ")"),
            ("SELECT f(a) FILTER (WHERE a b)", "b"),
            ("SELECT f(a) FILTER (WHERE a", ""),
            ("SELECT f(a) FILTER (WHERE a))", ")"),
            ("SELECT f(a) FILTER (WHERE a, b)", ","),
            ("SELECT f(a) FILTER ( WHERE a ;", ";"),
            ("SELECT f(a) FILTER (WHERE x) 'x'", "'x'"),
            ("SELECT f(a) FILTER (WHERE x) filter", "filter"),
            ("SELECT f(a) FILTER (WHERE x) within", "within"),
            (
                "SELECT f(a) FILTER (WHERE x) WITHIN GROUP (ORDER BY a)",
                "WITHIN",
            ),
            ("SELECT f(a) FILTER (WHERE a) FILTER (WHERE a)", "FILTER"),
            ("SELECT f(a) FILTER (WHERE a) OVER", ""),
            ("SELECT f(a) FILTER (WHERE x).y", "."),
            ("SELECT f(a) FILTER (WHERE x)[1]", "["),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b) FILTER (x)",
                "x",
            ),
            ("SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b) FILTER", ""),
            ("SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b) OVER", ""),
        ] {
            let offset = if at.is_empty() {
                sql.len()
            } else {
                sql.rfind(at).expect("the token is in the SQL")
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, message })
                    if *o == offset && message.starts_with("syntax error")),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// A reserved keyword is no `param_name`: the oracle rejects
    /// `SELECT f(select => 1)` at the `select`. `SELECT` at an expression
    /// start is Unsupported here (a subquery's start, parser/sublink.rs),
    /// so this one fails closed, never Ok.
    #[test]
    fn a_reserved_keyword_is_no_param_name() {
        assert!(matches!(
            parse("SELECT f(select => 1)"),
            Err(Error::Unsupported { offset: 9, .. })
        ));
        assert!(matches!(
            parse("SELECT f(order => 1)"),
            Err(Error::Syntax { offset: 9, .. })
        ));
    }

    /// The errors of gram.y's actions, each at the byte its
    /// `parser_errposition` names: `func_expr`'s at the `WITHIN` (`@2`),
    /// once the FILTER clause is read and before the token after the
    /// `func_expr` is checked (Bison reduces first); `AexprConst`'s at the
    /// first named argument, then at the `ORDER` (`@4`), once the string or
    /// `$n` is read.
    #[test]
    fn action_errors_match_the_oracle() {
        let multiple = "cannot use multiple ORDER BY clauses with WITHIN GROUP";
        let distinct = "cannot use DISTINCT with WITHIN GROUP";
        let variadic = "cannot use VARIADIC with WITHIN GROUP";
        let named = "type modifier cannot have parameter name";
        let order = "type modifier cannot have ORDER BY";
        for (sql, message, at) in [
            (
                "SELECT f(a ORDER BY a) WITHIN GROUP (ORDER BY b)",
                multiple,
                "WITHIN",
            ),
            (
                "SELECT f(VARIADIC a ORDER BY b) WITHIN GROUP (ORDER BY c)",
                multiple,
                "WITHIN",
            ),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b)",
                distinct,
                "WITHIN",
            ),
            (
                "SELECT f(VARIADIC a) WITHIN GROUP (ORDER BY b)",
                variadic,
                "WITHIN",
            ),
            (
                "SELECT f(a, VARIADIC b) WITHIN GROUP (ORDER BY c) FILTER (WHERE d)",
                variadic,
                "WITHIN",
            ),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b) 'x'",
                distinct,
                "WITHIN",
            ),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b) x y",
                distinct,
                "WITHIN",
            ),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b)(1)",
                distinct,
                "WITHIN",
            ),
            (
                "SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b).x",
                distinct,
                "WITHIN",
            ),
            ("SELECT a(1 ORDER BY b) 'x'", order, "ORDER"),
            ("SELECT f(a ORDER BY a) $1", order, "ORDER"),
            ("SELECT a(b => 1 ORDER BY c) 'x'", named, "b"),
        ] {
            let offset = sql.find(at).expect("the token is in the SQL");
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: message.into(),
                    offset
                }),
                "{sql}"
            );
        }
    }

    fn limit_at(offset: usize) -> String {
        format!("{:?}", Error::RecursionLimit { limit: 256, offset })
    }

    /// `max_depth` nested calls parse and drop on a 256 KiB debug thread
    /// in a child process; one more is RecursionLimit at its `(`, and 10^5
    /// fail the same way. A call is one node higher than its tallest
    /// argument, so with one more `(` level per call the height bound and
    /// the nesting bound meet.
    #[test]
    fn nested_calls_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        // `calls`: `f(f(...(1)))`; `call_args`: `f(1, f(1, ...(1)))`.
        for (shape, repeat) in [("calls", 2), ("call_args", 5)] {
            assert_eq!(outcome_in_child(&format!("{shape} {max} 0")), "Ok");
            // `SELECT ` is 7 bytes; the `(` of level 257 is the second
            // byte of the 257th repeat.
            for levels in [max + 1, 100_000] {
                assert_eq!(
                    outcome_in_child(&format!("{shape} {levels} 0")),
                    limit_at(7 + repeat * max + 1),
                    "{shape} x{levels}"
                );
            }
        }
        // 200 nested calls are 200 high: 56 `::a` after them parse, and the
        // 57th is RecursionLimit at its `::` (height 257).
        let chain_start = 7 + 2 * 200 + 1 + 200;
        assert_eq!(outcome_in_child("calls 200 56"), "Ok");
        assert_eq!(
            outcome_in_child("calls 200 100"),
            limit_at(chain_start + 3 * 56)
        );
    }

    /// The thread stack of the child: 256 KiB, as parser/mod.rs's.
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that tells [`call_stack_child`] which case to run:
    /// `<shape> <n> [<max_depth>]`.
    const STACK_CASE: &str = "PG_PARSER_CALL_STACK_CASE";

    /// The nesting shapes of the decorations, `n` levels deep
    /// ([`nested_call`]), and how many of them fit `max_depth` (256): one
    /// for each `(` level and each node of height a level adds.
    ///
    /// - `filter`: `f(1) FILTER (WHERE f(1) FILTER (WHERE ... 1))`, one
    ///   level (the FILTER's `(`) and one node a repeat: 256;
    /// - `order`: `f(1 ORDER BY f(1 ORDER BY ... 1))`, one level and two
    ///   nodes (`FuncCall`, `SortBy`) a repeat: 128;
    /// - `order_list`: `f(1 ORDER BY 1 DESC, f(... 1) NULLS LAST)`, the same
    ///   in the last of two decorated `sortby`s: 128;
    /// - `within`: `p() WITHIN GROUP (ORDER BY p() WITHIN GROUP (...))`,
    ///   one level and two nodes a repeat: 128;
    /// - `named`: `f(a => f(a => ... 1))`, one level and two nodes
    ///   (`FuncCall`, `NamedArgExpr`) a repeat: 128;
    /// - `calls`: `f(f(... 1))`, M2e-2's, one level and one node: 256.
    const SHAPES: [(&str, usize); 6] = [
        ("filter", 256),
        ("order", 128),
        ("order_list", 128),
        ("within", 128),
        ("named", 128),
        ("calls", 256),
    ];

    fn nested_call(shape: &str, n: usize) -> String {
        let (open, close) = match shape {
            "filter" => ("f(1) FILTER (WHERE ", ")"),
            "order" => ("f(1 ORDER BY ", ")"),
            "order_list" => ("f(1 ORDER BY 1 DESC, ", " NULLS LAST)"),
            "within" => ("p() WITHIN GROUP (ORDER BY ", ")"),
            "named" => ("f(a => ", ")"),
            "calls" => ("f(", ")"),
            // Long flat lists (no nesting): `n` sortbys, `n` named
            // arguments.
            "flat_order" => return format!("SELECT f(1 ORDER BY {}1)", "1 DESC, ".repeat(n)),
            "flat_named" => return format!("SELECT f({}1)", "a => 1, ".repeat(n)),
            _ => panic!("shape {shape:?}"),
        };
        format!("SELECT {}1{}", open.repeat(n), close.repeat(n))
    }

    /// The child side of [`call_outcome_in_child`]: with [`STACK_CASE`]
    /// set, parse that nesting on a [`SMALL_STACK`] thread (with the given
    /// `max_depth`, else the default), drop the tree there, and print the
    /// outcome. Without it (a normal test run) it does nothing.
    #[test]
    fn call_stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let mut words = case.split(' ');
        let shape = words.next().unwrap_or_default().to_owned();
        let n: usize = words.next().and_then(|w| w.parse().ok()).expect("n");
        let max_depth = words
            .next()
            .and_then(|w| w.parse().ok())
            .unwrap_or(ParserOptions::default().max_depth);
        let sql = nested_call(&shape, n);
        let outcome = std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(
                move || match parse_with_options(&sql, ParserOptions { max_depth }) {
                    Ok(tree) => {
                        drop(tree);
                        "Ok".to_owned()
                    }
                    Err(e) => format!("{e:?}"),
                },
            )
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked");
        println!("OUTCOME {outcome}");
    }

    /// Parse and drop `case` ([`call_stack_child`]) on a [`SMALL_STACK`]
    /// thread in a child process (this test binary), so a stack overflow,
    /// which aborts the process, is `None` and not the end of the test
    /// run. `Some("Ok")` or the error's `Debug` text.
    fn call_outcome_in_child(case: &str) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::func::tests::call_stack_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STACK_CASE, case)
            .output()
            .expect("run the child test");
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| line.split_once("OUTCOME ").map(|(_, o)| o.to_owned()))
    }

    /// Each decoration nested to the bound parses and drops on a 256 KiB
    /// debug thread in a child process; one more level, `max_depth` and
    /// `max_depth + 1` levels (past the bound for the two-node shapes) and
    /// 10^5 levels are RecursionLimit, never a stack overflow. FILTER at
    /// `max_depth` and one past it are exactly the nesting bound: the
    /// 257th FILTER's call is RecursionLimit at its `(`.
    #[test]
    fn deep_decorations_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for (shape, bound) in SHAPES {
            assert_eq!(
                call_outcome_in_child(&format!("{shape} {bound}")).as_deref(),
                Some("Ok"),
                "{shape} x{bound}: overflowed or rejected"
            );
            for over in [bound + 1, max, max + 1, 100_000] {
                if over <= bound {
                    continue;
                }
                let outcome = call_outcome_in_child(&format!("{shape} {over}"))
                    .unwrap_or_else(|| panic!("{shape} x{over}: the child overflowed its stack"));
                assert!(
                    outcome.starts_with("RecursionLimit { limit: 256,"),
                    "{shape} x{over}: {outcome}"
                );
            }
        }
        // The 257th `f(1) FILTER (WHERE ` opens its call's `(` at depth 257.
        let sql = nested_call("filter", max + 1);
        let offset = 7 + "f(1) FILTER (WHERE ".len() * max + 1;
        assert_eq!(sql.as_bytes()[offset], b'(');
        assert_eq!(
            call_outcome_in_child(&format!("filter {}", max + 1)).as_deref(),
            Some(limit_at(offset).as_str())
        );
        // Lists are loops: 10^5 sortbys or named arguments, no recursion.
        for shape in ["flat_order", "flat_named"] {
            assert_eq!(
                call_outcome_in_child(&format!("{shape} 100000")).as_deref(),
                Some("Ok"),
                "{shape}"
            );
        }
    }

    /// The bound in small: at `max_depth` 2 to 8, each shape parses at the
    /// most levels its nodes allow and is RecursionLimit one level past.
    #[test]
    fn decorations_count_every_node_in_the_height() {
        for max_depth in 2..=8 {
            let opts = ParserOptions { max_depth };
            for (shape, bound) in SHAPES {
                let n = if bound == 256 {
                    max_depth
                } else {
                    max_depth / 2
                };
                let ok = nested_call(shape, n);
                assert!(
                    parse_with_options(&ok, opts).is_ok(),
                    "{shape} x{n} at {max_depth}: {:?}",
                    parse_with_options(&ok, opts)
                );
                let over = nested_call(shape, n + 1);
                assert!(
                    matches!(
                        parse_with_options(&over, opts),
                        Err(Error::RecursionLimit { limit, .. }) if limit == max_depth
                    ),
                    "{shape} x{} at {max_depth}: {:?}",
                    n + 1,
                    parse_with_options(&over, opts)
                );
            }
        }
    }

    /// Not a check: with `PG_PARSER_CALL_STACK_PROBE` set, print for each
    /// shape the deepest nesting that parses and drops on a [`SMALL_STACK`]
    /// thread with `max_depth` lifted, bisected, one child process per
    /// probe. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_call_stack() {
        if std::env::var("PG_PARSER_CALL_STACK_PROBE").is_err() {
            return;
        }
        for (shape, _) in SHAPES {
            let (mut ok, mut bad) = (1usize, 4096usize);
            while bad - ok > 1 {
                let mid = (ok + bad) / 2;
                match call_outcome_in_child(&format!("{shape} {mid} 100000")).as_deref() {
                    Some("Ok") => ok = mid,
                    _ => bad = mid,
                }
            }
            println!(
                "PROBE {shape}: {ok} levels parse and drop on {} KiB, {} B a level",
                SMALL_STACK / 1024,
                SMALL_STACK / ok
            );
        }
    }
}
