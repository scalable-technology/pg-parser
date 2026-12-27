//! The `JSON_TABLE` FROM item: gram.y's `json_table`
//! (third_party/postgresql/gram.y line 14131) with
//! `json_table_path_name_opt` (14159), `json_table_column_definition_list`
//! (14164), `json_table_column_definition` (14171), whose `NESTED [PATH]`
//! columns recurse, `path_opt` (14264) and
//! `json_table_column_path_clause_opt` (14270); `table_ref`'s `json_table
//! opt_alias_clause` and `LATERAL_P json_table opt_alias_clause`
//! (parser/from.rs, [`Parser::read_json_table`]) lead here. The SQL/JSON
//! clauses it shares with `JSON_QUERY` (`json_format_clause`,
//! `json_wrapper_behavior`, `json_quotes_clause_opt`, `json_behavior`) are
//! parser/json.rs's readers.
//!
//! Lane: M3c-5.
//!
//! **Built (M3c-5)**, each tree as `dump-ast` prints it (pg_query 6.1.1):
//! `JSON_TABLE '(' json_value_expr ',' a_expr [AS name] [PASSING
//! json_arguments] COLUMNS '(' columns ')' [json_behavior ON ERROR] ')'`, a
//! `JsonTable`: `context_item` a `JsonValueExpr` (`FORMAT JSON [ENCODING
//! name]` or the default format); `pathspec` a `JsonTablePathSpec` whose
//! `string` is a new string `A_Const` at the path's first token (`@5`:
//! `('$')` is at its `(`), `name` the name after `AS`, `name_location` the
//! `AS` (`@6`, -1 with none) and `location` `@5`; `passing` the
//! `JsonArgument`s (`json_value_expr AS ColLabel`); `columns`; `on_error`
//! a `JsonBehavior`; `alias` and `lateral` (set by parser/from.rs);
//! `location` the `JSON_TABLE` keyword. PostgreSQL 17 has no `PLAN`
//! clause: `PLAN` is a syntax error where it would be.
//!
//! Each column (`JsonTableColumn`, `location` its first token) is one of:
//!
//! - `ColId FOR ORDINALITY`: `JTC_FOR_ORDINALITY`, only the name;
//! - `ColId Typename [json_format_clause] [PATH Sconst]
//!   [json_wrapper_behavior] [json_quotes_clause_opt]
//!   [json_behavior_clause_opt]`: `JTC_REGULAR` (the default format) or,
//!   with the format clause, `JTC_FORMATTED`; the path a
//!   `JsonTablePathSpec` at the string (`name_location` -1); the wrapper
//!   and the quotes `UNSPEC` unless given; `on_empty` and `on_error`;
//! - `ColId Typename EXISTS [PATH Sconst] [json_behavior ON ERROR]`:
//!   `JTC_EXISTS`, the default format, wrapper `JSW_NONE`;
//! - `NESTED [PATH] Sconst [AS name] COLUMNS '(' columns ')'`:
//!   `JTC_NESTED`, its own columns, its path `name_location` the name
//!   (`@5`, not the `AS`; -1 with none).
//!
//! gram.y gives NESTED a lower precedence than PATH: after `NESTED`, `PATH`
//! is always `path_opt` (`nested path int` is a syntax error at `int`), a
//! string the NESTED form's path, and any other token makes `nested` the
//! column's name (`nested int`, `nested nested`). A `json_behavior` is
//! `DEFAULT a_expr` or `ERROR`, `NULL`, `TRUE`, `FALSE`, `UNKNOWN`, `EMPTY
//! [ARRAY | OBJECT]` (parser/json.rs), at its first token; a column takes
//! `ON EMPTY` before `ON ERROR`, each once; the table and an EXISTS column
//! only `ON ERROR`. The raw parse takes any behavior there (`EMPTY ON
//! ERROR` on the table, `DEFAULT 1 ON ERROR` on an EXISTS column).
//!
//! **Errors.** gram.y's one action error: the path must be a string
//! `A_Const` ("only string constants are supported in JSON_TABLE path
//! specification" at the path's first token: `1`, `NULL`, `$1`, `'$'::text`,
//! `text '$'`, `b'01'`, `('$')[1]`, `'$' || 'a'`). The action runs when the
//! whole `json_table` is reduced, at its `)`: after any syntax error and
//! any inner action's error inside it (the FORMAT JSON encoding's, byte
//! 0), before its alias is read (`json_table(j, 1 COLUMNS (a int)) x y` is
//! this error, not the syntax error at `y`). Every other rejection is the
//! grammar's, a syntax error at the token, named by the oracle; right after
//! an expression it is the token's ([`Parser::json_table_expr_error`]), or
//! after an operator keyword the expression reader left as a label the
//! token after it (`json_table(j AND, ...` at the `,`).
//!
//! **Depth and height.** JSON_TABLE's `(` opens one nesting level, and
//! each NESTED column one more, at its `NESTED`, closed at its list's `)`;
//! a column's type modifiers' `(` one, as a cast's. Every expression (the
//! context item, the path, a PASSING value, a type modifier, a `DEFAULT`)
//! is one [`Parser::parse_expr`], which bounds its own nesting. Heights
//! ([`Parser::height`]): a `JsonTable` is one higher than its tallest child
//! Node: the context item's expression, the path's `A_Const` (0), a PASSING
//! argument (a `JsonArgument` Node, one higher than its value), a column,
//! the `DEFAULT` expression of its ON ERROR. A column is one higher than
//! its tallest child Node, 0 with none (as a `ColumnDef`): a type modifier,
//! its path's `A_Const`, a `DEFAULT` expression, a NESTED column's columns.
//! `JsonValueExpr`, `JsonTablePathSpec`, `JsonBehavior`, `JsonFormat` and
//! `TypeName` are no Nodes and add nothing. Past `max_depth` a column is
//! [`Error::RecursionLimit`] at its first token (a NESTED one at its
//! `NESTED`) and the table at its keyword.
//!
//! **Stack.** Nothing here recurses but [`Parser::parse_expr`]: the state
//! is on the heap ([`Jt`]), each open NESTED column list too
//! ([`Jt::levels`]), and [`Parser::read_json_table`]'s loop parses each
//! expression. parser/from.rs hands the item to parser/select.rs's loop
//! ([`Parser::read_function_part`], as a function table's function), so an
//! expression in JSON_TABLE recurses from that loop's frame, not from the
//! FROM list's steps. Measured (M3c-5, debug build, aarch64 macOS; the
//! oracle test `json_table::deepest_json_table_nesting_on_a_small_stack`,
//! the depth bound lifted, one child process a probe): 677 NESTED columns
//! in one another parse and drop on a 256 KiB thread, with and without
//! PATH and with a path name and sibling columns (387 bytes a level, the
//! drop's only); 130 levels of a scalar subquery around a JSON_TABLE in
//! its context item, a PASSING value, a column's `DEFAULT` and the table's
//! `DEFAULT ... ON ERROR` (2016 bytes a repeat of three levels, 672 a
//! level). Each is under the 1000 bytes a `max_depth` level may cost
//! (decision D-c). The bound stops them first: 255 NESTED columns (the
//! table's `(` is a level) and 85 subquery repeats at `max_depth` 256
//! (`json_table::nested_columns_on_a_small_stack`,
//! `json_table::subqueries_through_json_table_on_a_small_stack`). Read
//! from parser/from.rs's steps instead, a subquery repeat cost 6553 bytes.

