//! The `SELECT` statement: gram.y's `SelectStmt` (third_party/postgresql/gram.y
//! line 12678), `select_with_parens` (12682), `select_no_parens` (12698),
//! `select_clause` (12757) and `simple_select` (12790) with its target list
//! (`opt_target_list`, `target_list`, `target_el`: 17079 to 17088),
//! `distinct_clause` and `opt_all_clause` (13066, 13071), `into_clause`
//! (12979, with `OptTempTableName` 12999 and `qualified_name` 17146),
//! `where_clause` (13909), `group_clause` (13291) with `group_by_list`,
//! `group_by_item`, `empty_grouping_set`, `rollup_clause`, `cube_clause`
//! and `grouping_sets_clause` (13305 to 13355), `having_clause` (13357),
//! the set operations (`UNION`, `INTERSECT`, `EXCEPT` in `simple_select`),
//! the placement of `sort_clause` (13086; parser/sort.rs reads its
//! `sortby_list`), `select_limit` (13116, with `limit_clause` 13147 and
//! `offset_clause` 13211), `for_locking_clause` (13362), `values_clause`
//! (13407) and `TABLE relation_expr` (in `simple_select`).
//!
//! Lane: M3a-1 (DISTINCT, WHERE, GROUP BY, HAVING, INTO, and the SelectStmt
//! context), M3a-5 (VALUES, TABLE), M3c-1 (set operations and
//! `select_with_parens` at a statement's start) and M3c-2 (ORDER BY,
//! LIMIT / OFFSET / FETCH, locking). mod.rs's `parse_stmt` routes
//! `SELECT`, `VALUES`, `TABLE`, `WITH`, `WITH_LA` and `(` here
//! ([`Parser::parse_select_stmt`]).
//!
//! A `simple_select` reads SELECT through WINDOW, VALUES, or TABLE.
//! Query tails apply to the completed set expression. A parenthesized
//! operand may have its own tails. UNION and EXCEPT associate left;
//! INTERSECT folds into the current operand before either can reduce.
//! WITH, ORDER BY, locking, LIMIT, and OFFSET attach to the root selected
//! by those grammar rules.
//!
//! **The trees** (the oracle's dump): `distinctClause` is one empty node for
//! plain `DISTINCT` (gram.y's `list_make1(NIL)`) and the `expr_list` for
//! `DISTINCT ON`, empty for `ALL` or none; `intoClause` an `IntoClause`
//! (`onCommit` ONCOMMIT_NOOP) over a `RangeVar` (`inh`, `relpersistence`
//! `p`, `t` for TEMP / TEMPORARY / LOCAL / GLOBAL, `u` for UNLOGGED, at its
//! first name); `groupDistinct` for `GROUP BY DISTINCT`; a `GroupingSet`
//! for `()` (EMPTY, at its `(`), `ROLLUP (...)`, `CUBE (...)` (at the
//! keyword) and `GROUPING SETS (...)` (SETS, at `GROUPING`), nested as
//! written: gram.y flattens nothing. `valuesLists` is one `List` per row,
//! its items in order (ragged rows as written: analysis rejects them, the
//! grammar does not; `DEFAULT` a `SetToDefault`); `TABLE r` is gram.y's
//! `SELECT * FROM r`, a `ResTarget` over a `ColumnRef` of an `A_Star`
//! (both at -1) and the `RangeVar` (`inh` false after `ONLY`).
//!
//! **Depth and height.** The `(` of `DISTINCT ON`, `ROLLUP`, `CUBE` and
//! `GROUPING SETS` each open a nesting level ([`Parser::enter`]), closed at
//! its `)`; `()` opens none. A `GroupingSet` is one node higher than its
//! tallest item (a leaf when empty), and one higher than `max_depth` is
//! RecursionLimit at its location. A `SelectStmt` is one higher than its
//! tallest child: a `ResTarget` (one higher than its value), a DISTINCT ON
//! item, a FROM item (parser/from.rs gives its height), the WHERE or
//! HAVING condition, or a GROUP BY item (the empty node of plain DISTINCT
//! is a leaf; the `IntoClause` holds no `Node`). A VALUES row's `(` opens
//! a nesting level, closed at its `)`; the row's `List` is one higher than
//! its tallest item, a child of the `SelectStmt`. TABLE's `SelectStmt` is
//! two high (its `ResTarget` over the star; the `RangeVar` is a leaf).
//!
//! **Stack.** Grouping sets nest without recursion: the open sets wait on
//! a stack in [`SimpleSelect::sets`], so only an item's
//! [`Parser::parse_expr`] recurses. One subquery level is one
//! [`Parser::read_simple_select`] frame, which holds a `Box` of the state
//! and one value, and the [`Parser::parse_expr`] it calls; the work is in
//! the steps around it, never on the recursion. A FROM item's subquery is
//! one [`Parser::read_from_subquery`] frame more, which holds its value,
//! so the frame on every other subquery's recursion stays as it was.
//!
//! Measured (M3a-2 on M3a-1, debug build, aarch64 macOS): the deepest
//! nesting that parses and drops on a 256 KiB thread with the depth bound
//! lifted, one child process per probe
//! (`deepest_clause_nesting_on_a_small_stack`, ignored by default): 377
//! `(` levels (695 bytes a level) and 270 levels of `(SELECT (SELECT
//! ...))` (970 bytes; 274 and 956 at M3a-1, before the loop's FROM arm);
//! 269 levels of a subquery in the WHERE, HAVING, GROUP BY or DISTINCT ON
//! of a subquery (974 bytes a level, 960 at M3a-1, under the 1000 that
//! `max_depth` levels allow, so each opens one level: decision D-c); 807
//! levels of `GROUPING SETS (GROUPING SETS (...))`, where only the drop
//! recurses (324 bytes). parser/from.rs measures the FROM shapes.
//! At the default bound those stop at 256, 85, 127 and 256 levels
//! (`deep_clause_nesting_fails_closed_on_a_small_stack`).
//!
//! M3a-5 (same probe and build): 265 levels of `VALUES ((VALUES ((VALUES
//! ...))))`, a scalar subquery in a VALUES item (989 bytes a level; each
//! level opens two nesting levels, the subquery's `(` and the row's, so
//! decision D-c holds with room), 85 at the default bound (three nodes a
//! level). The other shapes measured as at M3a-2 (970 and 974 bytes): the
//! VALUES and TABLE steps are in [`Parser::select_step`], off the
//! recursion. Rows are a loop into one `Vec`: 10^5 rows parse and drop on
//! a 256 KiB thread (`a_long_values_list_is_flat`).
//!
//! **Contexts (decision D-f).** Each rule after a target, a clause or a
//! clause's expression was re-proved with the oracle at top level and in a
//! subquery `(SELECT ...)`, where the subquery's `)` takes the place of the
//! end of the statement ([`Parser::ends_target_list`]), and in
//! `JSON_ARRAY(SELECT ...)`, where `FORMAT` and `RETURNING` end the query
//! as its `)` does ([`Parser::closes_subquery`]). The rules and their
//! oracle cases are on [`Parser::target_start_error`],
//! [`Parser::is_bare_label`], [`Parser::after_target`],
//! [`Parser::next_clause`],
//! [`Parser::clause_expr_start_error`] and [`Parser::after_clause_expr`].

use super::cte::is_with;
use super::expr::{self, ends_expression, Class};
use super::from::{FromList, Step};
use super::indirection::is_star;
use super::names::{is_bare_col_label, is_col_id, is_col_label};
use super::sublink::AFTER_INNER_SELECT;
use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, AStar, ColumnRef, GroupingSet, GroupingSetKind, Integer, IntoClause,
    LimitOption, List, LockClauseStrength, LockWaitPolicy, LockingClause, Node, OnCommitAction,
    RangeVar, ResTarget, SelectStmt, SetOperation, Token as PgToken, WithClause,
};

/// Where [`Parser::read_simple_select`] is in its `simple_select`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// At its first keyword: `SELECT`, `VALUES` or `TABLE`
    /// ([`starts_simple_select`]).
    Begin,
    /// Right after `SELECT`: `ALL`, `DISTINCT` or `DISTINCT ON (` may come.
    Start,
    /// Inside `DISTINCT ON (`, before an item.
    DistinctOn,
    /// The target list.
    Targets,
    /// After the target list or a clause: the next clause, or the end.
    Clauses,
    /// The FROM list ([`SimpleSelect::from`], parser/from.rs).
    From,
    /// Where a `group_by_item` starts (in ROLLUP or CUBE an `a_expr`).
    GroupItem,
    /// After a `group_by_item`: `,`, the `)` of an open set, or the end of
    /// the list.
    AfterGroupItem,
    /// In a `values_clause`, where a row's `(` must come.
    Row,
    /// In a VALUES row, where an item starts.
    RowItem,
    /// After a VALUES row's `)`: `,` and the next row, or the end.
    AfterRow,
}

/// What the next [`Parser::parse_expr`] value of a [`SimpleSelect`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Target,
    DistinctOn,
    Where,
    Group,
    Having,
    /// A TABLESAMPLE or REPEATABLE expression, or a join's ON condition,
    /// of a FROM item.
    Sample,
    /// An item of a VALUES row.
    Values,
}

/// What [`Parser::read_simple_select`]'s loop reads next, at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// An `a_expr` ([`Parser::parse_expr`]) for [`SimpleSelect::part`].
    Expr,
    /// A FROM item's `select_with_parens` ([`Parser::parse_subquery_operand`]),
    /// or a FROM function table's function (parser/from.rs,
    /// [`Parser::read_function_part`]): [`Parser::read_from_subquery`]
    /// tells which. One arm of [`Parser::read_simple_select`]'s loop for
    /// both, whose frame is on every subquery's recursion: a third arm
    /// grows it (M3a-4 measured 970 to 989 bytes a level of `(SELECT
    /// (SELECT ...))`, past what 256 levels of it may cost on 256 KiB).
    Subquery,
}

/// The clause of `simple_select` read last: a clause may follow only one
/// before it in gram.y's order (`into_clause from_clause where_clause
/// group_clause having_clause window_clause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Targets,
    Into,
    From,
    Where,
    Group,
    Having,
    Window,
    /// A `values_clause` or `TABLE relation_expr`: a whole
    /// `simple_select`, which none of its clauses may follow.
    Whole,
}

/// Where a target starts, for [`Parser::target_start_error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetAt {
    /// Right after `SELECT`, the list may be empty.
    Start,
    /// After `SELECT ALL`, the list may be empty.
    AfterAll,
    /// After `,` or `DISTINCT [ON (...)]`: a target must follow.
    Next,
}

/// A grouping set whose `)` is not read yet.
struct OpenSet {
    kind: GroupingSetKind,
    location: i32,
    content: Vec<Node>,
    /// The height of its tallest item, if it has one.
    tallest: Option<usize>,
}

/// The `simple_select` [`Parser::read_simple_select`] is reading: its
/// target list and its clauses. On the heap: in a subquery the frame that
/// holds it is on the recursion.
pub(super) struct SimpleSelect<'a> {
    phase: Phase,
    part: Part,
    stage: Stage,
    /// `SELECT ALL` was read.
    after_all: bool,
    /// `DISTINCT [ON (...)]` was read, so a target must follow.
    target_needed: bool,
    /// The last thing read was an `a_expr` that [`Parser::parse_expr`]
    /// ended ([`Parser::after_clause_expr`] names the error after it).
    after_expr: bool,
    distinct: Option<Vec<Node>>,
    with_clause: Option<(&'a Token, WithClause, usize)>,
    parenthesized: Option<Box<Node>>,
    insert_source_outer: Option<usize>,
    list: Vec<Node>,
    /// The byte offset of the target whose expression is being read: its
    /// `ResTarget`'s location.
    location: i32,
    into: Option<Box<IntoClause>>,
    /// The FROM list being read.
    from: Option<Box<FromList>>,
    from_clause: Vec<Node>,
    where_clause: Option<Box<Node>>,
    group: Vec<Node>,
    group_distinct: bool,
    having: Option<Box<Node>>,
    windows: Vec<Node>,
    /// The grouping sets open now, innermost last.
    sets: Vec<OpenSet>,
    /// A `values_clause`'s rows read so far, each a `List`.
    values: Vec<Node>,
    /// The items of the VALUES row being read.
    row: Vec<Node>,
    /// The height of that row's tallest item, if it has one.
    row_tallest: Option<usize>,
    /// The height of the SelectStmt's tallest child, if it has one.
    tallest: Option<usize>,
    /// The target list ended.
    done: bool,
    /// The `simple_select` ended.
    finished: bool,
    /// The error that ended it, once one happened.
    pub(super) error: Option<Error>,
}

impl SimpleSelect<'_> {
    /// The height of its `SelectStmt`: one higher than its tallest child, a
    /// leaf with none.
    pub(super) fn height(&self) -> usize {
        self.tallest.map_or(0, |h| h + 1)
    }

    fn child(&mut self, height: usize) {
        self.tallest = Some(self.tallest.map_or(height, |h| h.max(height)));
    }
}

/// The `SelectStmt` of a `simple_select` read by
/// [`Parser::read_simple_select`], which it empties.
#[inline(never)]
pub(super) fn select_stmt(s: &mut SimpleSelect) -> Node {
    if let Some(parenthesized) = s.parenthesized.take() {
        return *parenthesized;
    }
    let select = SelectStmt {
        distinct_clause: s.distinct.take().unwrap_or_default(),
        into_clause: s.into.take(),
        target_list: std::mem::take(&mut s.list),
        from_clause: std::mem::take(&mut s.from_clause),
        where_clause: s.where_clause.take(),
        group_clause: std::mem::take(&mut s.group),
        group_distinct: s.group_distinct,
        having_clause: s.having.take(),
        window_clause: std::mem::take(&mut s.windows),
        values_lists: std::mem::take(&mut s.values),
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    };
    Node {
        node: Some(node::Node::SelectStmt(Box::new(select))),
    }
}

impl<'a> Parser<'a> {
    /// The statement at `token` (the cursor) that gram.y's `SelectStmt`
    /// reads, from parser/mod.rs's `parse_stmt`. On success the cursor is at
    /// the `;` that ends it, or at the end of input.
    ///
    /// A `simple_select` that starts with `SELECT`, `VALUES` or `TABLE`
    /// ([`Parser::read_simple_select`]), in a top-level statement. An empty
    /// target list is valid PostgreSQL (`SELECT;`). Every other start is
    /// [`Parser::parse_other_select_stmt`]'s.
    ///
    /// (Before M3a-0, mod.rs's `parse_select` read the `SELECT` form. Its
    /// body is here, not in a function of its own, and the other starts are
    /// in a function of their own, so the frames below the target list
    /// stay as they were: the 256 KiB measure of nested parentheses is
    /// unchanged.)
    pub(super) fn parse_select_stmt(&mut self, token: &'a Token) -> Result<Node> {
        let stmt = if starts_simple_select(token) {
            self.read_query_node().map(|stmt| *stmt)?
        } else {
            self.parse_other_select_stmt(token)?
        };
        if self
            .peek()
            .is_some_and(|next| next.kind != TokenKind::Semicolon)
        {
            return Err(self.syntax(self.peek()));
        }
        Ok(stmt)
    }

    #[inline(never)]
    fn parse_other_select_stmt(&mut self, token: &'a Token) -> Result<Node> {
        if is_with(token) {
            return self.parse_with_stmt(token).map(|stmt| *stmt);
        }
        self.read_query_node().map(|stmt| *stmt)
    }

