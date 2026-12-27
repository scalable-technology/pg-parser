//! Sort clauses: gram.y's `opt_sort_clause` and `sort_clause`
//! (third_party/postgresql/gram.y lines 13081 and 13086), `sortby_list`
//! (line 13090) and `sortby` (line 13095), with `opt_asc_desc` (line 8236),
//! `opt_nulls_order` (line 8241) and `qual_all_Op` (line 16491):
//!
//! ```text
//! sort_clause: ORDER BY sortby_list
//! sortby_list: sortby | sortby_list ',' sortby
//! sortby:      a_expr USING qual_all_Op opt_nulls_order
//!            | a_expr opt_asc_desc opt_nulls_order
//! ```
//!
//! Lane: M2e-3. Built for the `ORDER BY` in a call's arguments
//! (`func_application`) and in `WITHIN GROUP (ORDER BY ...)` (parser/func.rs,
//! read by the loop of parser/typename.rs). It is a reader any list can use:
//! M3's `SELECT ... ORDER BY` reuses it (decision D-d), and so may the
//! aggregate forms of SQL/JSON (`JSON_ARRAYAGG`).
//!
//! **How a caller uses it.** [`Parser::open_sort_clause`] at `ORDER`
//! moves past `ORDER BY`. Then, for each `sortby`: the caller parses the
//! `a_expr` with [`Parser::parse_expr`] (so the recursion stays in the
//! caller's loop, one `parse_expr` a nesting level), hands it to
//! [`Parser::push_sortby`], and calls [`Parser::sortby_step`], which reads
//! the decorations and builds the `SortBy`. `true`: a `,` was read, parse
//! the next one; `false`: the list ended before the token at the cursor,
//! which the caller checks (`)` in a call), with [`Parser::after_sortby`]
//! for the error if it is no closer of its.
//!
//! **The tree** (`makeNode(SortBy)`, as `dump-ast` prints it): `node`, the
//! expression; `sortby_dir` `SORTBY_DEFAULT`, `_ASC`, `_DESC` or `_USING`;
//! `sortby_nulls` `SORTBY_NULLS_DEFAULT`, `_FIRST` or `_LAST`; `useOp`, the
//! `qual_all_Op` name (`String` nodes: an operator token, `!=` named `<>`,
//! or `OPERATOR(a.b.<)` as `a`, `b`, `<`); `location`, the operator's first
//! token for `USING` (`@3`), else -1.
//!
//! **What the oracle showed** (pg_query 6.1.1): `ASC DESC`, `NULLS LAST
//! DESC`, `DESC USING <`, `USING < DESC` and `USING OPERATOR(<) DESC` are
//! syntax errors at the second decoration; `USING` takes no name
//! (`USING x`), no keyword (`USING ASC`), no `=>` or `::`, and nothing
//! after `OPERATOR` but `(` (`USING operator)` at the `)`); `NULLS` without
//! `FIRST` or `LAST` is scan.l's `NULLS_P`, a syntax error at it; after a
//! whole `sortby` any token but `,` or the list's closer is a syntax error
//! (`a DESC b`, `a NULLS FIRST b`, `a USING < b`).
//!
//! **Depth.** A `SortBy` is one node higher than its expression (the
//! `useOp` names add nothing, as a `ColumnRef`'s fields do not), and past
//! `max_depth` is RecursionLimit at the expression's first token. The list
//! is a loop; only the caller's `parse_expr` recurses.

use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, Node, SortBy, SortByDir, SortByNulls, String as PgString, Token as PgToken,
};

use super::expr::ends_expression;

/// A `sortby_list` being read: the `SortBy` nodes so far, the height of the
/// tallest, and the expression of the next one until its decorations are
/// read.
#[derive(Default)]
pub(super) struct SortList {
    /// The `SortBy` nodes, in order.
    pub(super) items: Vec<Node>,
    /// The height of the tallest one (see [`Parser::height`]).
    pub(super) height: usize,
    /// The expression [`Parser::push_sortby`] took, its height and the
    /// byte offset of its first token.
    expr: Option<(Box<Node>, usize, usize)>,
    /// The byte offset of the token the next expression starts at.
    start: usize,
    /// Whether the last `sortby` had a decoration (`ASC`, `DESC`, `USING`,
    /// `NULLS`): then no token may go on with its expression.
    decorated: bool,
}