use super::expr::{ends_expression, starts_no_expression};
use super::json::{default_format, value_expr};
use super::names::{is_col_id, is_col_label};
use super::select::SELECT_CLAUSES;
use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, JsonArgument, JsonBehavior, JsonBehaviorType, JsonQuotes, JsonTable,
    JsonTableColumn, JsonTableColumnType, JsonTablePathSpec, JsonValueExpr, JsonWrapper, Node,
    String as PgString, Token as PgToken, TypeName,
};

/// The `BARE_LABEL` operator keywords the expression reader leaves unread
/// as a target's label when a target could end right after them
/// (parser/operators.rs, `label_follows`: before `,`, `;`, a SELECT clause
/// or the end). Inside JSON_TABLE no label is possible, so such a keyword
/// is the operator, and the token after it starts no operand: the oracle's
/// error is at that token (`json_table(j AND, ...` at the `,`).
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

/// The keywords that may continue an `a_expr`, so the expression reader
/// may stop at one without an error of its own: the [`LABEL_OPERATORS`],
/// `ISNULL`, `NOTNULL`, `OPERATOR`, `NOT_LA`, and the suffixes `OVER`,
/// `FILTER`, `WITHIN` and `OVERLAPS` (parser/special.rs's list after a
/// CASE part). Every other keyword right after an expression is the
/// oracle's syntax error at it (correct prefix property, parser/expr.rs).
const CONTINUING_KEYWORDS: [PgToken; 18] = [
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
    PgToken::Over,
    PgToken::Filter,
    PgToken::Within,
    PgToken::Overlaps,
];

/// gram.y's action error for a path that is no string `A_Const`.
const PATH_NOT_CONSTANT: &str =
    "only string constants are supported in JSON_TABLE path specification";