    #[inline(never)]
    pub(super) fn read_query_node(&mut self) -> Result<Box<Node>> {
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            let mut stmt = self.parse_subquery_operand()?;
            self.read_select_tail(&mut stmt)?;
            return Ok(stmt);
        }
        let mut simple = self.read_simple_select();
        self.finish_query(&mut simple)
    }

    /// Finish a select_no_parens after its first operand.
    #[inline(never)]
    pub(super) fn finish_query(&mut self, simple: &mut SimpleSelect<'_>) -> Result<Box<Node>> {
        if let Some(error) = simple.error.take() {
            return Err(error);
        }
        self.height = simple.height();
        let mut stmt = Box::new(select_stmt(simple));
        self.read_select_tail(&mut stmt)?;
        if let Some((at, clause, height)) = simple.with_clause.take() {
            self.attach_with(&mut stmt, clause, height, at)?;
        }
        Ok(stmt)
    }

    /// Extend a parenthesized operand, or a completed simple_select.
    #[inline(never)]
    pub(super) fn read_select_tail(&mut self, stmt: &mut Node) -> Result<()> {
        let mut left = self.height;
        if self.peek().and_then(set_operation).is_some() {
            left = self.read_set_operations(stmt)?;
        }
        self.height = left;
        self.read_select_options(stmt)
    }

    #[inline(never)]
    fn read_set_operations(&mut self, node: &mut Node) -> Result<usize> {
        let Some(node::Node::SelectStmt(mut left)) = node.node.take() else {
            return Err(internal(self.sql.len(), "a set operation without a SELECT"));
        };
        let mut left_height = self.height;
        // INTERSECT binds more tightly. Keep at most one UNION or EXCEPT
        // pending, and fold INTERSECT into its right side before reducing it.
        let mut pending = None;
        while let Some(at) = self.peek() {
            let Some(op) = set_operation(at) else { break };
            if op != SetOperation::SetopIntersect {
                (left, left_height) =
                    self.reduce_set_operation(pending.take(), left, left_height)?;
            }
            self.bump();
            let all = self.eat_keyword(PgToken::All);
            if !all {
                self.eat_keyword(PgToken::Distinct);
            }
            let right = self.read_set_operand(at)?;
            let right_height = self.height;
            let operation = SetOp {
                at,
                op,
                all,
                left,
                height: left_height,
            };
            (left, left_height) = if op == SetOperation::SetopIntersect {
                self.reduce_set_operation(Some(operation), right, right_height)?
            } else {
                pending = Some(operation);
                (right, right_height)
            };
        }
        let (stmt, height) = self.reduce_set_operation(pending, left, left_height)?;
        node.node = Some(node::Node::SelectStmt(stmt));
        Ok(height)
    }

    #[inline(never)]
    fn read_set_operand(&mut self, op: &Token) -> Result<Box<SelectStmt>> {
        let next = self.peek().ok_or_else(|| self.syntax(None))?;
        // The right operand retains the set-operation reader. Release the
        // budget on every iteration; the tree height bounds the flat chain.
        const SET_OPERAND_LEVELS: usize = 12;
        let depth = self.depth;
        let outer = (
            self.subquery,
            self.json_query,
            self.insert_source,
            self.query_with_suffix,
        );
        self.enter_levels(next, SET_OPERAND_LEVELS)?;
        self.move_query_boundary(depth);
        let mut right = if next.kind == TokenKind::LParen {
            self.parse_subquery_operand()?
        } else if starts_simple_select(next) {
            let mut simple = self.read_simple_select();
            if let Some(error) = simple.error.take() {
                return Err(error);
            }
            self.height = simple.height();
            Box::new(select_stmt(&mut simple))
        } else {
            return Err(self.syntax(Some(next)));
        };
        (
            self.subquery,
            self.json_query,
            self.insert_source,
            self.query_with_suffix,
        ) = outer;
        self.depth = depth;
        match right.node.take() {
            Some(node::Node::SelectStmt(stmt)) => Ok(stmt),
            _ => Err(internal(op.span.start, "a set operand without a SELECT")),
        }
    }

    #[inline(never)]
    fn reduce_set_operation(
        &self,
        pending: Option<SetOp<'_>>,
        right: Box<SelectStmt>,
        right_height: usize,
    ) -> Result<(Box<SelectStmt>, usize)> {
        let Some(pending) = pending else {
            return Ok((right, right_height));
        };
        let height = self.checked_height(pending.at, pending.height.max(right_height) + 1)?;
        Ok((
            Box::new(SelectStmt {
                op: pending.op.into(),
                all: pending.all,
                larg: Some(pending.left),
                rarg: Some(right),
                limit_option: LimitOption::Default.into(),
                ..Default::default()
            }),
            height,
        ))
    }

    /// Parse `PLpgSQL_Expr` after the synthetic leading `SELECT` token.
    /// Rejects `INTO`, set operations, and `FOR <lock>` before
    /// `LIMIT`/`OFFSET`/`FETCH`.
    #[cfg(feature = "plpgsql")]
    #[inline(never)]
    pub(super) fn parse_plpgsql_expr_body(&mut self) -> Result<()> {
        let mut simple = self.read_simple_select();
        if let Some(err) = simple.error.take() {
            return Err(err);
        }
        if simple.into.is_some() {
            return Err(Error::Syntax {
                message: "syntax error at or near \"INTO\"".into(),
                offset: 0,
            });
        }
        let mut node = select_stmt(&mut simple);
        self.height = simple.height();
        self.read_select_options_ordered(&mut node, false)?;
        if let Some(next) = self.peek() {
            return Err(self.syntax(Some(next)));
        }
        Ok(())
    }

    /// Read select_no_parens options. The grammar allows one contiguous
    /// limit/offset group and one contiguous locking group, in either order.
    #[inline(never)]
    fn read_select_options(&mut self, node: &mut Node) -> Result<()> {
        self.read_select_options_ordered(node, true)
    }

    #[inline(never)]
    fn read_select_options_ordered(
        &mut self,
        node: &mut Node,
        allow_locking_before_limit: bool,
    ) -> Result<()> {
        let Some(first) = self.peek().filter(|t| starts_select_tail(t)) else {
            return Ok(());
        };
        let Some(node::Node::SelectStmt(stmt)) = node.node.as_mut() else {
            return Err(internal(first.span.start, "query options without a SELECT"));
        };
        // Sorting and limit expressions keep the SELECT tail reader live
        // across subqueries. A root query has no enclosing parser frame.
        let depth = self.depth;
        let outer = (
            self.subquery,
            self.json_query,
            self.insert_source,
            self.query_with_suffix,
        );
        if depth != 0 {
            self.enter_levels(first, 12)?;
            self.move_query_boundary(depth);
        }
        let mut tallest = self.height;
        if is_keyword(first, PgToken::Order) {
            let sort_at = self.tokens.get(self.pos + 2).unwrap_or(first);
            let sort = self.read_sort_clause()?;
            if !stmt.sort_clause.is_empty() {
                return Err(duplicate_option("ORDER BY", sort_at));
            }
            stmt.sort_clause = sort.items;
            tallest = tallest.max(sort.height + 1);
        }
        let locking_first =
            allow_locking_before_limit && self.peek().is_some_and(|t| is_keyword(t, PgToken::For));
        if locking_first {
            tallest = tallest.max(self.read_locking_clause(&mut stmt.locking_clause)?);
        }
        let limits = self.read_select_limits()?;
        if !locking_first && self.peek().is_some_and(|t| is_keyword(t, PgToken::For)) {
            tallest = tallest.max(self.read_locking_clause(&mut stmt.locking_clause)?);
        }
        if let Some(limits) = limits {
            tallest = tallest.max(self.attach_select_limits(stmt, *limits)?);
        }
        self.height = self.checked_height(first, tallest)?;
        (
            self.subquery,
            self.json_query,
            self.insert_source,
            self.query_with_suffix,
        ) = outer;
        self.depth = depth;
        Ok(())
    }

    fn move_query_boundary(&mut self, from: usize) {
        for boundary in [
            &mut self.subquery,
            &mut self.json_query,
            &mut self.insert_source,
            &mut self.query_with_suffix,
        ] {
            if *boundary == Some(from) {
                *boundary = Some(self.depth);
            }
        }
    }

    #[inline(never)]
    fn read_select_limits(&mut self) -> Result<Option<Box<SelectLimits<'a>>>> {
        let Some(at) = self.peek().filter(|t| limit_keyword(t)) else {
            return Ok(None);
        };
        let mut limits = Box::new(SelectLimits {
            at,
            count: None,
            offset: None,
            option: LimitOption::Count,
            height: 0,
        });
        if self.eat_keyword(PgToken::Offset) {
            self.read_select_offset(&mut limits)?;
            if self.peek().is_some_and(count_keyword) {
                self.read_select_count(&mut limits)?;
            }
        } else {
            self.read_select_count(&mut limits)?;
            if self.eat_keyword(PgToken::Offset) {
                self.read_select_offset(&mut limits)?;
            }
        }
        Ok(Some(limits))
    }

    #[inline(never)]
    fn read_select_offset(&mut self, limits: &mut SelectLimits<'a>) -> Result<()> {
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        if let Some(err) = self.clause_expr_start_error() {
            return Err(err);
        }
        let (value, simple) = self.parse_offset_expr()?;
        if self.peek().is_some_and(row_keyword) {
            if !simple {
                return Err(self.syntax(self.peek()));
            }
            self.bump();
        }
        limits.offset = Some((value, at));
        limits.height = limits.height.max(self.height + 1);
        Ok(())
    }

    #[inline(never)]
    fn read_select_count(&mut self, limits: &mut SelectLimits<'a>) -> Result<()> {
        let limit = self.peek().ok_or_else(|| self.syntax(None))?;
        self.bump();
        let mut at = self.peek().ok_or_else(|| self.syntax(None))?;
        let value = if is_keyword(limit, PgToken::Limit) {
            let value = if self.eat_keyword(PgToken::All) {
                self.height = 0;
                select_const(None, offset_i32(at.span.start)?)
            } else {
                self.parse_expr()?
            };
            if self.eat_kind(TokenKind::Comma) {
                if let Some(err) = self.clause_expr_start_error() {
                    return Err(err);
                }
                let _ = self.parse_expr()?;
                return Err(Error::Syntax {
                    message: "LIMIT #,# syntax is not supported".into(),
                    offset: limit.span.start,
                });
            }
            value
        } else {
            if !self.eat_keyword(PgToken::FirstP) {
                self.require_keyword(PgToken::Next)?;
            }
            at = self.peek().ok_or_else(|| self.syntax(None))?;
            let omitted = row_keyword(at)
                && self
                    .tokens
                    .get(self.pos + 1)
                    .is_some_and(|t| is_keyword(t, PgToken::Only) || is_keyword(t, PgToken::With));
            let value = if omitted {
                self.height = 0;
                select_const(Some(1), -1)
            } else {
                if let Some(err) = self.clause_expr_start_error() {
                    return Err(err);
                }
                self.parse_fetch_value()?
            };
            if !self.eat_keyword(PgToken::Row) {
                self.require_keyword(PgToken::Rows)?;
            }
            if !self.eat_keyword(PgToken::Only) {
                self.require_keyword(PgToken::With)?;
                self.require_keyword(PgToken::Ties)?;
                limits.option = LimitOption::WithTies;
            }
            value
        };
        limits.count = Some((value, at));
        limits.height = limits.height.max(self.height + 1);
        Ok(())
    }

    fn attach_select_limits(
        &self,
        stmt: &mut SelectStmt,
        limits: SelectLimits<'_>,
    ) -> Result<usize> {
        if let Some((offset, at)) = limits.offset {
            if stmt.limit_offset.is_some() {
                return Err(duplicate_option("OFFSET", at));
            }
            stmt.limit_offset = Some(offset);
        }
        if let Some((count, at)) = limits.count {
            if stmt.limit_count.is_some() {
                return Err(duplicate_option("LIMIT", at));
            }
            stmt.limit_count = Some(count);
        }
        let error = if stmt.limit_option != i32::from(LimitOption::Default) {
            Some("multiple limit options not allowed")
        } else if limits.option != LimitOption::WithTies {
            None
        } else if stmt.sort_clause.is_empty() {
            Some("WITH TIES cannot be specified without ORDER BY clause")
        } else if stmt.locking_clause.iter().any(|lock| {
            matches!(&lock.node, Some(node::Node::LockingClause(lock))
                if lock.wait_policy == i32::from(LockWaitPolicy::LockWaitSkip))
        }) {
            Some("SKIP LOCKED and WITH TIES options cannot be used together")
        } else {
            None
        };
        if let Some(message) = error {
            return Err(Error::Syntax {
                message: message.into(),
                offset: limits.at.span.start,
            });
        }
        stmt.limit_option = limits.option.into();
        Ok(limits.height)
    }

    #[inline(never)]
    fn read_locking_clause(&mut self, locks: &mut Vec<Node>) -> Result<usize> {
        self.require_keyword(PgToken::For)?;
        if self.eat_keyword(PgToken::Read) {
            self.require_keyword(PgToken::Only)?;
            return Ok(0);
        }
        let mut height = 1;
        loop {
            let strength = match self.peek().map(|t| &t.kind) {
                Some(TokenKind::Keyword {
                    token: PgToken::Update,
                    ..
                }) => {
                    self.bump();
                    LockClauseStrength::LcsForupdate
                }
                Some(TokenKind::Keyword {
                    token: PgToken::No, ..
                }) => {
                    self.bump();
                    self.require_keyword(PgToken::Key)?;
                    self.require_keyword(PgToken::Update)?;
                    LockClauseStrength::LcsFornokeyupdate
                }
                Some(TokenKind::Keyword {
                    token: PgToken::Share,
                    ..
                }) => {
                    self.bump();
                    LockClauseStrength::LcsForshare
                }
                _ => {
                    self.require_keyword(PgToken::Key)?;
                    self.require_keyword(PgToken::Share)?;
                    LockClauseStrength::LcsForkeyshare
                }
            };
            let mut locked_rels = Vec::new();
            if self.eat_keyword(PgToken::Of) {
                loop {
                    locked_rels.push(Node {
                        node: Some(node::Node::RangeVar(self.qualified_name(false)?)),
                    });
                    if !self.eat_kind(TokenKind::Comma) {
                        break;
                    }
                }
                height = 2;
            }
            let wait_policy = if self.eat_keyword(PgToken::Nowait) {
                LockWaitPolicy::LockWaitError
            } else if self.eat_keyword(PgToken::Skip) {
                self.require_keyword(PgToken::Locked)?;
                LockWaitPolicy::LockWaitSkip
            } else {
                LockWaitPolicy::LockWaitBlock
            };
            locks.push(Node {
                node: Some(node::Node::LockingClause(LockingClause {
                    locked_rels,
                    strength: strength.into(),
                    wait_policy: wait_policy.into(),
                })),
            });
            if !self.eat_keyword(PgToken::For) {
                return Ok(height);
            }
        }
    }

    #[inline(never)]
    fn start_with_query(&mut self, s: &mut SimpleSelect<'a>, with: &'a Token) -> Result<()> {
        let (clause, height) = self.read_with_clause()?;
        let next = self.peek().ok_or_else(|| self.syntax(None))?;
        if next.kind == TokenKind::LParen {
            self.enter_levels(next, 3)?;
            s.parenthesized = Some(self.parse_subquery_operand()?);
            self.depth -= 3;
            s.tallest = self.height.checked_sub(1);
            s.finished = true;
        } else if !starts_simple_select(next) {
            return Err(self.syntax(Some(next)));
        }
        s.with_clause = Some((with, clause, height));
        Ok(())
    }

    /// The `simple_select` at its first keyword (the cursor,
    /// [`starts_simple_select`]: [`Parser::select_begin`]): after `SELECT`
    /// its quantifier, its target list and its clauses; a `values_clause`;
    /// or `TABLE relation_expr`; up to the token that ends it
    /// ([`Parser::ends_target_list`]): the end of input or `;` in a
    /// top-level statement, the `)` of a subquery (M2e-8,
    /// [`Parser::subquery`]). An error waits in [`SimpleSelect::error`].
    ///
    /// Each target is `expr [[AS] alias]` as a `ResTarget`, or `*`.
    /// `target_el: a_expr AS ColLabel | a_expr BareColLabel | a_expr`: after
    /// `AS` any keyword is a label ([`is_col_label`]); without `AS` only a
    /// `BARE_LABEL` keyword is ([`Parser::is_bare_label`]). A target is
    /// complete when it has a label or is `*`: nothing may continue it
    /// ([`Parser::after_target`]).
    ///
    /// **Stack.** In a subquery this frame is on the recursion (a subquery
    /// in a target or a clause of a subquery, parser/sublink.rs), so it
    /// holds only a `Box` of the state and one value, as
    /// [`Parser::parse_expr`] does; the work is in [`Parser::select_step`]
    /// and [`Parser::push_select_expr`], which are never on the recursion.
    #[inline(never)]
    pub(super) fn read_simple_select(&mut self) -> Box<SimpleSelect<'a>> {
        let mut s = self.open_simple_select();
        while let Some(read) = self.select_step(&mut s) {
            match read {
                Read::Expr => {
                    let val = self.parse_expr();
                    self.push_select_expr(&mut s, val);
                }
                Read::Subquery => self.read_from_subquery(&mut s),
            }
        }
        s
    }

    #[inline(never)]
    fn open_simple_select(&mut self) -> Box<SimpleSelect<'a>> {
        let mut s = start_simple_select();
        if let Some(with) = self.peek().filter(|t| is_with(t)) {
            s.error = self.start_with_query(&mut s, with).err();
        }
        s
    }

    /// RETURNING takes the same nonempty target_list as SELECT DISTINCT.
    #[inline(never)]
    pub(super) fn read_returning_targets(&mut self) -> Result<Vec<Node>> {
        let mut s = start_simple_select();
        s.target_needed = true;
        while !s.done {
            if self.target_start(&mut s)? {
                let value = self.parse_expr()?;
                self.finish_target(&mut s, value)?;
            }
        }
        self.height = s.tallest.unwrap_or(0);
        Ok(std::mem::take(&mut s.list))
    }

    fn ends_insert_source(&self, token: &Token) -> bool {
        self.insert_source == Some(self.depth)
            && (is_keyword(token, PgToken::On) || is_keyword(token, PgToken::Returning))
    }

    /// Read on to the next part the caller reads ([`Read`]: an expression
    /// for [`SimpleSelect::part`], or a FROM item's subquery); `None` once
    /// the `simple_select` ended or an error waits.
    #[inline(never)]
    fn select_step(&mut self, s: &mut SimpleSelect) -> Option<Read> {
        while !s.finished && s.error.is_none() {
            match self.select_next(s) {
                Ok(Some(read)) => {
                    if read == Read::Expr && self.insert_source == Some(self.depth) {
                        // The expression reader uses the active query depth
                        // to recognize a label before the query's boundary.
                        s.insert_source_outer = self.subquery.replace(self.depth);
                    }
                    return Some(read);
                }
                Ok(None) => {}
                Err(e) => s.error = Some(e),
            }
        }
        None
    }

    /// One step of [`Parser::select_step`], with `?`.
    fn select_next(&mut self, s: &mut SimpleSelect) -> Result<Option<Read>> {
        let expr = match s.phase {
            Phase::Begin => {
                self.select_begin(s)?;
                false
            }
            Phase::Start => {
                self.select_quantifier(s)?;
                false
            }
            Phase::DistinctOn => self.clause_expr(s, Part::DistinctOn)?,
            Phase::Targets if s.done => {
                s.phase = Phase::Clauses;
                false
            }
            Phase::Targets => self.target_start(s)?,
            Phase::Clauses => self.next_clause(s)?,
            Phase::From => return self.step_from_list(s),
            Phase::GroupItem => self.group_item_start(s)?,
            Phase::AfterGroupItem => {
                self.after_group_item(s)?;
                false
            }
            Phase::Row => {
                self.values_row_start(s)?;
                false
            }
            Phase::RowItem => self.clause_expr(s, Part::Values)?,
            Phase::AfterRow => {
                self.after_values_row(s);
                false
            }
        };
        Ok(expr.then_some(Read::Expr))
    }

    /// One step of the FROM list (parser/from.rs, [`Parser::next_from_part`]):
    /// the part the caller reads next, or, once the list ended (at the end
    /// of the `simple_select` or a clause keyword), its items into
    /// [`SimpleSelect::from_clause`], each a child of the `SelectStmt`.
    fn step_from_list(&mut self, s: &mut SimpleSelect) -> Result<Option<Read>> {
        let Some(from) = s.from.as_mut() else {
            return Err(internal(self.sql.len(), "a FROM step with no list"));
        };
        if !from.is_done() {
            match self.next_from_part(from)? {
                Some(Step::Subquery) => return Ok(Some(Read::Subquery)),
                Some(Step::Function) => return Ok(Some(Read::Subquery)),
                Some(Step::Expr) => {
                    s.part = Part::Sample;
                    return Ok(Some(Read::Expr));
                }
                None => {}
            }
        }
        if from.is_done() {
            let (items, tallest) = from.take_items();
            s.from = None;
            s.from_clause = items;
            if let Some(height) = tallest {
                s.child(height);
            }
            s.phase = Phase::Clauses;
        }
        Ok(None)
    }

    /// The `select_with_parens` of a FROM item at the cursor
    /// ([`Parser::parse_subquery_operand`]), kept in the FROM list
    /// (parser/from.rs, [`Parser::push_subselect`]) with its error. A frame
    /// of its own, so [`Parser::read_simple_select`]'s frame, which is on
    /// every subquery's recursion, holds no second value.
    #[inline(never)]
    fn read_from_subquery(&mut self, s: &mut SimpleSelect) {
        if s.from.as_ref().is_some_and(|from| from.wants_function()) {
            return self.read_from_function(s);
        }
        let select = self.parse_subquery_operand();
        match s.from.as_mut() {
            Some(from) => self.push_subselect(from, select),
            None => s.error = Some(internal(self.sql.len(), "a FROM subquery with no list")),
        }
    }

    /// A FROM function table's next function at the cursor (parser/from.rs,
    /// [`Parser::read_function_part`]), kept in its FROM list. A frame of
    /// its own, as [`Parser::read_from_subquery`] is.
    #[inline(never)]
    fn read_from_function(&mut self, s: &mut SimpleSelect) {
        match s.from.as_mut() {
            Some(from) => self.read_function_part(from),
            None => s.error = Some(internal(self.sql.len(), "a FROM function with no list")),
        }
    }

    /// Keep the value [`Parser::parse_expr`] returned (its height is
    /// [`Parser::height`]) where [`SimpleSelect::part`] says, or its error.
    #[inline(never)]
    fn push_select_expr(&mut self, s: &mut SimpleSelect, val: Result<Box<Node>>) {
        if self.insert_source == Some(self.depth) {
            self.subquery = s.insert_source_outer;
        }
        let result = match val {
            Ok(val) => self.place_select_expr(s, val),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            s.error = Some(e);
        }
    }

    /// [`Parser::push_select_expr`], with `?`.
    fn place_select_expr(&mut self, s: &mut SimpleSelect, val: Box<Node>) -> Result<()> {
        let height = self.height;
        match s.part {
            Part::Target => return self.finish_target(s, val),
            Part::DistinctOn => {
                s.child(height);
                s.distinct.get_or_insert_with(Vec::new).push(*val);
                return self.after_distinct_on_item(s);
            }
            Part::Where => {
                s.child(height);
                s.where_clause = Some(val);
            }
            Part::Having => {
                s.child(height);
                s.having = Some(val);
            }
            Part::Group => {
                self.push_group_item(s, *val, height);
                s.phase = Phase::AfterGroupItem;
            }
            Part::Sample => {
                let Some(from) = s.from.as_mut() else {
                    return Err(internal(self.sql.len(), "a TABLESAMPLE with no FROM list"));
                };
                return self.place_from_expr(from, val, height);
            }
            Part::Values => {
                s.row_tallest = Some(s.row_tallest.map_or(height, |h| h.max(height)));
                s.row.push(*val);
                return self.after_values_item(s);
            }
        }
        s.after_expr = true;
        Ok(())
    }

    /// The first keyword of the `simple_select` (the cursor,
    /// [`starts_simple_select`]): `SELECT` and its quantifier
    /// ([`Phase::Start`]), `VALUES` and its first row ([`Phase::Row`]), or
    /// `TABLE` and its `relation_expr` ([`Parser::read_table`]).
    #[inline(never)]
    fn select_begin(&mut self, s: &mut SimpleSelect) -> Result<()> {
        let first = self.peek();
        let id = match first.map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => id,
            _ => return Err(internal(self.sql.len(), "no simple_select at the cursor")),
        };
        self.bump();
        match id {
            PgToken::Select => s.phase = Phase::Start,
            PgToken::Values => s.phase = Phase::Row,
            PgToken::Table => self.read_table(s)?,
            _ => return Err(internal(self.sql.len(), "no simple_select at the cursor")),
        }
        Ok(())
    }

    /// `values_clause` (gram.y 13407): `VALUES '(' expr_list ')'`, then
    /// `',' '(' expr_list ')'` per row. At the cursor a row's `(` must
    /// come, after `VALUES` or a `,` between rows: anything else is a
    /// syntax error at it (the oracle: `VALUES` at the end, `VALUES 1` at
    /// `1`, `VALUES (1),` at the end, `VALUES (1), 2` at `2`, and
    /// `VALUES ROW(1)` at `ROW`: gram.y has no `ROW` here). The `(` opens a
    /// nesting level, as DISTINCT ON's does, closed at the row's `)`.
    fn values_row_start(&mut self, s: &mut SimpleSelect) -> Result<()> {
        let open = self.peek();
        let Some(open) = open.filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(open));
        };
        self.enter(open)?;
        self.bump();
        s.phase = Phase::RowItem;
        Ok(())
    }

    /// The token after a VALUES row's item (the cursor): `,` and the next
    /// item, or the row's `)`, which closes its nesting level and makes
    /// the row a `List` of its items (one node higher than its tallest
    /// item), a child of the `SelectStmt`. Anything else is
    /// [`Parser::after_clause_expr`]'s error: no label follows an item
    /// (the oracle: `VALUES (1 2)` at `2`, `VALUES (1 AS a)` at `AS`,
    /// `VALUES (1 and, 2)` at the `,`, `VALUES (1 and where)` at `where`,
    /// `VALUES (1,)` at the `)`); a `)` inside the row is never the
    /// subquery's, so `and` before it is the operator (`VALUES (1 and)`
    /// at the `)`, in a subquery too).
    fn after_values_item(&mut self, s: &mut SimpleSelect) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
                let items = std::mem::take(&mut s.row);
                let height = s.row_tallest.take().map_or(0, |h| h + 1);
                s.values.push(values_row(items));
                s.child(height);
                s.phase = Phase::AfterRow;
                Ok(())
            }
            Some(t) => Err(self.after_clause_expr(t)),
            None => Err(self.syntax(None)),
        }
    }

    /// After a VALUES row: `,` and the next row; else the `values_clause`
    /// is a whole `simple_select` ([`Stage::Whole`]), and
    /// [`Parser::next_clause`] reads what follows it.
    fn after_values_row(&mut self, s: &mut SimpleSelect) {
        if self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            s.phase = Phase::Row;
        } else {
            s.stage = Stage::Whole;
            s.phase = Phase::Clauses;
        }
    }

    /// `TABLE relation_expr` after `TABLE` (the cursor), as gram.y builds
    /// it, "same as SELECT * FROM relation_expr": a target list of one
    /// `ResTarget` over a `ColumnRef` of an `A_Star`, both at location -1,
    /// and a FROM list of the `RangeVar`. `relation_expr` (13757) is
    /// `qualified_name` (parser/from.rs's [`Parser::qualified_name`], `inh`
    /// true), `qualified_name '*'` (`inh` true), `ONLY qualified_name` or
    /// `ONLY '(' qualified_name ')'` (`inh` false), with no alias, no
    /// TABLESAMPLE and no function call: what follows is
    /// [`Parser::next_clause`]'s, at [`Stage::Whole`]. The oracle: `TABLE`
    /// at the end; `TABLE select`, `TABLE left`, `TABLE current_date` at
    /// the keyword (no `ColId`); `TABLE (t)` at the `(`, `TABLE f(1)` at
    /// the `(`, `TABLE t x` at `x`, `TABLE t AS x` at `AS`, `TABLE ONLY t *`
    /// and `TABLE t * *` at the `*`, `TABLE t, u` at the `,`, `TABLE t
    /// TABLESAMPLE ...` and `TABLE t JOIN u ON true` at the keyword.
    ///
    /// The RangeVar is a leaf and the ResTarget one node high, so the
    /// `SelectStmt` is two high.
    #[inline(never)]
    fn read_table(&mut self, s: &mut SimpleSelect) -> Result<()> {
        let only = self.peek().is_some_and(|t| is_keyword(t, PgToken::Only));
        let mut paren = false;
        if only {
            self.bump();
            paren = self.peek().is_some_and(|t| t.kind == TokenKind::LParen);
            if paren {
                self.bump();
            }
        }
        let mut relation = self.qualified_name(false)?;
        if paren {
            match self.peek() {
                Some(t) if t.kind == TokenKind::RParen => self.bump(),
                other => return Err(self.syntax(other)),
            }
        }
        if !only && self.peek().is_some_and(|t| is_star(self.sql, t)) {
            self.bump();
        }
        relation.inh = !only;
        s.list.push(star_target(-1));
        s.child(1);
        s.from_clause.push(Node {
            node: Some(node::Node::RangeVar(relation)),
        });
        s.child(0);
        s.stage = Stage::Whole;
        s.phase = Phase::Clauses;
        Ok(())
    }

    /// `opt_all_clause` or `distinct_clause` right after `SELECT`, then the
    /// target list.
    ///
    /// `ALL` and `DISTINCT` take [`Parser::target_start_error`]'s rules
    /// first (`SELECT all.a`, `SELECT distinct;`, `(SELECT distinct)`).
    /// After `ALL` the list may be empty (`SELECT ALL`, `SELECT ALL WHERE
    /// a`); after `DISTINCT` a target must follow (`SELECT DISTINCT WHERE
    /// a` at WHERE). `DISTINCT ON` takes `'(' expr_list ')'` (`DISTINCT ON
    /// a` at `a`, `DISTINCT ON.a` at the `.`), its `(` a nesting level.
    #[inline(never)]
    fn select_quantifier(&mut self, s: &mut SimpleSelect) -> Result<()> {
        if let Some(t) = self
            .peek()
            .filter(|t| is_keyword(t, PgToken::All) || is_keyword(t, PgToken::Distinct))
        {
            if let Some(e) = self.target_start_error(t, TargetAt::Start) {
                return Err(e);
            }
            self.bump();
            if is_keyword(t, PgToken::All) {
                s.after_all = true;
            } else if self.peek().is_some_and(|on| is_keyword(on, PgToken::On)) {
                self.bump();
                let open = self.peek();
                let Some(open) = open.filter(|o| o.kind == TokenKind::LParen) else {
                    return Err(self.syntax(open));
                };
                self.enter(open)?;
                self.bump();
                s.distinct = Some(Vec::new());
                s.phase = Phase::DistinctOn;
                return Ok(());
            } else {
                s.distinct = Some(vec![Node { node: None }]);
                s.child(0);
                s.target_needed = true;
            }
        }
        self.start_target_list(s);
        Ok(())
    }

    /// The target list starts: done at once if it may be empty and is
    /// (`SELECT;`, `(SELECT)`, `SELECT ALL`).
    fn start_target_list(&self, s: &mut SimpleSelect) {
        s.phase = Phase::Targets;
        s.done = !s.target_needed && self.ends_target_list(self.peek());
    }

    /// The token after a DISTINCT ON item: `,` and the next, or the `)`
    /// that closes the list (its nesting level) and the target list that
    /// must follow; else [`Parser::after_clause_expr`]'s error
    /// (`DISTINCT ON (a b)` at `b`, `DISTINCT ON (a and, b)` at the `,`).
    fn after_distinct_on_item(&mut self, s: &mut SimpleSelect) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
                s.target_needed = true;
                self.start_target_list(s);
                Ok(())
            }
            Some(t) => Err(self.after_clause_expr(t)),
            None => Err(self.syntax(None)),
        }
    }

    /// The start of the next target: `*`, read whole with the token after
    /// it (false), or an expression's first token, which
    /// [`Parser::target_start_error`] checks (true). With the list still
    /// allowed to be empty, a built clause keyword ends it (`SELECT WHERE
    /// b`, `SELECT ALL INTO x`, and since M3a-2 `SELECT FROM t`,
    /// `SELECT ALL FROM t`): no target starts with one. A clause not built
    /// yet goes to the expression reader there, which is Unsupported at it
    /// (`SELECT ORDER BY 1`).
    fn target_start(&mut self, s: &mut SimpleSelect) -> Result<bool> {
        let Some(token) = self.peek() else {
            // PostgreSQL: `SELECT 1,` is a syntax error at end of input.
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        if is_star(self.sql, token) {
            self.bump();
            let target = self.parse_star_target(location)?;
            s.list.push(target);
            s.child(1);
            self.after_target_el(s, true)?;
            return Ok(false);
        }
        let at = if !s.list.is_empty() || s.target_needed {
            TargetAt::Next
        } else if s.after_all {
            TargetAt::AfterAll
        } else {
            TargetAt::Start
        };
        if let Some(e) = self.target_start_error(token, at) {
            return Err(e);
        }
        if at != TargetAt::Next && is_built_clause(token) {
            // An empty list; [`Parser::next_clause`] reads the clause.
            s.done = true;
            return Ok(false);
        }
        s.location = location;
        s.part = Part::Target;
        Ok(true)
    }

    /// The target's alias after its value `val` (just parsed, so
    /// [`Parser::height`] is its height), its `ResTarget`, then the token
    /// after it.
    fn finish_target(&mut self, s: &mut SimpleSelect, val: Box<Node>) -> Result<()> {
        s.child(self.height + 1);
        let name = match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                match self.peek() {
                    Some(alias) if is_col_label(&alias.kind) => Some(self.take_name(alias)?),
                    // Every gram.y rule with `a_expr AS` or `b_expr AS` outside
                    // parentheses is target_el's `AS ColLabel`, so anything
                    // else is a syntax error. The oracle: `SELECT 1 AS ,`,
                    // `AS;`, `AS 2`, `AS 'x'`, `AS $1`, `AS +`, `AS (`,
                    // `AS nulls first` (`NULLS_LA`), and `SELECT 1 AS` at the
                    // end of input; in a subquery `(SELECT 1 AS)` at the `)`.
                    alias => return Err(self.syntax(alias)),
                }
            }
            Some(t) if self.is_bare_label(t) => Some(self.take_name(t)?),
            _ => None,
        };
        let complete = name.is_some();
        let target = ResTarget {
            name: name.unwrap_or_default(),
            indirection: Vec::new(),
            val: Some(val),
            location: s.location,
        };
        s.list.push(Node {
            node: Some(node::Node::ResTarget(Box::new(target))),
        });
        self.after_target_el(s, complete)
    }

    /// The token after a whole target: `,` (the next target follows), the
    /// end of the list ([`Parser::ends_target_list`], or a built clause
    /// keyword: [`Parser::next_clause`] reads it), or the error
    /// [`Parser::after_target`] names; the end of input in a subquery is the
    /// oracle's syntax error (`SELECT (SELECT 1`).
    fn after_target_el(&mut self, s: &mut SimpleSelect, complete: bool) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            t if self.ends_target_list(t) => {
                s.done = true;
                Ok(())
            }
            Some(t) if is_built_clause(t) => {
                s.done = true;
                Ok(())
            }
            Some(t) => Err(self.after_target(t, complete)),
            None => Err(self.syntax(None)),
        }
    }

    /// Whether `token` ends the `simple_select` (its target list, its
    /// last clause, or its VALUES list or TABLE relation): in a top-level statement the end of input or `;`, in
    /// a subquery its `)` (M2e-8).
    pub(super) fn ends_target_list(&self, token: Option<&Token>) -> bool {
        if token.is_some_and(|t| self.ends_insert_source(t) || self.ends_query_suffix(t)) {
            return true;
        }
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// Whether `token` ends the `simple_select` of the subquery being read
    /// ([`Parser::subquery`]): its `)`; in the `select_no_parens` of
    /// `JSON_ARRAY(SELECT ...)` (M2e-10, [`Parser::json_query`]) also
    /// `FORMAT_LA` and `RETURNING`, which gram.y lets follow it there (the
    /// oracle: `json_array(select 1 format json)`,
    /// `json_array(select 1 returning text)`, the target named `and` in
    /// `json_array(select 1 and returning text)`, and after a clause
    /// `json_array(select a where b format json)`,
    /// `json_array(select a group by b returning text)`). `false` outside a
    /// subquery.
    pub(super) fn closes_subquery(&self, token: &Token) -> bool {
        self.ends_insert_source(token)
            || self.ends_query_suffix(token)
            || (self.subquery.is_some()
                && (token.kind == TokenKind::RParen
                    || (self.json_query.is_some()
                        && self.json_query == self.subquery
                        && (is_keyword(token, PgToken::FormatLa)
                            || is_keyword(token, PgToken::Returning)))))
    }

    pub(super) fn ends_query_suffix(&self, token: &Token) -> bool {
        self.query_with_suffix == Some(self.depth) && is_keyword(token, PgToken::With)
    }

    /// The error for a keyword at the start of a target that no target
    /// takes there, if `token` is one; `at` says where the target starts.
    /// (Keywords that start nothing anywhere are [`Parser::parse_atom`]'s.)
    /// Each is proven by the correct prefix property (parser/expr.rs): the
    /// oracle's error is at the token named, so no follow token changes it.
    ///
    /// After `SELECT`, `simple_select` reads `opt_all_clause` or
    /// `distinct_clause`, then `opt_target_list`, then `into_clause`,
    /// `from_clause`, `where_clause`, `group_clause`, `having_clause`,
    /// `window_clause`, and `select_no_parens` then a set operation,
    /// `ORDER BY`, `LIMIT`, `OFFSET`, `FETCH` or `FOR` ([`SELECT_CLAUSES`]).
    /// So with an empty target list ([`TargetAt::Start`], and
    /// [`TargetAt::AfterAll`]):
    /// - `SELECT`, `TABLE`, `WITH`, `WITH_LA` and `VARIADIC` start nothing
    ///   (a subquery needs `(` first; `VARIADIC` is only an argument's), a
    ///   syntax error at the keyword (`SELECT select`, `SELECT with time`,
    ///   `SELECT variadic a`); after `,` also;
    /// - a clause keyword or `DISTINCT` takes at least one more token, so
    ///   the end of input or `;` right after it is a syntax error there
    ///   (`SELECT from`, `SELECT where;`, `SELECT distinct`, `SELECT ALL
    ///   from`; `SELECT all` is valid), and in a subquery its `)`
    ///   (`SELECT (SELECT from)`, `(SELECT distinct)`; `(SELECT all)` is
    ///   valid);
    /// - one of them or `ALL` followed by `.` is a syntax error at the `.`:
    ///   none of the clauses, target lists or set operations starts with
    ///   `.` (`SELECT from.a`, `SELECT all.a`, `SELECT distinct.a`);
    /// - `FROM`, `GROUP`, `ORDER`, `INTO`, `FETCH`, `FOR`, `WINDOW`,
    ///   `UNION`, `INTERSECT` and `EXCEPT` followed by a constant or `$n`:
    ///   what follows each starts with a name, a keyword or `(` (a
    ///   `from_list`, `BY`, an `into_clause`'s table name, `FIRST`/`NEXT`,
    ///   a locking strength, a window name, a `select_clause` or
    ///   `ALL`/`DISTINCT`), so a syntax error at the constant
    ///   (`SELECT from 'x'`, `SELECT union 1`). `WHERE`, `HAVING`, `LIMIT`,
    ///   `OFFSET`, `ALL` and `DISTINCT` take an expression, so a constant
    ///   is valid there (`SELECT ALL 'x'`, `SELECT DISTINCT 'x'`);
    /// - after `ALL`, `ALL` and `DISTINCT` are a syntax error at the
    ///   keyword (`SELECT ALL ALL`, `SELECT ALL DISTINCT a`).
    ///
    /// After `,` or `DISTINCT [ON (...)]` ([`TargetAt::Next`]) a target
    /// must follow, so every clause keyword, `ALL` and `DISTINCT` is a
    /// syntax error at the keyword (`SELECT 1, from t`, `SELECT 1, all`,
    /// `SELECT DISTINCT WHERE a`, `SELECT DISTINCT ALL a`,
    /// `SELECT DISTINCT ON (a) from t`).
    ///
    /// Each rule holds in a subquery too (M2e-8, M3a-1): the same clauses
    /// follow its `SELECT`, and the oracle gives each error at the same
    /// token (`SELECT (SELECT select)`, `(SELECT variadic a)`,
    /// `(SELECT from.a)`, `(SELECT from 1)`, `(SELECT 1, from)`,
    /// `(SELECT 1, all)`, `(SELECT DISTINCT ON (a))` at the `)`).
    fn target_start_error(&self, token: &Token, at: TargetAt) -> Option<Error> {
        let TokenKind::Keyword { token: id, .. } = token.kind else {
            return None;
        };
        if matches!(
            id,
            PgToken::Select | PgToken::Table | PgToken::With | PgToken::WithLa | PgToken::Variadic
        ) {
            return Some(self.syntax(Some(token)));
        }
        let clause = SELECT_CLAUSES.contains(&id);
        let quantifier = matches!(id, PgToken::All | PgToken::Distinct);
        if at == TargetAt::Next || (at == TargetAt::AfterAll && quantifier) {
            return (clause || quantifier).then(|| self.syntax(Some(token)));
        }
        let next = self.tokens.get(self.pos + 1);
        let needs_more = clause || id == PgToken::Distinct;
        let bad = match next {
            None => needs_more,
            Some(t) if t.kind == TokenKind::Semicolon => needs_more,
            Some(t) if id == PgToken::Distinct && is_keyword(t, PgToken::On) => false,
            Some(t) if self.closes_subquery(t) => needs_more,
            Some(t) if t.kind == TokenKind::Dot => needs_more || id == PgToken::All,
            Some(t) => {
                clause
                    && !matches!(
                        id,
                        PgToken::Where | PgToken::Having | PgToken::Limit | PgToken::Offset
                    )
                    && matches!(
                        expr::class(t),
                        Class::Number | Class::BitString | Class::String | Class::Param
                    )
            }
        };
        bad.then(|| self.syntax(next))
    }

    /// `target_el: '*'`, after the `*` at `location`: a `ResTarget` over a `ColumnRef` whose
    /// one field is an `A_Star`, both at the `*`.
    ///
    /// The `*` is a whole target: gram.y reduces it at once, so only what may
    /// follow a target list can follow it, `,` or `;` or the end, a `)` that
    /// closes a subquery, or a keyword that starts a clause (`FROM t`,
    /// `WHERE b`). The oracle rejects every other token (`SELECT * a`,
    /// `* "a"`, `* 1`, `* 'x'`, `* $1`, `* B'1'`, `* (`, `* )`, `* [`,
    /// `* .`, `* ::`, `* *`, `* +`, `* -`, `* ]`) and `AS`
    /// (`SELECT * AS a`: no alias). Other keywords are what
    /// [`Parser::after_target`] says of a complete target: nothing
    /// continues a `*`.
    fn parse_star_target(&mut self, location: i32) -> Result<Node> {
        match self.peek() {
            None => {}
            Some(t) if matches!(t.kind, TokenKind::Comma | TokenKind::Semicolon) => {}
            // The `)` of a subquery (`SELECT (SELECT *)`); the end and `;`
            // there are [`Parser::after_target_el`]'s errors.
            Some(t) if self.closes_subquery(t) => {}
            Some(t) if is_built_clause(t) => {}
            Some(t) if is_keyword(t, PgToken::As) => return Err(self.syntax(Some(t))),
            Some(t) if matches!(t.kind, TokenKind::Keyword { .. }) => {
                return Err(self.after_target(t, true))
            }
            Some(t) => return Err(self.syntax(Some(t))),
        }
        Ok(star_target(location))
    }

    /// Whether `token`, right after a target's expression, is its bare
    /// alias (`a_expr BareColLabel`).
    ///
    /// A `BARE_LABEL` keyword that gram.y also lets follow an `a_expr`
    /// inside it (`a_expr AND a_expr`, `OR`, `IS ...`, `AT TIME ZONE`,
    /// `BETWEEN`, `COLLATE`, `IN`, `LIKE`, `ILIKE`, `SIMILAR TO`, and
    /// `OPERATOR(...)` in `qual_Op` / `subquery_Op`) is the alias only when
    /// the target ends right after it: before `,`, `;`, the end
    /// (`SELECT 1 and, 2`), or a built clause keyword (`INTO`, `FROM`,
    /// `WHERE`, `GROUP`, `HAVING`: reserved, so none continues the
    /// expression; the oracle names the target `and` in
    /// `SELECT 1 and WHERE b`, `SELECT 1 and GROUP BY a`,
    /// `SELECT 1 and HAVING b`, `SELECT 1 and INTO x`,
    /// `SELECT 1 and FROM t` (M3a-2, and in `(SELECT 1 and FROM t)` and
    /// `json_array(SELECT 1 and FROM t)`), `is` in `SELECT 1 is INTO x` and
    /// `SELECT 1 is FROM t`, `like` in `SELECT 1 like WHERE b`): none of
    /// those rules ends at the keyword, so the parser reduces it to a
    /// label. The oracle reads one before every other clause keyword the
    /// same way (`SELECT 1 and UNION SELECT 1`, `SELECT 1 is ORDER BY 1`),
    /// but those
    /// clauses are not built, so the keyword stays Unsupported there, as
    /// before M3a-1; the slice that builds each clause adds it here. With
    /// anything else after it, it may continue the expression
    /// (`SELECT 1 and b`, `SELECT 1 in (1)`), which is not built yet. In a
    /// subquery its `)` ends the target too: the oracle names the target
    /// `and` in `SELECT (SELECT 1 and)` (M2e-8) and in
    /// `SELECT (SELECT 1 and WHERE b)`. The other keywords that follow an
    /// expression in gram.y are not `BARE_LABEL` (`ISNULL`, `NOTNULL`,
    /// `OVERLAPS`, `FROM`, ...) or come only inside parentheses (`FROM`,
    /// `FOR`, `PLACING`, `USING`, ...).
    fn is_bare_label(&self, token: &Token) -> bool {
        if !is_bare_col_label(&token.kind) {
            return false;
        }
        if !continues_expression(token) {
            return true;
        }
        self.tokens.get(self.pos + 1).is_none_or(|next| {
            matches!(next.kind, TokenKind::Comma | TokenKind::Semicolon)
                || is_built_clause(next)
                || self.closes_subquery(next)
        })
    }

    /// A token after a whole target that is not `,`, `;`, the end or a
    /// built clause keyword. The oracle rejects:
    /// - `)` with no `(` open (`SELECT 1)`, `SELECT 1 a)`, `SELECT (1))`);
    /// - what [`ends_expression`] names (`SELECT 1 1`, `SELECT 1 a b`,
    ///   `SELECT 'a' 'b'`, `SELECT 1 a 'x'`, `SELECT 1 abort b`,
    ///   `SELECT a 'x' 'y'`, `SELECT coalesce 'x'`);
    /// - `NULLS_LA` (`SELECT 1 nulls first`): gram.y has it only in
    ///   `opt_nulls_order`, after a sort key, never after a target;
    /// - `]` (`SELECT a]`): it closes only a `[`, and none is open;
    /// - a clause keyword where this target list does not allow one;
    /// - when the target is `complete` (it has a label, or is `*`), any
    ///   token but a clause keyword (`SELECT 1 abort abort`,
    ///   `SELECT 1 AS a not`, `SELECT * isnull`, `SELECT 1 a + 1`): a
    ///   `target_el` ends at its label or `*`, and what may follow a
    ///   `target_list` in a `SELECT` statement is `,`, `;`, the end, or a
    ///   clause;
    /// - a keyword of [`NEVER_AFTER_TARGET`].
    ///
    /// Anything else may be valid (an operator, `ISNULL`, ...), so it is
    /// Unsupported.
    ///
    /// **In a subquery** (M2e-8) its `)` ends the list and never gets here
    /// ([`Parser::ends_target_list`]); `;` does, and is the oracle's syntax
    /// error at it (`SELECT (SELECT 1;)`, `(SELECT *;`). Every rule above
    /// holds there as it is, `)` taking the place of the end of the
    /// statement after a clause keyword (the oracle: `SELECT (SELECT 1
    /// from)` and `(SELECT 1 union)` at the `)`, `(SELECT 1 a b)` at `b`,
    /// `(SELECT 1 2)`, `(SELECT 1])`, `(SELECT 1 nulls first)`,
    /// `(SELECT 1 AS a not)`, `(SELECT * isnull)`, and every keyword of
    /// [`NEVER_AFTER_TARGET`]: `(SELECT 1 with)`, `on`, `returning`,
    /// `create`, `grant`, `day`, `over`, `overlaps`): what follows a target
    /// list inside `select_with_parens` is what follows one in a statement,
    /// with `)` for the statement's end.
    fn after_target(&self, token: &Token, complete: bool) -> Error {
        if matches!(
            token.kind,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::Semicolon
        ) || ends_expression(token)
            || is_keyword(token, PgToken::NullsLa)
        {
            return self.syntax(Some(token));
        }
        if is_select_clause(token) {
            return self.syntax(Some(token));
        }
        let never = matches!(token.kind, TokenKind::Keyword { token: id, .. }
            if NEVER_AFTER_TARGET.contains(&id));
        if complete || never {
            return self.syntax(Some(token));
        }
        self.unsupported(token, "token after a target")
    }

    /// After the target list or a clause (the cursor): the end of the
    /// `simple_select` ([`Parser::ends_target_list`]), or the next clause.
    /// A built clause is read when gram.y's order lets it follow
    /// [`SimpleSelect::stage`]: `INTO` right after the target list (an
    /// empty one too: `SELECT INTO x`), then `FROM` (M3a-2: its list is
    /// [`Phase::From`]'s, which ends at the end of the `simple_select` or a
    /// clause keyword, so nothing else reaches here after it), `WHERE`,
    /// `GROUP BY` and `HAVING`, each at most once. Any other clause keyword is
    /// a syntax error; any other token after an
    /// expression [`Parser::after_clause_expr`]'s, and after an INTO name
    /// or a grouping set the oracle's syntax error at it (`SELECT a INTO x
    /// y`, `SELECT a INTO x and`, `SELECT a GROUP BY () a`,
    /// `GROUP BY ROLLUP (a) and`, `GROUP BY ROLLUP (a)[1]`): no rule
    /// continues a whole name or set.
    fn next_clause(&mut self, s: &mut SimpleSelect) -> Result<bool> {
        let token = self.peek();
        if self.ends_target_list(token) || token.is_some_and(starts_select_tail) {
            s.finished = true;
            return Ok(false);
        }
        let Some(token) = token else {
            // A subquery's end of input (`SELECT (SELECT a WHERE b`).
            return Err(self.syntax(None));
        };
        let id = match token.kind {
            TokenKind::Keyword { token: id, .. } => Some(id),
            _ => None,
        };
        match id {
            Some(PgToken::Into) if s.stage == Stage::Targets => {
                self.bump();
                s.stage = Stage::Into;
                s.after_expr = false;
                let into = self.read_into_clause()?;
                s.into = Some(Box::new(into));
                Ok(false)
            }
            Some(PgToken::From) if s.stage < Stage::From => {
                self.bump();
                s.stage = Stage::From;
                s.after_expr = false;
                s.from = Some(self.new_from_list(false));
                s.phase = Phase::From;
                Ok(false)
            }
            Some(PgToken::Where) if s.stage < Stage::Where => {
                self.bump();
                s.stage = Stage::Where;
                self.clause_expr(s, Part::Where)
            }
            Some(PgToken::GroupP) if s.stage < Stage::Group => {
                self.bump();
                let by = self.peek();
                if !by.is_some_and(|t| is_keyword(t, PgToken::By)) {
                    return Err(self.syntax(by));
                }
                self.bump();
                // set_quantifier: one ALL or DISTINCT.
                match self.peek() {
                    Some(t) if is_keyword(t, PgToken::Distinct) => {
                        self.bump();
                        s.group_distinct = true;
                    }
                    Some(t) if is_keyword(t, PgToken::All) => self.bump(),
                    _ => {}
                }
                s.stage = Stage::Group;
                s.phase = Phase::GroupItem;
                Ok(false)
            }
            Some(PgToken::Having) if s.stage < Stage::Having => {
                self.bump();
                s.stage = Stage::Having;
                self.clause_expr(s, Part::Having)
            }
            Some(PgToken::Window) if s.stage < Stage::Window => {
                self.bump();
                s.stage = Stage::Window;
                s.windows = self.read_window_clause()?;
                s.child(self.height);
                s.after_expr = false;
                Ok(false)
            }
            _ if is_select_clause(token) => Err(self.syntax(Some(token))),
            _ if s.after_expr => Err(self.after_clause_expr(token)),
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// An `a_expr` of a clause starts at the cursor, for `part`: true, the
    /// caller parses it ([`Parser::read_simple_select`]); or
    /// [`Parser::clause_expr_start_error`]'s error.
    fn clause_expr(&mut self, s: &mut SimpleSelect, part: Part) -> Result<bool> {
        if let Some(e) = self.clause_expr_start_error() {
            return Err(e);
        }
        s.part = part;
        Ok(true)
    }

    /// The error at the start of a clause's `a_expr` (a WHERE or HAVING
    /// condition, a DISTINCT ON or GROUP BY item, an item of ROLLUP, CUBE
    /// or GROUPING SETS), if the cursor is a reserved keyword that starts no
    /// `a_expr` but another construct: `ALL`, `DISTINCT`, `SELECT`,
    /// `TABLE`, `WITH`, `WITH_LA`, `VARIADIC` (only a call argument's) and
    /// the clause keywords ([`SELECT_CLAUSES`]). No target or label can be
    /// there, so the correct prefix property puts the oracle's syntax error
    /// at it (`SELECT a GROUP BY DISTINCT DISTINCT a`, `... DISTINCT ALL
    /// a`, `SELECT a WHERE from`, `SELECT a WHERE variadic b`,
    /// `DISTINCT ON (variadic) b`).
    pub(super) fn clause_expr_start_error(&self) -> Option<Error> {
        let token = self.peek()?;
        let other_start = matches!(
            token.kind,
            TokenKind::Keyword {
                token: PgToken::All
                    | PgToken::Distinct
                    | PgToken::Select
                    | PgToken::Table
                    | PgToken::With
                    | PgToken::WithLa
                    | PgToken::Variadic,
                ..
            }
        );
        (other_start || is_select_clause(token)).then(|| self.syntax(Some(token)))
    }

    /// The error at `token`, right after a clause's `a_expr` that
    /// [`Parser::parse_expr`] ended there, where no `,` or `)` of its own
    /// list is ([`Parser::next_clause`], and the DISTINCT ON and GROUP BY
    /// lists). No label follows a clause's expression, so a syntax error at
    /// the token (the oracle, each at top level and in a subquery):
    ///
    /// - a [`LABEL_OPERATORS`] keyword that ended the expression as a label
    ///   would end a target (its rule, parser/operators.rs `label_follows`:
    ///   the token after it is the end, `;`, `,`, a clause keyword, or the
    ///   `)` of the subquery whose clause this is): the operator, so the
    ///   error is at that next token (`SELECT a WHERE b and` at the end,
    ///   `... b and;`, `... b and, c`, `... b and group by a`,
    ///   `... b is group by a`, `SELECT a HAVING b and`,
    ///   `SELECT (SELECT a WHERE b and)` at the `)`,
    ///   `SELECT a GROUP BY b and having c`, `GROUP BY ROLLUP (a and, b)`,
    ///   `DISTINCT ON (a and, b)`, and in JSON_ARRAY's query
    ///   `json_array(select a where b and returning text)`);
    /// - `,`, `;`, `)` and `]`, each where no list, statement, subquery or
    ///   subscript of this clause ends (`SELECT a WHERE b, c`,
    ///   `SELECT a WHERE b )`, `SELECT (SELECT a WHERE b;)`);
    /// - what [`ends_expression`] names (`SELECT a WHERE b c`, `... b 1`,
    ///   `SELECT a GROUP BY b c`, `GROUP BY ROLLUP (a b)`);
    /// - `NULLS_LA` (`SELECT a WHERE b nulls first`);
    /// - `OPERATOR` with no `(` after it: gram.y shifts it as the start of
    ///   a `qual_Op`, so the error is at the next token (`SELECT a WHERE b
    ///   operator` at the end, `... b operator z` at `z`); with `(` after
    ///   it the expression reader would have read the operator;
    /// - any other keyword but the [`CONTINUES_A_EXPR`] keywords
    ///   (`SELECT a WHERE b abort`, `... b on`, `... b day`,
    ///   `SELECT a GROUP BY a DISTINCT`, `SELECT a HAVING b c`), and so
    ///   `FILTER`, `OVER`, `WITHIN` and `OVERLAPS`, which only a call or a
    ///   row takes and parser/func.rs and parser/operators.rs read there
    ///   (see [`NEVER_AFTER_TARGET`]; `SELECT a WHERE b filter`, `over`,
    ///   `within`, `overlaps`).
    ///
    /// Anything else may continue an `a_expr` the parser does not build
    /// (`OPERATOR (`, or `(` after a keyword that is no function name:
    /// `DISTINCT ON (between(k))`, which the oracle rejects at the `(`),
    /// so it is Unsupported.
    pub(super) fn after_clause_expr(&self, token: &Token) -> Error {
        let next = self.tokens.get(self.pos + 1);
        let label_end = next.is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || is_select_clause(t)
                || self.ends_query_suffix(t)
                || (self.subquery == Some(self.depth) && self.closes_subquery(t))
        });
        let keyword = match token.kind {
            TokenKind::Keyword { token: id, .. } => Some(id),
            _ => None,
        };
        if label_end && keyword.is_some_and(|id| LABEL_OPERATORS.contains(&id)) {
            return self.syntax(next);
        }
        if keyword == Some(PgToken::Operator) && !next.is_some_and(|t| t.kind == TokenKind::LParen)
        {
            return self.syntax(next);
        }
        if matches!(
            token.kind,
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::RParen | TokenKind::RBracket
        ) || ends_expression(token)
            || is_keyword(token, PgToken::NullsLa)
            || keyword.is_some_and(|id| !CONTINUES_A_EXPR.contains(&id))
        {
            return self.syntax(Some(token));
        }
        self.unsupported(token, "token after a clause expression")
    }

    /// Where a `group_by_item` starts (the cursor), or in ROLLUP or CUBE an
    /// item of its `expr_list`:
    /// - `( )`: `empty_grouping_set`, an EMPTY GroupingSet at its `(`;
    /// - `ROLLUP (` or `CUBE (`: a set of `a_expr` items, at the keyword;
    /// - `GROUPING SETS (`: a set of `group_by_item`s, at `GROUPING`
    ///   (`GROUPING SETS a` at `a`, `grouping sets` at the end);
    /// - anything else, and all of these in ROLLUP or CUBE, an `a_expr`
    ///   (so `ROLLUP (ROLLUP (a))` is a call in a ROLLUP set, and
    ///   `ROLLUP (())`, `CUBE (GROUPING SETS (a))` are the oracle's syntax
    ///   errors in that `a_expr`, at the `)` and at `SETS`).
    ///
    /// `ROLLUP`, `CUBE`, `GROUPING` and `SETS` are not reserved, and gram.y
    /// takes a set wherever its rule matches: before `(` it is never the
    /// call or column of the same name (the oracle rejects
    /// `GROUP BY cube(a) + 1` at `+`, `cube(a)::int` at `::`,
    /// `rollup(a).b` at `.`, `rollup(a) is null` at `is`), and alone it is
    /// a column (`GROUP BY cube, rollup, sets, grouping`, `cube.a`;
    /// `"cube"(a)` and `grouping(a)` are calls). Each set's `(` opens a
    /// nesting level, closed at its `)` ([`Parser::after_group_item`]).
    fn group_item_start(&mut self, s: &mut SimpleSelect) -> Result<bool> {
        let in_list = s.sets.last().is_some_and(|set| {
            matches!(
                set.kind,
                GroupingSetKind::GroupingSetRollup | GroupingSetKind::GroupingSetCube
            )
        });
        let (Some(token), next) = (self.peek(), self.tokens.get(self.pos + 1)) else {
            return self.clause_expr(s, Part::Group);
        };
        if in_list {
            return self.clause_expr(s, Part::Group);
        }
        let paren_next = next.is_some_and(|t| t.kind == TokenKind::LParen);
        if token.kind == TokenKind::LParen && next.is_some_and(|t| t.kind == TokenKind::RParen) {
            let set = grouping_set(
                GroupingSetKind::GroupingSetEmpty,
                Vec::new(),
                offset_i32(token.span.start)?,
            );
            self.pos += 2;
            self.push_group_item(s, set, 0);
            s.after_expr = false;
            s.phase = Phase::AfterGroupItem;
            return Ok(false);
        }
        let kind = if paren_next && is_keyword(token, PgToken::Rollup) {
            GroupingSetKind::GroupingSetRollup
        } else if paren_next && is_keyword(token, PgToken::Cube) {
            GroupingSetKind::GroupingSetCube
        } else if is_keyword(token, PgToken::Grouping)
            && next.is_some_and(|t| is_keyword(t, PgToken::Sets))
        {
            GroupingSetKind::GroupingSetSets
        } else {
            return self.clause_expr(s, Part::Group);
        };
        let location = offset_i32(token.span.start)?;
        self.pos += if kind == GroupingSetKind::GroupingSetSets {
            2
        } else {
            1
        };
        let open = self.peek();
        let Some(open) = open.filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(open));
        };
        self.enter(open)?;
        self.bump();
        s.sets.push(OpenSet {
            kind,
            location,
            content: Vec::new(),
            tallest: None,
        });
        Ok(false)
    }

    /// Add a whole GROUP BY item of height `height`: to the innermost open
    /// grouping set, or to the `group_by_list`.
    fn push_group_item(&self, s: &mut SimpleSelect, item: Node, height: usize) {
        match s.sets.last_mut() {
            Some(set) => {
                set.tallest = Some(set.tallest.map_or(height, |h| h.max(height)));
                set.content.push(item);
            }
            None => {
                s.child(height);
                s.group.push(item);
            }
        }
    }

    /// After a GROUP BY item (the cursor): `,` and the next item; the `)`
    /// of the innermost open grouping set, which closes it (its nesting
    /// level), the set being an item of what is around it; or, with no set
    /// open, the end of the `group_by_list` ([`Parser::next_clause`] reads
    /// on). In a set any other token is an error: after an `a_expr`
    /// [`Parser::after_clause_expr`]'s, after a set the oracle's syntax
    /// error at it (`GROUPING SETS (ROLLUP (a) b)`). A set past `max_depth`
    /// nodes high is RecursionLimit at its location.
    fn after_group_item(&mut self, s: &mut SimpleSelect) -> Result<()> {
        let token = self.peek();
        match token {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                s.phase = Phase::GroupItem;
                Ok(())
            }
            Some(t) if t.kind == TokenKind::RParen && !s.sets.is_empty() => {
                let Some(set) = s.sets.pop() else {
                    return Ok(());
                };
                self.bump();
                self.leave();
                let height = set.tallest.map_or(0, |h| h + 1);
                if height > self.max_depth {
                    return Err(Error::RecursionLimit {
                        limit: self.max_depth,
                        offset: usize::try_from(set.location).unwrap_or_default(),
                    });
                }
                let node = grouping_set(set.kind, set.content, set.location);
                self.push_group_item(s, node, height);
                s.after_expr = false;
                Ok(())
            }
            _ if s.sets.is_empty() => {
                s.phase = Phase::Clauses;
                Ok(())
            }
            Some(t) if s.after_expr => Err(self.after_clause_expr(t)),
            other => Err(self.syntax(other)),
        }
    }

    /// `into_clause` after `INTO` (the cursor): `OptTempTableName`, an
    /// `IntoClause` over its `RangeVar`.
    ///
    /// `TEMPORARY`, `TEMP` and `UNLOGGED` are the persistence when `TABLE`
    /// or a `ColId` follows (`INTO TEMP x`, `INTO temp temp`, `INTO
    /// UNLOGGED TABLE x`), else the table's name (gram.y reduces the
    /// unreserved keyword to a `ColId` on any other lookahead: `INTO temp`,
    /// `INTO temp.x`, `INTO temp WHERE b`, and `INTO temp 1` at the `1`);
    /// `LOCAL` and `GLOBAL` likewise before `TEMPORARY` or `TEMP` (`INTO
    /// local`, `INTO local.x`; `INTO LOCAL x` at `x`, `INTO local table` at
    /// `table`). `TABLE` takes a name (`INTO TABLE temp x` at `x`). The
    /// persistence is `t` for the temporary forms, `u` for `UNLOGGED`, else
    /// `p`; gram.y's WARNING for `GLOBAL` changes no tree.
    fn read_into_clause(&mut self) -> Result<IntoClause> {
        let token = self.peek();
        let next = self.tokens.get(self.pos + 1);
        let name_next = next.is_some_and(|t| is_col_id(&t.kind) || is_keyword(t, PgToken::Table));
        let temp_next =
            next.is_some_and(|t| is_keyword(t, PgToken::Temp) || is_keyword(t, PgToken::Temporary));
        let persistence = match token {
            Some(t)
                if name_next
                    && (is_keyword(t, PgToken::Temp) || is_keyword(t, PgToken::Temporary)) =>
            {
                self.bump();
                "t"
            }
            Some(t) if name_next && is_keyword(t, PgToken::Unlogged) => {
                self.bump();
                "u"
            }
            Some(t)
                if temp_next
                    && (is_keyword(t, PgToken::Local) || is_keyword(t, PgToken::Global)) =>
            {
                self.pos += 2;
                "t"
            }
            _ => "p",
        };
        // `opt_table`, or `TABLE qualified_name`.
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Table)) {
            self.bump();
        }
        let rel = self.read_into_name(persistence)?;
        Ok(IntoClause {
            rel: Some(rel),
            on_commit: OnCommitAction::OncommitNoop.into(),
            ..IntoClause::default()
        })
    }

    /// `qualified_name: ColId | ColId indirection` at the cursor, as
    /// `makeRangeVarFromQualifiedName` builds it (at the first name, `inh`
    /// true): one name is the relation, two schema and relation, three
    /// catalog, schema and relation. The oracle: a token that is no `ColId`
    /// first is a syntax error at it (`INTO left`, `INTO select`, `INTO
    /// 'x'`, `INTO` at the end); after `.` any keyword is a name
    /// (`attr_name`: `INTO x.select`), and a token that is neither one nor
    /// `*` a syntax error at it (`INTO x.` at the end; `INTO x.1` is a
    /// number at `.1`). gram.y's actions check the whole `indirection`
    /// when its last element is read: with a `*` in it (`check_qualified_name`)
    /// a syntax error at the token after it (`INTO x.*` at the end,
    /// `INTO x.*.y`, `INTO x.* WHERE b` at `WHERE`), else more than three
    /// names is "improper qualified name (too many dotted names)" at the
    /// first, whatever follows (`INTO x.y.z.w 1`). A subscript is
    /// Unsupported at its `[`: an `a_expr` in it comes first.
    fn read_into_name(&mut self, persistence: &str) -> Result<RangeVar> {
        let first = self.peek();
        let Some(first) = first.filter(|t| is_col_id(&t.kind)) else {
            return Err(self.syntax(first));
        };
        let location = offset_i32(first.span.start)?;
        let mut names = vec![self.take_name(first)?];
        let mut star = false;
        loop {
            match self.peek() {
                Some(dot) if dot.kind == TokenKind::Dot => {
                    self.bump();
                    match self.peek() {
                        Some(t) if is_star(self.sql, t) => {
                            self.bump();
                            star = true;
                        }
                        Some(t) if is_col_label(&t.kind) => names.push(self.take_name(t)?),
                        other => return Err(self.syntax(other)),
                    }
                }
                Some(open) if open.kind == TokenKind::LBracket => {
                    return Err(self.unsupported(open, "token in an INTO name"));
                }
                _ => break,
            }
        }
        if star {
            return Err(self.syntax(self.peek()));
        }
        let mut names = names.into_iter();
        let (catalogname, schemaname, relname) =
            match (names.next(), names.next(), names.next(), names.next()) {
                (Some(rel), None, None, None) => (String::new(), String::new(), rel),
                (Some(schema), Some(rel), None, None) => (String::new(), schema, rel),
                (Some(catalog), Some(schema), Some(rel), None) => (catalog, schema, rel),
                (a, b, c, d) => {
                    let all: Vec<String> =
                        [a, b, c, d].into_iter().flatten().chain(names).collect();
                    return Err(Error::Syntax {
                        message: format!(
                            "improper qualified name (too many dotted names): {}",
                            all.join(".")
                        ),
                        offset: first.span.start,
                    });
                }
            };
        Ok(RangeVar {
            catalogname,
            schemaname,
            relname,
            inh: true,
            relpersistence: persistence.to_owned(),
            alias: None,
            location,
        })
    }
}

