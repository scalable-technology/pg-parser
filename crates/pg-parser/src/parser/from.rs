//! The `FROM` clause: gram.y's `from_clause` and `from_list`
//! (third_party/postgresql/gram.y lines 13433, 13438), `table_ref` (13446),
//! `joined_table` (13554) with `join_type` (13723) and `join_qual` (13746),
//! `alias_clause`, `opt_alias_clause` and `func_alias_clause` (13645,
//! 13670, 13694), `relation_expr` (13757), `relation_expr_list` (13796),
//! `relation_expr_opt_alias` (13811), `tablesample_clause` (13836) with
//! `opt_repeatable_clause` (13850), and `func_table` (13867) with
//! `rowsfrom_item`, `rowsfrom_list`, `opt_col_def_list` and
//! `opt_ordinality` (13891 to 13904). The `xmltable` and `json_table` FROM
//! items are parser/xmltable.rs's and parser/json_table.rs's.
//!
//! Lane: M3a-2 (relations, aliases, TABLESAMPLE, subqueries, LATERAL),
//! M3a-3 (joins) and M3a-4 (function tables).
//!
//! **Built (M3a-2).** `FROM from_list`, a clause of parser/select.rs's
//! `simple_select` ([`Parser::read_simple_select`]): after the target list
//! (an empty one too: `SELECT FROM t`, `SELECT ALL FROM t`) and `INTO`,
//! before `WHERE`, `GROUP BY` and `HAVING`, in every context a SELECT is
//! read in: a top-level statement, every subquery of M2e
//! (parser/sublink.rs, parser/json.rs) and a FROM item's. select.rs's loop
//! takes this module's steps ([`Parser::new_from_list`],
//! [`Parser::next_from_part`]) and reads what they ask for: a subquery
//! item's `select_with_parens` ([`Step::Subquery`]) or a TABLESAMPLE
//! expression ([`Step::Expr`]). Each `table_ref` is one of:
//!
//! - `relation_expr opt_alias_clause [tablesample_clause]`: a `RangeVar`
//!   (`qualified_name`: `t`, `s.t`, `c.s.t`; `inh` true but after `ONLY`;
//!   `relpersistence` `p`; `location` the name's first token, after
//!   `ONLY` and its `(` too), its `Alias` in `alias`; with TABLESAMPLE a
//!   `RangeTableSample` over it (`method` the `func_name`'s `String`s,
//!   `args`, `repeatable`, `location` the method's first token);
//! - `[LATERAL] select_with_parens opt_alias_clause`: a `RangeSubselect`
//!   (`lateral`, `subquery` the `SelectStmt`, `alias`). The alias is
//!   optional (PostgreSQL 16 on: `SELECT * FROM (SELECT 1)`).
//!
//! `alias_clause`: `[AS] ColId ['(' name_list ')']`, the names `String`s.
//!
//! **Not built (Unsupported, never Ok).** Joins (M3a-3): a join keyword
//! after a `table_ref`, and a `(` that does not start a
//! `select_with_parens`, which may be a parenthesized `joined_table`
//! (`(t JOIN u ON true)`, `((SELECT 1) s JOIN u ON true)`). Function tables
//! (M3a-4): a name followed by `(`, `ROWS FROM`, the SQL value functions
//! (`CURRENT_DATE`, `USER`, ...), `CAST`, `LATERAL` before any of them.
//! `XMLTABLE (` and `JSON_TABLE (` route to their stubs
//! ([`Parser::unbuilt_xmltable`], [`Parser::unbuilt_json_table`]). `t.*`
//! and `t[1]` (gram.y's `check_qualified_name` rejects them once the name
//! is reduced, at a later token). The clauses after the list that M3c
//! builds (`WINDOW`, a set operation, `ORDER BY`, `LIMIT`, `OFFSET`,
//! `FETCH`, `FOR`) are parser/select.rs's `clause_keyword_error`'s.
//!
//! **What may follow a `table_ref`** (the oracle, every kwlist.h keyword
//! after `FROM r`, `FROM r x`, `FROM (SELECT 1)` and `FROM (SELECT 1) x`):
//! `,` and the end of the SELECT (the end of input or `;` in a statement,
//! the subquery's `)` in one, [`Parser::closes_subquery`]); a clause
//! keyword, which ends the list (parser/select.rs reads WHERE, GROUP BY
//! and HAVING, and names the error of the rest: `FROM r INTO x` and
//! `FROM r FROM u` at the keyword, M3a-1's order rule; `FROM r where` at
//! the end); a join keyword (`CROSS`, `FULL`, `INNER`, `JOIN`, `LEFT`,
//! `NATURAL`, `RIGHT`), a syntax error at the token after it when that
//! ends the SELECT; every other token is a syntax error at it (`FROM r x
//! abort`, `FROM r x and`, `FROM r x .`, `FROM r x +`, `FROM (SELECT 1) s
//! TABLESAMPLE`). Before its alias a relation or a subquery takes every
//! `ColId` as its alias.
//!
//! **The label rules at the FROM boundary (decision D-f)**, re-proved with
//! the oracle at top level, in a subquery and in `JSON_ARRAY(SELECT ...)`
//! (`tests::rules_at_the_from_boundary_are_syntax_errors`,
//! `tests::from_is_a_clause_of_the_simple_select`): a `BARE_LABEL`
//! operator keyword right before `FROM` is the target's label
//! (`SELECT 1 and FROM t`, parser/select.rs's `is_bare_label`); after a
//! FROM item or its alias no keyword is a label (`FROM t x and` at `and`);
//! after a clause's `a_expr` or a TABLESAMPLE argument a label operator is
//! the operator, so the error is at the token after it (`WHERE b and)` at
//! the `)`, `TABLESAMPLE system (a and, b)` at the `,`:
//! [`Parser::after_clause_expr`]).
//!
//! **Depth and height.** Each `(` of a subquery opens a nesting level
//! (parser/sublink.rs's [`Parser::parse_subquery_operand`] reads it), as do
//! TABLESAMPLE's `(` and REPEATABLE's `(`; alias column lists recurse into
//! nothing. Heights ([`Parser::height`]): a `RangeVar` is a leaf (0; its
//! `Alias` and names add nothing, as a `ColumnRef`'s fields do); a
//! `RangeSubselect` is one higher than its `SelectStmt`; a
//! `RangeTableSample` one higher than its tallest argument or REPEATABLE
//! expression (at least 1, over its `RangeVar`); a `SelectStmt` one higher
//! than its tallest child, a FROM item among them (parser/select.rs's
//! `SimpleSelect::height`).
//! A FROM item higher than `max_depth` is [`Error::RecursionLimit`].
//!
//! **Stack.** One level of `FROM (SELECT ... FROM (SELECT ...))` is
//! [`Parser::parse_subquery_operand`], [`Parser::read_simple_select`] and
//! parser/select.rs's `read_from_subquery`, which holds the subquery's
//! value; the list's state is boxed in the SELECT's ([`FromList`]), and
//! the work is in this module's steps and [`Parser::push_subselect`],
//! never on the recursion. A TABLESAMPLE or REPEATABLE expression is one
//! [`Parser::parse_expr`] from the same loop ([`Step::Expr`]).
//!
//! Measured (M3a-2 on M3a-1, debug build, aarch64 macOS): the deepest
//! nesting that parses and drops on a 256 KiB thread with the depth bound
//! lifted, one child process per probe
//! (`tests::deepest_from_nesting_on_a_small_stack`, ignored by default):
//! 301 levels of `FROM (SELECT * FROM (...) s) s`, of `LATERAL (...)` and
//! of `FROM ((...)) s` (870 bytes a level; the last opens two levels
//! each); 141 of a scalar subquery around a FROM subquery and of a scalar
//! subquery in the WHERE of a FROM subquery (1859 bytes, two levels each);
//! 249 of a subquery in a TABLESAMPLE argument (1052 bytes, two levels
//! each). Each is under the 1000 bytes a `max_depth` level may cost
//! (decision D-c), so each `(` opens one level. The tree bound stops each
//! first: 127, 51, 63 and 85 levels at `max_depth` 256
//! ([`Error::RecursionLimit`] one level more). parser/sublink.rs's scalar
//! subquery level grew from 956 to 970 bytes (274 to 270 levels): the loop
//! of [`Parser::read_simple_select`] has a second arm.

