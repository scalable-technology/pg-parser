//! Type names (`gram.y`'s `Typename`), the postfix cast
//! `a_expr TYPECAST Typename`, `CAST(a_expr AS Typename)` and the typed
//! literals of `AexprConst` (`text 'x'`, `INTERVAL '1' DAY`, `N'x'`,
//! `a.b(1) $1`: [`Parser::parse_typed_literal`]). The typed-literal reader
//! also reads a function call's name and arguments (with their `DISTINCT`,
//! `VARIADIC`, named arguments and `ORDER BY`, M2e-3), and hands the call
//! and its clauses to parser/func.rs (M2e-2).
//!
//! Built here (vendored `third_party/postgresql/gram.y`, REL_17_4; the
//! libpg_query patches do not touch these rules):
//!
//! - `GenericType`: `type_function_name [attrs] [opt_type_modifiers]`, a
//!   qualified name with `(expr_list)` modifiers (`a.b(1, $1)`);
//! - `Numeric`: `INT`, `INTEGER`, `SMALLINT`, `BIGINT`, `REAL`,
//!   `FLOAT [(p)]`, `DOUBLE PRECISION`, `DECIMAL`, `DEC`, `NUMERIC` (each of
//!   the last three with `opt_type_modifiers`), `BOOLEAN`;
//! - `Bit`: `BIT [VARYING] [(expr_list)]`;
//! - `Character`: `CHARACTER`, `CHAR`, `NATIONAL CHARACTER`,
//!   `NATIONAL CHAR` and `NCHAR`, each `[VARYING]`, and `VARCHAR`, each
//!   `[(Iconst)]`;
//! - `ConstDatetime`: `TIME` and `TIMESTAMP`, each `[(Iconst)]` then
//!   `opt_timezone` (`WITH_LA TIME ZONE`, `WITHOUT_LA TIME ZONE`, nothing);
//! - `ConstInterval`: `INTERVAL '(' Iconst ')'`, or `INTERVAL` then
//!   `opt_interval` (one field, or `X TO Y`, `SECOND [(Iconst)]` last);
//! - `JsonType`: `JSON`;
//! - `SETOF` before any of them (`Typename`);
//! - `opt_array_bounds` (`[]`, `[n]`, repeated), `ARRAY` and `ARRAY[n]`.
//!
//! gram.y has `%expect 0`, and no precedence names `TO`, the interval
//! fields, `WITH_LA`, `WITHOUT_LA`, `TIME` or `ZONE`. So once a rule above
//! can shift one of them it always does, whatever the type's context, and
//! the token after it is checked here: `interval year to day`,
//! `time with ordinality` and `interval second()` are syntax errors in any
//! statement.
//!
//! **Which keywords start a type.** Every token that can start a `Typename`
//! is IDENT, an `unreserved_keyword` or a `type_func_name_keyword`
//! (`GenericType`), or one of the col_name keywords that the rules above,
//! `ConstDatetime`, `ConstInterval`, `JsonType` and `SETOF` name. Any other
//! token is a syntax error at that token. The keyword sweep
//! (`crates/pg-parser-oracle/tests/keyword_contexts.rs`, `SELECT 'x'::kw`)
//! checks this for all 491 keywords against the oracle. An `_LA` token is
//! never a name ([`is_type_function_name`] and [`is_col_label`] reject it):
//! the oracle rejects `SELECT 1::nulls first` and `SELECT 1::a.with time`.

use super::expr::{class, ends_expression, Class};
use super::func::{Call, CallClauses};
use super::indirection::{is_star, Indirection};
use super::names::{is_col_label, is_type_function_name};
use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, Integer, Node, String as PgString, Token as PgToken, TypeCast, TypeName,
};
use crate::values::numbers::{self, ConstValue};

/// A `String` node.
fn string_node(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

/// `makeIntConst(ival, location)`: an integer `AConst`.
fn int_const(ival: i32, location: i32) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        })),
    }
}

/// `INTERVAL_MASK(field)`: `1 << field`, with the field numbers of
/// PostgreSQL's `datetime.h` (`MONTH` 1, `YEAR` 2, `DAY` 3, `HOUR` 10,
/// `MINUTE` 11, `SECOND` 12). The oracle prints these values for
/// `SELECT NULL::interval <field>`.
const MONTH: i32 = 1 << 1;
const YEAR: i32 = 1 << 2;
const DAY: i32 = 1 << 3;
const HOUR: i32 = 1 << 10;
const MINUTE: i32 = 1 << 11;
const SECOND: i32 = 1 << 12;

/// `INTERVAL_FULL_RANGE` (`0x7FFF`), the range typmod of `INTERVAL(p)`.
const INTERVAL_FULL_RANGE: i32 = 0x7FFF;

/// `opt_interval`'s single fields and their typmods.
const INTERVAL_FIELDS: [(PgToken, i32); 6] = [
    (PgToken::YearP, YEAR),
    (PgToken::MonthP, MONTH),
    (PgToken::DayP, DAY),
    (PgToken::HourP, HOUR),
    (PgToken::MinuteP, MINUTE),
    (PgToken::SecondP, SECOND),
];

/// `opt_interval`'s `X TO Y` forms and their typmods, in gram.y order.
const INTERVAL_RANGES: [(PgToken, PgToken, i32); 7] = [
    (PgToken::YearP, PgToken::MonthP, YEAR | MONTH),
    (PgToken::DayP, PgToken::HourP, DAY | HOUR),
    (PgToken::DayP, PgToken::MinuteP, DAY | HOUR | MINUTE),
    (
        PgToken::DayP,
        PgToken::SecondP,
        DAY | HOUR | MINUTE | SECOND,
    ),
    (PgToken::HourP, PgToken::MinuteP, HOUR | MINUTE),
    (PgToken::HourP, PgToken::SecondP, HOUR | MINUTE | SECOND),
    (PgToken::MinuteP, PgToken::SecondP, MINUTE | SECOND),
];

/// The keyword id of `token`, if it is a keyword.
fn keyword_id(token: &Token) -> Option<PgToken> {
    match token.kind {
        TokenKind::Keyword { token, .. } => Some(token),
        _ => None,
    }
}

/// `makeTypeNameFromNameList(names)` with `typmods` and `location`.
/// (`makeTypeName` is the one-name case; both set `typemod` to -1.)
fn type_name(names: Vec<Node>, typmods: Vec<Node>, location: i32) -> Box<TypeName> {
    Box::new(TypeName {
        names,
        typmods,
        typemod: -1,
        location,
        ..TypeName::default()
    })
}

/// `SystemTypeName(name)`: the name qualified by `pg_catalog`.
fn system_type_name(name: &str, typmods: Vec<Node>, location: i32) -> Box<TypeName> {
    type_name(
        vec![string_node("pg_catalog".into()), string_node(name.into())],
        typmods,
        location,
    )
}

/// `makeTypeCast(arg, type_name, location)`. Never inlined: the `Node` it
/// builds is 584 bytes, and this frame must not sit on the recursion.
#[inline(never)]
fn type_cast(arg: Box<Node>, type_name: TypeName, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(arg),
            type_name: Some(type_name),
            location,
        }))),
    })
}

/// The casts [`Parser::parse_typecasts`] is building.
struct Casts {
    /// The expression so far: the operand, then each whole cast over it.
    /// `None` only while an indirection list or a cast is being built over
    /// it.
    arg: Option<Box<Node>>,
    /// The operand's indirection list while it is being read.
    list: Option<Box<Indirection>>,
    /// Its height (see [`Parser::height`]).
    height: usize,
    /// The cast whose type modifiers are being read, if any.
    open: Option<OpenCast>,
    /// The `CAST '(' a_expr AS Typename ')'` the chain starts with, until
    /// its `)` is read.
    func: Option<FuncCast>,
    /// Whether the `(` of a typed literal's type modifiers was just read,
    /// so the caller parses the first one next ([`Parser::open_typed_literal`]).
    first_item: bool,
    /// The error that ended the chain, if any ([`Parser::finish_casts`]
    /// returns it).
    error: Option<Error>,
    /// A function call's decorations (parser/func.rs) while they are read:
    /// from the `ORDER` of its arguments' `ORDER BY` (its `(` still open,
    /// in [`Casts::open`]), or from the `)` while `WITHIN GROUP` or
    /// `FILTER` follows.
    call: Option<Box<CallClauses>>,
}

/// Where [`Parser::parse_cast_expr`] is in `CAST '(' a_expr AS Typename ')'`.
/// `cast_at` is the token index of the `CAST` keyword.
#[derive(Clone, Copy)]
enum FuncCast {
    /// After the `(`: the `a_expr` is next.
    Open { cast_at: usize },
    /// The `a_expr` is being parsed: the next item is it.
    Operand { cast_at: usize },
    /// After the `a_expr`: `AS` is next.
    As { cast_at: usize },
    /// After the `Typename`: the `)` is next.
    Typename,
}

/// A cast or a typed literal inside its `(expr_list)` of type modifiers.
struct OpenCast {
    /// The index of its `::` token, or of a typed literal's first token.
    cast_at: usize,
    /// Its type name; the modifiers read so far are in `typmods`.
    type_name: Box<TypeName>,
    /// The height of its deepest modifier so far.
    typmods_height: usize,
    /// For a typed literal, what its `)` must be checked for.
    literal: Option<Literal>,
}

/// A typed literal's type modifiers (`AexprConst`): `func_name '('
/// func_arg_list opt_sort_clause ')' Sconst`, or `BIT [VARYING]`, `DECIMAL`,
/// `DEC` or `NUMERIC` with `'(' expr_list ')'`.
#[derive(Clone, Copy, Default)]
struct Literal {
    /// The token index of a `func_name`'s `(`. Its `func_arg_list` is also a
    /// function call's (`func_application`), so with no string or `$n`
    /// after the `)` it is a function call (parser/func.rs).
    call: Option<usize>,
    /// `()`, `(*)`, `(ALL ...)`, `(DISTINCT ...)` or a `VARIADIC` argument
    /// after the `func_name`: only `func_application` has them, so it is a
    /// call, and a string or `$n` after the `)` is a syntax error at it (the
    /// oracle: `SELECT a() 'x'`, `SELECT count(*) 'x'`, `SELECT f(ALL a)
    /// 'x'`, `SELECT a(DISTINCT b) 'x'`, `SELECT f(a, VARIADIC b) 'x'`).
    only_call: bool,
    /// `func_name '(' '*' ')'`: the call's `agg_star`.
    star: bool,
    /// `func_name '(' ALL ...`: no `VARIADIC` argument may follow.
    all: bool,
    /// `func_name '(' DISTINCT ...`: the call's `agg_distinct`; no
    /// `VARIADIC` argument may follow.
    distinct: bool,
    /// A `VARIADIC` argument was read: the call's `func_variadic`. It is
    /// the last one, so a `,` after it is a syntax error.
    variadic: bool,
    /// The byte offset of the first named argument (`param_name => a_expr`
    /// or `param_name := a_expr`), which gram.y's action rejects once the
    /// string is read: "type modifier cannot have parameter name".
    named: Option<usize>,
    /// The token index of the `param_name` of the argument being parsed,
    /// if it is named: [`Parser::push_type_modifier`] makes it a
    /// `NamedArgExpr`.
    pending_name: Option<usize>,
    /// `ConstInterval Sconst opt_interval`: the fields come after the value.
    fields: bool,
    /// Strict `AexprConst` context (e.g. CTE `CYCLE ... TO / DEFAULT`):
    /// must be a typed literal (`Sconst` or `$n` follows), never a function
    /// call fallback (`func_application`).
    const_only: bool,
}

/// What starts the typed literal at the cursor
/// ([`Parser::typed_literal_start`]).
#[derive(Clone, Copy)]
enum LiteralStart {
    /// `N'...'`: the lexer's `NCHAR` token, then the string.
    National,
    /// A `ConstTypename` keyword and a token after it that only that type
    /// takes ([`const_type_start`]).
    Const,
    /// `INTERVAL`, then a string, `$n` or `(`.
    Interval,
    /// A `func_name` that ends before token `end`
    /// ([`Parser::func_name_end`]), then a string, `$n` or `(`.
    FuncName { end: usize },
}

/// Whether `token` can be a typed literal's value: `Sconst`, or `PARAM`
/// with libpg_query's patch 01 (`makeParamRefCast`).
fn is_literal_value(token: &Token) -> bool {
    matches!(class(token), Class::String | Class::Param)
}

