//! Subqueries in expressions (M2e-8): c_expr's `select_with_parens` (a
//! scalar SubLink, third_party/postgresql/gram.y lines 15384 and 15396,
//! with indirection), `EXISTS select_with_parens` (line 15421) and
//! `ARRAY select_with_parens` (line 15433); a_expr's `UNIQUE
//! opt_unique_null_treatment select_with_parens` (line 15164), `IN in_expr`
//! (line 15101; `in_expr`, line 16708) and `subquery_Op sub_type
//! select_with_parens` (line 15145; `sub_type`, line 16462) over a
//! subquery. `select_with_parens` itself is line 12682.
//!
//! **The SELECT inside** is a `simple_select` without WINDOW
//! ([`Parser::read_simple_select`], parser/select.rs, with
//! [`Parser::subquery`] set, so its `)` ends it), its FROM list read by
//! parser/from.rs (M3a-2), or (M3a-5) a `values_clause` or `TABLE
//! relation_expr`, which the same reader takes at its first keyword.
//! The query may start with a WITH clause (parser/cte.rs). The SELECT
//! reader handles its FROM list and reports unbuilt clauses such as WINDOW,
//! set operations, ORDER BY and LIMIT.
//!
//! **Routes.** parser/expr.rs sends `(` before `SELECT`, `TABLE`, `WITH`
//! or `VALUES (`, `EXISTS (`, `ARRAY (` and `UNIQUE` here
//! ([`Parser::parse_sublink`]), and every `)` that closes a parenthesis
//! ([`Parser::paren_around`]). parser/operators.rs reads IN and ANY: a `(`
//! right before the subquery's first keyword is the `select_with_parens`
//! ([`Parser::parse_subquery_operand`]); with more `(` first, the list or
//! the ANY operand is read as one, and a lone element that is a whole
//! `select_with_parens` makes it a SubLink at its `)`.
//!
//! **The trees** (the oracle's dump): a `SubLink` with `subselect` the
//! `SelectStmt`. `EXPR_SUBLINK` at the outermost `(` of its
//! `select_with_parens` (`((SELECT 1))` is one SubLink at the first `(`:
//! gram.y gives `c_expr: select_with_parens` `%prec UMINUS`, below `)`, so
//! a `)` after one is shifted into `'(' select_with_parens ')'`), with an
//! `A_Indirection` over it for `(SELECT a)[1]` and `(SELECT a).f`;
//! `EXISTS_SUBLINK` at `EXISTS` and `ARRAY_SUBLINK` at `ARRAY`, which take
//! no indirection (`EXISTS (SELECT 1)[1]` is the oracle's syntax error at
//! the `[`); `ANY_SUBLINK` with `testexpr` for IN (no `oper_name`) and
//! `ANY`/`SOME`, `ALL_SUBLINK` for `ALL`, with the operator's name, at the
//! operator (`@2`); `NOT IN` a `BoolExpr` NOT over the ANY SubLink, both at
//! the `NOT`. `UNIQUE (SELECT ...)` is gram.y's action error, "UNIQUE
//! predicate is not yet implemented" at `UNIQUE`, once the
//! `select_with_parens` is read (the oracle reports a syntax error inside
//! it first, and the action's error whatever follows it).
//!
//! **Depth and height.** Each `(` of a `select_with_parens` opens a
//! nesting level ([`Parser::enter`]), closed at its `)`. A scalar subquery
//! charges an extra level for its expression and statement frames. A SubLink is one
//! node higher than its `SelectStmt` (and its `testexpr`), a `SelectStmt`
//! one higher than its tallest `ResTarget` (a leaf with no target), and a
//! `ResTarget` one higher than its value: so `(SELECT 1)` is three high,
//! and each level of `(SELECT (SELECT ...))` adds three. One higher than
//! `max_depth` is [`Error::RecursionLimit`] at the SubLink's location.
//!
//! **Stack.** One subquery level is [`Parser::parse_sublink`] (or
//! [`Parser::parse_subquery_operand`]), [`Parser::read_simple_select`] and one
//! [`Parser::parse_expr`]: the state is on the heap ([`Sub`]), an error
//! waits in it, and the work is in [`Parser::open_sublink`],
//! [`Parser::close_sublink`] and [`Parser::finish_sublink`], which are
//! never on the recursion. The casts after a subquery recurse from
//! [`Parser::parse_sublink`]'s frame alone, which holds only the node.
//!
//! Measured (M2e-8, debug build, aarch64 macOS): the deepest nesting that
//! parses and drops on a 256 KiB thread with the depth bound lifted, one
//! child process per probe (`deepest_nesting_on_a_small_stack`, ignored by
//! default): 274 levels of `(SELECT (SELECT ...))`, `EXISTS (SELECT ...)`
//! and `ARRAY(SELECT ...)` (956 bytes a level); 158 of `((SELECT ...))`
//! (two levels each, 830 bytes a level); 263 of `1 = ANY ((SELECT ...))`
//! (two levels each); 298 of `(SELECT 1)::numeric(...)` (879 bytes); 157
//! of `1 IN (SELECT 1 IN (SELECT ...))` (1669 bytes, over the 1000 a level
//! that `max_depth` levels allow, so IN and ANY over a subquery open two
//! levels: parser/operators.rs, `open_list`). 377 `(` levels around `1`
//! (695 bytes a level) with [`Parser::paren_around`] on the `)` path.
//! M3a-2 (FROM, a second arm in [`Parser::read_simple_select`]'s loop)
//! added 14 bytes a subquery level: 270 levels of the first three (970
//! bytes), 157 of `((SELECT ...))`, 258 of `1 = ANY ((SELECT ...))`, 297
//! of the cast, 155 of the IN chain (1691 bytes, two levels each).

use super::{internal, is_keyword, offset_i32, select_stmt, Parser, SimpleSelect};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{node, Node, SubLink, SubLinkType, Token as PgToken};