/// The state of a `simple_select` right after its `SELECT`.
fn start_simple_select<'a>() -> Box<SimpleSelect<'a>> {
    Box::new(SimpleSelect {
        phase: Phase::Begin,
        part: Part::Target,
        stage: Stage::Targets,
        after_all: false,
        target_needed: false,
        after_expr: false,
        distinct: None,
        with_clause: None,
        parenthesized: None,
        insert_source_outer: None,
        list: Vec::new(),
        location: 0,
        into: None,
        from: None,
        from_clause: Vec::new(),
        where_clause: None,
        group: Vec::new(),
        group_distinct: false,
        having: None,
        windows: Vec::new(),
        sets: Vec::new(),
        values: Vec::new(),
        row: Vec::new(),
        row_tallest: None,
        tallest: None,
        done: false,
        finished: false,
        error: None,
    })
}

/// `target_el: '*'` at `location`: a `ResTarget` over a `ColumnRef`
/// whose one field is an `A_Star`, both at `location` (-1 for `TABLE`).
#[inline(never)]
fn star_target(location: i32) -> Node {
    let star = ColumnRef {
        fields: vec![Node {
            node: Some(node::Node::AStar(AStar {})),
        }],
        location,
    };
    let target = ResTarget {
        name: String::new(),
        indirection: Vec::new(),
        val: Some(Box::new(Node {
            node: Some(node::Node::ColumnRef(star)),
        })),
        location,
    };
    Node {
        node: Some(node::Node::ResTarget(Box::new(target))),
    }
}

