//! Indirection: `.name`, `.*`, `[i]` and `[lower:upper]` after a column
//! name, a `$n` or a parenthesized expression (M2c-9).
//!
//! gram.y (REL_17_4):
//! - `columnref: ColId | ColId indirection`. `makeColumnRef` puts the
//!   `'.'` names (and a `.*`) before the first subscript into
//!   `ColumnRef.fields`; from the first subscript on, the rest of the list is
//!   an `A_Indirection` over that `ColumnRef`;
//! - `c_expr: PARAM opt_indirection | '(' a_expr ')' opt_indirection`: the
//!   whole list is an `A_Indirection` over the `ParamRef` or the inner
//!   expression;
//! - `indirection_el: '.' attr_name | '.' '*' | '[' a_expr ']' |
//!   '[' opt_slice_bound ':' opt_slice_bound ']'`, where `attr_name` is a
//!   `ColLabel` (any keyword) and an `A_Indices` has `is_slice` set only for
//!   the form with `:`;
//! - `makeColumnRef` and `check_indirection` reject a `*` that is not the
//!   last element ("improper use of \"*\"").
//!
//! A constant or `DEFAULT` (`AexprConst`, `a_expr: DEFAULT`) takes no
//! indirection, and no gram.y rule lets `.` or `[` follow an `a_expr`: the
//! oracle rejects `SELECT 1[1]`, `SELECT 'a'.b`, `SELECT true.a`,
//! `SELECT null[1]`, `SELECT default.a` (corpus/negative/m2c).

use super::expr::ends_expression;
use super::names::is_col_label;
use super::{is_keyword, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AIndices, AIndirection, AStar, Node, String as PgString, Token as PgToken,
};

/// Whether `token` is the `*` character token (`'*'` in gram.y), not an
/// operator that starts with it (`**`).
pub(super) fn is_star(sql: &str, token: &Token) -> bool {
    token.kind == TokenKind::Operator && token.text(sql) == "*"
}

/// What an indirection list applies to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Base {
    /// A `columnref` (a name that is not in parentheses): the names before
    /// the first subscript are its fields.
    ColumnRef,
    /// A `$n` or a parenthesized expression: every element goes into an
    /// `A_Indirection` over it.
    Wrapped,
    /// A constant or `DEFAULT`: no indirection may follow.
    None,
}

/// The indirection list [`Parser::parse_typecasts`] is reading.
pub(super) struct Indirection {
    /// The expression the list applies to, until the list is done.
    base: Option<Box<Node>>,
    kind: Base,
    /// The height of `base` (see [`Parser::height`]).
    base_height: usize,
    /// The elements read so far, in order.
    els: Vec<Node>,
    /// The index in `els` of the first subscript, if any.
    first_subscript: Option<usize>,
    /// Whether the last element is `*`.
    star: bool,
    /// The height of the highest `A_Indices` in `els` (0 if none).
    indices_height: usize,
    /// The token index of the first element's `.` or `[`.
    at: usize,
    /// The subscript whose bounds are being read, if any.
    open: Option<OpenSubscript>,
    /// The error that ended the list, if any ([`Parser::finish_indirection`]
    /// returns it).
    error: Option<Error>,
}

/// A subscript after its `[`.
struct OpenSubscript {
    /// Whether its `:` was read.
    slice: bool,
    /// The lower bound of a slice, once its `:` was read.
    lidx: Option<Box<Node>>,
    /// The bound read last: the index, or a slice's upper bound (and its
    /// lower bound until the `:`).
    uidx: Option<Box<Node>>,
    /// The `A_Indices` height so far: one more than its highest bound.
    height: usize,
    /// The token index the bound being read starts at.
    item_start: usize,
}

