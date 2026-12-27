//! The `FROM` clause: gram.y's `from_clause` and `from_list`
//! (third_party/postgresql/gram.y lines 13433, 13438), `table_ref` (13446),
//! `joined_table` (13554) with `join_type` (13723) and `join_qual` (13746),
//! `alias_clause`, `opt_alias_clause` and `func_alias_clause` (13645,
//! 13670, 13694), `relation_expr` (13757), `relation_expr_list` (13796),
//! `relation_expr_opt_alias` (13811), `tablesample_clause` (13836) with
//! `opt_repeatable_clause` (13850), and `func_table` (13867) with
//! `rowsfrom_item`, `rowsfrom_list`, `opt_col_def_list` and
//! `opt_ordinality` (13891 to 13904), and `TableFuncElementList` and
//! `TableFuncElement` (13935, 13946). The `xmltable` and `json_table` FROM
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
//! **Built (M3a-3): joins.** A `table_ref` may be a `joined_table`:
//! `table_ref CROSS JOIN table_ref`, `table_ref [NATURAL] [join_type] JOIN
//! table_ref` (NATURAL and CROSS take no `join_qual`, the others must:
//! `ON a_expr` or `USING '(' name_list ')' [AS ColId]`), `'(' joined_table
//! ')'`, and `'(' joined_table ')' alias_clause`. Each is a `JoinExpr`
//! (`jointype` INNER for CROSS and a bare JOIN, `OUTER` noise; `quals`,
//! `using_clause` the names' `String`s, `join_using_alias` an `Alias` with
//! no column names, `alias` the alias after the `)`, `rtindex` 0), as
//! dump-ast prints it. No `joined_table` action raises an error: every
//! rejection is the grammar's, a syntax error at the token (`NATURAL JOIN
//! b ON x` at `ON`, `CROSS JOIN b USING (c)` at `USING`, `JOIN b` at the
//! end, `USING ()` at the `)`, `ON x AS y` at `AS`).
//!
//! The order is gram.y's (`%left JOIN CROSS LEFT FULL RIGHT INNER_P
//! NATURAL`): joins are left-associative, and a join binds tighter than
//! the comma (`FROM a, b JOIN c ON x` is two items); but a qualified
//! join's right side that a join keyword follows takes that join first,
//! as no `join_qual` lets the outer reduce (`a JOIN b JOIN c ON x ON y` is
//! `a JOIN (b JOIN c ON x) ON y`, `a JOIN b CROSS JOIN c ON x` is `a JOIN
//! (b CROSS JOIN c) ON x`). The item's levels ([`FromList::levels`], a
//! stack on the heap) hold this: the item's own, one per open `(` of a
//! `joined_table` ([`Kind::Paren`]) and one per right-nested join
//! ([`Kind::Right`]), each with the piece it holds and its pending join. A
//! join is built ([`join_node`]) when its right side is whole (CROSS,
//! NATURAL) or its `join_qual` is; then it is the left side of what
//! follows. An ON condition is read by parser/select.rs's loop
//! ([`Step::Expr`]); the token after it is named as after a clause's
//! `a_expr` ([`Parser::after_clause_expr`]: `ON x and` at the end, `ON x
//! and, c` at the `,`).
//!
//! **A `(` in FROM.** gram.y decides what a `(` opens only at the token
//! after the SELECT in it: `((SELECT 1)) s` is a `select_with_parens` in
//! two, `((SELECT 1) s JOIN u ON x)` a join in a `(`. So every `(` but the
//! last before a SELECT opens a `joined_table`'s level
//! ([`Parser::paren_start`]), and a `)` that follows the SELECT's own at
//! once closes it as the SELECT's ([`Parser::finish_subselect`]). After
//! `LATERAL` every `(` is the SELECT's. Only a `joined_table` with no alias
//! may be alone in a `(` (the oracle: `(t)`, `((SELECT 1) s)` and `((a
//! JOIN b ON x) y)` at the `)`; `(values)` at the `)`, `(1)` at the `1`,
//! `()` at the `)`).
//!
//! **Built (M3a-4): function tables.** `[LATERAL] func_table
//! func_alias_clause`, a `RangeFunction` (`lateral`, `ordinality`,
//! `is_rowsfrom`, `functions`, `alias`, `coldeflist`), as dump-ast prints
//! it. `func_table` is `func_expr_windowless opt_ordinality` or `ROWS FROM
//! '(' rowsfrom_list ')' opt_ordinality`; each of `functions` is a `List`
//! of the function and its `opt_col_def_list` (`AS '('
//! TableFuncElementList ')'` in ROWS FROM: a `List` of `ColumnDef`s; NIL,
//! a `Node` with no node, otherwise). A function starts at
//! [`Parser::at_function_table`]: a `func_name` and `(` (a call, with
//! every decoration of its arguments), `CAST (`, `COLLATION FOR`, a SQL
//! value function, and the SQL-syntax, XML and SQL/JSON forms of
//! [`COMMON_SUBEXPR`] before `(` (the JSON aggregates too). It is one
//! operand ([`Parser::read_windowless`]) that ends at its `)`: after it
//! `WITHIN`, `FILTER` and `OVER` are aliases (`FROM f() over (w)`), and a
//! cast, a typed-literal value, `.`, `[` or an operator is a syntax error
//! at it. `opt_ordinality` is `WITH_LA ORDINALITY` (lookahead.rs's).
//! `func_alias_clause` is `alias_clause`, or column definitions after
//! `AS`, `AS ColId` or `ColId` (`ColumnDef`: `colname`, `type_name`,
//! `is_local`, `coll_clause` a `CollateClause` with no `arg`, `location`
//! the name's). No action of these rules raises an error: every
//! rejection is the grammar's (`tests::invalid_function_tables_are_syntax_errors`).
//!
//! **Built (M3c-4): XMLTABLE.** `[LATERAL] xmltable opt_alias_clause` at
//! `XMLTABLE (` ([`Parser::at_xmltable`]), a `RangeTableFunc` read whole by
//! parser/xmltable.rs, its alias here.
//!
//! **Built (M3c-5): JSON_TABLE.** `[LATERAL] json_table opt_alias_clause`
//! at `JSON_TABLE (` ([`Parser::at_json_table`]), a `JsonTable` read whole
//! by parser/json_table.rs, its alias here; a piece of its height, as a
//! relation is. A SELECT tail after a subquery inside an open FROM
//! parenthesis continues the query, so
//! `((SELECT 1) UNION SELECT 2) s` makes one RangeSubselect.
//!
//! **What may follow a `table_ref`** (the oracle, every kwlist.h keyword
//! after `FROM r`, `FROM r x`, `FROM (SELECT 1)` and `FROM (SELECT 1) x`):
//! `,` and the end of the SELECT (the end of input or `;` in a statement,
//! the subquery's `)` in one, [`Parser::closes_subquery`]); a clause
//! keyword, which ends the list (parser/select.rs reads WHERE, GROUP BY
//! and HAVING, and names the error of the rest: `FROM r INTO x` and
//! `FROM r FROM u` at the keyword, M3a-1's order rule; `FROM r where` at
//! the end); a join keyword (`CROSS`, `FULL`, `INNER`, `JOIN`, `LEFT`,
//! `NATURAL`, `RIGHT`), a join's start; in a `(`, its `)`; after a
//! qualified join's right side ON or USING, and on a right-nested join's
//! level the ON or USING of the join it is the right side of; every other
//! token is a syntax error at it (`FROM r x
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
//! `SimpleSelect::height`). Each `(` of a `joined_table` opens a nesting
//! level ([`Parser::enter`]; one before a SELECT that turns out to be the
//! SELECT's own is closed at its `)` as before M3a-3), as does each
//! right-nested join, at its keyword; a left-deep join opens none. A
//! `JoinExpr` is one higher than its tallest side or ON condition (USING
//! names and aliases add nothing).
//! A FROM item higher than `max_depth` is [`Error::RecursionLimit`], a
//! `JoinExpr` at its first keyword (decision D-h: a join chain of any
//! length is read with no recursion, and stops at its height).
//!
//! A function table opens a nesting level at its first token (decision
//! D-c, measured below), and `ROWS FROM`'s `(` one more; its functions
//! open theirs (a call's `(`, ...), and a column definition's type
//! modifiers' `(` one, as a cast's does; column definition lists and
//! alias column lists open none. A `RangeFunction` is one higher than its
//! tallest function `List` or `ColumnDef` (RecursionLimit at its first
//! token past `max_depth`); a function `List` one higher than its function
//! and its column definitions' `List`, which is one higher than its
//! tallest `ColumnDef`; a `ColumnDef` one higher than its tallest type
//! modifier (0 with none).
//!
//! **Stack.** One level of `FROM (SELECT ... FROM (SELECT ...))` is
//! [`Parser::parse_subquery_operand`], [`Parser::read_simple_select`] and
//! parser/select.rs's `read_from_subquery`, which holds the subquery's
//! value; the list's state is boxed in the SELECT's ([`FromList`]), and
//! the work is in this module's steps and [`Parser::push_subselect`],
//! never on the recursion. A TABLESAMPLE or REPEATABLE expression, and a
//! join's ON condition, is one [`Parser::parse_expr`] from the same loop
//! ([`Step::Expr`]). Joins add no frame: their levels are on the heap
//! ([`FromList::levels`]), so a join recurses only in the drop.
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
//!
//! Re-measured at M3a-3 (same build and machine): those are unchanged
//! (301, 141, 249 levels); 943 levels of a parenthesized join, of a
//! left-deep join chain and of a right-nested one (277 bytes a level, the
//! drop's only); 278 of a FROM subquery on a join's right side (942 bytes,
//! one level each: D-c). The bound stops them at 256, 256, 256 and 85
//! levels (`tests::deep_from_nesting_fails_closed_on_a_small_stack`).
//!
//! Function tables (M3a-4): parser/select.rs's loop reads each function
//! (its subquery arm, [`Step::Function`], [`Parser::read_function_part`])
//! and each type modifier of a column definition ([`Step::Expr`]);
//! [`Parser::func_step`] reads the rest from the heap ([`FromList::func`]).
//! Re-measured at M3a-4 (debug, aarch64 macOS, this machine's toolchain,
//! which gives 300 levels of `FROM (SELECT ...)` at dc06f9b, not 301):
//! every shape above is unchanged on it (300, 141, 249, 943, 278 levels;
//! parser/sublink.rs's scalar subquery 270); 115 levels of `FROM
//! f((SELECT * FROM f(...)))`, of it in `ROWS FROM (...)` and after
//! `LATERAL` (2279 bytes a level: more than the two levels of the call's
//! `(` and the subquery's allow, so the function table opens a third, 760
//! bytes a level), and 178 of a subquery in a column definition's type
//! modifier (1472 bytes, three levels). The tree bound
//! stops them at 51, 51, 51 and 63 levels at `max_depth` 256.

use super::indirection::is_star;
use super::json_table::json_table_node;
use super::names::{is_col_id, is_col_label, is_type_function_name};
use super::select::is_select_clause;
use super::sublink::{starts_select, AFTER_INNER_SELECT};
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, Alias, CollateClause, ColumnDef, JoinExpr, JoinType, JsonTable, List, Node,
    RangeFunction, RangeSubselect, RangeTableSample, RangeVar, String as PgString,
    Token as PgToken, TypeName,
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
/// exactly these of the reserved and `type_func_name` keywords
/// (`CURRENT_TIME` and the others with a precision take `'(' Iconst ')'`,
/// parser/special.rs).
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

