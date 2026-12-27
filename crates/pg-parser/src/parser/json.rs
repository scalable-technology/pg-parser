//! SQL/JSON: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) `JSON_OBJECT` (lines 15934 to
//! 15954; `json_name_and_value_list`, `json_name_and_value`,
//! `json_object_constructor_null_clause_opt`,
//! `json_key_uniqueness_constraint_opt`, lines 16992, 16999, 17013 and
//! 16984), `JSON_ARRAY` (lines 15965 to 15995;
//! `json_array_constructor_null_clause_opt`, `json_value_expr_list`, lines
//! 17019 and 17025), `JSON (...)` (line 16007), `JSON_SCALAR` (line 16017),
//! `JSON_SERIALIZE` (line 16026), `JSON_QUERY`, `JSON_EXISTS` and
//! `JSON_VALUE` (lines 16043, 16065 and 16081; `json_passing_clause_opt`,
//! `json_wrapper_behavior`, `json_behavior_clause_opt`,
//! `json_quotes_clause_opt`, lines 16825, 16847, 16878 and 16940); the
//! aggregates `JSON_OBJECTAGG` and `JSON_ARRAYAGG` (`json_aggregate_func`,
//! line 17030; `json_array_aggregate_order_by_clause_opt`, line 17068);
//! their shared `json_value_expr`, `json_format_clause` and
//! `json_returning_clause_opt` (lines 16896, 16905 and 16948); and a_expr's
//! `IS [NOT] JSON` predicate (line 15221; `json_predicate_type_constraint`,
//! line 16971).
//!
//! Lane: M2e-10 (the constructors and aggregates, built here), M2e-11
//! (`JSON_QUERY`, `JSON_EXISTS`, `JSON_VALUE`, built here) and M2e-12
//! (`IS JSON`: its keywords and node here, its precedence in
//! parser/operators.rs's `test_step`). parser/expr.rs
//! routes each keyword here only before `(` ([`Parser::parse_c_expr`]):
//! alone each is a column (`SELECT json_object`, `json_object.a`).
//!
//! **Built (M2e-10)**, each tree as `dump-ast` prints it (pg_query 6.1.1):
//!
//! - `JSON_OBJECT(func_arg_list)`, the legacy call: `FuncCall`
//!   `pg_catalog.json_object` (`COERCE_EXPLICIT_CALL`), positional and
//!   named (`a => 1`) arguments; nothing else a call takes (`VARIADIC`,
//!   `DISTINCT`, `ORDER BY` are syntax errors);
//! - `JSON_OBJECT(k : v | k VALUE v, ... [NULL | ABSENT ON NULL]
//!   [WITH | WITHOUT UNIQUE [KEYS]] [RETURNING ...])` and
//!   `JSON_OBJECT([RETURNING ...])`: `JsonObjectConstructor`, its exprs
//!   `JsonKeyValue`s; `absent_on_null` false unless `ABSENT ON NULL`;
//! - `JSON_ARRAY(v, ... [NULL | ABSENT ON NULL] [RETURNING ...])` and
//!   `JSON_ARRAY([RETURNING ...])`: `JsonArrayConstructor`, its exprs
//!   `JsonValueExpr`s; `absent_on_null` true unless `NULL ON NULL`;
//! - `JSON_ARRAY(select_no_parens [FORMAT JSON] [RETURNING ...])`:
//!   `JsonArrayQueryConstructor`, `absent_on_null` true, over the seed
//!   `simple_select` (`SELECT`, and since M3a-4 `VALUES (` and `TABLE`,
//!   read by [`Parser::read_simple_select`] with [`Parser::json_query`]
//!   set, so `FORMAT JSON` and `RETURNING` end it as its `)` does). `WITH`
//!   there, a clause M3c builds after it, and a `select_with_parens` first
//!   element that a set operation or a clause follows (`json_array((select
//!   1) union select 2)`), are M3: Unsupported, never Ok;
//! - `JSON(v [WITH | WITHOUT UNIQUE [KEYS]])`: `JsonParseExpr`;
//!   `JSON_SCALAR(a_expr)`: `JsonScalarExpr`; `JSON_SERIALIZE(v
//!   [RETURNING ...])`: `JsonSerializeExpr`;
//! - `JSON_OBJECTAGG(k : v ...)` and `JSON_ARRAYAGG(v [ORDER BY
//!   sortby_list] ...)`: `JsonObjectAgg` and `JsonArrayAgg` over a
//!   `JsonAggConstructor` (location, output, `agg_order`), then
//!   `FILTER (WHERE a_expr)` (`agg_filter`, parser/func.rs's reader).
//!   `OVER` is M3: Unsupported once the token after it can start a window
//!   ([`Parser::over_error`]), never Ok.
//!
//! **Built (M2e-11):** `JSON_QUERY`, `JSON_EXISTS` and `JSON_VALUE`
//! `(json_value_expr, a_expr [PASSING v AS ColLabel, ...] ...)`: a
//! `JsonFuncExpr` (op `JSON_QUERY_OP`, `JSON_EXISTS_OP`, `JSON_VALUE_OP`),
//! its context item a `JsonValueExpr`, its path the `a_expr`, each
//! PASSING argument a `JsonArgument` (`AS` and a `ColLabel` required: any
//! keyword, no string, no `_LA` token). Then, each once and in this order
//! ([`Parser::json_func_clauses`]): RETURNING (JSON_QUERY and JSON_VALUE);
//! `WITHOUT [ARRAY] WRAPPER` or `WITH [CONDITIONAL | UNCONDITIONAL]
//! [ARRAY] WRAPPER` and `KEEP | OMIT QUOTES [ON SCALAR STRING]`
//! (JSON_QUERY); `json_behavior ON EMPTY` (not JSON_EXISTS) and
//! `json_behavior ON ERROR`, a `JsonBehavior` at its first token
//! (`DEFAULT a_expr`, `ERROR`, `NULL`, `TRUE`, `FALSE`, `UNKNOWN`, `EMPTY
//! [ARRAY | OBJECT]`; `EMPTY` alone is `EMPTY ARRAY`). gram.y's actions
//! raise no error for these: the raw parse accepts `WITH WRAPPER OMIT
//! QUOTES`, `EMPTY ON ERROR` in JSON_VALUE, `DEFAULT 1 ON ERROR` in
//! JSON_EXISTS and `DEFAULT DEFAULT` (parse analysis rejects some). The
//! wrapper and the quotes are `UNSPEC` unless given, `column_name` is
//! empty. A clause the function does not take, one out of order or a
//! second time, a second `ON EMPTY` or one after `ON ERROR` is the
//! oracle's syntax error at its first token that cannot be there.
//!
//! Each `v` is a `json_value_expr`: an `a_expr` then `FORMAT JSON
//! [ENCODING name]` (a `JsonFormat` at the `FORMAT`, `JS_FORMAT_JSON`) or
//! nothing (`JS_FORMAT_DEFAULT`, `JS_ENC_DEFAULT`, location -1). `RETURNING
//! Typename [FORMAT JSON ...]` is a `JsonOutput` (typid 0, typmod 0, the
//! format as above). An `ENCODING` other than `utf8`, `utf16` or `utf32`
//! (any case) is the action's error "unrecognized JSON encoding: <name>",
//! with no `parser_errposition`, so at byte 0, raised before the token
//! after the name is read. A `k VALUE v` key is a `c_expr`
//! ([`Parser::key_is_c_expr`]); the oracle rejects `a::int VALUE 1`,
//! `-a VALUE 1`, `-1 VALUE 1`, `(a)+b VALUE 1` and `DEFAULT VALUE 1` at
//! `VALUE`, and takes `(a+b) VALUE 1` and `nullif(a, b) VALUE 1`. PG17 has
//! no `KEY k VALUE v` (gram.y comments it out): `key 'a' value 1` is the
//! typed literal `key 'a'` as the key.
//!
//! **Built (M2e-12):** `a_expr IS [NOT] json_predicate_type_constraint
//! json_key_uniqueness_constraint_opt %prec IS`
//! ([`Parser::read_json_predicate`], [`json_is_predicate`]): a
//! `JsonIsPredicate` (the default `JsonFormat`, `item_type`
//! `JS_TYPE_ANY` for `JSON` and `JSON VALUE`, else `OBJECT`, `ARRAY`,
//! `SCALAR`, `unique_keys` true after `WITH UNIQUE [KEYS]`) at gram.y's
//! `@1`, the operand's first token; `IS NOT` is `makeNotExpr` over it at
//! the same byte. Bison shifts each keyword the rules can take, so a
//! keyword after one is the type or the clause, never a label (`a IS
//! JSON VALUE` is no target named `value`; `a IS JSON VALUE VALUE` is);
//! `WITH` and `WITHOUT` need `UNIQUE`. The form is an `a_expr` at IS's
//! level, built at once over the operand, so it chains with the IS forms
//! as they do; `b_expr` has no rule for it, so in a BETWEEN's lower bound
//! and in [`Parser::parse_b_expr`] it is the oracle's syntax error at
//! `JSON` (parser/operators.rs's `b_expr_is_form`). One node higher than
//! its operand (`JsonFormat` is no Node), two with the `NOT`; no nesting
//! level, as the other IS forms.
//!
//! **What may follow.** Each is a `func_expr` with no indirection: `.`,
//! `[` and `(` after it are syntax errors at them; after an aggregate so
//! are `WITHIN` and a second `FILTER` (no rule takes them). `::` casts it.
//!
//! **Depth, height and stack.** The form's `(` opens one nesting level
//! (JSON_ARRAY's before a query two, below), as do the `(` of the
//! RETURNING type's modifiers and of FILTER. A node is
//! one higher than its tallest child Node: a `JsonKeyValue` (a Node in
//! JSON_OBJECT's list, a plain message in JSON_OBJECTAGG) over its key and
//! value; a `JsonValueExpr` (a Node in JSON_ARRAY's list only) over its
//! expression; the RETURNING type's modifiers count as a cast's do; a
//! `SortBy` is one over its expression; the query's `SelectStmt` is two
//! over its tallest target (parser/sublink.rs). `JsonFormat`, `JsonOutput`
//! and `JsonAggConstructor` are no Nodes and add nothing. A `JsonFuncExpr`
//! is one higher than its context item's expression, its path, its
//! `DEFAULT` expressions and its RETURNING type's modifiers, and two
//! higher than a PASSING value (a `JsonArgument` Node is one over it; its
//! `JsonValueExpr`, the `JsonBehavior`s and the `JsonOutput` are no
//! Nodes). Past `max_depth`
//! the form is RecursionLimit at its keyword. Every expression is one
//! [`Parser::parse_expr`] (the query one [`Parser::read_simple_select`]) from the
//! loop of [`Parser::parse_json_expr`], whose state is on the heap
//! ([`Json`]); the work is in [`Parser::json_step`],
//! [`Parser::push_json_item`] and [`Parser::finish_json`], never on the
//! recursion.
//!
//! Measured (M2e-10, debug build, aarch64 macOS): the deepest nesting that
//! parses and drops on a 256 KiB thread with the depth bound lifted, one
//! child process per probe (`tests::probe_json_stack`, ignored by default):
//! 303 levels of `json_object('k' : ...)` and of `json_array(...)` (865
//! bytes a level), 300 of the legacy `json_object(...)` (873 B), 304 of
//! `json_arrayagg(...)`, `json_objectagg(k : ...)`, `json_scalar(...)`,
//! `json(...)` and nested FILTER (862 B), 303 of `json_array(RETURNING
//! t(...))` (865 B, two levels each), 144 of `json_array((SELECT ...))`
//! (1820 B, two levels each: 910 B a level). `json_array(SELECT ...)` costs
//! 1040 B a level (252 levels), over the 1000 a level that `max_depth`
//! levels allow (decision D-c), so its `(` opens two levels: 128 levels at
//! most, RecursionLimit at the `(` of the next. M2e-11 (same probe):
//! JSON_VALUE nested in the context item, in a PASSING value and in
//! `DEFAULT ... ON ERROR`, 303 levels each (865 B a level, one level
//! each: D-c does not apply; in PASSING the height bound allows 128).
//! M2e-12 (same probe): `((a IS JSON) IS JSON ...)` 361 levels (726 B a
//! level, the `(`'s); a chain `a IS JSON IS JSON ...` opens no level, and
//! only its drop recurses: 996 predicates (263 B each), 403 of `IS NOT
//! JSON OBJECT WITH UNIQUE KEYS` (650 B, two nodes each). D-c does not
//! apply. Plain parentheses around `a`: 375 levels (699 B) before and
//! after M2e-12.

use super::expr::{ends_expression, starts_no_expression};
use super::names::{is_col_id, is_col_label, is_type_function_name};
use super::sort::SortList;
use super::sublink::{bare_select, starts_select, AFTER_INNER_SELECT};
use super::{internal, is_keyword, offset_i32, select_stmt, Parser, SimpleSelect};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, CoercionForm, FuncCall, JsonAggConstructor, JsonArgument, JsonArrayAgg,
    JsonArrayConstructor, JsonArrayQueryConstructor, JsonBehavior, JsonBehaviorType, JsonEncoding,
    JsonExprOp, JsonFormat, JsonFormatType, JsonFuncExpr, JsonIsPredicate, JsonKeyValue,
    JsonObjectAgg, JsonObjectConstructor, JsonOutput, JsonParseExpr, JsonQuotes, JsonReturning,
    JsonScalarExpr, JsonSerializeExpr, JsonValueExpr, JsonValueType, JsonWrapper, Node,
    String as PgString, Token as PgToken, TypeName,
};

/// The form being read, by its keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// `JSON_OBJECT`.
    Object,
    /// `JSON_ARRAY`.
    Array,
    /// `JSON_OBJECTAGG`.
    ObjectAgg,
    /// `JSON_ARRAYAGG`.
    ArrayAgg,
    /// `JSON`.
    Parse,
    /// `JSON_SCALAR`.
    Scalar,
    /// `JSON_SERIALIZE`.
    Serialize,
    /// `JSON_QUERY`.
    Query,
    /// `JSON_EXISTS`.
    Exists,
    /// `JSON_VALUE`.
    Value,
}

impl Form {
    fn of(id: PgToken) -> Option<Self> {
        Some(match id {
            PgToken::JsonObject => Form::Object,
            PgToken::JsonArray => Form::Array,
            PgToken::JsonObjectagg => Form::ObjectAgg,
            PgToken::JsonArrayagg => Form::ArrayAgg,
            PgToken::Json => Form::Parse,
            PgToken::JsonScalar => Form::Scalar,
            PgToken::JsonSerialize => Form::Serialize,
            PgToken::JsonQuery => Form::Query,
            PgToken::JsonExists => Form::Exists,
            PgToken::JsonValue => Form::Value,
            _ => return None,
        })
    }

    fn is_aggregate(self) -> bool {
        matches!(self, Form::ObjectAgg | Form::ArrayAgg)
    }

    /// JSON_QUERY, JSON_EXISTS or JSON_VALUE: a `JsonFuncExpr`.
    fn is_function(self) -> bool {
        matches!(self, Form::Query | Form::Exists | Form::Value)
    }
}