/// Whether `token` is an `SCONST` (`Sconst`): `'...'`, `E'...'`, a
/// dollar-quoted string or `U&'...'`.
fn is_sconst(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString
            | TokenKind::UnicodeStringLiteral
    )
}

/// The string of the path `path` if it is a string `A_Const` (gram.y's
/// action: `IsA($5, A_Const)` with a `T_String` value), taken out. Off the
/// recursion: a `Node` is large.
#[inline(never)]
fn path_constant(mut path: Box<Node>) -> Option<String> {
    match path.node.as_mut() {
        Some(node::Node::AConst(AConst {
            val: Some(a_const::Val::Sval(PgString { sval })),
            ..
        })) => Some(std::mem::take(sval)),
        _ => None,
    }
}

/// `makeStringConst(sval, location)`.
fn string_const(sval: String, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Sval(PgString { sval })),
        })),
    })
}

/// `makeJsonTablePathSpec(string, name, location, name_location)`.
fn path_spec(
    sval: String,
    name: String,
    location: i32,
    name_location: i32,
) -> Box<JsonTablePathSpec> {
    Box::new(JsonTablePathSpec {
        string: Some(string_const(sval, location)),
        name,
        name_location,
        location,
    })
}

/// A column with `makeNode`'s defaults: the wrapper and the quotes
/// `UNSPEC`, no format, no path. Built on the heap, off the recursion.
#[inline(never)]
fn column(coltype: JsonTableColumnType, name: String, location: i32) -> Box<JsonTableColumn> {
    Box::new(JsonTableColumn {
        coltype: coltype.into(),
        name,
        wrapper: JsonWrapper::JswUnspec.into(),
        quotes: JsonQuotes::JsQuotesUnspec.into(),
        location,
        ..JsonTableColumn::default()
    })
}

/// Push `column` into `columns` as a `Node`. Off the recursion: a `Node`
/// is large, and a debug build keeps a slot for each one a frame builds.
#[inline(never)]
fn push_column(columns: &mut Vec<Node>, column: Box<JsonTableColumn>) {
    columns.push(Node {
        node: Some(node::Node::JsonTableColumn(column)),
    });
}

/// Push a PASSING argument (`json_value_expr AS ColLabel`) into `passing`.
/// Off the recursion, as [`push_column`].
#[inline(never)]
fn push_argument(passing: &mut Vec<Node>, value: Box<JsonValueExpr>, name: String) {
    passing.push(Node {
        node: Some(node::Node::JsonArgument(Box::new(JsonArgument {
            val: Some(value),
            name,
        }))),
    });
}

/// The `JsonTable` item `table` as a `Node` (parser/from.rs). Off the
/// recursion, as [`push_column`].
#[inline(never)]
pub(super) fn json_table_node(table: Box<JsonTable>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::JsonTable(table)),
    })
}

/// The `json_behavior ON EMPTY` and `json_behavior ON ERROR` clauses of a
/// column or the table, and the height of their tallest `DEFAULT`.
#[derive(Default)]
struct Behaviors {
    on_empty: Option<Box<JsonBehavior>>,
    on_error: Option<Box<JsonBehavior>>,
    height: Option<usize>,
    /// `ON EMPTY` may come (a regular column's `json_behavior_clause_opt`;
    /// not an EXISTS column's or the table's `json_on_error_clause_opt`).
    empty: bool,
    /// The location of the `DEFAULT` whose expression is being parsed.
    default_at: i32,
}

/// The expression [`Parser::read_json_table`] parses next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// The context item's `a_expr` (a `json_value_expr`).
    Context,
    /// The path's `a_expr`.
    Path,
    /// A PASSING argument's `a_expr` (a `json_value_expr`).
    Passing,
    /// A type modifier of the column being read.
    Typmod,
    /// The `a_expr` of a `DEFAULT` behavior (a column's or the table's).
    Default,
}

/// Where [`Parser::json_table_read`] is between expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// A column starts at the cursor.
    Column,
    /// After the column's type: its clauses.
    Clauses,
    /// The behaviors of the column being read, or (no list open) the
    /// table's.
    Behaviors,
    /// After a column: `,` or the list's `)`.
    AfterColumn,
}

/// An open column list: the table's, or a NESTED column's.
struct Level {
    /// The NESTED column (its columns are the list) and the token index of
    /// its `NESTED`; `None` for the table's list.
    nested: Option<(Box<JsonTableColumn>, usize)>,
    /// The height of its tallest column.
    tallest: usize,
}

/// The column being read, when it is no NESTED one.
struct Column {
    col: Box<JsonTableColumn>,
    /// The token index of its name.
    first: usize,
    /// Its type while its modifiers are read.
    type_name: Option<Box<TypeName>>,
    exists: bool,
    /// The height of its tallest child Node, if it has one.
    children: Option<usize>,
}