use super::expr::{self, Class};
use super::indirection::is_star;
use super::names::{is_col_id, is_col_label, is_type_function_name};
use super::select::is_select_clause;
use super::sublink::starts_select;
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, Alias, Node, RangeSubselect, RangeTableSample, RangeVar, String as PgString,
    Token as PgToken,
};

/// The keywords that start a join after a `table_ref` (`joined_table`,
/// `join_type`). Each takes at least one more token.
const JOIN_KEYWORDS: [PgToken; 7] = [
    PgToken::Cross,
    PgToken::Full,
    PgToken::InnerP,
    PgToken::Join,
    PgToken::Left,
    PgToken::Natural,
    PgToken::Right,
];

/// The reserved (and one `type_func_name`) keywords that are a whole
/// `func_expr_common_subexpr` with no parentheses: a function table
/// (M3a-4) as a `table_ref`. The oracle accepts `SELECT * FROM <kw>` for
/// exactly these of the reserved and `type_func_name` keywords.
const VALUE_FUNCTIONS: [PgToken; 12] = [
    PgToken::CurrentCatalog,
    PgToken::CurrentDate,
    PgToken::CurrentRole,
    PgToken::CurrentSchema,
    PgToken::CurrentTime,
    PgToken::CurrentTimestamp,
    PgToken::CurrentUser,
    PgToken::Localtime,
    PgToken::Localtimestamp,
    PgToken::SessionUser,
    PgToken::SystemUser,
    PgToken::User,
];

/// The FROM list parser/select.rs's loop is reading (its `SimpleSelect`
/// holds it). On the heap: in a subquery that state is on the recursion.
pub(super) struct FromList {
    items: Vec<Node>,
    /// The height of the tallest item so far, if it has one.
    tallest: Option<usize>,
    /// The subquery item whose `select_with_parens` the caller reads next.
    sub: Option<SubItem>,
    /// The TABLESAMPLE clause whose expressions the caller reads.
    sample: Option<Box<Sample>>,
    /// The list ended.
    done: bool,
    /// The error that ended the list, once one happened.
    error: Option<Error>,
}

impl FromList {
    /// The list ended: the cursor is at the token after it (the end of the
    /// SELECT or a clause keyword, parser/select.rs's `next_clause`).
    pub(super) fn is_done(&self) -> bool {
        self.done
    }

    /// Its items and the height of the tallest, taken out.
    pub(super) fn take_items(&mut self) -> (Vec<Node>, Option<usize>) {
        (std::mem::take(&mut self.items), self.tallest.take())
    }
}

/// What parser/select.rs's loop reads next for a FROM list, at the cursor.
#[derive(Clone, Copy)]
pub(super) enum Step {
    /// A subquery item's `select_with_parens` ([`FromList::sub`]).
    Subquery,
    /// A TABLESAMPLE or REPEATABLE expression ([`FromList::sample`]).
    Expr,
}

/// A `[LATERAL] select_with_parens` item, before its SELECT is read.
#[derive(Clone, Copy)]
struct SubItem {
    lateral: bool,
    /// The byte offset of its first `(`.
    at: usize,
    /// How many `(` come before its `select_no_parens`.
    parens: usize,
}

/// A TABLESAMPLE clause being read, on the heap: its expressions are read
/// from parser/select.rs's loop.
struct Sample {
    /// In REPEATABLE's parentheses.
    repeating: bool,
    relation: Option<Box<Node>>,
    method: Vec<Node>,
    args: Vec<Node>,
    repeatable: Option<Box<Node>>,
    tallest: usize,
    location: i32,
}