/// Where [`Parser::json_step`] is: what the item [`Parser::parse_expr`]
/// returns next is, or what is read without one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// At the keyword.
    Open,
    /// JSON_OBJECT's first item: a key, or the legacy call's argument.
    First,
    /// A key of JSON_OBJECT (after `,`) or JSON_OBJECTAGG.
    Key,
    /// A `json_value_expr`'s expression.
    Value,
    /// JSON_SCALAR's `a_expr`.
    Scalar,
    /// An argument of the legacy call, after `,` or a `param_name =>`.
    Arg,
    /// A `sortby` expression of JSON_ARRAYAGG's `ORDER BY`.
    Sort,
    /// A type modifier of the RETURNING type.
    Typmod,
    /// FILTER's expression.
    Filter,
    /// The context item's expression (a `json_value_expr`) of JSON_QUERY,
    /// JSON_EXISTS or JSON_VALUE.
    Context,
    /// Their path specification, an `a_expr`.
    Path,
    /// The expression of a PASSING argument (a `json_value_expr`).
    Passing,
    /// The `a_expr` of a `DEFAULT a_expr` behavior.
    Behavior,
    /// The query's target list was read: `FORMAT JSON`, RETURNING or `)`.
    Query,
    /// The clauses after the list, up to the form's `)`.
    Clauses,
    /// After the form's `)` (an aggregate's FILTER and OVER).
    After,
    /// Done: [`Parser::finish_json`] builds it.
    Done,
}

/// What [`Parser::parse_json_expr`] reads next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// One [`Parser::parse_expr`], for [`Parser::push_json_item`].
    Expr,
    /// The query's target list ([`Parser::read_simple_select`]), for
    /// [`Parser::push_json_select`].
    Select,
    /// The form is read, or an error waits.
    Done,
}

/// The clause [`Parser::json_clauses`] may read next: each follows the
/// ones before it, once.
const NULL_CLAUSE: u8 = 0;
const UNIQUE_CLAUSE: u8 = 1;
const RETURNING_CLAUSE: u8 = 2;
const CLOSE: u8 = 3;

/// The clause [`Parser::json_func_clauses`] may read next in JSON_QUERY,
/// JSON_EXISTS and JSON_VALUE, in gram.y's order: each follows the ones
/// before it, once, where the function takes it.
const PASSING_CLAUSE: u8 = 0;
const FUNC_RETURNING_CLAUSE: u8 = 1;
const WRAPPER_CLAUSE: u8 = 2;
const QUOTES_CLAUSE: u8 = 3;
const ON_EMPTY_CLAUSE: u8 = 4;
const ON_ERROR_CLAUSE: u8 = 5;
const FUNC_CLOSE: u8 = 6;

/// The form [`Parser::parse_json_expr`] reads. On the heap: the frame that
/// holds it is on the recursion.
struct Json {
    form: Form,
    /// The token index of the keyword: the node's location, and where
    /// RecursionLimit is.
    keyword: usize,
    stage: Stage,
    /// The item [`Parser::parse_expr`] returned, its height and the token
    /// index it starts at, until [`Parser::json_item`] takes it.
    item: Option<(Box<Node>, usize, usize)>,
    /// The token index the item being parsed starts at.
    item_start: usize,
    /// The key of the `json_name_and_value` being read, and its height.
    key: Option<(Box<Node>, usize)>,
    /// JSON_OBJECT's `JsonKeyValue`s, JSON_ARRAY's `JsonValueExpr`s, or the
    /// legacy call's arguments.
    items: Vec<Node>,
    /// The height of the tallest child Node so far.
    tallest: usize,
    /// `JSON_OBJECT(func_arg_list)`.
    legacy: bool,
    /// The token index of the `param_name` of the argument being parsed.
    pending_name: Option<usize>,
    /// JSON_OBJECTAGG's `JsonKeyValue`.
    kv: Option<Box<JsonKeyValue>>,
    /// The `json_value_expr` of JSON(), JSON_SERIALIZE and JSON_ARRAYAGG.
    value: Option<Box<JsonValueExpr>>,
    /// JSON_SCALAR's expression.
    scalar: Option<Box<Node>>,
    /// `NULL ON NULL` (false) or `ABSENT ON NULL` (true), if read.
    absent_on_null: Option<bool>,
    /// `WITH UNIQUE`.
    unique: bool,
    /// The clause that may come next ([`NULL_CLAUSE`] ...).
    clause: u8,
    /// The RETURNING type while its modifiers are read.
    returning: Option<Box<TypeName>>,
    /// The height of its tallest modifier.
    typmods_height: usize,
    /// The RETURNING clause, once read.
    output: Option<JsonOutput>,
    /// JSON_ARRAYAGG's `ORDER BY`.
    order: SortList,
    /// The `ORDER BY` list ended right before the token at the cursor.
    sorted: bool,
    /// The FILTER clause's expression.
    filter: Option<Box<Node>>,
    /// The FILTER clause was read.
    filtered: bool,
    /// The query's `SelectStmt`, then its `FORMAT JSON`.
    query: Option<Box<Node>>,
    query_format: Option<JsonFormat>,
    /// The query's `(` opened a second nesting level.
    query_level: bool,
    /// JSON_QUERY's, JSON_EXISTS's or JSON_VALUE's path specification (its
    /// context item is [`Json::value`], its PASSING arguments
    /// [`Json::items`]).
    path: Option<Box<Node>>,
    /// The clause they may read next ([`PASSING_CLAUSE`] ...).
    func_clause: u8,
    /// The path was read right before the cursor, and no clause after it:
    /// the token at the cursor may go on with the path in grammar not
    /// built ([`Parser::json_func_error`]).
    after_path: bool,
    /// `json_wrapper_behavior` and `json_quotes_clause_opt`.
    wrapper: JsonWrapper,
    quotes: JsonQuotes,
    /// The location of the `DEFAULT` whose expression is being parsed.
    behavior_at: i32,
    /// The `json_behavior ON EMPTY` and `json_behavior ON ERROR` clauses.
    on_empty: Option<Box<JsonBehavior>>,
    on_error: Option<Box<JsonBehavior>>,
    /// [`Parser::subquery`] and [`Parser::json_query`] outside the query.
    outer: (Option<usize>, Option<usize>),
    /// The error that ended the form, if any.
    error: Option<Error>,
}

/// The keywords that no `a_expr` goes on with, which a SQL/JSON form
/// takes only after a whole expression, or not at all: its clauses'
/// (`FORMAT` with no `JSON` after it too, `json_array(1 FORMAT)`; `ON`
/// only after `NULL` or `ABSENT`), `ORDER`, and those that only follow a
/// `select_clause` (`json_array(1, (select 1) union select 2)`). The
/// oracle rejects each at the keyword where the form does not take it.
const CLAUSE_KEYWORDS: [PgToken; 16] = [
    PgToken::Format,
    PgToken::FormatLa,
    PgToken::ValueP,
    PgToken::NullP,
    PgToken::Absent,
    PgToken::On,
    PgToken::With,
    PgToken::Without,
    PgToken::Returning,
    PgToken::Order,
    PgToken::Union,
    PgToken::Intersect,
    PgToken::Except,
    PgToken::Limit,
    PgToken::Offset,
    PgToken::Fetch,
];

fn is_clause_keyword(token: &Token) -> bool {
    CLAUSE_KEYWORDS.iter().any(|&id| is_keyword(token, id))
}

/// The keywords of JSON_QUERY's, JSON_EXISTS's and JSON_VALUE's clauses
/// (and of the other SQL/JSON forms' that [`CLAUSE_KEYWORDS`] does not
/// name). None goes on with an `a_expr`: right after each of their
/// expressions (`json_value(a <kw>`, `json_value(a, '$' <kw>`,
/// `json_exists(a, '$' <kw>`, `... PASSING b <kw>`, `... DEFAULT b <kw>`)
/// the oracle rejects each at the keyword where the form does not take it
/// there (pg_query 6.1.1).
const FUNC_KEYWORDS: [PgToken; 23] = [
    PgToken::Passing,
    PgToken::Returning,
    PgToken::With,
    PgToken::Without,
    PgToken::Keep,
    PgToken::Omit,
    PgToken::Default,
    PgToken::ErrorP,
    PgToken::TrueP,
    PgToken::FalseP,
    PgToken::Unknown,
    PgToken::EmptyP,
    PgToken::As,
    PgToken::Wrapper,
    PgToken::Quotes,
    PgToken::Array,
    PgToken::ObjectP,
    PgToken::Conditional,
    PgToken::Unconditional,
    PgToken::Scalar,
    PgToken::StringP,
    PgToken::Unique,
    PgToken::Keys,
];

/// `makeJsonFormat(JS_FORMAT_DEFAULT, JS_ENC_DEFAULT, -1)`.
fn default_format() -> JsonFormat {
    JsonFormat {
        format_type: JsonFormatType::JsFormatDefault.into(),
        encoding: JsonEncoding::JsEncDefault.into(),
        location: -1,
    }
}

/// gram.y's `IS [NOT] JSON` rule (M2e-12): `makeJsonIsPredicate($1,
/// format, type, unique, @1)`, the format `makeJsonFormat(
/// JS_FORMAT_DEFAULT, JS_ENC_DEFAULT, -1)`, at `location`, the operand's
/// first token. Off the recursion: a builder of a `Node`.
#[inline(never)]
pub(super) fn json_is_predicate(
    expr: Box<Node>,
    item_type: JsonValueType,
    unique_keys: bool,
    location: i32,
) -> node::Node {
    node::Node::JsonIsPredicate(Box::new(JsonIsPredicate {
        expr: Some(expr),
        format: Some(default_format()),
        item_type: item_type.into(),
        unique_keys,
        location,
    }))
}

/// `makeJsonValueExpr(expr, NULL, format)`.
fn value_expr(expr: Box<Node>, format: JsonFormat) -> Box<JsonValueExpr> {
    Box::new(JsonValueExpr {
        raw_expr: Some(expr),
        formatted_expr: None,
        format: Some(format),
    })
}