/// A VALUES row: a `List` of its items.
#[inline(never)]
fn values_row(items: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::List(List { items })),
    }
}

/// Whether `token` starts a `simple_select` that
/// [`Parser::read_simple_select`] reads: `SELECT`, `VALUES` or `TABLE`.
/// (After `(`, `VALUES` starts one only with `(` after it, which the
/// callers check: parser/sublink.rs's `starts_select`.)
pub(super) fn starts_simple_select(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Keyword {
            token: PgToken::Select | PgToken::Values | PgToken::Table,
            ..
        }
    )
}

/// A `GroupingSet` node.
#[inline(never)]
fn grouping_set(kind: GroupingSetKind, content: Vec<Node>, location: i32) -> Node {
    Node {
        node: Some(node::Node::GroupingSet(GroupingSet {
            kind: kind.into(),
            content,
            location,
        })),
    }
}

/// Clause tokens at the end of a FROM list. Its caller checks whether
/// ON or RETURNING belongs to the enclosing statement.
pub(super) fn is_select_clause(token: &Token) -> bool {
    matches!(token.kind, TokenKind::Keyword { token: id, .. }
        if SELECT_CLAUSES.contains(&id) || matches!(id, PgToken::On | PgToken::Returning))
}

/// A clause that can end an empty target list.
fn is_built_clause(token: &Token) -> bool {
    is_select_clause(token)
        && !is_keyword(token, PgToken::On)
        && !is_keyword(token, PgToken::Returning)
}