impl Parser<'_> {
    #[inline(never)]
    pub(super) fn read_sort_clause(&mut self) -> Result<Box<SortList>> {
        let mut sort = Box::<SortList>::default();
        self.open_sort_clause(&mut sort)?;
        loop {
            let item = self.parse_expr()?;
            self.push_sortby(&mut sort, item);
            if !self.sortby_step(&mut sort)? {
                return Ok(sort);
            }
        }
    }

    /// `ORDER BY` at the cursor (the caller saw the `ORDER`): move past
    /// both, ready for the first `sortby`. Anything but `BY` after `ORDER`
    /// is a syntax error at it (the oracle: `SELECT f(a ORDER a)` at the
    /// `a`, `SELECT f(a) WITHIN GROUP (ORDER a)`).
    pub(super) fn open_sort_clause(&mut self, list: &mut SortList) -> Result<()> {
        self.bump();
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::By) => self.bump(),
            t => return Err(self.syntax(t)),
        }
        list.start = self.peek().map_or(self.sql.len(), |t| t.span.start);
        self.expect_expression_start()
    }

    /// The token at the cursor, where an `a_expr` must start (a `sortby`'s,
    /// a FILTER's), is no `ALL`, `DISTINCT`, `VARIADIC` or `ORDER`: none
    /// starts an `a_expr`, and each starts another construct where the
    /// expression parser would leave it Unsupported, so here it is the
    /// oracle's syntax error at it (`f(a ORDER BY ALL)`,
    /// `f(a ORDER BY a, VARIADIC b)`, `f(a) FILTER (WHERE DISTINCT b)`,
    /// `f(a) WITHIN GROUP (ORDER BY ORDER)`).
    pub(super) fn expect_expression_start(&self) -> Result<()> {
        match self.peek() {
            Some(t)
                if [
                    PgToken::All,
                    PgToken::Distinct,
                    PgToken::Variadic,
                    PgToken::Order,
                ]
                .into_iter()
                .any(|id| is_keyword(t, id)) =>
            {
                Err(self.syntax(Some(t)))
            }
            _ => Ok(()),
        }
    }

    /// Keep `expr`, the `a_expr` of the next `sortby`, which
    /// [`Parser::parse_expr`] just returned (so [`Parser::height`] is its
    /// height), for [`Parser::sortby_step`].
    #[inline(never)]
    pub(super) fn push_sortby(&self, list: &mut SortList, expr: Box<Node>) {
        list.expr = Some((expr, self.height, list.start));
    }

    /// After the expression of a `sortby` ([`Parser::push_sortby`]): read
    /// `[ASC | DESC | USING qual_all_Op] [NULLS FIRST | NULLS LAST]` and add
    /// the `SortBy`. `true` when a `,` followed (the cursor is past it: the
    /// caller parses the next expression); `false` when the list ended
    /// before the token at the cursor.
    #[inline(never)]
    pub(super) fn sortby_step(&mut self, list: &mut SortList) -> Result<bool> {
        let Some((expr, height, start)) = list.expr.take() else {
            return Err(super::internal(
                self.sql.len(),
                "a sortby lost its expression",
            ));
        };
        let (dir, use_op, location) = match self.peek() {
            Some(t) if is_keyword(t, PgToken::Asc) => {
                self.bump();
                (SortByDir::SortbyAsc, Vec::new(), -1)
            }
            Some(t) if is_keyword(t, PgToken::Desc) => {
                self.bump();
                (SortByDir::SortbyDesc, Vec::new(), -1)
            }
            Some(t) if is_keyword(t, PgToken::Using) => {
                self.bump();
                let (name, at) = self.qual_all_op()?;
                (SortByDir::SortbyUsing, name, offset_i32(at)?)
            }
            _ => (SortByDir::SortbyDefault, Vec::new(), -1),
        };
        let nulls = match self.peek() {
            Some(t) if is_keyword(t, PgToken::NullsLa) => {
                self.bump();
                // scan.l's lookahead makes `NULLS` NULLS_LA only before
                // `FIRST` or `LAST`.
                let order = match self.peek() {
                    Some(t) if is_keyword(t, PgToken::FirstP) => SortByNulls::SortbyNullsFirst,
                    Some(t) if is_keyword(t, PgToken::LastP) => SortByNulls::SortbyNullsLast,
                    t => return Err(self.syntax(t)),
                };
                self.bump();
                order
            }
            _ => SortByNulls::SortbyNullsDefault,
        };
        list.decorated =
            dir != SortByDir::SortbyDefault || nulls != SortByNulls::SortbyNullsDefault;
        let height = height + 1;
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: start,
            });
        }
        list.items.push(sort_by(expr, dir, nulls, use_op, location));
        list.height = list.height.max(height);
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                list.start = self.peek().map_or(self.sql.len(), |t| t.span.start);
                self.expect_expression_start()?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The error for `token`, after the last `sortby` of `list`, when it is
    /// no `,` and not the list's closer. After a decoration nothing may go
    /// on with the `sortby`, so it is a syntax error at the token. After a
    /// bare expression, as after a type modifier: a syntax error at `;`,
    /// `=>`, `:=`, `]`, `NULLS_P`, `ORDER` (a list has one `ORDER BY`: the
    /// oracle rejects `f(a ORDER BY a ORDER BY b)`), the end, or a token no
    /// expression is followed by ([`ends_expression`]: `a b`); anything
    /// else may go on with an expression not built yet, so it is
    /// Unsupported.
    #[cold]
    #[inline(never)]
    pub(super) fn after_sortby(&self, list: &SortList, token: Option<&Token>) -> Error {
        match token {
            Some(t)
                if list.decorated
                    || matches!(
                        t.kind,
                        TokenKind::Semicolon
                            | TokenKind::EqualsGt
                            | TokenKind::ColonEq
                            | TokenKind::RBracket
                    )
                    || is_keyword(t, PgToken::NullsP)
                    || is_keyword(t, PgToken::Order)
                    || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in a sort clause"),
            None => self.syntax(None),
        }
    }

    /// `qual_all_Op` at the cursor, after `USING`: `all_Op` (any operator
    /// token, [`super::operators::binary_operator`]'s name) or
    /// `OPERATOR '(' any_operator ')'` ([`Parser::read_qual_op`]). The name
    /// as `String` nodes, and the byte offset of its first token.
    fn qual_all_op(&mut self) -> Result<(Vec<Node>, usize)> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let at = token.span.start;
        let names = if self.at_qual_op() {
            self.read_qual_op()?
        } else if let Some((name, _)) = super::operators::binary_operator(self.sql, token) {
            self.bump();
            vec![name.to_owned()]
        } else if is_keyword(token, PgToken::Operator) {
            // `OPERATOR` with no `(` after it.
            return Err(self.syntax(self.tokens.get(self.pos + 1)));
        } else {
            return Err(self.syntax(Some(token)));
        };
        let names = names
            .into_iter()
            .map(|sval| Node {
                node: Some(node::Node::String(PgString { sval })),
            })
            .collect();
        Ok((names, at))
    }
}

/// `makeNode(SortBy)`. Never inlined: the `Node` it builds is 584 bytes.
#[inline(never)]
fn sort_by(
    expr: Box<Node>,
    dir: SortByDir,
    nulls: SortByNulls,
    use_op: Vec<Node>,
    location: i32,
) -> Node {
    Node {
        node: Some(node::Node::SortBy(Box::new(SortBy {
            node: Some(expr),
            sortby_dir: dir.into(),
            sortby_nulls: nulls.into(),
            use_op,
            location,
        }))),
    }
}