/// The keywords that may follow a `select_with_parens` inside the
/// parentheses of another (`select_clause` in a set operation,
/// `sort_clause`, `select_limit`, `for_locking_clause`): M3, Unsupported.
/// The oracle rejects every other token there at it
/// (`EXISTS ((SELECT 1) + 1)`, `((SELECT 1) a)`, `((SELECT 1) where)`,
/// `((SELECT 1), 1)`).
pub(super) const AFTER_INNER_SELECT: [PgToken; 8] = [
    PgToken::Union,
    PgToken::Intersect,
    PgToken::Except,
    PgToken::Order,
    PgToken::Limit,
    PgToken::Offset,
    PgToken::Fetch,
    PgToken::For,
];

/// What a [`Sub`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `select_with_parens` as a c_expr: an `EXPR_SUBLINK` at its `(`, then
    /// indirection and casts.
    Expr,
    /// `EXISTS select_with_parens`: an `EXISTS_SUBLINK`, then casts.
    Exists,
    /// `ARRAY select_with_parens`: an `ARRAY_SUBLINK`, then casts.
    Array,
    /// `UNIQUE opt_unique_null_treatment select_with_parens`: the action's
    /// error.
    Unique,
    /// The `select_with_parens` of IN or ANY (parser/operators.rs): the
    /// `SelectStmt` alone.
    Operand,
}

/// The subquery [`Parser::parse_sublink`] reads. On the heap: the frame
/// that holds it is on the recursion.
struct Sub {
    kind: Kind,
    /// The byte offset of its first token: the SubLink's location.
    at: usize,
    /// How many `(` it opened, apart from the extra scalar depth charge.
    open: usize,
    scalar_level: bool,
    /// [`Parser::subquery`] outside it, restored after its target list.
    outer: Option<usize>,
    /// Its `SelectStmt`, once read, and that one's height.
    select: Option<(Box<Node>, usize)>,
    /// The error that ended it, once one happened.
    error: Option<Error>,
}

/// gram.y's `UNIQUE` action: "UNIQUE predicate is not yet implemented",
/// `parser_errposition(@1)`.
fn unique_error(at: usize) -> Error {
    Error::Syntax {
        message: "UNIQUE predicate is not yet implemented".into(),
        offset: at,
    }
}

/// `makeNode(SubLink)` with `subLinkType`, `testexpr`, `operName`,
/// `subselect` and `location`.
#[inline(never)]
pub(super) fn sublink(
    kind: SubLinkType,
    testexpr: Option<Box<Node>>,
    oper_name: Vec<Node>,
    subselect: Box<Node>,
    location: i32,
) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::SubLink(Box::new(SubLink {
            xpr: None,
            sub_link_type: kind.into(),
            sub_link_id: 0,
            testexpr,
            oper_name,
            subselect: Some(subselect),
            location,
        }))),
    })
}

/// The `SelectStmt` of `node` and its byte offset, if `node` is a whole
/// `select_with_parens` as a c_expr: a bare `EXPR_SUBLINK` (anything over
/// it, a cast, an indirection or an operator, is another node).
pub(super) fn bare_select(node: &mut Node) -> Option<(&mut Option<Box<Node>>, &mut i32)> {
    match node.node.as_mut() {
        Some(node::Node::SubLink(link))
            if link.sub_link_type == SubLinkType::ExprSublink as i32 && link.testexpr.is_none() =>
        {
            Some((&mut link.subselect, &mut link.location))
        }
        _ => None,
    }
}

/// Whether `token` starts a `select_no_parens` right after a `(`:
/// `SELECT`, `TABLE`, `WITH` (or `WITH_LA`, before `ordinality` or `time`:
/// a CTE name), or `VALUES` with `(` after it (`next`): `VALUES` is a
/// col_name keyword, a column before anything else (the oracle makes
/// `a IN (values)` a list).
pub(super) fn starts_select(token: Option<&Token>, next: Option<&Token>) -> bool {
    let Some(&TokenKind::Keyword { token: id, .. }) = token.map(|t| &t.kind) else {
        return false;
    };
    match id {
        PgToken::Select | PgToken::Table | PgToken::With | PgToken::WithLa => true,
        PgToken::Values => next.is_some_and(|t| t.kind == TokenKind::LParen),
        _ => false,
    }
}