struct SelectLimits<'a> {
    at: &'a Token,
    offset: Option<(Box<Node>, &'a Token)>,
    count: Option<(Box<Node>, &'a Token)>,
    option: LimitOption,
    height: usize,
}

fn select_const(value: Option<i32>, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::AConst(AConst {
            val: value.map(|ival| a_const::Val::Ival(Integer { ival })),
            isnull: value.is_none(),
            location,
        })),
    })
}

fn count_keyword(token: &Token) -> bool {
    is_keyword(token, PgToken::Limit) || is_keyword(token, PgToken::Fetch)
}

fn limit_keyword(token: &Token) -> bool {
    count_keyword(token) || is_keyword(token, PgToken::Offset)
}

fn row_keyword(token: &Token) -> bool {
    is_keyword(token, PgToken::Row) || is_keyword(token, PgToken::Rows)
}

fn duplicate_option(name: &str, at: &Token) -> Error {
    Error::Syntax {
        message: format!("multiple {name} clauses not allowed"),
        offset: at.span.start,
    }
}

struct SetOp<'a> {
    at: &'a Token,
    op: SetOperation,
    all: bool,
    left: Box<SelectStmt>,
    height: usize,
}

fn set_operation(token: &Token) -> Option<SetOperation> {
    match token.kind {
        TokenKind::Keyword {
            token: PgToken::Union,
            ..
        } => Some(SetOperation::SetopUnion),
        TokenKind::Keyword {
            token: PgToken::Intersect,
            ..
        } => Some(SetOperation::SetopIntersect),
        TokenKind::Keyword {
            token: PgToken::Except,
            ..
        } => Some(SetOperation::SetopExcept),
        _ => None,
    }
}

