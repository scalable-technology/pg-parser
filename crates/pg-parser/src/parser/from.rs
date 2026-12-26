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
//! **Built (M3a-2).** `FROM from_list` after a SELECT's target list (or
//! right after `SELECT`: `SELECT FROM t`), in every context a SELECT is
//! read in so far: a top-level statement and every subquery of M2e
//! (parser/sublink.rs, parser/json.rs). parser/select.rs ends the target
//! list at a `FROM` with a token after it ([`Parser::at_from_clause`]) and
//! calls [`Parser::read_from_clause`]. Each `table_ref` is one of:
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
//! ([`Parser::unbuilt_xmltable`], [`Parser::unbuilt_json_table`]). A clause
//! after the list (`WHERE`, `GROUP BY`, `HAVING`, `WINDOW`, a set
//! operation, `ORDER BY`, `LIMIT`, `OFFSET`, `FETCH`, `FOR`): M3a-1 and
//! M3c. `t.*` and `t[1]` (gram.y's `check_qualified_name` rejects them
//! once the name is reduced, at a later token).
//!
//! **What may follow a `table_ref`** (the oracle, every kwlist.h keyword
//! after `FROM r`, `FROM r x`, `FROM (SELECT 1)` and `FROM (SELECT 1) x`):
//! `,` and the end of the SELECT (the end of input or `;` in a statement,
//! the subquery's `)` in one, [`Parser::closes_subquery`]); a join keyword
//! (`CROSS`, `FULL`, `INNER`, `JOIN`, `LEFT`, `NATURAL`, `RIGHT`) or a
//! clause keyword, each a syntax error at the token after it when that
//! ends the SELECT; every other token is a syntax error at it (`FROM r x
//! abort`, `FROM r INTO x`, `FROM r FROM`, `FROM r x .`, `FROM r x +`,
//! `FROM (SELECT 1) s TABLESAMPLE`). Before its alias a relation or a
//! subquery takes every `ColId` as its alias.
//!
//! **Depth and height.** Each `(` of a subquery opens a nesting level
//! (parser/sublink.rs's [`Parser::parse_subquery_operand`] reads it), as do
//! TABLESAMPLE's `(` and REPEATABLE's `(`; alias column lists recurse into
//! nothing. Heights ([`Parser::height`]): a `RangeVar` is a leaf (0; its
//! `Alias` and names add nothing, as a `ColumnRef`'s fields do); a
//! `RangeSubselect` is one higher than its `SelectStmt`; a
//! `RangeTableSample` one higher than its tallest argument or REPEATABLE
//! expression (at least 1, over its `RangeVar`); a `SelectStmt` one higher
//! than its tallest `ResTarget` or FROM item ([`Targets::select_height`]).
//! A FROM item higher than `max_depth` is [`Error::RecursionLimit`].
//!
//! **Stack.** One level of `FROM (SELECT ... FROM (SELECT ...))` is
//! [`Parser::parse_subquery_operand`], [`Parser::read_targets`] and
//! [`Parser::read_from_clause`], which holds only a `Box` of the list's
//! state ([`FromList`]); the work is in [`Parser::step_from_list`] and
//! [`Parser::push_subselect`], never on the recursion. A TABLESAMPLE or
//! REPEATABLE expression is one [`Parser::parse_expr`] from the same loop
//! ([`Step::Expr`]), its clause's state boxed in the list's.
//!
//! Measured (M3a-2, debug build, aarch64 macOS): the deepest nesting that
//! parses and drops on a 256 KiB thread with the depth bound lifted, one
//! child process per probe (`tests::deepest_from_nesting_on_a_small_stack`,
//! ignored by default): 297 levels of `FROM (SELECT * FROM (...) s) s`, of
//! `LATERAL (...)` and of `FROM ((...)) s` (882 bytes a level; the last
//! opens two levels each); 141 of a scalar subquery around a FROM subquery
//! (1859 bytes, two levels each); 201 of a subquery in a TABLESAMPLE
//! argument (1304 bytes, two levels each). Each is under the 1000 bytes a
//! `max_depth` level may cost (decision D-c), so each `(` opens one level.
//! The tree bound stops each first: 127, 51 and 85 levels at `max_depth`
//! 256 ([`Error::RecursionLimit`] one level more). parser/sublink.rs's
//! scalar subquery level grew from 956 to 970 bytes (274 to 270 levels):
//! [`Parser::read_targets`] calls [`Parser::read_from_clause`].