/// The col_name keywords that start a `func_expr_common_subexpr` or a
/// `json_aggregate_func` before `(`: a function table (M3a-4). Without
/// the `(` each is a relation name (`FROM coalesce`). The other c_expr
/// starts are no `func_expr_windowless`: the oracle rejects `FROM row(1)`,
/// `FROM grouping(a)`, `FROM exists(SELECT 1)` at the `(`, `FROM case` and
/// `FROM array[1]` at the keyword. (`COLLATION FOR` and `CAST` are
/// [`Parser::at_function_table`]'s own.)
const COMMON_SUBEXPR: [PgToken; 30] = [
    PgToken::Coalesce,
    PgToken::Nullif,
    PgToken::Greatest,
    PgToken::Least,
    PgToken::MergeAction,
    PgToken::Extract,
    PgToken::Normalize,
    PgToken::Overlay,
    PgToken::Position,
    PgToken::Substring,
    PgToken::Treat,
    PgToken::Trim,
    PgToken::Xmlconcat,
    PgToken::Xmlelement,
    PgToken::Xmlexists,
    PgToken::Xmlforest,
    PgToken::Xmlparse,
    PgToken::Xmlpi,
    PgToken::Xmlroot,
    PgToken::Xmlserialize,
    PgToken::Json,
    PgToken::JsonArray,
    PgToken::JsonArrayagg,
    PgToken::JsonExists,
    PgToken::JsonObject,
    PgToken::JsonObjectagg,
    PgToken::JsonQuery,
    PgToken::JsonScalar,
    PgToken::JsonSerialize,
    PgToken::JsonValue,
];

/// A function table being read (M3a-4), on the heap: in a subquery its
/// state is on the recursion.
struct FuncTable {
    lateral: bool,
    /// `ROWS FROM '(' rowsfrom_list ')'`.
    rowsfrom: bool,
    /// The byte offset of its first token (after `LATERAL`).
    at: usize,
    /// What [`Parser::func_step`] reads next.
    stage: FuncStage,
    /// Its `functions`: each a `List` of the function and its
    /// `opt_col_def_list` (a `List` of `ColumnDef`s, or NIL).
    functions: Vec<Node>,
    /// The height of the tallest of them.
    tallest: usize,
    /// The function just read and its height, before its column
    /// definitions (a `ROWS FROM` item's) are.
    func: Option<(Box<Node>, usize)>,
    ordinality: bool,
    alias: Option<Alias>,
    /// The whole item's column definitions (`func_alias_clause`'s) and the
    /// height of the tallest.
    alias_defs: Option<(Vec<Node>, usize)>,
    /// The column definitions being read and the height of the tallest.
    defs: Option<(Vec<Node>, usize)>,
    /// The column definition being read.
    coldef: Option<Box<Coldef>>,
}

/// Where [`Parser::func_step`] is in a [`FuncTable`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum FuncStage {
    /// A function is next (parser/select.rs's loop reads it).
    Function,
    /// A function was read: its `ROWS FROM` column definitions, `,` or
    /// `)` next ([`Parser::after_function`]).
    AfterFunction,
    /// In column definitions ([`Parser::coldefs_step`]).
    Defs,
    /// A type modifier is next (parser/select.rs's loop reads it).
    Typmod,
    /// The functions were read: `opt_ordinality` and `func_alias_clause`
    /// next ([`Parser::func_table_tail`]).
    Tail,
    /// Whole: the `RangeFunction` is built.
    Done,
}

/// A `TableFuncElement` being read.
struct Coldef {
    colname: String,
    location: i32,
    type_name: Box<TypeName>,
    /// One higher than its tallest type modifier so far (0 with none).
    height: usize,
    /// In its type's modifiers' `(`: a modifier or `,` or `)` is next.
    in_typmods: bool,
}

/// The FROM list parser/select.rs's loop is reading (its `SimpleSelect`
/// holds it). On the heap: in a subquery that state is on the recursion.
pub(super) struct FromList {
    single: bool,
    items: Vec<Node>,
    /// The height of the tallest item so far, if it has one.
    tallest: Option<usize>,
    /// The levels of the item being read, outermost first: its own
    /// ([`Kind::Top`]), then each open `(` of a `joined_table` and each
    /// join's right side that a join keyword continues. Empty between
    /// items.
    levels: Vec<Level>,
    /// What [`Parser::next_from_part`] reads at the cursor.
    want: Want,
    /// The expression the caller reads is the ON condition of the join on
    /// top ([`Parser::place_from_expr`]).
    on: bool,
    /// The subquery item whose `select_with_parens` the caller reads next.
    sub: Option<SubItem>,
    /// The TABLESAMPLE clause whose expressions the caller reads.
    sample: Option<Box<Sample>>,
    /// The function table whose next function the caller reads.
    func: Option<Box<FuncTable>>,
    /// A JSON_TABLE item the caller reads next ([`Step::Function`]); `true`
    /// after `LATERAL`.
    json_table: Option<bool>,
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

    /// The caller reads a function of its function table next
    /// ([`Step::Function`]), not a subquery item's SELECT.
    pub(super) fn wants_function(&self) -> bool {
        self.func.is_some() || self.json_table.is_some()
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
    /// A function of the function table [`FromList::func`]
    /// ([`Parser::read_function_part`]).
    Function,
    /// A TABLESAMPLE or REPEATABLE expression ([`FromList::sample`]), or a
    /// join's ON condition ([`FromList::on`]).
    Expr,
}

/// What [`Parser::next_from_part`] reads at the cursor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    /// A `table_ref`.
    TableRef,
    /// The token after the piece on top ([`Level::left`]); `expr`: an ON
    /// condition ended there ([`Parser::after_clause_expr`] names the
    /// error).
    After { expr: bool },
    /// The `join_qual` of the join on top, after its right side.
    Qual,
}

/// What a [`Level`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The FROM list item itself: `,` or the list's end follows it.
    Top,
    /// A `(` of a `joined_table` (a nesting level); only `)` ends it.
    Paren,
    /// The right side of a qualified join on the level below, which a join
    /// keyword continued (`a JOIN b JOIN c ON x ON y`, gram.y shifts the
    /// second JOIN: `a JOIN (b JOIN c ON x) ON y`); a nesting level, ended
    /// by that join's ON or USING.
    Right,
}

/// One level of a FROM item ([`FromList::levels`]).
struct Level {
    kind: Kind,
    /// The byte offset of its `(` ([`Kind::Paren`]).
    at: usize,
    /// What it holds so far: a whole `table_ref` or `joined_table`.
    left: Option<Piece>,
    /// The join after it whose right side is not read yet, or (in
    /// [`Want::Qual`]) whose `join_qual` is not.
    join: Option<Box<Join>>,
}

/// A whole `table_ref` and its height.
struct Piece {
    node: Box<Node>,
    height: usize,
    /// A `joined_table` with no alias: a `)` may close a `(` around it
    /// (`((a JOIN b ON x))`); no other `table_ref` may be alone in one
    /// (the oracle: `(t)`, `((a JOIN b ON x) y)` at the `)`).
    joined: bool,
}

/// A join being read: its type, its left side, then its right side and
/// its `join_qual`.
struct Join {
    jointype: JoinType,
    natural: bool,
    /// It takes a `join_qual` (not CROSS, not NATURAL).
    qualified: bool,
    /// The byte offset of its first keyword.
    at: usize,
    larg: Piece,
    rarg: Option<Piece>,
    using: Vec<Node>,
    using_alias: Option<Alias>,
    quals: Option<(Box<Node>, usize)>,
}

/// A `[LATERAL] select_with_parens` item, before its SELECT is read.
#[derive(Clone, Copy)]
struct SubItem {
    lateral: bool,
    /// The byte offset of its first `(`.
    at: usize,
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
    /// A FROM list or the single table_ref after MERGE USING. The clause
    /// keyword has already been consumed.
    #[inline(never)]
    pub(super) fn new_from_list(&self, single: bool) -> Box<FromList> {
        Box::new(FromList {
            single,
            items: Vec::new(),
            tallest: None,
            levels: Vec::new(),
            want: Want::TableRef,
            on: false,
            sub: None,
            sample: None,
            func: None,
            json_table: None,
            done: false,
            error: None,
        })
    }

    /// One step of the FROM list `from`, which parser/select.rs's
    /// `select_step` takes while the list is read: the part its loop reads
    /// next ([`Step`]), or `None` after reading on (to the token after the
    /// list too, [`FromList::is_done`]). An error from a part the loop
    /// read waits in the list and comes back here.
    #[inline(never)]
    pub(super) fn next_from_part(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        if let Some(e) = from.error.take() {
            return Err(e);
        }
        if from.sample.is_some() {
            return self.sample_step(from);
        }
        if from.func.is_some() {
            return self.func_step(from);
        }
        match from.want {
            Want::TableRef => self.table_ref(from),
            Want::After { expr } => self.after_piece(from, expr).map(|()| None),
            Want::Qual => self.join_qual(from),
        }
    }

