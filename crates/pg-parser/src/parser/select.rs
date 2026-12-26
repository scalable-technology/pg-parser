//! The `SELECT` statement: gram.y's `SelectStmt` (third_party/postgresql/gram.y
//! line 12678), `select_with_parens` (12682), `select_no_parens` (12698),
//! `select_clause` (12757) and `simple_select` (12790) with its target list
//! (`opt_target_list`, `target_list`, `target_el`: 17079 to 17088),
//! `distinct_clause` and `opt_all_clause` (13066, 13071), `into_clause`
//! (12979, with `OptTempTableName` 12999), `where_clause` (13909),
//! `group_clause` (13291), `having_clause` (13357), the set operations
//! (`UNION`, `INTERSECT`, `EXCEPT` in `simple_select`), the placement of
//! `sort_clause` (13086; parser/sort.rs reads its `sortby_list`),
//! `select_limit` (13116, with `limit_clause` 13147 and `offset_clause`
//! 13211), `for_locking_clause` (13362), `values_clause` (13407) and
//! `TABLE relation_expr` (in `simple_select`).
//!
//! Lane: M3a-1 (DISTINCT, WHERE, GROUP BY, HAVING, INTO, and the SelectStmt
//! context), M3a-5 (VALUES, TABLE), M3c-1 (set operations and
//! `select_with_parens` at a statement's start) and M3c-2 (ORDER BY,
//! LIMIT / OFFSET / FETCH, locking). Built so far: the target list of a
//! seed `SELECT` (M2a to M2e), moved here from parser/mod.rs by M3a-0, which
//! made the rest of this file a skeleton. mod.rs's `parse_stmt` routes
//! `SELECT`, `VALUES`, `TABLE`, `WITH`, `WITH_LA` and `(` here
//! ([`Parser::parse_select_stmt`]); a `FROM` after a target list (or right
//! after `SELECT`) ends it, and parser/from.rs reads the FROM clause
//! ([`Parser::read_from_clause`], M3a-2); any other clause keyword after a
//! target list is [`Parser::unbuilt_clause`]'s, which routes `WINDOW` to
//! parser/window.rs.

use super::expr::{self, ends_expression, Class};
use super::indirection::is_star;
use super::names::{is_bare_col_label, is_col_label};
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AStar, ColumnRef, LimitOption, Node, ResTarget, SelectStmt, SetOperation,
    Token as PgToken,
};

/// The target list [`Parser::read_targets`] is reading. On the heap: in a
/// subquery the frame that holds it is on the recursion.
pub(super) struct Targets {
    pub(super) list: Vec<Node>,
    /// The byte offset of the target whose expression is being read: its
    /// `ResTarget`'s location.
    location: i32,
    /// The height of the tallest target value read so far.
    pub(super) tallest: usize,
    /// The list ended.
    done: bool,
    /// The error that ended the list, once one happened.
    pub(super) error: Option<Error>,
    /// The `from_clause` after the list (parser/from.rs, M3a-2).
    pub(super) from_clause: Vec<Node>,
    /// The height of its tallest item.
    pub(super) from_tallest: usize,
}

impl Targets {
    /// The height of the `SelectStmt` of this list and its FROM clause:
    /// one higher than its tallest `ResTarget` (one higher than its value)
    /// or FROM item, or a leaf (0) with neither.
    pub(super) fn select_height(&self) -> usize {
        let targets = (!self.list.is_empty()).then_some(self.tallest + 1);
        let from = (!self.from_clause.is_empty()).then_some(self.from_tallest);
        targets.max(from).map_or(0, |h| h + 1)
    }

    /// The `SelectStmt` of this list and its FROM clause, taken out.
    pub(super) fn take_select(&mut self) -> Node {
        select_stmt(
            std::mem::take(&mut self.list),
            std::mem::take(&mut self.from_clause),
        )
    }
}