/// Whether the `ConstTypename` or `ConstInterval` keyword `id`, with `next`
/// after it, starts a typed literal.
///
/// These keywords are col_name keywords (`DOUBLE` is unreserved), so each
/// is also a ColId: `SELECT int`, `SELECT int.b` and `SELECT int.b 'x'`
/// are a column reference and a `func_name`. gram.y has `%expect 0`, so
/// after one of them a token that only its type rule takes always goes on
/// with the type, and the type then needs a string or `$n`: the oracle
/// rejects `SELECT float(1)`, `SELECT numeric(1) 1`, `SELECT bit varying`,
/// `SELECT char(3)`, `SELECT national char`, `SELECT time with time zone`,
/// `SELECT interval(3)` and `SELECT double precision` (corpus/negative/m2c).
/// `(` after `INT`, `INTEGER`, `SMALLINT`, `BIGINT`, `REAL` or `BOOLEAN` is
/// no rule's at all: these are no `func_name`, and no rule lets `(` follow
/// a column reference, so the type is read and the oracle's syntax error is
/// at the `(` (`SELECT int(1)`, `SELECT boolean(1) 'x'`). `JSON '('` is the
/// JSON constructor (`SELECT json(1)`, parser/json.rs), and `DOUBLE` without
/// `PRECISION` is a `func_name` (`SELECT double 'x'`).
fn const_type_start(id: PgToken, next: &Token) -> Option<LiteralStart> {
    let value = is_literal_value(next);
    let paren = next.kind == TokenKind::LParen;
    let keyword = |ids: &[PgToken]| ids.iter().any(|&k| is_keyword(next, k));
    let commits = match id {
        PgToken::IntP
        | PgToken::Integer
        | PgToken::Smallint
        | PgToken::Bigint
        | PgToken::Real
        | PgToken::BooleanP
        | PgToken::FloatP
        | PgToken::DecimalP
        | PgToken::Dec
        | PgToken::Numeric
        | PgToken::Varchar => value || paren,
        PgToken::Json => value,
        PgToken::Bit | PgToken::Character | PgToken::CharP | PgToken::Nchar => {
            value || paren || keyword(&[PgToken::Varying])
        }
        PgToken::Time | PgToken::Timestamp => {
            value || paren || keyword(&[PgToken::WithLa, PgToken::WithoutLa])
        }
        PgToken::DoubleP => keyword(&[PgToken::Precision]),
        PgToken::National => keyword(&[PgToken::Character, PgToken::CharP]),
        PgToken::Interval => return (value || paren).then_some(LiteralStart::Interval),
        _ => false,
    };
    commits.then_some(LiteralStart::Const)
}

