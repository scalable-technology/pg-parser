//! Arrays and rows (M2e-7): c_expr's `ARRAY array_expr`
//! (third_party/postgresql/gram.y line 15445; `array_expr`,
//! `array_expr_list`, lines 16576 and 16590), `explicit_row`
//! (`ROW (expr_list)`, c_expr line 15453, rule line 16455), `implicit_row`
//! (`(expr_list , a_expr)`, c_expr line 15464, rule line 16459), and
//! a_expr's `row OVERLAPS row` (line 14990; `row`, line 16450).
//!
//! **Routes.** parser/expr.rs sends `ARRAY` (with no `(` after it: `ARRAY (`
//! is a subquery, parser/sublink.rs) and `ROW (` here
//! ([`Parser::parse_array_or_row`]), and the `,` after the first element of
//! a parenthesis ([`Parser::close_paren_or_row`]). parser/operators.rs reads
//! `OVERLAPS` after a row and the row after it
//! ([`Parser::parse_overlaps_row`], [`Parser::overlaps_call`]).
//!
//! **The trees** (the oracle's dump): `makeAArrayExpr(list, @1)`, the
//! outermost one at `ARRAY`, an inner one at its `[`; a `RowExpr` with
//! `row_format` `COERCE_EXPLICIT_CALL` at `ROW` or `COERCE_IMPLICIT_CAST` at
//! its `(`; `makeFuncCall(SystemFuncName("overlaps"), list_concat($1, $3),
//! COERCE_SQL_SYNTAX, @2)`.
//!
//! **What may follow.** An array and a row are c_exprs with no
//! indirection, so `[` and `.` after one are the oracle's syntax error
//! (`SELECT ARRAY[a][1]`, `SELECT ROW(1).a`, `SELECT (1, 2)[1]`); `::`
//! casts it (`ROW(1)::t`, `ARRAY[1]::int[]`); `(ARRAY[1])[1]` is a
//! parenthesis's subscript. A BETWEEN's lower bound (gram.y's `b_expr`)
//! takes each, since each is a c_expr (`x BETWEEN (1, 2) AND y`).
//!
//! **Depth and height.** Each `[` and `(` opens a nesting level
//! ([`Parser::enter`]), closed at its `]` or `)`: an inner `[` too, though
//! it is read with no recursion. Each `A_ArrayExpr` (an inner one too) and
//! `RowExpr` is one node higher than its tallest element, and an empty one
//! is a leaf; one higher than `max_depth` is RecursionLimit at its `[` or
//! `(`. The OVERLAPS `FuncCall` takes the rows' elements, so it is as high
//! as the taller row, which is within the bound.
//!
//! **Stack.** Elements iterate: a list is read by one loop, whose frame
//! holds only a `Box` of the state ([`List`], on the heap) and one element,
//! as [`Parser::parse_typecasts`] reads type modifiers. An element is a
//! [`Parser::parse_expr`]; nested brackets (`[[...]]`) are levels of the
//! state, read in the same loop with no recursion. The work is in
//! [`Parser::list_step`], [`Parser::push_element`] and
//! [`Parser::finish_list`], which are never on the recursion, and the nodes
//! are built there.
//!
//! Measured (M2e-7, debug build, aarch64 macOS): the deepest nesting that
//! parses and drops on a 256 KiB thread with the depth bound lifted, one
//! child process per probe (`deepest_nesting_on_a_small_stack`, ignored by
//! default): 360 `(` levels (369 at the base: `parse_paren_expr` passes its
//! `(` on, 16 bytes a level), 309 for `ARRAY[ARRAY[...]]` and
//! `ROW(ROW(...))` (848 bytes a level), 808 for `ARRAY[[[...]]]` (no
//! recursion; the drop is the limit), 276 for `(1, (1, ...))` (949 bytes),
//! 360 for `((1, 1), 1)` (through `parse_paren_expr`, as a `(` is) and 278
//! for `(1, 2) OVERLAPS (1, (1, 2) OVERLAPS (...))` (942 bytes: the right
//! row is read from [`Parser::operator_step`]'s frame, parser/operators.rs).
//! Each is under the 1000 bytes a level that `max_depth` (256) levels allow
//! on 256 KiB, so each opens one level.

use super::expr::ends_expression;
use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AArrayExpr, CoercionForm, FuncCall, Node, RowExpr, String as PgString, Token as PgToken,
};

/// What a [`List`] reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `ARRAY '[' ... ']'`, with nested `[` levels.
    Array,
    /// `ROW '(' ... ')'`: zero or more elements.
    Row,
    /// `'(' expr_list ',' a_expr ')'`: two or more elements.
    Implicit,
}

/// Where a [`List`] is between its tokens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// Right after a `[` or `(`.
    Open,
    /// After an element (or an inner array).
    Element,
    /// After a `,`.
    Comma,
}

/// One open `[` or `(` of a [`List`].
struct Level {
    /// The elements read so far.
    elements: Vec<Node>,
    /// The height of the tallest element ([`Parser::height`]).
    tallest: usize,
    /// The byte offset of its `[` or `(`: where its RecursionLimit is.
    open: usize,
    /// The node's location: `ARRAY`, `ROW`, or the `[` or `(` itself.
    location: i32,
    /// An array level whose elements are arrays (`array_expr_list`): its
    /// first token was `[`.
    arrays: bool,
}