/// The `SelectStmt` of a `SELECT`: its target list and FROM clause.
#[inline(never)]
pub(super) fn select_stmt(target_list: Vec<Node>, from_clause: Vec<Node>) -> Node {
    let select = SelectStmt {
        target_list,
        from_clause,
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
    /// `SELECT [target [, target]*]`, in a top-level statement. An empty
    /// target list is valid PostgreSQL (`SELECT;`). Every other start is
    /// [`Parser::parse_other_select_stmt`]'s.
    ///
    /// (Before M3a-0, mod.rs's `parse_select` read the `SELECT` form. Its
    /// body is here, not in a function of its own, and the other starts are
    /// in a function of their own, so the frames below the target list
    /// stay as they were: the 256 KiB measure of nested parentheses is
    /// unchanged.)
    pub(super) fn parse_select_stmt(&mut self, token: &'a Token) -> Result<Node> {
        if !is_keyword(token, PgToken::Select) {
            return self.parse_other_select_stmt(token);
        }
        self.bump();
        let mut targets = self.read_targets();
        if let Some(e) = targets.error.take() {
            return Err(e);
        }
        Ok(targets.take_select())
    }

    /// A [`Parser::parse_select_stmt`] start that is not `SELECT`:
    /// - `WITH` or `WITH_LA`: a `with_clause` before the statement
    ///   (parser/cte.rs, [`Parser::parse_with_stmt`]);
    /// - not built yet, so Unsupported at `token` as before M3a-0: `VALUES`
    ///   and `TABLE` (M3a-5), and `(`, a `select_with_parens` (M3c-1).
    #[inline(never)]
    fn parse_other_select_stmt(&mut self, token: &'a Token) -> Result<Node> {
        if is_keyword(token, PgToken::With) || is_keyword(token, PgToken::WithLa) {
            return self.parse_with_stmt(token);
        }
        Err(self.unsupported(token, "statement"))
    }

    /// The target list after `SELECT` (the cursor), up to the token that
    /// ends it ([`Parser::ends_target_list`]): the end of input or `;` in a
    /// top-level statement, the `)` of a subquery (M2e-8,
    /// [`Parser::subquery`]). An error waits in [`Targets::error`].
    ///
    /// Each target is `expr [[AS] alias]` as a `ResTarget`, or `*`.
    /// `target_el: a_expr AS ColLabel | a_expr BareColLabel | a_expr`: after
    /// `AS` any keyword is a label ([`is_col_label`]); without `AS` only a
    /// `BARE_LABEL` keyword is ([`Parser::is_bare_label`]). A target is
    /// complete when it has a label or is `*`: nothing may continue it
    /// ([`Parser::after_target`]).
    ///
    /// **Stack.** In a subquery this frame is on the recursion (a subquery
    /// in a target of a subquery, parser/sublink.rs), so it holds only a
    /// `Box` of the state and one value, as [`Parser::parse_expr`] does; the
    /// work is in [`Parser::target_step`] and [`Parser::push_target`],
    /// which are never on the recursion.
    #[inline(never)]
    pub(super) fn read_targets(&mut self) -> Box<Targets> {
        let mut targets = self.start_targets();
        while self.target_step(&mut targets) {
            let val = self.parse_expr();
            self.push_target(&mut targets, val);
        }
        if targets.error.is_none() && self.at_from_clause() {
            self.read_from_clause(&mut targets);
        }
        targets
    }

    /// The state of [`Parser::read_targets`]: done at once if the list is
    /// empty (`SELECT;`, `(SELECT)`).
    #[inline(never)]
    fn start_targets(&self) -> Box<Targets> {
        Box::new(Targets {
            list: Vec::new(),
            location: 0,
            tallest: 0,
            done: self.ends_target_list(self.peek()) || self.at_from_clause(),
            error: None,
            from_clause: Vec::new(),
            from_tallest: 0,
        })
    }

    /// Read on to the next target's expression (true: the caller parses
    /// it), reading each `*` target whole on the way; false once the list
    /// ended or an error waits.
    #[inline(never)]
    fn target_step(&mut self, targets: &mut Targets) -> bool {
        while !targets.done && targets.error.is_none() {
            match self.target_start(targets) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(e) => targets.error = Some(e),
            }
        }
        false
    }

    /// The start of the next target: `*`, read whole with the token after
    /// it (false), or an expression's first token, which
    /// [`Parser::target_start_error`] checks (true).
    fn target_start(&mut self, targets: &mut Targets) -> Result<bool> {
        let Some(token) = self.peek() else {
            // PostgreSQL: `SELECT 1,` is a syntax error at end of input.
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        if is_star(self.sql, token) {
            self.bump();
            let target = self.parse_star_target(location)?;
            targets.list.push(target);
            self.after_target_el(targets, true)?;
            return Ok(false);
        }
        if let Some(e) = self.target_start_error(token, targets.list.is_empty()) {
            return Err(e);
        }
        targets.location = location;
        Ok(true)
    }

    /// Add the target whose value [`Parser::parse_expr`] returned, or keep
    /// its error.
    #[inline(never)]
    fn push_target(&mut self, targets: &mut Targets, val: Result<Box<Node>>) {
        let result = match val {
            Ok(val) => self.finish_target(targets, val),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            targets.error = Some(e);
        }
    }

    /// The target's alias after its value `val` (just parsed, so
    /// [`Parser::height`] is its height), its `ResTarget`, then the token
    /// after it.
    fn finish_target(&mut self, targets: &mut Targets, val: Box<Node>) -> Result<()> {
        targets.tallest = targets.tallest.max(self.height);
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
            location: targets.location,
        };
        targets.list.push(Node {
            node: Some(node::Node::ResTarget(Box::new(target))),
        });
        self.after_target_el(targets, complete)
    }

    /// The token after a whole target: `,` (the next target follows), the
    /// end of the list ([`Parser::ends_target_list`]), or the error
    /// [`Parser::after_target`] names; the end of input in a subquery is the
    /// oracle's syntax error (`SELECT (SELECT 1`).
    fn after_target_el(&mut self, targets: &mut Targets, complete: bool) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            t if self.ends_target_list(t) => {
                targets.done = true;
                Ok(())
            }
            Some(_) if self.at_from_clause() => {
                targets.done = true;
                Ok(())
            }
            Some(t) => Err(self.after_target(t, complete)),
            None => Err(self.syntax(None)),
        }
    }

    /// Whether `token` ends the target list: in a top-level statement the
    /// end of input or `;`, in a subquery its `)` (M2e-8).
    fn ends_target_list(&self, token: Option<&Token>) -> bool {
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// Whether `token` ends the target list of the subquery being read
    /// ([`Parser::subquery`]): its `)`; in the `select_no_parens` of
    /// `JSON_ARRAY(SELECT ...)` (M2e-10, [`Parser::json_query`]) also
    /// `FORMAT_LA` and `RETURNING`, which gram.y lets follow it there (the
    /// oracle: `json_array(select 1 format json)`,
    /// `json_array(select 1 returning text)`, and the target named `and`
    /// in `json_array(select 1 and returning text)`). `false` outside a
    /// subquery.
    pub(super) fn closes_subquery(&self, token: &Token) -> bool {
        self.subquery.is_some()
            && (token.kind == TokenKind::RParen
                || (self.json_query.is_some()
                    && self.json_query == self.subquery
                    && (is_keyword(token, PgToken::FormatLa)
                        || is_keyword(token, PgToken::Returning))))
    }

    /// The error for a keyword at the start of a target that no target
    /// takes there, if `token` is one. `first`: right after `SELECT`.
    /// (Keywords that start nothing anywhere are [`Parser::parse_atom`]'s.)
    /// Each is proven by the correct prefix property (parser/expr.rs): the
    /// oracle's error is at the token named, so no follow token changes it.
    ///
    /// After `SELECT`, `simple_select` reads `opt_all_clause` or
    /// `distinct_clause`, then `opt_target_list`, then `into_clause`,
    /// `from_clause`, `where_clause`, `group_clause`, `having_clause`,
    /// `window_clause`, and `select_no_parens` then a set operation,
    /// `ORDER BY`, `LIMIT`, `OFFSET`, `FETCH` or `FOR` ([`SELECT_CLAUSES`]).
    /// So with an empty target list:
    /// - `SELECT`, `TABLE`, `WITH`, `WITH_LA` and `VARIADIC` start nothing
    ///   (a subquery needs `(` first; `VARIADIC` is only an argument's), a
    ///   syntax error at the keyword (`SELECT select`, `SELECT with time`,
    ///   `SELECT variadic a`); after `,` also;
    /// - a clause keyword or `DISTINCT` takes at least one more token, so
    ///   the end of input or `;` right after it is a syntax error there
    ///   (`SELECT from`, `SELECT where;`, `SELECT distinct`; `SELECT all`
    ///   is valid), and in a subquery its `)` (`SELECT (SELECT from)`,
    ///   `(SELECT distinct)`; `(SELECT all)` is valid);
    /// - one of them or `ALL` followed by `.` is a syntax error at the `.`:
    ///   none of the clauses, target lists or set operations starts with
    ///   `.` (`SELECT from.a`, `SELECT all.a`);
    /// - `FROM`, `GROUP`, `ORDER`, `INTO`, `FETCH`, `FOR`, `WINDOW`,
    ///   `UNION`, `INTERSECT` and `EXCEPT` followed by a constant or `$n`:
    ///   what follows each starts with a name, a keyword or `(` (a
    ///   `from_list`, `BY`, an `into_clause`'s table name, `FIRST`/`NEXT`,
    ///   a locking strength, a window name, a `select_clause` or
    ///   `ALL`/`DISTINCT`), so a syntax error at the constant
    ///   (`SELECT from 'x'`, `SELECT union 1`). `WHERE`, `HAVING`, `LIMIT`,
    ///   `OFFSET`, `ALL` and `DISTINCT` take an expression, so a constant
    ///   is valid there (M3).
    ///
    /// After `,` a target must follow, so every clause keyword, `ALL` and
    /// `DISTINCT` is a syntax error at the keyword (`SELECT 1, from t`,
    /// `SELECT 1, all`).
    ///
    /// Each rule holds in a subquery too (M2e-8): the same clauses follow
    /// its `SELECT`, and the oracle gives each error at the same token
    /// (`SELECT (SELECT select)`, `(SELECT variadic a)`,
    /// `(SELECT from.a)`, `(SELECT from 1)`, `(SELECT 1, from)`,
    /// `(SELECT 1, all)`).
    fn target_start_error(&self, token: &Token, first: bool) -> Option<Error> {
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
        if !first {
            return (clause || matches!(id, PgToken::All | PgToken::Distinct))
                .then(|| self.syntax(Some(token)));
        }
        let next = self.tokens.get(self.pos + 1);
        let needs_more = clause || id == PgToken::Distinct;
        let bad = match next {
            None => needs_more,
            Some(t) if t.kind == TokenKind::Semicolon => needs_more,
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
    /// closes a subquery, or a keyword that starts a clause (`FROM t`). The
    /// oracle rejects every other token (`SELECT * a`, `* "a"`, `* 1`,
    /// `* 'x'`, `* $1`, `* B'1'`, `* (`, `* )`, `* [`, `* .`, `* ::`,
    /// `* *`, `* +`, `* -`, `* ]`) and `AS` (`SELECT * AS a`: no alias).
    /// Other keywords are what [`Parser::after_target`] says of a complete
    /// target: nothing continues a `*`.
    fn parse_star_target(&mut self, location: i32) -> Result<Node> {
        match self.peek() {
            None => {}
            Some(t) if matches!(t.kind, TokenKind::Comma | TokenKind::Semicolon) => {}
            // The `)` of a subquery (`SELECT (SELECT *)`); the end and `;`
            // there are [`Parser::after_target_el`]'s errors.
            Some(t) if self.closes_subquery(t) => {}
            Some(_) if self.at_from_clause() => {}
            Some(t) if is_keyword(t, PgToken::As) => return Err(self.syntax(Some(t))),
            Some(t) if matches!(t.kind, TokenKind::Keyword { .. }) => {
                return Err(self.after_target(t, true))
            }
            Some(t) => return Err(self.syntax(Some(t))),
        }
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
        Ok(Node {
            node: Some(node::Node::ResTarget(Box::new(target))),
        })
    }

    /// Whether `token`, right after a target's expression, is its bare
    /// alias (`a_expr BareColLabel`).
    ///
    /// A `BARE_LABEL` keyword that gram.y also lets follow an `a_expr`
    /// inside it (`a_expr AND a_expr`, `OR`, `IS ...`, `AT TIME ZONE`,
    /// `BETWEEN`, `COLLATE`, `IN`, `LIKE`, `ILIKE`, `SIMILAR TO`, and
    /// `OPERATOR(...)` in `qual_Op` / `subquery_Op`) is the alias only when
    /// the target ends right after it (`SELECT 1 and, 2`): none of those
    /// rules ends at the keyword, so the parser reduces it to a label. With
    /// anything else after it, it may continue the expression
    /// (`SELECT 1 and b`, `SELECT 1 in (1)`), which is not built yet. In a
    /// subquery its `)` ends the target too: the oracle names the target
    /// `and` in `SELECT (SELECT 1 and)` (M2e-8). The
    /// other keywords that follow an expression in gram.y are not
    /// `BARE_LABEL` (`ISNULL`, `NOTNULL`, `OVERLAPS`, `FROM`, ...) or come
    /// only inside parentheses (`FROM`, `FOR`, `PLACING`, `USING`, ...).
    fn is_bare_label(&self, token: &Token) -> bool {
        if !is_bare_col_label(&token.kind) {
            return false;
        }
        if !continues_expression(token) {
            return true;
        }
        self.tokens.get(self.pos + 1).is_none_or(|next| {
            matches!(next.kind, TokenKind::Comma | TokenKind::Semicolon)
                || self.closes_subquery(next)
        })
    }

    /// A token after a whole target that is not `,`, `;` or the end. The oracle
    /// rejects:
    /// - `)` with no `(` open (`SELECT 1)`, `SELECT 1 a)`, `SELECT (1))`);
    /// - what [`ends_expression`] names (`SELECT 1 1`, `SELECT 1 a b`,
    ///   `SELECT 'a' 'b'`, `SELECT 1 a 'x'`, `SELECT 1 abort b`,
    ///   `SELECT a 'x' 'y'`, `SELECT coalesce 'x'`);
    /// - `NULLS_LA` (`SELECT 1 nulls first`): gram.y has it only in
    ///   `opt_nulls_order`, after a sort key, never after a target;
    /// - `]` (`SELECT a]`): it closes only a `[`, and none is open;
    /// - a clause keyword ([`SELECT_CLAUSES`]) at the end of the statement
    ///   (`SELECT 1 from`, `SELECT a from;`, `SELECT 1 where`,
    ///   `SELECT a group;`): each takes at least one more token
    ///   (`FROM from_list`, never empty; `WHERE a_expr`, `GROUP BY`,
    ///   `UNION select_clause`, `LIMIT select_limit_value`, `FOR UPDATE`,
    ///   ...). Every other `FROM` after an expression is inside
    ///   parentheses (`EXTRACT(a FROM b)`) or after `IS DISTINCT`;
    /// - when the target is `complete` (it has a label, or is `*`), any
    ///   token but a clause keyword (`SELECT 1 abort abort`,
    ///   `SELECT 1 AS a not`, `SELECT * isnull`, `SELECT 1 a + 1`): a
    ///   `target_el` ends at its label or `*`, and what may follow a
    ///   `target_list` in a `SELECT` statement is `,`, `;`, the end, or a
    ///   clause;
    /// - a keyword of [`NEVER_AFTER_TARGET`].
    ///
    /// Anything else may be valid (an operator, `FROM t`, `ISNULL`, ...),
    /// so it is Unsupported.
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
        let id = match token.kind {
            TokenKind::Keyword { token: id, .. } => Some(id),
            _ => None,
        };
        if id.is_some_and(|id| SELECT_CLAUSES.contains(&id)) {
            return match self.tokens.get(self.pos + 1) {
                None => self.syntax(None),
                Some(next) if next.kind == TokenKind::Semicolon => self.syntax(Some(next)),
                Some(next) if self.closes_subquery(next) => self.syntax(Some(next)),
                Some(_) => self.unbuilt_clause(token),
            };
        }
        if complete || id.is_some_and(|id| NEVER_AFTER_TARGET.contains(&id)) {
            return self.syntax(Some(token));
        }
        self.unsupported(token, "token after a target")
    }

    /// The error for the clause keyword `token` (the cursor; one of
    /// [`SELECT_CLAUSES`]) after a whole target, with a token after it
    /// ([`Parser::after_target`]). `FROM` never gets here: M3a-2 built it,
    /// and the target list ends at it ([`Parser::at_from_clause`],
    /// parser/from.rs). None of the others is built yet, so each is
    /// Unsupported at the keyword, as before M3a-0: `WINDOW`
    /// ([`Parser::unbuilt_window_clause`], parser/window.rs, M3c-3) in its
    /// module; `INTO`, `WHERE`, `GROUP` and `HAVING` (M3a-1), `UNION`,
    /// `INTERSECT` and `EXCEPT` (M3c-1), and `ORDER`, `LIMIT`, `OFFSET`,
    /// `FETCH` and `FOR` (M3c-2) here.
    fn unbuilt_clause(&self, token: &Token) -> Error {
        if is_keyword(token, PgToken::Window) {
            return self.unbuilt_window_clause(token);
        }
        self.unsupported(token, "token after a target")
    }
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

/// The `BARE_LABEL` keywords that gram.y lets follow an `a_expr` inside a
/// larger `a_expr` (see [`Parser::is_bare_label`]).
fn continues_expression(token: &Token) -> bool {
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
    use crate::{parse, Error};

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
}