pub(super) fn starts_select_tail(token: &Token) -> bool {
    matches!(token.kind, TokenKind::Keyword { token: id, .. } if AFTER_INNER_SELECT.contains(&id))
}

/// The keywords that start a clause after a `SELECT` target list:
/// `into_clause`, `from_clause`, `where_clause`, `group_clause`,
/// `having_clause`, `window_clause` (`simple_select`), a set operation
/// (`UNION`, `INTERSECT`, `EXCEPT`), and `opt_sort_clause`, `select_limit`
/// (`LIMIT`, `OFFSET`, `FETCH`) and `for_locking_clause`
/// (`select_no_parens`).
pub(super) const SELECT_CLAUSES: [PgToken; 14] = [
    PgToken::Into,
    PgToken::From,
    PgToken::Where,
    PgToken::GroupP,
    PgToken::Having,
    PgToken::Window,
    PgToken::Union,
    PgToken::Intersect,
    PgToken::Except,
    PgToken::Order,
    PgToken::Limit,
    PgToken::Offset,
    PgToken::Fetch,
    PgToken::For,
];

/// Keywords that follow no target expression pg-parser builds, so a
/// syntax error at the keyword whatever comes after it
/// ([`Parser::after_target`]; the correct prefix property, parser/expr.rs).
/// None is a `BareColLabel` or a clause keyword, and in gram.y each follows
/// only what a target here never ends in:
/// - `ARRAY`: a `SimpleTypename` with no bounds (a cast reads it);
/// - `CHAR`, `CHARACTER`: `NATIONAL`, first in a type (read as one);
/// - `PRECISION`: `DOUBLE`, likewise; `VARYING`: `BIT`, `CHAR`,
///   `CHARACTER`, `NCHAR` (`opt_varying`, read with the type);
/// - `YEAR`, `MONTH`, `DAY`, `HOUR`, `MINUTE`, `SECOND`, `TO`: `INTERVAL`
///   and its string (`opt_interval`, read with the type or literal), or
///   inside parentheses (`EXTRACT`, `SUBSTRING`, `OVERLAY`);
/// - `WITH_LA`, `WITHOUT_LA`: `opt_timezone`, after `TIME` or `TIMESTAMP`
///   (read with the type); `WITH_LA ORDINALITY` after a `FROM` function,
///   and `WITH_LA cte_list` at a statement's start;
/// - `FORMAT_LA`: `json_format_clause`, inside a JSON function's
///   parentheses, and `utility_option_name`;
/// - `FILTER`, `OVER`, `WITHIN`: a `func_application` (`func_expr`'s
///   `within_group_clause`, `filter_clause` and `over_clause`):
///   parser/func.rs reads each right after a call's `)` (M2e-3; `OVER`
///   is Unsupported there, a window is M3), so here none follows a call;
/// - `OVERLAPS`: a `row` (`ROW (...)` or `(a, b)`). Unreachable here:
///   parser/operators.rs reads it after every operand (M2e-7), and it is
///   the oracle's syntax error there unless the operand is a row;
/// - `WITH`, `ON`, `CREATE`, `GRANT`, `RETURNING`: other statements and
///   clauses only (`DISTINCT ON`, `JOIN ... ON`, `WITH CHECK OPTION`).
///
/// The oracle: `SELECT 1 day`, `SELECT 1::interval(1) year`,
/// `SELECT 1::interval month to day`, `SELECT 1::time with`,
/// `SELECT 1::int with time zone`, `SELECT 1 without time`,
/// `SELECT 1 format json`, `SELECT varchar varying 'x'`,
/// `SELECT interval(2) '1' day`, and the follow sweep.
const NEVER_AFTER_TARGET: [PgToken; 25] = [
    PgToken::Array,
    PgToken::CharP,
    PgToken::Character,
    PgToken::Create,
    PgToken::DayP,
    PgToken::Filter,
    PgToken::Grant,
    PgToken::HourP,
    PgToken::MinuteP,
    PgToken::MonthP,
    PgToken::On,
    PgToken::Over,
    PgToken::Overlaps,
    PgToken::Precision,
    PgToken::Returning,
    PgToken::SecondP,
    PgToken::To,
    PgToken::Varying,
    PgToken::With,
    PgToken::Within,
    PgToken::Without,
    PgToken::YearP,
    PgToken::WithLa,
    PgToken::WithoutLa,
    PgToken::FormatLa,
];

/// The `BARE_LABEL` operator keywords that the expression reader leaves
/// unread as a target's label when the target could end right after them
/// (parser/operators.rs, `label_follows`). After a clause's `a_expr`, where
/// no label is, each is the operator, and what follows it starts no
/// operand ([`Parser::after_clause_expr`]).
const LABEL_OPERATORS: [PgToken; 10] = [
    PgToken::And,
    PgToken::Or,
    PgToken::Is,
    PgToken::Like,
    PgToken::Ilike,
    PgToken::Similar,
    PgToken::Between,
    PgToken::InP,
    PgToken::Collate,
    PgToken::At,
];

/// The keywords that may continue an `a_expr`, so one may end a clause's
/// expression without an error of its own ([`Parser::after_clause_expr`]):
/// the [`LABEL_OPERATORS`], `ISNULL`, `NOTNULL`, `OPERATOR` and `NOT_LA`.
const CONTINUES_A_EXPR: [PgToken; 14] = [
    PgToken::And,
    PgToken::Or,
    PgToken::Is,
    PgToken::Like,
    PgToken::Ilike,
    PgToken::Similar,
    PgToken::Between,
    PgToken::InP,
    PgToken::Collate,
    PgToken::At,
    PgToken::Isnull,
    PgToken::Notnull,
    PgToken::Operator,
    PgToken::NotLa,
];