    /// The `table_ref` at the cursor: a subquery item's start, a
    /// TABLESAMPLE's first argument, the `(` of a `joined_table`, or
    /// (`None`) a relation item read whole.
    fn table_ref(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        if from.levels.is_empty() {
            from.levels.push(level(Kind::Top, 0, None));
        }
        let Some(first) = self.peek() else {
            // `SELECT * FROM r,`: a `table_ref` must follow.
            return Err(self.syntax(None));
        };
        if is_keyword(first, PgToken::LateralP) {
            self.bump();
            return match self.peek() {
                Some(open) if open.kind == TokenKind::LParen => self.lateral_subquery(from),
                Some(_) if self.at_xmltable() => self.xmltable_item(from, true),
                Some(_) if self.at_json_table() => self.json_table_item(from, true),
                Some(_) if self.at_function_table(false) => self.function_table(from, true),
                next => Err(self.lateral_error(next)),
            };
        }
        if first.kind == TokenKind::LParen {
            return self.paren_start(from);
        }
        if self.at_xmltable() {
            return self.xmltable_item(from, false);
        }
        if self.at_json_table() {
            return self.json_table_item(from, false);
        }
        if self.at_function_table(false) {
            return self.function_table(from, false);
        }
        let rangevar = self.read_relation(first)?;
        if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::Tablesample))
        {
            return self.start_tablesample(from, rangevar);
        }
        self.piece_done(from, table_piece(rangevar, 0))?;
        Ok(None)
    }

    /// Whether `XMLTABLE (` is at the cursor (M3c-4); without the `(`
    /// `xmltable` is a relation's name.
    fn at_xmltable(&self) -> bool {
        self.peek()
            .is_some_and(|t| is_keyword(t, PgToken::Xmltable))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.kind == TokenKind::LParen)
    }

    #[inline(never)]
    fn xmltable_item(&mut self, from: &mut FromList, lateral: bool) -> Result<Option<Step>> {
        let mut item = self.parse_xmltable()?;
        let height = self.height;
        let alias = self.opt_alias()?;
        if let Some(node::Node::RangeTableFunc(table)) = item.node.as_mut() {
            table.lateral = lateral;
            table.alias = alias;
        }
        self.piece_done(from, table_piece(item, height))?;
        Ok(None)
    }

    /// Whether `JSON_TABLE (` is at the cursor (M3c-5); without the `(`
    /// `json_table` is a relation's name.
    fn at_json_table(&self) -> bool {
        self.peek()
            .is_some_and(|t| is_keyword(t, PgToken::JsonTable))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.kind == TokenKind::LParen)
    }

    /// `[LATERAL] json_table opt_alias_clause` at the cursor, `JSON_TABLE
    /// (`: parser/select.rs's loop reads it ([`Step::Function`],
    /// [`Parser::read_function_part`]), as a function table's function, so
    /// its expressions recurse from that loop's frame, not from this
    /// module's steps.
    fn json_table_item(&mut self, from: &mut FromList, lateral: bool) -> Result<Option<Step>> {
        from.json_table = Some(lateral);
        Ok(Some(Step::Function))
    }

    /// The JSON_TABLE item `table` (parser/json_table.rs,
    /// [`Parser::read_json_table`]) and its height, or its error: its
    /// `opt_alias_clause`, then a piece as a relation is. An error waits in
    /// the list.
    #[inline(never)]
    fn push_json_table(&mut self, from: &mut FromList, table: Result<(Box<JsonTable>, usize)>) {
        let result = table.and_then(|(mut table, height)| {
            table.alias = self.opt_alias()?;
            self.piece_done(from, table_piece(json_table_node(table), height))
        });
        if let Err(e) = result {
            from.error = Some(e);
        }
    }

    /// A `(` after `LATERAL` (the cursor): a `select_with_parens` if a
    /// `select_no_parens` starts after its `(`s ([`starts_select`]), which
    /// the caller reads, its `(`s all its own. Nothing else may follow
    /// (the oracle: `LATERAL (t)` and `LATERAL ((t))` at `t`, `LATERAL (1)`
    /// at `1`, `LATERAL (values)` at the `)`).
    fn lateral_subquery(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let (token, next, at) = self.after_parens();
        if starts_select(token, next) {
            from.sub = Some(SubItem { lateral: true, at });
            return Ok(Some(Step::Subquery));
        }
        match token {
            // `(values)`: a VALUES that starts a SELECT has `(` after it.
            Some(t) if is_keyword(t, PgToken::Values) => Err(self.syntax(next)),
            other => Err(self.syntax(other)),
        }
    }

    /// The first token after the `(`s at the cursor, the token after it,
    /// and the byte offset of the first `(`.
    fn after_parens(&self) -> (Option<&Token>, Option<&Token>, usize) {
        let mut i = self.pos;
        while self
            .tokens
            .get(i)
            .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            i += 1;
        }
        let at = self
            .tokens
            .get(self.pos)
            .map_or(self.sql.len(), |t| t.span.start);
        (self.tokens.get(i), self.tokens.get(i + 1), at)
    }

    /// A `(` at the cursor, no `LATERAL` before it: the `(`s of
    /// `joined_table`s ([`Kind::Paren`], each a nesting level), and then a
    /// `table_ref`. If a `select_no_parens` starts after the last `(`
    /// ([`starts_select`]), that `(` is the `select_with_parens`' own,
    /// which the caller reads; a `(` before it is its own too when a `)`
    /// follows the SELECT's `)` at once ([`Parser::finish_subselect`]:
    /// gram.y decides at that token, `((SELECT 1)) s` against
    /// `((SELECT 1) s JOIN u ON x)`). The oracle: `(values)` at the `)`,
    /// `(1)` at the `1`, `()` at the `)` ([`Parser::read_relation`]).
    fn paren_start(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let (token, next, _) = self.after_parens();
        let select = starts_select(token, next);
        if !select && token.is_some_and(|t| is_keyword(t, PgToken::Values)) {
            return Err(self.syntax(next));
        }
        while let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) {
            if select
                && !self
                    .tokens
                    .get(self.pos + 1)
                    .is_some_and(|t| t.kind == TokenKind::LParen)
            {
                from.sub = Some(SubItem {
                    lateral: false,
                    at: open.span.start,
                });
                return Ok(Some(Step::Subquery));
            }
            self.enter(open)?;
            from.levels.push(level(Kind::Paren, open.span.start, None));
            self.bump();
        }
        from.want = Want::TableRef;
        Ok(None)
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
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            from.error = Some(e);
        }
    }

    /// The `RangeSubselect` of `sub` over `select`, with its alias. First,
    /// without `LATERAL`, each `)` that closes a `(` before the SELECT's
    /// with nothing else in it: that `(` was the `select_with_parens`' own
    /// ([`Parser::paren_start`]). After such a `(`'s SELECT, a set
    /// operation or a clause of `select_no_parens` ([`AFTER_INNER_SELECT`])
    /// continues the query before its alias.
    #[inline(never)]
    fn finish_subselect(
        &mut self,
        from: &mut FromList,
        sub: SubItem,
        mut select: Box<Node>,
    ) -> Result<()> {
        let at = if sub.lateral {
            sub.at
        } else {
            self.close_select_parens(from, sub.at, &mut select)?
        };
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
                offset: at,
            });
        }
        self.piece_done(from, table_piece(item, height))
    }

    /// After a SELECT's `)` (no `LATERAL`, its first `(` at `at`): each `)`
    /// that closes a `(` on top with nothing in it, which was the SELECT's
    /// own (a `select_with_parens` around it); the byte offset of the
    /// outermost `(` it has then. A set operation or a clause of
    /// `select_no_parens` completes before the closing parenthesis.
    #[inline(never)]
    fn close_select_parens(
        &mut self,
        from: &mut FromList,
        mut at: usize,
        select: &mut Node,
    ) -> Result<usize> {
        while let Some(t) = self.peek() {
            let Some(open_at) = from
                .levels
                .last()
                .filter(|l| l.kind == Kind::Paren && l.left.is_none() && l.join.is_none())
                .map(|l| l.at)
            else {
                break;
            };
            if t.kind == TokenKind::RParen {
                at = open_at;
                from.levels.pop();
                self.bump();
                self.leave();
            } else if is_keyword_in(t, &AFTER_INNER_SELECT) {
                self.enter_levels(t, 4)?;
                let outer = self.subquery.replace(self.depth);
                self.read_select_tail(select)?;
                self.depth -= 4;
                self.subquery = outer;
                self.require_kind(TokenKind::RParen)?;
                from.levels.pop();
                at = open_at;
                self.leave();
            } else {
                break;
            }
        }
        Ok(at)
    }

    /// A whole `table_ref` (or `joined_table`) `piece` was read: the right
    /// side of the join on top, which a CROSS or NATURAL join ends at once
    /// and any other reads its `join_qual` after ([`Want::Qual`]); or what
    /// the level on top holds.
    fn piece_done(&mut self, from: &mut FromList, piece: Piece) -> Result<()> {
        let Some(top) = from.levels.last_mut() else {
            return Err(super::internal(self.sql.len(), "a FROM item with no level"));
        };
        match top.join.take() {
            Some(mut join) if join.qualified => {
                join.rarg = Some(piece);
                top.join = Some(join);
                from.want = Want::Qual;
            }
            Some(mut join) => {
                join.rarg = Some(piece);
                top.left = Some(join_node(*join, self.max_depth)?);
                from.want = Want::After { expr: false };
            }
            None => {
                top.left = Some(piece);
                from.want = Want::After { expr: false };
            }
        }
        Ok(())
    }

    /// The token after the piece on top of `from`'s levels: a join keyword
    /// (its `join_type` and `JOIN`, then a `table_ref`); on a `(`'s level
    /// its `)` ([`Parser::close_join_paren`]); on a join's right side the ON or
    /// USING of that join; on the item's own level `,` (the next item
    /// follows) or the end of the list ([`Parser::ends_from_list`]). Any
    /// other token is a syntax error at it (`expr`: after an ON condition,
    /// [`Parser::after_clause_expr`]'s error).
    fn after_piece(&mut self, from: &mut FromList, expr: bool) -> Result<()> {
        let token = self.peek();
        let kind = from.levels.last().map_or(Kind::Top, |l| l.kind);
        match token {
            Some(t) if is_keyword_in(t, &JOIN_KEYWORDS) => return self.join_start(from, t),
            Some(t) if kind == Kind::Paren && t.kind == TokenKind::RParen => {
                return self.close_join_paren(from, t)
            }
            Some(t)
                if kind == Kind::Right
                    && (is_keyword(t, PgToken::On) || is_keyword(t, PgToken::Using)) =>
            {
                return self.close_right(from)
            }
            Some(t) if kind == Kind::Top && !from.single && t.kind == TokenKind::Comma => {
                self.finish_item(from)?;
                self.bump();
                from.want = Want::TableRef;
                return Ok(());
            }
            t if kind == Kind::Top && self.ends_from_list(t) => {
                self.finish_item(from)?;
                from.done = true;
                return Ok(());
            }
            _ => {}
        }
        Err(match token {
            Some(t) if expr => self.after_clause_expr(t),
            other => self.syntax(other),
        })
    }

    /// Whether `token` ends the FROM list: a clause keyword, which
    /// parser/select.rs's `next_clause` reads or rejects (the oracle, each
    /// keyword after `FROM r` and `FROM r x`: the clause keywords are each a
    /// syntax error at the end when nothing follows, `INTO` and `FROM` at
    /// the keyword, M3a-1's order rules); or the end of the SELECT: the end
    /// of input or `;` in a statement, the subquery's `)` in one
    /// ([`Parser::closes_subquery`]).
    fn ends_from_list(&self, token: Option<&Token>) -> bool {
        if token.is_some_and(|t| is_select_clause(t) || self.ends_query_suffix(t)) {
            return true;
        }
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// The item on the list's own level is whole: into the list.
    fn finish_item(&mut self, from: &mut FromList) -> Result<()> {
        match from.levels.pop() {
            Some(Level {
                left: Some(piece),
                join: None,
                ..
            }) if from.levels.is_empty() => {
                push_from_item(from, piece.node, piece.height);
                Ok(())
            }
            _ => Err(super::internal(self.sql.len(), "a FROM item not whole")),
        }
    }

    /// `join_type` and `JOIN` at `first` (the cursor), after the piece on
    /// top, which becomes the join's left side: `CROSS JOIN`, `[NATURAL]
    /// JOIN`, `[NATURAL] INNER JOIN`, `[NATURAL] {FULL | LEFT | RIGHT}
    /// [OUTER] JOIN`. Any other token where a keyword of these must come is
    /// a syntax error at it (the oracle: `NATURAL CROSS JOIN` at `CROSS`,
    /// `INNER OUTER` at `OUTER`, `LEFT b` at `b`, `a full` and `a cross` at
    /// the end).
    fn join_start(&mut self, from: &mut FromList, first: &Token) -> Result<()> {
        let at = first.span.start;
        self.bump();
        let cross = is_keyword(first, PgToken::Cross);
        let natural = is_keyword(first, PgToken::Natural);
        let kind_token = if natural {
            let t = self.peek();
            if t.is_some_and(|t| join_type_of(t).is_some()) {
                self.bump();
            }
            t.filter(|t| join_type_of(t).is_some())
        } else if cross || is_keyword(first, PgToken::Join) {
            None
        } else {
            Some(first)
        };
        let jointype = kind_token
            .and_then(join_type_of)
            .unwrap_or(JoinType::JoinInner);
        if kind_token.is_some_and(|t| !is_keyword(t, PgToken::InnerP))
            && self.peek().is_some_and(|t| is_keyword(t, PgToken::OuterP))
        {
            self.bump();
        }
        if !is_keyword(first, PgToken::Join) {
            match self.peek() {
                Some(t) if is_keyword(t, PgToken::Join) => self.bump(),
                other => return Err(self.syntax(other)),
            }
        }
        let Some(top) = from.levels.last_mut() else {
            return Err(super::internal(at, "a join with no level"));
        };
        let Some(larg) = top.left.take() else {
            return Err(super::internal(at, "a join with no left side"));
        };
        top.join = Some(Box::new(Join {
            jointype,
            natural,
            qualified: !cross && !natural,
            at,
            larg,
            rarg: None,
            using: Vec::new(),
            using_alias: None,
            quals: None,
        }));
        from.want = Want::TableRef;
        Ok(())
    }

    /// The `join_qual` of the qualified join on top, its right side read:
    /// `ON a_expr` (the caller reads the condition, [`Step::Expr`]) or
    /// `USING '(' name_list ')' [AS ColId]`. A join keyword instead
    /// continues the right side ([`Kind::Right`], a nesting level). Any
    /// other token is a syntax error at it (the oracle: `a JOIN b` at the
    /// end, `a JOIN b WHERE x` at `WHERE`).
    fn join_qual(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let token = self.peek();
        match token {
            Some(t) if is_keyword(t, PgToken::On) => {
                self.bump();
                if let Some(e) = self.clause_expr_start_error() {
                    return Err(e);
                }
                from.on = true;
                Ok(Some(Step::Expr))
            }
            Some(t) if is_keyword(t, PgToken::Using) => {
                self.bump();
                self.read_using(from)?;
                Ok(None)
            }
            Some(t) if is_keyword_in(t, &JOIN_KEYWORDS) => {
                self.enter(t)?;
                let rarg = from
                    .levels
                    .last_mut()
                    .and_then(|l| l.join.as_mut())
                    .and_then(|j| j.rarg.take());
                from.levels.push(level(Kind::Right, t.span.start, rarg));
                from.want = Want::After { expr: false };
                Ok(None)
            }
            other => Err(self.syntax(other)),
        }
    }

    /// `'(' name_list ')' opt_alias_clause_for_join_using` after `USING`
    /// (the cursor), then the join on top whole. The oracle: `USING ()`
    /// and `USING (c,)` at the `)`, `USING c` at `c`, `USING (c.d)` at the
    /// `.`; only `AS ColId` is an alias (`USING (c) y` at `y`, `AS y (z)`
    /// at the `(`, `AS left` at `left`).
    fn read_using(&mut self, from: &mut FromList) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::LParen => self.bump(),
            other => return Err(self.syntax(other)),
        }
        let mut names = Vec::new();
        loop {
            match self.peek() {
                Some(t) if is_col_id(&t.kind) => names.push(string(self.take_name(t)?)),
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
        let mut alias = None;
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::As)) {
            self.bump();
            match self.peek() {
                Some(t) if is_col_id(&t.kind) => {
                    alias = Some(Alias {
                        aliasname: self.take_name(t)?,
                        colnames: Vec::new(),
                    });
                }
                other => return Err(self.syntax(other)),
            }
        }
        let Some(top) = from.levels.last_mut() else {
            return Err(super::internal(self.sql.len(), "USING with no level"));
        };
        let Some(mut join) = top.join.take() else {
            return Err(super::internal(self.sql.len(), "USING with no join"));
        };
        join.using = names;
        join.using_alias = alias;
        top.left = Some(join_node(*join, self.max_depth)?);
        from.want = Want::After { expr: false };
        Ok(())
    }

    /// The ON or USING (the cursor) of the join below a [`Kind::Right`]
    /// level: that level's piece is the join's right side, whose
    /// `join_qual` follows.
    fn close_right(&mut self, from: &mut FromList) -> Result<()> {
        let piece = match from.levels.pop() {
            Some(Level {
                kind: Kind::Right,
                left: Some(piece),
                join: None,
                ..
            }) => piece,
            _ => {
                return Err(super::internal(
                    self.sql.len(),
                    "a join's right side not whole",
                ))
            }
        };
        self.leave();
        match from.levels.last_mut().and_then(|l| l.join.as_mut()) {
            Some(join) if join.rarg.is_none() => join.rarg = Some(piece),
            _ => return Err(super::internal(self.sql.len(), "a right side with no join")),
        }
        from.want = Want::Qual;
        Ok(())
    }

    /// The `)` at `close` (the cursor) of the `(` on top: `'(' joined_table
    /// ')'`, then an optional `alias_clause` (on the `JoinExpr`). Only a
    /// `joined_table` with no alias may be in it ([`Piece::joined`]; the
    /// oracle: `(t)`, `((SELECT 1) s)` and `((a JOIN b ON x) y)` at the
    /// `)`).
    fn close_join_paren(&mut self, from: &mut FromList, close: &Token) -> Result<()> {
        let mut piece = match from.levels.pop() {
            Some(Level {
                left: Some(piece),
                join: None,
                ..
            }) if piece.joined => piece,
            _ => return Err(self.syntax(Some(close))),
        };
        self.bump();
        self.leave();
        if let Some(alias) = self.opt_alias()? {
            if let Some(node::Node::JoinExpr(join)) = piece.node.node.as_mut() {
                join.alias = Some(alias);
            }
            piece.joined = false;
        }
        self.piece_done(from, piece)
    }

    /// The error after `LATERAL` when neither `(`, `XMLTABLE (`, `JSON_TABLE (`,
    /// nor a function table follows (`next`): a
    /// name ([`Parser::after_name_error`]: `LATERAL t x` at `x`, `LATERAL
    /// t` at the end, `LATERAL row(1)` at the `(`); any other token is the
    /// oracle's syntax error at it (`LATERAL 1` at `1`).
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
        self.after_name_error()
    }

    /// The error at a name at the cursor (a `ColId` or a `type_func_name`
    /// keyword) where a function table must start and none does
    /// ([`Parser::at_function_table`]): no `func_name` and `(` follow. A
    /// syntax error at the token after the name and its `.attr_name`
    /// parts (`ROWS FROM (t)` and `ROWS FROM (s.t)` at the `)`, `ROWS FROM
    /// (row(1))` at the `(`: a col_name keyword alone is no `func_name`),
    /// or after a `.` at the token after it.
    #[cold]
    #[inline(never)]
    fn after_name_error(&self) -> Error {
        let first = self.peek();
        if !first.is_some_and(|t| is_col_id(&t.kind)) {
            return self.syntax(self.tokens.get(self.pos + 1));
        }
        let mut i = self.pos + 1;
        while let (Some(dot), Some(attr)) = (self.tokens.get(i), self.tokens.get(i + 1)) {
            if dot.kind != TokenKind::Dot || !is_col_label(&attr.kind) {
                break;
            }
            i += 2;
        }
        match self.tokens.get(i) {
            Some(dot) if dot.kind == TokenKind::Dot => self.syntax(self.tokens.get(i + 1)),
            after => self.syntax(after),
        }
    }

    /// The error for a `table_ref` (or `LATERAL` item) that starts at `t`
    /// (the cursor) and is neither a relation, `XMLTABLE (`, `JSON_TABLE (`,
    /// nor a function table ([`Parser::at_function_table`] read those), if it
    /// is one: any other reserved or
    /// `type_func_name` keyword is a syntax error at it, or (`CAST` and a
    /// `type_func_name` keyword, which only a `(` may follow) at the token
    /// after it. The oracle: `FROM select`, `FROM where` at the keyword;
    /// `FROM left`, `FROM cast` at the end, `FROM left x` at `x`. `None`
    /// for a `ColId`, and a token that is no keyword.
    fn function_item_error(&self, t: &Token) -> Option<Error> {
        let next = self.tokens.get(self.pos + 1);
        let TokenKind::Keyword { token: id, .. } = t.kind else {
            return None;
        };
        match id {
            _ if is_col_id(&t.kind) => None,
            _ if id == PgToken::Cast || is_type_function_name(&t.kind) => Some(self.syntax(next)),
            _ => Some(self.syntax(Some(t))),
        }
    }

    /// Whether a function table (M3a-4, gram.y's `func_table`) starts at
    /// the cursor: `ROWS FROM` (not as a `rowsfrom_item`: `ROWS FROM (ROWS
    /// FROM ...` is the call `rows` with no `(`, the oracle's error at the
    /// second `FROM`), a SQL value function ([`VALUE_FUNCTIONS`]), `CAST
    /// (`, `COLLATION FOR`, a col_name keyword of [`COMMON_SUBEXPR`] and
    /// `(`, or a `func_name` and `(` ([`Parser::func_name_end`]: `f(`,
    /// `s.f(`, `a.b.c.d(`, `left(`, `rows(`, `operator(`).
    fn at_function_table(&self, rowsfrom_item: bool) -> bool {
        let Some(t) = self.peek() else {
            return false;
        };
        let next = self.tokens.get(self.pos + 1);
        let paren = next.is_some_and(|n| n.kind == TokenKind::LParen);
        if let TokenKind::Keyword { token: id, .. } = t.kind {
            match id {
                PgToken::Rows
                    if !rowsfrom_item && next.is_some_and(|n| is_keyword(n, PgToken::From)) =>
                {
                    return true
                }
                _ if VALUE_FUNCTIONS.contains(&id) => return true,
                PgToken::Cast => return paren,
                PgToken::Collation if next.is_some_and(|n| is_keyword(n, PgToken::For)) => {
                    return true
                }
                _ if COMMON_SUBEXPR.contains(&id) => return paren,
                _ => {}
            }
        }
        self.func_name_end()
            .and_then(|end| self.tokens.get(end))
            .is_some_and(|t| t.kind == TokenKind::LParen)
    }

    /// The function table at the cursor ([`Parser::at_function_table`]),
    /// after `LATERAL` if `lateral`: `func_table func_alias_clause`, a
    /// `RangeFunction`. Read up to its first function: parser/select.rs's
    /// loop reads each function ([`Step::Function`],
    /// [`Parser::read_function_part`]) and each type modifier of a column
    /// definition ([`Step::Expr`], [`Parser::place_from_expr`]), and
    /// [`Parser::func_step`] reads the rest, so one level of a function
    /// table in a function's argument or a type modifier is that loop's
    /// frame and the expression's recursion, as a FROM subquery's is; the
    /// state is on the heap ([`FromList::func`]).
    fn function_table(&mut self, from: &mut FromList, lateral: bool) -> Result<Option<Step>> {
        from.func = Some(self.open_func_table(lateral)?);
        Ok(Some(Step::Function))
    }

    /// The next function of the function table `from` reads
    /// ([`FromList::func`]), at the cursor, for parser/select.rs's loop
    /// ([`Step::Function`]): [`Parser::read_windowless`], kept in the table
    /// with its height ([`Parser::height`]). An error waits in the list.
    /// A JSON_TABLE item ([`FromList::json_table`]) is read here whole
    /// ([`Parser::read_json_table`]).
    #[inline(never)]
    pub(super) fn read_function_part(&mut self, from: &mut FromList) {
        if let Some(lateral) = from.json_table.take() {
            let table = self.read_json_table(lateral);
            return self.push_json_table(from, table);
        }
        let rowsfrom = from.func.as_ref().is_some_and(|f| f.rowsfrom);
        let func = self.read_windowless(rowsfrom);
        self.push_function(from, func);
    }

    /// Keep `func` ([`Parser::height`] high), or its error, in the function
    /// table of `from`. Off the recursion.
    #[inline(never)]
    fn push_function(&mut self, from: &mut FromList, func: Result<Box<Node>>) {
        let error = match (func, from.func.as_mut()) {
            (Ok(func), Some(table)) => {
                table.func = Some((func, self.height));
                table.stage = FuncStage::AfterFunction;
                return;
            }
            (Ok(_), None) => super::internal(self.sql.len(), "a FROM function with no table"),
            (Err(e), _) => e,
        };
        from.error = Some(error);
    }

    /// The state of the function table at the cursor, its first token one
    /// nesting level deeper (decision D-c: one level of a function table
    /// in a function's argument, 2279 bytes, is more than the 2 x 1000
    /// bytes the call's `(` and the subquery's `(` allow, the module docs), past
    /// `ROWS FROM (` (one more level, closed at its `)`) if it starts so. The oracle: `ROWS FROM` at the end, `ROWS FROM f()` at
    /// `f`.
    #[inline(never)]
    fn open_func_table(&mut self, lateral: bool) -> Result<Box<FuncTable>> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        self.enter(first)?;
        let rowsfrom = is_keyword(first, PgToken::Rows)
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| is_keyword(t, PgToken::From));
        if rowsfrom {
            self.pos += 2;
            match self.peek() {
                Some(open) if open.kind == TokenKind::LParen => {
                    self.enter(open)?;
                    self.bump();
                }
                other => return Err(self.syntax(other)),
            }
        }
        Ok(Box::new(FuncTable {
            lateral,
            rowsfrom,
            at: first.span.start,
            stage: FuncStage::Function,
            functions: Vec::new(),
            tallest: 0,
            func: None,
            ordinality: false,
            alias: None,
            alias_defs: None,
            defs: None,
            coldef: None,
        }))
    }

    /// gram.y's `func_expr_windowless` at the cursor: one operand
    /// ([`Parser::parse_operand`]) that ends at its call's `)`. With
    /// [`Parser::c_expr_at`] at this depth no `::` cast follows it
    /// (`FROM f()::int` is the oracle's syntax error at the `::`); with
    /// [`Parser::windowless`] at its first token no typed-literal value,
    /// WITHIN GROUP, FILTER or OVER does (`FROM f(1) 'x'` at `'x'`; `FROM
    /// f() over (w)` is the alias `over`). `.`, `[` and `(` after it are
    /// the call's syntax errors (`FROM f().a` at the `.`). In `ROWS FROM`
    /// (`rowsfrom`) a function table must start here, else the error
    /// ([`Parser::rowsfrom_item_error`]).
    ///
    /// **Stack.** On the recursion: it holds the saved fields only.
    #[allow(clippy::question_mark)]
    #[inline(never)]
    fn read_windowless(&mut self, rowsfrom: bool) -> Result<Box<Node>> {
        if rowsfrom && !self.at_function_table(true) {
            return Err(self.rowsfrom_item_error());
        }
        let c_expr_at = self.c_expr_at.replace(self.depth);
        let windowless = self.windowless.replace(self.pos);
        let func = self.parse_operand();
        self.c_expr_at = c_expr_at;
        self.windowless = windowless;
        func
    }

    /// The error where a `rowsfrom_item` must start and no function table
    /// does: a name is [`Parser::after_name_error`]'s, any other token a
    /// syntax error at it (the oracle: `ROWS FROM ()` at the `)`, `ROWS
    /// FROM (1)` at `1`, `ROWS FROM ((f()))` at the second `(`, `ROWS FROM
    /// (xmltable(...))` at its `(`).
    #[cold]
    #[inline(never)]
    fn rowsfrom_item_error(&self) -> Error {
        match self.peek() {
            Some(t) if is_col_id(&t.kind) || is_type_function_name(&t.kind) => {
                self.after_name_error()
            }
            other => self.syntax(other),
        }
    }

    /// One step of the function table of `from` ([`FromList::func`]) at
    /// the cursor: the part parser/select.rs's loop reads next (a function,
    /// [`Step::Function`], or a type modifier, [`Step::Expr`]), or `None`
    /// once the `RangeFunction` is whole (then the piece on top).
    #[inline(never)]
    fn func_step(&mut self, from: &mut FromList) -> Result<Option<Step>> {
        let Some(mut table) = from.func.take() else {
            return Err(super::internal(self.sql.len(), "a FROM step with no table"));
        };
        loop {
            match table.stage {
                FuncStage::Function => {
                    from.func = Some(table);
                    return Ok(Some(Step::Function));
                }
                FuncStage::AfterFunction => self.after_function(&mut table)?,
                FuncStage::Defs => {
                    if self.coldefs_step(&mut table)? {
                        table.stage = FuncStage::Typmod;
                        from.func = Some(table);
                        return Ok(Some(Step::Expr));
                    }
                    self.defs_done(&mut table)?;
                }
                FuncStage::Typmod => {
                    return Err(super::internal(self.sql.len(), "a type modifier not read"))
                }
                FuncStage::Tail => self.func_table_tail(&mut table)?,
                FuncStage::Done => {
                    let piece = range_function(*table, self.max_depth)?;
                    self.leave();
                    self.piece_done(from, piece)?;
                    return Ok(None);
                }
            }
        }
    }

    /// After a function ([`FuncTable::func`]): in `ROWS FROM` its
    /// `opt_col_def_list` (`AS '(' TableFuncElementList ')'`,
    /// [`FuncStage::Defs`]), else the function is whole
    /// ([`Parser::function_done`]). The oracle: `ROWS FROM (f() AS x)` at
    /// `x`.
    fn after_function(&mut self, table: &mut FuncTable) -> Result<()> {
        if table.rowsfrom && self.peek().is_some_and(|t| is_keyword(t, PgToken::As)) {
            self.bump();
            match self.peek() {
                Some(open) if open.kind == TokenKind::LParen => {
                    self.bump();
                    table.defs = Some((Vec::new(), 0));
                    table.stage = FuncStage::Defs;
                    return Ok(());
                }
                other => return Err(self.syntax(other)),
            }
        }
        self.function_done(table, None)
    }

    /// The function [`FuncTable::func`] is whole, with its column
    /// definitions `defs` (a `ROWS FROM` item's): into the table's
    /// `functions`, then in `ROWS FROM` `,` (another function) or the `)`,
    /// else the tail ([`FuncStage::Tail`]). The oracle: `(f() x)` at `x`,
    /// `(f() over)` at `over` (no alias here), `(f() WITH ORDINALITY)` at
    /// `WITH`, `(f(),)` at the `)`, `(f()` at the end.
    fn function_done(
        &mut self,
        table: &mut FuncTable,
        defs: Option<(Vec<Node>, usize)>,
    ) -> Result<()> {
        let Some((func, height)) = table.func.take() else {
            return Err(super::internal(self.sql.len(), "a FROM function lost"));
        };
        let (item, item_height) = func_item(func, height, defs);
        table.tallest = table.tallest.max(item_height);
        table.functions.push(item);
        table.stage = FuncStage::Tail;
        if !table.rowsfrom {
            return Ok(());
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                table.stage = FuncStage::Function;
                Ok(())
            }
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
                Ok(())
            }
            other => Err(self.syntax(other)),
        }
    }

    /// After the functions: `opt_ordinality`, then `func_alias_clause`.
    /// gram.y: `alias_clause` (`[AS] ColId ['(' name_list ')']`), `AS '('
    /// TableFuncElementList ')'`, `[AS] ColId '(' TableFuncElementList
    /// ')'`, or nothing. After `ColId (` a `ColId` and `,` or `)` is a
    /// `name_list` (Bison reduces it to a `name` there), anything else a
    /// `TableFuncElementList` ([`FuncStage::Defs`]). The oracle: `f() x
    /// (a, b int)` at `int`, `f() x (a int, b)` at the `)`, `f() AS ()`
    /// and `f() x ()` at the `)`, `f() (a int)` at the `(` (the caller's),
    /// `f() AS x (a int) (b)` at the second `(` and `y` after it at `y`.
    fn func_table_tail(&mut self, table: &mut FuncTable) -> Result<()> {
        table.ordinality = self.opt_ordinality()?;
        table.stage = FuncStage::Done;
        let as_paren = self.peek().is_some_and(|t| is_keyword(t, PgToken::As))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.kind == TokenKind::LParen);
        if as_paren {
            self.pos += 2;
            table.defs = Some((Vec::new(), 0));
            table.stage = FuncStage::Defs;
            return Ok(());
        }
        let Some(aliasname) = self.alias_name()? else {
            return Ok(());
        };
        let mut alias = Alias {
            aliasname,
            colnames: Vec::new(),
        };
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            let defs = self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| is_col_id(&t.kind))
                && !self
                    .tokens
                    .get(self.pos + 2)
                    .is_some_and(|t| matches!(t.kind, TokenKind::Comma | TokenKind::RParen));
            if defs {
                self.bump();
                table.defs = Some((Vec::new(), 0));
                table.stage = FuncStage::Defs;
            } else {
                alias.colnames = self.alias_columns()?;
            }
        }
        table.alias = Some(alias);
        Ok(())
    }

    /// `opt_ordinality: WITH_LA ORDINALITY` at the cursor, if it is there.
    /// lookahead.rs makes `WITH` before `ORDINALITY` or `TIME` `WITH_LA`;
    /// after it only `ORDINALITY` may come (the oracle: `FROM f() WITH
    /// TIME ZONE` at `TIME`). A plain `WITH` there is the caller's syntax
    /// error at it (`FROM f() WITH x`, `FROM f() WITH`).
    fn opt_ordinality(&mut self) -> Result<bool> {
        if !self.peek().is_some_and(|t| is_keyword(t, PgToken::WithLa)) {
            return Ok(false);
        }
        self.bump();
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Ordinality) => {
                self.bump();
                Ok(true)
            }
            other => Err(self.syntax(other)),
        }
    }

    /// The column definitions of `table` ([`FuncTable::defs`]), after
    /// their `(`, read on up to a type modifier (`true`: the caller reads
    /// it, [`Parser::place_from_expr`]) or their `)` (`false`). Each
    /// `TableFuncElement` is `ColId Typename [COLLATE any_name]`, then `,`
    /// or the `)`. The `(` opens no nesting level, as an alias's column
    /// list does not; a type's modifiers' `(` does. The oracle: `AS (a
    /// int,)` and `AS (int)` at the `)`, `AS (a int b)` at `b`, `AS (a 1)`
    /// at `1`, `AS (select int)` and `AS (a select)` at `select`, `AS (a
    /// int NOT NULL)` at `NOT`, `AS (a int COLLATE)` at the `)`, `AS (a
    /// t%TYPE)` at the `%`, `AS (a numeric())` at the `)`.
    #[inline(never)]
    fn coldefs_step(&mut self, table: &mut FuncTable) -> Result<bool> {
        loop {
            match table.coldef.as_mut() {
                None => {
                    let def = self.coldef_start()?;
                    let typmods = def.in_typmods;
                    table.coldef = Some(def);
                    if typmods {
                        return Ok(true);
                    }
                }
                Some(def) if def.in_typmods => match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => {
                        self.bump();
                        self.expect_expression_start()?;
                        return Ok(true);
                    }
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        self.leave();
                        def.in_typmods = false;
                    }
                    Some(t) if is_keyword(t, PgToken::Order) => return Err(self.syntax(Some(t))),
                    t => return Err(self.after_type_modifier(t, false)),
                },
                Some(_) => {
                    let Some(def) = table.coldef.take() else {
                        return Err(super::internal(self.sql.len(), "a column definition lost"));
                    };
                    let (node, height) = self.finish_coldef(*def)?;
                    let Some((defs, tallest)) = table.defs.as_mut() else {
                        return Err(super::internal(self.sql.len(), "column definitions lost"));
                    };
                    *tallest = (*tallest).max(height);
                    push_node(defs, node);
                    match self.peek() {
                        Some(t) if t.kind == TokenKind::Comma => self.bump(),
                        Some(t) if t.kind == TokenKind::RParen => {
                            self.bump();
                            return Ok(false);
                        }
                        other => return Err(self.syntax(other)),
                    }
                }
            }
        }
    }

    /// A `TableFuncElement`'s `ColId Typename` at the cursor, up to the
    /// type's modifiers: past their `(` (a nesting level), the first one
    /// next ([`Coldef::in_typmods`]), if the type has them.
    fn coldef_start(&mut self) -> Result<Box<Coldef>> {
        let name = match self.peek() {
            Some(t) if is_col_id(&t.kind) => t,
            other => return Err(self.syntax(other)),
        };
        let location = offset_i32(name.span.start)?;
        let colname = self.take_name(name)?;
        let (type_name, modifiers) = self.parse_type_name()?;
        let mut in_typmods = false;
        if let Some(open) = self
            .peek()
            .filter(|t| modifiers && t.kind == TokenKind::LParen)
        {
            self.enter(open)?;
            self.bump();
            self.expect_expression_start()?;
            in_typmods = true;
        }
        Ok(Box::new(Coldef {
            colname,
            location,
            type_name,
            height: 0,
            in_typmods,
        }))
    }

    /// The column definition `def`, its type modifiers read: its array
    /// bounds and COLLATE, then its `ColumnDef` (`colname`, `type_name`,
    /// `is_local`, `coll_clause`, `location` the name's) and its height:
    /// one higher than its tallest type modifier, 0 with none (a
    /// `TypeName`'s names, as a `RangeVar`'s, add nothing).
    fn finish_coldef(&mut self, def: Coldef) -> Result<(Box<Node>, usize)> {
        let Coldef {
            colname,
            location,
            mut type_name,
            height,
            ..
        } = def;
        type_name.array_bounds = self.parse_array_bounds()?;
        let collate = match self.peek() {
            Some(t) if is_keyword(t, PgToken::Collate) => {
                let at = offset_i32(t.span.start)?;
                self.bump();
                if !self.peek().is_some_and(|t| is_col_id(&t.kind)) {
                    return Err(self.syntax(self.peek()));
                }
                Some((self.parse_any_name()?, at))
            }
            _ => None,
        };
        Ok((coldef_node(colname, *type_name, collate, location), height))
    }

    /// The column definitions of `table` are read: a `ROWS FROM` item's
    /// (its function waits in [`FuncTable::func`]) or the whole item's.
    fn defs_done(&mut self, table: &mut FuncTable) -> Result<()> {
        let defs = table.defs.take();
        if table.func.is_some() {
            return self.function_done(table, defs);
        }
        table.alias_defs = defs;
        table.stage = FuncStage::Done;
        Ok(())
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
    /// first. A `(` after it is a syntax error: after `ONLY` (`ONLY t
    /// (a)`), and when `func` after a name that is no `func_name` (a
    /// col_name keyword alone: `FROM row(1)`; any `func_name` and `(` is
    /// a function table, [`Parser::at_function_table`]);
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
            Some(t) if t.kind == TokenKind::LParen && func => return Err(self.syntax(Some(t))),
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
        let Some(aliasname) = self.alias_name()? else {
            return Ok(None);
        };
        let colnames = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.alias_columns()?
        } else {
            Vec::new()
        };
        Ok(Some(Alias {
            aliasname,
            colnames,
        }))
    }

    /// The `[AS] ColId` of an alias at the cursor, if one is there.
    fn alias_name(&mut self) -> Result<Option<String>> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                match self.peek() {
                    Some(name) if is_col_id(&name.kind) => Ok(Some(self.take_name(name)?)),
                    other => Err(self.syntax(other)),
                }
            }
            Some(t) if is_col_id(&t.kind) => Ok(Some(self.take_name(t)?)),
            _ => Ok(None),
        }
    }

    /// An alias's `'(' name_list ')'` at the cursor (its `(`).
    fn alias_columns(&mut self) -> Result<Vec<Node>> {
        self.bump();
        let mut colnames = Vec::new();
        loop {
            match self.peek() {
                Some(t) if is_col_id(&t.kind) => colnames.push(string(self.take_name(t)?)),
                other => return Err(self.syntax(other)),
            }
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(colnames);
                }
                other => return Err(self.syntax(other)),
            }
        }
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

    /// Keep the expression `expr`, `height` high, that parser/select.rs's
    /// loop read for `from`: the ON condition of the join on top
    /// ([`FromList::on`]), which ends that join, or a TABLESAMPLE or
    /// REPEATABLE expression.
    pub(super) fn place_from_expr(
        &self,
        from: &mut FromList,
        expr: Box<Node>,
        height: usize,
    ) -> Result<()> {
        if let Some(table) = from.func.as_mut() {
            return self.place_typmod(table, expr, height);
        }
        if from.on {
            from.on = false;
            let Some(top) = from.levels.last_mut() else {
                return Err(super::internal(self.sql.len(), "ON with no level"));
            };
            let Some(mut join) = top.join.take() else {
                return Err(super::internal(self.sql.len(), "ON with no join"));
            };
            join.quals = Some((expr, height));
            top.left = Some(join_node(*join, self.max_depth)?);
            from.want = Want::After { expr: true };
            return Ok(());
        }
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

    /// Keep `expr`, `height` high, the type modifier of the column
    /// definition of `table` that parser/select.rs's loop read
    /// ([`FuncStage::Typmod`]); [`Parser::coldefs_step`] reads on.
    fn place_typmod(&self, table: &mut FuncTable, expr: Box<Node>, height: usize) -> Result<()> {
        let Some(def) = table
            .coldef
            .as_mut()
            .filter(|_| table.stage == FuncStage::Typmod)
        else {
            return Err(super::internal(
                self.sql.len(),
                "a type modifier with no column",
            ));
        };
        def.height = def.height.max(height + 1);
        def.type_name.typmods.push(*expr);
        table.stage = FuncStage::Defs;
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
        self.piece_done(from, table_piece(item, height))?;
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

/// `list_make2(func, coldefs)`, a function of a `RangeFunction`, and its
/// height: one higher than the function and the coldef `List` (one higher
/// than its tallest `ColumnDef`); NIL is a `Node` with no node.
#[inline(never)]
fn func_item(func: Box<Node>, height: usize, coldefs: Option<(Vec<Node>, usize)>) -> (Node, usize) {
    let (coldefs, coldefs_height) = match coldefs {
        Some((items, tallest)) => (
            Node {
                node: Some(node::Node::List(List { items })),
            },
            tallest + 1,
        ),
        None => (Node { node: None }, 0),
    };
    let item = Node {
        node: Some(node::Node::List(List {
            items: vec![*func, coldefs],
        })),
    };
    (item, height.max(coldefs_height) + 1)
}

/// The `RangeFunction` of `table` (gram.y's `func_table` and `table_ref`
/// actions), a leaf piece: one higher than its tallest function `List` or
/// `ColumnDef`, RecursionLimit at its first token past `max_depth`.
#[inline(never)]
fn range_function(table: FuncTable, max_depth: usize) -> Result<Piece> {
    let (coldeflist, coldefs_height) = table.alias_defs.unwrap_or_default();
    let height = table.tallest.max(coldefs_height) + 1;
    if height > max_depth {
        return Err(Error::RecursionLimit {
            limit: max_depth,
            offset: table.at,
        });
    }
    let node = Box::new(Node {
        node: Some(node::Node::RangeFunction(RangeFunction {
            lateral: table.lateral,
            ordinality: table.ordinality,
            is_rowsfrom: table.rowsfrom,
            functions: table.functions,
            alias: table.alias,
            coldeflist,
        })),
    });
    Ok(table_piece(node, height))
}

/// gram.y's `TableFuncElement` action: a `ColumnDef` with `is_local`, its
/// COLLATE an `any_name` `CollateClause` (no `arg`) at the keyword.
#[inline(never)]
fn coldef_node(
    colname: String,
    type_name: TypeName,
    collate: Option<(Vec<String>, i32)>,
    location: i32,
) -> Box<Node> {
    let coll_clause = collate.map(|(names, at)| {
        Box::new(CollateClause {
            arg: None,
            collname: names.into_iter().map(string).collect(),
            location: at,
        })
    });
    Box::new(Node {
        node: Some(node::Node::ColumnDef(Box::new(ColumnDef {
            colname,
            type_name: Some(type_name),
            is_local: true,
            coll_clause,
            location,
            ..ColumnDef::default()
        }))),
    })
}

/// Push the node in `node` (off the recursion: a `Node` is 584 bytes).
#[inline(never)]
fn push_node(nodes: &mut Vec<Node>, node: Box<Node>) {
    nodes.push(*node);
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

fn level(kind: Kind, at: usize, left: Option<Piece>) -> Level {
    Level {
        kind,
        at,
        left,
        join: None,
    }
}

/// A `table_ref` that is no `joined_table`.
fn table_piece(node: Box<Node>, height: usize) -> Piece {
    Piece {
        node,
        height,
        joined: false,
    }
}

/// The `join_type` a keyword names, if it names one.
fn join_type_of(token: &Token) -> Option<JoinType> {
    match token.kind {
        TokenKind::Keyword { token: id, .. } => match id {
            PgToken::Full => Some(JoinType::JoinFull),
            PgToken::Left => Some(JoinType::JoinLeft),
            PgToken::Right => Some(JoinType::JoinRight),
            PgToken::InnerP => Some(JoinType::JoinInner),
            _ => None,
        },
        _ => None,
    }
}

/// The `JoinExpr` of `join` (gram.y's `joined_table` actions: `rtindex`
/// 0, no alias), a `joined_table`: one higher than its tallest side or
/// condition, RecursionLimit at its first keyword past `max_depth`.
#[inline(never)]
fn join_node(join: Join, max_depth: usize) -> Result<Piece> {
    let Join {
        jointype,
        natural,
        at,
        larg,
        rarg,
        using,
        using_alias,
        quals,
        ..
    } = join;
    let Some(rarg) = rarg else {
        return Err(super::internal(at, "a join with no right side"));
    };
    let quals_height = quals.as_ref().map_or(0, |(_, h)| *h);
    let height = larg.height.max(rarg.height).max(quals_height) + 1;
    if height > max_depth {
        return Err(Error::RecursionLimit {
            limit: max_depth,
            offset: at,
        });
    }
    let node = Box::new(Node {
        node: Some(node::Node::JoinExpr(Box::new(JoinExpr {
            jointype: jointype as i32,
            is_natural: natural,
            larg: Some(larg.node),
            rarg: Some(rarg.node),
            using_clause: using,
            join_using_alias: using_alias,
            quals: quals.map(|(q, _)| q),
            alias: None,
            rtindex: 0,
        }))),
    });
    Ok(Piece {
        node,
        height,
        joined: true,
    })
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{node, Node};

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

    #[test]
    fn unbuilt_from_items_are_unsupported() {
        for (sql, token) in [("SELECT * FROM t.*", "*"), ("SELECT * FROM t[1]", "[")] {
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

    /// The `RangeFunction` at the top of the first FROM item of `sql`.
    fn range_function(sql: &str) -> crate::protobuf::RangeFunction {
        match select(sql).from_clause.first().and_then(|n| n.node.clone()) {
            Some(node::Node::RangeFunction(f)) => f,
            other => panic!("{sql}: no RangeFunction: {other:?}"),
        }
    }

    /// The compact text of one `functions` entry: the function's node kind
    /// and location, then its column definitions' names (`-` for NIL).
    fn function_entry(entry: &Node) -> String {
        let Some(node::Node::List(list)) = &entry.node else {
            panic!("a function entry is a List: {entry:?}");
        };
        let [func, coldefs] = list.items.as_slice() else {
            panic!("a function entry is two items: {list:?}");
        };
        let func = match &func.node {
            Some(node::Node::FuncCall(f)) => format!("call@{}", f.location),
            Some(node::Node::SqlvalueFunction(f)) => format!("value@{}", f.location),
            Some(node::Node::TypeCast(c)) => format!("cast@{}", c.location),
            other => format!("{other:?}"),
        };
        let coldefs = match &coldefs.node {
            None => "-".to_owned(),
            Some(node::Node::List(defs)) => names_of(&defs.items),
            other => format!("{other:?}"),
        };
        format!("{func} {coldefs}")
    }

    fn names_of(defs: &[Node]) -> String {
        let names: Vec<String> = defs
            .iter()
            .map(|d| match &d.node {
                Some(node::Node::ColumnDef(c)) => c.colname.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        format!("({})", names.join(", "))
    }

    /// Each function table form reaches the tree as dump-ast prints it:
    /// `ordinality`, `is_rowsfrom`, `lateral`, each function with its own
    /// column definitions, the alias and the whole item's column
    /// definitions (the trees themselves are corpus/sql/m3a's,
    /// function_tables.sql, compared exactly).
    #[test]
    fn function_tables_reach_the_tree() {
        let f = range_function("SELECT * FROM unnest(a, b) WITH ORDINALITY AS x (c, d, n)");
        assert!(f.ordinality && !f.is_rowsfrom && !f.lateral);
        assert_eq!(
            f.functions.iter().map(function_entry).collect::<Vec<_>>(),
            ["call@14 -"]
        );
        let alias = f.alias.expect("alias");
        assert_eq!((alias.aliasname.as_str(), alias.colnames.len()), ("x", 3));
        assert!(f.coldeflist.is_empty());

        let f = range_function(
            "SELECT * FROM ROWS FROM (unnest(a), f(b) AS (x int, y text)) WITH ORDINALITY",
        );
        assert!(f.ordinality && f.is_rowsfrom);
        assert_eq!(
            f.functions.iter().map(function_entry).collect::<Vec<_>>(),
            ["call@25 -", "call@36 (x, y)"]
        );
        assert!(f.alias.is_none() && f.coldeflist.is_empty());

        let f = range_function("SELECT * FROM ROWS FROM (f()) x (a int)");
        assert!(!f.ordinality && f.is_rowsfrom);
        assert_eq!(
            f.functions.iter().map(function_entry).collect::<Vec<_>>(),
            ["call@25 -"]
        );
        assert_eq!(names_of(&f.coldeflist), "(a)");
        assert_eq!(f.alias.map(|a| a.aliasname).as_deref(), Some("x"));

        let f = range_function("SELECT * FROM LATERAL f() AS (a int COLLATE \"C\")");
        assert!(f.lateral && !f.ordinality && f.alias.is_none());
        assert_eq!(names_of(&f.coldeflist), "(a)");

        let f = range_function("SELECT * FROM current_date WITH ORDINALITY over (w)");
        assert!(f.ordinality);
        assert_eq!(
            f.functions.iter().map(function_entry).collect::<Vec<_>>(),
            ["value@14 -"]
        );
        assert_eq!(f.alias.map(|a| a.aliasname).as_deref(), Some("over"));

        let f = range_function("SELECT * FROM ROWS FROM (cast(1 AS int), f() AS (a int))");
        assert_eq!(
            f.functions.iter().map(function_entry).collect::<Vec<_>>(),
            ["cast@25 -", "call@41 (a)"]
        );
    }

    /// FROM function table input the oracle rejects is a syntax error at
    /// the token it names (`None`: the end of input), each confirmed with
    /// `dump-ast`.
    #[test]
    fn invalid_function_tables_are_syntax_errors() {
        for (sql, token) in [
            ("SELECT * FROM f() + 1", Some("+")),
            ("SELECT * FROM f(1) 'x'", Some("'x'")),
            ("SELECT * FROM f(1) $1", Some("$1")),
            ("SELECT * FROM f(a => 1) 'x'", Some("'x'")),
            ("SELECT * FROM f(1) 'x' x", Some("'x'")),
            ("SELECT * FROM f()::int", Some("::")),
            ("SELECT * FROM f().a", Some(".")),
            ("SELECT * FROM f()[1]", Some("[")),
            ("SELECT * FROM f()(1)", Some("(1)")),
            (
                "SELECT * FROM f(a) WITHIN GROUP (ORDER BY a)",
                Some("(ORDER"),
            ),
            ("SELECT * FROM f() within group", None),
            ("SELECT * FROM f(a) FILTER (WHERE a)", Some("WHERE")),
            ("SELECT * FROM f(a) OVER w", Some("w")),
            ("SELECT * FROM f() WITH x", Some("WITH")),
            ("SELECT * FROM f() WITH", Some("WITH")),
            ("SELECT * FROM f() WITH TIME ZONE", Some("TIME")),
            (
                "SELECT * FROM f() WITH ORDINALITY WITH ORDINALITY",
                Some("WITH"),
            ),
            ("SELECT * FROM f() x WITH ORDINALITY", Some("WITH")),
            ("SELECT * FROM f() WITH ORDINALITY AS", None),
            ("SELECT * FROM WITH ORDINALITY", Some("WITH")),
            ("SELECT * FROM f() (a int)", Some("(a")),
            ("SELECT * FROM f() x (a, b int)", Some("int")),
            ("SELECT * FROM f() x (a int, b)", Some(")")),
            ("SELECT * FROM f() AS x ()", Some(")")),
            ("SELECT * FROM f() AS ()", Some(")")),
            ("SELECT * FROM f() x ()", Some(")")),
            ("SELECT * FROM f() AS x (a int, b)", Some(")")),
            (
                "SELECT * FROM f() TABLESAMPLE system (1)",
                Some("TABLESAMPLE"),
            ),
            (
                "SELECT * FROM f() x TABLESAMPLE system (1)",
                Some("TABLESAMPLE"),
            ),
            ("SELECT * FROM f() AS (a int COLLATE)", Some(")")),
            ("SELECT * FROM f() AS (a numeric())", Some("))")),
            ("SELECT * FROM f() AS (a numeric(1 2))", Some("2")),
            ("SELECT * FROM f() AS (a numeric(1,))", Some("))")),
            ("SELECT * FROM f() AS (a int,)", Some(")")),
            ("SELECT * FROM f() AS (a int b)", Some("b")),
            ("SELECT * FROM f() AS (int)", Some(")")),
            ("SELECT * FROM f() AS (a 1)", Some("1")),
            ("SELECT * FROM f() AS (a int NOT NULL)", Some("NOT")),
            ("SELECT * FROM f() AS (a int DEFAULT 1)", Some("DEFAULT")),
            ("SELECT * FROM f() AS (a int) (b)", Some("(b")),
            ("SELECT * FROM f() AS x (a int) y", Some("y")),
            ("SELECT * FROM f() AS (select int)", Some("select")),
            ("SELECT * FROM f() AS (a select)", Some("select")),
            ("SELECT * FROM f() AS (a int[)", Some(")")),
            ("SELECT * FROM f() AS (a %TYPE)", Some("%")),
            ("SELECT * FROM f() AS (a t%TYPE)", Some("%")),
            ("SELECT * FROM f(", None),
            ("SELECT * FROM f(1", None),
            ("SELECT * FROM (f())", Some(")")),
            ("SELECT * FROM (f() x)", Some(")")),
            ("SELECT * FROM ROWS FROM ()", Some(")")),
            ("SELECT * FROM ROWS FROM", None),
            ("SELECT * FROM rows from", None),
            ("SELECT * FROM ROWS FROM f()", Some("f()")),
            ("SELECT * FROM ROWS FROM (f() AS x)", Some("x")),
            ("SELECT * FROM ROWS FROM (f() x)", Some("x")),
            ("SELECT * FROM ROWS FROM (f() AS ())", Some("))")),
            ("SELECT * FROM ROWS FROM (f() AS (a))", Some("))")),
            ("SELECT * FROM ROWS FROM (f() AS a (b int))", Some("a (")),
            ("SELECT * FROM ROWS FROM (f(),)", Some(")")),
            (
                "SELECT * FROM ROWS FROM (f() WITH ORDINALITY)",
                Some("WITH"),
            ),
            ("SELECT * FROM ROWS FROM (f() over)", Some("over")),
            ("SELECT * FROM ROWS FROM (f()::int)", Some("::")),
            ("SELECT * FROM ROWS FROM (f() 'x')", Some("'x'")),
            ("SELECT * FROM ROWS FROM (f()", None),
            ("SELECT * FROM ROWS FROM (f() g())", Some("g()")),
            ("SELECT * FROM ROWS FROM (t)", Some(")")),
            ("SELECT * FROM ROWS FROM (1)", Some("1")),
            ("SELECT * FROM ROWS FROM (s.t)", Some(")")),
            ("SELECT * FROM ROWS FROM (left)", Some(")")),
            ("SELECT * FROM ROWS FROM (row(1))", Some("(1")),
            ("SELECT * FROM ROWS FROM ((f()))", Some("(f()))")),
            (
                "SELECT * FROM ROWS FROM (xmltable('/r' PASSING a COLUMNS c int))",
                Some("('/r'"),
            ),
            ("SELECT * FROM ROWS FROM (rows from (f()))", Some("from (f")),
            ("SELECT * FROM coalesce(1).a", Some(".")),
            ("SELECT * FROM coalesce(1)[1]", Some("[")),
            ("SELECT * FROM current_date(1)", Some("(1")),
            ("SELECT * FROM current_time (x)", Some("x")),
            ("SELECT * FROM current_date::text", Some("::")),
            ("SELECT * FROM cast(1 AS int)::text", Some("::")),
            (
                "SELECT * FROM json_arrayagg(v) FILTER (WHERE a)",
                Some("WHERE"),
            ),
            ("SELECT * FROM json_arrayagg(v) OVER w", Some("w")),
            ("SELECT * FROM LATERAL row(1)", Some("(1")),
            ("SELECT * FROM LATERAL s.t", None),
            ("SELECT * FROM row(1)", Some("(1")),
            ("SELECT * FROM grouping(a)", Some("(a")),
            ("SELECT * FROM int(1)", Some("(1")),
            ("SELECT * FROM exists(select 1)", Some("(select")),
            ("SELECT * FROM case when a then 1 end", Some("case")),
            ("SELECT * FROM array[1]", Some("array")),
        ] {
            let offset = at(sql, token);
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// What may follow a FROM function table's `)` (the oracle): WITHIN,
    /// FILTER and OVER are aliases, as `ORDINALITY` is; a JSON aggregate
    /// takes no FILTER or OVER there either. Every form parses.
    #[test]
    fn function_table_followers_are_aliases() {
        for sql in [
            "SELECT * FROM f() within",
            "SELECT * FROM f() filter (x)",
            "SELECT * FROM f() filter (x int)",
            "SELECT * FROM f() over (w)",
            "SELECT * FROM f() ordinality",
            "SELECT * FROM f() WITH ORDINALITY ordinality",
            "SELECT * FROM f(a ORDER BY b) within",
            "SELECT * FROM coalesce(1) over (x)",
            "SELECT * FROM json_arrayagg(v) filter (x)",
            "SELECT * FROM json_objectagg(k: v) over (x, y)",
            "SELECT * FROM xmlelement(name a) within",
            "SELECT * FROM operator(k) x",
            "SELECT * FROM f((SELECT * FROM g() over) + 1) filter",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// The `JoinExpr` at the top of the first FROM item of `sql`.
    fn join(sql: &str) -> crate::protobuf::JoinExpr {
        match select(sql).from_clause.first().and_then(|n| n.node.clone()) {
            Some(crate::protobuf::node::Node::JoinExpr(j)) => *j,
            other => panic!("{sql}: no JoinExpr: {other:?}"),
        }
    }

    /// The relation name of a join side, or `"join"` for a `JoinExpr`.
    fn side(node: Option<&crate::protobuf::Node>) -> String {
        use crate::protobuf::node::Node as N;
        match node.and_then(|n| n.node.as_ref()) {
            Some(N::RangeVar(r)) => r.relname.clone(),
            Some(N::JoinExpr(_)) => "join".to_owned(),
            Some(N::RangeSubselect(_)) => "subquery".to_owned(),
            other => panic!("side {other:?}"),
        }
    }

    /// Each `join_type` is its `JoinType` (gram.y's `join_type` actions;
    /// `OUTER` is noise; CROSS and bare JOIN are INNER), NATURAL sets
    /// `is_natural`, ON fills `quals`, USING `using_clause` and
    /// `join_using_alias`, and an alias after a parenthesized join is the
    /// `JoinExpr`'s. The oracle's whole trees are in
    /// corpus/sql/m3a/joins.sql; this pins the fields a mutant would drop.
    #[test]
    fn join_types_and_quals_reach_the_tree() {
        use crate::protobuf::JoinType as J;
        for (sql, kind, natural) in [
            ("SELECT * FROM a JOIN b ON true", J::JoinInner, false),
            ("SELECT * FROM a INNER JOIN b ON true", J::JoinInner, false),
            ("SELECT * FROM a CROSS JOIN b", J::JoinInner, false),
            ("SELECT * FROM a LEFT JOIN b ON true", J::JoinLeft, false),
            (
                "SELECT * FROM a LEFT OUTER JOIN b ON true",
                J::JoinLeft,
                false,
            ),
            ("SELECT * FROM a RIGHT JOIN b ON true", J::JoinRight, false),
            (
                "SELECT * FROM a RIGHT OUTER JOIN b ON true",
                J::JoinRight,
                false,
            ),
            ("SELECT * FROM a FULL JOIN b ON true", J::JoinFull, false),
            (
                "SELECT * FROM a FULL OUTER JOIN b ON true",
                J::JoinFull,
                false,
            ),
            ("SELECT * FROM a NATURAL JOIN b", J::JoinInner, true),
            ("SELECT * FROM a NATURAL INNER JOIN b", J::JoinInner, true),
            ("SELECT * FROM a NATURAL LEFT JOIN b", J::JoinLeft, true),
            (
                "SELECT * FROM a NATURAL RIGHT OUTER JOIN b",
                J::JoinRight,
                true,
            ),
            ("SELECT * FROM a NATURAL FULL JOIN b", J::JoinFull, true),
        ] {
            let j = join(sql);
            assert_eq!(j.jointype(), kind, "{sql}");
            assert_eq!(j.is_natural, natural, "{sql}");
            assert_eq!(
                (side(j.larg.as_deref()), side(j.rarg.as_deref())),
                ("a".to_owned(), "b".to_owned()),
                "{sql}"
            );
            assert_eq!(j.quals.is_some(), sql.ends_with("ON true"), "{sql}");
            assert!(j.alias.is_none() && j.join_using_alias.is_none(), "{sql}");
            assert_eq!(j.rtindex, 0);
        }
        let j = join("SELECT * FROM a JOIN b USING (c, d) AS e");
        let names: Vec<_> = j
            .using_clause
            .iter()
            .filter_map(|n| match &n.node {
                Some(crate::protobuf::node::Node::String(s)) => Some(s.sval.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["c", "d"]);
        let alias = j.join_using_alias.as_ref().expect("USING alias");
        assert_eq!((alias.aliasname.as_str(), alias.colnames.len()), ("e", 0));
        assert!(j.quals.is_none() && j.alias.is_none());
        let j = join("SELECT * FROM a LEFT JOIN b USING (c)");
        assert!(j.join_using_alias.is_none() && j.using_clause.len() == 1);
        let j = join("SELECT * FROM (a JOIN b ON true) AS x (y)");
        let alias = j.alias.as_ref().expect("join alias");
        assert_eq!((alias.aliasname.as_str(), alias.colnames.len()), ("x", 1));
        let j = join("SELECT * FROM ((a JOIN b ON true)) x");
        assert_eq!(j.alias.as_ref().map(|a| a.aliasname.as_str()), Some("x"));
    }

    /// Joins are left-associative (gram.y's `%left JOIN CROSS ...`), but a
    /// qualified join's right side that a join keyword follows takes that
    /// join first (no `join_qual` lets it reduce): `a JOIN b JOIN c ON x
    /// ON y` is `a JOIN (b JOIN c ON x) ON y`. A join binds tighter than
    /// the comma, and a `(` around a SELECT is the SELECT's own only when
    /// a `)` follows its `)` (each confirmed with `dump-ast`).
    #[test]
    fn joins_nest_as_gram_y_reduces() {
        for (sql, l, r) in [
            ("SELECT * FROM a JOIN b ON x JOIN c ON y", "join", "c"),
            ("SELECT * FROM a CROSS JOIN b JOIN c ON x", "join", "c"),
            ("SELECT * FROM a NATURAL JOIN b CROSS JOIN c", "join", "c"),
            ("SELECT * FROM a JOIN b JOIN c ON x ON y", "a", "join"),
            ("SELECT * FROM a JOIN b CROSS JOIN c ON x", "a", "join"),
            (
                "SELECT * FROM a LEFT JOIN b NATURAL JOIN c USING (d)",
                "a",
                "join",
            ),
            ("SELECT * FROM a JOIN (b JOIN c ON x) ON y", "a", "join"),
            ("SELECT * FROM (a JOIN b ON x) JOIN c ON y", "join", "c"),
            ("SELECT * FROM ((SELECT 1) s JOIN c ON y)", "subquery", "c"),
            ("SELECT * FROM (((SELECT 1)) JOIN c ON y)", "subquery", "c"),
        ] {
            let j = join(sql);
            assert_eq!(
                (
                    side(j.larg.as_deref()).as_str(),
                    side(j.rarg.as_deref()).as_str()
                ),
                (l, r),
                "{sql}"
            );
        }
        let s = select("SELECT * FROM a, b JOIN c ON true, d");
        assert_eq!(s.from_clause.len(), 3);
        let s = select("SELECT * FROM ((SELECT 1)) s, (((SELECT 2)))");
        assert_eq!(s.from_clause.len(), 2);
    }

    /// Joins the oracle rejects are syntax errors at the token it names
    /// (`None`: the end of input), each confirmed with `dump-ast`: the
    /// grammar's, as no `joined_table` action raises an error.
    #[test]
    fn invalid_joins_are_syntax_errors() {
        for (sql, token) in [
            ("SELECT * FROM a NATURAL JOIN b ON x", Some("ON")),
            ("SELECT * FROM a NATURAL JOIN b USING (x)", Some("USING")),
            ("SELECT * FROM a CROSS JOIN b USING (c)", Some("USING")),
            ("SELECT * FROM a CROSS JOIN b ON true", Some("ON")),
            ("SELECT * FROM a JOIN b", None),
            ("SELECT * FROM a JOIN b WHERE x", Some("WHERE")),
            ("SELECT * FROM a JOIN b, c", Some(",")),
            ("SELECT * FROM a JOIN b x y ON true", Some("y")),
            ("SELECT * FROM a JOIN", None),
            ("SELECT * FROM a JOIN;", Some(";")),
            ("SELECT * FROM a JOIN b ON", None),
            ("SELECT * FROM a JOIN b ON where", Some("where")),
            ("SELECT * FROM a JOIN b USING ()", Some(")")),
            ("SELECT * FROM a JOIN b USING (c,)", Some(")")),
            ("SELECT * FROM a JOIN b USING c", Some("c")),
            ("SELECT * FROM a JOIN b USING (c.d)", Some(".")),
            ("SELECT * FROM a JOIN b ON x AS y", Some("AS")),
            ("SELECT * FROM a JOIN b USING (c) y", Some("y")),
            ("SELECT * FROM a JOIN b USING (c) AS y (z)", Some("(")),
            ("SELECT * FROM a JOIN b USING (c) AS left", Some("left")),
            ("SELECT * FROM a JOIN b USING (c) AS", None),
            ("SELECT * FROM a NATURAL CROSS JOIN b", Some("CROSS")),
            ("SELECT * FROM a INNER OUTER JOIN b ON true", Some("OUTER")),
            ("SELECT * FROM a OUTER JOIN b ON true", Some("OUTER")),
            ("SELECT * FROM a LEFT b ON true", Some("b")),
            ("SELECT * FROM a full", None),
            ("SELECT * FROM a full x", Some("x")),
            ("SELECT * FROM a cross", None),
            ("SELECT * FROM a natural left outer", None),
            ("SELECT * FROM a JOIN b JOIN c ON x", None),
            ("SELECT * FROM a JOIN b ON x ON y", Some("ON y")),
            ("SELECT * FROM a JOIN b ON x and", None),
            (
                "SELECT * FROM a JOIN b ON x and JOIN c ON true",
                Some("c ON"),
            ),
            ("SELECT * FROM (a JOIN b ON x and)", Some(")")),
            ("SELECT (SELECT * FROM a JOIN b ON x and)", Some(")")),
            ("SELECT (SELECT * FROM a JOIN b JOIN c ON x and)", Some(")")),
            ("SELECT * FROM a JOIN b ON x)", Some(")")),
            ("SELECT * FROM (a JOIN b ON x WHERE y)", Some("WHERE")),
            ("SELECT * FROM (a JOIN b ON x", None),
            ("SELECT * FROM (a, b)", Some(",")),
            ("SELECT * FROM (a JOIN b ON true, c)", Some(",")),
            ("SELECT * FROM ((a JOIN b ON true) x)", Some(")")),
            ("SELECT * FROM ((SELECT 1) s)", Some(")")),
            ("SELECT * FROM (LATERAL (SELECT 1) s)", Some(")")),
            ("SELECT * FROM (a JOIN (SELECT 1))", Some(")")),
            ("SELECT * FROM ((SELECT 1) WINDOW w AS ())", Some("WINDOW")),
            (
                "SELECT * FROM (t JOIN u ON true WINDOW w AS ())",
                Some("WINDOW"),
            ),
            (
                "SELECT * FROM (a JOIN b ON true) TABLESAMPLE system (1)",
                Some("TABLESAMPLE"),
            ),
            ("SELECT * FROM (values)", Some(")")),
            ("SELECT * FROM ((values))", Some("))")),
            ("SELECT * FROM LATERAL (a JOIN b ON true)", Some("a")),
            ("SELECT * FROM a JOIN b ON x and, c", Some(", c")),
            (
                "SELECT json_array(SELECT 1 FROM a JOIN b ON x and RETURNING text)",
                Some("RETURNING"),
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
    /// - `join_parens`: `SELECT * FROM ((t JOIN u ON true) JOIN u ON
    ///   true)`, a parenthesized join a level (M3a-3);
    /// - `join_chain`: `SELECT * FROM t JOIN u ON true JOIN u ON true`, a
    ///   left-deep join a level, read with no recursion and no nesting
    ///   level: only the height bounds it;
    /// - `join_right`: `SELECT * FROM t JOIN t JOIN t ON true ON true`, a
    ///   right-nested join a level (a [`Kind::Right`] level each);
    /// - `join_subquery`: `SELECT * FROM t JOIN (SELECT * FROM t JOIN (...)
    ///   s ON true) s ON true`, a FROM subquery on a join's right a level.
    /// - `func`: `SELECT * FROM f((SELECT * FROM f((...))))`, a function
    ///   table and a scalar subquery in its argument a level (M3a-4);
    /// - `rows_from`: `SELECT * FROM ROWS FROM (f((SELECT * FROM ROWS FROM
    ///   (f((...))))))`, the same in `ROWS FROM`'s `(`;
    /// - `lateral_func`: `SELECT * FROM t, LATERAL f((SELECT * FROM t,
    ///   LATERAL f((...)) x)) x`;
    /// - `coldef_typmod`: `SELECT * FROM f() AS (a t((SELECT * FROM f() AS
    ///   (a t((...))))))`, a subquery in a column definition's type
    ///   modifier a level.
    const SHAPES: [&str; 14] = [
        "subquery",
        "lateral",
        "double",
        "scalar_from",
        "tablesample",
        "from_where",
        "join_parens",
        "join_chain",
        "join_right",
        "join_subquery",
        "func",
        "rows_from",
        "lateral_func",
        "coldef_typmod",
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
            "join_parens" => format!(
                "SELECT * FROM {}t{}",
                "(".repeat(levels),
                " JOIN u ON true)".repeat(levels)
            ),
            "join_chain" => format!("SELECT * FROM t{}", " JOIN u ON true".repeat(levels)),
            "join_right" => format!(
                "SELECT * FROM {}t{}",
                "t JOIN ".repeat(levels),
                " ON true".repeat(levels)
            ),
            "join_subquery" => nest("SELECT * FROM t JOIN (", "SELECT 1", ") s ON true"),
            "func" => nest("SELECT * FROM f((", "SELECT 1", "))"),
            "rows_from" => nest("SELECT * FROM ROWS FROM (f((", "SELECT 1", ")))"),
            "lateral_func" => nest("SELECT * FROM t, LATERAL f((", "SELECT 1", ")) x"),
            "coldef_typmod" => nest("SELECT * FROM f() AS (a t((", "SELECT 1", ")))"),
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
    ///
    /// A join is one node higher than its sides, and each `(` of a
    /// parenthesized join and each right-nested join opens a nesting
    /// level: `join_parens`, `join_chain` and `join_right` reach 256
    /// joins. A `join_subquery` level is three nodes (the `JoinExpr`, the
    /// `RangeSubselect`, its `SelectStmt`), the outermost `JoinExpr` `3n +
    /// 1` high: 85 levels.
    ///
    /// A `func`, `rows_from` or `lateral_func` level is five nodes (the
    /// `RangeFunction`, the function's `List`, the `FuncCall`, the SubLink
    /// in its argument, its `SelectStmt`), the outermost `RangeFunction`
    /// `5n + 1` high: 51 levels. A `coldef_typmod` level is four (the
    /// `RangeFunction`, its `ColumnDef`, the SubLink in the type modifier,
    /// its `SelectStmt`), `4n + 1` high: 63 levels.
    fn deepest(shape: &str) -> usize {
        match shape {
            "func" | "rows_from" | "lateral_func" => 51,
            "coldef_typmod" => 63,
            "scalar_from" => 51,
            "tablesample" => 85,
            "from_where" => 63,
            "join_parens" | "join_chain" | "join_right" => 256,
            "join_subquery" => 85,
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