impl Parser<'_> {
    /// The `JSON` at the cursor and the keywords of gram.y's
    /// `json_predicate_type_constraint json_key_uniqueness_constraint_opt`
    /// after it (M2e-12): `JSON [VALUE | ARRAY | OBJECT | SCALAR]`, then
    /// `[WITH | WITHOUT UNIQUE [KEYS]]`; the item type and whether keys
    /// must be unique, the cursor past the last keyword. Bison shifts each
    /// keyword these rules take, so none is a label here. After `WITH` or
    /// `WITHOUT` anything but `UNIQUE` is the oracle's syntax error at it
    /// (`a IS JSON WITH KEYS` at KEYS, `a IS JSON WITHOUT` at the end);
    /// `WITH TIME` and `WITH ORDINALITY` are `WITH_LA` (`WITHOUT TIME`
    /// `WITHOUT_LA`), which no rule here takes. Reads no expression.
    pub(super) fn read_json_predicate(&mut self) -> Result<(JsonValueType, bool)> {
        self.bump();
        let at = |p: &Self, id: PgToken| p.peek().is_some_and(|t| is_keyword(t, id));
        let item_type = if at(self, PgToken::ObjectP) {
            Some(JsonValueType::JsTypeObject)
        } else if at(self, PgToken::Array) {
            Some(JsonValueType::JsTypeArray)
        } else if at(self, PgToken::Scalar) {
            Some(JsonValueType::JsTypeScalar)
        } else if at(self, PgToken::ValueP) {
            Some(JsonValueType::JsTypeAny)
        } else {
            None
        };
        if item_type.is_some() {
            self.bump();
        }
        let with = at(self, PgToken::With);
        if with || at(self, PgToken::Without) {
            self.bump();
            self.expect_json_keyword(PgToken::Unique)?;
            if at(self, PgToken::Keys) {
                self.bump();
            }
        }
        Ok((item_type.unwrap_or(JsonValueType::JsTypeAny), with))
    }

    /// The SQL/JSON constructor, function or aggregate at the cursor:
    /// `JSON_OBJECT`, `JSON_ARRAY`, `JSON_OBJECTAGG`, `JSON_ARRAYAGG`,
    /// `JSON`, `JSON_SCALAR`, `JSON_SERIALIZE`, `JSON_QUERY`, `JSON_EXISTS`
    /// or `JSON_VALUE`, before `(`; then zero or more `:: Typename`.
    ///
    /// **Stack.** One level is this frame and one [`Parser::parse_expr`]
    /// (or [`Parser::read_simple_select`]); see the module docs.
    #[inline(never)]
    pub(super) fn parse_json_expr(&mut self) -> Result<Box<Node>> {
        let mut json = self.open_json();
        loop {
            match self.json_step(&mut json) {
                Next::Expr => {
                    let item = self.parse_expr();
                    self.push_json_item(&mut json, item);
                }
                Next::Select => {
                    let mut targets = self.read_simple_select();
                    self.push_json_select(&mut json, &mut targets);
                }
                Next::Done => break,
            }
        }
        match self.finish_json(&mut json) {
            Ok(node) => self.parse_typecasts(node),
            Err(e) => Err(e),
        }
    }

    /// The state of the form at the cursor.
    #[inline(never)]
    fn open_json(&self) -> Box<Json> {
        Box::new(Json {
            form: Form::Object,
            keyword: self.pos,
            stage: Stage::Open,
            item: None,
            item_start: self.pos,
            key: None,
            items: Vec::new(),
            tallest: 0,
            legacy: false,
            pending_name: None,
            kv: None,
            value: None,
            scalar: None,
            absent_on_null: None,
            unique: false,
            clause: NULL_CLAUSE,
            returning: None,
            typmods_height: 0,
            output: None,
            order: SortList::default(),
            sorted: false,
            filter: None,
            filtered: false,
            query: None,
            query_format: None,
            query_level: false,
            path: None,
            func_clause: PASSING_CLAUSE,
            after_path: false,
            wrapper: JsonWrapper::JswUnspec,
            quotes: JsonQuotes::JsQuotesUnspec,
            behavior_at: -1,
            on_empty: None,
            on_error: None,
            outer: (None, None),
            error: None,
        })
    }

    /// Read on to the next expression or target list, or to the end of the
    /// form (an error waits in [`Json::error`]).
    #[inline(never)]
    fn json_step(&mut self, json: &mut Json) -> Next {
        if json.error.is_some() {
            return Next::Done;
        }
        match self.json_read(json) {
            Ok(next) => next,
            Err(e) => {
                json.error = Some(e);
                Next::Done
            }
        }
    }

    /// Keep the expression [`Parser::parse_expr`] returned (its height is
    /// [`Parser::height`]), or its error.
    #[inline(never)]
    fn push_json_item(&self, json: &mut Json, item: Result<Box<Node>>) {
        match item {
            Ok(item) => json.item = Some((item, self.height, json.item_start)),
            Err(e) => json.error = Some(e),
        }
    }

    /// The query, its last token before the cursor: the `SelectStmt`
    /// ([`SimpleSelect::height`] high), or its error.
    #[inline(never)]
    fn push_json_select(&mut self, json: &mut Json, targets: &mut SimpleSelect) {
        (self.subquery, self.json_query) = json.outer;
        if let Some(e) = targets.error.take() {
            json.error = Some(e);
            return;
        }
        let height = targets.height();
        json.tallest = json.tallest.max(height);
        json.query = Some(Box::new(select_stmt(targets)));
        json.stage = Stage::Query;
    }

    /// [`Parser::json_step`], with `?`.
    fn json_read(&mut self, json: &mut Json) -> Result<Next> {
        if let Some(item) = json.item.take() {
            if let Some(next) = self.json_item(json, item)? {
                return Ok(next);
            }
        }
        loop {
            let next = match json.stage {
                Stage::Open => self.json_open(json)?,
                Stage::Query => {
                    if self
                        .peek()
                        .is_some_and(|t| is_keyword(t, PgToken::FormatLa))
                    {
                        json.query_format = Some(self.read_json_format()?);
                    }
                    json.stage = Stage::Clauses;
                    json.clause = RETURNING_CLAUSE;
                    None
                }
                Stage::Clauses if json.form.is_function() => self.json_func_clauses(json)?,
                Stage::Clauses => self.json_clauses(json)?,
                Stage::After => Some(self.json_after(json)?),
                Stage::Done => Some(Next::Done),
                _ => return Err(internal(self.sql.len(), "a SQL/JSON form lost its item")),
            };
            if let Some(next) = next {
                return Ok(next);
            }
        }
    }

    /// The keyword and `(` at the cursor, one nesting level deeper, and
    /// what the form starts with.
    fn json_open(&mut self, json: &mut Json) -> Result<Option<Next>> {
        let form = match self.peek().map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => Form::of(id),
            _ => None,
        };
        let Some(form) = form else {
            return Err(internal(self.sql.len(), "no SQL/JSON form at the cursor"));
        };
        json.form = form;
        json.keyword = self.pos;
        self.bump();
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(internal(self.sql.len(), "a SQL/JSON form without '('"));
        };
        self.enter(open)?;
        self.bump();
        let token = self.peek();
        let empty = |json: &mut Json| {
            json.stage = Stage::Clauses;
            json.clause = RETURNING_CLAUSE;
            Ok(None)
        };
        match form {
            Form::Object | Form::Array
                if token.is_some_and(|t| {
                    t.kind == TokenKind::RParen || is_keyword(t, PgToken::Returning)
                }) =>
            {
                empty(json)
            }
            Form::Object => {
                if self.take_param_name(json) {
                    json.legacy = true;
                    return self.next_item(json, Stage::Arg);
                }
                self.next_item(json, Stage::First)
            }
            Form::Array if starts_select(token, self.tokens.get(self.pos + 1)) => match token {
                // M3a-5 built VALUES and TABLE: each is a `simple_select`
                // as SELECT is (parser/sublink.rs reads them the same way).
                Some(t)
                    if is_keyword(t, PgToken::Select)
                        || is_keyword(t, PgToken::Values)
                        || is_keyword(t, PgToken::Table) =>
                {
                    // A level of `json_array(SELECT json_array(SELECT ...))`
                    // costs more stack than one nesting level allows
                    // (decision D-c, the module docs), so its `(` opens a
                    // second one.
                    self.enter(open)?;
                    json.query_level = true;
                    json.outer = (self.subquery, self.json_query);
                    self.subquery = Some(self.depth);
                    self.json_query = Some(self.depth);
                    Ok(Some(Next::Select))
                }
                Some(t) => Err(self.unsupported(t, "subquery")),
                None => Err(self.syntax(None)),
            },
            Form::Array | Form::ArrayAgg | Form::Parse | Form::Serialize => {
                self.next_item(json, Stage::Value)
            }
            Form::ObjectAgg => self.next_item(json, Stage::Key),
            Form::Scalar => self.next_item(json, Stage::Scalar),
            Form::Query | Form::Exists | Form::Value => self.next_item(json, Stage::Context),
        }
    }

    /// An expression of `stage` starts at the cursor: check that its first
    /// token can start one (a syntax error at `,`, `)`, `;`, `.`, ... and at
    /// `ALL`, `DISTINCT`, `VARIADIC`, `ORDER`: the oracle,
    /// `json_array(,1)`, `json_object(variadic a)`,
    /// `json_object(distinct a)`), then parse it.
    fn next_item(&mut self, json: &mut Json, stage: Stage) -> Result<Option<Next>> {
        let token = self.peek();
        if starts_no_expression(token) {
            return Err(self.syntax(token));
        }
        self.expect_expression_start()?;
        json.stage = stage;
        json.item_start = self.pos;
        Ok(Some(Next::Expr))
    }

    /// `param_name =>` or `param_name :=` at the cursor (a legacy
    /// `json_object` argument, `func_arg_expr`): move past both and keep the
    /// name's token index.
    fn take_param_name(&mut self, json: &mut Json) -> bool {
        let (Some(name), Some(arrow)) = (self.peek(), self.tokens.get(self.pos + 1)) else {
            return false;
        };
        if !is_type_function_name(&name.kind)
            || !matches!(arrow.kind, TokenKind::ColonEq | TokenKind::EqualsGt)
        {
            return false;
        }
        json.pending_name = Some(self.pos);
        self.pos += 2;
        true
    }

    /// The item `item` (its node, height and first token) of
    /// `json.stage`, and the token after it: `Some` when the caller parses
    /// what comes next, `None` when [`Parser::json_read`] reads on.
    fn json_item(
        &mut self,
        json: &mut Json,
        (node, height, start): (Box<Node>, usize, usize),
    ) -> Result<Option<Next>> {
        match json.stage {
            Stage::First | Stage::Key => {
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Colon => {}
                    Some(t) if is_keyword(t, PgToken::ValueP) => {
                        if !self.key_is_c_expr(start) {
                            return Err(self.syntax(Some(t)));
                        }
                    }
                    Some(t)
                        if json.stage == Stage::First
                            && matches!(t.kind, TokenKind::Comma | TokenKind::RParen) =>
                    {
                        json.legacy = true;
                        return self.json_argument(json, node, height);
                    }
                    t => return Err(self.json_error(t)),
                }
                json.key = Some((node, height));
                self.bump();
                self.next_item(json, Stage::Value)
            }
            Stage::Arg => self.json_argument(json, node, height),
            Stage::Value => self.json_value(json, node, height),
            Stage::Scalar => {
                json.tallest = json.tallest.max(height);
                json.scalar = Some(node);
                json.stage = Stage::Clauses;
                json.clause = CLOSE;
                Ok(None)
            }
            Stage::Sort => {
                self.push_sortby(&mut json.order, node);
                if self.sortby_step(&mut json.order)? {
                    json.item_start = self.pos;
                    return Ok(Some(Next::Expr));
                }
                json.tallest = json.tallest.max(json.order.height);
                json.sorted = true;
                json.stage = Stage::Clauses;
                Ok(None)
            }
            Stage::Typmod => {
                json.typmods_height = json.typmods_height.max(height);
                match json.returning.as_mut() {
                    Some(type_name) => type_name.typmods.push(*node),
                    None => return Err(internal(self.sql.len(), "a type modifier lost its type")),
                }
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => {
                        self.bump();
                        self.next_item(json, Stage::Typmod)
                    }
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        self.leave();
                        let Some(type_name) = json.returning.take() else {
                            return Err(internal(self.sql.len(), "a type modifier lost its type"));
                        };
                        self.finish_returning(json, *type_name)?;
                        Ok(None)
                    }
                    Some(t) if is_keyword(t, PgToken::Order) => Err(self.syntax(Some(t))),
                    t => Err(self.after_type_modifier(t, false)),
                }
            }
            Stage::Filter => {
                json.tallest = json.tallest.max(height);
                json.filter = Some(node);
                match self.peek() {
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        self.leave();
                        json.filtered = true;
                        json.stage = Stage::After;
                        Ok(None)
                    }
                    t => Err(self.after_filter(t)),
                }
            }
            Stage::Context => self.json_context(json, node, height),
            Stage::Path => {
                json.tallest = json.tallest.max(height);
                json.path = Some(node);
                json.stage = Stage::Clauses;
                json.func_clause = PASSING_CLAUSE;
                json.after_path = true;
                Ok(None)
            }
            Stage::Passing => self.json_passing_argument(json, node, height),
            Stage::Behavior => {
                json.tallest = json.tallest.max(height);
                let location = json.behavior_at;
                self.finish_behavior(
                    json,
                    JsonBehaviorType::JsonBehaviorDefault,
                    Some(node),
                    location,
                    true,
                )?;
                Ok(None)
            }
            _ => Err(internal(self.sql.len(), "a SQL/JSON form took an item")),
        }
    }

    /// The context item `node` of JSON_QUERY, JSON_EXISTS or JSON_VALUE
    /// (`json_value_expr ','`): its `FORMAT JSON` if any, the `,`, and the
    /// path next.
    fn json_context(
        &mut self,
        json: &mut Json,
        node: Box<Node>,
        height: usize,
    ) -> Result<Option<Next>> {
        let (format, formatted) = self.optional_json_format()?;
        json.tallest = json.tallest.max(height);
        json.value = Some(value_expr(node, format));
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                self.next_item(json, Stage::Path)
            }
            t if formatted => Err(self.syntax(t)),
            t => Err(self.json_func_error(t)),
        }
    }

    /// `json_format_clause_opt` at the cursor: the `FORMAT JSON` read, or
    /// the default; and whether one was read.
    fn optional_json_format(&mut self) -> Result<(JsonFormat, bool)> {
        if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::FormatLa))
        {
            Ok((self.read_json_format()?, true))
        } else {
            Ok((default_format(), false))
        }
    }

    /// The value `node` of a PASSING argument (`json_argument:
    /// json_value_expr AS ColLabel`): its `FORMAT JSON` if any, `AS` and
    /// the name, a `JsonArgument` one higher than the value; then `,` and
    /// the next argument, or the clauses after PASSING.
    fn json_passing_argument(
        &mut self,
        json: &mut Json,
        node: Box<Node>,
        height: usize,
    ) -> Result<Option<Next>> {
        let (format, formatted) = self.optional_json_format()?;
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => self.bump(),
            t if formatted => return Err(self.syntax(t)),
            t => return Err(self.json_func_error(t)),
        }
        let name = match self.peek() {
            Some(t) if is_col_label(&t.kind) => self.take_name(t)?,
            t => return Err(self.syntax(t)),
        };
        json.tallest = json.tallest.max(height + 1);
        json.items.push(Node {
            node: Some(node::Node::JsonArgument(Box::new(JsonArgument {
                val: Some(value_expr(node, format)),
                name,
            }))),
        });
        if self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            return self.next_item(json, Stage::Passing);
        }
        json.stage = Stage::Clauses;
        json.func_clause = FUNC_RETURNING_CLAUSE;
        Ok(None)
    }

    /// The clauses after the path of JSON_QUERY, JSON_EXISTS and
    /// JSON_VALUE, each once and in gram.y's order, where the function
    /// takes it: `PASSING json_arguments` (all three), RETURNING (not
    /// JSON_EXISTS), `json_wrapper_behavior` and `json_quotes_clause_opt`
    /// (JSON_QUERY), `json_behavior ON EMPTY` (not JSON_EXISTS) and
    /// `json_behavior ON ERROR`; then the form's `)`. Anything else is the
    /// oracle's syntax error at it ([`Parser::json_func_error`] right
    /// after the path).
    fn json_func_clauses(&mut self, json: &mut Json) -> Result<Option<Next>> {
        let form = json.form;
        let token = self.peek();
        let at = |id: PgToken| token.is_some_and(|t| is_keyword(t, id));
        let clause = json.func_clause;
        let after_path = std::mem::take(&mut json.after_path);
        if clause == PASSING_CLAUSE && at(PgToken::Passing) {
            self.bump();
            json.func_clause = FUNC_RETURNING_CLAUSE;
            return self.next_item(json, Stage::Passing);
        }
        if clause <= FUNC_RETURNING_CLAUSE && form != Form::Exists && at(PgToken::Returning) {
            json.func_clause = WRAPPER_CLAUSE;
            return self.read_returning(json);
        }
        if clause <= WRAPPER_CLAUSE
            && form == Form::Query
            && (at(PgToken::With) || at(PgToken::Without))
        {
            json.wrapper = self.read_wrapper()?;
            json.func_clause = QUOTES_CLAUSE;
            return Ok(None);
        }
        if clause <= QUOTES_CLAUSE
            && form == Form::Query
            && (at(PgToken::Keep) || at(PgToken::Omit))
        {
            json.quotes = if at(PgToken::Keep) {
                JsonQuotes::JsQuotesKeep
            } else {
                JsonQuotes::JsQuotesOmit
            };
            self.read_quotes()?;
            json.func_clause = ON_EMPTY_CLAUSE;
            return Ok(None);
        }
        if clause <= ON_ERROR_CLAUSE {
            if let Some(t) = token {
                if is_keyword(t, PgToken::Default) {
                    json.behavior_at = offset_i32(t.span.start)?;
                    self.bump();
                    return self.next_item(json, Stage::Behavior);
                }
                if let Some(btype) = self.read_behavior_type()? {
                    let location = offset_i32(t.span.start)?;
                    self.finish_behavior(json, btype, None, location, false)?;
                    return Ok(None);
                }
            }
        }
        match token {
            Some(t) if t.kind == TokenKind::RParen => {
                self.json_close(json)?;
                Ok(None)
            }
            t if after_path => Err(self.json_func_error(t)),
            t => Err(self.syntax(t)),
        }
    }

    /// `json_wrapper_behavior` at the cursor (`WITH` or `WITHOUT`):
    /// `WITHOUT [ARRAY] WRAPPER` or `WITH [CONDITIONAL | UNCONDITIONAL]
    /// [ARRAY] WRAPPER` (`ARRAY` is a noise word).
    fn read_wrapper(&mut self) -> Result<JsonWrapper> {
        let with = self.peek().is_some_and(|t| is_keyword(t, PgToken::With));
        self.bump();
        let mut wrapper = if with {
            JsonWrapper::JswUnconditional
        } else {
            JsonWrapper::JswNone
        };
        if with {
            match self.peek() {
                Some(t) if is_keyword(t, PgToken::Conditional) => {
                    wrapper = JsonWrapper::JswConditional;
                    self.bump();
                }
                Some(t) if is_keyword(t, PgToken::Unconditional) => self.bump(),
                _ => {}
            }
        }
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Array)) {
            self.bump();
        }
        self.expect_json_keyword(PgToken::Wrapper)?;
        Ok(wrapper)
    }

    /// `json_quotes_clause_opt` at the cursor (`KEEP` or `OMIT`): `QUOTES
    /// [ON SCALAR STRING]` after it.
    fn read_quotes(&mut self) -> Result<()> {
        self.bump();
        self.expect_json_keyword(PgToken::Quotes)?;
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::On)) {
            self.bump();
            self.expect_json_keyword(PgToken::Scalar)?;
            self.expect_json_keyword(PgToken::StringP)?;
        }
        Ok(())
    }

    /// `json_behavior_type` at the cursor, read: `ERROR`, `NULL`, `TRUE`,
    /// `FALSE`, `UNKNOWN`, `EMPTY ARRAY`, `EMPTY OBJECT`, or `EMPTY` alone
    /// (`JSON_BEHAVIOR_EMPTY_ARRAY`, "for Oracle compatibility"). `None`
    /// at any other token, the cursor where it was.
    fn read_behavior_type(&mut self) -> Result<Option<JsonBehaviorType>> {
        let Some(t) = self.peek() else {
            return Ok(None);
        };
        let btype = match &t.kind {
            TokenKind::Keyword { token: id, .. } => match id {
                PgToken::ErrorP => JsonBehaviorType::JsonBehaviorError,
                PgToken::NullP => JsonBehaviorType::JsonBehaviorNull,
                PgToken::TrueP => JsonBehaviorType::JsonBehaviorTrue,
                PgToken::FalseP => JsonBehaviorType::JsonBehaviorFalse,
                PgToken::Unknown => JsonBehaviorType::JsonBehaviorUnknown,
                PgToken::EmptyP => JsonBehaviorType::JsonBehaviorEmptyArray,
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        self.bump();
        if btype == JsonBehaviorType::JsonBehaviorEmptyArray {
            match self.peek() {
                Some(t) if is_keyword(t, PgToken::Array) => self.bump(),
                Some(t) if is_keyword(t, PgToken::ObjectP) => {
                    self.bump();
                    return Ok(Some(JsonBehaviorType::JsonBehaviorEmptyObject));
                }
                _ => {}
            }
        }
        Ok(Some(btype))
    }

    /// The behavior `btype` (its `DEFAULT` expression `expr`) at
    /// `location`, read: `ON EMPTY` where the form takes it and no
    /// behavior came before, else `ON ERROR`; the clause it is, kept.
    /// `after_expr`: the cursor is right after the `DEFAULT` expression,
    /// where a token other than `ON` may go on with it in grammar not
    /// built ([`Parser::json_func_error`]).
    fn finish_behavior(
        &mut self,
        json: &mut Json,
        btype: JsonBehaviorType,
        expr: Option<Box<Node>>,
        location: i32,
        after_expr: bool,
    ) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::On) => self.bump(),
            t if after_expr => return Err(self.json_func_error(t)),
            t => return Err(self.syntax(t)),
        }
        let behavior = Some(Box::new(JsonBehavior {
            btype: btype.into(),
            expr,
            coerce: false,
            location,
        }));
        match self.peek() {
            Some(t)
                if is_keyword(t, PgToken::EmptyP)
                    && json.form != Form::Exists
                    && json.func_clause <= ON_EMPTY_CLAUSE =>
            {
                self.bump();
                json.on_empty = behavior;
                json.func_clause = ON_ERROR_CLAUSE;
            }
            Some(t) if is_keyword(t, PgToken::ErrorP) => {
                self.bump();
                json.on_error = behavior;
                json.func_clause = FUNC_CLOSE;
            }
            t => return Err(self.syntax(t)),
        }
        json.stage = Stage::Clauses;
        Ok(())
    }

    /// The error for `token` right after an expression of JSON_QUERY,
    /// JSON_EXISTS or JSON_VALUE (the context item, the path, a PASSING
    /// value, a `DEFAULT` expression), where it is none of the tokens the
    /// form takes: [`Parser::json_error`]'s, and the oracle's syntax error
    /// at each keyword of their clauses ([`FUNC_KEYWORDS`]), which no
    /// `a_expr` goes on with (`json_value(a, '$' WITH WRAPPER)`,
    /// `json_value(a PASSING b AS x, '$')`, `json_query(a, '$' DEFAULT b
    /// KEEP QUOTES)`, each at the keyword).
    #[cold]
    #[inline(never)]
    fn json_func_error(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t) if FUNC_KEYWORDS.iter().any(|&id| is_keyword(t, id)) => self.syntax(Some(t)),
            t => self.json_error(t),
        }
    }

    /// An argument of the legacy `json_object(func_arg_list)` (named if a
    /// `param_name` came before it), then `,` and the next one or the `)`.
    fn json_argument(
        &mut self,
        json: &mut Json,
        node: Box<Node>,
        height: usize,
    ) -> Result<Option<Next>> {
        let (node, height) = match json.pending_name.take() {
            Some(name_at) => (self.named_arg(name_at, node)?, height + 1),
            None => (node, height),
        };
        json.items.push(*node);
        json.tallest = json.tallest.max(height);
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                self.take_param_name(json);
                self.next_item(json, Stage::Arg)
            }
            Some(t) if t.kind == TokenKind::RParen => {
                self.json_close(json)?;
                Ok(None)
            }
            t => Err(self.json_error(t)),
        }
    }

    /// The expression `node` of a `json_value_expr`, its `FORMAT JSON` if
    /// any, and where it goes in the form; then `,` and the next item, or
    /// the clauses.
    fn json_value(
        &mut self,
        json: &mut Json,
        mut node: Box<Node>,
        height: usize,
    ) -> Result<Option<Next>> {
        // `json_array((select 1) union select 2)`: a select_no_parens that
        // starts with a select_with_parens (M3).
        if json.form == Form::Array && json.items.is_empty() {
            if let Some(t) = self.peek().filter(|t| {
                matches!(t.kind, TokenKind::Keyword { token: id, .. } if AFTER_INNER_SELECT.contains(&id))
            }) {
                if bare_select(&mut node).is_some() {
                    return Err(self.unsupported(t, "a set operation or clause after a subquery"));
                }
            }
        }
        let format = if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::FormatLa))
        {
            self.read_json_format()?
        } else {
            default_format()
        };
        let value = value_expr(node, format);
        let comma = self.peek().is_some_and(|t| t.kind == TokenKind::Comma);
        match json.form {
            Form::Object | Form::ObjectAgg => {
                let Some((key, key_height)) = json.key.take() else {
                    return Err(internal(self.sql.len(), "a JSON value lost its key"));
                };
                let kv = Box::new(JsonKeyValue {
                    key: Some(key),
                    value: Some(value),
                });
                let tallest = key_height.max(height);
                if json.form == Form::ObjectAgg {
                    json.tallest = json.tallest.max(tallest);
                    json.kv = Some(kv);
                } else {
                    json.tallest = json.tallest.max(tallest + 1);
                    json.items.push(Node {
                        node: Some(node::Node::JsonKeyValue(kv)),
                    });
                    if comma {
                        self.bump();
                        return self.next_item(json, Stage::Key);
                    }
                }
            }
            Form::Array => {
                json.tallest = json.tallest.max(height + 1);
                json.items.push(Node {
                    node: Some(node::Node::JsonValueExpr(value)),
                });
                if comma {
                    self.bump();
                    return self.next_item(json, Stage::Value);
                }
            }
            Form::ArrayAgg | Form::Parse | Form::Serialize => {
                json.tallest = json.tallest.max(height);
                json.value = Some(value);
                if json.form == Form::ArrayAgg
                    && self.peek().is_some_and(|t| is_keyword(t, PgToken::Order))
                {
                    self.open_sort_clause(&mut json.order)?;
                    json.stage = Stage::Sort;
                    json.item_start = self.pos;
                    return Ok(Some(Next::Expr));
                }
            }
            Form::Scalar | Form::Query | Form::Exists | Form::Value => {
                return Err(internal(
                    self.sql.len(),
                    "a SQL/JSON form took a JSON value",
                ))
            }
        }
        json.stage = Stage::Clauses;
        Ok(None)
    }

    /// The clauses after the list, each once and in gram.y's order: `NULL
    /// ON NULL` or `ABSENT ON NULL` (JSON_OBJECT, JSON_ARRAY and the
    /// aggregates), `WITH | WITHOUT UNIQUE [KEYS]` (JSON_OBJECT,
    /// JSON_OBJECTAGG and JSON()), RETURNING (all but JSON() and
    /// JSON_SCALAR), then the form's `)`. Anything else is
    /// [`Parser::json_error`]'s (after an `ORDER BY` list,
    /// [`Parser::after_sortby`]'s).
    fn json_clauses(&mut self, json: &mut Json) -> Result<Option<Next>> {
        let form = json.form;
        let token = self.peek();
        let at = |id: PgToken| token.is_some_and(|t| is_keyword(t, id));
        let null_clause = json.clause == NULL_CLAUSE
            && matches!(
                form,
                Form::Object | Form::Array | Form::ObjectAgg | Form::ArrayAgg
            );
        let unique_clause = json.clause <= UNIQUE_CLAUSE
            && matches!(form, Form::Object | Form::ObjectAgg | Form::Parse);
        let returning_clause =
            json.clause <= RETURNING_CLAUSE && !matches!(form, Form::Parse | Form::Scalar);
        if null_clause && (at(PgToken::NullP) || at(PgToken::Absent)) {
            json.sorted = false;
            self.bump();
            self.expect_json_keyword(PgToken::On)?;
            self.expect_json_keyword(PgToken::NullP)?;
            json.absent_on_null = Some(at(PgToken::Absent));
            json.clause = UNIQUE_CLAUSE;
            return Ok(None);
        }
        if unique_clause && (at(PgToken::With) || at(PgToken::Without)) {
            json.sorted = false;
            self.bump();
            self.expect_json_keyword(PgToken::Unique)?;
            if self.peek().is_some_and(|t| is_keyword(t, PgToken::Keys)) {
                self.bump();
            }
            json.unique = at(PgToken::With);
            json.clause = RETURNING_CLAUSE;
            return Ok(None);
        }
        if returning_clause && at(PgToken::Returning) {
            json.sorted = false;
            json.clause = CLOSE;
            return self.read_returning(json);
        }
        match token {
            Some(t) if t.kind == TokenKind::RParen => {
                self.json_close(json)?;
                Ok(None)
            }
            // The RETURNING type was read as far as it goes (as a CAST's is,
            // parser/typename.rs), and only the form's `)` follows the
            // clause: the oracle rejects `json_array(1 returning int(1))` at
            // the `(`.
            t if json.output.is_some() => Err(self.syntax(t)),
            t if json.sorted && !t.is_some_and(is_clause_keyword) => {
                Err(self.after_sortby(&json.order, t))
            }
            t => Err(self.json_error(t)),
        }
    }

    /// The keyword `id` at the cursor, or the syntax error at the token.
    fn expect_json_keyword(&mut self, id: PgToken) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, id) => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// The form's `)` at the cursor: close its nesting level.
    fn json_close(&mut self, json: &mut Json) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
                if json.query_level {
                    self.leave();
                }
                json.stage = Stage::After;
                Ok(())
            }
            t => Err(self.json_error(t)),
        }
    }

    /// After the form's `)`: an aggregate's `FILTER (WHERE a_expr)` (its
    /// expression next) and `OVER` (M3); else the form is read.
    fn json_after(&mut self, json: &mut Json) -> Result<Next> {
        // A FROM function table's aggregate takes neither (parser/from.rs).
        if json.form.is_aggregate() && self.windowless != Some(json.keyword) {
            if let Some(t) = self.peek() {
                if !json.filtered && is_keyword(t, PgToken::Filter) {
                    self.open_filter_clause()?;
                    json.stage = Stage::Filter;
                    json.item_start = self.pos;
                    return Ok(Next::Expr);
                }
                if is_keyword(t, PgToken::Over) {
                    return Err(self.over_error(t));
                }
            }
        }
        json.stage = Stage::Done;
        Ok(Next::Done)
    }

    /// `RETURNING Typename json_format_clause_opt` at the cursor
    /// (`json_returning_clause_opt`): the type
    /// ([`Parser::parse_type_name`]); with modifiers, their `(` one nesting
    /// level deeper and the first one next; else [`Parser::finish_returning`].
    fn read_returning(&mut self, json: &mut Json) -> Result<Option<Next>> {
        self.bump();
        let (type_name, modifiers) = self.parse_type_name()?;
        match self.peek() {
            Some(open) if modifiers && open.kind == TokenKind::LParen => {
                self.enter(open)?;
                self.bump();
                json.returning = Some(type_name);
                self.next_item(json, Stage::Typmod)
            }
            _ => {
                self.finish_returning(json, *type_name)?;
                Ok(None)
            }
        }
    }

    /// The RETURNING type `type_name`, whose modifiers (if any) are read:
    /// its array bounds and `FORMAT JSON`, the `JsonOutput`. The form's `)`
    /// must follow ([`Parser::json_clauses`]).
    fn finish_returning(&mut self, json: &mut Json, mut type_name: TypeName) -> Result<()> {
        type_name.array_bounds = self.parse_array_bounds()?;
        let format = if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::FormatLa))
        {
            self.read_json_format()?
        } else {
            default_format()
        };
        json.tallest = json.tallest.max(json.typmods_height);
        json.output = Some(JsonOutput {
            type_name: Some(type_name),
            returning: Some(JsonReturning {
                format: Some(format),
                typid: 0,
                typmod: 0,
            }),
        });
        json.stage = Stage::Clauses;
        json.clause = CLOSE;
        Ok(())
    }

    /// `json_format_clause` at the cursor: `FORMAT_LA JSON [ENCODING name]`
    /// (scan.l's lookahead makes `FORMAT` `FORMAT_LA` only before `JSON`).
    /// `name` is a `ColId`; its value is compared to `utf8`, `utf16` and
    /// `utf32` ignoring case (`pg_strcasecmp`), else the action's error,
    /// which has no position (byte 0).
    fn read_json_format(&mut self) -> Result<JsonFormat> {
        let Some(format) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(format.span.start)?;
        self.bump();
        self.expect_json_keyword(PgToken::Json)?;
        let mut encoding = JsonEncoding::JsEncDefault;
        if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::Encoding))
        {
            self.bump();
            let name = match self.peek() {
                Some(t) if is_col_id(&t.kind) => self.take_name(t)?,
                t => return Err(self.syntax(t)),
            };
            encoding = match name.to_ascii_lowercase().as_str() {
                "utf8" => JsonEncoding::JsEncUtf8,
                "utf16" => JsonEncoding::JsEncUtf16,
                "utf32" => JsonEncoding::JsEncUtf32,
                _ => {
                    return Err(Error::Syntax {
                        message: format!("unrecognized JSON encoding: {name}"),
                        offset: 0,
                    })
                }
            };
        }
        Ok(JsonFormat {
            format_type: JsonFormatType::JsFormatJson.into(),
            encoding: encoding.into(),
            location,
        })
    }

    /// Whether `key`, the `a_expr` read from token `start` on (the cursor
    /// is right after it), is one `c_expr` (`json_name_and_value: c_expr
    /// VALUE_P json_value_expr`), in O(1) from what its parse recorded.
    ///
    /// An operand of parser/operators.rs's loop is a `c_expr`, a `c_expr`
    /// and `::` casts, or `DEFAULT` ([`Parser::parse_operand`]). So the
    /// `a_expr` is one `c_expr` exactly when the operand the loop pushed
    /// last spans it, from `start` to the cursor ([`Parser::last_operand`]:
    /// no prefix operator before it, no operator, test, `COLLATE` or `AT`
    /// after it), no `::` cast ends at the cursor ([`Parser::last_cast`]:
    /// a cast inside a `c_expr` ends before its closing token), and it is
    /// no `DEFAULT` (its first token; `(DEFAULT)` is a `c_expr`). The oracle rejects `a::int VALUE 1`, `-a`, `-1`,
    /// `(a)+b`, `DEFAULT`, `(a) is null`, `not a`, `a collate c` and
    /// `k AT LOCAL` at `VALUE`, and takes `(a+b) VALUE 1`, `nullif(a, b)`,
    /// `(a is null)` and `((a)::int)`.
    fn key_is_c_expr(&self, start: usize) -> bool {
        self.last_operand == (start, self.pos)
            && self.last_cast != self.pos
            && !self
                .tokens
                .get(start)
                .is_some_and(|t| is_keyword(t, PgToken::Default))
    }

    /// The error for `token`, inside a SQL/JSON form, where it is none of
    /// the tokens the form takes there. A syntax error at it (the oracle):
    /// the end; `,` and `)` where the form takes neither
    /// (`json_scalar(a, b)`, `json_objectagg(a)`, `json_object('a' : 1,)`
    /// at the `)`); `;`, `]`, `=>`, `:=` and `:` there; what
    /// [`ends_expression`] names (`json_array(1 2)`); a keyword of a
    /// SQL/JSON clause where that clause cannot be (`FORMAT` with no `JSON`
    /// after it, `json_array(1 FORMAT)`; `VALUE`, `NULL`, `ABSENT`, `WITH`,
    /// `WITHOUT`, `RETURNING`, `ORDER`, `FORMAT JSON`): no `a_expr` goes on
    /// with one of them. Anything else may go on with an expression in
    /// grammar not built: Unsupported.
    #[cold]
    #[inline(never)]
    fn json_error(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Comma
                        | TokenKind::RParen
                        | TokenKind::Semicolon
                        | TokenKind::RBracket
                        | TokenKind::EqualsGt
                        | TokenKind::ColonEq
                        | TokenKind::Colon
                ) || ends_expression(t)
                    || is_clause_keyword(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in a SQL/JSON expression"),
            None => self.syntax(None),
        }
    }

    /// The whole form once it is read, or the error that ended it: the
    /// height bound, the node ([`json_node`]), and the check of the token
    /// after it. Its height is [`Parser::height`].
    #[inline(never)]
    fn finish_json(&mut self, json: &mut Json) -> Result<Box<Node>> {
        if let Some(e) = json.error.take() {
            return Err(e);
        }
        let Some(keyword) = self.tokens.get(json.keyword) else {
            return Err(internal(self.sql.len(), "a SQL/JSON form lost its keyword"));
        };
        let height = json.tallest + 1;
        if height > self.max_depth {
            return Err(self.recursion_limit(keyword));
        }
        let location = offset_i32(keyword.span.start)?;
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) || (json.form.is_aggregate()
                && self.windowless != Some(json.keyword)
                && (is_keyword(next, PgToken::Within) || is_keyword(next, PgToken::Filter)))
            {
                return Err(self.syntax(Some(next)));
            }
        }
        let node = json_node(json, location)?;
        self.height = height;
        Ok(node)
    }
}