/// The `BARE_LABEL` keywords that gram.y lets follow an `a_expr` inside a
/// larger `a_expr` (see [`Parser::is_bare_label`]).
pub(super) fn continues_expression(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Keyword {
            token: PgToken::And
                | PgToken::Or
                | PgToken::Is
                | PgToken::At
                | PgToken::Between
                | PgToken::Collate
                | PgToken::InP
                | PgToken::Like
                | PgToken::Ilike
                | PgToken::Similar
                | PgToken::Operator,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::Error;

    /// Input the oracle rejects inside the seed grammar is a syntax error at
    /// the token PostgreSQL names (or at the end of input).
    #[test]
    fn seed_negatives_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT 1 AS", 11),
            ("SELECT 1 AS;", 11),
            ("SELECT 1 AS , 2", 12),
            ("SELECT 1 AS 2", 12),
            ("SELECT ,1", 7),
            ("SELECT 1,", 9),
            ("SELECT a, ;", 10),
            ("SELECT 1,,2", 9),
            ("SELECT 1 1", 9),
            ("SELECT a 1", 9),
            ("SELECT 1 a b", 11),
            ("SELECT 1 a 2", 11),
            ("SELECT 1 AS a b", 14),
            ("SELECT a, b c d", 14),
            ("SELECT 1; SELECT 2 3;", 19),
            ("SELECT ()", 8),
            ("SELECT (", 8),
            ("SELECT (1", 9),
            ("SELECT ((1)", 11),
            ("SELECT (1))", 10),
            ("SELECT 1)", 8),
            ("SELECT )", 7),
            ("SELECT 1, )", 10),
            ("SELECT 1 a)", 10),
            ("SELECT 1 AS a)", 13),
            ("SELECT (1 2)", 10),
            ("SELECT (1 a)", 10),
            ("SELECT (a b)", 10),
            ("SELECT (a 1)", 10),
            ("SELECT ((1) 2)", 12),
            ("SELECT (1) 2", 11),
            ("SELECT (1) a b", 13),
            ("SELECT (1) AS", 13),
            ("SELECT (,1)", 8),
            ("SELECT (;", 8),
            ("SELECT (1;", 9),
            ("SELECT (1);SELECT (2", 20),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// Keyword-name inputs the oracle rejects (corpus/negative/m2c), each a
    /// syntax error at the token PostgreSQL names.
    #[test]
    fn keyword_name_negatives_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT nulls first", 7),
            ("SELECT without time zone", 7),
            ("SELECT format json", 7),
            ("SELECT 1::a(format json)", 12),
            ("SELECT (nulls first)", 8),
            ("SELECT a, nulls first", 10),
            ("SELECT 1 nulls first", 9),
            ("SELECT 1 AS nulls first", 12),
            ("SELECT 1 AS +", 12),
            ("SELECT 1 AS (", 12),
            ("SELECT 1 from", 13),
            ("SELECT a from;", 13),
            ("SELECT abort 1", 13),
            ("SELECT 1 abort b", 15),
            ("SELECT abort abort 1", 19),
            ("SELECT 1 not b", 13),
            ("SELECT 1 AS from 'x'", 17),
            ("SELECT (abort b)", 14),
            ("SELECT default 'x'", 15),
            ("SELECT default $1", 15),
            ("SELECT 1::a(abort b)", 18),
            // M2c-12: nothing continues a labeled target or `*`; keywords
            // that start nothing; a clause keyword with nothing after it.
            ("SELECT 1 AS a AS b", 14),
            ("SELECT 1 abort abort", 15),
            ("SELECT * isnull", 9),
            ("SELECT and", 7),
            ("SELECT left", 11),
            ("SELECT left.a", 11),
            ("SELECT from", 11),
            ("SELECT from 'x'", 12),
            ("SELECT 1, from t", 10),
            ("SELECT 1 where", 14),
            ("SELECT 1 day", 9),
            ("SELECT 1 format json", 9),
            ("SELECT (*)", 8),
            ("SELECT a..b", 8),
            ("SELECT a]", 8),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// M3a-1: input the oracle rejects in or around a SELECT clause, each
    /// a syntax error at the token PostgreSQL names (dump-ast), at top
    /// level and in a subquery.
    #[test]
    fn clause_negatives_are_syntax_errors() {
        for (sql, offset) in [
            // Clause order, and a clause twice.
            ("SELECT a HAVING b WHERE c", 18),
            ("SELECT a WHERE b WHERE c", 17),
            ("SELECT a WHERE b INTO x", 17),
            ("SELECT a INTO x INTO y", 16),
            ("SELECT a GROUP BY a GROUP BY b", 20),
            ("SELECT a WHERE b GROUP BY c GROUP BY d", 28),
            ("SELECT a HAVING b HAVING c", 18),
            ("SELECT a WHERE b FROM t", 17),
            ("SELECT a GROUP BY a INTO x", 20),
            ("SELECT a GROUP BY a FROM t", 20),
            ("SELECT a HAVING b GROUP BY a", 18),
            ("SELECT a HAVING b FROM t", 18),
            ("SELECT INTO x a", 14),
            // A clause keyword that takes more, at the end.
            ("SELECT a WHERE b union", 22),
            ("SELECT a WHERE b order", 22),
            ("SELECT a WHERE b window", 23),
            ("SELECT ALL from", 15),
            ("SELECT ALL where", 16),
            // ALL, DISTINCT and DISTINCT ON.
            ("SELECT DISTINCT", 15),
            ("SELECT DISTINCT ;", 16),
            ("SELECT DISTINCT WHERE a", 16),
            ("SELECT DISTINCT ALL a", 16),
            ("SELECT DISTINCT DISTINCT a", 16),
            ("SELECT DISTINCT.a", 15),
            ("SELECT ALL ALL", 11),
            ("SELECT ALL ALL a", 11),
            ("SELECT ALL DISTINCT a", 11),
            ("SELECT ALL, a", 10),
            ("SELECT ALL.a", 10),
            ("SELECT DISTINCT ON", 18),
            ("SELECT DISTINCT ON.a", 18),
            ("SELECT DISTINCT ON a", 19),
            ("SELECT DISTINCT ON () a", 20),
            ("SELECT DISTINCT ON (a", 21),
            ("SELECT DISTINCT ON (a)", 22),
            ("SELECT DISTINCT ON ((a))", 24),
            ("SELECT DISTINCT ON (a) WHERE a", 23),
            ("SELECT DISTINCT ON (a) , b", 23),
            ("SELECT DISTINCT ON (a) all", 23),
            ("SELECT DISTINCT ON (a) from t", 23),
            ("SELECT DISTINCT ON (a b) a", 22),
            ("SELECT DISTINCT ON (a and) a", 25),
            ("SELECT DISTINCT ON (a and, b) a", 25),
            ("SELECT (SELECT DISTINCT)", 23),
            ("SELECT (SELECT DISTINCT ON (a))", 30),
            // WHERE and HAVING: no label, and what follows an a_expr.
            ("SELECT a WHERE b and", 20),
            ("SELECT a WHERE b and;", 20),
            ("SELECT a WHERE b and group by a", 21),
            ("SELECT a WHERE b is group by a", 20),
            ("SELECT a WHERE b and, c", 20),
            ("SELECT a WHERE b, c", 16),
            ("SELECT a WHERE b c", 17),
            ("SELECT a WHERE b abort", 17),
            ("SELECT a WHERE b operator", 25),
            ("SELECT a WHERE b operator z", 26),
            ("SELECT a WHERE b filter", 17),
            ("SELECT a WHERE b over", 17),
            ("SELECT a WHERE b within", 17),
            ("SELECT a WHERE b overlaps", 17),
            ("SELECT a WHERE variadic b", 15),
            ("SELECT DISTINCT ON (variadic) b", 20),
            ("SELECT a WHERE b 1", 17),
            ("SELECT a WHERE b )", 17),
            ("SELECT a WHERE b nulls first", 17),
            ("SELECT a WHERE b on", 17),
            ("SELECT a WHERE b day", 17),
            ("SELECT a WHERE b (", 18),
            ("SELECT a HAVING b and", 21),
            ("SELECT a HAVING b c", 18),
            ("SELECT (SELECT a WHERE b and)", 28),
            ("SELECT (SELECT a WHERE b;)", 24),
            ("SELECT (SELECT a WHERE)", 22),
            // GROUP BY and the grouping sets.
            ("SELECT a GROUP b", 15),
            ("SELECT a GROUP BY", 17),
            ("SELECT a GROUP BY ALL", 21),
            ("SELECT a GROUP BY DISTINCT", 26),
            ("SELECT a GROUP BY DISTINCT DISTINCT a", 27),
            ("SELECT a GROUP BY DISTINCT ALL a", 27),
            ("SELECT a GROUP BY a,", 20),
            ("SELECT a GROUP BY ,a", 18),
            ("SELECT a GROUP BY a DISTINCT", 20),
            ("SELECT a GROUP BY a nulls first", 20),
            ("SELECT a GROUP BY b and", 23),
            ("SELECT a GROUP BY b and, c", 23),
            ("SELECT a GROUP BY b and having c", 24),
            ("SELECT a GROUP BY b c", 20),
            ("SELECT a GROUP BY b abort", 20),
            ("SELECT a GROUP BY () + 1", 21),
            ("SELECT a GROUP BY () a", 21),
            ("SELECT a GROUP BY ()::int", 20),
            ("SELECT a GROUP BY (())", 20),
            ("SELECT a GROUP BY ((), a)", 20),
            ("SELECT a GROUP BY ROLLUP ()", 26),
            ("SELECT a GROUP BY ROLLUP (())", 27),
            ("SELECT a GROUP BY ROLLUP a", 25),
            ("SELECT a GROUP BY ROLLUP (a", 27),
            ("SELECT a GROUP BY ROLLUP (a,", 28),
            ("SELECT a GROUP BY ROLLUP (a b)", 28),
            ("SELECT a GROUP BY ROLLUP (a and)", 31),
            ("SELECT a GROUP BY ROLLUP (a and, b)", 31),
            ("SELECT a GROUP BY ROLLUP (a)[1]", 28),
            ("SELECT a GROUP BY ROLLUP (a) b", 29),
            ("SELECT a GROUP BY ROLLUP (a) and", 29),
            ("SELECT a GROUP BY rollup(a) is null", 28),
            ("SELECT a GROUP BY rollup(a).b", 27),
            ("SELECT a GROUP BY cube(a) + 1", 26),
            ("SELECT a GROUP BY cube(a)::int", 25),
            ("SELECT a GROUP BY CUBE ()", 24),
            ("SELECT a GROUP BY CUBE (GROUPING SETS (a))", 33),
            ("SELECT a GROUP BY grouping sets", 31),
            ("SELECT a GROUP BY GROUPING SETS a", 32),
            ("SELECT a GROUP BY GROUPING SETS ()", 33),
            ("SELECT a GROUP BY GROUPING SETS (a,)", 35),
            ("SELECT a GROUP BY GROUPING SETS (a and)", 38),
            ("SELECT a GROUP BY GROUPING SETS (a and, b)", 38),
            ("SELECT (SELECT a GROUP BY)", 25),
            ("SELECT (SELECT a GROUP BY b and)", 31),
            // INTO and its table name.
            ("SELECT a INTO", 13),
            ("SELECT a INTO TABLE", 19),
            ("SELECT a INTO TEMP TABLE", 24),
            ("SELECT a INTO TABLE temp x", 25),
            ("SELECT a INTO LOCAL x", 20),
            ("SELECT a INTO GLOBAL x", 21),
            ("SELECT a INTO local temp", 24),
            ("SELECT a INTO local table", 20),
            ("SELECT a INTO temp 1", 19),
            ("SELECT a INTO temp left", 19),
            ("SELECT a INTO left", 14),
            ("SELECT a INTO select", 14),
            ("SELECT a INTO 'x'", 14),
            ("SELECT a INTO x y", 16),
            ("SELECT a INTO x, y", 15),
            ("SELECT a INTO x and", 16),
            ("SELECT a INTO x.", 16),
            ("SELECT a INTO x.1", 15),
            ("SELECT a INTO x.*", 17),
            ("SELECT a INTO x.*.y", 19),
            ("SELECT a INTO x.*  WHERE b", 19),
            ("SELECT (SELECT a INTO)", 21),
            ("SELECT (SELECT a INTO x y)", 24),
            // JSON_ARRAY's query: FORMAT and RETURNING end it.
            ("SELECT json_array(select a where b and format json)", 39),
            ("SELECT json_array(select a where b and returning text)", 39),
            (
                "SELECT json_array(select a group by b and returning text)",
                42,
            ),
            ("SELECT json_array(select a group by b, returning text)", 39),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// gram.y's `makeRangeVarFromQualifiedName`: more than three names is
    /// its error at the first, whatever follows (the oracle).
    #[test]
    fn an_into_name_of_four_parts_is_the_actions_error() {
        for (sql, offset, names) in [
            ("SELECT a INTO x.y.z.w", 14, "x.y.z.w"),
            ("SELECT a INTO x.y.z.w 1", 14, "x.y.z.w"),
            ("SELECT a INTO x.y.z.w.v", 14, "x.y.z.w.v"),
            ("SELECT (SELECT a INTO x.y.z.w)", 22, "x.y.z.w"),
        ] {
            let message = format!("improper qualified name (too many dotted names): {names}");
            assert_eq!(parse(sql), Err(Error::Syntax { message, offset }), "{sql}");
        }
    }

    /// Qualified-name indirection remains unsupported.
    #[test]
    fn unbuilt_qualified_names_are_unsupported() {
        for (sql, offset) in [("SELECT a INTO x[1]", 15), ("TABLE t.*", 8)] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// M3a-5: input the oracle rejects in or after a VALUES list or TABLE,
    /// each a syntax error at the token PostgreSQL names (dump-ast), as a
    /// statement and in a subquery.
    #[test]
    fn values_and_table_negatives_are_syntax_errors() {
        for (sql, offset) in [
            // values_clause: rows of `'(' expr_list ')'`.
            ("VALUES ()", 8),
            ("VALUES", 6),
            ("VALUES;", 6),
            ("VALUES 1", 7),
            ("VALUES (1),", 11),
            ("VALUES (1), 2", 12),
            ("VALUES (1) (2)", 11),
            ("VALUES (1,)", 10),
            ("VALUES (,1)", 8),
            ("VALUES (1", 9),
            ("VALUES (1 2)", 10),
            ("VALUES (1 and)", 13),
            ("VALUES (1 and, 2)", 13),
            ("VALUES (1 and where)", 14),
            ("VALUES (1 AS a)", 10),
            ("VALUES (select)", 8),
            ("VALUES (all)", 8),
            ("VALUES (*)", 8),
            ("VALUES (variadic a)", 8),
            ("VALUES ROW(1)", 7),
            ("VALUES (1)[1]", 10),
            ("VALUES (1))", 10),
            // A values_clause is a whole simple_select: none of its
            // clauses follows, no alias, no label.
            ("VALUES (1) WHERE a", 11),
            ("VALUES (1) WINDOW w AS ()", 11),
            ("VALUES (1) INTO x", 11),
            ("VALUES (1) FROM t", 11),
            ("VALUES (1) GROUP BY a", 11),
            ("VALUES (1) HAVING a", 11),
            ("VALUES (1) union", 16),
            ("VALUES (1) order", 16),
            ("VALUES (1) AS x", 11),
            ("VALUES (1) x", 11),
            ("VALUES (1) and", 11),
            ("VALUES (1) is", 11),
            // TABLE relation_expr.
            ("TABLE", 5),
            ("TABLE t x", 8),
            ("TABLE t AS x", 8),
            ("TABLE ONLY", 10),
            ("TABLE ONLY (t", 13),
            ("TABLE ONLY (t) *", 15),
            ("TABLE ONLY t *", 13),
            ("TABLE t * *", 10),
            ("TABLE (t)", 6),
            ("TABLE t.", 8),
            ("TABLE select", 6),
            ("TABLE left", 6),
            ("TABLE current_date", 6),
            ("TABLE f(1)", 7),
            ("TABLE t WHERE a", 8),
            ("TABLE t WINDOW w AS ()", 8),
            ("TABLE t, u", 7),
            ("TABLE t TABLESAMPLE system (1)", 8),
            ("TABLE t JOIN u ON true", 8),
            // In a subquery, its `)` for the end of the statement.
            ("SELECT (TABLE t x)", 16),
            ("SELECT (VALUES (1) x)", 19),
            ("SELECT (VALUES (1 and))", 21),
            ("SELECT (VALUES (1) WHERE a)", 19),
            ("SELECT (VALUES (1)", 18),
            ("SELECT (VALUES (1),)", 19),
            ("SELECT EXISTS (values)", 21),
            ("SELECT * FROM (VALUES (1) WHERE a) s", 26),
            ("SELECT * FROM LATERAL (values) s", 29),
            ("SELECT a IN (VALUES ())", 21),
            ("SELECT a IN (values (1), 2)", 25),
            ("SELECT ARRAY(TABLE t *, u)", 22),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
        let message = "improper qualified name (too many dotted names): t.u.v.w".to_owned();
        assert_eq!(
            parse("TABLE t.u.v.w"),
            Err(Error::Syntax { message, offset: 6 })
        );
    }

    /// The trees the mutants named in M3a-5's check change: VALUES keeps
    /// its rows in order, each a `List` of its items in order, ragged rows
    /// as written (an analysis error, not the grammar's); TABLE is
    /// `SELECT * FROM` its relation, `inh` false only after ONLY.
    #[test]
    fn values_rows_and_table_keep_their_shape() {
        use crate::protobuf::{node::Node as N, Node};
        let select = |sql: &str| {
            let tree = parse(sql).expect(sql);
            let stmt = tree.protobuf.stmts[0].stmt.clone().expect("a statement");
            match stmt.node {
                Some(N::SelectStmt(select)) => select,
                other => panic!("{sql}: {other:?}"),
            }
        };
        let ival = |node: &Node| match &node.node {
            Some(N::AConst(c)) => match &c.val {
                Some(crate::protobuf::a_const::Val::Ival(i)) => i.ival,
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        let rows = |sql: &str| -> Vec<Vec<i32>> {
            select(sql)
                .values_lists
                .iter()
                .map(|row| match &row.node {
                    Some(N::List(list)) => list.items.iter().map(ival).collect(),
                    other => panic!("{sql}: {other:?}"),
                })
                .collect()
        };
        assert_eq!(rows("VALUES (1, 2), (3, 4)"), vec![vec![1, 2], vec![3, 4]]);
        assert_eq!(
            rows("VALUES (1), (2, 3), (4, 5, 6)"),
            vec![vec![1], vec![2, 3], vec![4, 5, 6]]
        );
        let values = select("VALUES (DEFAULT)");
        assert!(values.target_list.is_empty() && values.from_clause.is_empty());
        let Some(N::List(row)) = &values.values_lists[0].node else {
            panic!("{values:?}");
        };
        assert!(matches!(row.items[0].node, Some(N::SetToDefault(_))));
        for (sql, inh, location) in [
            ("TABLE t", true, 6),
            ("TABLE t *", true, 6),
            ("TABLE s.t", true, 6),
            ("TABLE ONLY t", false, 11),
            ("TABLE ONLY (t)", false, 12),
        ] {
            let table = select(sql);
            assert!(table.values_lists.is_empty(), "{sql}");
            let [target] = table.target_list.as_slice() else {
                panic!("{sql}: {:?}", table.target_list);
            };
            let Some(N::ResTarget(target)) = &target.node else {
                panic!("{sql}: {target:?}");
            };
            assert_eq!(target.location, -1, "{sql}");
            let Some(N::ColumnRef(star)) = target.val.as_deref().and_then(|v| v.node.as_ref())
            else {
                panic!("{sql}: {target:?}");
            };
            assert_eq!(star.location, -1, "{sql}");
            assert!(matches!(star.fields[0].node, Some(N::AStar(_))), "{sql}");
            let [relation] = table.from_clause.as_slice() else {
                panic!("{sql}: {:?}", table.from_clause);
            };
            let Some(N::RangeVar(relation)) = &relation.node else {
                panic!("{sql}: {relation:?}");
            };
            assert_eq!(relation.relname, "t", "{sql}");
            assert_eq!(relation.inh, inh, "{sql}");
            assert_eq!(relation.location, location, "{sql}");
            assert!(relation.alias.is_none(), "{sql}");
        }
    }

    fn limit(sql: &str, max_depth: usize) -> Option<usize> {
        match parse_with_options(sql, ParserOptions { max_depth }) {
            Err(Error::RecursionLimit { offset, .. }) => Some(offset),
            Ok(_) => None,
            other => panic!("{sql} (max_depth {max_depth}): {other:?}"),
        }
    }

    /// The `(` of DISTINCT ON, ROLLUP, CUBE and GROUPING SETS each open a
    /// nesting level; a GroupingSet is one node higher than its tallest
    /// item (RecursionLimit at its keyword past `max_depth`); a SelectStmt
    /// one higher than its tallest clause, so a subquery's SubLink is
    /// bounded by its WHERE too.
    #[test]
    fn clauses_are_bounded_by_max_depth() {
        let sets = "SELECT a GROUP BY GROUPING SETS (GROUPING SETS (a))";
        assert_eq!(limit(sets, 1), Some(47));
        assert_eq!(limit(sets, 2), None);
        let tall = "SELECT a GROUP BY GROUPING SETS (GROUPING SETS (a + 1))";
        assert_eq!(limit(tall, 2), Some(18));
        assert_eq!(limit(tall, 3), None);
        assert_eq!(limit("SELECT a GROUP BY ROLLUP ((a))", 1), Some(26));
        assert_eq!(limit("SELECT a GROUP BY ROLLUP ((a))", 2), None);
        assert_eq!(limit("SELECT DISTINCT ON ((a)) a", 1), Some(20));
        assert_eq!(limit("SELECT DISTINCT ON ((a)) a", 2), None);
        assert_eq!(limit("SELECT (SELECT a WHERE b + 1)", 2), Some(7));
        assert_eq!(limit("SELECT (SELECT a WHERE b + 1)", 3), None);
        assert_eq!(limit("SELECT (SELECT GROUP BY ROLLUP (a))", 2), Some(31));
        assert_eq!(limit("SELECT (SELECT GROUP BY ROLLUP (a))", 3), None);
        // Siblings do not add up.
        let wide = "SELECT a GROUP BY ROLLUP (a), CUBE (b), GROUPING SETS (c)";
        assert_eq!(limit(wide, 1), None);
    }

    /// M3a-5: a VALUES row's `(` opens a nesting level; a row is a `List`
    /// one node higher than its tallest item, the SelectStmt one higher
    /// than its tallest row, so `(VALUES (1))` is a SubLink three nodes
    /// high. A TABLE SelectStmt is two high (its ResTarget over the star).
    /// Rows are siblings: their heights do not add up.
    #[test]
    fn values_and_table_are_bounded_by_max_depth() {
        assert_eq!(limit("VALUES ((1))", 1), Some(8));
        assert_eq!(limit("VALUES ((1))", 2), None);
        assert_eq!(limit("VALUES (1), ((1)), (2)", 1), Some(13));
        assert_eq!(limit("VALUES (1), ((1)), (2)", 2), None);
        assert_eq!(limit("SELECT (VALUES (1))", 2), Some(15));
        assert_eq!(limit("SELECT (VALUES (1))", 3), None);
        assert_eq!(limit("SELECT (VALUES (1 + 1))", 3), Some(7));
        assert_eq!(limit("SELECT (VALUES (1 + 1))", 4), None);
        assert_eq!(limit("SELECT (TABLE t)", 2), Some(7));
        assert_eq!(limit("SELECT (TABLE t)", 3), None);
        assert_eq!(limit("SELECT * FROM (VALUES (1)) s", 2), Some(14));
        assert_eq!(limit("SELECT * FROM (VALUES (1)) s", 3), None);
    }

    /// The trees that the mutants named in M3a-1's check change: DISTINCT
    /// ON keeps its list (plain DISTINCT is one empty node), and a GROUPING
    /// SETS inside another stays nested.
    #[test]
    fn distinct_on_and_nested_grouping_sets_keep_their_shape() {
        use crate::protobuf::{node::Node as N, GroupingSetKind};
        let select = |sql: &str| {
            let tree = parse(sql).expect(sql);
            let stmt = tree.protobuf.stmts[0].stmt.clone().expect("a statement");
            match stmt.node {
                Some(N::SelectStmt(select)) => select,
                other => panic!("{sql}: {other:?}"),
            }
        };
        let on = select("SELECT DISTINCT ON (a, b) c");
        assert_eq!(on.distinct_clause.len(), 2);
        assert!(matches!(on.distinct_clause[0].node, Some(N::ColumnRef(_))));
        let plain = select("SELECT DISTINCT c");
        assert_eq!(
            plain.distinct_clause,
            vec![crate::protobuf::Node { node: None }]
        );
        let nested = select("SELECT a GROUP BY GROUPING SETS (GROUPING SETS (b), c)");
        let Some(N::GroupingSet(outer)) = &nested.group_clause[0].node else {
            panic!("{:?}", nested.group_clause);
        };
        assert_eq!(outer.kind(), GroupingSetKind::GroupingSetSets);
        assert_eq!(outer.content.len(), 2);
        let Some(N::GroupingSet(inner)) = &outer.content[0].node else {
            panic!("{:?}", outer.content);
        };
        assert_eq!(inner.kind(), GroupingSetKind::GroupingSetSets);
        assert_eq!(inner.location, 33);
        assert!(matches!(outer.content[1].node, Some(N::ColumnRef(_))));
    }

    /// The variable that makes [`clause_stack_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_SELECT_STACK_CASE";

    /// The nesting shapes of the measurement, one level each:
    /// - `paren`: `SELECT ((1))`, the expression path's baseline;
    /// - `scalar`: `SELECT (SELECT (SELECT 1))`;
    /// - `where`, `having`, `group`: a subquery in the WHERE, HAVING or
    ///   GROUP BY of a subquery;
    /// - `distinct_on`: a subquery in the DISTINCT ON of a subquery;
    /// - `sets`: `GROUPING SETS (GROUPING SETS (a))`, read with no
    ///   recursion: only the drop recurses;
    /// - `values` (M3a-5): `VALUES ((VALUES ((VALUES (1)))))`, a scalar
    ///   subquery in a VALUES item: two nesting levels a level (the
    ///   subquery's `(` and the row's).
    const SHAPES: [&str; 8] = [
        "paren",
        "scalar",
        "where",
        "having",
        "group",
        "distinct_on",
        "sets",
        "values",
    ];

    /// `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        match shape {
            "paren" => format!("SELECT {}", nest("(", "1", ")")),
            "scalar" => format!("SELECT {}", nest("(SELECT ", "1", ")")),
            "where" => format!("SELECT {}", nest("(SELECT a WHERE ", "1", ")")),
            "having" => format!("SELECT {}", nest("(SELECT a HAVING ", "1", ")")),
            "group" => format!("SELECT {}", nest("(SELECT a GROUP BY ", "1", ")")),
            "distinct_on" => format!("SELECT {}", nest("(SELECT DISTINCT ON (", "1", ") a)")),
            "sets" => format!("SELECT a GROUP BY {}", nest("GROUPING SETS (", "a", ")")),
            "values" => format!("VALUES ({})", nest("(VALUES (", "1", "))")),
            // Not a nesting: `levels` rows of one VALUES list, read
            // iteratively ([`a_long_values_list_is_flat`]).
            "rows" => format!("VALUES (1){}", ", (1)".repeat(levels.saturating_sub(1))),
            other => panic!("shape {other:?}"),
        }
    }

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set to
    /// `"<shape> <levels> <max_depth>"`, parse that case and drop its
    /// result on a 256 KiB thread, and print the outcome. Without it (a
    /// normal test run) it does nothing.
    #[test]
    fn clause_stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let fields: Vec<&str> = case.split(' ').collect();
        let [shape, levels, max_depth] = fields.as_slice() else {
            panic!("case {case:?}");
        };
        let sql = nested(shape, levels.parse().expect("levels"));
        let max_depth: usize = max_depth.parse().expect("max_depth");
        let outcome = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(
                move || match parse_with_options(&sql, ParserOptions { max_depth }) {
                    Ok(_) => "Ok".to_owned(),
                    Err(e) => format!("{e:?}"),
                },
            )
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked");
        println!("OUTCOME {outcome}");
    }

    /// Run one case in a child process (this test binary, running only
    /// [`clause_stack_child`]): `Some` outcome, or `None` if the child
    /// died, which is a stack overflow.
    fn outcome_in_child(shape: &str, levels: usize, max_depth: usize) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::select::tests::clause_stack_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STACK_CASE, format!("{shape} {levels} {max_depth}"))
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

    /// The deepest nesting of each shape that the default bound lets
    /// parse (found on the test's own thread), then that nesting, one more
    /// level, and 10^5 levels, each parsed and dropped on a 256 KiB debug
    /// thread in a child process: `Ok`, then RecursionLimit twice. A
    /// subquery level is two or three nodes high (its SubLink, its
    /// SelectStmt, and a ResTarget for `scalar`), so the tree bound stops
    /// those before 256 open levels.
    #[test]
    fn deep_clause_nesting_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for shape in SHAPES {
            let fits = |n: usize| parse(&nested(shape, n)).is_ok();
            let deepest = (1..=max)
                .take_while(|&n| fits(n))
                .last()
                .expect("one level parses");
            assert!(deepest >= 80, "{shape}: only {deepest} levels parse");
            println!("AT BOUND {shape} {deepest} levels");
            for levels in [deepest, deepest + 1, 100_000] {
                let outcome = outcome_in_child(shape, levels, max)
                    .unwrap_or_else(|| panic!("{shape} x{levels}: the child overflowed its stack"));
                if levels == deepest {
                    assert_eq!(outcome, "Ok", "{shape} x{levels}");
                } else {
                    assert!(
                        outcome.starts_with("RecursionLimit { limit: 256,"),
                        "{shape} x{levels}: {outcome}"
                    );
                }
            }
        }
    }

    /// M3a-5: 10^5 rows of one VALUES list parse and drop on a 256 KiB
    /// debug thread at the default bound: rows are read in a loop and
    /// kept in one `Vec`, so neither the parse nor the drop recurses per
    /// row.
    #[test]
    fn a_long_values_list_is_flat() {
        let max = ParserOptions::default().max_depth;
        let outcome =
            outcome_in_child("rows", 100_000, max).expect("the child overflowed its stack");
        assert_eq!(outcome, "Ok");
    }

    /// The deepest nesting of each shape that parses and drops on a
    /// 256 KiB debug thread with the depth bound lifted, bisected, one
    /// child process per probe. A measurement, not a check: run it with
    /// `cargo test -p pg-parser --lib select::tests::deepest -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; prints the deepest nesting per shape"]
    fn deepest_clause_nesting_on_a_small_stack() {
        for shape in SHAPES {
            let (mut ok, mut dead) = (1, 65_536);
            while dead - ok > 1 {
                let mid = (ok + dead) / 2;
                match outcome_in_child(shape, mid, usize::MAX).as_deref() {
                    Some("Ok") => ok = mid,
                    None => dead = mid,
                    Some(other) => panic!("{shape} x{mid}: {other}"),
                }
            }
            let bytes = 256 * 1024 / ok;
            println!("DEEPEST {shape} {ok} levels ({bytes} bytes a level at most)");
        }
    }
}