use super::expr::{self, ends_expression, Class};
use super::indirection::is_star;
use super::names::{is_col_id, is_col_label, is_type_function_name};
use super::sublink::starts_select;
use super::{is_keyword, offset_i32, Parser, Targets};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, Alias, Node, RangeSubselect, RangeTableSample, RangeVar, String as PgString,
    Token as PgToken,
};

/// The keywords that start a clause after a FROM list: `where_clause`,
/// `group_clause`, `having_clause`, `window_clause`, a set operation,
/// `sort_clause`, `select_limit` and `for_locking_clause`. Each takes at
/// least one more token.
const AFTER_FROM_CLAUSES: [PgToken; 12] = [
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

/// The FROM list [`Parser::read_from_clause`] is reading. On the heap: in
/// a subquery the frame that holds it is on the recursion.
pub(super) struct FromList {
    items: Vec<Node>,
    /// The height of the tallest item so far.
    tallest: usize,
    /// The subquery item whose `select_with_parens` the caller reads next.
    sub: Option<SubItem>,
    /// The TABLESAMPLE clause whose expressions the caller reads.
    sample: Option<Box<Sample>>,
    /// The list ended.
    done: bool,
    /// The error that ended the list, once one happened.
    error: Option<Error>,
}

/// What [`Parser::read_from_clause`]'s loop reads next, at the cursor.
#[derive(Clone, Copy)]
enum Step {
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
/// from [`Parser::read_from_clause`]'s loop.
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
    /// Whether the cursor is at a `FROM` that starts a `from_clause`: one
    /// with a token after it that does not end the SELECT (`SELECT 1
    /// from`, `SELECT 1 from;` and `SELECT (SELECT 1 from)` are the
    /// oracle's syntax errors after the `FROM`, parser/select.rs's).
    pub(super) fn at_from_clause(&self) -> bool {
        self.peek().is_some_and(|t| is_keyword(t, PgToken::From))
            && self.tokens.get(self.pos + 1).is_some_and(|next| {
                next.kind != TokenKind::Semicolon && !self.closes_subquery(next)
            })
    }

    /// The `from_clause` at the cursor (its `FROM`, [`Parser::at_from_clause`])
    /// into `targets` ([`Targets::from_clause`]), or its error into
    /// [`Targets::error`]. On success the cursor is at the token that ends
    /// the SELECT.
    ///
    /// **Stack.** On the recursion (a FROM subquery in a FROM subquery, a
    /// subquery in a TABLESAMPLE argument): this frame holds only the
    /// `Box`; a subquery item is one [`Parser::parse_subquery_operand`], a
    /// TABLESAMPLE or REPEATABLE expression one [`Parser::parse_expr`],
    /// both from this loop. (M3a-2 measured 4599 bytes a TABLESAMPLE level
    /// with the expressions read from a frame of their own below
    /// [`Parser::step_from_list`], 751 for a FROM subquery level.)
    #[inline(never)]
    pub(super) fn read_from_clause(&mut self, targets: &mut Targets) {
        let mut from = self.start_from();
        while let Some(step) = self.step_from_list(&mut from) {
            match step {
                Step::Subquery => {
                    let select = self.parse_subquery_operand();
                    self.push_subselect(&mut from, select);
                }
                Step::Expr => {
                    let expr = self.parse_expr();
                    self.push_sample_expr(&mut from, expr);
                }
            }
        }
        end_from(targets, &mut from);
    }

    /// The state of [`Parser::read_from_clause`], past the `FROM`.
    #[inline(never)]
    fn start_from(&mut self) -> Box<FromList> {
        self.bump();
        Box::new(FromList {
            items: Vec::new(),
            tallest: 0,
            sub: None,
            sample: None,
            done: false,
            error: None,
        })
    }

    /// Read on to the next part the caller reads ([`Step`]), reading
    /// everything else on the way; `None` once the list ended or an error
    /// waits.
    #[inline(never)]
    fn step_from_list(&mut self, from: &mut FromList) -> Option<Step> {
        while !from.done && from.error.is_none() {
            let next = if from.sample.is_some() {
                self.sample_step(from)
            } else {
                self.table_ref(from)
            };
            match next {
                Ok(Some(step)) => return Some(step),
                Ok(None) => {}
                Err(e) => from.error = Some(e),
            }
        }
        None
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

    /// The subquery item whose `select_with_parens` [`Parser::read_from_clause`]
    /// just read (its `SelectStmt`, [`Parser::height`] its height), or its
    /// error.
    #[inline(never)]
    fn push_subselect(&mut self, from: &mut FromList, select: Result<Box<Node>>) {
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

    /// Whether `token` ends the SELECT the FROM list is in: the end of
    /// input or `;` in a statement, the subquery's `)` in one
    /// ([`Parser::closes_subquery`]).
    fn ends_from_list(&self, token: Option<&Token>) -> bool {
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// A token after a whole `table_ref` that neither continues the list
    /// nor ends the SELECT (see the module doc): a join or clause keyword
    /// is Unsupported (M3a-3, M3a-1, M3c) unless the SELECT ends right
    /// after it (a syntax error there); anything else is a syntax error at
    /// it, as are the end of input in a subquery (`SELECT (SELECT 1 FROM
    /// r`), `;` in one (`SELECT (SELECT 1 FROM r;)`) and a `)` in a
    /// statement (`SELECT 1 FROM r)`).
    #[cold]
    #[inline(never)]
    fn after_from_item_error(&self, token: Option<&Token>) -> Error {
        let Some(t) = token else {
            return self.syntax(None);
        };
        let join = is_keyword_in(t, &JOIN_KEYWORDS);
        if join || is_keyword_in(t, &AFTER_FROM_CLAUSES) {
            let next = self.tokens.get(self.pos + 1);
            if next.is_none_or(|n| n.kind == TokenKind::Semicolon || self.closes_subquery(n)) {
                return self.syntax(next);
            }
            return if join {
                self.unsupported(t, "join")
            } else {
                self.unsupported(t, "clause after a FROM list")
            };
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
    fn qualified_name(&mut self, func: bool) -> Result<RangeVar> {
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

    /// Keep the TABLESAMPLE or REPEATABLE expression [`Parser::parse_expr`]
    /// returned (its height is [`Parser::height`]), or its error.
    #[inline(never)]
    fn push_sample_expr(&self, from: &mut FromList, expr: Result<Box<Node>>) {
        let Some(sample) = from.sample.as_mut() else {
            from.error = Some(super::internal(
                self.sql.len(),
                "a TABLESAMPLE with no item",
            ));
            return;
        };
        match expr {
            Ok(expr) => {
                sample.tallest = sample.tallest.max(self.height);
                if sample.repeating {
                    sample.repeatable = Some(expr);
                } else {
                    sample.args.push(*expr);
                }
            }
            Err(e) => from.error = Some(e),
        }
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
    /// that is not `,` or `)`: what [`ends_expression`] names, `;`, `]` and
    /// the end of input are the oracle's syntax errors (`system (1 2)`,
    /// `system (1`); anything else may go on with an expression not built
    /// yet, so it is Unsupported.
    #[cold]
    #[inline(never)]
    fn after_sample_expr(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Semicolon | TokenKind::RBracket | TokenKind::Comma
                ) || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in a TABLESAMPLE clause"),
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
    from.tallest = from.tallest.max(height);
}

/// Move the FROM list `from` into `targets`, or its error.
#[inline(never)]
fn end_from(targets: &mut Targets, from: &mut FromList) {
    if let Some(e) = from.error.take() {
        targets.error = Some(e);
        return;
    }
    targets.from_clause = std::mem::take(&mut from.items);
    targets.from_tallest = from.tallest;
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

    /// What this slice does not build is Unsupported at the token named,
    /// never Ok and never a syntax error: joins (M3a-3), function tables
    /// (M3a-4), XMLTABLE and JSON_TABLE (M3c), a clause after the FROM list
    /// (M3a-1, M3c), and `t.*` / `t[1]`.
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
            ("SELECT a FROM t WHERE b", "WHERE"),
            ("SELECT a FROM t, u x GROUP BY a", "GROUP"),
            ("SELECT a FROM t UNION SELECT 1", "UNION"),
            ("SELECT a FROM t ORDER BY a", "ORDER"),
            ("SELECT (SELECT a FROM t WHERE b)", "WHERE"),
            ("SELECT * FROM t.*", "*"),
            ("SELECT * FROM t[1]", "["),
            ("SELECT * FROM (VALUES (1)) v", "VALUES"),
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
    ///   level.
    const SHAPES: [&str; 5] = [
        "subquery",
        "lateral",
        "double",
        "scalar_from",
        "tablesample",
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
    /// `RangeTableSample` `3n + 1` high, 85 levels.
    fn deepest(shape: &str) -> usize {
        match shape {
            "scalar_from" => 51,
            "tablesample" => 85,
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