impl Parser<'_> {
    /// The subquery expression at the cursor: `(` before `SELECT`, `TABLE`,
    /// `WITH` or `VALUES (`; `EXISTS (`; `ARRAY (`; `UNIQUE`. Then its
    /// indirection (a scalar subquery only) and casts.
    ///
    /// **Stack.** The casts' type modifiers recurse from this frame, which
    /// holds only the node; the subquery's own recursion is
    /// [`Parser::read_sublink`]'s.
    #[inline(never)]
    pub(super) fn parse_sublink(&mut self) -> Result<Box<Node>> {
        match self.read_sublink() {
            Ok(node) => self.parse_typecasts(node),
            Err(e) => Err(e),
        }
    }

    /// The subquery expression at the cursor, without the casts after it.
    #[inline(never)]
    fn read_sublink(&mut self) -> Result<Box<Node>> {
        let mut sub = self.open_sublink(None);
        if sub.error.is_none() {
            let mut targets = self.read_simple_select();
            self.close_sublink(&mut sub, &mut targets);
        }
        self.finish_sublink(sub)
    }

    /// The `select_with_parens` of IN or ANY at the cursor, its `(` (for
    /// parser/operators.rs): its `SelectStmt`, whose height is
    /// [`Parser::height`].
    #[inline(never)]
    pub(super) fn parse_subquery_operand(&mut self) -> Result<Box<Node>> {
        let mut sub = self.open_sublink(Some(Kind::Operand));
        if sub.error.is_none() {
            let mut targets = self.read_simple_select();
            self.close_sublink(&mut sub, &mut targets);
        }
        if let Some(e) = sub.error.take() {
            return Err(e);
        }
        let Some((select, height)) = sub.select.take() else {
            return Err(internal(sub.at, "a subquery with no SELECT"));
        };
        self.height = height;
        Ok(select)
    }

    /// The state of the subquery at the cursor, of `kind` (or the kind its
    /// first token names), read up to its target list.
    #[inline(never)]
    fn open_sublink(&mut self, kind: Option<Kind>) -> Box<Sub> {
        let mut sub = Box::new(Sub {
            kind: Kind::Operand,
            at: self.sql.len(),
            open: 0,
            scalar_level: false,
            outer: self.subquery,
            select: None,
            error: None,
        });
        if let Err(e) = self.read_open(&mut sub, kind) {
            sub.error = Some(e);
        }
        sub
    }

    /// [`Parser::open_sublink`], with `?`: the keyword (`EXISTS`, `ARRAY`,
    /// or `UNIQUE` and its `NULLS [NOT] DISTINCT`), each `(` (a nesting
    /// level), up to the `simple_select`'s first keyword, which
    /// [`Parser::read_simple_select`] reads. The oracle (each a syntax
    /// error at the token named): a `select_with_parens` is one or more
    /// `(`, then a `select_no_parens`, whose first token is `SELECT`,
    /// `VALUES (`, `TABLE` or `WITH` (`EXISTS (1)`, `EXISTS ((1))`,
    /// `ARRAY()`, `exists(1)`: `EXISTS` is a col_name keyword, no
    /// `func_name`; `EXISTS (values)` at the `)`; `UNIQUE 'x'`, `UNIQUE
    /// NULLS (` and `UNIQUE NULLS DISTINCT` at the end).
    fn read_open(&mut self, sub: &mut Sub, kind: Option<Kind>) -> Result<()> {
        let Some(first) = self.peek() else {
            return Err(internal(self.sql.len(), "no subquery at the cursor"));
        };
        sub.at = first.span.start;
        sub.kind = match (kind, &first.kind) {
            (Some(kind), _) => kind,
            (None, TokenKind::LParen) => Kind::Expr,
            (None, &TokenKind::Keyword { token: id, .. }) => match id {
                PgToken::Exists => Kind::Exists,
                PgToken::Array => Kind::Array,
                PgToken::Unique => Kind::Unique,
                _ => return Err(internal(sub.at, "no subquery at the cursor")),
            },
            (None, _) => return Err(internal(sub.at, "no subquery at the cursor")),
        };
        if matches!(sub.kind, Kind::Exists | Kind::Array | Kind::Unique) {
            self.bump();
        }
        if sub.kind == Kind::Unique {
            self.read_unique_null_treatment()?;
        }
        let mut token = self.peek();
        if !token.is_some_and(|t| t.kind == TokenKind::LParen) {
            return Err(self.syntax(token));
        }
        if let Some(open) = token.filter(|_| sub.kind == Kind::Expr) {
            // D-c: a scalar query retains its statement and expression readers.
            self.enter(open)?;
            sub.scalar_level = true;
        }
        while let Some(open) = token.filter(|t| t.kind == TokenKind::LParen) {
            self.enter(open)?;
            self.bump();
            sub.open += 1;
            token = self.peek();
        }
        let next = self.tokens.get(self.pos + 1);
        match token {
            Some(_) if starts_select(token, next) => {}
            Some(t) if is_keyword(t, PgToken::Values) => return Err(self.syntax(next)),
            other => return Err(self.syntax(other)),
        }
        self.subquery = Some(self.depth);
        Ok(())
    }

    /// `opt_unique_null_treatment` after `UNIQUE`: `NULLS_P DISTINCT`,
    /// `NULLS_P NOT DISTINCT` or nothing. (`NULLS FIRST` and `NULLS LAST`
    /// are `NULLS_LA`, no `NULLS_P`: the `(` check after this rejects them.)
    fn read_unique_null_treatment(&mut self) -> Result<()> {
        if !self.peek().is_some_and(|t| is_keyword(t, PgToken::NullsP)) {
            return Ok(());
        }
        self.bump();
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Not)) {
            self.bump();
        }
        let distinct = self.peek();
        if !distinct.is_some_and(|t| is_keyword(t, PgToken::Distinct)) {
            return Err(self.syntax(distinct));
        }
        self.bump();
        Ok(())
    }

    /// After the target list `targets` (its `)` at the cursor): the
    /// `SelectStmt` and the `)` of each `(` [`Parser::read_open`] opened.
    /// After the innermost one, only another `)` closes the
    /// `select_with_parens` around it; a keyword of [`AFTER_INNER_SELECT`]
    /// goes on with a select (M3, Unsupported), and any other token is the
    /// oracle's syntax error at it.
    #[inline(never)]
    fn close_sublink(&mut self, sub: &mut Sub, targets: &mut SimpleSelect) {
        if let Some(e) = targets.error.take() {
            sub.error = Some(e);
            return;
        }
        self.subquery = sub.outer;
        let height = targets.height();
        let select = Box::new(select_stmt(targets));
        sub.select = Some((select, height));
        for closed in 0..sub.open {
            match self.peek() {
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    self.leave();
                }
                Some(t)
                    if closed > 0
                        && matches!(t.kind, TokenKind::Keyword { token: id, .. }
                            if AFTER_INNER_SELECT.contains(&id)) =>
                {
                    sub.error =
                        Some(self.unsupported(t, "a set operation or clause after a subquery"));
                    return;
                }
                other => {
                    sub.error = Some(self.syntax(other));
                    return;
                }
            }
        }
        if sub.scalar_level {
            self.leave();
        }
    }

    /// The subquery's node once its last `)` was read, or the error that
    /// ended it. Only a scalar subquery takes indirection, which
    /// [`Parser::parse_typecasts`] reads with the casts: `EXISTS` and
    /// `ARRAY` take none (`EXISTS (SELECT 1)[1]`, `ARRAY(SELECT 1).a` are
    /// the oracle's syntax error at the `[` and the `.`).
    #[inline(never)]
    fn finish_sublink(&mut self, mut sub: Box<Sub>) -> Result<Box<Node>> {
        let node = self.sublink_node(&mut sub)?;
        if sub.kind != Kind::Expr && self.at_indirection() {
            return Err(self.syntax(self.peek()));
        }
        Ok(node)
    }

    /// The SubLink of `sub`, its height in [`Parser::height`]: one higher
    /// than its `SelectStmt`, RecursionLimit at its location past
    /// `max_depth`. `UNIQUE` is the action's error.
    fn sublink_node(&mut self, sub: &mut Sub) -> Result<Box<Node>> {
        if let Some(e) = sub.error.take() {
            return Err(e);
        }
        let Some((select, height)) = sub.select.take() else {
            return Err(internal(sub.at, "a subquery with no SELECT"));
        };
        let kind = match sub.kind {
            Kind::Expr => SubLinkType::ExprSublink,
            Kind::Exists => SubLinkType::ExistsSublink,
            Kind::Array => SubLinkType::ArraySublink,
            Kind::Unique => return Err(unique_error(sub.at)),
            Kind::Operand => return Err(internal(sub.at, "a subquery operand as a c_expr")),
        };
        let height = height + 1;
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: sub.at,
            });
        }
        self.height = height;
        Ok(sublink(kind, None, Vec::new(), select, offset_i32(sub.at)?))
    }

    /// The parenthesis whose `)` [`Parser::close_paren`] just read
    /// (parser/expr.rs), around `inner`: if `inner` is a whole
    /// `select_with_parens` ([`bare_select`]), the parenthesis is its own
    /// `'(' select_with_parens ')'` (Bison shifts the `)`, see the module
    /// docs), so the SubLink is at this `(`. A bare SubLink fills the
    /// parenthesis, so this `(` is the token right before the SubLink's
    /// first one. The oracle: `SELECT ((SELECT 1))` at 7,
    /// `SELECT (((SELECT 1)) + 1)` at 8.
    #[inline(never)]
    pub(super) fn paren_around(&self, mut inner: Box<Node>) -> Box<Node> {
        if let Some((_, location)) = bare_select(&mut inner) {
            let at = usize::try_from(*location).ok();
            let first =
                at.and_then(|at| self.tokens.binary_search_by_key(&at, |t| t.span.start).ok());
            let open = first
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| self.tokens.get(i))
                .filter(|t| t.kind == TokenKind::LParen);
            if let Some(Ok(open)) = open.map(|t| offset_i32(t.span.start)) {
                *location = open;
            }
        }
        inner
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, AIndices, AIndirection, BoolExpr, BoolExprType,
        ColumnRef, Integer, LimitOption, Node, ResTarget, SelectStmt, SetOperation,
        String as PgString, SubLink, SubLinkType, TypeCast, TypeName,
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

    /// A target with no alias, at `location`.
    fn target(val: Node, alias: &str, location: i32) -> Node {
        wrap(node::Node::ResTarget(Box::new(ResTarget {
            name: alias.to_owned(),
            indirection: Vec::new(),
            val: Some(Box::new(val)),
            location,
        })))
    }

    /// `SELECT` and its targets, each `(value, location)` with no alias.
    fn select(targets: Vec<(Node, i32)>) -> Node {
        let target_list = targets
            .into_iter()
            .map(|(val, at)| target(val, "", at))
            .collect();
        wrap(node::Node::SelectStmt(Box::new(SelectStmt {
            target_list,
            limit_option: LimitOption::Default.into(),
            op: SetOperation::SetopNone.into(),
            ..SelectStmt::default()
        })))
    }

    fn link(
        kind: SubLinkType,
        testexpr: Option<Node>,
        oper: &[&str],
        subselect: Node,
        location: i32,
    ) -> Node {
        wrap(node::Node::SubLink(Box::new(SubLink {
            xpr: None,
            sub_link_type: kind.into(),
            sub_link_id: 0,
            testexpr: testexpr.map(Box::new),
            oper_name: oper.iter().map(|s| name(s)).collect(),
            subselect: Some(Box::new(subselect)),
            location,
        })))
    }

    /// `(SELECT <ival>)` with the constant at `at`, the SubLink at `location`.
    fn scalar(ival: i32, at: i32, location: i32) -> Node {
        link(
            SubLinkType::ExprSublink,
            None,
            &[],
            select(vec![(int(ival, at), at)]),
            location,
        )
    }

    fn not(arg: Node, location: i32) -> Node {
        wrap(node::Node::BoolExpr(Box::new(BoolExpr {
            xpr: None,
            boolop: BoolExprType::NotExpr.into(),
            args: vec![arg],
            location,
        })))
    }

    fn int4(arg: Node, type_at: i32, location: i32) -> Node {
        wrap(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(Box::new(arg)),
            type_name: Some(TypeName {
                names: vec![name("pg_catalog"), name("int4")],
                typemod: -1,
                location: type_at,
                ..TypeName::default()
            }),
            location,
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

    /// Each tree as `cargo run -p pg-parser-oracle -- dump-ast` prints it
    /// (the module docs): each `sub_link_type`, a scalar subquery's
    /// indirection, `((SELECT 1))` at its outer `(`, IN and ANY with one
    /// `(` or more, NOT IN a `BoolExpr` over the ANY SubLink.
    #[test]
    fn sublink_trees_match_the_oracle_dump() {
        use SubLinkType::{AllSublink, AnySublink, ArraySublink, ExistsSublink};
        let a = || col("a", 7);
        let cases = [
            ("SELECT (SELECT 1)", scalar(1, 15, 7)),
            ("SELECT ((SELECT 1))", scalar(1, 16, 7)),
            ("SELECT (((SELECT 1)))", scalar(1, 17, 7)),
            (
                "SELECT (SELECT)",
                link(SubLinkType::ExprSublink, None, &[], select(vec![]), 7),
            ),
            (
                "SELECT (SELECT 1, a)",
                link(
                    SubLinkType::ExprSublink,
                    None,
                    &[],
                    select(vec![(int(1, 15), 15), (col("a", 18), 18)]),
                    7,
                ),
            ),
            (
                "SELECT (SELECT (SELECT 1))",
                link(
                    SubLinkType::ExprSublink,
                    None,
                    &[],
                    select(vec![(scalar(1, 23, 15), 15)]),
                    7,
                ),
            ),
            (
                "SELECT (((SELECT 1)) + 1)",
                wrap(node::Node::AExpr(Box::new(AExpr {
                    kind: AExprKind::AexprOp.into(),
                    name: vec![name("+")],
                    lexpr: Some(Box::new(scalar(1, 17, 8))),
                    rexpr: Some(Box::new(int(1, 23))),
                    location: 21,
                }))),
            ),
            (
                "SELECT (SELECT 1)[1]",
                wrap(node::Node::AIndirection(Box::new(AIndirection {
                    arg: Some(Box::new(scalar(1, 15, 7))),
                    indirection: vec![wrap(node::Node::AIndices(Box::new(AIndices {
                        is_slice: false,
                        lidx: None,
                        uidx: Some(Box::new(int(1, 18))),
                    })))],
                }))),
            ),
            (
                "SELECT (SELECT a).f",
                wrap(node::Node::AIndirection(Box::new(AIndirection {
                    arg: Some(Box::new(link(
                        SubLinkType::ExprSublink,
                        None,
                        &[],
                        select(vec![(col("a", 15), 15)]),
                        7,
                    ))),
                    indirection: vec![name("f")],
                }))),
            ),
            ("SELECT (SELECT 1)::int", int4(scalar(1, 15, 7), 19, 17)),
            (
                "SELECT EXISTS (SELECT 1)",
                link(ExistsSublink, None, &[], select(vec![(int(1, 22), 22)]), 7),
            ),
            (
                "SELECT EXISTS ((SELECT 1))::int",
                int4(
                    link(ExistsSublink, None, &[], select(vec![(int(1, 23), 23)]), 7),
                    28,
                    26,
                ),
            ),
            (
                "SELECT ARRAY(SELECT 1)",
                link(ArraySublink, None, &[], select(vec![(int(1, 20), 20)]), 7),
            ),
            (
                "SELECT a IN (SELECT 1)",
                link(
                    AnySublink,
                    Some(a()),
                    &[],
                    select(vec![(int(1, 20), 20)]),
                    9,
                ),
            ),
            (
                "SELECT a NOT IN (SELECT 1)",
                not(
                    link(
                        AnySublink,
                        Some(a()),
                        &[],
                        select(vec![(int(1, 24), 24)]),
                        9,
                    ),
                    9,
                ),
            ),
            (
                "SELECT a IN ((SELECT 1))",
                link(
                    AnySublink,
                    Some(a()),
                    &[],
                    select(vec![(int(1, 21), 21)]),
                    9,
                ),
            ),
            (
                "SELECT a = ANY (SELECT 1)",
                link(
                    AnySublink,
                    Some(a()),
                    &["="],
                    select(vec![(int(1, 23), 23)]),
                    9,
                ),
            ),
            (
                "SELECT a = ANY ((SELECT 1))",
                link(
                    AnySublink,
                    Some(a()),
                    &["="],
                    select(vec![(int(1, 24), 24)]),
                    9,
                ),
            ),
            (
                "SELECT a = ANY (((SELECT 1)))",
                link(
                    AnySublink,
                    Some(a()),
                    &["="],
                    select(vec![(int(1, 25), 25)]),
                    9,
                ),
            ),
            (
                "SELECT a < ALL (SELECT 1)",
                link(
                    AllSublink,
                    Some(a()),
                    &["<"],
                    select(vec![(int(1, 23), 23)]),
                    9,
                ),
            ),
            (
                "SELECT a LIKE SOME (SELECT 1)",
                link(
                    AnySublink,
                    Some(a()),
                    &["~~"],
                    select(vec![(int(1, 27), 27)]),
                    9,
                ),
            ),
            (
                "SELECT a OPERATOR(s.=) ANY (SELECT 1)",
                link(
                    AnySublink,
                    Some(a()),
                    &["s", "="],
                    select(vec![(int(1, 35), 35)]),
                    9,
                ),
            ),
        ];
        for (sql, tree) in cases {
            assert_eq!(value(sql), Ok(tree), "{sql}");
        }
    }

    /// An IN list or an ANY operand whose element is a subquery with more
    /// in the parentheses is a list or an `A_Expr`, as the oracle makes it:
    /// `a IN ((SELECT 1), 2)` an IN list of the SubLink and 2,
    /// `a = ANY ((SELECT 1)::int)` an ANY over the cast.
    #[test]
    fn a_subquery_with_more_in_its_parentheses_is_an_element() {
        let list = value("SELECT a IN ((SELECT 1), 2)").expect("parses");
        let Some(node::Node::AExpr(expr)) = list.node else {
            panic!("an A_Expr: {list:?}");
        };
        assert_eq!(expr.kind, i32::from(AExprKind::AexprIn));
        let Some(node::Node::List(items)) = expr.rexpr.and_then(|r| r.node) else {
            panic!("a List");
        };
        assert_eq!(items.items, vec![scalar(1, 21, 13), int(2, 25)]);
        let any = value("SELECT a = ANY ((SELECT 1)::int)").expect("parses");
        let Some(node::Node::AExpr(expr)) = any.node else {
            panic!("an A_Expr: {any:?}");
        };
        assert_eq!(expr.kind, i32::from(AExprKind::AexprOpAny));
        assert_eq!(
            expr.rexpr.map(|r| *r),
            Some(int4(scalar(1, 24, 16), 28, 26))
        );
    }

    fn syntax(text: Option<&str>, offset: usize) -> Error {
        Error::Syntax {
            message: match text {
                Some(text) => format!("syntax error at or near \"{text}\""),
                None => "syntax error at end of input".into(),
            },
            offset,
        }
    }

    /// The oracle rejects each at the token named (`None`: the end).
    #[test]
    fn invalid_subqueries_are_syntax_errors() {
        for (sql, text, offset) in [
            ("SELECT EXISTS (SELECT 1)[1]", Some("["), 24),
            ("SELECT EXISTS (SELECT 1).a", Some("."), 24),
            ("SELECT ARRAY(SELECT 1)[1]", Some("["), 22),
            ("SELECT ARRAY(SELECT 1).a", Some("."), 22),
            ("SELECT a IN (SELECT 1)[1]", Some("["), 22),
            ("SELECT a IN (SELECT 1).b", Some("."), 22),
            ("SELECT a = ANY (SELECT 1)[1]", Some("["), 25),
            ("SELECT a IN ((SELECT 1))[1]", Some("["), 24),
            ("SELECT EXISTS ((SELECT 1) + 1)", Some("+"), 26),
            ("SELECT EXISTS ((SELECT 1) a)", Some("a"), 26),
            ("SELECT EXISTS ((SELECT 1) where)", Some("where"), 26),
            ("SELECT EXISTS ((SELECT 1) FROM t)", Some("FROM"), 26),
            ("SELECT EXISTS ((SELECT 1), 1)", Some(","), 25),
            ("SELECT EXISTS ((SELECT 1)", None, 25),
            ("SELECT EXISTS ((SELECT 1)))", Some(")"), 26),
            ("SELECT EXISTS (1)", Some("1"), 15),
            ("SELECT EXISTS ((1))", Some("1"), 16),
            ("SELECT EXISTS (values)", Some(")"), 21),
            ("SELECT EXISTS ()", Some(")"), 15),
            ("SELECT exists(1)", Some("1"), 14),
            ("SELECT ARRAY(1)", Some("1"), 13),
            ("SELECT ARRAY()", Some(")"), 13),
            ("SELECT ARRAY((SELECT 1) + 1)", Some("+"), 24),
            ("SELECT a BETWEEN b IN (SELECT 1) AND c", Some("IN"), 19),
            ("SELECT a BETWEEN b = ANY (SELECT 1) AND c", Some("ANY"), 21),
            (
                "SELECT a BETWEEN (SELECT 1) IS JSON AND c",
                Some("JSON"),
                31,
            ),
            ("SELECT a SIMILAR TO ANY (SELECT 1)", Some("ANY"), 20),
            ("SELECT (SELECT 1) OVERLAPS (1, 2)", Some("OVERLAPS"), 18),
            ("SELECT (SELECT 1) 'x'", Some("'x'"), 18),
            ("SELECT EXISTS (SELECT 1) 'x'", Some("'x'"), 25),
            ("SELECT (SELECT 1 1)", Some("1"), 17),
            ("SELECT a IN (SELECT 1", None, 21),
        ] {
            assert_eq!(parse(sql), Err(syntax(text, offset)), "{sql}");
        }
    }

    /// `UNIQUE opt_unique_null_treatment select_with_parens` is gram.y's
    /// action error at `UNIQUE` once the `select_with_parens` is read: the
    /// oracle gives it for each of these, a syntax error inside the
    /// subquery first (`UNIQUE (SELECT 1 1)` at the second `1`), and a
    /// syntax error at the token after `UNIQUE`, `NULLS` or `NOT` that no
    /// rule takes. b_expr has no UNIQUE (`a BETWEEN UNIQUE (...) AND c`).
    #[test]
    fn unique_is_the_actions_error() {
        let unique = |offset| Error::Syntax {
            message: "UNIQUE predicate is not yet implemented".into(),
            offset,
        };
        for (sql, error) in [
            ("SELECT UNIQUE (SELECT 1)", unique(7)),
            ("SELECT unique (select 1) 1", unique(7)),
            ("SELECT UNIQUE NULLS DISTINCT (SELECT 1)", unique(7)),
            ("SELECT UNIQUE NULLS NOT DISTINCT (SELECT 1)", unique(7)),
            ("SELECT UNIQUE ((SELECT 1))", unique(7)),
            ("SELECT 1 + UNIQUE (SELECT 1)", unique(11)),
            ("SELECT NOT UNIQUE (SELECT 1)", unique(11)),
            ("SELECT (UNIQUE (SELECT 1))", unique(8)),
            ("SELECT UNIQUE (SELECT 1)::int", unique(7)),
            ("SELECT UNIQUE (SELECT 1); SELECT 1 1", unique(7)),
            ("SELECT UNIQUE (SELECT 1 1)", syntax(Some("1"), 24)),
            ("SELECT UNIQUE (SELECT 1;", syntax(Some(";"), 23)),
            ("SELECT UNIQUE (1)", syntax(Some("1"), 15)),
            ("SELECT UNIQUE NULLS (SELECT 1)", syntax(Some("("), 20)),
            ("SELECT UNIQUE NULLS DISTINCT", syntax(None, 28)),
            (
                "SELECT UNIQUE NULLS FIRST (SELECT 1)",
                syntax(Some("NULLS"), 14),
            ),
            ("SELECT unique", syntax(None, 13)),
            ("SELECT unique 'x'", syntax(Some("'x'"), 14)),
            ("SELECT unique.a", syntax(Some("."), 13)),
            (
                "SELECT a BETWEEN UNIQUE (SELECT 1) AND c",
                syntax(Some("UNIQUE"), 17),
            ),
            (
                "SELECT a BETWEEN b + UNIQUE (SELECT 1) AND c",
                syntax(Some("UNIQUE"), 21),
            ),
        ] {
            assert_eq!(parse(sql), Err(error), "{sql}");
        }
    }

    /// The after-target rules of parser/select.rs and parser/operators.rs in a
    /// subquery's target list (M2e-8), each re-proved with the oracle:
    /// `Ok` where the oracle accepts, else its syntax error at the token
    /// named. The subquery's `)` ends the list where a top-level
    /// statement's end or `;` does: after a target, after `*`, after a
    /// bare label (`and`, `is`, `like`, ... are the target's label before
    /// it), and with an empty list; and a clause keyword or `DISTINCT`
    /// before it is the error at the `)`.
    #[test]
    fn after_target_rules_hold_in_a_subquery() {
        for sql in [
            "SELECT (SELECT)",
            "SELECT (SELECT *)",
            "SELECT (SELECT 1 a)",
            "SELECT (SELECT 1 AS a)",
            "SELECT (SELECT 1 abort)",
            "SELECT (SELECT 1 and)",
            "SELECT (SELECT 1 is)",
            "SELECT (SELECT 1 like)",
            "SELECT (SELECT 1 ilike)",
            "SELECT (SELECT 1 similar)",
            "SELECT (SELECT 1 between)",
            "SELECT (SELECT 1 in)",
            "SELECT (SELECT 1 collate)",
            "SELECT (SELECT 1 at)",
            "SELECT (SELECT 1 or)",
            "SELECT (SELECT a < b and)",
            "SELECT (SELECT NOT a and)",
            "SELECT (SELECT 1 escape)",
            "SELECT (SELECT a = b escape)",
            "SELECT (SELECT 1 operator)",
            "SELECT (SELECT a || b operator)",
            "SELECT (SELECT 1 and, 2)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for (sql, text, offset) in [
            ("SELECT (SELECT;", Some(";"), 14),
            ("SELECT (SELECT", None, 14),
            ("SELECT (SELECT *;)", Some(";"), 16),
            ("SELECT (SELECT 1;)", Some(";"), 16),
            ("SELECT (SELECT 1", None, 16),
            ("SELECT (SELECT 1,)", Some(")"), 17),
            ("SELECT (SELECT from)", Some(")"), 19),
            ("SELECT (SELECT where)", Some(")"), 20),
            ("SELECT (SELECT distinct)", Some(")"), 23),
            ("SELECT (SELECT from.a)", Some("."), 19),
            ("SELECT (SELECT from 1)", Some("1"), 20),
            ("SELECT (SELECT select)", Some("select"), 15),
            ("SELECT (SELECT table)", Some("table"), 15),
            ("SELECT (SELECT with)", Some("with"), 15),
            ("SELECT (SELECT variadic a)", Some("variadic"), 15),
            ("SELECT (SELECT 1, from)", Some("from"), 18),
            ("SELECT (SELECT 1, all)", Some("all"), 18),
            ("SELECT (SELECT 1 from)", Some(")"), 21),
            ("SELECT (SELECT 1 where)", Some(")"), 22),
            ("SELECT (SELECT 1 group)", Some(")"), 22),
            ("SELECT (SELECT 1 union)", Some(")"), 22),
            ("SELECT (SELECT 1 a b)", Some("b"), 19),
            ("SELECT (SELECT 1 a +)", Some("+"), 19),
            ("SELECT (SELECT 1 abort abort)", Some("abort"), 23),
            ("SELECT (SELECT 1 AS a not)", Some("not"), 22),
            ("SELECT (SELECT * isnull)", Some("isnull"), 17),
            ("SELECT (SELECT * a)", Some("a"), 17),
            ("SELECT (SELECT * AS a)", Some("AS"), 17),
            ("SELECT (SELECT 1 with)", Some("with"), 17),
            ("SELECT (SELECT 1 on)", Some("on"), 17),
            ("SELECT (SELECT 1 returning)", Some("returning"), 17),
            ("SELECT (SELECT 1 create)", Some("create"), 17),
            ("SELECT (SELECT 1 grant)", Some("grant"), 17),
            ("SELECT (SELECT 1 day)", Some("day"), 17),
            ("SELECT (SELECT 1 over)", Some("over"), 17),
            ("SELECT (SELECT 1 overlaps)", Some("overlaps"), 17),
            ("SELECT (SELECT 1 nulls first)", Some("nulls"), 17),
            ("SELECT (SELECT 1])", Some("]"), 16),
            ("SELECT (SELECT 1 2)", Some("2"), 17),
            ("SELECT (SELECT 1 AS)", Some(")"), 19),
            ("SELECT (SELECT (1 and))", Some(")"), 21),
            ("SELECT (SELECT a OR b and)", Some(")"), 25),
        ] {
            assert_eq!(parse(sql), Err(syntax(text, offset)), "{sql}");
        }
        // The statement's own `stmt_location` and `stmt_len` are unchanged
        // by a subquery's `;` rules.
        let tree = parse("SELECT (SELECT 1); SELECT (SELECT)")
            .expect("parses")
            .protobuf;
        let spans: Vec<(i32, i32)> = tree
            .stmts
            .iter()
            .map(|s| (s.stmt_location, s.stmt_len))
            .collect();
        assert_eq!(spans, vec![(0, 17), (18, 0)]);
    }

    /// A subquery that needs more than the seed SELECT is M3: Unsupported
    /// at its first token not built, never Ok, never another tree.
    #[test]
    fn a_subquery_beyond_the_seed_is_unsupported() {
        for (sql, offset) in [
            ("SELECT (SELECT 1 FROM t WINDOW w AS ())", 24),
            ("SELECT (SELECT 1 OFFSET 1)", 17),
            ("SELECT (SELECT 1 UNION SELECT 2)", 17),
            ("SELECT (SELECT 1 ORDER BY 1)", 17),
            ("SELECT (SELECT 1 LIMIT 1)", 17),
            ("SELECT (SELECT 1 WINDOW w AS ())", 17),
            ("SELECT (SELECT DISTINCT 1 ORDER BY 1)", 26),
            ("SELECT (SELECT ALL 1 LIMIT 1)", 21),
            ("SELECT (VALUES (1) UNION VALUES (2))", 19),
            ("SELECT (TABLE t ORDER BY 1)", 16),
            ("SELECT EXISTS (TABLE t LIMIT 1)", 23),
            ("SELECT EXISTS ((SELECT 1) UNION (SELECT 2))", 26),
            ("SELECT EXISTS ((SELECT 1) ORDER BY 1)", 26),
            ("SELECT ARRAY((SELECT 1) LIMIT 1)", 24),
            ("SELECT ((SELECT 1) UNION (SELECT 2))", 19),
            ("SELECT UNIQUE (SELECT 1 FROM t WINDOW w AS ())", 31),
            ("SELECT (SELECT 1)(2)", 17),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    fn limit(sql: &str, max_depth: usize) -> Option<usize> {
        match parse_with_options(sql, ParserOptions { max_depth }) {
            Err(Error::RecursionLimit { offset, .. }) => Some(offset),
            Ok(_) => None,
            other => panic!("{sql} (max_depth {max_depth}): {other:?}"),
        }
    }

    /// Each `(` of a subquery opens a nesting level, and a SubLink is
    /// three nodes higher than its target's value (the SubLink, its
    /// `SelectStmt`, the `ResTarget`; one with no target is one high): one
    /// higher than `max_depth` is RecursionLimit at its location (the IN
    /// or ANY operator for those).
    #[test]
    fn subqueries_are_bounded_by_max_depth() {
        assert_eq!(limit("SELECT (SELECT 1)", 0), Some(7));
        assert_eq!(limit("SELECT (SELECT 1)", 2), Some(7));
        assert_eq!(limit("SELECT (SELECT 1)", 3), None);
        assert_eq!(limit("SELECT (SELECT)", 1), Some(7));
        assert_eq!(limit("SELECT (SELECT)", 2), None);
        assert_eq!(limit("SELECT (SELECT *)", 3), None);
        assert_eq!(limit("SELECT ((SELECT 1))", 1), Some(8));
        assert_eq!(limit("SELECT ((SELECT 1))", 3), None);
        assert_eq!(limit("SELECT (SELECT 1 + 1)", 3), Some(7));
        assert_eq!(limit("SELECT (SELECT 1 + 1)", 4), None);
        assert_eq!(limit("SELECT (SELECT (SELECT 1))", 5), Some(7));
        assert_eq!(limit("SELECT (SELECT (SELECT 1))", 6), None);
        // Siblings do not add up.
        assert_eq!(limit("SELECT (SELECT 1, 2, (3))", 3), None);
        assert_eq!(limit("SELECT EXISTS (SELECT 1)", 2), Some(7));
        assert_eq!(limit("SELECT EXISTS (SELECT 1)", 3), None);
        assert_eq!(limit("SELECT ARRAY(SELECT 1)", 3), None);
        assert_eq!(limit("SELECT (SELECT 1)::int", 3), Some(17));
        assert_eq!(limit("SELECT (SELECT 1)::int", 4), None);
        assert_eq!(limit("SELECT a IN (SELECT 1)", 2), Some(9));
        assert_eq!(limit("SELECT a IN (SELECT 1)", 3), None);
        assert_eq!(limit("SELECT a NOT IN (SELECT 1)", 3), Some(9));
        assert_eq!(limit("SELECT a NOT IN (SELECT 1)", 4), None);
        assert_eq!(limit("SELECT a = ANY ((SELECT 1))", 1), Some(16));
        // The element's own SubLink is three high before it is the ANY's.
        assert_eq!(limit("SELECT a = ANY ((SELECT 1))", 2), Some(16));
        assert_eq!(limit("SELECT a = ANY ((SELECT 1))", 3), None);
    }

    /// The thread stack of the depth tests (parser/mod.rs, array_row.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_probe_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_SUBLINK_STACK_CASE";

    /// The nesting shapes of the stack tests, one subquery per level:
    ///
    /// - `scalar`: `(SELECT (SELECT 1))`;
    /// - `double`: `((SELECT ((SELECT 1))))`, two `(` a level;
    /// - `exists`: `EXISTS (SELECT EXISTS (SELECT 1))`;
    /// - `array`: `ARRAY(SELECT ARRAY(SELECT 1))`;
    /// - `in`: `1 IN (SELECT 1 IN (SELECT 1))`, read from the operator loop;
    /// - `any_list`: `1 = ANY ((SELECT 1 = ANY ((SELECT 1))))`, through an
    ///   ANY operand's list;
    /// - `cast`: `(SELECT 1)::numeric((SELECT 1)::numeric(1))`, through a
    ///   type modifier after a subquery.
    const SHAPES: [&str; 7] = [
        "scalar", "double", "exists", "array", "in", "any_list", "cast",
    ];

    /// `SELECT` and `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        let body = match shape {
            "scalar" => nest("(SELECT ", "1", ")"),
            "double" => nest("((SELECT ", "1", "))"),
            "exists" => nest("EXISTS (SELECT ", "1", ")"),
            "array" => nest("ARRAY(SELECT ", "1", ")"),
            "in" => nest("1 IN (SELECT ", "1", ")"),
            "any_list" => nest("1 = ANY ((SELECT ", "1", "))"),
            "cast" => nest("(SELECT 1)::numeric(", "1", ")"),
            other => panic!("shape {other:?}"),
        };
        format!("SELECT {body}")
    }

    /// The deepest nesting of `shape` the tree bound lets parse at
    /// `max_depth` 256: three nodes a subquery level (the SubLink, its
    /// `SelectStmt` and `ResTarget`), so 85 levels; a cast level is one
    /// `TypeCast` over a three-high SubLink, its modifier the next level,
    /// so 253.
    fn deepest(shape: &str) -> usize {
        match shape {
            "cast" => 253,
            _ => 85,
        }
    }

    /// Every shape at the deepest nesting its tree bound allows parses and
    /// drops on a [`SMALL_STACK`] debug thread, and one more level, or
    /// 10^5 (which the nesting bound stops at 256 open levels), is
    /// RecursionLimit: in a child process, so an overflow fails the test
    /// instead of aborting the run.
    #[test]
    fn deep_subqueries_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for shape in SHAPES {
            let deepest = deepest(shape);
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
                "parser::sublink::tests::stack_probe_child",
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
    /// `cargo test -p pg-parser --lib sublink::tests::deepest -- --ignored --nocapture`.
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