/// The state of one array or row, on the heap.
struct List {
    shape: Shape,
    /// The open levels, the outermost first; a row has one.
    levels: Vec<Level>,
    expect: Expect,
    /// The node, and its height, once its last level closed.
    done: Option<(Box<Node>, usize)>,
    /// The error that ended the list, once one happened.
    error: Option<Error>,
    /// No list: a parenthesis, which takes indirection
    /// ([`Parser::close_paren_or_row`]).
    paren: bool,
}

impl List {
    fn new(shape: Shape, expect: Expect) -> Box<Self> {
        Box::new(List {
            shape,
            levels: Vec::new(),
            expect,
            done: None,
            error: None,
            paren: false,
        })
    }
}

/// `"wrong number of parameters on <side> side of OVERLAPS expression"`, the
/// error of gram.y's `row OVERLAPS row` action, at the row's first token
/// (`parser_errposition(@1)`, `(@3)`).
fn overlaps_arity(side: &str, location: i32) -> Error {
    Error::Syntax {
        message: format!("wrong number of parameters on {side} side of OVERLAPS expression"),
        offset: usize::try_from(location).unwrap_or_default(),
    }
}

impl Parser<'_> {
    /// The `ARRAY array_expr` or `ROW (expr_list)` at the cursor
    /// (parser/expr.rs routes each here), then any number of `:: Typename`.
    ///
    /// `ARRAY` with anything but `[` after it is the syntax error at that
    /// token ([`Parser::expression_start_error`]'s rule: `SELECT array 'x'`;
    /// `ARRAY (` is a subquery and never gets here).
    #[inline(never)]
    pub(super) fn parse_array_or_row(&mut self) -> Result<Box<Node>> {
        let mut list = self.open_c_expr_list();
        while self.list_step(&mut list) {
            let element = self.parse_expr();
            self.push_element(&mut list, element);
        }
        match self.finish_list(&mut list, true) {
            Ok(node) => self.parse_typecasts(node),
            Err(e) => Err(e),
        }
    }

    /// After the first expression `first` inside the parenthesis whose `(`
    /// is `open` ([`Parser::parse_paren_expr`]; [`Parser::height`] is its
    /// height): `,` and the implicit row `'(' expr_list ',' a_expr ')'`,
    /// else [`Parser::close_paren`]'s `)` or error. The caller reads the
    /// casts after it.
    ///
    /// **Stack.** This frame is on the recursion of a row nested in a row's
    /// last element (`(1, (1, ...))`), so it holds only the loop: the choice
    /// is in [`Parser::continue_implicit_row`], and `parse_paren_expr` only
    /// calls this.
    #[inline(never)]
    pub(super) fn close_paren_or_row(
        &mut self,
        open: &Token,
        first: Box<Node>,
    ) -> Result<Box<Node>> {
        let mut list = self.continue_implicit_row(open, first);
        while self.list_step(&mut list) {
            let element = self.parse_expr();
            self.push_element(&mut list, element);
        }
        self.finish_list(&mut list, true)
    }

    /// The `row` after `OVERLAPS` (the cursor is past it): `ROW '('
    /// expr_list ')'`, `ROW '(' ')'` or `'(' expr_list ',' a_expr ')'`, as
    /// it is: what follows it follows the OVERLAPS form
    /// (parser/operators.rs). Anything else is the oracle's syntax error at
    /// its first token that no `row` has there (`OVERLAPS c` at `c`,
    /// `OVERLAPS ROW x` at `x`, `OVERLAPS (c)` and `OVERLAPS ((c, d))` at
    /// the `)`).
    #[inline(never)]
    pub(super) fn parse_overlaps_row(&mut self) -> Result<Box<Node>> {
        let mut list = self.open_overlaps_row();
        while self.list_step(&mut list) {
            let element = self.parse_expr();
            self.push_element(&mut list, element);
        }
        self.finish_list(&mut list, false)
    }

    /// Whether `operand`, which the operator loop read from token `start`
    /// on, is a `row` that `OVERLAPS` may follow: a `RowExpr` that starts
    /// at that token. A row in parentheses (`((a, b))`, `(ROW(a, b))`) is
    /// the same node with no parentheses around its location, and a cast
    /// or another form over a row is no `RowExpr`: the oracle rejects
    /// each at `OVERLAPS`.
    pub(super) fn is_row(&self, operand: &Node, start: usize) -> bool {
        let Some(node::Node::RowExpr(row)) = &operand.node else {
            return false;
        };
        self.tokens
            .get(start)
            .is_some_and(|t| offset_i32(t.span.start).is_ok_and(|at| at == row.location))
    }

    /// `row OVERLAPS row`, the rows `left` and `right` and the `OVERLAPS`
    /// at byte `at`, and its height. gram.y's action checks the left row,
    /// then the right one, for exactly two elements ([`overlaps_arity`]),
    /// then makes the call over the four.
    #[inline(never)]
    pub(super) fn overlaps_call(
        &self,
        (left, left_height): (Box<Node>, usize),
        (right, right_height): (Box<Node>, usize),
        at: usize,
    ) -> Result<(Box<Node>, usize)> {
        let (Some(node::Node::RowExpr(left)), Some(node::Node::RowExpr(right))) =
            (left.node, right.node)
        else {
            return Err(internal(at, "OVERLAPS without a row on each side"));
        };
        if left.args.len() != 2 {
            return Err(overlaps_arity("left", left.location));
        }
        if right.args.len() != 2 {
            return Err(overlaps_arity("right", right.location));
        }
        let mut args = left.args;
        args.extend(right.args);
        let name = |sval: &str| Node {
            node: Some(node::Node::String(PgString {
                sval: sval.to_owned(),
            })),
        };
        let call = node::Node::FuncCall(Box::new(FuncCall {
            funcname: vec![name("pg_catalog"), name("overlaps")],
            args,
            funcformat: CoercionForm::CoerceSqlSyntax.into(),
            location: offset_i32(at)?,
            ..FuncCall::default()
        }));
        // Each row is one node higher than its elements, as the call is.
        Ok((
            Box::new(Node { node: Some(call) }),
            left_height.max(right_height),
        ))
    }

    /// Whether `,` is at the cursor: a `bool` from its own frame, for the
    /// frame of [`Parser::close_paren_or_row`].
    #[inline(never)]
    fn at_comma(&self) -> bool {
        self.peek().is_some_and(|t| t.kind == TokenKind::Comma)
    }

    /// The state of the `ARRAY [` or `ROW (` at the cursor, its first level
    /// open.
    #[inline(never)]
    fn open_c_expr_list(&mut self) -> Box<List> {
        let mut list = List::new(Shape::Row, Expect::Open);
        if let Err(e) = self.open_keyword_list(&mut list) {
            list.error = Some(e);
        }
        list
    }

    #[inline(never)]
    fn extend_parenthesized_query(&mut self, open: &Token, first: &mut Node) -> Result<()> {
        // A bare sublink starts at its opening token. A location after the
        // outer '(' is sufficient here because no a_expr prefix preserves
        // the bare sublink shape (a prefix operator wraps it).
        if let Some((_, location)) = super::sublink::bare_select(first) {
            let location = *location;
            if usize::try_from(location).is_ok_and(|at| at > open.span.start) {
                self.extend_subquery_expr(first, location)?;
            }
        }
        Ok(())
    }

    /// The state of [`Parser::close_paren_or_row`]: with no `,` at the
    /// cursor, what [`Parser::close_paren`] gives, done (a parenthesis
    /// makes no node, so its height is `first`'s); else the implicit row.
    /// The level of its `(`, which [`Parser::parse_paren_expr`] closed
    /// after the first element, is open again for the others.
    #[inline(never)]
    fn continue_implicit_row(&mut self, open: &Token, mut first: Box<Node>) -> Box<List> {
        let mut list = List::new(Shape::Implicit, Expect::Element);
        if !self.at_comma() {
            if let Err(e) = self.extend_parenthesized_query(open, &mut first) {
                list.error = Some(e);
                return list;
            }
            let height = self.height;
            match self.close_paren(first) {
                Ok(node) => list.done = Some((node, height)),
                Err(e) => list.error = Some(e),
            }
            list.paren = true;
            return list;
        }
        match self.enter(open).and_then(|()| offset_i32(open.span.start)) {
            Ok(location) => list.levels.push(Level {
                elements: vec![*first],
                tallest: self.height,
                open: open.span.start,
                location,
                arrays: false,
            }),
            Err(e) => list.error = Some(e),
        }
        list
    }

    /// The state of the row after `OVERLAPS` ([`Parser::parse_overlaps_row`]).
    #[inline(never)]
    fn open_overlaps_row(&mut self) -> Box<List> {
        let mut list = List::new(Shape::Implicit, Expect::Open);
        let opened = match self.peek() {
            Some(t) if is_keyword(t, PgToken::Row) => self.open_keyword_list(&mut list),
            Some(t) if t.kind == TokenKind::LParen => self.open_level(&mut list, t, t.span.start),
            other => Err(self.syntax(other)),
        };
        if let Err(e) = opened {
            list.error = Some(e);
        }
        list
    }

    /// `ARRAY` then `[`, or `ROW` then `(`, at the cursor: the keyword is
    /// the node's location. Anything else after the keyword is the oracle's
    /// syntax error at it.
    fn open_keyword_list(&mut self, list: &mut List) -> Result<()> {
        let Some(keyword) = self.peek() else {
            return Err(internal(self.sql.len(), "no ARRAY or ROW at the cursor"));
        };
        let (shape, bracket) = if is_keyword(keyword, PgToken::Array) {
            (Shape::Array, TokenKind::LBracket)
        } else if is_keyword(keyword, PgToken::Row) {
            (Shape::Row, TokenKind::LParen)
        } else {
            return Err(internal(
                keyword.span.start,
                "no ARRAY or ROW at the cursor",
            ));
        };
        let next = self.tokens.get(self.pos + 1);
        let Some(open) = next.filter(|t| t.kind == bracket) else {
            return Err(self.syntax(next));
        };
        list.shape = shape;
        self.bump();
        self.open_level(list, open, keyword.span.start)
    }

    /// Open the level of the `[` or `(` at the cursor, `open`, whose node
    /// is at byte `location`.
    fn open_level(&mut self, list: &mut List, open: &Token, location: usize) -> Result<()> {
        self.enter(open)?;
        self.bump();
        list.levels.push(Level {
            elements: Vec::new(),
            tallest: 0,
            open: open.span.start,
            location: offset_i32(location)?,
            arrays: false,
        });
        list.expect = Expect::Open;
        Ok(())
    }

    /// Read on up to the next element (`true`: the caller parses it), or to
    /// the end of the list or an error (`false`; the error waits in
    /// [`List::error`]).
    #[inline(never)]
    fn list_step(&mut self, list: &mut List) -> bool {
        if list.error.is_some() {
            return false;
        }
        match self.read_list(list) {
            Ok(more) => more,
            Err(e) => {
                list.error = Some(e);
                false
            }
        }
    }

    /// [`Parser::list_step`], with `?`. The oracle (each a syntax error at
    /// the token named):
    ///
    /// - after `[` or `(`: `]` closes an empty array (`ARRAY[]`, inner
    ///   ones too: `ARRAY[[], [[]]]`) and `)` an empty `ROW()`; an implicit
    ///   row has two elements or more (`OVERLAPS ()` at the `)`). In an
    ///   array, `[` opens an inner array, and the list then takes only
    ///   arrays (`array_expr_list`); else the token starts an element, an
    ///   `a_expr`, which reports what starts none (`ARRAY[,1]`,
    ///   `ROW(*)`);
    /// - after `,`: in an array of arrays only `[` (`ARRAY[[1],2]` at 2,
    ///   `ARRAY[[1],]` at the `]`); in an array of `a_expr`s an element, so
    ///   `[` and `]` are errors (`ARRAY[1,[2]]`, `ARRAY[1,]`); in a row an
    ///   element (`(1,)` and `row(1,)` at the `)`, `(1,,2)` at the `,`);
    /// - after an element: `,`, or the level's `]` or `)` (an implicit row
    ///   with one element takes no `)`: `OVERLAPS (c)`). After an inner
    ///   array nothing else (`ARRAY[[1] 2]`, `ARRAY[[1]::int]`,
    ///   `ARRAY[[1][1]]`, `ARRAY[[1] + 1]`): it is no `a_expr`. After an
    ///   `a_expr`, the rule of `close_paren` (parser/expr.rs): the end,
    ///   `;`, the other bracket's close and what [`ends_expression`] names
    ///   are errors (`ARRAY[1 2]`, `ARRAY[1)`, `ROW(1]`, `(1, 2 3)`); any
    ///   other token may go on with the element in grammar not built, so it
    ///   is Unsupported.
    fn read_list(&mut self, list: &mut List) -> Result<bool> {
        loop {
            let shape = list.shape;
            let Some(level) = list.levels.last() else {
                return Ok(false);
            };
            let token = self.peek();
            let close = match shape {
                Shape::Array => TokenKind::RBracket,
                Shape::Row | Shape::Implicit => TokenKind::RParen,
            };
            let at = |kind: &TokenKind| token.is_some_and(|t| t.kind == *kind);
            match list.expect {
                Expect::Open if at(&close) && shape != Shape::Implicit => self.close_level(list)?,
                Expect::Open | Expect::Comma
                    if shape == Shape::Array
                        && (level.arrays
                            || (list.expect == Expect::Open && at(&TokenKind::LBracket))) =>
                {
                    let Some(open) = token.filter(|t| t.kind == TokenKind::LBracket) else {
                        return Err(self.syntax(token));
                    };
                    if let Some(level) = list.levels.last_mut() {
                        level.arrays = true;
                    }
                    self.open_level(list, open, open.span.start)?;
                }
                Expect::Comma
                    if shape == Shape::Array
                        && (at(&TokenKind::LBracket) || at(&TokenKind::RBracket)) =>
                {
                    return Err(self.syntax(token));
                }
                Expect::Open | Expect::Comma => return Ok(true),
                Expect::Element => match token {
                    Some(t) if t.kind == TokenKind::Comma => {
                        self.bump();
                        list.expect = Expect::Comma;
                    }
                    Some(t)
                        if t.kind == close
                            && (shape != Shape::Implicit || level.elements.len() > 1) =>
                    {
                        self.close_level(list)?;
                    }
                    t if level.arrays => return Err(self.syntax(t)),
                    Some(t)
                        if matches!(
                            t.kind,
                            TokenKind::Semicolon | TokenKind::RBracket | TokenKind::RParen
                        ) || ends_expression(t) =>
                    {
                        return Err(self.syntax(Some(t)));
                    }
                    Some(t) => {
                        let context = match shape {
                            Shape::Array => "token inside brackets",
                            Shape::Row | Shape::Implicit => "token inside parentheses",
                        };
                        return Err(self.unsupported(t, context));
                    }
                    None => return Err(self.syntax(None)),
                },
            }
        }
    }

    /// Close the innermost level at its `]` or `)` (the cursor): its node,
    /// one higher than its tallest element, goes into the level around it,
    /// or is the list's node.
    #[inline(never)]
    fn close_level(&mut self, list: &mut List) -> Result<()> {
        let Some(level) = list.levels.pop() else {
            return Err(internal(self.sql.len(), "a list closed with no level open"));
        };
        self.bump();
        self.leave();
        let height = if level.elements.is_empty() {
            0
        } else {
            level.tallest + 1
        };
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: level.open,
            });
        }
        let row_format = match list.shape {
            Shape::Array => None,
            Shape::Row => Some(CoercionForm::CoerceExplicitCall),
            Shape::Implicit => Some(CoercionForm::CoerceImplicitCast),
        };
        let node = match row_format {
            None => node::Node::AArrayExpr(AArrayExpr {
                elements: level.elements,
                location: level.location,
            }),
            Some(row_format) => node::Node::RowExpr(Box::new(RowExpr {
                args: level.elements,
                row_format: row_format.into(),
                location: level.location,
                ..RowExpr::default()
            })),
        };
        let node = Node { node: Some(node) };
        match list.levels.last_mut() {
            Some(outer) => {
                outer.tallest = outer.tallest.max(height);
                outer.elements.push(node);
                list.expect = Expect::Element;
            }
            None => list.done = Some((Box::new(node), height)),
        }
        Ok(())
    }

    /// Add the element [`Parser::parse_expr`] returned (its height is
    /// [`Parser::height`]), or keep its error.
    #[inline(never)]
    fn push_element(&self, list: &mut List, element: Result<Box<Node>>) {
        let element = match element {
            Ok(element) => element,
            Err(e) => {
                list.error = Some(e);
                return;
            }
        };
        match list.levels.last_mut() {
            Some(level) => {
                level.tallest = level.tallest.max(self.height);
                level.elements.push(*element);
                list.expect = Expect::Element;
            }
            None => list.error = Some(internal(self.sql.len(), "an element with no level open")),
        }
    }

    /// The list's node, its height in [`Parser::height`], or the error that
    /// ended it. A `whole` c_expr (not the row after `OVERLAPS`) takes no
    /// indirection: `[` or `.` after it is the oracle's syntax error.
    #[inline(never)]
    fn finish_list(&mut self, list: &mut List, whole: bool) -> Result<Box<Node>> {
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        let Some((node, height)) = list.done.take() else {
            return Err(internal(self.sql.len(), "a list ended with no node"));
        };
        self.height = height;
        if whole && !list.paren && self.at_indirection() {
            return Err(self.syntax(self.peek()));
        }
        Ok(node)
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{
        a_const, node, AArrayExpr, AConst, AIndices, AIndirection, CoercionForm, ColumnRef,
        FuncCall, Integer, Node, RowExpr, String as PgString,
    };

    fn wrap(node: node::Node) -> Node {
        Node { node: Some(node) }
    }

    fn int(ival: i32, location: i32) -> Node {
        wrap(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        }))
    }

    fn name(sval: &str) -> Node {
        wrap(node::Node::String(PgString {
            sval: sval.to_owned(),
        }))
    }

    fn col(sval: &str, location: i32) -> Node {
        wrap(node::Node::ColumnRef(ColumnRef {
            fields: vec![name(sval)],
            location,
        }))
    }

    fn array(elements: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::AArrayExpr(AArrayExpr { elements, location }))
    }

    fn row(args: Vec<Node>, format: CoercionForm, location: i32) -> Node {
        wrap(node::Node::RowExpr(Box::new(RowExpr {
            args,
            row_format: format.into(),
            location,
            ..RowExpr::default()
        })))
    }

    fn explicit(args: Vec<Node>, location: i32) -> Node {
        row(args, CoercionForm::CoerceExplicitCall, location)
    }

    fn implicit(args: Vec<Node>, location: i32) -> Node {
        row(args, CoercionForm::CoerceImplicitCast, location)
    }

    fn overlaps(args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::FuncCall(Box::new(FuncCall {
            funcname: vec![name("pg_catalog"), name("overlaps")],
            args,
            funcformat: CoercionForm::CoerceSqlSyntax.into(),
            location,
            ..FuncCall::default()
        })))
    }

    /// The one target's value of `sql`.
    fn value(sql: &str) -> Result<Node, Error> {
        let tree = parse(sql)?.protobuf;
        let stmt = tree.stmts.into_iter().next().and_then(|s| s.stmt);
        let Some(node::Node::SelectStmt(select)) = stmt.and_then(|s| s.node) else {
            panic!("{sql}: no SELECT");
        };
        let target = select.target_list.into_iter().next().and_then(|t| t.node);
        let Some(node::Node::ResTarget(target)) = target else {
            panic!("{sql}: no target");
        };
        Ok(*target.val.expect("a value"))
    }

    /// Each tree as `cargo run -p pg-parser-oracle -- dump-ast` prints it:
    /// the outermost `A_ArrayExpr` at `ARRAY`, an inner one at its `[`; a
    /// `RowExpr` at `ROW` (`COERCE_EXPLICIT_CALL`) or at its `(`
    /// (`COERCE_IMPLICIT_CAST`); OVERLAPS a `FuncCall`
    /// `pg_catalog.overlaps` over the four elements, `COERCE_SQL_SYNTAX`,
    /// at the `OVERLAPS`.
    #[test]
    fn array_and_row_trees_match_the_oracle_dump() {
        let cases = [
            ("SELECT ARRAY[]", array(vec![], 7)),
            ("SELECT ARRAY[1, 2]", array(vec![int(1, 13), int(2, 16)], 7)),
            (
                "SELECT ARRAY[[1], [2]]",
                array(
                    vec![array(vec![int(1, 14)], 13), array(vec![int(2, 19)], 18)],
                    7,
                ),
            ),
            (
                "SELECT ARRAY[[], [[]]]",
                array(
                    vec![array(vec![], 13), array(vec![array(vec![], 18)], 17)],
                    7,
                ),
            ),
            (
                "SELECT (ARRAY[1])[1]",
                wrap(node::Node::AIndirection(Box::new(AIndirection {
                    arg: Some(Box::new(array(vec![int(1, 14)], 8))),
                    indirection: vec![wrap(node::Node::AIndices(Box::new(AIndices {
                        is_slice: false,
                        lidx: None,
                        uidx: Some(Box::new(int(1, 18))),
                    })))],
                }))),
            ),
            ("SELECT ROW()", explicit(vec![], 7)),
            (
                "SELECT ROW(1, 2)",
                explicit(vec![int(1, 11), int(2, 14)], 7),
            ),
            ("SELECT row(a)", explicit(vec![col("a", 11)], 7)),
            ("SELECT (1, 2)", implicit(vec![int(1, 8), int(2, 11)], 7)),
            (
                "SELECT ((1, 2), 3)",
                implicit(
                    vec![implicit(vec![int(1, 9), int(2, 12)], 8), int(3, 16)],
                    7,
                ),
            ),
            (
                "SELECT (1, (2, 3))",
                implicit(
                    vec![int(1, 8), implicit(vec![int(2, 12), int(3, 15)], 11)],
                    7,
                ),
            ),
            (
                "SELECT (a, b) OVERLAPS (c, d)",
                overlaps(
                    vec![col("a", 8), col("b", 11), col("c", 24), col("d", 27)],
                    14,
                ),
            ),
            (
                "SELECT ROW(a, b) OVERLAPS ROW(c, d)",
                overlaps(
                    vec![col("a", 11), col("b", 14), col("c", 30), col("d", 33)],
                    17,
                ),
            ),
        ];
        for (sql, want) in cases {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// `§` marks where the oracle reports the syntax error, at or near
    /// `text` (`None`: at the end of input). The SQL is the text without it.
    fn syntax_at(marked: &str, text: Option<&str>) {
        let offset = marked.find('§').expect("a § marker");
        let sql = marked.replacen('§', "", 1);
        let message = match text {
            Some(text) => format!("syntax error at or near \"{text}\""),
            None => "syntax error at end of input".to_owned(),
        };
        let offset = if text.is_some() { offset } else { sql.len() };
        assert_eq!(parse(&sql), Err(Error::Syntax { message, offset }), "{sql}");
    }

    /// The oracle's syntax errors, each confirmed with `dump-ast` (it names
    /// the token; by the correct prefix property of gram.y's LALR(1)
    /// parser, the first token no valid input has there).
    #[test]
    fn invalid_array_and_row_uses_are_syntax_errors() {
        for (marked, text) in [
            // ARRAY array_expr and a row take no indirection.
            ("SELECT ARRAY[1]§[1]", "["),
            ("SELECT ARRAY[a]§[1]", "["),
            ("SELECT ARRAY[1]§.a", "."),
            ("SELECT ARRAY[] §[1]", "["),
            ("SELECT ROW(1)§[1]", "["),
            ("SELECT ROW(1)§.a", "."),
            ("SELECT (1, 2)§[1]", "["),
            ("SELECT (1, 2)§.a", "."),
            // A list element is an a_expr; `,` must take one.
            ("SELECT (1,§)", ")"),
            ("SELECT row(1,§)", ")"),
            ("SELECT (1,§,2)", ","),
            ("SELECT ROW(§,", ","),
            ("SELECT ARRAY[1,§]", "]"),
            ("SELECT ARRAY[§,1]", ","),
            ("SELECT ARRAY[[§,1]]", ","),
            ("SELECT ROW(a, §*)", "*"),
            ("SELECT (a, §*)", "*"),
            ("SELECT ARRAY[§*]", "*"),
            // An array of arrays takes only arrays, an array of a_exprs
            // no `[`.
            ("SELECT ARRAY[[1],§2]", "2"),
            ("SELECT ARRAY[1,§[2]]", "["),
            ("SELECT ARRAY[[1],§]", "]"),
            ("SELECT ARRAY[[]§1]", "1"),
            ("SELECT ARRAY[[1] §2]", "2"),
            ("SELECT ARRAY[[1]§::int]", "::"),
            ("SELECT ARRAY[[1]§[1]]", "["),
            ("SELECT ARRAY[[1] §+ 1]", "+"),
            // After an element: the close, `,`, or more of the element.
            ("SELECT ARRAY[1 §2]", "2"),
            ("SELECT ARRAY[1§;", ";"),
            ("SELECT ARRAY[1§)", ")"),
            ("SELECT ARRAY[[1§)", ")"),
            ("SELECT ARRAY[(1§]", "]"),
            ("SELECT ARRAY[1, 2]§]", "]"),
            ("SELECT ROW(1 §2)", "2"),
            ("SELECT ROW(1§]", "]"),
            ("SELECT ROW(1§;", ";"),
            ("SELECT (1, 2 §3)", "3"),
            ("SELECT (1, 2§]", "]"),
            ("SELECT (1, 2§;", ";"),
            ("SELECT ROW(1) §'x'", "'x'"),
            // OVERLAPS takes a `row` on each side: ROW (...) or an
            // implicit row, as it is, with nothing around it or after it.
            ("SELECT (a) §OVERLAPS (b, c)", "OVERLAPS"),
            ("SELECT ((a, b)) §OVERLAPS (c, d)", "OVERLAPS"),
            ("SELECT (ROW(a, b)) §OVERLAPS (c, d)", "OVERLAPS"),
            ("SELECT ROW(a, b)::t §OVERLAPS (c, d)", "OVERLAPS"),
            ("SELECT (a, b) COLLATE x §OVERLAPS (c, d)", "OVERLAPS"),
            ("SELECT (a, b) OVERLAPS (c, d) §OVERLAPS (e, f)", "OVERLAPS"),
            ("SELECT 1 §overlaps", "overlaps"),
            ("SELECT a §overlaps", "overlaps"),
            ("SELECT (a, b) OVERLAPS §c", "c"),
            ("SELECT (a, b) OVERLAPS (c§)", ")"),
            ("SELECT (a, b) OVERLAPS ((c, d)§)", ")"),
            ("SELECT (a, b) OVERLAPS (§)", ")"),
            ("SELECT (a, b) OVERLAPS (c,§)", ")"),
            ("SELECT (a, b) OVERLAPS (c §d)", "d"),
            ("SELECT (a, b) OVERLAPS (c, d §e)", "e"),
            ("SELECT (a, b) OVERLAPS ROW §x", "x"),
            ("SELECT (a, b) OVERLAPS (c, d)§[1]", "["),
            ("SELECT (a, b) OVERLAPS (c, d)§.x", "."),
            // gram.y's b_expr (a BETWEEN's lower bound) has no OVERLAPS.
            ("SELECT x BETWEEN (1, 2) §OVERLAPS (3, 4) AND y", "OVERLAPS"),
            // The right side is read before the action checks either.
            ("SELECT (1, 2, 3) OVERLAPS (1, 2 §2)", "2"),
        ] {
            syntax_at(marked, Some(text));
        }
        for marked in [
            "SELECT ARRAY[§",
            "SELECT ARRAY[1§",
            "SELECT ARRAY[[1]§",
            "SELECT ARRAY[[1],§",
            "SELECT ARRAY[1,§",
            "SELECT ROW(§",
            "SELECT ROW(1§",
            "SELECT ROW(1,§",
            "SELECT (1, 2§",
            "SELECT (1, 2) overlaps§",
            "SELECT (a, b) OVERLAPS ROW§",
            "SELECT (a, b) OVERLAPS (c, d§",
        ] {
            syntax_at(marked, None);
        }
    }

    /// `row OVERLAPS row` with a row of other than two elements is the
    /// error of gram.y's action, `parser_errposition(@1)` (the left row's
    /// first token) or `(@3)` (the right row's), after both rows are read
    /// and before any token after them. The oracle gives each message.
    #[test]
    fn overlaps_arity_is_the_actions_error() {
        let left = |offset| Error::Syntax {
            message: "wrong number of parameters on left side of OVERLAPS expression".into(),
            offset,
        };
        let right = |offset| Error::Syntax {
            message: "wrong number of parameters on right side of OVERLAPS expression".into(),
            offset,
        };
        for (sql, error) in [
            ("SELECT (a, 1, 2) OVERLAPS (2, 3)", left(7)),
            ("SELECT (a, 1, 2) OVERLAPS (2, 3, 4)", left(7)),
            ("SELECT ROW(a) OVERLAPS ROW(b)", left(7)),
            ("SELECT ROW() OVERLAPS (1, 2)", left(7)),
            ("SELECT (1, 2, 3) OVERLAPS (1, 2) x y", left(7)),
            ("SELECT x + (1, 2, 3) OVERLAPS (1, 2)", left(11)),
            ("SELECT (a, 1) OVERLAPS (2, 3, 4)", right(23)),
            ("SELECT ROW(1, 2) OVERLAPS ROW(3, 4, 5)", right(26)),
            ("SELECT (1, 2) OVERLAPS ROW()", right(23)),
            ("SELECT (1, 2) OVERLAPS ROW(1)::int", right(23)),
        ] {
            assert_eq!(parse(sql), Err(error), "{sql}");
        }
    }

    fn limit(sql: &str, max_depth: usize) -> Option<usize> {
        match parse_with_options(sql, ParserOptions { max_depth }) {
            Err(Error::RecursionLimit { offset, .. }) => Some(offset),
            Ok(_) => None,
            other => panic!("{sql} (max_depth {max_depth}): {other:?}"),
        }
    }

    /// Each `[` and `(` of an array or a row opens a nesting level, and
    /// each `A_ArrayExpr` (an inner one too) and `RowExpr` is one node
    /// higher than its tallest element (an empty one is a leaf), so a tree
    /// higher than `max_depth` is RecursionLimit at its `[` or `(`. The
    /// OVERLAPS `FuncCall` takes the rows' elements, so it is as high as
    /// the taller row.
    #[test]
    fn arrays_and_rows_are_bounded_by_max_depth() {
        assert_eq!(limit("SELECT ARRAY[1]", 0), Some(12));
        assert_eq!(limit("SELECT ARRAY[1]", 1), None);
        assert_eq!(limit("SELECT ARRAY[]", 1), None);
        assert_eq!(limit("SELECT ARRAY[a::t]", 1), Some(12));
        assert_eq!(limit("SELECT ARRAY[a::t]", 2), None);
        assert_eq!(limit("SELECT ARRAY[[1]]", 1), Some(13));
        assert_eq!(limit("SELECT ARRAY[[1]]", 2), None);
        assert_eq!(limit("SELECT ARRAY[[]]", 1), Some(13));
        assert_eq!(limit("SELECT ARRAY[[]]", 2), None);
        assert_eq!(limit("SELECT ARRAY[ARRAY[1]]", 1), Some(18));
        assert_eq!(limit("SELECT ARRAY[ARRAY[1]]", 2), None);
        // Siblings do not add up.
        assert_eq!(limit("SELECT ARRAY[[1], [2], [3]]", 2), None);
        assert_eq!(limit("SELECT ROW(1)", 0), Some(10));
        assert_eq!(limit("SELECT ROW(1)", 1), None);
        assert_eq!(limit("SELECT ROW(1 + 2)", 1), Some(10));
        assert_eq!(limit("SELECT ROW(1 + 2)", 2), None);
        assert_eq!(limit("SELECT ROW(ROW(1))", 1), Some(14));
        assert_eq!(limit("SELECT (1, 2)", 0), Some(7));
        assert_eq!(limit("SELECT (1, 2)", 1), None);
        assert_eq!(limit("SELECT (1, a::t)", 1), Some(7));
        assert_eq!(limit("SELECT (1, a::t)", 2), None);
        assert_eq!(limit("SELECT (1, (2, 3))", 1), Some(11));
        assert_eq!(limit("SELECT (1, (2, 3))", 2), None);
        assert_eq!(limit("SELECT ((1, 2), 3)", 1), Some(8));
        assert_eq!(limit("SELECT ((1, 2), 3)", 2), None);
        // A cast over a row is one more.
        assert_eq!(limit("SELECT ROW(1)::t", 1), Some(13));
        assert_eq!(limit("SELECT ROW(1)::t", 2), None);
        assert_eq!(limit("SELECT (a, b) OVERLAPS (c, d)", 1), None);
        assert_eq!(limit("SELECT (a, b) OVERLAPS (c + 1, d)", 1), Some(23));
        assert_eq!(limit("SELECT (a, b) OVERLAPS (c + 1, d)", 2), None);
        assert_eq!(limit("SELECT (a, b) OVERLAPS (c, d)::t", 1), Some(29));
        assert_eq!(limit("SELECT (a, b) OVERLAPS (c, d)::t", 2), None);
    }

    /// The thread stack of the depth tests (parser/mod.rs, typename.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_probe_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_ARRAY_ROW_STACK_CASE";

    /// The nesting shapes of the stack tests, each one `[` or `(` (one
    /// nesting level) and one node per level:
    ///
    /// - `parens`: `((1))`, no node (the bar every shape is held to);
    /// - `arrays`: `ARRAY[ARRAY[1]]`, an operand per level;
    /// - `brackets`: `ARRAY[[[1]]]`, read with no recursion;
    /// - `rows`: `ROW(ROW(1))`;
    /// - `implicit`: `(1, (1, 1))`, through the last element;
    /// - `implicit_first`: `((1, 1), 1)`, through the first element;
    /// - `overlaps`: `(1, 2) OVERLAPS (1, (1, 2) OVERLAPS (1, 2))`, through
    ///   the right row.
    const SHAPES: [&str; 7] = [
        "parens",
        "arrays",
        "brackets",
        "rows",
        "implicit",
        "implicit_first",
        "overlaps",
    ];

    /// `SELECT` and `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        let body = match shape {
            "parens" => nest("(", "1", ")"),
            "arrays" => nest("ARRAY[", "1", "]"),
            "brackets" => format!("ARRAY{}", nest("[", "1", "]")),
            "rows" => nest("ROW(", "1", ")"),
            "implicit" => nest("(1, ", "1", ")"),
            "implicit_first" => nest("(", "1", ", 1)"),
            "overlaps" => nest("(1, 2) OVERLAPS (1, ", "2", ")"),
            other => panic!("shape {other:?}"),
        };
        format!("SELECT {body}")
    }

    /// Every shape at `max_depth` (256) levels parses and drops on a
    /// [`SMALL_STACK`] debug thread, and one more level, or 10^5, is
    /// RecursionLimit: in a child process, so an overflow fails the test
    /// instead of aborting the run.
    #[test]
    fn deep_arrays_and_rows_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for shape in SHAPES {
            for levels in [max, max + 1, 100_000] {
                let outcome = outcome_in_child(shape, levels, max)
                    .unwrap_or_else(|| panic!("{shape} x{levels}: the child overflowed its stack"));
                if levels == max {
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

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set to
    /// `"<shape> <levels> <max_depth>"`, parse that case and drop its
    /// result on a [`SMALL_STACK`] thread and print the outcome. Without it
    /// (a normal test run) it does nothing.
    #[test]
    fn stack_probe_child() {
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
            .stack_size(SMALL_STACK)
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
    /// [`stack_probe_child`]): `Some` outcome, or `None` if the child died,
    /// which is a stack overflow.
    fn outcome_in_child(shape: &str, levels: usize, max_depth: usize) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::array_row::tests::stack_probe_child",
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

    /// The deepest nesting of each shape that parses and drops on a
    /// [`SMALL_STACK`] thread with the depth bound lifted, bisected, one
    /// child process per probe. A measurement, not a check: run it with
    /// `cargo test -p pg-parser --lib deepest_nesting -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; prints the deepest nesting per shape"]
    fn deepest_nesting_on_a_small_stack() {
        for shape in SHAPES {
            let (mut ok, mut dead) = (1, 16_384);
            while dead - ok > 1 {
                let mid = (ok + dead) / 2;
                match outcome_in_child(shape, mid, usize::MAX).as_deref() {
                    Some("Ok") => ok = mid,
                    None => dead = mid,
                    Some(other) => panic!("{shape} x{mid}: {other}"),
                }
            }
            let bytes = SMALL_STACK / ok;
            println!("DEEPEST {shape} {ok} levels ({bytes} bytes a level at most)");
        }
    }
}