/// The JSON_TABLE [`Parser::read_json_table`] reads. On the heap: the
/// frame that holds it is on the recursion.
struct Jt {
    table: Box<JsonTable>,
    /// The token index of the keyword: where RecursionLimit is.
    keyword: usize,
    stage: Stage,
    /// The expression being parsed.
    slot: Slot,
    /// The height of the table's tallest child Node so far.
    tallest: usize,
    /// The byte offset of the path's first token (gram.y's `@5`), and its
    /// string if it is a string `A_Const`.
    path_at: usize,
    path: Option<String>,
    path_name: String,
    path_name_location: i32,
    /// The open column lists, the table's first.
    levels: Vec<Level>,
    column: Option<Column>,
    behaviors: Behaviors,
    /// An expression is parsed next.
    more: bool,
    /// The error that ended the table, if any.
    error: Option<Error>,
}

/// The larger of two optional heights.
fn taller(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

impl Jt {
    /// The list a column read now goes into: the innermost open NESTED
    /// column's, or the table's.
    fn list(&mut self) -> &mut Vec<Node> {
        match self.levels.last_mut() {
            Some(Level {
                nested: Some((col, _)),
                ..
            }) => &mut col.columns,
            _ => &mut self.table.columns,
        }
    }
}

impl Parser<'_> {
    /// gram.y's `json_table` at the cursor, its `JSON_TABLE` keyword before
    /// `(` (parser/from.rs checked both), up to and past its `)`, `lateral`
    /// after `LATERAL`: the `JsonTable` (no alias yet) and its height. The
    /// path's action error comes last, at the `)`.
    ///
    /// **Stack.** One level is this frame and one [`Parser::parse_expr`]:
    /// the state is on the heap ([`Jt`]), NESTED column lists too
    /// ([`Jt::levels`]); [`Parser::json_table_after`] and
    /// [`Parser::json_table_read`] read the rest, never on the recursion.
    #[inline(never)]
    pub(super) fn read_json_table(&mut self, lateral: bool) -> Result<(Box<JsonTable>, usize)> {
        let mut jt = self.open_json_table(lateral);
        while jt.more {
            let expr = self.parse_expr();
            self.push_json_table_expr(&mut jt, expr);
        }
        self.finish_json_table(jt)
    }

    /// Keep the expression [`Parser::parse_expr`] returned, or its error,
    /// and read on ([`Parser::json_table_after`]); an error ends the table
    /// ([`Jt::error`]).
    #[inline(never)]
    fn push_json_table_expr(&mut self, jt: &mut Jt, expr: Result<Box<Node>>) {
        let more = expr.and_then(|expr| self.json_table_after(jt, expr));
        match more {
            Ok(more) => jt.more = more,
            Err(e) => {
                jt.error = Some(e);
                jt.more = false;
            }
        }
    }

    /// The state of the JSON_TABLE at the cursor, its `JSON_TABLE (` read
    /// ([`Parser::start_json_table`]), or the error that ends it.
    #[inline(never)]
    fn open_json_table(&mut self, lateral: bool) -> Box<Jt> {
        let mut jt = Box::new(Jt {
            table: Box::new(JsonTable {
                lateral,
                ..JsonTable::default()
            }),
            keyword: self.pos,
            stage: Stage::Column,
            slot: Slot::Context,
            tallest: 0,
            path_at: 0,
            path: None,
            path_name: String::new(),
            path_name_location: -1,
            levels: Vec::new(),
            column: None,
            behaviors: Behaviors::default(),
            more: true,
            error: None,
        });
        if let Err(e) = self.start_json_table(&mut jt) {
            jt.error = Some(e);
            jt.more = false;
        }
        jt
    }

    /// `JSON_TABLE (` at the cursor, read, one nesting level at the `(`;
    /// the context item's expression next.
    fn start_json_table(&mut self, jt: &mut Jt) -> Result<()> {
        let Some(keyword) = self.peek() else {
            return Err(internal(self.sql.len(), "no JSON_TABLE at the cursor"));
        };
        jt.table.location = offset_i32(keyword.span.start)?;
        self.bump();
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(internal(self.sql.len(), "JSON_TABLE without '('"));
        };
        self.enter(open)?;
        self.bump();
        self.json_table_slot(jt, Slot::Context)?;
        Ok(())
    }

    /// An expression of `slot` must start at the cursor: a syntax error at
    /// a token that starts none (`json_table(, ...`, `PASSING COLUMNS`,
    /// `DEFAULT )`), and at `ALL`, `DISTINCT`, `VARIADIC`, `ORDER`.
    fn json_table_slot(&self, jt: &mut Jt, slot: Slot) -> Result<bool> {
        let token = self.peek();
        if starts_no_expression(token) {
            return Err(self.syntax(token));
        }
        self.expect_expression_start()?;
        jt.slot = slot;
        Ok(true)
    }

    /// The expression `expr` of [`Jt::slot`] (its height is
    /// [`Parser::height`]) and what follows it, read on to the next
    /// expression (`true`) or past the table's `)` (`false`).
    #[inline(never)]
    fn json_table_after(&mut self, jt: &mut Jt, expr: Box<Node>) -> Result<bool> {
        let height = self.height;
        match jt.slot {
            Slot::Context => {
                jt.tallest = jt.tallest.max(height);
                let (format, formatted) = self.optional_json_format()?;
                jt.table.context_item = Some(value_expr(expr, format));
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => self.bump(),
                    t if formatted => return Err(self.syntax(t)),
                    _ => return Err(self.json_table_expr_error()),
                }
                jt.path_at = self.peek().map_or(self.sql.len(), |t| t.span.start);
                return self.json_table_slot(jt, Slot::Path);
            }
            Slot::Path => {
                jt.path = path_constant(expr);
                if let Some(t) = self.peek().filter(|t| is_keyword(t, PgToken::As)) {
                    jt.path_name_location = offset_i32(t.span.start)?;
                    self.bump();
                    jt.path_name = self.json_table_name()?;
                } else if !self.at_keyword_of(&[PgToken::Passing, PgToken::Columns]) {
                    return Err(self.json_table_expr_error());
                }
                if self.eat_keyword(PgToken::Passing) {
                    return self.json_table_slot(jt, Slot::Passing);
                }
                self.open_json_table_columns(jt)?;
            }
            Slot::Passing => {
                jt.tallest = jt.tallest.max(height + 1);
                let (format, formatted) = self.optional_json_format()?;
                match self.peek() {
                    Some(t) if is_keyword(t, PgToken::As) => self.bump(),
                    t if formatted => return Err(self.syntax(t)),
                    _ => return Err(self.json_table_expr_error()),
                }
                let name = match self.peek() {
                    Some(t) if is_col_label(&t.kind) => self.take_name(t)?,
                    t => return Err(self.syntax(t)),
                };
                push_argument(&mut jt.table.passing, value_expr(expr, format), name);
                if self.eat_kind(TokenKind::Comma) {
                    return self.json_table_slot(jt, Slot::Passing);
                }
                self.open_json_table_columns(jt)?;
            }
            Slot::Typmod => {
                let Some(column) = jt.column.as_mut() else {
                    return Err(internal(self.sql.len(), "a type modifier lost its column"));
                };
                let Some(type_name) = column.type_name.as_mut() else {
                    return Err(internal(self.sql.len(), "a type modifier lost its type"));
                };
                type_name.typmods.push(*expr);
                column.children = taller(column.children, Some(height));
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => {
                        self.bump();
                        return Ok(true);
                    }
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        self.leave();
                        self.finish_json_table_type(jt)?;
                    }
                    // An `expr_list`: no `ORDER BY` (parser/ddl's
                    // `parse_type_modifiers`).
                    Some(t) if is_keyword(t, PgToken::Order) => return Err(self.syntax(Some(t))),
                    t => return Err(self.after_type_modifier(t, false)),
                }
            }
            Slot::Default => {
                jt.behaviors.height = taller(jt.behaviors.height, Some(height));
                if !self.peek().is_some_and(|t| is_keyword(t, PgToken::On)) {
                    return Err(self.json_table_expr_error());
                }
                let location = jt.behaviors.default_at;
                self.place_behavior(
                    &mut jt.behaviors,
                    JsonBehaviorType::JsonBehaviorDefault,
                    Some(expr),
                    location,
                )?;
            }
        }
        self.json_table_read(jt)
    }

    /// `COLUMNS '('` at the cursor: the table's column list opens.
    fn open_json_table_columns(&mut self, jt: &mut Jt) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Columns) => self.bump(),
            t => return Err(self.syntax(t)),
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::LParen => self.bump(),
            t => return Err(self.syntax(t)),
        }
        jt.levels.push(Level {
            nested: None,
            tallest: 0,
        });
        jt.stage = Stage::Column;
        Ok(())
    }

    /// Read on from [`Jt::stage`] to the next expression (`true`, its slot
    /// in [`Jt::slot`]) or past the table's `)` (`false`).
    fn json_table_read(&mut self, jt: &mut Jt) -> Result<bool> {
        loop {
            match jt.stage {
                Stage::Column if self.at_nested_column() => self.open_nested_column(jt)?,
                Stage::Column => {
                    if self.json_table_column(jt)? {
                        return Ok(true);
                    }
                }
                Stage::Clauses => self.json_table_clauses(jt)?,
                Stage::Behaviors => {
                    if let Some(more) = self.json_table_behavior(jt)? {
                        return Ok(more);
                    }
                }
                Stage::AfterColumn => self.after_json_table_column(jt)?,
            }
        }
    }

    /// Whether a NESTED column starts at the cursor: `NESTED` and `PATH`
    /// (which gram.y always shifts: NESTED is below PATH) or a string;
    /// after any other token `nested` is a column's name.
    fn at_nested_column(&self) -> bool {
        self.peek().is_some_and(|t| is_keyword(t, PgToken::Nested))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| is_keyword(t, PgToken::Path) || is_sconst(t))
    }

    /// `NESTED path_opt Sconst [AS name] COLUMNS '('` at the cursor: a
    /// `JTC_NESTED` column whose list opens, one nesting level at its
    /// `NESTED` ([`Jt::levels`]: no recursion).
    fn open_nested_column(&mut self, jt: &mut Jt) -> Result<()> {
        let Some(nested) = self.peek() else {
            return Err(internal(self.sql.len(), "no NESTED at the cursor"));
        };
        self.enter(nested)?;
        let at = self.pos;
        let location = offset_i32(nested.span.start)?;
        self.bump();
        self.eat_keyword(PgToken::Path);
        let (sval, string_at) = self.parse_sconst()?;
        let mut name = String::new();
        let mut name_location = -1;
        if self.eat_keyword(PgToken::As) {
            name_location = self.cursor_location()?;
            name = self.json_table_name()?;
        }
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Columns) => self.bump(),
            t => return Err(self.syntax(t)),
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::LParen => self.bump(),
            t => return Err(self.syntax(t)),
        }
        let mut col = column(JsonTableColumnType::JtcNested, String::new(), location);
        col.pathspec = Some(path_spec(sval, name, string_at, name_location));
        jt.levels.push(Level {
            nested: Some((col, at)),
            tallest: 0,
        });
        Ok(())
    }

    /// A column that is no NESTED one, at the cursor: `ColId FOR
    /// ORDINALITY` (read whole), or `ColId Typename`, read up to its first
    /// type modifier (`true`: [`Slot::Typmod`] next) or whole.
    fn json_table_column(&mut self, jt: &mut Jt) -> Result<bool> {
        let first = match self.peek() {
            Some(t) if is_col_id(&t.kind) => t,
            t => return Err(self.syntax(t)),
        };
        let at = self.pos;
        let location = offset_i32(first.span.start)?;
        let name = self.take_name(first)?;
        if self.eat_keyword(PgToken::For) {
            match self.peek() {
                Some(t) if is_keyword(t, PgToken::Ordinality) => self.bump(),
                t => return Err(self.syntax(t)),
            }
            let col = column(JsonTableColumnType::JtcForOrdinality, name, location);
            push_column(jt.list(), col);
            jt.stage = Stage::AfterColumn;
            return Ok(false);
        }
        let (type_name, modifiers) = self.parse_type_name()?;
        jt.column = Some(Column {
            col: column(JsonTableColumnType::JtcRegular, name, location),
            first: at,
            type_name: Some(type_name),
            exists: false,
            children: None,
        });
        if let Some(open) = self
            .peek()
            .filter(|t| modifiers && t.kind == TokenKind::LParen)
        {
            // `opt_type_modifiers: '(' expr_list ')'`, one nesting level.
            self.enter(open)?;
            self.bump();
            jt.slot = Slot::Typmod;
            return Ok(true);
        }
        self.finish_json_table_type(jt)?;
        Ok(false)
    }

    /// The column's type, its modifiers read: its array bounds, and its
    /// clauses next.
    fn finish_json_table_type(&mut self, jt: &mut Jt) -> Result<()> {
        let bounds = self.parse_array_bounds()?;
        let Some(column) = jt.column.as_mut() else {
            return Err(internal(self.sql.len(), "a type lost its column"));
        };
        let Some(mut type_name) = column.type_name.take() else {
            return Err(internal(self.sql.len(), "a column lost its type"));
        };
        type_name.array_bounds = bounds;
        column.col.type_name = Some(*type_name);
        jt.stage = Stage::Clauses;
        Ok(())
    }

    /// The clauses after a column's type: `EXISTS [PATH Sconst]`, or
    /// `[json_format_clause] [PATH Sconst] [json_wrapper_behavior]
    /// [json_quotes_clause_opt]`; its behaviors next.
    fn json_table_clauses(&mut self, jt: &mut Jt) -> Result<()> {
        let Some(column) = jt.column.as_mut() else {
            return Err(internal(self.sql.len(), "clauses with no column"));
        };
        let col = &mut column.col;
        column.exists = self.eat_keyword(PgToken::Exists);
        let (format, formatted) = if column.exists {
            (default_format(), false)
        } else {
            self.optional_json_format()?
        };
        let coltype = match (column.exists, formatted) {
            (true, _) => JsonTableColumnType::JtcExists,
            (false, true) => JsonTableColumnType::JtcFormatted,
            (false, false) => JsonTableColumnType::JtcRegular,
        };
        col.coltype = coltype.into();
        col.format = Some(format);
        if self.eat_keyword(PgToken::Path) {
            let (sval, at) = self.parse_sconst()?;
            col.pathspec = Some(path_spec(sval, String::new(), at, -1));
            column.children = taller(column.children, Some(0));
        }
        if column.exists {
            col.wrapper = JsonWrapper::JswNone.into();
        } else {
            if self.at_keyword_of(&[PgToken::With, PgToken::Without]) {
                col.wrapper = self.read_wrapper()?.into();
            }
            if self.at_keyword_of(&[PgToken::Keep, PgToken::Omit]) {
                let keep = self.peek().is_some_and(|t| is_keyword(t, PgToken::Keep));
                self.read_quotes()?;
                col.quotes = if keep {
                    JsonQuotes::JsQuotesKeep
                } else {
                    JsonQuotes::JsQuotesOmit
                }
                .into();
            }
        }
        jt.behaviors = Behaviors {
            empty: !column.exists,
            ..Behaviors::default()
        };
        jt.stage = Stage::Behaviors;
        Ok(())
    }

    /// One behavior of the column being read (or of the table, with no
    /// column list open) at the cursor: a `DEFAULT`, whose expression is
    /// next (`Some(true)`), or a `json_behavior_type`, read (`None`, read
    /// on). With none (or after `ON ERROR`) the column is whole, or the
    /// table at its `)` (`Some(false)`).
    fn json_table_behavior(&mut self, jt: &mut Jt) -> Result<Option<bool>> {
        if jt.behaviors.on_error.is_none() {
            if let Some(t) = self.peek() {
                let location = offset_i32(t.span.start)?;
                if is_keyword(t, PgToken::Default) {
                    jt.behaviors.default_at = location;
                    self.bump();
                    return self.json_table_slot(jt, Slot::Default).map(Some);
                }
                if let Some(btype) = self.read_behavior_type()? {
                    self.place_behavior(&mut jt.behaviors, btype, None, location)?;
                    return Ok(None);
                }
            }
        }
        if jt.column.is_some() {
            self.finish_json_table_column(jt)?;
            return Ok(None);
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => self.bump(),
            t => return Err(self.syntax(t)),
        }
        self.leave();
        Ok(Some(false))
    }

    /// The behavior `btype` (its `DEFAULT` expression `expr`) at
    /// `location`, then `ON EMPTY` (where `behaviors` take it, first and
    /// once) or `ON ERROR`.
    fn place_behavior(
        &mut self,
        behaviors: &mut Behaviors,
        btype: JsonBehaviorType,
        expr: Option<Box<Node>>,
        location: i32,
    ) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::On) => self.bump(),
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
                if behaviors.empty
                    && behaviors.on_empty.is_none()
                    && is_keyword(t, PgToken::EmptyP) =>
            {
                self.bump();
                behaviors.on_empty = behavior;
            }
            Some(t) if is_keyword(t, PgToken::ErrorP) => {
                self.bump();
                behaviors.on_error = behavior;
            }
            t => return Err(self.syntax(t)),
        }
        Ok(())
    }

    /// The column being read is whole: its behaviors, the height bound, and
    /// into its list.
    fn finish_json_table_column(&mut self, jt: &mut Jt) -> Result<()> {
        let Some(mut column) = jt.column.take() else {
            return Err(internal(self.sql.len(), "no column to finish"));
        };
        let behaviors = std::mem::take(&mut jt.behaviors);
        column.col.on_empty = behaviors.on_empty;
        column.col.on_error = behaviors.on_error;
        let height = taller(column.children, behaviors.height).map_or(0, |h| h + 1);
        if height > self.max_depth {
            return Err(self.limit_at(column.first));
        }
        push_column(jt.list(), column.col);
        if let Some(level) = jt.levels.last_mut() {
            level.tallest = level.tallest.max(height);
        }
        jt.stage = Stage::AfterColumn;
        Ok(())
    }

    /// After a column: `,` and the next column, or the `)` of the innermost
    /// list. A NESTED column's `)` closes its level (one higher than its
    /// tallest column, and its path's `A_Const`), and it goes into the
    /// list around it; the table's `)` leads to the table's ON ERROR.
    fn after_json_table_column(&mut self, jt: &mut Jt) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                jt.stage = Stage::Column;
                return Ok(());
            }
            Some(t) if t.kind == TokenKind::RParen => self.bump(),
            t => return Err(self.syntax(t)),
        }
        match jt.levels.pop() {
            Some(Level {
                nested: Some((col, at)),
                tallest,
            }) => {
                self.leave();
                let height = tallest + 1;
                if height > self.max_depth {
                    return Err(self.limit_at(at));
                }
                push_column(jt.list(), col);
                if let Some(level) = jt.levels.last_mut() {
                    level.tallest = level.tallest.max(height);
                }
            }
            Some(Level {
                nested: None,
                tallest,
            }) => {
                jt.tallest = jt.tallest.max(tallest);
                jt.behaviors = Behaviors::default();
                jt.stage = Stage::Behaviors;
            }
            None => return Err(internal(self.sql.len(), "a column list closed twice")),
        }
        Ok(())
    }

    /// The table is read: the path's action, the height bound.
    #[inline(never)]
    fn finish_json_table(&mut self, mut jt: Box<Jt>) -> Result<(Box<JsonTable>, usize)> {
        if let Some(e) = jt.error.take() {
            return Err(e);
        }
        let Some(sval) = jt.path.take() else {
            return Err(Error::Syntax {
                message: PATH_NOT_CONSTANT.into(),
                offset: jt.path_at,
            });
        };
        let name = std::mem::take(&mut jt.path_name);
        jt.table.pathspec = Some(path_spec(
            sval,
            name,
            offset_i32(jt.path_at)?,
            jt.path_name_location,
        ));
        let behaviors = std::mem::take(&mut jt.behaviors);
        jt.table.on_error = behaviors.on_error;
        let height = jt.tallest.max(behaviors.height.unwrap_or(0)) + 1;
        if height > self.max_depth {
            return Err(self.limit_at(jt.keyword));
        }
        Ok((jt.table, height))
    }

    /// [`Error::RecursionLimit`] at the token at index `at`.
    #[cold]
    fn limit_at(&self, at: usize) -> Error {
        Error::RecursionLimit {
            limit: self.max_depth,
            offset: self.tokens.get(at).map_or(self.sql.len(), |t| t.span.start),
        }
    }

    /// Whether the cursor is at one of `ids`.
    fn at_keyword_of(&self, ids: &[PgToken]) -> bool {
        self.peek()
            .is_some_and(|t| ids.iter().any(|&id| is_keyword(t, id)))
    }

    /// The `name` (a `ColId`) at the cursor, read; else a syntax error at
    /// it (`AS select`, the end).
    fn json_table_name(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_col_id(&t.kind) => self.take_name(t),
            t => Err(self.syntax(t)),
        }
    }

    /// The error at the cursor right after an expression of JSON_TABLE (the
    /// context item, the path, a PASSING value, a `DEFAULT`), where none of
    /// the tokens the rule takes there is: a syntax error at `,`, `)`,
    /// `;`, `]`, a token [`ends_expression`] names, and any keyword but
    /// the [`CONTINUING_KEYWORDS`]; at the token after a
    /// [`LABEL_OPERATORS`] keyword the expression reader left as a label,
    /// and after an `OPERATOR` with no `(`. Anything else may go on with an
    /// expression in grammar not built: Unsupported.
    #[cold]
    #[inline(never)]
    fn json_table_expr_error(&self) -> Error {
        let Some(token) = self.peek() else {
            return self.syntax(None);
        };
        if matches!(
            token.kind,
            TokenKind::Semicolon | TokenKind::Comma | TokenKind::RParen | TokenKind::RBracket
        ) || ends_expression(token)
        {
            return self.syntax(Some(token));
        }
        let TokenKind::Keyword { token: id, .. } = token.kind else {
            return self.unsupported(token, "token in JSON_TABLE");
        };
        let next = self.tokens.get(self.pos + 1);
        let label_follows = next.is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || matches!(t.kind, TokenKind::Keyword { token: id, .. } if SELECT_CLAUSES.contains(&id))
        });
        if label_follows && LABEL_OPERATORS.contains(&id) {
            return self.syntax(next);
        }
        if id == PgToken::Operator && !next.is_some_and(|t| t.kind == TokenKind::LParen) {
            return self.syntax(next);
        }
        if !CONTINUING_KEYWORDS.contains(&id) {
            return self.syntax(Some(token));
        }
        self.unsupported(token, "token in JSON_TABLE")
    }
}