impl Parser<'_> {
    /// The operand `arg`, which [`Parser::parse_expr`] just parsed, with its
    /// indirection list if any ([`Parser::at_indirection`], M2c-9), then
    /// zero or more `:: Typename`: `a_expr TYPECAST Typename`, left
    /// associative, so `a::b::c` casts `a::b` to `c`. Each cast is a
    /// `TypeCast` at its `::` token.
    ///
    /// **Depth.** The chain nests one `Node` per cast with no bracket, and a
    /// later cast wraps everything built before it, type modifiers included.
    /// So [`Parser::height`] tracks the height of the tree built so far, and
    /// a cast that would make it more than `max_depth` is
    /// [`Error::RecursionLimit`] at its `::`. The tree stays as shallow as
    /// the bound however long the chain is, so dropping or walking it
    /// cannot overflow the stack. Type modifiers recurse only inside their
    /// `(`, which opens a nesting level ([`Parser::enter`]).
    ///
    /// **Stack.** A type modifier and a subscript bound are the only
    /// recursion here, and both are made from this frame: one modifier or
    /// subscript level is this frame and one [`Parser::parse_expr`], as a
    /// parenthesis level is `parse_expr` and [`Parser::parse_paren_expr`].
    /// All other work is in [`Parser::cast_step`], [`Parser::push_item`] and
    /// [`Parser::finish_casts`], which are never on the recursion. This
    /// frame holds only a `Box` of the state ([`Casts`], on the heap only
    /// when a `::`, `.` or `[` follows the operand) and one item, and an
    /// error waits in the state: every `Result` here would cost stack per
    /// level in a debug build.
    #[inline(never)]
    pub(super) fn parse_typecasts(&mut self, arg: Box<Node>) -> Result<Box<Node>> {
        if !self.peek().is_some_and(|t| {
            matches!(
                t.kind,
                TokenKind::Typecast | TokenKind::Dot | TokenKind::LBracket
            )
        }) {
            return Ok(arg);
        }
        let mut casts = self.start_casts(arg);
        while self.cast_step(&mut casts) {
            let item = self.parse_expr();
            self.push_item(&mut casts, item);
        }
        self.finish_casts(&mut casts)
    }

    /// The state for [`Parser::parse_typecasts`] over `arg`, with its
    /// indirection list started if one follows.
    #[inline(never)]
    fn start_casts(&self, arg: Box<Node>) -> Box<Casts> {
        let (arg, list) = if self.at_indirection() {
            (None, Some(self.start_indirection(arg)))
        } else {
            (Some(arg), None)
        };
        Box::new(Casts {
            arg,
            list,
            height: self.height,
            open: None,
            func: None,
            first_item: false,
            error: None,
            call: None,
        })
    }

    /// `CAST '(' a_expr AS Typename ')'` (`func_expr_common_subexpr`) at
    /// the `CAST` keyword (the cursor), then zero or more `:: Typename`:
    /// `makeTypeCast($3, $5, @1)`, a `TypeCast` at the `CAST` keyword.
    ///
    /// `CAST` is a reserved keyword, and in an expression gram.y uses it only
    /// here, so anything but `(` after it is a syntax error (`SELECT cast`,
    /// `SELECT cast 1`, `SELECT cast.a`). Its `(` opens a nesting level
    /// ([`Parser::enter`]), and the `TypeCast` counts in [`Parser::height`]
    /// as a `::` cast does.
    ///
    /// **Stack.** One `CAST` level is this frame and one
    /// [`Parser::parse_expr`], as a type modifier level is in
    /// [`Parser::parse_typecasts`], with the same loop: the `a_expr` is the
    /// first item it parses, then each type modifier. All other work is in
    /// [`Parser::open_cast_expr`] and the steps `parse_typecasts` uses,
    /// which are never on the recursion. The state is on the heap, and an
    /// error waits in it.
    #[inline(never)]
    pub(super) fn parse_cast_expr(&mut self) -> Result<Box<Node>> {
        let mut casts = self.open_cast_expr();
        while self.cast_step(&mut casts) {
            let item = self.parse_expr();
            self.push_item(&mut casts, item);
        }
        self.finish_casts(&mut casts)
    }

    /// `CAST '('` at the cursor: move past both, open the nesting level, and
    /// make the state for [`Parser::parse_cast_expr`], or keep the error in
    /// it.
    #[inline(never)]
    fn open_cast_expr(&mut self) -> Box<Casts> {
        let cast_at = self.pos;
        self.bump();
        let error = match self.peek() {
            Some(open) if open.kind == TokenKind::LParen => match self.enter(open) {
                Ok(()) => {
                    self.bump();
                    None
                }
                Err(e) => Some(e),
            },
            t => Some(self.syntax(t)),
        };
        Box::new(Casts {
            arg: None,
            list: None,
            height: 0,
            open: None,
            func: Some(FuncCast::Open { cast_at }),
            first_item: false,
            error,
            call: None,
        })
    }

    /// Whether a typed literal starts at the cursor
    /// ([`Parser::typed_literal_start`]). A `bool`, not the kind: this is
    /// asked in [`Parser::parse_expr`], whose frame is on the recursion.
    #[inline(never)]
    pub(super) fn at_typed_literal(&self) -> bool {
        self.typed_literal_start().is_some()
    }

    /// Whether a typed literal (`AexprConst`, M2c-11) starts at the cursor,
    /// and its kind. Each kind is decided by the token after the type's
    /// first token, or after its `func_name`, so this never reads past the
    /// one name chain that the literal or the column reference then reads.
    fn typed_literal_start(&self) -> Option<LiteralStart> {
        let token = self.peek()?;
        // Inside `func_expr_windowless` (FROM function tables, ON CONFLICT
        // index functions), typed literals are never valid: only `func_name (`
        // shares this path to build `func_application`.
        let allows_value = self.windowless != Some(self.pos);
        if allows_value {
            match token.kind {
                TokenKind::NationalChar => return Some(LiteralStart::National),
                TokenKind::Keyword { token: id, .. } => {
                    let next = self.tokens.get(self.pos + 1);
                    if let Some(start) = next.and_then(|next| const_type_start(id, next)) {
                        return Some(start);
                    }
                }
                _ => {}
            }
        }
        // `OPERATOR '('` is qual_Op, never a one-token func_name
        // ([`Parser::at_qual_op`]), except first in an XMLEXISTS operand: a
        // `c_expr`, which no qual_Op starts, so there it is the func_name
        // `operator` (parser/xml.rs, [`Parser::parse_xml_c_expr`]).
        if self.at_qual_op() && self.c_expr_at != Some(self.depth) {
            return None;
        }
        let end = self.func_name_end()?;
        let after = self.tokens.get(end)?;
        ((allows_value && is_literal_value(after)) || after.kind == TokenKind::LParen)
            .then_some(LiteralStart::FuncName { end })
    }

    /// The typed literal at the cursor ([`Parser::at_typed_literal`]), then
    /// zero or more `:: Typename`. gram.y (`AexprConst`, with libpg_query's
    /// patch 01):
    ///
    /// - `func_name Sconst`, `func_name '(' func_arg_list opt_sort_clause
    ///   ')' Sconst`: `makeTypeNameFromNameList` at the name's first token,
    ///   the arguments as its typmods;
    /// - `ConstTypename Sconst`: `Numeric`, `ConstBit`, `ConstCharacter`,
    ///   `ConstDatetime` or `JsonType`. A `BIT` or `CHAR` with no length
    ///   has no typmods here (`ConstBit`, `ConstCharacter`);
    /// - `ConstInterval Sconst opt_interval`, `ConstInterval '(' Iconst ')'
    ///   Sconst`: the typmods of a cast to `interval` with the same fields
    ///   or precision;
    /// - `N'...'`: scan.l makes `NCHAR` and a string, so `ConstCharacter`;
    /// - each with `PARAM` for `Sconst` (patch 01's `makeParamRefCast`).
    ///
    /// Each is `makeStringConstCast` (or `makeParamRefCast`): a `TypeCast`
    /// at location -1 of an `AConst` string (or `ParamRef`) at its own
    /// token. It is a `c_expr` with no indirection, so the oracle rejects
    /// `.`, `[` and `(` after it (`SELECT text 'x'.a`, `text 'x'[1]`,
    /// `text 'x'(1)`, `interval 'x' day(1)`); in parentheses it takes them.
    ///
    /// **Typed literal or function call.** A `func_name '('` is a typed
    /// literal only if a string or `$n` follows its `)`; otherwise the same
    /// tokens are `func_application`, a function call (parser/func.rs,
    /// [`Parser::finish_call`]). Both read the same `func_arg_list`, so the
    /// arguments are read once, each a whole `a_expr` ([`Parser::parse_expr`],
    /// as a type modifier is), and the token after the `)` decides. `()`,
    /// `*`, `ALL`, `DISTINCT` and `VARIADIC` are only a call's, so a string
    /// or `$n` after them is a syntax error ([`Literal::only_call`]). A named
    /// argument (a `NamedArgExpr`) and an `ORDER BY` (parser/sort.rs, kept in
    /// [`Casts::call`]) are a call's, or rejected once the string is read,
    /// as gram.y's action does (M2e-3).
    ///
    /// **Stack.** One level of type modifiers is this frame and one
    /// [`Parser::parse_expr`], with the loop of [`Parser::parse_cast_expr`];
    /// the rest is in [`Parser::open_typed_literal`] and the cast steps.
    #[inline(never)]
    pub(super) fn parse_typed_literal(&mut self) -> Result<Box<Node>> {
        self.parse_typed_literal_mode(false)
    }

    /// Strict `AexprConst` typed literal (e.g. CTE `CYCLE ... TO / DEFAULT`):
    /// requires a literal value (`Sconst` or `$n`), never falling back to a
    /// `FuncCall`.
    #[inline(never)]
    pub(super) fn parse_const_typed_literal(&mut self) -> Result<Box<Node>> {
        self.parse_typed_literal_mode(true)
    }

    #[inline(never)]
    fn parse_typed_literal_mode(&mut self, const_only: bool) -> Result<Box<Node>> {
        let mut casts = self.open_typed_literal(const_only);
        while self.cast_step(&mut casts) {
            let item = self.parse_expr();
            self.push_item(&mut casts, item);
        }
        self.finish_casts(&mut casts)
    }

    /// The state for [`Parser::parse_typed_literal`]: the literal's type,
    /// and either the whole literal or its open type modifiers. An error
    /// waits in the state. (The kind is found again here, not passed down:
    /// a value held across the call would cost stack in
    /// [`Parser::parse_expr`], which is on the recursion.)
    #[inline(never)]
    fn open_typed_literal(&mut self, const_only: bool) -> Box<Casts> {
        let mut casts = Box::new(Casts {
            arg: None,
            list: None,
            height: 0,
            open: None,
            func: None,
            first_item: false,
            error: None,
            call: None,
        });
        let result = match self.typed_literal_start() {
            Some(start) => self.read_literal_type(&mut casts, start, const_only),
            None => Err(self.cast_internal()),
        };
        if let Err(e) = result {
            casts.error = Some(e);
        }
        casts
    }

    /// [`Parser::open_typed_literal`], with `?`.
    fn read_literal_type(
        &mut self,
        casts: &mut Casts,
        start: LiteralStart,
        const_only: bool,
    ) -> Result<()> {
        let type_at = self.pos;
        let Some(first) = self.peek() else {
            return Err(self.cast_internal());
        };
        let location = offset_i32(first.span.start)?;
        let mut literal = Literal {
            const_only,
            ..Literal::default()
        };
        let (type_name, modifiers) = match start {
            LiteralStart::National => {
                self.bump();
                (system_type_name("bpchar", Vec::new(), location), false)
            }
            LiteralStart::Const => self.parse_const_type_name(first, location)?,
            LiteralStart::Interval => {
                self.bump();
                let typmods = match self.parse_opt_precision()? {
                    Some(precision) => vec![int_const(INTERVAL_FULL_RANGE, -1), precision],
                    None => {
                        literal.fields = true;
                        Vec::new()
                    }
                };
                (system_type_name("interval", typmods, location), false)
            }
            LiteralStart::FuncName { end } => {
                // A name, then `.` and a name: func_name_end checked them.
                let mut names = Vec::new();
                while self.pos < end {
                    if let Some(t) = self.peek().filter(|t| t.kind != TokenKind::Dot) {
                        names.push(string_node(self.name_value(t)?));
                    }
                    self.bump();
                }
                literal.call = self
                    .peek()
                    .is_some_and(|t| t.kind == TokenKind::LParen)
                    .then_some(self.pos);
                (
                    type_name(names, Vec::new(), location),
                    literal.call.is_some(),
                )
            }
        };
        match self.peek() {
            Some(open) if modifiers && open.kind == TokenKind::LParen => {
                self.enter(open)?;
                self.bump();
                if literal.call.is_some() {
                    // `func_name '(' ')'` and `func_name '(' '*' ')'`
                    // (before `parse_atom` rejects a `*` that starts an
                    // expression): only valid for `func_application`, never
                    // for strict `AexprConst`.
                    if self
                        .peek()
                        .is_some_and(|t| t.kind == TokenKind::RParen || is_star(self.sql, t))
                    {
                        if literal.const_only {
                            self.leave();
                            return Err(self.syntax(self.peek()));
                        }
                        return self.close_bare_call(casts, type_at, *type_name, literal);
                    }
                    self.argument_start(&mut literal, true)?;
                }
                casts.open = Some(OpenCast {
                    cast_at: type_at,
                    type_name,
                    typmods_height: 0,
                    literal: Some(literal),
                });
                casts.first_item = true;
                Ok(())
            }
            _ => self.finish_literal(casts, type_at, *type_name, 0, literal),
        }
    }

    /// `func_name '(' ')'` or `func_name '(' '*' ')'`, after the `(` (the
    /// cursor is at the `)` or the `*`): a call with no arguments. After the
    /// `*` only the `)` may follow: the oracle rejects `SELECT f(*, 1)` at
    /// the `,`, `SELECT count(* 1)` at the `1`, `SELECT count(*` at the
    /// end.
    fn close_bare_call(
        &mut self,
        casts: &mut Casts,
        type_at: usize,
        type_name: TypeName,
        mut literal: Literal,
    ) -> Result<()> {
        literal.only_call = true;
        if self.peek().is_some_and(|t| is_star(self.sql, t)) {
            self.bump();
            literal.star = true;
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
            }
            t => return Err(self.syntax(t)),
        }
        self.finish_literal(casts, type_at, type_name, 0, literal)
    }

    /// `ConstTypename` at `first`, the cursor (at `location`), up to its
    /// `opt_type_modifiers`, and whether it takes them (`BIT`, `DECIMAL`,
    /// `DEC`, `NUMERIC` before a `(`).
    fn parse_const_type_name(
        &mut self,
        first: &Token,
        location: i32,
    ) -> Result<(Box<TypeName>, bool)> {
        match keyword_id(first) {
            Some(PgToken::Bit) => {
                self.bump();
                Ok(self.parse_bit(location, true))
            }
            Some(
                PgToken::Character
                | PgToken::CharP
                | PgToken::Varchar
                | PgToken::National
                | PgToken::Nchar,
            ) => Ok((self.parse_character(first, location, true)?, false)),
            _ => self.parse_simple_type_name(),
        }
    }

    /// The start of an argument of the `func_name` literal `literal`, after
    /// its `(` (`first`) or a `,`: what `func_application` and
    /// `func_arg_expr` put before the `a_expr`.
    ///
    /// - After the `(`: `ALL func_arg_list` or `DISTINCT func_arg_list`.
    /// - `VARIADIC func_arg_expr`, first or after a `,`, but not in an `ALL`
    ///   or `DISTINCT` list (the oracle rejects `f(ALL VARIADIC a)` and
    ///   `f(DISTINCT a, VARIADIC b)` at the `VARIADIC`).
    /// - `param_name COLON_EQUALS` or `param_name EQUALS_GREATER`
    ///   (`param_name` is a `type_function_name`): kept for the
    ///   `NamedArgExpr`, and the first one's offset for a typed literal's
    ///   error.
    ///
    /// Then no `ALL`, `DISTINCT`, `VARIADIC` or `ORDER` may start the
    /// `a_expr`: none starts one, and `ORDER BY` follows an argument, so
    /// each is a syntax error at it (the oracle: `f(ALL ALL a)`,
    /// `f(DISTINCT DISTINCT a)`, `f(VARIADIC ALL a)`, `f(a, ALL b)`,
    /// `f(a, DISTINCT b)`, `f(a => VARIADIC b)`, `f(ORDER BY a)`,
    /// `f(a, ORDER BY b)`, `f(ALL ORDER BY a)`, `f(order => 1)`).
    fn argument_start(&mut self, literal: &mut Literal, first: bool) -> Result<()> {
        if literal.call.is_none() {
            return Ok(());
        }
        let at = |parser: &Self, id: PgToken| parser.peek().is_some_and(|t| is_keyword(t, id));
        if !literal.const_only {
            if first && at(self, PgToken::All) {
                self.bump();
                literal.only_call = true;
                literal.all = true;
            } else if first && at(self, PgToken::Distinct) {
                self.bump();
                literal.only_call = true;
                literal.distinct = true;
            }
            if !literal.all && !literal.distinct && at(self, PgToken::Variadic) {
                self.bump();
                literal.only_call = true;
                literal.variadic = true;
            }
        }
        if let (Some(name), Some(arrow)) = (self.peek(), self.tokens.get(self.pos + 1)) {
            if is_type_function_name(&name.kind)
                && matches!(arrow.kind, TokenKind::ColonEq | TokenKind::EqualsGt)
            {
                literal.named.get_or_insert(name.span.start);
                literal.pending_name = Some(self.pos);
                self.pos += 2;
            }
        }
        if [
            PgToken::All,
            PgToken::Distinct,
            PgToken::Variadic,
            PgToken::Order,
        ]
        .into_iter()
        .any(|id| at(self, id))
        {
            return Err(self.syntax(self.peek()));
        }
        Ok(())
    }

    /// The value (a string or `$n`) of the typed literal whose type is
    /// `type_name` (first token `type_at`; modifiers `typmods_height` high),
    /// at the cursor: the `TypeCast`, the height bound, and the check of the
    /// token after it.
    ///
    /// Anything but a string or `$n` there is a syntax error at it (the
    /// oracle: `SELECT int 'x'` takes one, `SELECT char(3)`,
    /// `SELECT numeric(1) 1`, `SELECT interval(3) 1`), except after a
    /// `func_name`'s `)`: that is a function call ([`Parser::finish_call`]).
    /// After a form only a call has (`()`, `*`, `ALL`), a string or `$n` is
    /// a syntax error at it. gram.y rejects a named argument after the
    /// string is read, so a syntax error before it wins
    /// (`SELECT a(b => 1 2) 'x'`).
    fn finish_literal(
        &mut self,
        casts: &mut Casts,
        type_at: usize,
        mut type_name: TypeName,
        typmods_height: usize,
        literal: Literal,
    ) -> Result<()> {
        // A FROM function table's call takes no value (parser/from.rs).
        let windowless = literal.call.is_some() && self.windowless == Some(type_at);
        let allow_call = literal.call.is_some() && !literal.const_only;
        let value = match (self.peek(), allow_call) {
            (Some(t), _) if is_literal_value(t) && !windowless => t,
            (_, true) => {
                return self.finish_call(casts, type_at, type_name, typmods_height, literal)
            }
            (t, false) => return Err(self.syntax(t)),
        };
        if literal.only_call {
            return Err(self.syntax(Some(value)));
        }
        if let Some(offset) = literal.named {
            return Err(Error::Syntax {
                message: "type modifier cannot have parameter name".into(),
                offset,
            });
        }
        if let Some(offset) = casts.call.as_ref().and_then(|c| c.order_at()) {
            return Err(Error::Syntax {
                message: "type modifier cannot have ORDER BY".into(),
                offset,
            });
        }
        let arg = self.parse_atom(Some(value))?;
        if literal.fields {
            type_name.typmods = self.parse_opt_interval()?;
        }
        let Some(first) = self.tokens.get(type_at) else {
            return Err(self.cast_internal());
        };
        let height = typmods_height + 1;
        if height > self.max_depth {
            return Err(self.recursion_limit(first));
        }
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::Dot
            ) {
                return Err(self.syntax(Some(next)));
            }
        }
        casts.arg = Some(type_cast(arg, type_name, -1));
        casts.height = height;
        Ok(())
    }

    /// The `func_name` (first token `type_at`) and the arguments read as the
    /// type modifiers of `type_name` (`typmods_height` high), its `(` at
    /// token `open`, with no string or `$n` after the `)`: gram.y's
    /// `func_application`, which parser/func.rs builds, with its clauses
    /// if any follow ([`Parser::start_func_expr`]). A call is one node
    /// higher than its tallest argument, and RecursionLimit at its first
    /// token past `max_depth`, as a typed literal is.
    fn finish_call(
        &mut self,
        casts: &mut Casts,
        type_at: usize,
        type_name: TypeName,
        typmods_height: usize,
        literal: Literal,
    ) -> Result<()> {
        let call = Call {
            funcname: type_name.names,
            args: type_name.typmods,
            args_height: typmods_height,
            agg_star: literal.star,
            agg_distinct: literal.distinct,
            func_variadic: literal.variadic,
            first: type_at,
        };
        if let Some((arg, height)) = self.start_func_expr(call, &mut casts.call)? {
            casts.arg = Some(arg);
            casts.height = height;
        }
        Ok(())
    }

    /// Read on up to the next subscript bound or type modifier (`true`: the
    /// caller parses it), or to the end of the chain or an error (`false`;
    /// the error waits in [`Casts::error`]).
    #[inline(never)]
    fn cast_step(&mut self, casts: &mut Casts) -> bool {
        if casts.error.is_some() {
            return false;
        }
        if casts.first_item {
            casts.first_item = false;
            return true;
        }
        match self.read_casts(casts) {
            Ok(more) => more,
            Err(e) => {
                casts.error = Some(e);
                false
            }
        }
    }

    /// Add the item [`Parser::parse_expr`] returned, or keep its error.
    #[inline(never)]
    fn push_item(&self, casts: &mut Casts, item: Result<Box<Node>>) {
        match item {
            Ok(item) => self.push_type_modifier(casts, item),
            Err(e) => casts.error = Some(e),
        }
    }

    /// The whole chain, or the error that ended it.
    #[inline(never)]
    fn finish_casts(&mut self, casts: &mut Casts) -> Result<Box<Node>> {
        if let Some(e) = casts.error.take() {
            return Err(e);
        }
        self.height = casts.height;
        match casts.arg.take() {
            Some(arg) => Ok(arg),
            None => Err(self.cast_internal()),
        }
    }

    /// [`Parser::cast_step`], with `?`: `Ok(true)` when the caller parses
    /// the next item, `Ok(false)` at the end of the chain.
    fn read_casts(&mut self, casts: &mut Casts) -> Result<bool> {
        if let Some(list) = casts.list.as_mut() {
            if self.indirection_step(list) {
                return Ok(true);
            }
            if let Some(mut list) = casts.list.take() {
                casts.arg = Some(self.finish_indirection(&mut list)?);
                casts.height = self.height;
            }
        }
        loop {
            if let Some(open) = casts.open.as_mut() {
                if let Some(call) = casts.call.as_mut().filter(|c| c.in_arguments()) {
                    // After a `sortby` of a call's `ORDER BY` (parser/sort.rs):
                    // the next one, or the `)`.
                    if self.argument_order_step(call)? {
                        return Ok(true);
                    }
                    self.bump();
                    self.leave();
                } else {
                    // After a type modifier: `,` and the next one, or `)`.
                    match self.peek() {
                        Some(t) if t.kind == TokenKind::Comma => {
                            // `VARIADIC func_arg_expr` is the last argument.
                            if open.literal.is_some_and(|l| l.variadic) {
                                return Err(self.syntax(Some(t)));
                            }
                            self.bump();
                            if let Some(literal) = open.literal.as_mut() {
                                self.argument_start(literal, false)?;
                            }
                            return Ok(true);
                        }
                        Some(t) if t.kind == TokenKind::RParen => {
                            self.bump();
                            self.leave();
                        }
                        // A call's `ORDER BY` (parser/func.rs, parser/sort.rs);
                        // a typed literal's too, rejected once its string is
                        // read. A cast's or a `ConstTypename`'s modifiers are
                        // an `expr_list`, which no `ORDER` follows (the
                        // oracle: `SELECT 1::t(a ORDER BY b)`,
                        // `SELECT numeric(1 ORDER BY 2) '1'`).
                        Some(t) if is_keyword(t, PgToken::Order) => {
                            if !open.literal.is_some_and(|l| l.call.is_some()) {
                                return Err(self.syntax(Some(t)));
                            }
                            casts.call = Some(self.open_argument_order(t)?);
                            return Ok(true);
                        }
                        t => {
                            let call = open.literal.is_some_and(|l| l.call.is_some());
                            return Err(self.after_type_modifier(t, call));
                        }
                    }
                }
                let Some(open) = casts.open.take() else {
                    return Err(self.cast_internal());
                };
                match open.literal {
                    Some(literal) => self.finish_literal(
                        casts,
                        open.cast_at,
                        *open.type_name,
                        open.typmods_height,
                        literal,
                    )?,
                    None => {
                        self.finish_cast(casts, open.cast_at, *open.type_name, open.typmods_height)?
                    }
                }
                continue;
            }
            if let Some(call) = casts.call.as_mut() {
                // After a call's `)` (parser/func.rs): its clauses.
                if self.call_step(call)? {
                    return Ok(true);
                }
                let (arg, height) = self.finish_func_expr(call)?;
                casts.call = None;
                casts.arg = Some(arg);
                casts.height = height;
                continue;
            }
            match casts.func {
                Some(FuncCast::Open { cast_at }) => {
                    casts.func = Some(FuncCast::Operand { cast_at });
                    return Ok(true);
                }
                Some(FuncCast::Operand { .. }) => return Err(self.cast_internal()),
                Some(FuncCast::As { cast_at }) => {
                    self.expect_cast_as()?;
                    casts.func = Some(FuncCast::Typename);
                    if self.read_type(casts, cast_at)? {
                        return Ok(true);
                    }
                    continue;
                }
                Some(FuncCast::Typename) => {
                    self.close_cast_expr()?;
                    casts.func = None;
                    continue;
                }
                None => {}
            }
            match self.peek() {
                // No `::` after an XMLEXISTS operand (parser/xml.rs).
                Some(t) if t.kind == TokenKind::Typecast && self.c_expr_at != Some(self.depth) => {}
                _ => return Ok(false),
            }
            let cast_at = self.pos;
            self.bump();
            if self.read_type(casts, cast_at)? {
                return Ok(true);
            }
        }
    }

    /// The `Typename` of the cast whose `::` or `CAST` keyword is token
    /// `cast_at`, at the cursor. `true` when its type modifiers' `(` was
    /// read (the caller parses the first one); else the cast is done.
    fn read_type(&mut self, casts: &mut Casts, cast_at: usize) -> Result<bool> {
        let (type_name, modifiers) = self.parse_type_name()?;
        match self.peek() {
            Some(open) if modifiers && open.kind == TokenKind::LParen => {
                self.enter(open)?;
                self.bump();
                casts.open = Some(OpenCast {
                    cast_at,
                    type_name,
                    typmods_height: 0,
                    literal: None,
                });
                Ok(true)
            }
            _ => {
                self.finish_cast(casts, cast_at, *type_name, 0)?;
                Ok(false)
            }
        }
    }

    /// The `AS` after the `a_expr` of a `CAST`. In `CAST '(' a_expr AS`,
    /// only `AS` or a token that goes on with the `a_expr` may follow it, so
    /// the oracle rejects `)`, `,`, `;`, the end of input and what
    /// [`ends_expression`] names (`SELECT CAST(1)`,
    /// `SELECT CAST(1, 2 AS int)`, `SELECT CAST(1 x AS int)`,
    /// `SELECT CAST(1 'x' AS int)`). Anything else may go on with it (an
    /// operator), so it is Unsupported.
    fn expect_cast_as(&mut self) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                Ok(())
            }
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::RParen | TokenKind::Comma | TokenKind::Semicolon
                ) || ends_expression(t) =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token in CAST")),
            None => Err(self.syntax(None)),
        }
    }

    /// The `)` after the `Typename` of a `CAST`, and the check of the token
    /// after it.
    ///
    /// Every `Typename` form is built and read as far as it goes, so in
    /// `AS Typename ')'` anything but `)` is a syntax error: the oracle
    /// rejects `SELECT CAST(1 AS int::text)`, `CAST(1 AS int a)`,
    /// `CAST(1 AS interval(1) year)`, `CAST(1 AS int` (corpus/negative/m2c).
    ///
    /// After the `)` the oracle rejects `.`, `[` and `(`
    /// (`SELECT CAST(1 AS int).f`, `CAST(1 AS int)[1]`, `CAST(1 AS int)(1)`):
    /// `func_expr` is a `c_expr` with no `opt_indirection`, and no gram.y
    /// rule lets `(` follow an `a_expr`. In parentheses it takes indirection
    /// (`(CAST(1 AS t)).f`).
    fn close_cast_expr(&mut self) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                self.leave();
            }
            t => return Err(self.syntax(t)),
        }
        match self.peek() {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
                ) =>
            {
                Err(self.syntax(Some(t)))
            }
            _ => Ok(()),
        }
    }

    /// Add `item` (just parsed, so [`Parser::height`] is its height) to the
    /// open subscript ([`Parser::push_bound`]), as a type modifier to the
    /// open cast, or as the operand of a `CAST`.
    #[inline(never)]
    fn push_type_modifier(&self, casts: &mut Casts, item: Box<Node>) {
        if let Some(list) = casts.list.as_mut() {
            self.push_bound(list, item);
        } else if let Some(call) = casts.call.as_mut() {
            // An expression of a call's `ORDER BY`, WITHIN GROUP or FILTER.
            if let Err(e) = self.push_call_item(call, item) {
                casts.error = Some(e);
            }
        } else if let Some(open) = casts.open.as_mut() {
            let (item, height) = match open.literal.as_mut().and_then(|l| l.pending_name.take()) {
                Some(name_at) => match self.named_arg(name_at, item) {
                    Ok(named) => (named, self.height + 1),
                    Err(e) => {
                        casts.error = Some(e);
                        return;
                    }
                },
                None => (item, self.height),
            };
            open.type_name.typmods.push(*item);
            open.typmods_height = open.typmods_height.max(height);
        } else if let Some(FuncCast::Operand { cast_at }) = casts.func {
            casts.arg = Some(item);
            casts.height = self.height;
            casts.func = Some(FuncCast::As { cast_at });
        }
    }

    /// The cast at token `cast_at` to `type_name`, whose modifiers (if any)
    /// are read: its array bounds, the height bound, the `TypeCast` over
    /// the expression so far, and the check of the token after it.
    ///
    /// After a whole cast the oracle rejects `(`, `[`, `.`, `ARRAY` and
    /// `VARYING` (`SELECT 1::int(1)`, `SELECT 1::int ARRAY[3][4]`,
    /// `SELECT 1::int.x`, `SELECT 1::int[3] ARRAY`,
    /// `SELECT 1::bit varying varying`; also inside parentheses and type
    /// modifiers: corpus/negative/m2c). In `gram.y` none of them can follow
    /// an `a_expr`: indirection applies only to a `c_expr`, `opt_array_bounds`
    /// and `ARRAY` follow only a `SimpleTypename` with no bounds, and
    /// `VARYING` is used only by `opt_varying` and is no `BareColLabel`.
    fn finish_cast(
        &mut self,
        casts: &mut Casts,
        cast_at: usize,
        mut type_name: TypeName,
        typmods_height: usize,
    ) -> Result<()> {
        type_name.array_bounds = self.parse_array_bounds()?;
        let Some(cast) = self.tokens.get(cast_at) else {
            return Err(self.cast_internal());
        };
        let height = casts.height.max(typmods_height) + 1;
        if height > self.max_depth {
            return Err(self.recursion_limit(cast));
        }
        let location = offset_i32(cast.span.start)?;
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::Dot
            ) || is_keyword(next, PgToken::Array)
                || is_keyword(next, PgToken::Varying)
            {
                return Err(self.syntax(Some(next)));
            }
        }
        let Some(arg) = casts.arg.take() else {
            return Err(self.cast_internal());
        };
        if cast.kind == TokenKind::Typecast {
            // For parser/json.rs's `c_expr` test ([`Parser::last_cast`]).
            self.last_cast = self.pos;
        }
        casts.arg = Some(type_cast(arg, type_name, location));
        casts.height = height;
        Ok(())
    }

    #[cold]
    fn cast_internal(&self) -> Error {
        internal(
            self.peek().map_or(self.sql.len(), |t| t.span.start),
            "a cast chain lost its operand",
        )
    }

    /// `Typename` at the cursor up to its `opt_type_modifiers` (see
    /// [`Parser::parse_simple_type_name`]): `[SETOF] SimpleTypename`. With
    /// `SETOF` the type name is still at the `SimpleTypename`.
    #[inline(never)]
    pub(super) fn parse_type_name(&mut self) -> Result<(Box<TypeName>, bool)> {
        let setof = self.peek().is_some_and(|t| is_keyword(t, PgToken::Setof));
        if setof {
            self.bump();
        }
        let (mut type_name, modifiers) = self.parse_simple_type_name()?;
        type_name.setof = setof;
        Ok((type_name, modifiers))
    }

    /// `SimpleTypename` at the cursor (see the module docs), up to its
    /// `opt_type_modifiers`, and whether it takes them: `GenericType`,
    /// `DECIMAL`, `DEC`, `NUMERIC`, and `BIT [VARYING]` before a `(`.
    #[inline(never)]
    pub(super) fn parse_simple_type_name(&mut self) -> Result<(Box<TypeName>, bool)> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(first.span.start)?;
        let token = match first.kind {
            TokenKind::Keyword { token, .. } => token,
            _ if is_type_function_name(&first.kind) => {
                return Ok((self.parse_generic_type(first)?, true))
            }
            _ => return Err(self.syntax(Some(first))),
        };
        let system = |name: &str| system_type_name(name, Vec::new(), location);
        let simple = match token {
            PgToken::IntP | PgToken::Integer => system("int4"),
            PgToken::Smallint => system("int2"),
            PgToken::Bigint => system("int8"),
            PgToken::Real => system("float4"),
            PgToken::BooleanP => system("bool"),
            PgToken::FloatP => {
                self.bump();
                return Ok((self.parse_opt_float(location)?, false));
            }
            // `DOUBLE PRECISION`; `DOUBLE` alone is an unreserved keyword,
            // so a GenericType (`SELECT 1::double(3)` is `[double]`).
            PgToken::DoubleP
                if self
                    .tokens
                    .get(self.pos + 1)
                    .is_some_and(|t| is_keyword(t, PgToken::Precision)) =>
            {
                self.bump();
                system("float8")
            }
            PgToken::DecimalP | PgToken::Dec | PgToken::Numeric => {
                self.bump();
                return Ok((system("numeric"), true));
            }
            PgToken::Bit => {
                self.bump();
                return Ok(self.parse_bit(location, false));
            }
            PgToken::Character
            | PgToken::CharP
            | PgToken::Varchar
            | PgToken::National
            | PgToken::Nchar => return Ok((self.parse_character(first, location, false)?, false)),
            PgToken::Time | PgToken::Timestamp => {
                self.bump();
                let timestamp = token == PgToken::Timestamp;
                return Ok((self.parse_datetime(timestamp, location)?, false));
            }
            PgToken::Interval => {
                self.bump();
                return Ok((self.parse_interval(location)?, false));
            }
            PgToken::Json => system("json"),
            // `SETOF` is a col_name keyword, so no type name: the oracle
            // rejects `SELECT 1::setof setof int` at the second one.
            _ if is_type_function_name(&first.kind) => {
                return Ok((self.parse_generic_type(first)?, true))
            }
            _ => return Err(self.syntax(Some(first))),
        };
        self.bump();
        Ok((simple, false))
    }

    /// `GenericType: type_function_name [attrs] opt_type_modifiers` up to
    /// its modifiers, at `first`, the cursor, which [`is_type_function_name`]
    /// accepts. Each later name is an `attr_name` (`ColLabel`: any keyword).
    /// Each name's value is [`Parser::name_value`]'s (a keyword's is its
    /// `kwlist.h` name).
    fn parse_generic_type(&mut self, first: &Token) -> Result<Box<TypeName>> {
        let location = offset_i32(first.span.start)?;
        let mut names = vec![string_node(self.name_value(first)?)];
        self.bump();
        while let Some(dot) = self.peek() {
            if dot.kind != TokenKind::Dot {
                break;
            }
            self.bump();
            match self.peek() {
                Some(attr) if is_col_label(&attr.kind) => {
                    names.push(string_node(self.name_value(attr)?));
                    self.bump();
                }
                // The oracle: `SELECT 1::a.`, `SELECT 1::a.*`,
                // `SELECT 1::a.with time` (`WITH_LA`).
                attr => return Err(self.syntax(attr)),
            }
        }
        Ok(type_name(names, Vec::new(), location))
    }

    /// The error for `token`, which is not `,` or `)`, after a type modifier
    /// (or a typed literal's argument). The oracle rejects `SELECT 1::a(1;`,
    /// `SELECT 1::a(1`, `SELECT 1::a(1 2)`, `SELECT 1::a.b(c d)` and
    /// `SELECT a(1 'x'`. `=>` and `:=` too (`SELECT a(int => 1) 'x'`,
    /// `SELECT 1::t(a => 1)`, `SELECT a(b.c => 1) 'x'`): gram.y has them only
    /// after `param_name` (one `type_function_name` token) at the start of
    /// a function argument (`func_arg_expr`; `plassign_equals` is only in
    /// the PL/pgSQL assignment mode), and [`Parser::argument_start`] read
    /// every such pair before the argument, so here one follows a whole
    /// expression. Anything else may go on with an expression not built
    /// yet, so it is Unsupported, as a "token after a call argument" when
    /// `call` (a `func_name`'s `(`: a call's arguments, or a typed
    /// literal's, which is the same list until the `)`), else as a "token
    /// in type modifiers". (`ORDER` is read before this:
    /// [`Parser::read_casts`].)
    #[cold]
    #[inline(never)]
    pub(super) fn after_type_modifier(&self, token: Option<&Token>, call: bool) -> Error {
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Semicolon | TokenKind::EqualsGt | TokenKind::ColonEq
                ) || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) if call => self.unsupported(t, "token after a call argument"),
            Some(t) => self.unsupported(t, "token in type modifiers"),
            None => self.syntax(None),
        }
    }

    /// `Iconst` at the cursor: an integer literal whose value fits `i32`
    /// (`ICONST`; a larger one is `FCONST`). Anything else is a syntax
    /// error there: the oracle rejects `char(x)`, `char($1)`, `char('1')`,
    /// `char(-1)`, `char(1.5)`, `char(2147483648)`, `int[$1]`.
    /// Also returns the token's byte offset.
    fn parse_iconst(&mut self) -> Result<(i32, usize)> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::IntegerLiteral => {
                match numbers::number(t.text(self.sql)) {
                    ConstValue::Integer(value) => {
                        self.bump();
                        Ok((value, t.span.start))
                    }
                    _ => Err(self.syntax(Some(t))),
                }
            }
            t => Err(self.syntax(t)),
        }
    }

    /// One token of kind `kind` at the cursor, else a syntax error there.
    fn expect(&mut self, kind: TokenKind) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == kind => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// `opt_float` after `FLOAT` (at `location`): float8 with no precision;
    /// with `(p)`, float4 for 1..=24 and float8 for 25..=53. The action
    /// runs once the `)` is read, so `float(0` is a syntax error at the end
    /// and `float(0)` the precision error (both checked with the oracle).
    fn parse_opt_float(&mut self, location: i32) -> Result<Box<TypeName>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(system_type_name("float8", Vec::new(), location));
        }
        self.bump();
        let (precision, at) = self.parse_iconst()?;
        self.expect(TokenKind::RParen)?;
        let message = match precision {
            1..=24 => return Ok(system_type_name("float4", Vec::new(), location)),
            25..=53 => return Ok(system_type_name("float8", Vec::new(), location)),
            ..=0 => "precision for type float must be at least 1 bit",
            _ => "precision for type float must be less than 54 bits",
        };
        Err(Error::Syntax {
            message: message.into(),
            offset: at,
        })
    }

    /// `'(' Iconst ')'` at the cursor, if a `(` is there: the `Iconst` as a
    /// typmod at its own location.
    fn parse_opt_precision(&mut self) -> Result<Option<Node>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(None);
        }
        self.bump();
        let (precision, at) = self.parse_iconst()?;
        self.expect(TokenKind::RParen)?;
        Ok(Some(int_const(precision, offset_i32(at)?)))
    }

    /// One keyword `id` at the cursor, else a syntax error there.
    fn expect_keyword(&mut self, id: PgToken) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, id) => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// `ConstDatetime` after `TIME` or `TIMESTAMP` (at `location`):
    /// `[(Iconst)] opt_timezone`. `WITH TIME ZONE` makes `timetz` or
    /// `timestamptz`; `WITHOUT TIME ZONE` and nothing make `time` or
    /// `timestamp`. The precision is the one typmod, at its `Iconst`.
    fn parse_datetime(&mut self, timestamp: bool, location: i32) -> Result<Box<TypeName>> {
        let typmods = self.parse_opt_precision()?.into_iter().collect();
        let with_zone = self.parse_opt_timezone()?;
        let name = match (timestamp, with_zone) {
            (true, true) => "timestamptz",
            (true, false) => "timestamp",
            (false, true) => "timetz",
            (false, false) => "time",
        };
        Ok(system_type_name(name, typmods, location))
    }

    /// `opt_timezone` at the cursor: whether it says `WITH TIME ZONE`.
    /// The lookahead made `WITH` and `WITHOUT` before `TIME` into `WITH_LA`
    /// and `WITHOUT_LA` (a comment between them stops it: the oracle rejects
    /// `SELECT 1::time with /*c*/ time zone` at `with`).
    fn parse_opt_timezone(&mut self) -> Result<bool> {
        let with_zone = match self.peek() {
            Some(t) if is_keyword(t, PgToken::WithLa) => true,
            Some(t) if is_keyword(t, PgToken::WithoutLa) => false,
            _ => return Ok(false),
        };
        self.bump();
        // `WITH_LA ORDINALITY` reaches here too: the oracle rejects
        // `SELECT 1::time with ordinality` at `ordinality`.
        self.expect_keyword(PgToken::Time)?;
        self.expect_keyword(PgToken::Zone)?;
        Ok(with_zone)
    }

    /// `ConstInterval` after `INTERVAL` (at `location`): with
    /// `'(' Iconst ')'` the typmods are `INTERVAL_FULL_RANGE` (location -1)
    /// and the precision; else `opt_interval`'s.
    fn parse_interval(&mut self, location: i32) -> Result<Box<TypeName>> {
        let typmods = match self.parse_opt_precision()? {
            Some(precision) => vec![int_const(INTERVAL_FULL_RANGE, -1), precision],
            None => self.parse_opt_interval()?,
        };
        Ok(system_type_name("interval", typmods, location))
    }

    /// `opt_interval` at the cursor: nothing, one field, or `X TO Y`. The
    /// typmod is the `INTERVAL_MASK` of every field from X to Y, at X; a
    /// range or field ending in `SECOND` may add `'(' Iconst ')'`, its
    /// precision, at the `Iconst`.
    fn parse_opt_interval(&mut self) -> Result<Vec<Node>> {
        let Some(first) = self.peek() else {
            return Ok(Vec::new());
        };
        let Some((field, mut mask)) = keyword_id(first)
            .and_then(|id| INTERVAL_FIELDS.iter().copied().find(|(f, _)| *f == id))
        else {
            return Ok(Vec::new());
        };
        let at = offset_i32(first.span.start)?;
        self.bump();
        let mut last = field;
        let starts_range = INTERVAL_RANGES.iter().any(|(from, _, _)| *from == field);
        if starts_range && self.peek().is_some_and(|t| is_keyword(t, PgToken::To)) {
            self.bump();
            let end = self.peek();
            let range = end.and_then(keyword_id).and_then(|id| {
                INTERVAL_RANGES
                    .iter()
                    .copied()
                    .find(|(from, to, _)| *from == field && *to == id)
            });
            let Some((_, to, range_mask)) = range else {
                return Err(self.syntax(end));
            };
            self.bump();
            last = to;
            mask = range_mask;
        }
        let mut typmods = vec![int_const(mask, at)];
        if last == PgToken::SecondP {
            typmods.extend(self.parse_opt_precision()?);
        }
        Ok(typmods)
    }

    /// `opt_varying` at the cursor.
    fn parse_opt_varying(&mut self) -> bool {
        let varying = self.peek().is_some_and(|t| is_keyword(t, PgToken::Varying));
        if varying {
            self.bump();
        }
        varying
    }

    /// `Bit` after `BIT` (at `location`): `BitWithLength` takes
    /// `(expr_list)`; `BitWithoutLength` is `bit(1)` (typmod 1 at location
    /// -1) or `varbit` with no typmod. In a typed literal (`constant`,
    /// `ConstBit`) it has no typmod either: `SELECT bit '1'` is `bit`.
    /// Also returns whether `(expr_list)` follows.
    fn parse_bit(&mut self, location: i32, constant: bool) -> (Box<TypeName>, bool) {
        let name = if self.parse_opt_varying() {
            "varbit"
        } else {
            "bit"
        };
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return (system_type_name(name, Vec::new(), location), true);
        }
        let typmods = if name == "bit" && !constant {
            vec![int_const(1, -1)]
        } else {
            Vec::new()
        };
        (system_type_name(name, typmods, location), false)
    }

    /// `Character` at `first`, the cursor (at `location`): `character`
    /// then `'(' Iconst ')'` (typmod at the `Iconst`) or nothing (bpchar
    /// gets typmod 1 at location -1; varchar none). In a typed literal
    /// (`constant`, `ConstCharacter`) neither gets one: `SELECT char 'x'`
    /// is `bpchar` with no length.
    fn parse_character(
        &mut self,
        first: &Token,
        location: i32,
        constant: bool,
    ) -> Result<Box<TypeName>> {
        self.bump();
        let varying = if is_keyword(first, PgToken::Varchar) {
            true
        } else {
            if is_keyword(first, PgToken::National) {
                // The oracle: `SELECT 1::national`, `SELECT 1::national varchar`.
                match self.peek() {
                    Some(t)
                        if is_keyword(t, PgToken::Character) || is_keyword(t, PgToken::CharP) =>
                    {
                        self.bump();
                    }
                    t => return Err(self.syntax(t)),
                }
            }
            self.parse_opt_varying()
        };
        let name = if varying { "varchar" } else { "bpchar" };
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.bump();
            let (length, at) = self.parse_iconst()?;
            self.expect(TokenKind::RParen)?;
            let typmod = int_const(length, offset_i32(at)?);
            return Ok(system_type_name(name, vec![typmod], location));
        }
        let typmods = if varying || constant {
            Vec::new()
        } else {
            vec![int_const(1, -1)]
        };
        Ok(system_type_name(name, typmods, location))
    }

    /// `opt_array_bounds` (`[]` is -1, `[n]` is n, any number of them), or
    /// with none of them `ARRAY` (-1) or `ARRAY '[' Iconst ']'`, at the
    /// cursor.
    pub(super) fn parse_array_bounds(&mut self) -> Result<Vec<Node>> {
        let bound = |ival| Node {
            node: Some(node::Node::Integer(Integer { ival })),
        };
        let mut bounds = Vec::new();
        while self.peek().is_some_and(|t| t.kind == TokenKind::LBracket) {
            self.bump();
            if self.peek().is_some_and(|t| t.kind == TokenKind::RBracket) {
                self.bump();
                bounds.push(bound(-1));
            } else {
                let (n, _) = self.parse_iconst()?;
                self.expect(TokenKind::RBracket)?;
                bounds.push(bound(n));
            }
        }
        if bounds.is_empty() && self.peek().is_some_and(|t| is_keyword(t, PgToken::Array)) {
            self.bump();
            if self.peek().is_some_and(|t| t.kind == TokenKind::LBracket) {
                self.bump();
                let (n, _) = self.parse_iconst()?;
                self.expect(TokenKind::RBracket)?;
                bounds.push(bound(n));
            } else {
                bounds.push(bound(-1));
            }
        }
        Ok(bounds)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{ColumnRef, ResTarget, SelectStmt};

    /// The value of the one target of the one `SELECT` in `sql`.
    fn target_value(sql: &str) -> Result<Node> {
        let tree = parse(sql)?.protobuf;
        let [raw] = tree.stmts.as_slice() else {
            panic!("{sql:?}: one statement");
        };
        let Some(node::Node::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref())
        else {
            panic!("{sql:?}: a SelectStmt");
        };
        let SelectStmt { target_list, .. } = select.as_ref();
        let [Node {
            node: Some(node::Node::ResTarget(target)),
        }] = target_list.as_slice()
        else {
            panic!("{sql:?}: one target");
        };
        let ResTarget { val, .. } = target.as_ref();
        Ok(*val.clone().expect("a target value"))
    }

    fn cast(arg: Node, names: &[&str], typmods: Vec<Node>, bounds: &[i32], at: [i32; 2]) -> Node {
        let mut type_name = type_name(
            names.iter().map(|n| string_node((*n).into())).collect(),
            typmods,
            at[1],
        );
        type_name.array_bounds = bounds
            .iter()
            .map(|&ival| Node {
                node: Some(node::Node::Integer(Integer { ival })),
            })
            .collect();
        *type_cast(Box::new(arg), *type_name, at[0])
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every spelling in corpus/sql/m2c/typename.sql.
    #[test]
    fn cast_trees_match_the_oracle_dump() {
        // CHARACTER without a length: bpchar with typmod 1 at location -1.
        assert_eq!(
            target_value("SELECT 1::char"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "bpchar"],
                vec![int_const(1, -1)],
                &[],
                [8, 10]
            ))
        );
        let column = Node {
            node: Some(node::Node::ColumnRef(ColumnRef {
                fields: vec![string_node("a".into())],
                location: 7,
            })),
        };
        assert_eq!(
            target_value("SELECT a::b.c(1)[]"),
            Ok(cast(
                column,
                &["b", "c"],
                vec![int_const(1, 14)],
                &[-1],
                [8, 10]
            ))
        );
        let inner = cast(
            int_const(1, 7),
            &["pg_catalog", "int4"],
            vec![],
            &[],
            [8, 10],
        );
        assert_eq!(
            target_value("SELECT 1::int::text"),
            Ok(cast(inner, &["text"], vec![], &[], [13, 15]))
        );
        // VARCHAR has no default length; CHAR(n) has its typmod at `n`.
        assert_eq!(
            target_value("SELECT 1::varchar"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varchar"],
                vec![],
                &[],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::national char varying(3) ARRAY[2]"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varchar"],
                vec![int_const(3, 32)],
                &[2],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::bit"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "bit"],
                vec![int_const(1, -1)],
                &[],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::bit varying"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varbit"],
                vec![],
                &[],
                [8, 10]
            ))
        );
    }

    /// FLOAT(p): float4 for p in 1..=24, float8 for 25..=53 and with no p;
    /// 0 and 54 are the two precision errors of opt_float.
    #[test]
    fn float_precision_bounds() {
        let float = |name: &str| {
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", name],
                vec![],
                &[],
                [8, 10],
            ))
        };
        for (sql, name) in [
            ("SELECT 1::float", "float8"),
            ("SELECT 1::float(1)", "float4"),
            ("SELECT 1::float(24)", "float4"),
            ("SELECT 1::float(25)", "float8"),
            ("SELECT 1::float(53)", "float8"),
            ("SELECT 1::real", "float4"),
            ("SELECT 1::double precision", "float8"),
        ] {
            assert_eq!(target_value(sql), float(name), "{sql}");
        }
        for (sql, message) in [
            (
                "SELECT 1::float(0)",
                "precision for type float must be at least 1 bit",
            ),
            (
                "SELECT 1::float(54)",
                "precision for type float must be less than 54 bits",
            ),
        ] {
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: message.into(),
                    offset: 16
                }),
                "{sql}"
            );
        }
    }

    /// Each one is rejected by the oracle at that byte (corpus/negative/m2c).
    #[test]
    fn invalid_types_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT 1::", 10),
            ("SELECT 1::;", 10),
            ("SELECT 1::1", 10),
            ("SELECT 1::(int)", 10),
            ("SELECT 1::select", 10),
            ("SELECT 1::coalesce", 10),
            ("SELECT 1::national", 18),
            ("SELECT 1::national varchar", 19),
            ("SELECT 1::int(", 13),
            ("SELECT 1::float(0", 17),
            ("SELECT 1::float(1.5)", 16),
            ("SELECT 1::char(2147483648)", 15),
            ("SELECT 1::bit varying varying", 22),
            ("SELECT 1::int varying", 14),
            ("SELECT 1::int[1:2]", 15),
            ("SELECT 1::int ARRAY[]", 20),
            ("SELECT 1::int ARRAY[3][4]", 22),
            ("SELECT 1::int[3] ARRAY", 17),
            ("SELECT 1::a()", 12),
            ("SELECT 1::a(1 2)", 14),
            ("SELECT 1::a.", 12),
            ("SELECT 1::a.*", 12),
            ("SELECT 1::int.x", 13),
            ("SELECT 1::int 2", 14),
            ("SELECT (1::int a)", 15),
            ("SELECT 1::a(1::int(2))", 18),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// The lookahead's `_LA` tokens are no type name and no attribute name,
    /// though they keep their keyword's category: the oracle rejects these
    /// at the keyword, and accepts the same keyword when it is not rewritten.
    #[test]
    fn la_tokens_are_no_type_name() {
        for (sql, offset) in [
            ("SELECT 1::nulls first", 10),
            ("SELECT 1::format json", 10),
            ("SELECT 1::without time", 10),
            ("SELECT 1::a.with time", 12),
            ("SELECT 1::a.nulls first", 12),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
        assert_eq!(
            target_value("SELECT 1::nulls"),
            Ok(cast(int_const(1, 7), &["nulls"], vec![], &[], [8, 10]))
        );
    }

    /// `SELECT NULL::<t>`: the cast at 11, its type name at `location`.
    fn null_cast(names: &[&str], typmods: Vec<Node>, bounds: &[i32], location: i32) -> Node {
        let null = Node {
            node: Some(node::Node::AConst(AConst {
                isnull: true,
                location: 7,
                val: None,
            })),
        };
        cast(null, names, typmods, bounds, [11, location])
    }

    /// The `typmods` `dump-ast` prints for `SELECT NULL::interval <form>`
    /// (pg_query 6.1.1): `INTERVAL_MASK` of each field, at the first field
    /// (byte 22), then the `SECOND` precision at its `Iconst`.
    #[test]
    fn interval_typmods_match_the_oracle_dump() {
        for (form, typmods) in [
            ("", vec![]),
            ("(3)", vec![(32767, -1), (3, 22)]),
            (" year", vec![(4, 22)]),
            (" month", vec![(2, 22)]),
            (" day", vec![(8, 22)]),
            (" hour", vec![(1024, 22)]),
            (" minute", vec![(2048, 22)]),
            (" second", vec![(4096, 22)]),
            (" second(3)", vec![(4096, 22), (3, 29)]),
            (" year to month", vec![(6, 22)]),
            (" day to hour", vec![(1032, 22)]),
            (" day to minute", vec![(3080, 22)]),
            (" day to second", vec![(7176, 22)]),
            (" day to second(3)", vec![(7176, 22), (3, 36)]),
            (" hour to minute", vec![(3072, 22)]),
            (" hour to second", vec![(7168, 22)]),
            (" hour to second(2)", vec![(7168, 22), (2, 37)]),
            (" minute to second", vec![(6144, 22)]),
            (" minute to second(6)", vec![(6144, 22), (6, 39)]),
        ] {
            let sql = format!("SELECT NULL::interval{form}");
            let typmods = typmods
                .into_iter()
                .map(|(ival, at)| int_const(ival, at))
                .collect();
            assert_eq!(
                target_value(&sql),
                Ok(null_cast(&["pg_catalog", "interval"], typmods, &[], 13)),
                "{sql}"
            );
        }
    }

    /// ConstDatetime: the name each time-zone spelling picks, and the
    /// precision at its `Iconst`. JsonType and SETOF (whose type name is at
    /// the type after `SETOF`).
    #[test]
    fn datetime_json_setof_trees_match_the_oracle_dump() {
        for (sql, name, typmods) in [
            ("SELECT NULL::time", "time", vec![]),
            ("SELECT NULL::time(3)", "time", vec![int_const(3, 18)]),
            ("SELECT NULL::time with time zone", "timetz", vec![]),
            ("SELECT NULL::time without time zone", "time", vec![]),
            (
                "SELECT NULL::time(3) with time zone",
                "timetz",
                vec![int_const(3, 18)],
            ),
            (
                "SELECT NULL::time(3) without time zone",
                "time",
                vec![int_const(3, 18)],
            ),
            ("SELECT NULL::timestamp", "timestamp", vec![]),
            (
                "SELECT NULL::timestamp with time zone",
                "timestamptz",
                vec![],
            ),
            (
                "SELECT NULL::timestamp without time zone",
                "timestamp",
                vec![],
            ),
            (
                "SELECT NULL::timestamp(6) with time zone",
                "timestamptz",
                vec![int_const(6, 23)],
            ),
            ("SELECT NULL::json", "json", vec![]),
        ] {
            assert_eq!(
                target_value(sql),
                Ok(null_cast(&["pg_catalog", name], typmods, &[], 13)),
                "{sql}"
            );
        }
        let mut setof = null_cast(&["pg_catalog", "int4"], vec![], &[], 19);
        if let Some(node::Node::TypeCast(cast)) = setof.node.as_mut() {
            if let Some(type_name) = cast.type_name.as_mut() {
                type_name.setof = true;
            }
        }
        assert_eq!(target_value("SELECT NULL::setof int"), Ok(setof));
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""` (corpus/negative/m2c).
    #[test]
    fn invalid_datetime_interval_json_setof_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT 1::interval year to day", "day"),
            ("SELECT 1::interval year to second", "second"),
            ("SELECT 1::interval day to day", "day"),
            ("SELECT 1::interval minute to hour", "hour"),
            ("SELECT 1::interval year to", ""),
            ("SELECT 1::interval day to second(", ""),
            ("SELECT 1::interval day to second(1", ""),
            ("SELECT 1::interval second()", ")"),
            ("SELECT 1::interval hour(2)", "("),
            ("SELECT 1::interval second(3)(4)", "("),
            ("SELECT 1::interval(1)(2)", "("),
            ("SELECT 1::interval()", ")"),
            ("SELECT 1::interval(a)", "a"),
            ("SELECT 1::interval(1.5)", "1.5"),
            ("SELECT 1::interval(1,2)", ","),
            ("SELECT 1::interval(1", ""),
            ("SELECT 1::interval(-1)", "-"),
            ("SELECT 1::interval($1)", "$1"),
            ("SELECT 1::interval(2147483648)", "2147483648"),
            ("SELECT 1::interval.x", "."),
            ("SELECT 1::a(1::interval year to)", ")"),
            ("SELECT 1::time with time", ""),
            ("SELECT 1::time without time", ""),
            ("SELECT 1::time with ordinality", "ordinality"),
            ("SELECT 1::timestamp with time zone(3)", "("),
            ("SELECT 1::time(3)(4)", "("),
            ("SELECT 1::time(a)", "a"),
            ("SELECT 1::time()", ")"),
            ("SELECT 1::time(1,2)", ","),
            ("SELECT 1::time(-1)", "-"),
            ("SELECT 1::time(2147483648)", "2147483648"),
            ("SELECT 1::timestamp(1", ""),
            ("SELECT 1::time.x", "."),
            ("SELECT 1::json(1)", "("),
            ("SELECT 1::json.x", "."),
            ("SELECT 1::setof", ""),
            ("SELECT 1::setof setof int", "setof"),
            ("SELECT 1::setof 1", "1"),
            ("SELECT 1::setof(int)", "("),
            ("SELECT 1::setof int[] array", "array"),
        ] {
            let offset = if at.is_empty() {
                sql.len()
            } else {
                sql.rfind(at).expect("the token is in the SQL")
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// A typed literal's string or `$n` at its own token.
    fn sval(sval: &str, location: i32) -> Node {
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Sval(PgString { sval: sval.into() })),
            })),
        }
    }

    /// `makeStringConstCast` / `makeParamRefCast`: a `TypeCast` at -1, the
    /// type name at `at`.
    fn literal(value: Node, names: &[&str], typmods: Vec<Node>, at: i32) -> Node {
        cast(value, names, typmods, &[], [-1, at])
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every form in corpus/sql/m2c/typed_literals.sql.
    #[test]
    fn typed_literal_trees_match_the_oracle_dump() {
        let param = |number, location| Node {
            node: Some(node::Node::ParamRef(crate::protobuf::ParamRef {
                number,
                location,
            })),
        };
        for (sql, tree) in [
            (
                "SELECT text 'x'",
                literal(sval("x", 12), &["text"], vec![], 7),
            ),
            (
                "SELECT a.b $2",
                literal(param(2, 11), &["a", "b"], vec![], 7),
            ),
            (
                "SELECT a.b(1, $1) 'x'",
                literal(
                    sval("x", 18),
                    &["a", "b"],
                    vec![int_const(1, 11), param(1, 14)],
                    7,
                ),
            ),
            // ConstBit and ConstCharacter: no length, no typmods.
            (
                "SELECT bit 'x'",
                literal(sval("x", 11), &["pg_catalog", "bit"], vec![], 7),
            ),
            (
                "SELECT char 'x'",
                literal(sval("x", 12), &["pg_catalog", "bpchar"], vec![], 7),
            ),
            (
                "SELECT N'x'",
                literal(sval("x", 8), &["pg_catalog", "bpchar"], vec![], 7),
            ),
            (
                "SELECT char(3) 'x'",
                literal(
                    sval("x", 15),
                    &["pg_catalog", "bpchar"],
                    vec![int_const(3, 12)],
                    7,
                ),
            ),
            (
                "SELECT numeric(10, 2) $1",
                literal(
                    param(1, 22),
                    &["pg_catalog", "numeric"],
                    vec![int_const(10, 15), int_const(2, 19)],
                    7,
                ),
            ),
            // ConstInterval: the fields after the value are its typmods.
            (
                "SELECT interval '1' day",
                literal(
                    sval("1", 16),
                    &["pg_catalog", "interval"],
                    vec![int_const(8, 20)],
                    7,
                ),
            ),
            (
                "SELECT interval(2) '1'",
                literal(
                    sval("1", 19),
                    &["pg_catalog", "interval"],
                    vec![int_const(32767, -1), int_const(2, 16)],
                    7,
                ),
            ),
        ] {
            assert_eq!(target_value(sql), Ok(tree), "{sql}");
        }
        // A cast after a typed literal wraps it.
        let inner = literal(sval("x", 12), &["text"], vec![], 7);
        assert_eq!(
            target_value("SELECT text 'x'::int"),
            Ok(cast(inner, &["pg_catalog", "int4"], vec![], &[], [15, 17]))
        );
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""` (corpus/negative/m2c/typed_*.sql).
    #[test]
    fn invalid_typed_literals_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT INTERVAL '1' YEAR TO DAY", "DAY"),
            ("SELECT INT(1) 'x'", "("),
            ("SELECT N'x' 'y'", "'y'"),
            ("SELECT a 'x' $1", "$1"),
            ("SELECT text 'x'.a", "."),
            ("SELECT text 'x'[1]", "["),
            ("SELECT text 'x'(1)", "("),
            ("SELECT interval 'x' day(1)", "("),
            ("SELECT interval(3)", ""),
            ("SELECT interval(3) 1", "1"),
            ("SELECT numeric(1) 1", "1"),
            ("SELECT char(3)", ""),
            ("SELECT double precision(1) 'x'", "("),
            ("SELECT a(1,) 'x'", ")"),
            ("SELECT a(b => 1 2) 'x'", "2"),
            ("SELECT coalesce 'x'", "'x'"),
            ("SELECT national $1", "$1"),
            ("SELECT (a 'x' 'y')", "'y'"),
        ] {
            let offset = if at.is_empty() {
                sql.len()
            } else {
                sql.rfind(at).expect("the token is in the SQL")
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
        // gram.y's action rejects a named argument once the string is read,
        // at the argument (`parser_errposition(arg->location)`).
        for (sql, offset) in [
            ("SELECT a(b => 1) 'x'", 9),
            ("SELECT a(1, c := 2) $1", 12),
            ("SELECT a(left => 1, b => 2) 'x' 'y'", 9),
        ] {
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: "type modifier cannot have parameter name".into(),
                    offset
                }),
                "{sql}"
            );
        }
    }

    /// A `func_name` and its arguments with no string or `$n` after the `)`
    /// is a function call (parser/func.rs). What M3 builds in or after one
    /// is Unsupported: `OVER`, whatever decorations come first, after it
    /// and after a call in its arguments (an XML call there was the
    /// placeholder until M2e-9 built it); also inside a typed literal's
    /// arguments.
    #[test]
    fn function_calls_are_unsupported() {
        for (sql, offset) in [
            ("SELECT a(f(b) OVER ())", 14),
            ("SELECT a.b(1, c => f(b) OVER ())", 24),
            ("SELECT a(b := 1) OVER ()", 17),
            ("SELECT a(1) OVER ()", 12),
            ("SELECT a(DISTINCT 1) OVER w", 21),
            ("SELECT a(VARIADIC b) FILTER (WHERE c) OVER ()", 38),
            ("SELECT a(1 ORDER BY 1) OVER ()", 23),
            ("SELECT a(f(b) OVER ()) 'x'", 14),
            ("SELECT left(f(1) OVER ())", 17),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// `OPERATOR '('` at an expression start is qual_Op (M2d-3), never a
    /// typed literal or a call, wherever the expression is: the oracle
    /// rejects each of these at the byte named, inside `any_operator`
    /// (a ColId with no `.`, or a constant). As a name or a type it stays
    /// one.
    #[test]
    fn operator_paren_is_qual_op() {
        for (sql, offset) in [
            ("SELECT operator(a) 'x'", 17),
            ("SELECT OPERATOR(a) 'x'", 17),
            ("SELECT operator(54) 'x'", 16),
            ("SELECT operator(1) $1", 16),
            ("SELECT operator(1, 2) $1", 16),
            ("SELECT operator(a)", 17),
            ("SELECT operator (1) 'x'", 17),
            ("SELECT (operator(1) 'x')", 17),
            ("SELECT a[operator(1) 'x']", 18),
            ("SELECT CAST(operator(1) 'x' AS int)", 21),
            ("SELECT 1::t(operator(1) 'x')", 21),
            ("SELECT f(operator(1) 'x') 'y'", 18),
            ("SELECT 1, operator(1) $1", 19),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
        // A whole qual_Op is a prefix operator (parser/operators.rs has
        // the trees): `t.*` over `$1`, `+` over `'x'`.
        for sql in [
            "SELECT operator(t.*) $1",
            "SELECT OPERATOR(pg_catalog.-) 1",
            "SELECT operator(+) 'x'",
        ] {
            assert!(parse(sql).is_ok(), "parse({sql:?}) must be Ok");
        }
        for sql in [
            "SELECT operator 'x'",
            "SELECT operator $1",
            "SELECT operator",
            "SELECT operator.a(1) 'x'",
            "SELECT a.operator(1) 'x'",
            "SELECT 1::operator(54)",
            "SELECT CAST(1 AS operator(54))",
        ] {
            assert!(parse(sql).is_ok(), "parse({sql:?}) must be Ok");
        }
    }

    /// Typed literals read each token once: input of about a MiB, deep or
    /// long, parses (or fails) in well under the bound. A parser that read
    /// an argument list again after its `)`, or a name chain again per
    /// part, would be quadratic here.
    #[test]
    fn typed_literals_parse_in_linear_time() {
        let n = 100_000;
        let cases = [
            format!("SELECT a({}1) 'x'", "1, ".repeat(n)),
            format!("SELECT {}a 'x'", "a.".repeat(n)),
            format!("SELECT {}a", "a.".repeat(n)),
            format!("SELECT {}a(1)", "a.".repeat(n)),
            format!("SELECT {}a 'x'", "a 'x', ".repeat(n)),
            format!("SELECT a({}1)", "b 'x', ".repeat(n)),
            format!("SELECT {}1{}", "a(".repeat(n), ") 'x'".repeat(n)),
            format!("SELECT {}1{}", "numeric(".repeat(n), ") '1'".repeat(n)),
        ];
        for sql in &cases {
            let started = std::time::Instant::now();
            let result = parse(sql);
            let elapsed = started.elapsed();
            assert!(
                elapsed < std::time::Duration::from_secs(5),
                "{} bytes took {elapsed:?}: {:?}",
                sql.len(),
                result.map(|_| ())
            );
        }
        assert!(parse(&cases[0]).is_ok());
        assert!(parse(&cases[1]).is_ok());
        assert!(matches!(
            parse(&cases[6]),
            Err(Error::RecursionLimit { limit: 256, .. })
        ));
    }

    /// What may follow a cast that is not built yet is Unsupported at its
    /// first token. A keyword after a cast that no target takes is a syntax
    /// error at it, as the oracle reports: which keyword may follow an
    /// expression is the target list's call (parser/mod.rs,
    /// `NEVER_AFTER_TARGET`), not the type's.
    #[test]
    fn unbuilt_types_are_unsupported() {
        let result = parse("SELECT 1::int in (SELECT 1 FROM t WINDOW w AS ())");
        assert!(
            matches!(&result, Err(Error::Unsupported { offset: 34, .. })),
            "{result:?}"
        );
        for (sql, offset) in [
            ("SELECT 1::interval(1) year", 22),
            ("SELECT 1::interval month to day", 25),
            ("SELECT 1::time with /*d*/ time zone", 15),
            ("SELECT 1::double precision precision", 27),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// `CAST(x AS t)`: a `TypeCast` at the `CAST` keyword, as `dump-ast`
    /// prints it (pg_query 6.1.1); `::` after it wraps it. The oracle side
    /// compares every form in corpus/sql/m2c/typecast.sql.
    #[test]
    fn cast_expr_trees_match_the_oracle_dump() {
        assert_eq!(
            target_value("SELECT CAST(1 AS int)"),
            Ok(cast(
                int_const(1, 12),
                &["pg_catalog", "int4"],
                vec![],
                &[],
                [7, 17]
            ))
        );
        let inner = cast(int_const(1, 17), &["a"], vec![], &[], [12, 22]);
        let middle = cast(inner, &["b"], vec![], &[], [7, 28]);
        assert_eq!(
            target_value("SELECT CAST(CAST(1 AS a) AS b)::c"),
            Ok(cast(middle, &["c"], vec![], &[], [30, 32]))
        );
        assert_eq!(
            target_value("SELECT CAST(1 AS a(2)[])"),
            Ok(cast(
                int_const(1, 12),
                &["a"],
                vec![int_const(2, 19)],
                &[-1],
                [7, 17]
            ))
        );
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""` (corpus/negative/m2c/castfn_*.sql).
    #[test]
    fn invalid_cast_exprs_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT CAST(1 AS)", ")"),
            ("SELECT CAST(1)", ")"),
            ("SELECT CAST()", ")"),
            ("SELECT CAST(", ""),
            ("SELECT CAST(1 AS", ""),
            ("SELECT CAST(1 AS int", ""),
            ("SELECT CAST(1 AS int;", ";"),
            ("SELECT CAST(AS int)", "AS"),
            ("SELECT CAST(1 x AS int)", "x"),
            ("SELECT CAST(1 'x' AS int)", "'x'"),
            ("SELECT CAST(1, 2 AS int)", ","),
            ("SELECT CAST(1 AS int, text)", ","),
            ("SELECT CAST(1 AS int::text)", "::"),
            ("SELECT CAST(1 AS int a)", "a"),
            ("SELECT CAST(1 AS interval(1) year)", "year"),
            ("SELECT CAST(1 AS time with /*d*/ time zone)", "with"),
            ("SELECT CAST(1 AS int[1:2])", ":"),
            ("SELECT CAST(1 AS a(1)", ""),
            ("SELECT CAST(1 AS int).f", "."),
            ("SELECT CAST(1 AS int)[1]", "["),
            ("SELECT CAST(1 AS int)(1)", "(1"),
            ("SELECT CAST(1 AS int)::int.f", "."),
            ("SELECT 1::a(CAST(1 AS int).b)", "."),
            ("SELECT a[CAST(1 AS int)[1]]", "[1]]"),
            ("SELECT (CAST(1 AS int) a)", "a"),
            ("SELECT cast", ""),
            ("SELECT cast 1", "1"),
            ("SELECT cast.a", "."),
            ("SELECT cast(1)", ")"),
        ] {
            let offset = if at.is_empty() {
                sql.len()
            } else {
                sql.rfind(at).expect("the token is in the SQL")
            };
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// What may go on with a `CAST`'s `a_expr` is not built yet: a keyword,
    /// an operator. Unsupported at that token.
    #[test]
    fn unbuilt_cast_operands_are_unsupported() {
        for (sql, offset) in [
            ("SELECT CAST(1 int)", 14),
            (
                "SELECT CAST(1 in (SELECT 1 FROM t WINDOW w AS ()) AS int)",
                34,
            ),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// 256 KiB, the bound the parenthesis tests in parser/mod.rs hold. Any
    /// input up to `max_depth`, in any mix of parentheses, type modifiers and
    /// casts, must give `Ok` or `RecursionLimit` on a debug thread this
    /// small, never a stack overflow.
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_child`] parse one [`deep_sql`] case.
    const STACK_CASE: &str = "PG_PARSER_TYPENAME_STACK_CASE";

    /// The SQL of a deep case `"<shape> <levels> <casts>"`: `levels` bracket
    /// levels of the shape, then `casts` chained `::a`.
    ///
    /// - `parens`: `((1))`, one level per `(`;
    /// - `typmods`: `1::a(1::a(1))`, one level per modifier list;
    /// - `paren_typmod`: `(1::a((1::a(1))))`, a parenthesis around each
    ///   cast whose modifier holds the next one: two levels per repeat;
    /// - `typmod_paren`: `1::a((1::a((1))))`: a modifier holding a
    ///   parenthesized cast, two levels per repeat;
    /// - `cast_typmod`: `1::b::a(1::b::a(1))`: a chained cast before each
    ///   modifier list, so the tree is two casts high per level;
    /// - `datetime_paren`: `1::time(1) with time zone::interval day to
    ///   second(2)::setof a((...))`: the M2c-7 types chained before a
    ///   modifier list holding a parenthesis, two levels per repeat;
    /// - `subscripts`: `a[a[1]]`, one level per `[` (M2c-9), and the tree
    ///   two nodes high per level (`A_Indirection`, `A_Indices`);
    /// - `slices`: `a[:a[:1]]`, the same through a slice's upper bound;
    /// - `param_subscripts`: `$1[1:$1[1:1]]`, through a `$n`'s subscript;
    /// - `paren_fields`: `((1).b).b`, one level per `(`, an
    ///   `A_Indirection` over each parenthesis;
    /// - `paren_subscripts`: `((1)[1])[1]`, the same with subscripts;
    /// - `subscript_parens`: `a[(a[(1)])]`, two levels per repeat;
    /// - `subscript_typmods`: `a[1::a(a[1::a(1)].b)].b`: a subscript
    ///   holding a cast whose modifier holds the next one, two levels per
    ///   repeat;
    /// - `cast_exprs`: `CAST(CAST(1 AS a) AS a)`, one level per `CAST` (M2c-10);
    /// - `cast_expr_typmods`: `CAST(1 AS a(CAST(1 AS a(1))))`: a `CAST`
    ///   whose type modifier holds the next one, two levels per repeat;
    /// - `cast_expr_parens`: `CAST((CAST((1) AS a)) AS a)`, two levels per
    ///   repeat;
    /// - `cast_expr_operand_typmods`: `CAST(1::a(CAST(1::a(1) AS a)) AS a)`:
    ///   the `CAST`'s operand is a cast whose modifier holds the next one;
    /// - `cast_expr_subscripts`: `a[CAST(a[CAST(1 AS a)]::a AS a)]::a`,
    ///   two levels and four nodes per repeat;
    /// - `literals`: `a(a(1) 'x') 'x'`, typed literals (M2c-11) nested in
    ///   their arguments, one level and one node per `(`;
    /// - `const_literals`: `numeric(numeric(1) '1') '1'`, the same through a
    ///   `ConstTypename`'s modifiers;
    /// - `literal_parens`: `a((a((1)) 'x')) 'x'`, two levels per repeat;
    /// - `literal_subscripts`: `a[b(a[b(1) 'x']) 'x']`, two levels and three
    ///   nodes per repeat;
    /// - `literal_typmods`: `1::t(a(1::t(a(1) 'x')) 'x')`, two levels and
    ///   two nodes per repeat;
    /// - `literal_cast_exprs`: `CAST(a(CAST(a(1) 'x' AS t)) 'x' AS t)`, two
    ///   levels and two nodes per repeat;
    /// - `literal_casts`: `a(a(1) 'x'::b) 'x'::b`, one level and two nodes
    ///   per `(`;
    /// - `calls`: `f(f(1))`, function calls (M2e-2) nested in their first
    ///   argument, one level and one node per `(`;
    /// - `call_args`: `f(1, f(1, 1))`, the same in a later argument.
    fn deep_sql(case: &str) -> String {
        let fields: Vec<&str> = case.split(' ').collect();
        let [shape, levels, casts] = fields.as_slice() else {
            panic!("case {case:?}");
        };
        let levels: usize = levels.parse().expect("levels");
        let casts: usize = casts.parse().expect("casts");
        let nest_around = |open: &str, inner: &str, close: &str, repeats: usize| {
            format!("{}{inner}{}", open.repeat(repeats), close.repeat(repeats))
        };
        let nest = |open: &str, close: &str, repeats: usize| nest_around(open, "1", close, repeats);
        let body = match *shape {
            "parens" => nest("(", ")", levels),
            "typmods" => nest("1::a(", ")", levels),
            "paren_typmod" => nest("(1::a(", "))", levels / 2),
            "typmod_paren" => nest("1::a((", "))", levels / 2),
            "cast_typmod" => nest("1::b::a(", ")", levels),
            "datetime_paren" => nest(
                "1::time(1) with time zone::interval day to second(2)::setof a((",
                "))",
                levels / 2,
            ),
            "subscripts" => nest("a[", "]", levels),
            "slices" => nest("a[:", "]", levels),
            "param_subscripts" => nest("$1[1:", "]", levels),
            "paren_fields" => nest("(", ").b", levels),
            "paren_subscripts" => nest("(", ")[1]", levels),
            "subscript_parens" => nest("a[(", ")]", levels / 2),
            "subscript_typmods" => nest("a[1::a(", ")].b", levels / 2),
            "cast_exprs" => nest("CAST(", " AS a)", levels),
            "cast_expr_typmods" => nest("CAST(1 AS a(", "))", levels / 2),
            "cast_expr_parens" => nest("CAST((", ") AS a)", levels / 2),
            "cast_expr_operand_typmods" => nest("CAST(1::a(", ") AS a)", levels / 2),
            "cast_expr_subscripts" => nest("a[CAST(", " AS a)]::a", levels / 2),
            "literals" => nest("a(", ") 'x'", levels),
            "const_literals" => nest("numeric(", ") '1'", levels),
            "literal_parens" => nest("a((", ")) 'x'", levels / 2),
            "literal_subscripts" => nest("a[b(", ") 'x']", levels / 2),
            "literal_typmods" => nest("1::t(a(", ") 'x')", levels / 2),
            "literal_cast_exprs" => nest("CAST(a(", ") 'x' AS t)", levels / 2),
            "literal_casts" => nest("a(", ") 'x'::b", levels),
            // M2e-2: function calls nested in their arguments.
            "calls" => nest("f(", ")", levels),
            "call_args" => nest("f(1, ", ")", levels),
            // M2c-12: the innermost expression is a keyword rule's syntax
            // error, raised at the deepest level of each recursion.
            // (M2e-4: was `case 'x'`; CASE is built and opens a level.)
            "parens_unique" => nest_around("(", "unique 'x'", ")", levels),
            "literals_star" => nest_around("a(1, ", "*", ") 'x'", levels),
            "typmods_type_func" => nest_around("1::a(", "left", ")", levels),
            "subscripts_value_function" => nest_around("a[", "current_date.a", "]", levels),
            "casts_never_starts" => nest_around("CAST(", "and", " AS a)", levels),
            _ => panic!("shape {shape:?}"),
        };
        format!("SELECT {body}{}", "::a".repeat(casts))
    }

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set, parse
    /// that case on a [`SMALL_STACK`] thread and print the outcome. Without
    /// it (a normal test run) it does nothing.
    #[test]
    fn stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let outcome = std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(move || match parse(&deep_sql(&case)) {
                Ok(_) => "Ok".to_owned(),
                Err(e) => format!("{e:?}"),
            })
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked");
        println!("OUTCOME {outcome}");
    }

    /// Parse `case` ([`deep_sql`]) on a [`SMALL_STACK`] thread in a child
    /// process (this test binary, running only [`stack_child`]), so a stack
    /// overflow, which aborts the process, fails the calling test instead
    /// of ending the test run. `"Ok"` or the error's `Debug` text.
    pub(in crate::parser) fn outcome_in_child(case: &str) -> String {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::typename::tests::stack_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STACK_CASE, case)
            .output()
            .expect("run the child test");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "case {case:?} on a {SMALL_STACK}-byte stack: the child died ({}), so the \
             parser overflowed its stack: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
            .lines()
            .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
            .unwrap_or_else(|| panic!("case {case:?}: no outcome in {stdout}"))
            .to_owned()
    }

    fn limit_at(offset: usize) -> String {
        format!("{:?}", Error::RecursionLimit { limit: 256, offset })
    }

    /// Every shape at `max_depth` levels gives `Ok` (or, for `cast_typmod`,
    /// whose tree is twice as high, the height bound), and past it
    /// `RecursionLimit`, on a [`SMALL_STACK`] debug thread: the deepest
    /// recursion each shape reaches, with no stack overflow.
    #[test]
    fn deep_mixes_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for (shape, at_max) in [
            ("parens", true),
            ("typmods", true),
            ("paren_typmod", true),
            ("typmod_paren", true),
            ("cast_typmod", false),
            ("datetime_paren", true),
            ("cast_exprs", true),
            ("cast_expr_typmods", true),
            ("cast_expr_parens", true),
            ("cast_expr_operand_typmods", true),
            ("cast_expr_subscripts", false),
            ("literals", true),
            ("const_literals", true),
            ("literal_parens", true),
            ("literal_subscripts", false),
            ("literal_typmods", true),
            ("literal_cast_exprs", true),
            ("literal_casts", false),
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
        // A keyword rule's error at the deepest level (M2c-12): a syntax
        // error within the bound, RecursionLimit past it.
        for shape in [
            "parens_unique",
            "literals_star",
            "typmods_type_func",
            "subscripts_value_function",
            "casts_never_starts",
        ] {
            for levels in [max, max + 2, 100_000] {
                let outcome = outcome_in_child(&format!("{shape} {levels} 0"));
                let want = if levels == max {
                    "Syntax {"
                } else {
                    "RecursionLimit { limit: 256,"
                };
                assert!(outcome.starts_with(want), "{shape} x{levels}: {outcome}");
            }
        }
        // Half as many levels keeps the cast_typmod tree at the bound.
        assert_eq!(
            outcome_in_child(&format!("cast_typmod {} 0", max / 2)),
            "Ok"
        );
        // A cast_expr_subscripts repeat is 4 nodes (the `CAST`, the
        // `A_Indices`, the `A_Indirection` and the `::`), so 64 repeats
        // (128 levels) are 256 high; one more repeat is 257 at its `CAST`.
        assert_eq!(outcome_in_child("cast_expr_subscripts 128 0"), "Ok");
        assert_eq!(
            outcome_in_child("cast_expr_subscripts 130 0"),
            limit_at(7 + 2)
        );
    }

    /// `max_depth` nested typed literals parse; one more is RecursionLimit
    /// at its `(`. A typed literal is one node high, so a chain of `::`
    /// casts after nested ones counts from there, and a typed literal over
    /// modifiers `max_depth` high is RecursionLimit at its first token.
    #[test]
    fn nested_typed_literals_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        assert_eq!(outcome_in_child(&format!("literals {max} 0")), "Ok");
        // `SELECT ` is 7 bytes; the `(` of level 257 ends 256 `a(` and an `a`.
        for levels in [max + 1, 100_000] {
            assert_eq!(
                outcome_in_child(&format!("literals {levels} 0")),
                limit_at(7 + 2 * max + 1)
            );
        }
        // 200 nested literals are 200 high: 56 `::a` after them parse, and
        // the 57th is RecursionLimit at its `::` (height 257).
        let chain_start = 7 + 2 * 200 + 1 + 5 * 200;
        assert_eq!(outcome_in_child("literals 200 56"), "Ok");
        assert_eq!(
            outcome_in_child("literals 200 100"),
            limit_at(chain_start + 3 * 56)
        );
        // 128 levels of `a(...) 'x'::b` are 256 high. With 129, the
        // outermost literal is 257 high: RecursionLimit at its first token.
        assert_eq!(outcome_in_child("literal_casts 128 0"), "Ok");
        assert_eq!(outcome_in_child("literal_casts 129 0"), limit_at(7));
        let opts = |max_depth| ParserOptions { max_depth };
        let deep = format!("SELECT a(1{}) 'x'", "::b".repeat(3));
        assert!(parse_with_options(&deep, opts(4)).is_ok());
        assert_eq!(
            parse_with_options(&deep, opts(3)),
            Err(Error::RecursionLimit {
                limit: 3,
                offset: 7
            })
        );
    }

    /// `max_depth` nested `CAST`s parse; one more is RecursionLimit at its
    /// `(`, and 10^5 fail the same way.
    #[test]
    fn nested_cast_exprs_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        assert_eq!(outcome_in_child(&format!("cast_exprs {max} 0")), "Ok");
        // `SELECT ` is 7 bytes; the `(` of level 257 ends 256 `CAST(`.
        for levels in [max + 1, 100_000] {
            assert_eq!(
                outcome_in_child(&format!("cast_exprs {levels} 0")),
                limit_at(7 + 5 * max + 4)
            );
        }
    }

    /// A `CAST` is one `TypeCast` high, so `::` casts after nested `CAST`s
    /// count from there: 200 nested `CAST`s then 100 `::a` stop at the
    /// 57th `::` (height 257), as after 200 nested type modifiers.
    #[test]
    fn casts_over_nested_cast_exprs_are_bounded() {
        // 200 `CAST(`, the `1`, 200 ` AS a)`, then the chain.
        let chain_start = 7 + 5 * 200 + 1 + 6 * 200;
        assert_eq!(
            outcome_in_child("cast_exprs 200 100"),
            limit_at(chain_start + 3 * 56)
        );
        assert_eq!(outcome_in_child("cast_exprs 200 56"), "Ok");
    }

    /// `max_depth` chained casts parse; one more is RecursionLimit at its
    /// `::`. 10^5 of them fail the same way on a small stack: the tree never
    /// grows past the bound, so dropping it cannot overflow the stack.
    #[test]
    fn chained_casts_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        // `SELECT ` is 7 bytes, `1` the 8th; each cast is 3.
        assert_eq!(outcome_in_child(&format!("parens 0 {max}")), "Ok");
        for casts in [max + 1, 100_000] {
            assert_eq!(
                outcome_in_child(&format!("parens 0 {casts}")),
                limit_at(8 + 3 * max)
            );
        }
        let chained = |casts: usize| format!("SELECT 1{}", "::a".repeat(casts));
        for max_depth in [0, 1, 3] {
            let opts = ParserOptions { max_depth };
            assert!(parse_with_options(&chained(max_depth), opts).is_ok());
            assert!(matches!(
                parse_with_options(&chained(max_depth + 1), opts),
                Err(Error::RecursionLimit { .. })
            ));
        }
    }

    /// Type modifiers open a nesting level at their `(`: `max_depth` levels
    /// parse, one more is RecursionLimit at its `(`, and 10^5 fail the same
    /// way.
    #[test]
    fn nested_type_modifiers_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        assert_eq!(outcome_in_child(&format!("typmods {max} 0")), "Ok");
        // The `(` of level 257: 7 bytes, then 256 repeats of `1::a(`, then `1::a`.
        for levels in [max + 1, 100_000] {
            assert_eq!(
                outcome_in_child(&format!("typmods {levels} 0")),
                limit_at(7 + 5 * max + 4)
            );
        }
    }

    /// A later cast wraps the type modifiers of an earlier one, so the tree
    /// can be higher than any bracket nesting: 200 nested modifier lists
    /// (200 casts high) then 100 chained casts is 300 casts high, with
    /// brackets only 200 deep. The height bound stops it at the 57th
    /// chained `::` (height 257), which the bracket bound alone would not;
    /// without it such input builds trees whose height grows with the square
    /// of `max_depth`.
    #[test]
    fn casts_over_deep_type_modifiers_are_bounded() {
        let chain_start = 7 + 5 * 200 + 1 + 200;
        assert_eq!(
            outcome_in_child("typmods 200 100"),
            limit_at(chain_start + 3 * 56)
        );
        assert_eq!(outcome_in_child("typmods 200 56"), "Ok");
    }

    /// A token after an argument of a `func_name`'s `(` that may go on with
    /// an expression not built is Unsupported as "token after a call
    /// argument" (M2e-13); after a cast's or a `ConstTypename`'s modifier,
    /// as "token in type modifiers". The oracle rejects each.
    #[test]
    fn unsupported_after_an_argument_says_whose() {
        let feature = |context: &str, token: &str| {
            format!("{context} starting with '{token}' (not in the seed grammar yet)")
        };
        for (sql, context, token, offset) in [
            (
                "SELECT f(a from)",
                "token after a call argument",
                "from",
                11,
            ),
            (
                "SELECT s.f(1, a placing)",
                "token after a call argument",
                "placing",
                16,
            ),
            (
                "SELECT 1::t(1 placing)",
                "token in type modifiers",
                "placing",
                14,
            ),
            (
                "SELECT numeric(1 placing) 'x'",
                "token in type modifiers",
                "placing",
                17,
            ),
        ] {
            assert_eq!(
                parse(sql).map(|_| ()),
                Err(Error::Unsupported {
                    feature: feature(context, token),
                    offset
                }),
                "{sql}"
            );
        }
    }
}