/// The node of the form `json` read, at `location`. Never inlined: the
/// `Node` it builds is 584 bytes, and this frame must not sit on the
/// recursion.
#[inline(never)]
fn json_node(json: &mut Json, location: i32) -> Result<Box<Node>> {
    let exprs = std::mem::take(&mut json.items);
    let output = json.output.take();
    let lost = |what: &str| internal(0, what);
    let constructor = |output, order: Vec<Node>, filter| {
        Some(Box::new(JsonAggConstructor {
            output,
            agg_filter: filter,
            agg_order: order,
            over: None,
            location,
        }))
    };
    let node = match json.form {
        Form::Object if json.legacy => node::Node::FuncCall(Box::new(FuncCall {
            funcname: ["pg_catalog", "json_object"]
                .into_iter()
                .map(|sval| Node {
                    node: Some(node::Node::String(PgString { sval: sval.into() })),
                })
                .collect(),
            args: exprs,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            location,
            ..FuncCall::default()
        })),
        Form::Object => node::Node::JsonObjectConstructor(JsonObjectConstructor {
            exprs,
            output,
            absent_on_null: json.absent_on_null.unwrap_or(false),
            unique: json.unique,
            location,
        }),
        Form::Array => match json.query.take() {
            Some(query) => {
                node::Node::JsonArrayQueryConstructor(Box::new(JsonArrayQueryConstructor {
                    query: Some(query),
                    output,
                    format: Some(json.query_format.take().unwrap_or_else(default_format)),
                    absent_on_null: true,
                    location,
                }))
            }
            None => node::Node::JsonArrayConstructor(JsonArrayConstructor {
                exprs,
                output,
                absent_on_null: json.absent_on_null.unwrap_or(true),
                location,
            }),
        },
        Form::ObjectAgg => node::Node::JsonObjectAgg(Box::new(JsonObjectAgg {
            constructor: constructor(output, Vec::new(), json.filter.take()),
            arg: Some(
                json.kv
                    .take()
                    .ok_or_else(|| lost("JSON_OBJECTAGG lost its key"))?,
            ),
            absent_on_null: json.absent_on_null.unwrap_or(false),
            unique: json.unique,
        })),
        Form::ArrayAgg => node::Node::JsonArrayAgg(Box::new(JsonArrayAgg {
            constructor: constructor(
                output,
                std::mem::take(&mut json.order.items),
                json.filter.take(),
            ),
            arg: Some(
                json.value
                    .take()
                    .ok_or_else(|| lost("JSON_ARRAYAGG lost its value"))?,
            ),
            absent_on_null: json.absent_on_null.unwrap_or(true),
        })),
        Form::Parse => node::Node::JsonParseExpr(Box::new(JsonParseExpr {
            expr: Some(
                json.value
                    .take()
                    .ok_or_else(|| lost("JSON() lost its value"))?,
            ),
            output: None,
            unique_keys: json.unique,
            location,
        })),
        Form::Scalar => node::Node::JsonScalarExpr(Box::new(JsonScalarExpr {
            expr: Some(
                json.scalar
                    .take()
                    .ok_or_else(|| lost("JSON_SCALAR lost its value"))?,
            ),
            output: None,
            location,
        })),
        Form::Serialize => node::Node::JsonSerializeExpr(Box::new(JsonSerializeExpr {
            expr: Some(
                json.value
                    .take()
                    .ok_or_else(|| lost("JSON_SERIALIZE lost its value"))?,
            ),
            output,
            location,
        })),
        Form::Query | Form::Exists | Form::Value => {
            node::Node::JsonFuncExpr(Box::new(JsonFuncExpr {
                op: match json.form {
                    Form::Query => JsonExprOp::JsonQueryOp,
                    Form::Exists => JsonExprOp::JsonExistsOp,
                    _ => JsonExprOp::JsonValueOp,
                }
                .into(),
                column_name: String::new(),
                context_item: Some(
                    json.value
                        .take()
                        .ok_or_else(|| lost("a JSON function lost its context item"))?,
                ),
                pathspec: Some(
                    json.path
                        .take()
                        .ok_or_else(|| lost("a JSON function lost its path"))?,
                ),
                passing: exprs,
                output,
                on_empty: json.on_empty.take(),
                on_error: json.on_error.take(),
                wrapper: json.wrapper.into(),
                quotes: json.quotes.into(),
                location,
            }))
        }
    };
    Ok(Box::new(Node { node: Some(node) }))
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{node, JsonFormat, JsonOutput, JsonValueExpr, Node};

    fn syntax(text: &str, offset: usize) -> Error {
        Error::Syntax {
            message: format!("syntax error at or near \"{text}\""),
            offset,
        }
    }

    fn end(sql: &str) -> Error {
        Error::Syntax {
            message: "syntax error at end of input".into(),
            offset: sql.len(),
        }
    }

    /// The first target's value.
    fn target(sql: &str) -> Node {
        let tree = parse(sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
        let stmt = tree.protobuf.stmts.into_iter().next().expect("a statement");
        let Some(node::Node::SelectStmt(select)) = stmt.stmt.and_then(|s| s.node) else {
            panic!("{sql}: no SELECT");
        };
        let Some(node::Node::ResTarget(target)) =
            select.target_list.into_iter().next().and_then(|t| t.node)
        else {
            panic!("{sql}: no target");
        };
        *target.val.expect("a value")
    }

    /// `json@at` (FORMAT JSON) with its encoding, or `-` (the default,
    /// location -1).
    fn format(f: &Option<JsonFormat>) -> String {
        match f {
            Some(f) if f.format_type == 1 && f.encoding == 1 && f.location == -1 => "-".into(),
            Some(f) if f.format_type == 2 => {
                let enc = ["?", "", " utf8", " utf16", " utf32"];
                let enc = usize::try_from(f.encoding)
                    .ok()
                    .and_then(|e| enc.get(e))
                    .copied()
                    .unwrap_or("?");
                format!("json@{}{enc}", f.location)
            }
            other => format!("{other:?}"),
        }
    }

    fn value(v: &Option<Box<JsonValueExpr>>) -> String {
        match v.as_deref() {
            Some(v) if v.formatted_expr.is_none() => {
                format!("{} {}", opt(&v.raw_expr), format(&v.format))
            }
            other => format!("{other:?}"),
        }
    }

    fn opt(n: &Option<Box<Node>>) -> String {
        n.as_deref().map_or("-".to_owned(), shape)
    }

    fn list(nodes: &[Node]) -> String {
        nodes.iter().map(shape).collect::<Vec<_>>().join(", ")
    }

    /// ` returning <type names>[bounds] <format>`, or nothing.
    fn output(o: &Option<JsonOutput>) -> String {
        let Some(o) = o else {
            return String::new();
        };
        let Some(t) = &o.type_name else {
            return " returning ?".into();
        };
        let names: Vec<String> = t
            .names
            .iter()
            .map(|n| match &n.node {
                Some(node::Node::String(s)) => s.sval.clone(),
                _ => "?".into(),
            })
            .collect();
        let format = match &o.returning {
            Some(r) if r.typid == 0 && r.typmod == 0 => format(&r.format),
            other => format!("{other:?}"),
        };
        format!(
            " returning {}({})@{} {}",
            names.join("."),
            list(&t.typmods),
            t.location,
            format
        )
    }

    /// ` on <label> <type>@at [<expr>]` for a JSON_QUERY, JSON_EXISTS or
    /// JSON_VALUE behavior, or nothing.
    fn behavior(label: &str, b: &Option<Box<crate::protobuf::JsonBehavior>>) -> String {
        let Some(b) = b else {
            return String::new();
        };
        let types = [
            "?",
            "null",
            "error",
            "empty",
            "true",
            "false",
            "unknown",
            "empty-array",
            "empty-object",
            "default",
        ];
        let btype = usize::try_from(b.btype)
            .ok()
            .and_then(|t| types.get(t))
            .unwrap_or(&"?");
        let expr = b
            .expr
            .as_deref()
            .map_or(String::new(), |e| format!(" {}", shape(e)));
        let coerce = if b.coerce { " coerce" } else { "" };
        format!(" on {label} {btype}@{}{expr}{coerce}", b.location)
    }

    /// A compact text of a SQL/JSON tree: each node, its fields as the
    /// oracle sets them (`absent`, `unique`), its location, and the
    /// formats; a column `name@at`, an integer `n@at`, a string `'s'@at`.
    fn shape(n: &Node) -> String {
        use node::Node as N;
        let flags = |absent: bool, unique: bool| {
            format!(
                "{}{}",
                if absent { " absent" } else { " null" },
                if unique { " unique" } else { "" }
            )
        };
        match &n.node {
            Some(N::JsonObjectConstructor(c)) => format!(
                "object@{}({}{}{})",
                c.location,
                list(&c.exprs),
                flags(c.absent_on_null, c.unique),
                output(&c.output)
            ),
            Some(N::JsonArrayConstructor(c)) => format!(
                "array@{}({}{}{})",
                c.location,
                list(&c.exprs),
                flags(c.absent_on_null, false),
                output(&c.output)
            ),
            Some(N::JsonArrayQueryConstructor(c)) => format!(
                "query@{}({} {}{}{})",
                c.location,
                opt(&c.query),
                format(&c.format),
                flags(c.absent_on_null, false),
                output(&c.output)
            ),
            Some(N::JsonKeyValue(kv)) => format!("{} : {}", opt(&kv.key), value(&kv.value)),
            Some(N::JsonValueExpr(v)) => value(&Some(v.clone())),
            Some(N::JsonObjectAgg(a)) => {
                let c = a.constructor.as_deref();
                format!(
                    "objectagg@{}({}{}{}){}",
                    c.map_or(-2, |c| c.location),
                    a.arg.as_deref().map_or("-".into(), |kv| format!(
                        "{} : {}",
                        opt(&kv.key),
                        value(&kv.value)
                    )),
                    flags(a.absent_on_null, a.unique),
                    c.map_or(String::new(), |c| output(&c.output)),
                    c.map_or(String::new(), |c| c
                        .agg_filter
                        .as_deref()
                        .map_or(String::new(), |f| format!(" filter {}", shape(f))))
                )
            }
            Some(N::JsonArrayAgg(a)) => {
                let c = a.constructor.as_deref();
                format!(
                    "arrayagg@{}({}{}{}{}){}",
                    c.map_or(-2, |c| c.location),
                    value(&a.arg),
                    c.map_or(String::new(), |c| if c.agg_order.is_empty() {
                        String::new()
                    } else {
                        format!(" order {}", list(&c.agg_order))
                    }),
                    flags(a.absent_on_null, false),
                    c.map_or(String::new(), |c| output(&c.output)),
                    c.map_or(String::new(), |c| c
                        .agg_filter
                        .as_deref()
                        .map_or(String::new(), |f| format!(" filter {}", shape(f))))
                )
            }
            Some(N::JsonParseExpr(p)) => format!(
                "json@{}({}{}{})",
                p.location,
                value(&p.expr),
                if p.unique_keys { " unique" } else { "" },
                output(&p.output)
            ),
            Some(N::JsonScalarExpr(p)) => {
                format!(
                    "scalar@{}({}{})",
                    p.location,
                    opt(&p.expr),
                    output(&p.output)
                )
            }
            Some(N::JsonSerializeExpr(p)) => format!(
                "serialize@{}({}{})",
                p.location,
                value(&p.expr),
                output(&p.output)
            ),
            Some(N::FuncCall(f)) => {
                let names: Vec<String> = f
                    .funcname
                    .iter()
                    .map(|n| match &n.node {
                        Some(N::String(s)) => s.sval.clone(),
                        _ => "?".into(),
                    })
                    .collect();
                format!("{}@{}({})", names.join("."), f.location, list(&f.args))
            }
            Some(N::JsonFuncExpr(f)) => {
                let op = ["?", "exists", "query", "value", "table"];
                let wrapper = match f.wrapper {
                    1 => "",
                    2 => " without wrapper",
                    3 => " conditional wrapper",
                    4 => " unconditional wrapper",
                    _ => " ?wrapper",
                };
                let quotes = match f.quotes {
                    1 => "",
                    2 => " keep quotes",
                    3 => " omit quotes",
                    _ => " ?quotes",
                };
                let passing = if f.passing.is_empty() {
                    String::new()
                } else {
                    format!(" passing {}", list(&f.passing))
                };
                format!(
                    "{}@{}({}, {}{passing}{}{wrapper}{quotes}{}{}){}",
                    usize::try_from(f.op)
                        .ok()
                        .and_then(|o| op.get(o))
                        .unwrap_or(&"?"),
                    f.location,
                    value(&f.context_item),
                    opt(&f.pathspec),
                    output(&f.output),
                    behavior("empty", &f.on_empty),
                    behavior("error", &f.on_error),
                    if f.column_name.is_empty() {
                        ""
                    } else {
                        " ?column"
                    }
                )
            }
            Some(N::JsonArgument(a)) => format!("{} as {}", value(&a.val), a.name),
            Some(N::NamedArgExpr(a)) => format!("{}@{} => {}", a.name, a.location, opt(&a.arg)),
            Some(N::SelectStmt(s)) => format!("select({})", list(&s.target_list)),
            Some(N::ResTarget(t)) => opt(&t.val),
            Some(N::SortBy(s)) => format!("sort({})", opt(&s.node)),
            Some(N::ColumnRef(c)) => match c.fields.first().and_then(|f| f.node.as_ref()) {
                Some(N::String(s)) => format!("{}@{}", s.sval, c.location),
                _ => "colref".into(),
            },
            Some(N::AConst(c)) => match &c.val {
                Some(crate::protobuf::a_const::Val::Ival(i)) => {
                    format!("{}@{}", i.ival, c.location)
                }
                Some(crate::protobuf::a_const::Val::Sval(s)) => {
                    format!("'{}'@{}", s.sval, c.location)
                }
                _ => "const".into(),
            },
            Some(other) => format!("{other:?}")
                .split('(')
                .next()
                .unwrap_or("")
                .to_owned(),
            None => "none".into(),
        }
    }

    /// The trees `dump-ast` prints (pg_query 6.1.1): the defaults each
    /// action fills in (`absent_on_null` false for objects, true for
    /// arrays; JS_FORMAT_DEFAULT at -1), each FORMAT JSON at its `FORMAT`
    /// with its encoding, each node at its keyword. corpus/sql/m2e/
    /// json_constructors.sql compares every field with the oracle.
    #[test]
    fn json_trees_match_the_oracle_dump() {
        for (sql, want) in [
            ("SELECT json_object()", "object@7( null)"),
            ("SELECT json_array()", "array@7( absent)"),
            (
                "SELECT json_object(RETURNING text)",
                "object@7( null returning text()@29 -)",
            ),
            (
                "SELECT json_object('a' : 1)",
                "object@7('a'@19 : 1@25 - null)",
            ),
            (
                "SELECT json_object('a' VALUE 1, b : c FORMAT JSON ENCODING utf16)",
                "object@7('a'@19 : 1@29 -, b@32 : c@36 json@38 utf16 null)",
            ),
            (
                "SELECT json_object('a' : 1 ABSENT ON NULL WITH UNIQUE KEYS)",
                "object@7('a'@19 : 1@25 - absent unique)",
            ),
            (
                "SELECT json_object('a' : 1 NULL ON NULL WITHOUT UNIQUE RETURNING jsonb FORMAT JSON ENCODING utf8)",
                "object@7('a'@19 : 1@25 - null returning jsonb()@65 json@71 utf8)",
            ),
            ("SELECT json_array(1)", "array@7(1@18 - absent)"),
            ("SELECT json_array(1 NULL ON NULL)", "array@7(1@18 - null)"),
            (
                "SELECT json_array(1 FORMAT JSON ENCODING utf32, 2 ABSENT ON NULL RETURNING t(3))",
                "array@7(1@18 json@20 utf32, 2@48 - absent returning t(3@77)@75 -)",
            ),
            (
                "SELECT json_array(SELECT 1)",
                "query@7(select(1@25) - absent)",
            ),
            (
                "SELECT json_array(SELECT 1 FORMAT JSON RETURNING text)",
                "query@7(select(1@25) json@27 absent returning text()@49 -)",
            ),
            (
                "SELECT json_object('a', b => 1)",
                "pg_catalog.json_object@7('a'@19, b@24 => 1@29)",
            ),
            (
                "SELECT json(a FORMAT JSON WITH UNIQUE)",
                "json@7(a@12 json@14 unique)",
            ),
            ("SELECT json_scalar(1)", "scalar@7(1@19)"),
            (
                "SELECT json_serialize(a RETURNING bytea)",
                "serialize@7(a@22 - returning bytea()@34 -)",
            ),
            (
                "SELECT json_objectagg(a : b) FILTER (WHERE c)",
                "objectagg@7(a@22 : b@26 - null) filter c@43",
            ),
            (
                "SELECT json_objectagg(a VALUE b ABSENT ON NULL WITH UNIQUE RETURNING text)",
                "objectagg@7(a@22 : b@30 - absent unique returning text()@69 -)",
            ),
            (
                "SELECT json_arrayagg(a ORDER BY b NULL ON NULL) FILTER (WHERE c)",
                "arrayagg@7(a@21 - order sort(b@32) null) filter c@62",
            ),
            ("SELECT json_arrayagg(a)", "arrayagg@7(a@21 - absent)"),
        ] {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
    }

    /// JSON_QUERY, JSON_EXISTS and JSON_VALUE as `dump-ast` prints them
    /// (pg_query 6.1.1): a `JsonFuncExpr` at its keyword, its context item
    /// a `JsonValueExpr`, each PASSING argument a `JsonArgument` with its
    /// `ColLabel`, each behavior at its first token (`EMPTY` alone is
    /// `EMPTY ARRAY`), the wrapper and the quotes `UNSPEC` unless given.
    /// corpus/sql/m2e/json_functions.sql compares every field with the
    /// oracle.
    #[test]
    fn json_function_trees_match_the_oracle_dump() {
        for (sql, want) in [
            ("SELECT json_value(a, '$')", "value@7(a@18 -, '$'@21)"),
            (
                "SELECT json_exists(a FORMAT JSON ENCODING utf8, b PASSING c AS x, d FORMAT JSON AS \"Y\" ERROR ON ERROR)",
                "exists@7(a@19 json@21 utf8, b@48 passing c@58 - as x, d@66 json@68 as Y on error error@87)",
            ),
            (
                "SELECT json_query(a, '$' RETURNING text FORMAT JSON WITH CONDITIONAL ARRAY WRAPPER KEEP QUOTES ON SCALAR STRING EMPTY ARRAY ON EMPTY EMPTY OBJECT ON ERROR)",
                "query@7(a@18 -, '$'@21 returning text()@35 json@40 conditional wrapper keep quotes on empty empty-array@112 on error empty-object@133)",
            ),
            (
                "SELECT json_value(a, '$' PASSING b AS select RETURNING int DEFAULT 1 ON EMPTY DEFAULT c ON ERROR)",
                "value@7(a@18 -, '$'@21 passing b@33 - as select returning pg_catalog.int4()@55 - on empty default@59 1@67 on error default@78 c@86)",
            ),
            (
                "SELECT json_query(a, '$' WITHOUT WRAPPER OMIT QUOTES NULL ON EMPTY)",
                "query@7(a@18 -, '$'@21 without wrapper omit quotes on empty null@53)",
            ),
            (
                "SELECT json_query(a, '$' WITH WRAPPER TRUE ON ERROR)",
                "query@7(a@18 -, '$'@21 unconditional wrapper on error true@38)",
            ),
            (
                "SELECT json_value(a, '$' UNKNOWN ON EMPTY FALSE ON ERROR)",
                "value@7(a@18 -, '$'@21 on empty unknown@25 on error false@42)",
            ),
            (
                "SELECT json_query(a, '$' WITH UNCONDITIONAL WRAPPER EMPTY ON EMPTY)",
                "query@7(a@18 -, '$'@21 unconditional wrapper on empty empty-array@52)",
            ),
            (
                "SELECT json_exists(a, '$' NULL ON ERROR)",
                "exists@7(a@19 -, '$'@22 on error null@26)",
            ),
        ] {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
    }

    /// The oracle's rejections of JSON_QUERY, JSON_EXISTS and JSON_VALUE
    /// (pg_query 6.1.1), each at the token after `^`: a clause another
    /// function owns, a clause out of gram.y's order or twice, a second
    /// `ON EMPTY`, `ON EMPTY` after `ON ERROR`, `DEFAULT` with no
    /// expression, a PASSING argument without `AS` or with no `ColLabel`.
    /// Each alone and as a BETWEEN lower bound (`b_expr`: the form is a
    /// `c_expr`), at the same token.
    #[test]
    fn invalid_json_function_forms_are_the_oracle_errors() {
        for (form, text) in [
            ("json_exists(a, '$' ^RETURNING int)", "RETURNING"),
            ("json_exists(a, '$' ^WITH WRAPPER)", "WITH"),
            ("json_exists(a, '$' ^KEEP QUOTES)", "KEEP"),
            ("json_exists(a, '$' NULL ON ^EMPTY)", "EMPTY"),
            ("json_exists(a, '$' DEFAULT 1 ON ^EMPTY)", "EMPTY"),
            (
                "json_exists(a, '$' ERROR ON ^EMPTY ERROR ON ERROR)",
                "EMPTY",
            ),
            ("json_exists(a, '$' DEFAULT ^ON ERROR)", "ON"),
            (
                "json_exists(a, '$' ERROR ON ERROR ^ERROR ON ERROR)",
                "ERROR",
            ),
            ("json_value(a, '$' ^WITH WRAPPER)", "WITH"),
            ("json_value(a, '$' ^OMIT QUOTES)", "OMIT"),
            ("json_value(a, '$' NULL ON EMPTY NULL ON ^EMPTY)", "EMPTY"),
            (
                "json_value(a, '$' DEFAULT 1 ON EMPTY DEFAULT 2 ON ^EMPTY)",
                "EMPTY",
            ),
            ("json_value(a, '$' ERROR ON ERROR ^NULL ON EMPTY)", "NULL"),
            ("json_value(a, '$' NULL ON ERROR ^NULL ON ERROR)", "NULL"),
            ("json_value(a, '$' DEFAULT ^ON ERROR)", "ON"),
            ("json_value(a, '$' DEFAULT^)", ")"),
            ("json_value(a, '$' PASSING b^)", ")"),
            ("json_value(a, '$' PASSING b ^x)", "x"),
            ("json_value(a, '$' PASSING b FORMAT JSON^)", ")"),
            ("json_value(a, '$' PASSING b AS x,^)", ")"),
            ("json_value(a, '$' PASSING^)", ")"),
            ("json_value(a, '$' PASSING b AS ^'x')", "'x'"),
            ("json_value(a, '$' PASSING b AS x ^FORMAT JSON)", "FORMAT"),
            (
                "json_value(a, '$' PASSING b AS x ^PASSING c AS y)",
                "PASSING",
            ),
            ("json_value(a, '$' PASSING b AS ^format json)", "format"),
            ("json_value(a, '$' PASSING b AS ^with time)", "with"),
            ("json_value(a, '$' PASSING b AS ^nulls first)", "nulls"),
            ("json_value(a, '$' PASSING b AS x ^AS y)", "AS"),
            ("json_value(a, '$' ^AS x)", "AS"),
            ("json_value(a, '$' ^FORMAT JSON)", "FORMAT"),
            ("json_value(a^)", ")"),
            ("json_value(^)", ")"),
            ("json_value(a, ^)", ")"),
            ("json_value(a '$'^)", ")"),
            ("json_value(a, '$'^, b)", ","),
            (
                "json_value(a, '$' RETURNING int ^RETURNING int)",
                "RETURNING",
            ),
            ("json_value(a, '$' RETURNING int^(1))", "("),
            ("json_value(a, '$' RETURNING^)", ")"),
            ("json_value(a, '$' ^ON ERROR)", "ON"),
            ("json_value(a, '$' NULL ON^)", ")"),
            ("json_value(a, '$' NULL^)", ")"),
            ("json_value(a, '$' NULL ON ^NULL)", "NULL"),
            ("json_value(a, '$' ^ABSENT ON NULL)", "ABSENT"),
            ("json_value(a, '$' EMPTY ARRAY ^OBJECT ON ERROR)", "OBJECT"),
            ("json_value(a, '$' TRUE ON EMPTY ERROR^)", ")"),
            ("json_value(a, '$' ERROR ON ERROR ^x)", "x"),
            ("json_value(a, '$' ^x)", "x"),
            ("json_value(a, '$' TRUE ^x)", "x"),
            ("json_value(a, '$' DEFAULT b ON ^x)", "x"),
            ("json_value(a ^WRAPPER, '$')", "WRAPPER"),
            ("json_value(a ^PASSING b AS x, '$')", "PASSING"),
            ("json_value(a, '$' PASSING b ^UNKNOWN AS x)", "UNKNOWN"),
            ("json_value(a, '$' DEFAULT b ^QUOTES ON ERROR)", "QUOTES"),
            ("json_value(a, '$')^.x", "."),
            ("json_value(a, '$')^[1]", "["),
            ("json_value(a, '$')^(1)", "("),
            ("json_query(a, '$' KEEP QUOTES ^WITH WRAPPER)", "WITH"),
            (
                "json_query(a, '$' WITH WRAPPER ^RETURNING text)",
                "RETURNING",
            ),
            ("json_query(a, '$' ERROR ON ERROR ^WITH WRAPPER)", "WITH"),
            ("json_query(a, '$' DEFAULT b ^WITH WRAPPER)", "WITH"),
            ("json_query(a, '$' DEFAULT b ^KEEP QUOTES)", "KEEP"),
            ("json_query(a, '$' KEEP QUOTES ON SCALAR^)", ")"),
            ("json_query(a, '$' KEEP QUOTES ON^)", ")"),
            ("json_query(a, '$' KEEP^)", ")"),
            ("json_query(a, '$' OMIT QUOTES ON ^STRING)", "STRING"),
            ("json_query(a, '$' WITH^)", ")"),
            ("json_query(a, '$' WITH ARRAY^)", ")"),
            ("json_query(a, '$' WITH CONDITIONAL^)", ")"),
            (
                "json_query(a, '$' WITH CONDITIONAL ^UNCONDITIONAL WRAPPER)",
                "UNCONDITIONAL",
            ),
            (
                "json_query(a, '$' WITHOUT ^CONDITIONAL WRAPPER)",
                "CONDITIONAL",
            ),
            ("json_query(a, '$' WITHOUT^)", ")"),
            ("json_query(a, '$' WITH WRAPPER ^WITH WRAPPER)", "WITH"),
            ("json_query(a, '$' KEEP QUOTES ^KEEP QUOTES)", "KEEP"),
            ("json_query(a, '$' EMPTY ARRAY ^ARRAY ON EMPTY)", "ARRAY"),
            ("json_query(a, '$' RETURNING text WITH ^UNIQUE)", "UNIQUE"),
            ("json_query(a, '$' DEFAULT 1^, 2 ON ERROR)", ","),
        ] {
            let at = form.find('^').expect("a ^ in the form");
            let form = form.replacen('^', "", 1);
            for (before, after) in [("SELECT ", ""), ("SELECT a BETWEEN ", " AND c")] {
                let sql = format!("{before}{form}{after}");
                assert_eq!(
                    parse(&sql).map(|_| ()),
                    Err(syntax(text, before.len() + at)),
                    "{sql}"
                );
            }
        }
        for sql in [
            "SELECT json_value(a, '$'",
            "SELECT json_value(a, '$' PASSING b AS",
            "SELECT json_query(a, '$' WITH CONDITIONAL",
            "SELECT json_value(a, '$' DEFAULT 1 ON",
        ] {
            assert_eq!(parse(sql).map(|_| ()), Err(end(sql)), "{sql}");
        }
    }

    /// A `k VALUE v` key is a `c_expr`; an `a_expr` that is no `c_expr` is
    /// the oracle's syntax error at `VALUE`, and a `:` key takes any.
    #[test]
    fn a_value_key_is_a_c_expr() {
        for sql in [
            "SELECT json_object((a + b) VALUE 1)",
            "SELECT json_object((a) VALUE 1)",
            "SELECT json_object((a::int) VALUE 1)",
            "SELECT json_object((-a) VALUE 1)",
            "SELECT json_object((a is null) VALUE 1)",
            "SELECT json_object((DEFAULT) VALUE 1)",
            "SELECT json_object(nullif(a, b) VALUE 1)",
            "SELECT json_object(f(a) VALUE 1)",
            "SELECT json_object(CAST(a AS int) VALUE 1)",
            "SELECT json_object(int '1' VALUE 1)",
            "SELECT json_object(a[1] VALUE 1)",
            "SELECT json_object((SELECT 1) VALUE 1)",
            "SELECT json_object(json_object() VALUE 1)",
            "SELECT json_object((a).b VALUE 1)",
            "SELECT json_object(row(1, 2) VALUE 1)",
            "SELECT json_object(((a)::int) VALUE 1)",
            "SELECT json_object(a + b : 1)",
            "SELECT json_object(DEFAULT : 1)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for (sql, offset) in [
            ("SELECT json_object(a::int value 1)", 26),
            ("SELECT json_object(-a value 1)", 22),
            ("SELECT json_object(-1 value 1)", 22),
            ("SELECT json_object((a)+b value 1)", 25),
            ("SELECT json_object(default value 1)", 27),
            ("SELECT json_object((a) is null value 1)", 31),
            ("SELECT json_object(a collate c value 1)", 31),
            ("SELECT json_object(not a value 1)", 25),
            ("SELECT json_object(k at local value 1)", 30),
        ] {
            assert_eq!(
                parse(sql).map(|_| ()),
                Err(syntax("value", offset)),
                "{sql}"
            );
        }
        // A cast at the top, after a postfix form too, and forms whose last
        // operand is not the whole key (the oracle: each at `value`).
        for sql in [
            "SELECT json_object((a)::int value 1)",
            "SELECT json_object(a is null::int value 1)",
            "SELECT json_object(a[1]::int value 1)",
            "SELECT json_object(cast(a as int)::text value 1)",
            "SELECT json_object((select 1)::int value 1)",
            "SELECT json_object((1, 2) overlaps (3, 4) value 1)",
            "SELECT json_object(a in (1) value 1)",
            "SELECT json_object(a = any(array[1]) value 1)",
        ] {
            let offset = sql.find("value").expect("value");
            assert_eq!(
                parse(sql).map(|_| ()),
                Err(syntax("value", offset)),
                "{sql}"
            );
        }
    }

    /// The oracle's rejections (pg_query 6.1.1), each at its token; an
    /// unknown ENCODING is the action's error, with no position.
    #[test]
    fn invalid_json_forms_are_the_oracle_errors() {
        let encoding = |name: &str| Error::Syntax {
            message: format!("unrecognized JSON encoding: {name}"),
            offset: 0,
        };
        for (sql, error) in [
            ("SELECT json_object('a' : 1,)", syntax(")", 27)),
            ("SELECT json_array(1 FORMAT)", syntax("FORMAT", 20)),
            (
                "SELECT json_array(1 format json encoding latin1)",
                encoding("latin1"),
            ),
            (
                "SELECT json_array(1 format json encoding latin1 x y)",
                encoding("latin1"),
            ),
            (
                "SELECT json_array(select 1 returning text format json encoding x)",
                encoding("x"),
            ),
            ("SELECT json_object(variadic a)", syntax("variadic", 19)),
            ("SELECT json_object(distinct a)", syntax("distinct", 19)),
            ("SELECT json_object(a order by b)", syntax("order", 21)),
            ("SELECT json_object(a format json)", syntax("format", 21)),
            ("SELECT json_object(a, b : 1)", syntax(":", 24)),
            ("SELECT json_object(a => 1, b : 2)", syntax(":", 29)),
            ("SELECT json_object('a' : 1 'b' : 2)", syntax("'b'", 27)),
            (
                "SELECT json_object('a' : 1 returning text null on null)",
                syntax("null", 42),
            ),
            (
                "SELECT json_object('a' : 1 with unique null on null)",
                syntax("null", 39),
            ),
            ("SELECT json_object('a' : 1 null on)", syntax(")", 34)),
            (
                "SELECT json_object('a' : 1 absent null)",
                syntax("null", 34),
            ),
            ("SELECT json_object('a' : 1 with keys)", syntax("keys", 32)),
            ("SELECT json_object('a' : 1 returning)", syntax(")", 36)),
            (
                "SELECT json_object('a' : 1 returning text format)",
                syntax("format", 42),
            ),
            (
                "SELECT json_object('a' : 1 format json format json)",
                syntax("format", 39),
            ),
            ("SELECT json_object('a' : 1 : 2)", syntax(":", 27)),
            ("SELECT json_object('a' value)", syntax(")", 28)),
            ("SELECT json_object(null on null)", syntax("on", 24)),
            (
                "SELECT json_object(returning text with unique)",
                syntax("with", 34),
            ),
            ("SELECT json_object('a' : 1).a", syntax(".", 27)),
            ("SELECT json_object('a' : 1)[1]", syntax("[", 27)),
            ("SELECT json_object('a' : 1)(1)", syntax("(", 27)),
            ("SELECT json_array(1 with unique)", syntax("with", 20)),
            ("SELECT json_array(1,)", syntax(")", 20)),
            ("SELECT json_array(,1)", syntax(",", 18)),
            ("SELECT json_array(1 2)", syntax("2", 20)),
            ("SELECT json_array(a : 1)", syntax(":", 20)),
            ("SELECT json_array(1 returning int(1))", syntax("(", 33)),
            (
                "SELECT json_array(1, (select 1) union select 2)",
                syntax("union", 32),
            ),
            ("SELECT json_array(select 1 null on null)", syntax("on", 32)),
            (
                "SELECT json_array(select 1 absent on null)",
                syntax("on", 34),
            ),
            (
                "SELECT json_array(select 1 format json format json)",
                syntax("format", 39),
            ),
            (
                "SELECT json_array(select from returning text)",
                syntax("returning", 30),
            ),
            ("SELECT json_array(select 1;)", syntax(";", 26)),
            (
                "SELECT json_array(select 1",
                end("SELECT json_array(select 1"),
            ),
            ("SELECT json_scalar(a, b)", syntax(",", 20)),
            ("SELECT json_scalar(a format json)", syntax("format", 21)),
            ("SELECT json_scalar()", syntax(")", 19)),
            ("SELECT json()", syntax(")", 12)),
            ("SELECT json(a returning text)", syntax("returning", 14)),
            ("SELECT json(a null on null)", syntax("null", 14)),
            ("SELECT json_serialize(a with unique)", syntax("with", 24)),
            ("SELECT json_serialize(a, b)", syntax(",", 23)),
            ("SELECT json_objectagg(a)", syntax(")", 23)),
            ("SELECT json_objectagg(a, b)", syntax(",", 23)),
            (
                "SELECT json_objectagg(a : b) over",
                end("SELECT json_objectagg(a : b) over"),
            ),
            (
                "SELECT json_objectagg(a : b) filter (where c) filter (where d)",
                syntax("filter", 46),
            ),
            (
                "SELECT json_objectagg(a : b) within group (order by c)",
                syntax("within", 29),
            ),
            ("SELECT json_arrayagg()", syntax(")", 21)),
            ("SELECT json_arrayagg(a order by)", syntax(")", 31)),
            (
                "SELECT json_arrayagg(a order by b with unique)",
                syntax("with", 34),
            ),
            ("SELECT json_arrayagg(a order by b desc c)", syntax("c", 39)),
            (
                "SELECT json_arrayagg(a order by b format json)",
                syntax("format", 34),
            ),
            ("SELECT json_arrayagg(a, b)", syntax(",", 22)),
            ("SELECT json_arrayagg(a) filter (c)", syntax("c", 32)),
            ("SELECT json_object(returning t())", syntax(")", 31)),
            (
                "SELECT json_object(returning t(1 order by 2))",
                syntax("order", 33),
            ),
            ("SELECT json_array(1 format json encoding)", syntax(")", 40)),
            (
                "SELECT json_array(1 format json encoding 'utf8')",
                syntax("'utf8'", 41),
            ),
        ] {
            assert_eq!(parse(sql).map(|_| ()), Err(error), "{sql}");
        }
    }

    /// M2e-12: `IS [NOT] JSON` in the JSON forms' expressions, as the
    /// oracle takes it (the trees: corpus/sql/m2e/json_is.sql). A key
    /// before `:` is an `a_expr`, so `a IS JSON : 1` is a key; before
    /// `VALUE` it is a `c_expr`, and the predicate's own `JSON VALUE` takes
    /// the `VALUE` first, so the oracle rejects `a IS JSON VALUE 1` and
    /// `(a) IS JSON VALUE 1` at the `1`. Each keyword the predicate takes
    /// is its own before the form's (`json(a IS JSON WITH UNIQUE WITH
    /// UNIQUE)`); `FORMAT JSON` after it is a `json_value_expr`'s, where
    /// one may follow, and no key's (the error at FORMAT).
    #[test]
    fn is_json_in_json_forms() {
        for sql in [
            "SELECT json_value(a IS JSON, '$')",
            "SELECT json_value(a IS JSON FORMAT JSON, '$')",
            "SELECT json_value(a, '$' PASSING b IS JSON AS x DEFAULT c IS JSON ON ERROR)",
            "SELECT json_object(a IS JSON : 1)",
            "SELECT json_object(a IS JSON VALUE : 1)",
            "SELECT json_object((a IS JSON) VALUE 1)",
            "SELECT json_object(k : a IS JSON WITH UNIQUE KEYS WITH UNIQUE KEYS)",
            "SELECT json(a IS JSON WITH UNIQUE WITH UNIQUE)",
            "SELECT json_array(a IS JSON SCALAR FORMAT JSON)",
            "SELECT json_arrayagg(a IS JSON ORDER BY b IS JSON)",
            "SELECT json_objectagg(a IS JSON : b IS NOT JSON)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for (sql, error) in [
            ("SELECT json_object(a IS JSON VALUE 1)", syntax("1", 35)),
            ("SELECT json_object((a) IS JSON VALUE 1)", syntax("1", 37)),
            (
                "SELECT json_object(a IS JSON FORMAT JSON : 1)",
                syntax("FORMAT", 29),
            ),
        ] {
            assert_eq!(parse(sql).map(|_| ()), Err(error), "{sql}");
        }
    }

    /// `JSON_ARRAY(VALUES ...)` and `JSON_ARRAY(TABLE ...)` (M3a-4): the
    /// query form over the `simple_select` M3a-5 built, as SELECT is, then
    /// FORMAT JSON and RETURNING (the trees are corpus/sql/m3a's
    /// json_array_query.sql, compared exactly). Each rejection is the
    /// oracle's syntax error at the token named.
    #[test]
    fn values_and_table_queries_are_the_query_form() {
        for (sql, values) in [
            ("SELECT json_array(VALUES (1))", true),
            ("SELECT json_array(VALUES (1), (2) RETURNING text)", true),
            (
                "SELECT json_array(VALUES (1) FORMAT JSON RETURNING jsonb)",
                true,
            ),
            ("SELECT json_array(TABLE t)", false),
            ("SELECT json_array(TABLE t RETURNING text)", false),
            (
                "SELECT json_array(TABLE ONLY t FORMAT JSON RETURNING json FORMAT JSON)",
                false,
            ),
        ] {
            let tree = parse(sql)
                .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
                .protobuf;
            let text = format!("{tree:?}");
            assert!(text.contains("JsonArrayQueryConstructor"), "{sql}: {text}");
            assert_eq!(
                text.contains("values_lists: [Node"),
                values,
                "{sql}: {text}"
            );
        }
        for (sql, token) in [
            ("SELECT json_array(VALUES (1) x)", "x"),
            ("SELECT json_array(TABLE t x)", "x"),
            ("SELECT json_array(VALUES (1),)", ")"),
            ("SELECT json_array(VALUES (1) RETURNING)", ")"),
            ("SELECT json_array(TABLE)", ")"),
            ("SELECT json_array(TABLE t WHERE a)", "WHERE"),
            ("SELECT json_array(VALUES (1) NULL ON NULL)", "NULL ON"),
            ("SELECT json_array(TABLE t ABSENT ON NULL)", "ABSENT"),
        ] {
            let offset = sql.rfind(token).expect("token");
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "{sql} must be Syntax at {offset}: {result:?}"
            );
        }
    }

    /// What the oracle accepts that is M3 (a window, a FROM, a set
    /// operation, a TABLE, VALUES or WITH query): Unsupported, never Ok.
    /// (M2e-12 built `IS JSON`, whose row `json_value(a IS JSON, '$')` was
    /// here: see [`is_json_in_json_forms`].)
    #[test]
    fn unbuilt_json_forms_are_unsupported() {
        for (sql, offset) in [
            ("SELECT json_objectagg(a : b) over ()", 29),
            ("SELECT json_objectagg(a : b) over w", 29),
            ("SELECT json_arrayagg(a) filter (where c) over ()", 41),
            ("SELECT json_array(select 1 from t WINDOW w AS ())", 34),
            ("SELECT json_array(select 1 union select 2)", 27),
            // M3a-4 built `json_array(table t)` and `json_array(values
            // (1))`, which were here; a set operation after them is M3c-1.
            ("SELECT json_array(table t union select 2)", 26),
            ("SELECT json_array(values (1) union select 2)", 29),
            ("SELECT json_array(with x as (select 1) select 1)", 18),
            ("SELECT json_array((select 1) union select 2)", 29),
            ("SELECT json_array((select 1) order by 1)", 29),
            // M2e-11 built JSON_QUERY, JSON_EXISTS and JSON_VALUE, which
            // were here; M3's FROM and OVER in each of their expressions
            // stay unbuilt.
            ("SELECT json_value((select a from t WINDOW w AS ()), '$')", 35),
            ("SELECT json_value(a, (select '$' from t WINDOW w AS ()))", 40),
            (
                "SELECT json_query(a, '$' PASSING (select 1 from t WINDOW w AS ()) AS x)",
                50,
            ),
            (
                "SELECT json_exists(a, '$' DEFAULT f(b) OVER () ON ERROR)",
                39,
            ),
            (
                "SELECT json_value(a, '$' RETURNING int DEFAULT (select 1 from t WINDOW w AS ()) ON EMPTY)",
                64,
            ),
            ("SELECT a BETWEEN json_arrayagg(a) OVER () AND c", 34),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "{sql} must be Unsupported at {offset}: {result:?}"
            );
        }
        // Alone each keyword is a column, as before M2e-10.
        for sql in [
            "SELECT json_object, json_array, json_scalar, json",
            "SELECT json_object.a, json_arrayagg.b",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// `n` levels of `json_object((... + 0) VALUE 1)` around `a`: each
    /// key starts with `(`, and its top node (the `+`) is inside that
    /// parenthesis, so the key is a `c_expr` (the oracle accepts it).
    fn nested_value_keys(n: usize) -> String {
        format!(
            "SELECT {}a{}",
            "json_object((".repeat(n),
            " + 0) VALUE 1)".repeat(n)
        )
    }

    /// The best of seven parses each of `small` and `large`, taken in turn
    /// (so a burst of load on the machine slows both), with the depth bound
    /// lifted, on a thread with room for the nesting; and whether both
    /// parsed.
    fn time_deep(small: String, large: String) -> (std::time::Duration, std::time::Duration, bool) {
        std::thread::Builder::new()
            .stack_size(1 << 30)
            .spawn(move || {
                let opts = ParserOptions {
                    max_depth: 1_000_000,
                };
                let time = |sql: &str| {
                    let started = std::time::Instant::now();
                    let ok = parse_with_options(sql, opts).is_ok();
                    (started.elapsed(), ok)
                };
                let (mut best_small, mut best_large) =
                    (std::time::Duration::MAX, std::time::Duration::MAX);
                let mut ok = true;
                for _ in 0..7 {
                    let (t, o) = time(&small);
                    best_small = best_small.min(t);
                    let (t, p) = time(&large);
                    best_large = best_large.min(t);
                    ok &= o && p;
                }
                (best_small, best_large, ok)
            })
            .expect("spawn")
            .join()
            .expect("the parse thread panicked")
    }

    /// Whether a `VALUE` key is a `c_expr` is decided from what its parse
    /// recorded, in O(1) a key ([`Parser::key_is_c_expr`]): twice the
    /// levels of nested keys take about twice the time, not four times, as
    /// a rescan of each key's tokens would (one scan a level, over all the
    /// levels inside it: 3.86 when it did, M2e-10). The depth bound is
    /// lifted so the nesting, not the bound, sets the size. Timing on a
    /// loaded machine is noisy, so a ratio over the bar is measured again,
    /// up to three times.
    #[test]
    fn value_keys_parse_in_linear_time() {
        let n = 3000;
        let mut ratios = Vec::new();
        for _ in 0..3 {
            let (small, large, ok) = time_deep(nested_value_keys(n), nested_value_keys(2 * n));
            assert!(ok, "the nested keys must parse");
            let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
            println!(
                "VALUE keys: {n} levels {small:?}, {} levels {large:?}, ratio {ratio:.2}",
                2 * n
            );
            if ratio < 3.0 {
                return;
            }
            ratios.push(ratio);
        }
        panic!(
            "{n} against {} levels: ratios {ratios:.2?}, superlinear",
            2 * n
        );
    }

    /// A nesting shape: the text before and after the level inside it, the
    /// height each level adds, and the nesting levels (`(`) each opens.
    pub(super) struct Shape {
        pub name: &'static str,
        open: &'static str,
        close: &'static str,
        height: usize,
        parens: usize,
        /// The form's `(` opens two nesting levels (JSON_ARRAY's query).
        doubled: bool,
        /// The text that ends with the `(` that nests one level deeper in
        /// each level (the FILTER shape's is its call's: the call's `(` is
        /// inside the FILTER `(` of the level outside it).
        mark: &'static str,
    }

    pub(super) const SHAPES: [Shape; 17] = [
        // JsonObjectConstructor over a JsonKeyValue Node.
        Shape {
            name: "object",
            open: "json_object('k' : ",
            close: ")",
            height: 2,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // JsonArrayConstructor over a JsonValueExpr Node.
        Shape {
            name: "array",
            open: "json_array(",
            close: ")",
            height: 2,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // ... over a JsonValueExpr, a SubLink, a SelectStmt and a ResTarget;
        // `json_array(` opens one level and the scalar subquery `(` opens two
        // (frf996 Decision D-c), so each repeat costs 3 nesting levels.
        Shape {
            name: "array-sublink",
            open: "json_array((SELECT ",
            close: "))",
            height: 5,
            parens: 3,
            doubled: false,
            mark: "(",
        },
        // JsonArrayQueryConstructor over a SelectStmt and a ResTarget; its
        // `(` opens two nesting levels.
        Shape {
            name: "array-query",
            open: "json_array(SELECT ",
            close: ")",
            height: 3,
            parens: 2,
            doubled: true,
            mark: "(",
        },
        // A legacy json_object call over its argument.
        Shape {
            name: "legacy",
            open: "json_object(",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // The aggregates: their key, value and JsonValueExpr are no Nodes.
        Shape {
            name: "arrayagg",
            open: "json_arrayagg(",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        Shape {
            name: "objectagg",
            open: "json_objectagg(k : ",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        Shape {
            name: "filter",
            open: "json_arrayagg(a) FILTER (WHERE ",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "json_arrayagg(",
        },
        Shape {
            name: "scalar",
            open: "json_scalar(",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        Shape {
            name: "parse",
            open: "json(",
            close: ")",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // The RETURNING type's modifiers.
        Shape {
            name: "returning",
            open: "json_array(RETURNING t(",
            close: "))",
            height: 1,
            parens: 2,
            doubled: false,
            mark: "(",
        },
        // JSON_VALUE in the context item: its JsonValueExpr is no Node.
        Shape {
            name: "value-context",
            open: "json_value(",
            close: ", '$')",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // JSON_VALUE in a PASSING argument: a JsonArgument Node over it.
        Shape {
            name: "value-passing",
            open: "json_value(a, '$' PASSING ",
            close: " AS x)",
            height: 2,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // JSON_VALUE in DEFAULT ... ON ERROR: its JsonBehavior is no Node.
        Shape {
            name: "value-default",
            open: "json_value(a, '$' DEFAULT ",
            close: " ON ERROR)",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
        // M2e-12: a chain `a IS JSON IS JSON ...`, each a JsonIsPredicate
        // over the one before, built at once: no nesting level (no `(`),
        // so only the height bounds it.
        Shape {
            name: "is-json-chain",
            open: "",
            close: " IS JSON",
            height: 1,
            parens: 0,
            doubled: false,
            mark: " IS",
        },
        // ... `IS NOT JSON`: a NOT over each, two high.
        Shape {
            name: "is-not-json-chain",
            open: "",
            close: " IS NOT JSON OBJECT WITH UNIQUE KEYS",
            height: 2,
            parens: 0,
            doubled: false,
            mark: " IS",
        },
        // `((a IS JSON) IS JSON ...)`: a parenthesis is no node.
        Shape {
            name: "is-json-paren",
            open: "(",
            close: " IS JSON)",
            height: 1,
            parens: 1,
            doubled: false,
            mark: "(",
        },
    ];

    pub(super) fn shape_named(name: &str) -> &'static Shape {
        SHAPES
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("shape {name:?}"))
    }

    /// `n` levels of `shape` around `a`.
    pub(super) fn nested(shape: &Shape, n: usize) -> String {
        let mut sql = String::from("SELECT ");
        sql.push_str(&shape.open.repeat(n));
        sql.push('a');
        sql.push_str(&shape.close.repeat(n));
        sql
    }

    /// The most levels of `shape` that `max_depth` allows: each level adds
    /// its height and opens its parentheses (an IS JSON chain none).
    fn bound(shape: &Shape, max_depth: usize) -> usize {
        let by_parens = max_depth.checked_div(shape.parens).unwrap_or(usize::MAX);
        (max_depth / shape.height).min(by_parens)
    }

    /// The error one level past [`bound`]: RecursionLimit at the `(` past
    /// `max_depth` levels if there is one, else (the height bound) at the
    /// outermost form's keyword, or for `array-sublink` at the node of its
    /// outermost level that goes past; for an IS JSON chain, at the `IS`
    /// of the first predicate past the bound (it is built at once).
    fn past_bound(shape: &Shape, max_depth: usize, n: usize) -> Option<usize> {
        let sql = nested(shape, n);
        if shape.parens == 0 {
            return sql
                .match_indices(shape.mark)
                .nth(bound(shape, max_depth))
                .map(|(i, _)| i + 1);
        }
        if n * shape.parens > max_depth {
            let nth = if shape.name == "array-sublink" {
                (max_depth / 3) * 2 + usize::from(!max_depth.is_multiple_of(3))
            } else if shape.doubled {
                max_depth / 2
            } else {
                max_depth
            };
            return sql
                .match_indices(shape.mark)
                .nth(nth)
                .map(|(i, _)| i + shape.mark.len() - 1);
        }
        (shape.name != "array-sublink").then_some(7)
    }

    /// Each form is one node higher than its tallest child and opens one
    /// nesting level at its `(`: at `max_depth` 1 to 12, [`bound`] levels
    /// parse and one more is RecursionLimit.
    #[test]
    fn nested_json_forms_are_bounded_by_max_depth() {
        for max_depth in 1..=12 {
            let opts = ParserOptions { max_depth };
            for shape in &SHAPES {
                let n = bound(shape, max_depth);
                if n > 0 {
                    let ok = nested(shape, n);
                    assert!(
                        parse_with_options(&ok, opts).is_ok(),
                        "{} x{n} at {max_depth}: {:?}",
                        shape.name,
                        parse_with_options(&ok, opts)
                    );
                }
                let over = nested(shape, n + 1);
                let result = parse_with_options(&over, opts).map(|_| ());
                match past_bound(shape, max_depth, n + 1) {
                    Some(offset) => assert_eq!(
                        result,
                        Err(Error::RecursionLimit {
                            limit: max_depth,
                            offset
                        }),
                        "{} x{} at {max_depth}",
                        shape.name,
                        n + 1
                    ),
                    None => assert!(
                        matches!(result, Err(Error::RecursionLimit { limit, .. }) if limit == max_depth),
                        "{} x{} at {max_depth}: {result:?}",
                        shape.name,
                        n + 1
                    ),
                }
            }
        }
        // The children that count: the key, the RETURNING type's
        // modifiers, the ORDER BY and the FILTER expression; JSON_VALUE's,
        // JSON_QUERY's and JSON_EXISTS's context item, path, PASSING
        // argument (a JsonArgument Node over its value) and DEFAULT
        // expressions.
        for (sql, max_depth) in [
            ("SELECT json_object(a + 1 : 1)", 2),
            ("SELECT json_object(RETURNING t(a + 1 + 1))", 2),
            ("SELECT json_arrayagg(a ORDER BY b)", 1),
            ("SELECT json_arrayagg(a) FILTER (WHERE b + 1)", 1),
            ("SELECT json_objectagg(k : a + 1)", 1),
            ("SELECT json_value(a + 1, '$')", 1),
            ("SELECT json_query(a, '$' || b)", 1),
            ("SELECT json_exists(a, '$' PASSING b AS x)", 1),
            ("SELECT json_value(a, '$' DEFAULT b + 1 ON EMPTY)", 1),
            (
                "SELECT json_query(a, '$' NULL ON EMPTY DEFAULT b + 1 ON ERROR)",
                1,
            ),
            ("SELECT json_value(a, '$' RETURNING t(a + 1 + 1))", 2),
        ] {
            assert_eq!(
                parse_with_options(sql, ParserOptions { max_depth }).map(|_| ()),
                Err(Error::RecursionLimit {
                    limit: max_depth,
                    offset: 7
                }),
                "{sql} at {max_depth}"
            );
            assert!(
                parse_with_options(
                    sql,
                    ParserOptions {
                        max_depth: max_depth + 1
                    }
                )
                .is_ok(),
                "{sql} at {}",
                max_depth + 1
            );
        }
    }

    /// The thread stack of the child: 256 KiB, as parser/mod.rs's.
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that tells [`json_stack_child`] which case to run:
    /// `<shape> <n> [<max_depth>]`.
    const STACK_CASE: &str = "PG_PARSER_JSON_STACK_CASE";

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set,
    /// parse that nesting on a [`SMALL_STACK`] thread (with the given
    /// `max_depth`, else the default), drop the tree there, and print the
    /// outcome. Without it (a normal test run) it does nothing.
    #[test]
    fn json_stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let mut words = case.split(' ');
        let shape = shape_named(words.next().unwrap_or_default());
        let n: usize = words.next().and_then(|w| w.parse().ok()).expect("n");
        let max_depth = words
            .next()
            .and_then(|w| w.parse().ok())
            .unwrap_or(ParserOptions::default().max_depth);
        let sql = nested(shape, n);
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

    /// Parse and drop `case` ([`json_stack_child`]) on a [`SMALL_STACK`]
    /// thread in a child process (this test binary), so a stack overflow,
    /// which aborts the process, is `None` and not the end of the test
    /// run. `Some("Ok")` or the error's `Debug` text.
    fn outcome_in_child(case: &str) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::json::tests::json_stack_child",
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

    /// Each shape at the most levels `max_depth` (256) allows and one
    /// more, and at 10^4 levels, parses and drops on a 256 KiB debug
    /// thread: `Ok` at the bound, RecursionLimit past it, never a stack
    /// overflow.
    #[test]
    fn deep_json_forms_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for shape in &SHAPES {
            let n = bound(shape, max);
            assert_eq!(
                outcome_in_child(&format!("{} {n}", shape.name)).as_deref(),
                Some("Ok"),
                "{} x{n}: overflowed or rejected",
                shape.name
            );
            for over in [n + 1, 10_000] {
                let outcome =
                    outcome_in_child(&format!("{} {over}", shape.name)).unwrap_or_else(|| {
                        panic!("{} x{over}: the child overflowed its stack", shape.name)
                    });
                let want = past_bound(shape, max, over)
                    .map(|offset| format!("{:?}", Error::RecursionLimit { limit: max, offset }));
                match want {
                    Some(want) => assert_eq!(outcome, want, "{} x{over}", shape.name),
                    None => assert!(
                        outcome.starts_with("RecursionLimit { limit: 256,"),
                        "{} x{over}: {outcome}",
                        shape.name
                    ),
                }
            }
        }
    }

    /// Not a check: with `PG_PARSER_JSON_STACK_PROBE` set, print for each
    /// shape the deepest nesting that parses and drops on a
    /// [`SMALL_STACK`] thread with `max_depth` lifted, bisected, one child
    /// process per probe. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_json_stack() {
        if std::env::var("PG_PARSER_JSON_STACK_PROBE").is_err() {
            return;
        }
        for shape in &SHAPES {
            let (mut ok, mut bad) = (1usize, 4096usize);
            while bad - ok > 1 {
                let mid = (ok + bad) / 2;
                match outcome_in_child(&format!("{} {mid} 100000", shape.name)).as_deref() {
                    Some("Ok") => ok = mid,
                    _ => bad = mid,
                }
            }
            println!(
                "PROBE {}: {ok} levels parse and drop on {} KiB, {} B a level, {} B a depth level",
                shape.name,
                SMALL_STACK / 1024,
                SMALL_STACK / ok,
                SMALL_STACK / (ok * shape.parens.max(1))
            );
        }
    }
}