impl Parser<'_> {
    /// Whether a `.` or `[` is at the cursor: the operand just parsed has
    /// an indirection list ([`Parser::start_indirection`]).
    ///
    /// **How the list is read.** [`Parser::parse_typecasts`] drives it, as
    /// it drives type modifiers: the list comes first (gram.y applies it to
    /// a `c_expr`, and the oracle rejects `.` and `[` after a cast), and
    /// each subscript bound is parsed from that one frame, so one subscript
    /// level costs the stack of one type modifier level: that frame and one
    /// [`Parser::parse_expr`]. The work is in [`Parser::indirection_step`],
    /// [`Parser::push_bound`] and [`Parser::finish_indirection`], which are
    /// never on the recursion; the state is on the heap, and an error waits
    /// in it.
    ///
    /// **Depth.** Each subscript opens a nesting level at its `[`
    /// ([`Parser::enter`]), as a parenthesis does. An `A_Indirection` is one
    /// more than the highest of its `arg` and its `A_Indices`, and an
    /// `A_Indices` one more than its highest bound; `.name` and `.*` are
    /// leaves, like a `ColumnRef`'s fields. An `A_Indirection` higher than
    /// `max_depth` is [`Error::RecursionLimit`] at its first `.` or `[`, as
    /// a cast is at its `::`, so no tree pg-parser returns is higher than
    /// the bound.
    pub(super) fn at_indirection(&self) -> bool {
        self.peek()
            .is_some_and(|t| matches!(t.kind, TokenKind::Dot | TokenKind::LBracket))
    }

    /// The state for the list at the cursor, after the operand `base`
    /// (just parsed, so [`Parser::height`] is its height). It is on the heap
    /// because the frame that holds it is on the recursion. `base` was in
    /// parentheses if the token before the cursor is `)`: an atom is one
    /// token, never `)`.
    #[inline(never)]
    pub(super) fn start_indirection(&self, base: Box<Node>) -> Box<Indirection> {
        let paren = self
            .pos
            .checked_sub(1)
            .and_then(|at| self.tokens.get(at))
            .is_some_and(|t| t.kind == TokenKind::RParen);
        let kind = match &base.node {
            _ if paren => Base::Wrapped,
            Some(node::Node::ColumnRef(_)) => Base::ColumnRef,
            Some(node::Node::ParamRef(_)) => Base::Wrapped,
            _ => Base::None,
        };
        Box::new(Indirection {
            base: Some(base),
            kind,
            base_height: self.height,
            els: Vec::new(),
            first_subscript: None,
            star: false,
            indices_height: 0,
            at: self.pos,
            open: None,
            error: None,
        })
    }

    /// Read on from the cursor up to the next subscript bound (`true`: the
    /// caller parses it) or to the end of the list or an error (`false`;
    /// the error waits in [`Indirection::error`]).
    #[inline(never)]
    pub(super) fn indirection_step(&mut self, ind: &mut Indirection) -> bool {
        match self.read_indirection(ind) {
            Ok(bound) => bound,
            Err(e) => {
                ind.error = Some(e);
                false
            }
        }
    }

    /// [`Parser::indirection_step`], with `?`.
    fn read_indirection(&mut self, ind: &mut Indirection) -> Result<bool> {
        loop {
            if let Some(open) = ind.open.as_mut() {
                // After a bound: `]`, or the `:` of a slice.
                match self.peek() {
                    Some(t) if t.kind == TokenKind::RBracket => {
                        self.bump();
                        self.leave();
                        self.close_subscript(ind);
                        continue;
                    }
                    Some(t) if t.kind == TokenKind::Colon && !open.slice => {
                        self.bump();
                        open.slice = true;
                        open.lidx = open.uidx.take();
                        if self.peek().is_some_and(|t| t.kind == TokenKind::RBracket) {
                            continue;
                        }
                        open.item_start = self.pos;
                        return Ok(true);
                    }
                    t => return Err(self.after_subscript_bound(t, open.item_start)),
                }
            }
            let Some(t) = self.peek() else {
                return Ok(false);
            };
            if !matches!(t.kind, TokenKind::Dot | TokenKind::LBracket) {
                return Ok(false);
            }
            if ind.kind == Base::None {
                return Err(self.syntax(Some(t)));
            }
            if ind.star {
                return Err(improper_star(self.sql, t));
            }
            if t.kind == TokenKind::Dot {
                self.bump();
                self.attr(ind)?;
                continue;
            }
            // `[`: one nesting level until its `]`.
            self.enter(t)?;
            self.bump();
            ind.first_subscript.get_or_insert(ind.els.len());
            let mut open = OpenSubscript {
                slice: false,
                lidx: None,
                uidx: None,
                height: 0,
                item_start: self.pos,
            };
            match self.peek() {
                // `[:` : a slice with no lower bound.
                Some(c) if c.kind == TokenKind::Colon => {
                    self.bump();
                    open.slice = true;
                    open.item_start = self.pos;
                    let empty = self.peek().is_some_and(|t| t.kind == TokenKind::RBracket);
                    ind.open = Some(open);
                    if !empty {
                        return Ok(true);
                    }
                }
                // The oracle: `SELECT a[]`. `'[' a_expr ']'` needs a bound.
                Some(c) if c.kind == TokenKind::RBracket => return Err(self.syntax(Some(c))),
                _ => {
                    ind.open = Some(open);
                    return Ok(true);
                }
            }
        }
    }

    /// After a `.`: `attr_name` (`ColLabel`) or `*`. The oracle rejects
    /// anything else (`SELECT a.`, `SELECT a.$1`, `SELECT a.'x'`,
    /// `SELECT a.(b)`, `SELECT a.**`, `SELECT a.[1]`, `SELECT a.nulls first`,
    /// with `NULLS_LA`): in gram.y a `.` in an expression is followed only
    /// by `attr_name` or `*`.
    fn attr(&mut self, ind: &mut Indirection) -> Result<()> {
        let el = match self.peek() {
            Some(t) if is_star(self.sql, t) => {
                self.bump();
                ind.star = true;
                node::Node::AStar(AStar {})
            }
            Some(t) if is_col_label(&t.kind) => node::Node::String(PgString {
                sval: self.take_name(t)?,
            }),
            t => return Err(self.syntax(t)),
        };
        ind.els.push(Node { node: Some(el) });
        Ok(())
    }

    /// Add the bound `bound` (just parsed, so [`Parser::height`] is its
    /// height) to the open subscript.
    #[inline(never)]
    pub(super) fn push_bound(&self, ind: &mut Indirection, bound: Box<Node>) {
        if let Some(open) = ind.open.as_mut() {
            open.uidx = Some(bound);
            open.height = open.height.max(self.height + 1);
        }
    }

    /// The `]` of the open subscript was read: add its `A_Indices`.
    fn close_subscript(&self, ind: &mut Indirection) {
        let Some(open) = ind.open.take() else {
            return;
        };
        ind.indices_height = ind.indices_height.max(open.height);
        let indices = AIndices {
            is_slice: open.slice,
            lidx: open.lidx,
            uidx: open.uidx,
        };
        ind.els.push(Node {
            node: Some(node::Node::AIndices(Box::new(indices))),
        });
    }

    /// The error for `token`, which is not `]` or a slice's first `:`, after
    /// a subscript bound that started at token `start`. The oracle rejects
    /// `;` and the end of input (`SELECT a[1;`, `SELECT a[1`), what
    /// [`ends_expression`] names (`SELECT a[1 2]`, `SELECT a[b c]`,
    /// `SELECT a[1:2 'x']`, `SELECT a[b[1] 'x']`), `,` (`SELECT a[1,2]`),
    /// `)` (`SELECT a[1)`), a second `:` (`SELECT a[1:2:3]`), `AS`
    /// (`SELECT a[1 AS b]`) and `NULLS_LA` (`SELECT a[1 nulls first]`). In
    /// gram.y a bound is followed only by `]` or `:`, so none of them can
    /// continue it: `,` and `)` close nothing opened inside the brackets,
    /// `AS` after an `a_expr` outside parentheses is only `target_el`'s,
    /// and `NULLS_LA` is only in `opt_nulls_order`. A string or `$n` after
    /// a bare name is a typed literal (`SELECT a[b 'x']`), not built yet; so
    /// is an operator or another keyword.
    #[cold]
    #[inline(never)]
    fn after_subscript_bound(&self, token: Option<&Token>, start: usize) -> Error {
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Semicolon | TokenKind::Comma | TokenKind::RParen | TokenKind::Colon
                ) || ends_expression(t, self.is_bare_name(start))
                    || is_keyword(t, PgToken::As)
                    || is_keyword(t, PgToken::NullsLa) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token inside brackets"),
            None => self.syntax(None),
        }
    }

    /// The node for a whole indirection list (see the module docs), and the
    /// height bound.
    #[inline(never)]
    pub(super) fn finish_indirection(&mut self, ind: &mut Indirection) -> Result<Box<Node>> {
        if let Some(e) = ind.error.take() {
            return Err(e);
        }
        let Some(mut base) = ind.base.take() else {
            return Err(super::internal(
                self.peek().map_or(self.sql.len(), |t| t.span.start),
                "an indirection lost its base",
            ));
        };
        self.height = ind.base_height;
        if ind.els.is_empty() {
            return Ok(base);
        }
        let mut indirection = std::mem::take(&mut ind.els);
        if ind.kind == Base::ColumnRef {
            let split = ind.first_subscript.unwrap_or(indirection.len());
            let rest = indirection.split_off(split);
            if let Some(node::Node::ColumnRef(column)) = base.node.as_mut() {
                column.fields.append(&mut indirection);
            }
            if rest.is_empty() {
                return Ok(base);
            }
            indirection = rest;
        }
        let height = ind.base_height.max(ind.indices_height) + 1;
        if height > self.max_depth {
            let at = self
                .tokens
                .get(ind.at)
                .map_or(self.sql.len(), |t| t.span.start);
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: at,
            });
        }
        self.height = height;
        Ok(Box::new(Node {
            node: Some(node::Node::AIndirection(Box::new(AIndirection {
                arg: Some(base),
                indirection,
            }))),
        }))
    }
}