fn string(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

fn is_keyword_in(token: &Token, list: &[PgToken]) -> bool {
    matches!(token.kind, TokenKind::Keyword { token: id, .. } if list.contains(&id))
}

impl Parser<'_> {
    /// The state of a FROM list, its `FROM` at the cursor
    /// (parser/select.rs's `next_clause`, which ends a target list at it).
    #[inline(never)]
    pub(super) fn new_from_list(&mut self) -> Box<FromList> {
        self.bump();
        Box::new(FromList {
            items: Vec::new(),
            tallest: None,
            sub: None,
            sample: None,
            done: false,
            error: None,
        })
    }

    /// One step of the FROM list `from`, which parser/select.rs's
    /// `select_step` takes while the list is read: the part its loop reads
    /// next ([`Step`]), or `None` after reading a whole item (or the
    /// token after the list, [`FromList::is_done`]). An error from a part
    /// the loop read waits in the list and comes back here.
    #[inline(never)]
    pub(super) fn next_from_part(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        if let Some(e) = from.error.take() {
            return Err(e);
        }
        if from.sample.is_some() {
            self.sample_step(from)
        } else {
            self.table_ref(from)
        }
    }

    /// The `table_ref` at the cursor: a subquery item's start, a
    /// TABLESAMPLE's first argument, or (`None`) a relation item read whole
    /// with the token after it.
    fn table_ref(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let Some(first) = self.peek() else {
            // `SELECT * FROM r,`: a `table_ref` must follow.
            return Err(self.syntax(None));
        };
        if is_keyword(first, PgToken::LateralP) {
            self.bump();
            return match self.peek() {
                Some(open) if open.kind == TokenKind::LParen => self.subquery_start(from, true),
                next => Err(self.lateral_error(next)),
            };
        }
        if first.kind == TokenKind::LParen {
            return self.subquery_start(from, false);
        }
        let rangevar = self.read_relation(first)?;
        if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::Tablesample))
        {
            return self.start_tablesample(from, rangevar);
        }
        push_from_item(from, rangevar, 0);
        self.after_from_item(from)?;
        Ok(None)
    }

    /// A `(` at the cursor (after `LATERAL` if `lateral`): a
    /// `select_with_parens` if a `select_no_parens` starts after its `(`s
    /// ([`starts_select`]), which the caller reads. After `LATERAL` nothing
    /// else may follow (the oracle: `LATERAL (t)` and `LATERAL ((t))` at
    /// `t`, `LATERAL (1)` at `1`); without it a parenthesized
    /// `joined_table` may (M3a-3), but no constant and no `)` starts one
    /// (`FROM (1)`, `FROM ((1))` at the `1`, `FROM ()` and `FROM (())` at
    /// the `)`), and a name alone is none (`FROM (t)` at the `)`).
    fn subquery_start(&mut self, from: &mut FromList, lateral: bool) -> Result<Option<Step>> {
        let start = self.pos;
        let mut i = start;
        while self
            .tokens
            .get(i)
            .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            i += 1;
        }
        let (token, next) = (self.tokens.get(i), self.tokens.get(i + 1));
        let at = self
            .tokens
            .get(start)
            .map_or(self.sql.len(), |t| t.span.start);
        if starts_select(token, next) {
            from.sub = Some(SubItem {
                lateral,
                at,
                parens: i - start,
            });
            return Ok(Some(Step::Subquery));
        }
        match token {
            // `(values)`: a VALUES that starts a SELECT has `(` after it.
            Some(t) if lateral && is_keyword(t, PgToken::Values) => Err(self.syntax(next)),
            _ if lateral => Err(self.syntax(token)),
            None => Err(self.syntax(None)),
            Some(t)
                if t.kind == TokenKind::RParen
                    || matches!(
                        expr::class(t),
                        Class::Number | Class::BitString | Class::String | Class::Param
                    ) =>
            {
                Err(self.syntax(Some(t)))
            }
            // A `joined_table`'s first `table_ref` takes a join after it,
            // never `)` or `,`: `FROM (t)`, `FROM ((t))` at the `)`,
            // `FROM (t, 1)` at the `,`.
            Some(t)
                if is_col_id(&t.kind)
                    && next.is_some_and(|n| {
                        matches!(n.kind, TokenKind::RParen | TokenKind::Comma)
                    }) =>
            {
                Err(self.syntax(next))
            }
            Some(_) => Err(match self.tokens.get(start) {
                Some(open) => self.unsupported(open, "parenthesized join"),
                None => self.syntax(None),
            }),
        }
    }

    /// The subquery item whose `select_with_parens` parser/select.rs's loop
    /// just read (its `SelectStmt`, [`Parser::height`] its height), or its
    /// error.
    #[inline(never)]
    pub(super) fn push_subselect(&mut self, from: &mut FromList, select: Result<Box<Node>>) {
        let Some(sub) = from.sub.take() else {
            from.error = Some(super::internal(
                self.sql.len(),
                "a FROM subquery with no item",
            ));
            return;
        };
        let result = match select {
            Ok(select) => self.finish_subselect(from, sub, select),
            Err(e) => Err(self.subquery_error(e, sub)),
        };
        if let Err(e) = result {
            from.error = Some(e);
        }
    }

    /// A subquery item's error. With two or more `(` first and no
    /// `LATERAL`, the outer `(` may open a parenthesized `joined_table`
    /// whose first `table_ref` is the inner `select_with_parens`
    /// (`((SELECT 1) s JOIN u ON true)`): a syntax error right after a `)`
    /// may be that join's next token, so it is Unsupported (M3a-3).
    fn subquery_error(&self, e: Error, sub: SubItem) -> Error {
        let Error::Syntax { offset, .. } = e else {
            return e;
        };
        if sub.lateral || sub.parens < 2 {
            return e;
        }
        let index = self.tokens.binary_search_by_key(&offset, |t| t.span.start);
        let after_close = index
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.tokens.get(i))
            .is_some_and(|t| t.kind == TokenKind::RParen);
        match index.ok().and_then(|i| self.tokens.get(i)) {
            Some(t) if after_close => self.unsupported(t, "parenthesized join"),
            _ => e,
        }
    }

    /// The `RangeSubselect` of `sub` over `select`, with its alias, then
    /// the token after it.
    fn finish_subselect(
        &mut self,
        from: &mut FromList,
        sub: SubItem,
        select: Box<Node>,
    ) -> Result<()> {
        let height = self.height + 1;
        let alias = self.opt_alias()?;
        let item = Box::new(Node {
            node: Some(node::Node::RangeSubselect(Box::new(RangeSubselect {
                lateral: sub.lateral,
                subquery: Some(select),
                alias,
            }))),
        });
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: sub.at,
            });
        }
        push_from_item(from, item, height);
        self.after_from_item(from)
    }

    /// The token after a whole `table_ref`: `,` (the next follows), the
    /// end of the SELECT, or [`Parser::after_from_item_error`]'s error.
    fn after_from_item(&mut self, from: &mut FromList) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            t if self.ends_from_list(t) => {
                from.done = true;
                Ok(())
            }
            t => Err(self.after_from_item_error(t)),
        }
    }

    /// Whether `token` ends the FROM list: a clause keyword, which
    /// parser/select.rs's `next_clause` reads or rejects (the oracle, each
    /// keyword after `FROM r` and `FROM r x`: the clause keywords are each a
    /// syntax error at the end when nothing follows, `INTO` and `FROM` at
    /// the keyword, M3a-1's order rules); or the end of the SELECT: the end
    /// of input or `;` in a statement, the subquery's `)` in one
    /// ([`Parser::closes_subquery`]).
    fn ends_from_list(&self, token: Option<&Token>) -> bool {
        if token.is_some_and(is_select_clause) {
            return true;
        }
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// A token after a whole `table_ref` that neither continues the list
    /// nor ends it (see the module doc): a join keyword is Unsupported
    /// (M3a-3) unless the SELECT ends right after it (a syntax error
    /// there); anything else is a syntax error at it, as are the end of
    /// input in a subquery (`SELECT (SELECT 1 FROM r`), `;` in one
    /// (`SELECT (SELECT 1 FROM r;)`) and a `)` in a statement
    /// (`SELECT 1 FROM r)`).
    #[cold]
    #[inline(never)]
    fn after_from_item_error(&self, token: Option<&Token>) -> Error {
        let Some(t) = token else {
            return self.syntax(None);
        };
        if is_keyword_in(t, &JOIN_KEYWORDS) {
            let next = self.tokens.get(self.pos + 1);
            if next.is_none_or(|n| n.kind == TokenKind::Semicolon || self.closes_subquery(n)) {
                return self.syntax(next);
            }
            return self.unsupported(t, "join");
        }
        self.syntax(Some(t))
    }

    /// The error after `LATERAL` when no `(` follows (`next`): a function
    /// table (M3a-4: a name and `(`, `ROWS FROM`, a SQL value function,
    /// `CAST`), `XMLTABLE (` or `JSON_TABLE (`; any other token is the
    /// oracle's syntax error at it, and a name without `(` after it (and
    /// its `.attr_name` parts) a syntax error at the token after it
    /// (`LATERAL t x` at `x`, `LATERAL t` at the end, `LATERAL 1` at `1`).
    #[cold]
    #[inline(never)]
    fn lateral_error(&self, next: Option<&Token>) -> Error {
        let Some(t) = next else {
            return self.syntax(None);
        };
        if let Some(e) = self.function_item_error(t) {
            return e;
        }
        if !is_col_id(&t.kind) {
            return self.syntax(Some(t));
        }
        let mut i = self.pos + 1;
        while let (Some(dot), Some(attr)) = (self.tokens.get(i), self.tokens.get(i + 1)) {
            if dot.kind != TokenKind::Dot || !is_col_label(&attr.kind) {
                break;
            }
            i += 2;
        }
        match self.tokens.get(i) {
            Some(open) if open.kind == TokenKind::LParen => self.unsupported(t, "function in FROM"),
            Some(dot) if dot.kind == TokenKind::Dot => self.syntax(self.tokens.get(i + 1)),
            after => self.syntax(after),
        }
    }

    /// The error for a `table_ref` (or `LATERAL` item) that starts at `t`
    /// (the cursor) and is no relation, if it is one: `XMLTABLE (` and
    /// `JSON_TABLE (` (their stubs); `ROWS FROM`, a SQL value function
    /// ([`VALUE_FUNCTIONS`]), `CAST`, or a `type_func_name` keyword and
    /// `(`, a function table (M3a-4); any other reserved or
    /// `type_func_name` keyword is a syntax error at it, or (`CAST` and a
    /// `type_func_name` keyword, which only a `(` may follow) at the token
    /// after it. The oracle: `FROM select`, `FROM where` at the keyword;
    /// `FROM left`, `FROM cast` at the end, `FROM left x` at `x`. `None`
    /// for a `ColId` that is no function start, and a token that is no
    /// keyword.
    fn function_item_error(&self, t: &Token) -> Option<Error> {
        let next = self.tokens.get(self.pos + 1);
        let paren = next.is_some_and(|n| n.kind == TokenKind::LParen);
        let TokenKind::Keyword { token: id, .. } = t.kind else {
            return None;
        };
        match id {
            PgToken::Xmltable if paren => Some(self.unbuilt_xmltable(t)),
            PgToken::JsonTable if paren => Some(self.unbuilt_json_table(t)),
            PgToken::Rows if next.is_some_and(|n| is_keyword(n, PgToken::From)) => {
                Some(self.unsupported(t, "function in FROM"))
            }
            _ if VALUE_FUNCTIONS.contains(&id) => Some(self.unsupported(t, "function in FROM")),
            _ if is_col_id(&t.kind) => None,
            _ if id == PgToken::Cast || is_type_function_name(&t.kind) => {
                if paren {
                    Some(self.unsupported(t, "function in FROM"))
                } else {
                    Some(self.syntax(next))
                }
            }
            _ => Some(self.syntax(Some(t))),
        }
    }

    /// The `relation_expr opt_alias_clause` at `first` (the cursor): its
    /// `RangeVar`.
    #[inline(never)]
    fn read_relation(&mut self, first: &Token) -> Result<Box<Node>> {
        let mut relation = if is_keyword(first, PgToken::Only) {
            self.bump();
            let paren = self.peek().is_some_and(|t| t.kind == TokenKind::LParen);
            if paren {
                self.bump();
            }
            let mut relation = self.qualified_name(false)?;
            if paren {
                match self.peek() {
                    Some(t) if t.kind == TokenKind::RParen => self.bump(),
                    other => return Err(self.syntax(other)),
                }
            }
            relation.inh = false;
            relation
        } else {
            if let Some(e) = self.function_item_error(first) {
                return Err(e);
            }
            if !is_col_id(&first.kind) {
                return Err(self.syntax(Some(first)));
            }
            let relation = self.qualified_name(true)?;
            if self.peek().is_some_and(|t| is_star(self.sql, t)) {
                self.bump();
            }
            relation
        };
        relation.alias = self.opt_alias()?;
        Ok(Box::new(Node {
            node: Some(node::Node::RangeVar(relation)),
        }))
    }

    /// gram.y's `qualified_name` at the cursor: `ColId` and up to two
    /// `.attr_name` parts (`relname`, `schemaname.relname`,
    /// `catalogname.schemaname.relname`). More parts are the action's
    /// error, "improper qualified name (too many dotted names)" at the
    /// first. A `(` after it makes a function table when `func` (M3a-4,
    /// Unsupported), and is a syntax error after `ONLY` (`ONLY t (a)`);
    /// `.*` and `[` are `check_qualified_name`'s error at a later token
    /// (`FROM t.*`, `FROM t[1]` at the end), Unsupported; any other token
    /// after a `.` is a syntax error at it (`FROM r.` at the end,
    /// `FROM r.)` at the `)`).
    pub(super) fn qualified_name(&mut self, func: bool) -> Result<RangeVar> {
        let first = match self.peek() {
            Some(t) if is_col_id(&t.kind) => t,
            other => return Err(self.syntax(other)),
        };
        let location = offset_i32(first.span.start)?;
        let mut names = vec![self.take_name(first)?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            self.bump();
            match self.peek() {
                Some(attr) if is_col_label(&attr.kind) => names.push(self.take_name(attr)?),
                Some(star) if is_star(self.sql, star) => {
                    return Err(self.unsupported(star, "qualified name in FROM"))
                }
                attr => return Err(self.syntax(attr)),
            }
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::LParen && func => {
                return Err(self.unsupported(first, "function in FROM"))
            }
            Some(t) if t.kind == TokenKind::LBracket => {
                return Err(self.unsupported(t, "qualified name in FROM"))
            }
            _ => {}
        }
        let all = names.clone();
        let mut names = names.into_iter();
        let (catalogname, schemaname, relname) =
            match (names.next(), names.next(), names.next(), names.next()) {
                (Some(rel), None, None, None) => (String::new(), String::new(), rel),
                (Some(schema), Some(rel), None, None) => (String::new(), schema, rel),
                (Some(catalog), Some(schema), Some(rel), None) => (catalog, schema, rel),
                _ => return Err(improper_name(&all, first.span.start)),
            };
        Ok(RangeVar {
            catalogname,
            schemaname,
            relname,
            inh: true,
            relpersistence: "p".to_owned(),
            alias: None,
            location,
        })
    }

    /// `opt_alias_clause` at the cursor: `[AS] ColId ['(' name_list ')']`.
    /// After `AS` a `ColId` must follow (`FROM t AS` at the end, `AS left`
    /// at `left`); in the list each name is a `ColId` and the list is not
    /// empty (`x ()` and `x (a,)` at the `)`, `x (a b)` at `b`, `x (a` at
    /// the end).
    fn opt_alias(&mut self) -> Result<Option<Alias>> {
        let name = match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                match self.peek() {
                    Some(name) if is_col_id(&name.kind) => self.take_name(name)?,
                    other => return Err(self.syntax(other)),
                }
            }
            Some(t) if is_col_id(&t.kind) => self.take_name(t)?,
            _ => return Ok(None),
        };
        let mut colnames = Vec::new();
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.bump();
            loop {
                match self.peek() {
                    Some(t) if is_col_id(&t.kind) => colnames.push(string(self.take_name(t)?)),
                    other => return Err(self.syntax(other)),
                }
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => self.bump(),
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        break;
                    }
                    other => return Err(self.syntax(other)),
                }
            }
        }
        Ok(Some(Alias {
            aliasname: name,
            colnames,
        }))
    }

    /// `tablesample_clause` at the cursor (its `TABLESAMPLE`) over
    /// `relation`: `TABLESAMPLE func_name '(' expr_list ')'
    /// [REPEATABLE '(' a_expr ')']`, a `RangeTableSample` at the
    /// `func_name`'s first token. Read up to its first argument, which the
    /// caller reads ([`Step::Expr`]); [`Parser::sample_step`] reads on.
    ///
    /// The `func_name` is [`Parser::func_name_end`]'s; a `col_name`
    /// keyword alone needs a `.attr_name` (the oracle: `TABLESAMPLE
    /// coalesce (1)` at the `(`). The oracle rejects `TABLESAMPLE system`
    /// at the end, `system 1` at `1`, `system ()` at the `)`, `(1 2)` at
    /// `2`, `REPEATABLE` at the end, `REPEATABLE 1` at `1`, `REPEATABLE (1,
    /// 2)` at the `,`; after an argument [`Parser::after_sample_expr`].
    #[inline(never)]
    fn start_tablesample(
        &mut self,
        from: &mut FromList,
        relation: Box<Node>,
    ) -> Result<Option<Step>> {
        self.bump();
        let mut sample = self.sample_method()?;
        sample.relation = Some(relation);
        self.sample_open()?;
        from.sample = Some(sample);
        Ok(Some(Step::Expr))
    }

    /// Keep the TABLESAMPLE or REPEATABLE expression `expr`, `height`
    /// high, that parser/select.rs's loop read for `from`.
    pub(super) fn place_sample(
        &self,
        from: &mut FromList,
        expr: Box<Node>,
        height: usize,
    ) -> Result<()> {
        let Some(sample) = from.sample.as_mut() else {
            return Err(super::internal(
                self.sql.len(),
                "a TABLESAMPLE with no item",
            ));
        };
        sample.tallest = sample.tallest.max(height);
        if sample.repeating {
            sample.repeatable = Some(expr);
        } else {
            sample.args.push(*expr);
        }
        Ok(())
    }

    /// The token after a TABLESAMPLE expression: `,` and the next argument
    /// (the caller reads it), the `)` of the arguments, then REPEATABLE
    /// `(` and its expression (the caller's too), or the clause's end: its
    /// `RangeTableSample`, then the token after it.
    #[inline(never)]
    fn sample_step(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let repeating = from.sample.as_ref().is_some_and(|s| s.repeating);
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma && !repeating => {
                self.bump();
                return Ok(Some(Step::Expr));
            }
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
            }
            other => return Err(self.after_sample_expr(other)),
        }
        if !repeating
            && self
                .peek()
                .is_some_and(|t| is_keyword(t, PgToken::Repeatable))
        {
            self.bump();
            self.sample_open()?;
            if let Some(sample) = from.sample.as_mut() {
                sample.repeating = true;
            }
            return Ok(Some(Step::Expr));
        }
        let Some(mut sample) = from.sample.take() else {
            return Err(super::internal(
                self.sql.len(),
                "a TABLESAMPLE with no item",
            ));
        };
        let (item, height) = sample_node(&mut sample, self.max_depth)?;
        push_from_item(from, item, height);
        self.after_from_item(from)?;
        Ok(None)
    }

    /// The `func_name` after `TABLESAMPLE` (the cursor), as a [`Sample`].
    #[inline(never)]
    fn sample_method(&mut self) -> Result<Box<Sample>> {
        let first = self.peek();
        let Some(end) = self.func_name_end() else {
            return Err(match first {
                Some(t) if is_col_id(&t.kind) || is_type_function_name(&t.kind) => {
                    self.syntax(self.tokens.get(self.pos + 1))
                }
                other => self.syntax(other),
            });
        };
        let location = offset_i32(first.map_or(self.sql.len(), |t| t.span.start))?;
        let mut method = Vec::new();
        while self.pos < end {
            match self.peek() {
                Some(t) if t.kind == TokenKind::Dot => self.bump(),
                Some(t) => method.push(string(self.take_name(t)?)),
                None => break,
            }
        }
        Ok(Box::new(Sample {
            repeating: false,
            relation: None,
            method,
            args: Vec::new(),
            repeatable: None,
            tallest: 0,
            location,
        }))
    }

    /// The `(` of TABLESAMPLE's arguments or of REPEATABLE at the cursor,
    /// opening a nesting level; an expression must follow (`()` is the
    /// oracle's syntax error at the `)`).
    fn sample_open(&mut self) -> Result<()> {
        match self.peek() {
            Some(open) if open.kind == TokenKind::LParen => {
                self.enter(open)?;
                self.bump();
            }
            other => return Err(self.syntax(other)),
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => Err(self.syntax(Some(t))),
            _ => Ok(()),
        }
    }

    /// The error for a token after a TABLESAMPLE or REPEATABLE expression
    /// that is not `,` (in the arguments) or `)`: the end of input is the
    /// oracle's syntax error (`system (1`); any other token is what follows
    /// a clause's `a_expr` ([`Parser::after_clause_expr`]: `system (1 2)`
    /// at `2`, `REPEATABLE (1, 2)` at the `,`, `system (a and, b)` at the
    /// `,`, `system (1 abort)` at `abort`), Unsupported where an expression
    /// not built yet may go on.
    #[cold]
    #[inline(never)]
    fn after_sample_expr(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t) => self.after_clause_expr(t),
            None => self.syntax(None),
        }
    }
}