/// gram.y's `parser_yyerror("improper use of \"*\"")`, at the element after
/// the `*`. (PostgreSQL reports it when it reduces the whole list, at the
/// token after it.)
#[cold]
fn improper_star(sql: &str, token: &Token) -> Error {
    Error::Syntax {
        message: format!("improper use of \"*\" at or near \"{}\"", token.text(sql)),
        offset: token.span.start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::typename::tests::outcome_in_child;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{a_const, AConst, ColumnRef, Integer, ParamRef, ResTarget};

    /// Each target of the one `SELECT` in `sql`, as `(value, location)`.
    fn targets(sql: &str) -> Result<Vec<(Node, i32)>> {
        let tree = parse(sql)?.protobuf;
        let [raw] = tree.stmts.as_slice() else {
            panic!("{sql:?}: one statement");
        };
        let Some(node::Node::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref())
        else {
            panic!("{sql:?}: a SelectStmt");
        };
        Ok(select
            .target_list
            .iter()
            .map(|t| match &t.node {
                Some(node::Node::ResTarget(t)) => {
                    let ResTarget { val, location, .. } = t.as_ref();
                    (*val.clone().expect("a target value"), *location)
                }
                other => panic!("{sql:?}: a ResTarget, not {other:?}"),
            })
            .collect())
    }

    /// The values of the targets of the one `SELECT` in `sql`.
    fn values(sql: &str) -> Result<Vec<Node>> {
        Ok(targets(sql)?.into_iter().map(|(v, _)| v).collect())
    }

    fn wrap(node: node::Node) -> Node {
        Node { node: Some(node) }
    }

    fn name(sval: &str) -> Node {
        wrap(node::Node::String(PgString { sval: sval.into() }))
    }

    fn star() -> Node {
        wrap(node::Node::AStar(AStar {}))
    }

    fn colref(fields: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::ColumnRef(ColumnRef { fields, location }))
    }

    fn int(ival: i32, location: i32) -> Node {
        wrap(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        }))
    }

    fn param(number: i32, location: i32) -> Node {
        wrap(node::Node::ParamRef(ParamRef { number, location }))
    }

    fn index(uidx: Node) -> Node {
        wrap(node::Node::AIndices(Box::new(AIndices {
            is_slice: false,
            lidx: None,
            uidx: Some(Box::new(uidx)),
        })))
    }

    fn slice(lidx: Option<Node>, uidx: Option<Node>) -> Node {
        wrap(node::Node::AIndices(Box::new(AIndices {
            is_slice: true,
            lidx: lidx.map(Box::new),
            uidx: uidx.map(Box::new),
        })))
    }

    fn indirection(arg: Node, indirection: Vec<Node>) -> Node {
        wrap(node::Node::AIndirection(Box::new(AIndirection {
            arg: Some(Box::new(arg)),
            indirection,
        })))
    }

    /// `makeColumnRef`: the names before the first subscript are fields,
    /// the rest an `A_Indirection` (pg_query 6.1.1 `dump-ast`; the oracle
    /// side compares corpus/sql/m2c/indirection.sql).
    #[test]
    fn column_refs_split_at_the_first_subscript() {
        let sql = "SELECT a.b.c, \"A\".from.*, a[1], a.b[1].c[2:3].*, abort.int";
        assert_eq!(
            values(sql),
            Ok(vec![
                colref(vec![name("a"), name("b"), name("c")], 7),
                colref(vec![name("A"), name("from"), star()], 14),
                indirection(colref(vec![name("a")], 26), vec![index(int(1, 28))]),
                indirection(
                    colref(vec![name("a"), name("b")], 32),
                    vec![
                        index(int(1, 36)),
                        name("c"),
                        slice(Some(int(2, 41)), Some(int(3, 43))),
                        star(),
                    ]
                ),
                colref(vec![name("abort"), name("int")], 49),
            ])
        );
    }

    /// `[i]` is not a slice; `[l:u]` is, with either bound left out.
    #[test]
    fn slices_keep_omitted_bounds_empty() {
        let a = |at: i32, el: Node| indirection(colref(vec![name("a")], at), vec![el]);
        assert_eq!(
            values("SELECT a[1], a[:], a[1:], a[:2], a[$1:$2]"),
            Ok(vec![
                a(7, index(int(1, 9))),
                a(13, slice(None, None)),
                a(19, slice(Some(int(1, 21)), None)),
                a(26, slice(None, Some(int(2, 29)))),
                a(33, slice(Some(param(1, 35)), Some(param(2, 38)))),
            ])
        );
    }

    /// `PARAM opt_indirection` and `'(' a_expr ')' opt_indirection`: every
    /// element goes into an `A_Indirection` over the `$n` or the inner
    /// expression, even a name; nested parentheses nest them.
    #[test]
    fn params_and_parens_take_an_indirection() {
        assert_eq!(
            values("SELECT $1[1], $1.f, (a).b, (a).*, ((a).b).c, (a.b)[1]"),
            Ok(vec![
                indirection(param(1, 7), vec![index(int(1, 10))]),
                indirection(param(1, 14), vec![name("f")]),
                indirection(colref(vec![name("a")], 21), vec![name("b")]),
                indirection(colref(vec![name("a")], 28), vec![star()]),
                indirection(
                    indirection(colref(vec![name("a")], 36), vec![name("b")]),
                    vec![name("c")]
                ),
                indirection(
                    colref(vec![name("a"), name("b")], 46),
                    vec![index(int(1, 51))]
                ),
            ])
        );
    }

    /// `target_el: '*'`: a `ColumnRef` with one `A_Star`, the target and
    /// the `ColumnRef` both at the `*`.
    #[test]
    fn star_targets_match_the_oracle_dump() {
        assert_eq!(
            targets("SELECT *, a, *"),
            Ok(vec![
                (colref(vec![star()], 7), 7),
                (colref(vec![name("a")], 10), 10),
                (colref(vec![star()], 13), 13),
            ])
        );
    }

    /// The oracle rejects each one (corpus/negative/m2c has one file per
    /// case): a bad element after `.`, a `*` that is not last, a subscript
    /// that does not close, indirection after a constant or `DEFAULT`, and
    /// anything but `,`, `;` or a clause after a target `*`.
    #[test]
    fn invalid_indirection_is_a_syntax_error() {
        for (sql, offset) in [
            ("SELECT a.", 9),
            ("SELECT a.$1", 9),
            ("SELECT a.**", 9),
            ("SELECT a.nulls first", 9),
            ("SELECT a.*.b", 10),
            ("SELECT a.b.*.c", 12),
            ("SELECT a.*[1]", 10),
            ("SELECT (a).*.b", 12),
            ("SELECT $1.*[1]", 11),
            ("SELECT a[", 9),
            ("SELECT a[]", 9),
            ("SELECT a[1", 10),
            ("SELECT a[1:2:3]", 12),
            ("SELECT a[:1:]", 11),
            ("SELECT a[1,2]", 10),
            ("SELECT a[1)", 10),
            ("SELECT a[1 2]", 11),
            ("SELECT a[1 AS b]", 11),
            ("SELECT a[b[1] 'x']", 14),
            ("SELECT a[1] 'x'", 12),
            ("SELECT a.* $1", 11),
            ("SELECT (a).b 'x'", 13),
            ("SELECT 1[1]", 8),
            ("SELECT 'a'.b", 10),
            ("SELECT true.a", 11),
            ("SELECT default[1]", 14),
            ("SELECT *.a", 8),
            ("SELECT * a", 9),
            ("SELECT * AS a", 9),
            ("SELECT * )", 9),
            ("SELECT * from;", 13),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// The oracle accepts each one with grammar not built yet: a typed
    /// literal after a qualified name (`func_name Sconst`, and patch 01's
    /// `func_name PARAM`), an operator or a keyword inside brackets, a
    /// clause after a target `*`.
    #[test]
    fn unbuilt_neighbors_are_unsupported() {
        for (sql, offset) in [
            ("SELECT a.b 'x'", 11),
            ("SELECT a.b.c $1", 13),
            ("SELECT (a.b 'x')", 12),
            ("SELECT a[b 'x']", 11),
            ("SELECT a[b.c 'x']", 13),
            ("SELECT a[1 + 2]", 11),
            ("SELECT a[b IS NULL]", 11),
            ("SELECT * FROM t", 9),
            ("SELECT a.*+1", 10),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// A subscript opens a nesting level at its `[`, and an `A_Indirection`
    /// counts in the tree height: `a[1]` is two nodes high
    /// (`A_Indirection`, `A_Indices` over the constant), `(a).b` one.
    #[test]
    fn subscripts_and_indirection_are_bounded_by_max_depth() {
        let limit = |sql: &str, max_depth: usize| match parse_with_options(
            sql,
            ParserOptions { max_depth },
        ) {
            Ok(_) => None,
            Err(Error::RecursionLimit { limit, offset }) => {
                assert_eq!(limit, max_depth, "{sql:?}");
                Some(offset)
            }
            Err(e) => panic!("{sql:?}: {e:?}"),
        };
        // The `[` opens level 1.
        assert_eq!(limit("SELECT a[1]", 0), Some(8));
        // Level 1 is open, but the tree is two high.
        assert_eq!(limit("SELECT a[1]", 1), Some(8));
        assert_eq!(limit("SELECT a[1]", 2), None);
        assert_eq!(limit("SELECT a[:]", 1), None);
        assert_eq!(limit("SELECT $1.f", 0), Some(9));
        assert_eq!(limit("SELECT $1.f", 1), None);
        // Names, `.*` and a ColumnRef's own fields add no height.
        assert_eq!(limit("SELECT a.b.c.*", 0), None);
        assert_eq!(limit("SELECT (a).b", 1), None);
        assert_eq!(limit("SELECT ((a).b).c", 2), None);
        // Two levels of brackets, but the tree is four high: the height
        // bound stops it at the outer list's `[`.
        assert_eq!(limit("SELECT a[a[1]]", 2), Some(8));
        assert_eq!(limit("SELECT a[a[1]]", 4), None);
        // A cast over an indirection is one more.
        assert_eq!(limit("SELECT $1.f::a", 1), Some(11));
        assert_eq!(limit("SELECT $1.f::a", 2), None);
        // Siblings do not add up.
        assert_eq!(limit("SELECT a[1][2][3], a[1]", 2), None);
    }

    /// Deep indirection gives `Ok` or `RecursionLimit` on a 256 KiB debug
    /// thread at `max_depth`, `max_depth + 2` and 10^5 levels, never a
    /// stack overflow (parser::typename::tests::stack_child runs each case
    /// in a child process). The tree bound stops `a[a[...]]` (two nodes
    /// a level) at 129 levels, at the outermost `[`, and `((1)[1])[1]` (one
    /// a level over an `A_Indices` of height 1) at 256.
    #[test]
    fn deep_indirection_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for (shape, at_max) in [
            ("subscripts", false),
            ("slices", false),
            ("param_subscripts", false),
            ("paren_fields", true),
            ("paren_subscripts", false),
            ("subscript_parens", true),
            ("subscript_typmods", false),
        ] {
            for levels in [max, max + 2, 100_000] {
                let outcome = outcome_in_child(&format!("{shape} {levels} 0"));
                if levels == max && at_max {
                    assert_eq!(outcome, "Ok", "{shape} x{levels}");
                } else {
                    assert!(
                        outcome.starts_with("RecursionLimit { limit: 256,"),
                        "{shape} x{levels}: {outcome}"
                    );
                }
            }
        }
        let limit_at =
            |offset: usize| format!("{:?}", Error::RecursionLimit { limit: 256, offset });
        assert_eq!(outcome_in_child(&format!("subscripts {} 0", max / 2)), "Ok");
        assert_eq!(
            outcome_in_child(&format!("subscripts {} 0", max / 2 + 1)),
            limit_at(8)
        );
    }
}