/// The `RangeTableSample` of `sample` over `relation`, and its height:
/// RecursionLimit at its location past `max_depth`.
#[inline(never)]
fn sample_node(sample: &mut Sample, max_depth: usize) -> Result<(Box<Node>, usize)> {
    let height = sample.tallest + 1;
    if height > max_depth {
        return Err(Error::RecursionLimit {
            limit: max_depth,
            offset: usize::try_from(sample.location).unwrap_or(0),
        });
    }
    let node = Box::new(Node {
        node: Some(node::Node::RangeTableSample(Box::new(RangeTableSample {
            relation: sample.relation.take(),
            method: std::mem::take(&mut sample.method),
            args: std::mem::take(&mut sample.args),
            repeatable: sample.repeatable.take(),
            location: sample.location,
        }))),
    });
    Ok((node, height))
}

/// `makeRangeVarFromQualifiedName`'s error for more than three names, at
/// the first (`parser_errposition(@1)`).
#[cold]
fn improper_name(names: &[String], offset: usize) -> Error {
    Error::Syntax {
        message: format!(
            "improper qualified name (too many dotted names): {}",
            names.join(".")
        ),
        offset,
    }
}

/// Add `item`, `height` high.
fn push_from_item(from: &mut FromList, item: Box<Node>, height: usize) {
    from.items.push(*item);
    from.tallest = Some(from.tallest.map_or(height, |h| h.max(height)));
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};

    /// The byte offset of the last `needle` in `sql`, or its end for `None`.
    fn at(sql: &str, needle: Option<&str>) -> usize {
        needle.map_or(sql.len(), |n| {
            sql.rfind(n).unwrap_or_else(|| panic!("{n:?} in {sql:?}"))
        })
    }

    /// FROM input the oracle rejects is a syntax error at the token it
    /// names (`None`: the end of input), each confirmed with `dump-ast`.
    #[test]
    fn invalid_from_items_are_syntax_errors() {
        for (sql, token) in [
            ("SELECT * FROM ONLY", None),
            ("SELECT * FROM t AS", None),
            ("SELECT * FROM t TABLESAMPLE system", None),
            ("SELECT * FROM LATERAL t", None),
            ("SELECT * FROM t 1", Some("1")),
            (
                "SELECT * FROM (SELECT 1) s TABLESAMPLE system (1)",
                Some("TABLESAMPLE"),
            ),
            ("SELECT * FROM (SELECT 1) (a)", Some("(")),
            ("SELECT * FROM ONLY t *", Some("*")),
            ("SELECT * FROM ONLY (t", None),
            ("SELECT * FROM ONLY t (a)", Some("(")),
            ("SELECT * FROM ONLY select", Some("select")),
            ("SELECT * FROM ONLY left", Some("left")),
            ("SELECT * FROM ()", Some(")")),
            ("SELECT * FROM (1)", Some("1")),
            ("SELECT * FROM ((1))", Some("1")),
            ("SELECT * FROM (())", Some("))")),
            ("SELECT * FROM (t)", Some(")")),
            ("SELECT * FROM ((t))", Some("))")),
            ("SELECT from(k, 1) < a", Some(",")),
            ("SELECT * FROM LATERAL t x", Some("x")),
            ("SELECT * FROM LATERAL (t)", Some("t")),
            ("SELECT * FROM LATERAL ((t))", Some("t")),
            ("SELECT * FROM LATERAL (1)", Some("1")),
            ("SELECT * FROM LATERAL 1", Some("1")),
            ("SELECT * FROM LATERAL where", Some("where")),
            ("SELECT * FROM t TABLESAMPLE system ()", Some(")")),
            ("SELECT * FROM t TABLESAMPLE system (1) REPEATABLE", None),
            (
                "SELECT * FROM t TABLESAMPLE system (1) REPEATABLE (1, 2)",
                Some(","),
            ),
            (
                "SELECT * FROM t TABLESAMPLE system (1) REPEATABLE 1",
                Some("1"),
            ),
            ("SELECT * FROM t TABLESAMPLE coalesce (1)", Some("(")),
            ("SELECT * FROM t TABLESAMPLE select (1)", Some("select")),
            ("SELECT * FROM t TABLESAMPLE system (1) x", Some("x")),
            ("SELECT * FROM t TABLESAMPLE system (1 2)", Some("2")),
            ("SELECT * FROM t TABLESAMPLE system (1", None),
            ("SELECT * FROM t TABLESAMPLE system 1", Some("1")),
            ("SELECT * FROM t TABLESAMPLE (1)", Some("(")),
            (
                "SELECT * FROM t x TABLESAMPLE system (1) TABLESAMPLE system (1)",
                Some("TABLESAMPLE"),
            ),
            ("SELECT * FROM r x .", Some(".")),
            ("SELECT * FROM r x *", Some("*")),
            ("SELECT * FROM r x ::", Some("::")),
            ("SELECT * FROM r x [", Some("[")),
            ("SELECT * FROM r x +", Some("+")),
            ("SELECT * FROM r x abort", Some("abort")),
            ("SELECT * FROM r x AS", Some("AS")),
            ("SELECT * FROM (SELECT 1) +", Some("+")),
            ("SELECT * FROM r .", None),
            ("SELECT * FROM r.)", Some(")")),
            ("SELECT * FROM r x ()", Some(")")),
            ("SELECT * FROM r x (a,)", Some(")")),
            ("SELECT * FROM r x (a b)", Some("b")),
            ("SELECT * FROM r x (a", None),
            ("SELECT * FROM r AS x (a) (b)", Some("(")),
            ("SELECT * FROM r AS left", Some("left")),
            ("SELECT * FROM r, ", None),
            ("SELECT * FROM r,,", Some(",")),
            ("SELECT * FROM r INTO x", Some("INTO")),
            ("SELECT * FROM r FROM u", Some("FROM")),
            ("SELECT * FROM r ON true", Some("ON")),
            ("SELECT * FROM r WITH ORDINALITY", Some("WITH")),
            ("SELECT * FROM r where", None),
            ("SELECT * FROM r join;", Some(";")),
            ("SELECT * FROM select", Some("select")),
            ("SELECT * FROM left", None),
            ("SELECT * FROM left x", Some("x")),
            ("SELECT * FROM cast", None),
            ("SELECT * FROM 'x'", Some("'x'")),
            ("SELECT FROM 1", Some("1")),
            ("SELECT from.a", Some(".")),
            ("SELECT 1 FROM r)", Some(")")),
            ("SELECT (SELECT 1 FROM r;)", Some(";")),
            ("SELECT (SELECT 1 FROM r", None),
            ("SELECT (SELECT 1 FROM r where)", Some(")")),
            ("SELECT (SELECT 1 FROM r x y)", Some("y")),
            ("SELECT EXISTS (SELECT 1 FROM (SELECT 2) s s)", Some("s)")),
        ] {
            let offset = at(sql, token);
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// More than three dotted names is `makeRangeVarFromQualifiedName`'s
    /// error at the first.
    #[test]
    fn too_many_dotted_names_is_the_actions_error() {
        let result = parse("SELECT * FROM a.b.c.d");
        assert!(
            matches!(&result, Err(Error::Syntax { offset: 14, message })
                if message == "improper qualified name (too many dotted names): a.b.c.d"),
            "{result:?}"
        );
    }

    /// The `SelectStmt` of `sql`, a one-statement SELECT that parses.
    fn select(sql: &str) -> crate::protobuf::SelectStmt {
        let result = parse(sql).unwrap_or_else(|e| panic!("parse({sql:?}): {e:?}"));
        match result
            .protobuf
            .stmts
            .first()
            .and_then(|s| s.stmt.as_ref())
            .and_then(|n| n.node.as_ref())
        {
            Some(crate::protobuf::node::Node::SelectStmt(select)) => (**select).clone(),
            other => panic!("parse({sql:?}): no SelectStmt: {other:?}"),
        }
    }

    /// FROM is a clause of parser/select.rs's `simple_select` (M3a-1's
    /// loop): after `[INTO]`, before WHERE, GROUP BY and HAVING; it ends an
    /// empty target list (`SELECT FROM t`, `SELECT ALL FROM t`), and a
    /// `BARE_LABEL` operator keyword right before it is the target's label
    /// (`SELECT 1 and FROM t`: the oracle names the target `and`). Each
    /// tree is oracle-equal in corpus/sql/m3a/from.sql.
    #[test]
    fn from_is_a_clause_of_the_simple_select() {
        for sql in [
            "SELECT FROM t",
            "SELECT ALL FROM t",
            "SELECT ALL FROM t WHERE b",
        ] {
            let s = select(sql);
            assert!(s.target_list.is_empty(), "{sql}");
            assert_eq!(s.from_clause.len(), 1, "{sql}");
        }
        for (sql, label) in [
            ("SELECT 1 and FROM t", "and"),
            ("SELECT 1 is FROM t", "is"),
            ("SELECT 1 between FROM t WHERE b", "between"),
        ] {
            let s = select(sql);
            assert_eq!(s.from_clause.len(), 1, "{sql}");
            let Some(crate::protobuf::Node {
                node: Some(crate::protobuf::node::Node::ResTarget(target)),
            }) = s.target_list.first()
            else {
                panic!("{sql}: no target");
            };
            assert_eq!(target.name, label, "{sql}");
        }
        let s = select("SELECT a INTO x FROM t, u WHERE b GROUP BY a HAVING c");
        assert!(s.into_clause.is_some());
        assert_eq!(s.from_clause.len(), 2);
        assert!(s.where_clause.is_some() && s.having_clause.is_some());
        assert_eq!(s.group_clause.len(), 1);
        // The clauses after a FROM subquery are the subquery's, and those
        // after its `)` the outer SELECT's.
        let s = select("SELECT * FROM (SELECT a FROM t WHERE b) s WHERE c");
        assert!(s.where_clause.is_some());
        let Some(crate::protobuf::Node {
            node: Some(crate::protobuf::node::Node::RangeSubselect(sub)),
        }) = s.from_clause.first()
        else {
            panic!("no RangeSubselect");
        };
        let Some(crate::protobuf::node::Node::SelectStmt(inner)) =
            sub.subquery.as_ref().and_then(|n| n.node.as_ref())
        else {
            panic!("no inner SelectStmt");
        };
        assert!(inner.where_clause.is_some() && inner.from_clause.len() == 1);
    }

    /// `LATERAL` and an alias's column names reach the tree (the oracle's
    /// trees are in corpus/sql/m3a/from.sql; this pins the two fields the
    /// slice's mutants drop): `lateral` only on the item after `LATERAL`,
    /// the names in order as `String`s.
    #[test]
    fn lateral_and_alias_columns_reach_the_tree() {
        use crate::protobuf::node::Node as N;
        let s = select("SELECT * FROM (SELECT 1) a, LATERAL (SELECT 2) AS b (x, y), t c (z)");
        let [Some(N::RangeSubselect(a)), Some(N::RangeSubselect(b)), Some(N::RangeVar(c))] =
            [0, 1, 2].map(|i| s.from_clause.get(i).and_then(|n| n.node.clone()))
        else {
            panic!("{:?}", s.from_clause);
        };
        assert!(!a.lateral && b.lateral);
        let names = |alias: Option<&crate::protobuf::Alias>| -> Vec<String> {
            alias
                .map(|a| {
                    a.colnames
                        .iter()
                        .filter_map(|n| match &n.node {
                            Some(N::String(s)) => Some(s.sval.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(names(b.alias.as_ref()), ["x", "y"]);
        assert_eq!(names(c.alias.as_ref()), ["z"]);
        assert_eq!(c.alias.as_ref().map(|a| a.aliasname.as_str()), Some("c"));
    }

    /// The rules at the FROM boundary (decision D-f), each the oracle's
    /// syntax error at the token named (`None`: the end of input), at top
    /// level, in a subquery and in `JSON_ARRAY(SELECT ...)`: FROM after
    /// FROM, WHERE, GROUP BY or HAVING; INTO after FROM; a label keyword
    /// after a FROM item or its alias (no `table_ref` takes one: `t x and`
    /// at `and`); a clause keyword after a FROM list with nothing after
    /// it; a label operator after a clause's or a TABLESAMPLE argument's
    /// `a_expr` (the operator, so the error is at the token after it).
    #[test]
    fn rules_at_the_from_boundary_are_syntax_errors() {
        for (sql, token) in [
            ("SELECT a FROM t FROM u", Some("FROM u")),
            ("SELECT a FROM t INTO x", Some("INTO")),
            ("SELECT a FROM t WHERE b FROM u", Some("FROM u")),
            ("SELECT a FROM t GROUP BY a FROM u", Some("FROM u")),
            ("SELECT a FROM t HAVING b FROM u", Some("FROM u")),
            ("SELECT a FROM t HAVING b WHERE c", Some("WHERE")),
            ("SELECT DISTINCT FROM t", Some("FROM")),
            ("SELECT a FROM t and", Some("and")),
            ("SELECT a FROM t x and", Some("and")),
            ("SELECT a FROM t AS x (y) or", Some("or")),
            ("SELECT a FROM (SELECT 1) s is", Some("is")),
            ("SELECT a FROM t where", None),
            ("SELECT a FROM t x group", None),
            ("SELECT a FROM t x WHERE b and", None),
            ("SELECT a FROM t x WHERE b and FROM u", Some("FROM u")),
            ("SELECT (SELECT a FROM t x and)", Some("and")),
            ("SELECT (SELECT a FROM t where)", Some(")")),
            ("SELECT (SELECT a FROM t WHERE b and)", Some(")")),
            ("SELECT (SELECT a FROM t INTO x)", Some("INTO")),
            (
                "SELECT json_array(SELECT a FROM t x and RETURNING text)",
                Some("and"),
            ),
            (
                "SELECT json_array(SELECT a FROM t WHERE b and RETURNING text)",
                Some("RETURNING"),
            ),
            ("SELECT * FROM t TABLESAMPLE system (a and, b)", Some(",")),
            ("SELECT * FROM t TABLESAMPLE system (a and)", Some(")")),
            (
                "SELECT * FROM t TABLESAMPLE system (a and WHERE)",
                Some("WHERE"),
            ),
            (
                "SELECT * FROM t TABLESAMPLE system (1 abort)",
                Some("abort"),
            ),
            (
                "SELECT * FROM t TABLESAMPLE system (1) REPEATABLE (a and)",
                Some(")"),
            ),
        ] {
            let offset = at(sql, token);
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// What this slice does not build is Unsupported at the token named,
    /// never Ok and never a syntax error: joins (M3a-3), function tables
    /// (M3a-4), XMLTABLE and JSON_TABLE (M3c), a clause M3c builds after
    /// the FROM list or after WHERE and GROUP BY, and `t.*` / `t[1]`.
    #[test]
    fn unbuilt_from_items_are_unsupported() {
        for (sql, token) in [
            ("SELECT * FROM t JOIN u ON true", "JOIN"),
            ("SELECT * FROM t, u CROSS JOIN v", "CROSS"),
            ("SELECT * FROM t x NATURAL JOIN u", "NATURAL"),
            ("SELECT * FROM (SELECT 1) s LEFT JOIN u ON true", "LEFT"),
            ("SELECT * FROM (t JOIN u ON true)", "("),
            ("SELECT * FROM ((SELECT 1) s JOIN u ON true)", "s JOIN"),
            ("SELECT * FROM f()", "f()"),
            ("SELECT * FROM s.f(1) x", "s.f"),
            ("SELECT * FROM coalesce(1)", "coalesce"),
            ("SELECT * FROM left(1)", "left"),
            ("SELECT * FROM ROWS FROM (f())", "ROWS"),
            ("SELECT * FROM current_date", "current_date"),
            ("SELECT * FROM current_schema", "current_schema"),
            ("SELECT * FROM cast(1 AS int)", "cast"),
            ("SELECT * FROM LATERAL f()", "f()"),
            ("SELECT * FROM LATERAL s.f()", "s.f"),
            ("SELECT * FROM LATERAL ROWS FROM (f())", "ROWS"),
            ("SELECT * FROM LATERAL user", "user"),
            (
                "SELECT * FROM xmltable('/r' PASSING a COLUMNS c int)",
                "xmltable",
            ),
            (
                "SELECT * FROM json_table(a, '$' COLUMNS (c int))",
                "json_table",
            ),
            (
                "SELECT * FROM LATERAL xmltable('/r' PASSING a COLUMNS c int)",
                "xmltable",
            ),
            ("SELECT a FROM t WHERE b WINDOW w AS ()", "WINDOW"),
            ("SELECT a FROM t, u x GROUP BY a ORDER BY a", "ORDER"),
            ("SELECT a FROM t UNION SELECT 1", "UNION"),
            ("SELECT a FROM t ORDER BY a", "ORDER"),
            ("SELECT (SELECT a FROM t WHERE b LIMIT 1)", "LIMIT"),
            ("SELECT * FROM t.*", "*"),
            ("SELECT * FROM t[1]", "["),
            ("SELECT * FROM (VALUES (1) UNION SELECT 1) v", "UNION"),
            ("SELECT * FROM (WITH q AS (SELECT 1) SELECT 1) v", "WITH"),
        ] {
            let offset = sql
                .rfind(token)
                .unwrap_or_else(|| panic!("{token:?} in {sql:?}"));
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

    /// A FROM item is one node higher than what it holds (a `RangeVar` is
    /// a leaf; a `RangeSubselect` one higher than its `SelectStmt`, which is
    /// one higher than its tallest `ResTarget` or FROM item; a
    /// `RangeTableSample` one higher than its tallest expression), each `(`
    /// of a subquery or a TABLESAMPLE opens a nesting level, and one higher
    /// than `max_depth` is RecursionLimit.
    #[test]
    fn from_items_are_bounded_by_max_depth() {
        // RangeSubselect 3 high: SelectStmt 2, ResTarget 1, AConst 0.
        assert_eq!(limit("SELECT * FROM (SELECT 1) s", 2), Some(14));
        assert_eq!(limit("SELECT * FROM (SELECT 1) s", 3), None);
        assert_eq!(limit("SELECT * FROM (SELECT) s", 1), None);
        assert_eq!(limit("SELECT * FROM (SELECT) s", 0), Some(14));
        assert_eq!(limit("SELECT * FROM LATERAL (SELECT 1) s", 2), Some(22));
        // Two levels of FROM subqueries: 3 + 2 (the inner FROM item is the
        // taller child of its SelectStmt).
        assert_eq!(
            limit("SELECT * FROM (SELECT * FROM (SELECT 1) a) b", 4),
            Some(14)
        );
        assert_eq!(
            limit("SELECT * FROM (SELECT * FROM (SELECT 1) a) b", 5),
            None
        );
        // A relation adds nothing; a scalar subquery over a FROM is
        // SubLink, SelectStmt, RangeVar: 2 high.
        assert_eq!(limit("SELECT (SELECT FROM t)", 1), Some(7));
        assert_eq!(limit("SELECT (SELECT FROM t)", 2), None);
        assert_eq!(limit("SELECT (SELECT FROM t, (SELECT 1) s)", 4), Some(7));
        assert_eq!(limit("SELECT (SELECT FROM t, (SELECT 1) s)", 5), None);
        // RangeTableSample: one higher than its arguments.
        // Its `(` opens a level.
        assert_eq!(limit("SELECT * FROM t TABLESAMPLE system (1)", 0), Some(35));
        assert_eq!(limit("SELECT * FROM t TABLESAMPLE system (1)", 1), None);
        assert_eq!(
            limit(
                "SELECT * FROM t TABLESAMPLE system (1) REPEATABLE (a + b)",
                1
            ),
            Some(28)
        );
        assert_eq!(
            limit(
                "SELECT * FROM t TABLESAMPLE system (1) REPEATABLE (a + b)",
                2
            ),
            None
        );
        assert_eq!(
            limit("SELECT * FROM t TABLESAMPLE system (1, a + b)", 1),
            Some(28)
        );
    }

    /// The thread stack of the depth tests (parser/mod.rs, sublink.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`from_stack_probe_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_FROM_STACK_CASE";

    /// The nesting shapes of the stack tests, one level each:
    ///
    /// - `subquery`: `SELECT * FROM (SELECT * FROM (SELECT 1) s) s`;
    /// - `lateral`: `SELECT * FROM t, LATERAL (SELECT * FROM t, LATERAL ...) s`;
    /// - `double`: `SELECT * FROM ((SELECT * FROM ((SELECT 1)) s)) s`, two
    ///   `(` a level;
    /// - `scalar_from`: `SELECT (SELECT 1 FROM t, (SELECT (SELECT ...)) s)`,
    ///   a FROM subquery and a scalar subquery a level;
    /// - `tablesample`: `SELECT * FROM t TABLESAMPLE system ((SELECT * FROM
    ///   t TABLESAMPLE system (...)))`, a TABLESAMPLE `(` and a subquery a
    ///   level;
    /// - `from_where`: `SELECT * FROM (SELECT 1 FROM t WHERE (SELECT * FROM
    ///   (...) s)) s`, a FROM subquery and a scalar subquery in its WHERE a
    ///   level (M3a-1's WHERE and M3a-2's FROM in one SELECT).
    const SHAPES: [&str; 6] = [
        "subquery",
        "lateral",
        "double",
        "scalar_from",
        "tablesample",
        "from_where",
    ];

    /// `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        match shape {
            "subquery" => nest("SELECT * FROM (", "SELECT 1", ") s"),
            "lateral" => nest("SELECT * FROM t, LATERAL (", "SELECT 1", ") s"),
            "double" => nest("SELECT * FROM ((", "SELECT 1", ")) s"),
            "scalar_from" => nest("SELECT (SELECT 1 FROM t, (", "SELECT 1", ") s)"),
            "tablesample" => nest("SELECT * FROM t TABLESAMPLE system ((", "SELECT 1", "))"),
            "from_where" => nest("SELECT * FROM (SELECT 1 FROM t WHERE (", "SELECT 1", ")) s"),
            other => panic!("shape {other:?}"),
        }
    }

    /// The deepest nesting of `shape` the tree bound lets parse at
    /// `max_depth` 256, over the innermost `SELECT 1` (2 high): a FROM
    /// subquery level is two nodes (the `RangeSubselect` and its
    /// `SelectStmt`), so the outermost `RangeSubselect` of `n` levels is
    /// `2n + 1` high, 127 levels; a `scalar_from` level is five (the
    /// `RangeSubselect`, its `SelectStmt`, the SubLink over it, its
    /// `ResTarget` and the `SelectStmt` around that), the outermost SubLink
    /// `5n` high, 51 levels; a `tablesample` level is three (the SubLink,
    /// the `RangeTableSample` over it, its `SelectStmt`), the outermost
    /// `RangeTableSample` `3n + 1` high, 85 levels; a `from_where` level is
    /// four (the `RangeSubselect`, its `SelectStmt`, the SubLink in its
    /// WHERE, the `SelectStmt` in that), 63 levels.
    fn deepest(shape: &str) -> usize {
        match shape {
            "scalar_from" => 51,
            "tablesample" => 85,
            "from_where" => 63,
            _ => 127,
        }
    }

    /// Every shape at the deepest nesting its tree bound allows parses and
    /// drops on a [`SMALL_STACK`] debug thread, and one more level, or
    /// 10^5 (which the nesting bound stops at 256 open levels), is
    /// RecursionLimit: in a child process, so an overflow fails the test
    /// instead of aborting the run.
    #[test]
    fn deep_from_nesting_fails_closed_on_a_small_stack() {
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
    fn from_stack_probe_child() {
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
    /// [`from_stack_probe_child`]): `Some` outcome, or `None` if the child
    /// died, which is a stack overflow.
    fn outcome_in_child(shape: &str, levels: usize, max_depth: usize) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::from::tests::from_stack_probe_child",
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
    /// `cargo test -p pg-parser --lib from::tests::deepest -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; prints the deepest nesting per shape"]
    fn deepest_from_nesting_on_a_small_stack() {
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
