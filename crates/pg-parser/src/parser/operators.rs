//! Operators (M2d): gram.y's precedence table as data, and the loop that
//! reads an `a_expr` from its operands and operators.
//!
//! [`Parser::parse_expr`] is the `a_expr` every caller gets: a target, the
//! inside of parentheses, `CAST(... AS`, a subscript bound, a type modifier
//! and a typed literal's argument (the oracle takes `SELECT (1+2)`,
//! `a[1+2]`, `CAST(1+2 AS int)`, `1::numeric(1+2)`, `a(1+2) 'x'`). An
//! operand is [`Parser::parse_operand`]'s (parser/expr.rs): a `c_expr` and
//! the postfix `::` and indirection after it, which bind tighter than every
//! operator here.
//!
//! **Built (M2d-1):** binary `+ - * / % ^` and prefix `+` and `-`.
//! **(M2d-2):** the comparisons `< > = <= >= <>` (and `!=`, which scan.l
//! returns as `NOT_EQUALS`, so its name is `<>`), and every other operator
//! token, gram.y's `Op` (`||`, `->>`, `@>`, `~`, ...), binary
//! (`a_expr qual_Op a_expr %prec Op`) and prefix (`qual_Op a_expr
//! %prec Op`). PostgreSQL 17 has no postfix operator: the oracle rejects
//! `SELECT a ~` and `SELECT a !` at the end of input.
//! **(M2d-3):** the qualified operator, gram.y's other `qual_Op`,
//! `OPERATOR '(' any_operator ')'`, binary and prefix, at the precedence of
//! `Op` ([`Parser::read_qual_op`]).
//! **(M2d-4):** `AND` and `OR`, each a flattened `BoolExpr`
//! ([`Parser::reduce_bool`]), and prefix `NOT` and `NOT_LA`.
//! **(M2d-5):** the IS forms, `ISNULL` and `NOTNULL`
//! ([`Parser::test_step`]): `NullTest`, `BooleanTest`, `IS [NOT] DISTINCT
//! FROM`, `IS [NOT] DOCUMENT` and `IS [NOT] [form] NORMALIZED`. `IS [NOT]
//! JSON` is M2e, Unsupported.
//! **(M2d-6):** the pattern operators `LIKE`, `ILIKE` and `SIMILAR TO`,
//! each with `NOT_LA` (`a NOT LIKE b`) and with `ESCAPE`
//! ([`Parser::pattern_step`], [`Parser::escape_step`]).
//! **(M2d-7):** `a [NOT] BETWEEN [ASYMMETRIC | SYMMETRIC] b_expr AND
//! a_expr` ([`Parser::between_step`]): the lower bound is gram.y's
//! `b_expr`, the same loop with a smaller operator set
//! ([`Operators::lower_bound`]).
//! **(M2d-8):** `a [NOT] IN (expr_list)` and `a subquery_Op sub_type
//! (a_expr)` (`= ANY (b)`, `LIKE ALL (b)`, `OPERATOR(s.=) SOME (b)`)
//! ([`Parser::in_step`], [`Parser::sub_step`]): the `(` is a barrier on
//! the stack ([`Open`]), each element is read by this same loop, and the
//! form is built at its `)` ([`Parser::close_step`]). A subquery after IN
//! or `sub_type` is a SubLink (M2e-8, [`Parser::open_list`],
//! [`Parser::push_subquery`]; parser/sublink.rs).
//! **(M2d-9):** `a COLLATE any_name`, `a AT TIME ZONE b` and `a AT LOCAL`
//! ([`Parser::collate_or_at_step`]): COLLATE and AT LOCAL are postfix forms
//! at their rows, AT TIME ZONE a left associative binary operator at AT's.
//! `OPERATOR` with no `(` after it is the one operator keyword not built:
//! it ends the expression where it stands (see [`Parser::end_operators`]).
//!
//! **No recursion per operator.** Binary and prefix operators wait on an
//! explicit stack and are reduced by [`PRECEDENCE`], as Bison does: on an
//! operator token, the pending operator on top is reduced while its level is
//! higher, or equal and left associative; equal and `%nonassoc` is a syntax
//! error at the token ([`Parser::reduce_before`]): the oracle rejects
//! `SELECT a < b < c` at the second `<` and `SELECT a <= b > c` at the `>`.
//! The rule is the row's, so every `%nonassoc` level gets it. A postfix
//! form (`IS NULL`, `ISNULL`, ...) is built over the operand on top at
//! once, with no stack entry. A BETWEEN waiting for its lower bound is a
//! barrier on the stack, as a `(` is: nothing reduces past it until its
//! `AND` ([`Parser::between_and`]); so is an IN list or an ANY operand
//! until its `)`. Only an
//! operand recurses (parentheses, `CAST`, type modifiers, subscripts), each
//! through [`Parser::enter`].
//!
//! **Depth.** A prefix operator opens a nesting level ([`Parser::enter`])
//! and closes it when it is reduced, as a `(` does: PostgreSQL's parser
//! stack holds each one, so `~ ~ ... ~ a` is bounded like `((...(1)))`.
//! A run of prefix minus tokens opens one level per [`SIGNS_PER_LEVEL`]
//! (report jtlkpl): gram.y folds each into a numeric constant, so
//! `- - ... - 1` stays a shallow tree that PostgreSQL accepts. An
//! `A_Expr` is one node higher than its tallest operand
//! ([`Parser::height`]), and one higher than `max_depth` is
//! [`Error::RecursionLimit`] at its operator token. So `1 + 1 + ...` past
//! 256 terms is RecursionLimit though PostgreSQL accepts it, and every tree
//! stays shallow enough to drop and walk on a small stack.

use super::expr::ends_expression;
use super::json::json_is_predicate;
use super::names::is_col_id;
use super::sublink::{bare_select, starts_select, sublink};
use super::{internal, is_keyword, offset_i32, Parser, SELECT_CLAUSES};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, AExpr, AExprKind, BoolExpr, BoolExprType, BoolTestType, BooleanTest,
    CoercionForm, CollateClause, FuncCall, JsonValueType, List, Node, NullTest, NullTestType,
    String as PgString, SubLinkType, Token as PgToken, XmlExpr, XmlExprOp, XmlOptionType,
};

/// How the operators of one level group (`%left`, `%right`, `%nonassoc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Associativity {
    Left,
    Right,
    NonAssoc,
}

/// One precedence declaration of gram.y: its associativity and its
/// symbols, spelled as gram.y spells them (`'+'`, `Op`, `IN_P`).
pub(super) struct Level {
    pub(super) assoc: Associativity,
    pub(super) symbols: &'static [&'static str],
}

const fn level(assoc: Associativity, symbols: &'static [&'static str]) -> Level {
    Level { assoc, symbols }
}

use Associativity::{Left, NonAssoc, Right};

/// gram.y's precedence declarations, lowest first, one row per line
/// (third_party/postgresql/gram.y, after "Precedence: lowest to highest").
/// Every level is here, built or not: a later slice gives a row's symbols
/// behaviour ([`binary_operator`], [`prefix_operator`]), never a new row.
/// `UMINUS` is no token: it is the `%prec` of the prefix `+` and `-`.
pub(super) const PRECEDENCE: [Level; 23] = [
    level(Left, &["UNION", "EXCEPT"]),
    level(Left, &["INTERSECT"]),
    level(Left, &["OR"]),
    level(Left, &["AND"]),
    level(Right, &["NOT"]),
    level(NonAssoc, &["IS", "ISNULL", "NOTNULL"]),
    level(
        NonAssoc,
        &[
            "'<'",
            "'>'",
            "'='",
            "LESS_EQUALS",
            "GREATER_EQUALS",
            "NOT_EQUALS",
        ],
    ),
    level(
        NonAssoc,
        &["BETWEEN", "IN_P", "LIKE", "ILIKE", "SIMILAR", "NOT_LA"],
    ),
    level(NonAssoc, &["ESCAPE"]),
    level(NonAssoc, &["UNBOUNDED", "NESTED"]),
    level(
        NonAssoc,
        &[
            "IDENT",
            "PARTITION",
            "RANGE",
            "ROWS",
            "GROUPS",
            "PRECEDING",
            "FOLLOWING",
            "CUBE",
            "ROLLUP",
            "SET",
            "KEYS",
            "OBJECT_P",
            "SCALAR",
            "VALUE_P",
            "WITH",
            "WITHOUT",
            "PATH",
        ],
    ),
    level(Left, &["Op", "OPERATOR"]),
    level(Left, &["'+'", "'-'"]),
    level(Left, &["'*'", "'/'", "'%'"]),
    level(Left, &["'^'"]),
    level(Left, &["AT"]),
    level(Left, &["COLLATE"]),
    level(Right, &["UMINUS"]),
    level(Left, &["'['", "']'"]),
    level(Left, &["'('", "')'"]),
    level(Left, &["TYPECAST"]),
    level(Left, &["'.'"]),
    level(
        Left,
        &[
            "JOIN", "CROSS", "LEFT", "FULL", "RIGHT", "INNER_P", "NATURAL",
        ],
    ),
];

/// The rank of `symbol` in [`PRECEDENCE`] (higher binds tighter) and its
/// associativity.
fn precedence(symbol: &str) -> Option<(usize, Associativity)> {
    PRECEDENCE.iter().enumerate().find_map(|(rank, level)| {
        level
            .symbols
            .contains(&symbol)
            .then_some((rank, level.assoc))
    })
}

/// The binary operator at `token`, if it is one: the `A_Expr` name and the
/// gram.y symbol. scan.l returns a lone `+ - * / % ^ < > =` as the
/// character itself, `<=`, `>=`, `<>` and `!=` as `LESS_EQUALS`,
/// `GREATER_EQUALS` and `NOT_EQUALS` (whose name is always `<>`: the oracle
/// gives `SELECT a != b` the name `<>`), and any other operator run as `Op`,
/// whose name is its text (`||`, `!=-` in `a!=-1`, `@-` in `a@-1`; the
/// lexer already trimmed the run as scan.l does). Every operator token is
/// a binary operator: `a_expr qual_Op a_expr` takes any `Op`.
pub(super) fn binary_operator<'a>(sql: &'a str, token: &Token) -> Option<(&'a str, &'static str)> {
    if token.kind != TokenKind::Operator {
        return None;
    }
    let text = token.text(sql);
    Some(match text {
        "+" => ("+", "'+'"),
        "-" => ("-", "'-'"),
        "*" => ("*", "'*'"),
        "/" => ("/", "'/'"),
        "%" => ("%", "'%'"),
        "^" => ("^", "'^'"),
        "<" => ("<", "'<'"),
        ">" => (">", "'>'"),
        "=" => ("=", "'='"),
        "<=" => ("<=", "LESS_EQUALS"),
        ">=" => (">=", "GREATER_EQUALS"),
        "<>" | "!=" => ("<>", "NOT_EQUALS"),
        _ => (text, "Op"),
    })
}

/// The prefix operator at `token`, if it is one: the `A_Expr` name and the
/// `%prec` of its rule, `'+' a_expr %prec UMINUS`, `'-' a_expr %prec
/// UMINUS` and `qual_Op a_expr %prec Op` (any `Op`: `~ a`, `@ - 1`). No
/// other operator token starts an `a_expr`.
pub(super) fn prefix_operator<'a>(sql: &'a str, token: &Token) -> Option<(&'a str, &'static str)> {
    match binary_operator(sql, token)? {
        (name @ ("+" | "-"), _) => Some((name, "UMINUS")),
        (name, "Op") => Some((name, "Op")),
        _ => None,
    }
}

/// The boolean operator keyword at `token`, if it is one: `a_expr AND
/// a_expr` and `a_expr OR a_expr` (M2d-4), its name and gram.y symbol.
fn bool_operator(token: &Token) -> Option<(OpName<'static>, &'static str)> {
    if is_keyword(token, PgToken::And) {
        Some((OpName::And, "AND"))
    } else if is_keyword(token, PgToken::Or) {
        Some((OpName::Or, "OR"))
    } else {
        None
    }
}

/// Whether `token` is a prefix `NOT`: gram.y's `NOT a_expr` and
/// `NOT_LA a_expr %prec NOT` (the lookahead makes `NOT` before `BETWEEN`,
/// `IN`, `LIKE`, `ILIKE` or `SIMILAR` a `NOT_LA`; the oracle takes
/// `SELECT NOT between` as NOT over the column `between`).
fn is_prefix_not(token: &Token) -> bool {
    is_keyword(token, PgToken::Not) || is_keyword(token, PgToken::NotLa)
}

/// The gram.y symbol of a keyword that starts an IS form after an operand
/// (M2d-5, [`Parser::test_step`]): `IS ...`, `ISNULL` and `NOTNULL`.
fn test_keyword(token: &Token) -> Option<&'static str> {
    if is_keyword(token, PgToken::Is) {
        Some("IS")
    } else if is_keyword(token, PgToken::Isnull) {
        Some("ISNULL")
    } else if is_keyword(token, PgToken::Notnull) {
        Some("NOTNULL")
    } else {
        None
    }
}

/// The gram.y symbol of an operator keyword that may follow an `a_expr`
/// as the left operand of a larger one, and is not built: `qual_Op`'s
/// `OPERATOR` (with no `(` after it); see [`Parser::end_operators`].
/// (`AND` and `OR` are built: [`bool_operator`]; the IS forms:
/// [`test_keyword`]; the pattern operators and `NOT_LA` before them:
/// [`pattern_keyword`]; `ESCAPE`: [`Parser::escape_step`]; `BETWEEN` and
/// `NOT_LA` before it: [`Parser::between_step`]; `IN` and `NOT_LA` before
/// it: [`Parser::in_step`]; `COLLATE`, `AT TIME ZONE` and `AT LOCAL`:
/// [`Parser::collate_or_at_step`].)
fn continuing_keyword(token: &Token) -> Option<&'static str> {
    is_keyword(token, PgToken::Operator).then_some("OPERATOR")
}

/// The pattern operator keyword at `token`, if it is one (M2d-6): its kind
/// and gram.y symbol. `NOT_LA` before one is [`Parser::pattern_step`]'s.
fn pattern_keyword(token: &Token) -> Option<(PatternKind, &'static str)> {
    if is_keyword(token, PgToken::Like) {
        Some((PatternKind::Like, "LIKE"))
    } else if is_keyword(token, PgToken::Ilike) {
        Some((PatternKind::Ilike, "ILIKE"))
    } else if is_keyword(token, PgToken::Similar) {
        Some((PatternKind::Similar, "SIMILAR"))
    } else {
        None
    }
}

/// Which pattern operator: `LIKE`, `ILIKE` or `SIMILAR TO`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PatternKind {
    Like,
    Ilike,
    Similar,
}

/// A pattern operator waiting on the stack (M2d-6).
#[derive(Clone, Copy, Debug)]
struct Pattern {
    kind: PatternKind,
    /// After `NOT_LA`: `a NOT LIKE b`.
    negated: bool,
    /// An `ESCAPE` took it ([`Parser::escape_step`]): its pattern is the
    /// operand below the top one, and the escape is on top.
    escaped: bool,
}

impl Pattern {
    /// The `A_Expr` kind and name gram.y gives the rule.
    fn expr(self) -> (AExprKind, &'static str) {
        match (self.kind, self.negated) {
            (PatternKind::Like, false) => (AExprKind::AexprLike, "~~"),
            (PatternKind::Like, true) => (AExprKind::AexprLike, "!~~"),
            (PatternKind::Ilike, false) => (AExprKind::AexprIlike, "~~*"),
            (PatternKind::Ilike, true) => (AExprKind::AexprIlike, "!~~*"),
            (PatternKind::Similar, false) => (AExprKind::AexprSimilar, "~"),
            (PatternKind::Similar, true) => (AExprKind::AexprSimilar, "!~"),
        }
    }

    /// The function the pattern operand is wrapped in, if any:
    /// `like_escape` with an `ESCAPE`, `similar_to_escape` for every
    /// `SIMILAR TO`, with or without one.
    fn escape_function(self) -> Option<&'static str> {
        match self.kind {
            PatternKind::Similar => Some("similar_to_escape"),
            PatternKind::Like | PatternKind::Ilike if self.escaped => Some("like_escape"),
            PatternKind::Like | PatternKind::Ilike => None,
        }
    }
}

/// A BETWEEN waiting on the stack (M2d-7).
#[derive(Clone, Copy, Debug)]
struct Between {
    /// After `NOT_LA`: `a NOT BETWEEN b AND c`.
    negated: bool,
    /// `BETWEEN SYMMETRIC`. (`ASYMMETRIC` is gram.y's `opt_asymmetric`:
    /// plain BETWEEN.)
    symmetric: bool,
    /// Its lower bound is being read: no `AND` yet. While so it is a
    /// barrier ([`Parser::reduce_before`]), and only a `b_expr` operator
    /// may follow an operand ([`Operators::lower_bound`]).
    lower: bool,
}

impl Between {
    /// The `A_Expr` kind and name gram.y gives the rule.
    fn expr(self) -> (AExprKind, &'static str) {
        match (self.negated, self.symmetric) {
            (false, false) => (AExprKind::AexprBetween, "BETWEEN"),
            (true, false) => (AExprKind::AexprNotBetween, "NOT BETWEEN"),
            (false, true) => (AExprKind::AexprBetweenSym, "BETWEEN SYMMETRIC"),
            (true, true) => (AExprKind::AexprNotBetweenSym, "NOT BETWEEN SYMMETRIC"),
        }
    }
}

/// `sub_type` at `token`, if it is one: whether it is `ALL` (`ANY` and
/// `SOME` are both `ANY_SUBLINK`).
fn sub_type(token: &Token) -> Option<bool> {
    if is_keyword(token, PgToken::Any) || is_keyword(token, PgToken::Some) {
        Some(false)
    } else if is_keyword(token, PgToken::All) {
        Some(true)
    } else {
        None
    }
}

/// An IN list or an ANY operand waiting on the stack for its `)` (M2d-8).
/// It is a barrier, as a `(` is ([`Parser::reduce_before`]): each element
/// is read by the same loop above it, and `,` or `)` reduces down to it
/// ([`Parser::close_step`]).
struct Open {
    kind: OpenKind,
    /// [`Operators::operands`]' length when it opened: its elements are
    /// the operands from here on, and its left operand is the one below.
    start: usize,
    /// The byte offset of the token right after its `(`: a lone element
    /// that is a whole `select_with_parens` starting there makes the form
    /// a SubLink ([`Parser::build_open`], M2e-8).
    first: usize,
    /// The byte offset of the first token of the element being read:
    /// `first`, then the token after each `,` ([`Parser::close_step`]).
    /// An `IS JSON` over the element is there ([`Parser::operand_start`],
    /// M2e-12).
    element: usize,
}

/// An IN or ANY whose `(` starts a `select_with_parens` (M2e-8), its
/// operator at byte `offset`: [`Parser::operator_step`] reads the subquery
/// next, and [`Parser::push_subquery`] builds the SubLink.
struct Subquery {
    kind: OpenKind,
    offset: usize,
}

/// What an [`Open`] builds at its `)`.
enum OpenKind {
    /// `a_expr IN_P '(' expr_list ')'`, or after `NOT_LA` (`negated`):
    /// `makeSimpleA_Expr(AEXPR_IN, "=" or "<>", $1, list, @2)`.
    In { negated: bool },
    /// `a_expr subquery_Op sub_type '(' a_expr ')'`:
    /// `makeA_Expr(AEXPR_OP_ANY or AEXPR_OP_ALL, name, $1, $5, @2)`.
    Sub { name: Vec<String>, all: bool },
}

/// The `A_Expr` name of an operator.
enum OpName<'a> {
    /// An operator token: `+`, `<>` (for `<>` and `!=`), `||`.
    Token(&'a str),
    /// `OPERATOR '(' any_operator ')'`: each `ColId` value, then the
    /// operator, as gram.y's `any_operator` lists them (`lcons`).
    Qualified(Vec<String>),
    /// `a_expr AND a_expr`: a `BoolExpr` (`makeAndExpr`).
    And,
    /// `a_expr OR a_expr`: a `BoolExpr` (`makeOrExpr`).
    Or,
    /// `NOT a_expr`, `NOT_LA a_expr`: a `BoolExpr` (`makeNotExpr`).
    Not,
    /// `a_expr IS [NOT] DISTINCT FROM a_expr`: an `A_Expr` of this kind
    /// (`AEXPR_DISTINCT`, `AEXPR_NOT_DISTINCT`) named `=`.
    Distinct(AExprKind),
    /// `LIKE`, `ILIKE`, `SIMILAR TO`, with `NOT_LA` and `ESCAPE` (M2d-6).
    Pattern(Pattern),
    /// `[NOT] BETWEEN [SYMMETRIC]` (M2d-7).
    Between(Between),
    /// An IN list or an ANY operand before its `)` (M2d-8).
    Open(Open),
    /// `a_expr AT TIME ZONE a_expr` (M2d-9): a `FuncCall` of `timezone`.
    AtTimeZone,
}

/// A postfix IS form ([`Parser::read_is_form`]), with `IS NOT` folded into
/// the test type where gram.y has one.
#[derive(Clone, Copy)]
enum Test {
    /// `IS [NOT] NULL`, `ISNULL`, `NOTNULL`: a `NullTest`.
    Null(NullTestType),
    /// `IS [NOT] TRUE`, `FALSE`, `UNKNOWN`: a `BooleanTest`.
    Bool(BoolTestType),
    /// `IS DOCUMENT`: an `XmlExpr`.
    Document,
    /// `IS [form] NORMALIZED`: a `FuncCall` of `is_normalized`, with the
    /// form's name and byte offset.
    Normalized(Option<(&'static str, usize)>),
    /// `IS JSON [type] [WITH | WITHOUT UNIQUE [KEYS]]` (M2e-12): a
    /// `JsonIsPredicate` of this item type, and whether keys are unique.
    Json(JsonValueType, bool),
}

/// What follows `IS` ([`Parser::read_is_form`]).
enum IsForm {
    /// A postfix form, and whether a `NOT` is over it (`IS NOT DOCUMENT`,
    /// `IS NOT [form] NORMALIZED`: `makeNotExpr` at the `IS`; `IS NOT
    /// JSON`: at the operand's first token, the predicate's location).
    Postfix(Test, bool),
    /// `IS [NOT] DISTINCT FROM`, a binary operator.
    Distinct(AExprKind),
}

/// An operator read and not reduced yet.
struct Pending<'a> {
    /// The `A_Expr` name.
    name: OpName<'a>,
    /// A prefix operator (`'+' a_expr`, `'-' a_expr`, `qual_Op a_expr`);
    /// else a binary operator.
    prefix: bool,
    /// Its rank in [`PRECEDENCE`]: the token's for a binary operator,
    /// its rule's `%prec` (`UMINUS`, `Op`) for a prefix one.
    rank: usize,
    /// The byte offset of its token: the `A_Expr`'s location.
    offset: usize,
    /// A prefix minus token: its place in the run of them on top of the
    /// stack, from 1 ([`SIGNS_PER_LEVEL`]). 0 for every other operator.
    signs: usize,
}

impl<'a> Pending<'a> {
    fn new(name: OpName<'a>, symbol: &str, prefix: bool, offset: usize) -> Option<Self> {
        let (rank, _) = precedence(symbol)?;
        Some(Self {
            name,
            prefix,
            rank,
            offset,
            signs: 0,
        })
    }

    /// It opened a nesting level ([`Parser::enter`]), which its reduction
    /// closes: every prefix operator but the minus tokens of a run past
    /// the first of each [`SIGNS_PER_LEVEL`].
    fn opened_level(&self) -> bool {
        self.prefix && self.signs.saturating_sub(1) % SIGNS_PER_LEVEL == 0
    }
}

/// How many prefix minus tokens in a row share one nesting level (report
/// jtlkpl). gram.y's `doNegate` folds a minus into a numeric constant, so
/// PostgreSQL accepts `- - ... - 1` with 9995 of them (then its parser
/// stack, `YYMAXDEPTH` 10000, is "memory exhausted"), and the tree stays 3
/// Nodes deep. The run waits on the heap stack, never on the call stack, so
/// a level per minus bounds nothing but the run itself, at `max_depth`. One
/// level per 16 bounds it at 4096 (for the default 256): a minus that does
/// not fold is an `A_Expr` and its tree height is bounded as any other, and
/// 16 parser stack entries a level keeps every input this parser accepts
/// well inside PostgreSQL's 10000.
const SIGNS_PER_LEVEL: usize = 16;

/// The state of one [`Parser::parse_expr`], on the heap: the operands read,
/// each with its height, and the operators not reduced yet.
struct Operators<'a> {
    operands: Vec<(Box<Node>, usize)>,
    /// The byte offset of the expression's first token (M2e-12): where an
    /// operand that nothing pending binds starts ([`Parser::operand_start`]).
    start: usize,
    pending: Vec<Pending<'a>>,
    /// The expression ended.
    done: bool,
    /// [`Parser::prefix_step`] read a prefix operator.
    more: bool,
    /// A postfix form a `::` follows ([`Parser::test_step`]): the operand
    /// [`Parser::operator_step`] casts next, in place of a new one.
    recast: Option<Box<Node>>,
    /// The error that ends the parse, once one happened.
    error: Option<Error>,
    /// A BETWEEN on the stack is reading its lower bound, gram.y's
    /// `b_expr` ([`Between::lower`]): after an operand only an operator
    /// token, `OPERATOR(...)`, `IS [NOT] DISTINCT FROM`, `IS [NOT]
    /// DOCUMENT` or BETWEEN's `AND` may follow, and no prefix `NOT`. b_expr
    /// has no BETWEEN, so at most one is reading its lower bound at a time;
    /// a parenthesis is a new [`Parser::parse_expr`], an `a_expr` again.
    lower_bound: bool,
    /// How many [`Open`] barriers are on the stack (M2d-8).
    lists: usize,
    /// The token index where the operand being read starts (M2e-7): a
    /// `row` that `OVERLAPS` follows starts there ([`Parser::is_row`]).
    operand_start: usize,
    /// `OVERLAPS` was read after a row, at this byte offset: its right row
    /// is read next ([`Parser::operator_step`]).
    overlaps: Option<usize>,
    /// An IN or ANY before a subquery: the subquery is read next
    /// ([`Parser::operator_step`], M2e-8).
    subquery: Option<Subquery>,
    /// This whole expression is a `b_expr` of a SQL-syntax function (M2e-6,
    /// parser/sqlfunc.rs: POSITION's `b_expr IN_P b_expr`), read with
    /// [`Operators::lower_bound`] set and no BETWEEN below it
    /// ([`Parser::parse_b_expr`]): a token that no `b_expr` operator takes
    /// ends it, where a lower bound's would be the syntax error, and the
    /// caller takes or rejects it.
    b_expr: bool,
    /// This whole expression is SUBSTRING's first `a_expr` (M2e-6,
    /// [`Parser::parse_substr_expr`]): `SIMILAR` with no `TO` after it ends
    /// it when nothing is pending ([`Parser::substr_similar`]).
    similar_ends: bool,
}

/// gram.y's `doNegate` over the operand of a prefix minus at `location`:
/// a constant moves to the minus (`con->location = location`, whatever its
/// value), and an integer or float takes the sign and is the result (true).
/// Any other operand is not folded (false), and the minus becomes an
/// `A_Expr`. The oracle: `SELECT -1` is ival -1 at the minus, `-(1)` too,
/// `- 2147483648` fval `-2147483648`, `- -1.5` fval `1.5`, `-'1'` and
/// `-NULL` an `A_Expr` over the constant at the minus.
/// Fold `count` (>= 1) prefix minus signs into a numeric `AConst` at
/// `location` in O(1) allocations (matching `count` repeated `doNegate` calls).
fn negate_run(operand: &mut Node, location: i32, count: usize) -> bool {
    let Some(node::Node::AConst(constant)) = operand.node.as_mut() else {
        return false;
    };
    constant.location = location;
    match constant.val.as_mut() {
        Some(a_const::Val::Ival(integer)) => {
            if count % 2 == 1 {
                // The scanner makes no negative ival, so no ival is i32::MIN.
                integer.ival = integer.ival.wrapping_neg();
            }
            true
        }
        Some(a_const::Val::Fval(float)) => {
            // doNegateFloat: drop a leading '+', then flip a leading '-' once
            // per sign (so even count only drops any leading '+').
            if count % 2 == 1 {
                let old = float.fval.strip_prefix('+').unwrap_or(&float.fval);
                float.fval = match old.strip_prefix('-') {
                    Some(rest) => rest.to_owned(),
                    None => format!("-{old}"),
                };
            } else if let Some(rest) = float.fval.strip_prefix('+') {
                float.fval = rest.to_owned();
            }
            true
        }
        _ => false,
    }
}

fn negate(operand: &mut Node, location: i32) -> bool {
    negate_run(operand, location, 1)
}

/// A `String` node of `sval`.
fn string_node(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

/// gram.y's `makeFuncCall(SystemFuncName("timezone"), args,
/// COERCE_SQL_SYNTAX, location)` of `AT TIME ZONE` (`list_make2($5, $1)`,
/// the zone first, at the `AT`) and `AT LOCAL` (`list_make1($1)`, at -1).
fn timezone_call(args: Vec<Node>, location: i32) -> node::Node {
    node::Node::FuncCall(Box::new(FuncCall {
        funcname: vec![
            string_node("pg_catalog".to_owned()),
            string_node("timezone".to_owned()),
        ],
        args,
        funcformat: CoercionForm::CoerceSqlSyntax.into(),
        location,
        ..FuncCall::default()
    }))
}

/// `no` after `IS NOT`, else `yes`.
fn pick<T>(not: bool, yes: T, no: T) -> T {
    if not {
        no
    } else {
        yes
    }
}

/// The node of a postfix IS form over `arg`, at the `IS` (or `ISNULL`,
/// `NOTNULL`) at `location`, as gram.y builds it: a `NullTest`
/// (`argisrow` false), a `BooleanTest`, `makeXmlExpr(IS_DOCUMENT, NULL,
/// NIL, list_make1($1), @2)` (whose `xmloption` is 0, `XMLOPTION_DOCUMENT`)
/// or `makeFuncCall(SystemFuncName("is_normalized"), args,
/// COERCE_SQL_SYNTAX, @2)` with the form as `makeStringConst` at its token,
/// or `makeJsonIsPredicate($1, format, type, unique, @1)`
/// (parser/json.rs's [`json_is_predicate`]: `location` is then the
/// operand's first token, [`Parser::operand_start`]); with `negated`,
/// `makeNotExpr` over it at the same location.
fn test_node(arg: Box<Node>, test: Test, negated: bool, location: i32) -> Result<Box<Node>> {
    let node = match test {
        Test::Null(nulltesttype) => node::Node::NullTest(Box::new(NullTest {
            xpr: None,
            arg: Some(arg),
            nulltesttype: nulltesttype.into(),
            argisrow: false,
            location,
        })),
        Test::Bool(booltesttype) => node::Node::BooleanTest(Box::new(BooleanTest {
            xpr: None,
            arg: Some(arg),
            booltesttype: booltesttype.into(),
            location,
        })),
        Test::Document => node::Node::XmlExpr(Box::new(XmlExpr {
            op: XmlExprOp::IsDocument.into(),
            args: vec![*arg],
            xmloption: XmlOptionType::XmloptionDocument.into(),
            location,
            ..XmlExpr::default()
        })),
        Test::Normalized(form) => {
            let string = |sval: &str| Node {
                node: Some(node::Node::String(PgString {
                    sval: sval.to_owned(),
                })),
            };
            let mut args = vec![*arg];
            if let Some((name, at)) = form {
                args.push(Node {
                    node: Some(node::Node::AConst(AConst {
                        isnull: false,
                        location: offset_i32(at)?,
                        val: Some(a_const::Val::Sval(PgString {
                            sval: name.to_owned(),
                        })),
                    })),
                });
            }
            node::Node::FuncCall(Box::new(FuncCall {
                funcname: vec![string("pg_catalog"), string("is_normalized")],
                args,
                funcformat: CoercionForm::CoerceSqlSyntax.into(),
                location,
                ..FuncCall::default()
            }))
        }
        Test::Json(item_type, unique_keys) => {
            json_is_predicate(arg, item_type, unique_keys, location)
        }
    };
    let node = Box::new(Node { node: Some(node) });
    if !negated {
        return Ok(node);
    }
    Ok(Box::new(Node {
        node: Some(node::Node::BoolExpr(Box::new(BoolExpr {
            xpr: None,
            boolop: BoolExprType::NotExpr.into(),
            args: vec![*node],
            location,
        }))),
    }))
}

impl<'a> Parser<'a> {
    /// An `a_expr`: operands ([`Parser::parse_operand`]) joined by the
    /// operators built so far (see the module docs). Sets
    /// [`Parser::height`].
    ///
    /// **Stack.** This frame is on every recursion (a parenthesis level is
    /// this, [`Parser::parse_operand`] and `parse_paren_expr`), so it holds
    /// only a `Box` of the state and one operand, and an error waits in the
    /// state. All other work is in [`Parser::operator_step`],
    /// [`Parser::push_operand`] and [`Parser::finish_operators`], which are
    /// never on the recursion. Measured on a debug build (aarch64): 256
    /// nested parentheses need 178 KiB of stack (since M2d-5), 136 KiB before this frame
    /// existed; 176 KiB at M2d-4 (also `(a AND (a AND ...))` and
    /// `((a AND a) AND a ...)`, 256 levels; `NOT (NOT (...))`, 128 repeats,
    /// 96 KiB). A fast path that skips the state for a lone operand made the
    /// frame larger (232 KiB), and a separate frame for the operand step too
    /// (200 KiB). M2d-5, with the depth bound lifted on a 256 KiB thread:
    /// 710 bytes a `(` level, as before it (so 256 levels are about
    /// 178 KiB), 736 for `((a IS NULL) IS NULL ...)`; casting a postfix form
    /// here instead of in [`Parser::operator_step`] cost 18 to 34 bytes a
    /// level. (macOS rounds a thread's stack to 16 KiB, so a bisected stack
    /// size moves in 16 KiB steps.) M2d-6, the same way (the deepest nesting
    /// that parses and drops on a 256 KiB thread with the bound lifted, the
    /// thread's own use included): 369 `(` levels, so 710 bytes a level and
    /// about 178 KiB for 256, unchanged; 352 for `(a LIKE (a LIKE ...))`
    /// (745 bytes, 186 KiB for 256); 350 for the ESCAPE and SIMILAR TO
    /// nestings, whose tree bound stops them at 128. M2d-7, the same way:
    /// 369 `(` levels around `1` (367 around `a`), unchanged, so 710 bytes
    /// a level; 354 for `(a BETWEEN (a BETWEEN ...) AND a)` and for
    /// `(a BETWEEN a AND (a BETWEEN a AND ...))` (741 bytes, 185 KiB for
    /// 256), whose tree bound stops them at 128. The lower bound is read on
    /// this loop's own stack ([`Parser::between_step`]), so it adds no
    /// frame. M2d-8, the same way, one probe run at the base commit and on
    /// the branch: 368 `(` levels around `1` on both (M2d-7's own probe
    /// gave 369), so 710 bytes a level, unchanged; the
    /// IN list and ANY operand are read on this loop's stack
    /// ([`Parser::open_list`]), so `a IN (a IN (...))` and
    /// `a = ANY (a = ANY (...))` reach 434 and 940 levels (868 and 940
    /// nodes: the tree's drop is the limit), whose tree bound stops them at
    /// 128 and 256; with the element in parentheses, 360 and 359 repeats
    /// (one `(` recursion each). Nestings whose innermost level ends in a
    /// keyword step lost one to three levels (`(a LIKE (a LIKE ...))` 351
    /// to 349, the BETWEEN lower-bound nest 354 to 351): a larger
    /// [`Parser::after_operand`] frame at the innermost level only, not
    /// per level. M2d-9, the same way, one probe run at the base commit and
    /// on the branch: 368 `(` levels around `1` (367 around `a`) on both,
    /// so 710 bytes a level and about 178 KiB for 256, unchanged. On the
    /// branch: 361 for `((a COLLATE c) COLLATE c ...)` and for
    /// `(a COLLATE c || (a COLLATE c || ...))`, 362 for
    /// `((a AT LOCAL) AT LOCAL ...)`, 355 for
    /// `a AT TIME ZONE (a AT TIME ZONE (...))` and 354 for
    /// `(a AT TIME ZONE (...) COLLATE c)`; the tree bound stops the last at
    /// 128 and the others at 256. Both forms are read on this loop's stack
    /// and open no level. Building the
    /// AT TIME ZONE call in [`Parser::reduce`] cost `(a LIKE (a LIKE ...))`
    /// six levels (350 to 344): `reduce` is under every reduction at the
    /// innermost level. In its own frame ([`Parser::reduce_at_time_zone`])
    /// the nest is 349, one level from the base's 350.
    #[inline(never)]
    pub(super) fn parse_expr(&mut self) -> Result<Box<Node>> {
        let mut ops = self.start_operators();
        while self.operator_step(&mut ops) {
            let operand = self.parse_operand();
            self.push_operand(&mut ops, operand);
        }
        self.finish_operators(&mut ops)
    }

    /// OFFSET with ROW/ROWS takes a c_expr or a signed numeric literal.
    /// The ordinary a_expr reader records the last operand and cast, so
    /// checking the narrower form does not reparse a nested offset.
    #[inline(never)]
    pub(super) fn parse_offset_expr(&mut self) -> Result<(Box<Node>, bool)> {
        let start = self.pos;
        let signed = self.signed_fetch_number();
        let value = self.parse_expr()?;
        Ok((
            value,
            self.expr_is_c_expr(start) || (signed && self.pos == start + 2),
        ))
    }

    /// The last expression was a single operand with no outer cast or
    /// prefix or postfix operator. DEFAULT is an a_expr on its own.
    pub(super) fn expr_is_c_expr(&self, start: usize) -> bool {
        self.last_operand == (start, self.pos)
            && self.last_cast != self.pos
            && !self
                .tokens
                .get(start)
                .is_some_and(|t| is_keyword(t, PgToken::Default))
    }

    fn signed_fetch_number(&self) -> bool {
        self.peek()
            .is_some_and(|t| matches!(t.text(self.sql), "+" | "-"))
            && self.tokens.get(self.pos + 1).is_some_and(|t| {
                matches!(t.kind, TokenKind::IntegerLiteral | TokenKind::FloatLiteral)
            })
    }

    #[inline(never)]
    pub(super) fn parse_fetch_value(&mut self) -> Result<Box<Node>> {
        if !self.signed_fetch_number() {
            return self.parse_fetch_operand();
        }
        let sign = self.peek().ok_or_else(|| self.syntax(None))?;
        self.bump();
        let mut number = self.parse_atom(self.peek())?;
        self.height = 0;
        let location = offset_i32(sign.span.start)?;
        if sign.text(self.sql) == "-" {
            negate(&mut number, location);
            return Ok(number);
        }
        self.height = self.checked_height(sign, 1)?;
        Ok(Box::new(Node {
            node: Some(node::Node::AExpr(Box::new(AExpr {
                kind: AExprKind::AexprOp.into(),
                name: vec![string_node("+".into())],
                lexpr: None,
                rexpr: Some(number),
                location,
            }))),
        }))
    }

    #[inline(never)]
    fn parse_fetch_operand(&mut self) -> Result<Box<Node>> {
        if let Some(e) = self.c_expr_start_error() {
            return Err(e);
        }
        let outer = self.c_expr_at.replace(self.depth);
        let operand = self.parse_operand();
        self.c_expr_at = outer;
        operand
    }

    #[inline(never)]
    fn start_operators(&self) -> Box<Operators<'a>> {
        Box::new(Operators {
            operands: Vec::new(),
            start: self.peek().map_or(self.sql.len(), |t| t.span.start),
            pending: Vec::new(),
            done: false,
            more: false,
            recast: None,
            error: None,
            lower_bound: false,
            lists: 0,
            operand_start: 0,
            overlaps: None,
            subquery: None,
            b_expr: false,
            similar_ends: false,
        })
    }

    /// A `b_expr` (M2e-6, parser/sqlfunc.rs: POSITION's operands): this
    /// loop with [`Operators::lower_bound`] and [`Operators::b_expr`] set,
    /// so only what gram.y's `b_expr` has may follow an operand (an
    /// operator token, `OPERATOR(...)`, `IS [NOT] DISTINCT FROM`, `IS [NOT]
    /// DOCUMENT`), no prefix `NOT` and no `DEFAULT` or `UNIQUE` operand,
    /// as in a BETWEEN's lower bound ([`Parser::between_step`]); any other
    /// token ends it ([`Parser::after_operand`]) and the caller decides.
    /// Sets [`Parser::height`]. Its frame is the one of
    /// [`Parser::parse_expr`], with another start.
    #[inline(never)]
    pub(super) fn parse_b_expr(&mut self) -> Result<Box<Node>> {
        let mut ops = self.start_b_expr();
        while self.operator_step(&mut ops) {
            let operand = self.parse_operand();
            self.push_operand(&mut ops, operand);
        }
        self.finish_operators(&mut ops)
    }

    #[inline(never)]
    fn start_b_expr(&self) -> Box<Operators<'a>> {
        let mut ops = self.start_operators();
        ops.lower_bound = true;
        ops.b_expr = true;
        ops
    }

    /// SUBSTRING's first `a_expr` (M2e-6, parser/sqlfunc.rs): an `a_expr`
    /// that `SIMILAR` with no `TO` after it ends when it would take it
    /// ([`Parser::substr_similar`]). Sets [`Parser::height`].
    #[inline(never)]
    pub(super) fn parse_substr_expr(&mut self) -> Result<Box<Node>> {
        let mut ops = self.start_substr_expr();
        while self.operator_step(&mut ops) {
            let operand = self.parse_operand();
            self.push_operand(&mut ops, operand);
        }
        self.finish_operators(&mut ops)
    }

    #[inline(never)]
    fn start_substr_expr(&self) -> Box<Operators<'a>> {
        let mut ops = self.start_operators();
        ops.similar_ends = true;
        ops
    }

    /// Read the prefix operators before the next operand, each opening a
    /// nesting level. Whether an operand is to be read next: false once the
    /// expression ended or failed.
    ///
    /// First, a postfix form that a `::` follows ([`Operators::recast`]) is
    /// cast ([`Parser::parse_typecasts`]) and is the operand, as many times
    /// as one follows (`a IS NULL::int IS NULL::int`). This is here, not in
    /// [`Parser::parse_expr`], so that frame, which is on every recursion,
    /// stays as small as it was: a type modifier of such a cast is the only
    /// recursion through this frame.
    #[inline(never)]
    fn operator_step(&mut self, ops: &mut Operators<'a>) -> bool {
        // The row after `OVERLAPS` (M2e-7), read from here as a recast's
        // type modifier is: the only recursion through this frame.
        if let Some(at) = ops.overlaps.take() {
            let right = self.parse_overlaps_row();
            self.push_overlaps(ops, right, at);
        }
        loop {
            if let Some(form) = ops.recast.take() {
                let operand = self.parse_typecasts(form);
                self.push_operand(ops, operand);
            } else if ops.subquery.is_some() {
                self.read_subqueries(ops);
            } else {
                break;
            }
        }
        if ops.done || ops.error.is_some() {
            return false;
        }
        while let Some(token) = self.peek() {
            if let Err(e) = self.prefix_step(ops, token) {
                ops.error = Some(e);
                return false;
            }
            if !ops.more {
                break;
            }
        }
        ops.operand_start = self.pos;
        true
    }

    /// The subquery waiting after IN or ANY ([`Operators::subquery`],
    /// M2e-8), read in its own frame so [`Parser::operator_step`] stays small.
    /// Any trailing cast (`ops.recast`) is handled after this frame returns,
    /// so `a IN (SELECT 1)::t(a IN (SELECT 1)::t(...))` does not pin both
    /// `read_subqueries` and `parse_typecasts` on the recursion stack.
    #[inline(never)]
    fn read_subqueries(&mut self, ops: &mut Operators<'a>) {
        while let Some(subquery) = ops.subquery.take() {
            let select = self.parse_subquery_operand();
            self.push_subquery(ops, subquery, select);
        }
    }

    /// One prefix operator at `token` (the cursor), opening its nesting
    /// level: an operator token ([`prefix_operator`]), `qual_Op`'s
    /// `OPERATOR '(' any_operator ')'` (`qual_Op a_expr %prec Op`) or `NOT`
    /// ([`is_prefix_not`], `%prec NOT`), then `ops.more`. Anything else is
    /// the operand: `ops.more` is false.
    ///
    /// After `NOT` an `a_expr` must follow, so the end of input, `;`, `,`,
    /// `)`, `]`, `.` and `::` are a syntax error there: none starts an
    /// `a_expr` (the oracle: `SELECT NOT`, `SELECT (NOT)`, `SELECT a[NOT]`,
    /// `SELECT not.a`, `SELECT NOT::int`). The operand reports the first
    /// four itself; `]`, `.` and `::` are checked here.
    fn prefix_step(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<()> {
        let (name, symbol) = if self.at_qual_op() {
            self.enter(token)?;
            (OpName::Qualified(self.read_qual_op()?), "Op")
        } else if is_prefix_not(token) {
            // b_expr has no NOT: `a BETWEEN NOT b AND c`, `a BETWEEN b = NOT
            // c AND d`.
            if ops.lower_bound {
                return Err(self.syntax(Some(token)));
            }
            self.enter(token)?;
            self.bump();
            let next = self.peek();
            if next.is_some_and(|t| {
                matches!(
                    t.kind,
                    TokenKind::RBracket | TokenKind::Dot | TokenKind::Typecast
                )
            }) {
                return Err(self.syntax(next));
            }
            (OpName::Not, "NOT")
        } else if let Some((name, symbol)) = prefix_operator(self.sql, token) {
            let signs = match ops.pending.last() {
                _ if name != "-" => 0,
                Some(
                    below @ Pending {
                        prefix: true,
                        name: OpName::Token("-"),
                        ..
                    },
                ) => below.signs + 1,
                _ => 1,
            };
            if signs.saturating_sub(1) % SIGNS_PER_LEVEL == 0 {
                self.enter(token)?;
            }
            self.bump();
            let op = Pending::new(OpName::Token(name), symbol, true, token.span.start)
                .ok_or_else(|| internal(token.span.start, "a prefix rule has no precedence"))?;
            ops.pending.push(Pending { signs, ..op });
            ops.more = true;
            return Ok(());
        } else {
            // b_expr has no DEFAULT: `a_expr: DEFAULT` is an a_expr rule,
            // not a c_expr, so in a lower bound it starts no operand (the
            // oracle rejects `a BETWEEN DEFAULT AND b`, `a BETWEEN - DEFAULT
            // AND b`, `a BETWEEN b + DEFAULT AND c` and `a BETWEEN b IS
            // DISTINCT FROM DEFAULT AND c` at DEFAULT). Every operand of the
            // lower bound starts here; a parenthesis, a subscript and a type
            // modifier are a new `a_expr` (`a BETWEEN (DEFAULT) AND b`).
            // `UNIQUE (...)` is an a_expr rule too (M2e-8): the oracle rejects
            // `a BETWEEN UNIQUE (SELECT 1) AND c` and `a BETWEEN b + UNIQUE
            // (SELECT 1) AND c` at UNIQUE.
            if ops.lower_bound
                && (is_keyword(token, PgToken::Default) || is_keyword(token, PgToken::Unique))
            {
                return Err(self.syntax(Some(token)));
            }
            ops.more = false;
            return Ok(());
        };
        let op = Pending::new(name, symbol, true, token.span.start)
            .ok_or_else(|| internal(token.span.start, "a prefix rule has no precedence"))?;
        ops.pending.push(op);
        ops.more = true;
        Ok(())
    }

    /// `OPERATOR '(' any_operator ')'` at the cursor ([`Parser::at_qual_op`]):
    /// the `A_Expr` name, and the cursor past the `)`. gram.y:
    /// `any_operator: all_Op | ColId '.' any_operator`, `all_Op: Op |
    /// MathOp`, so zero or more `ColId '.'` then one operator token
    /// ([`binary_operator`], which gives `!=` the name `<>`). A `ColId` is
    /// IDENT or an unreserved or col_name keyword, its value the name's
    /// ([`Parser::name_value`]: downcased, quotes removed). The oracle:
    /// `OPERATOR(pg_catalog.+)` is `["pg_catalog", "+"]`,
    /// `OPERATOR(a.b.+)` `["a", "b", "+"]`, `OPERATOR("Foo".+)` `["Foo",
    /// "+"]`, `OPERATOR(coalesce.+)` `["coalesce", "+"]`; it rejects
    /// `OPERATOR(left.+)` and `OPERATOR(select.+)` at the keyword,
    /// `OPERATOR()`, `OPERATOR(a)` and `OPERATOR(a.)` at the `)`,
    /// `OPERATOR(+ +)` at the second `+`, `OPERATOR(=>)` at `=>` (scan.l's
    /// `EQUALS_GREATER`, no operator) and `OPERATOR(a.1)` at `.1`.
    ///
    /// **Depth.** `any_operator` is right recursive, so each `ColId '.'`
    /// stays on PostgreSQL's parser stack until the operator: the oracle
    /// accepts 4990 of them after `SELECT a` and rejects 5000 ("memory
    /// exhausted"). So each opens a nesting level ([`Parser::enter`]), as
    /// a prefix operator does, closed at the operator: with the levels
    /// around it, past `max_depth` is RecursionLimit at its `ColId`. The
    /// loop is iterative; the name list adds no height.
    #[inline(never)]
    pub(super) fn read_qual_op(&mut self) -> Result<Vec<String>> {
        // `OPERATOR` and `(`, which at_qual_op saw.
        self.pos += 2;
        let mut name = Vec::new();
        let mut levels = 0;
        loop {
            let Some(token) = self.peek() else {
                return Err(self.syntax(None));
            };
            if is_col_id(&token.kind) {
                let dot = self.tokens.get(self.pos + 1);
                if !dot.is_some_and(|t| t.kind == TokenKind::Dot) {
                    return Err(self.syntax(dot));
                }
                self.enter(token)?;
                levels += 1;
                name.push(self.name_value(token)?);
                self.pos += 2;
                continue;
            }
            let Some((op, _)) = binary_operator(self.sql, token) else {
                return Err(self.syntax(Some(token)));
            };
            name.push(op.to_owned());
            self.bump();
            break;
        }
        for _ in 0..levels {
            self.leave();
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(name)
            }
            other => Err(self.syntax(other)),
        }
    }

    /// Add `operand` (just parsed, so [`Parser::height`] is its height),
    /// then read the binary operator after it, or end the expression.
    /// [`Parser::last_operand`] names it (for a postfix form cast after
    /// it, [`Operators::recast`], with a start that is not its own; a `::`
    /// cast ends there, so [`Parser::last_cast`] tells it apart).
    #[inline(never)]
    fn push_operand(&mut self, ops: &mut Operators<'a>, operand: Result<Box<Node>>) {
        let result = match operand {
            Ok(operand) => {
                ops.operands.push((operand, self.height));
                self.last_operand = (ops.operand_start, self.pos);
                self.after_operand(ops)
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            ops.error = Some(e);
        }
    }

    /// The token after an operand: a binary operator reduces what binds
    /// tighter than it ([`Parser::reduce_before`]), then waits for its right
    /// operand; anything else ends the expression
    /// ([`Parser::end_operators`]). `OPERATOR '('` is the binary
    /// `a_expr qual_Op a_expr %prec Op` ([`Parser::read_qual_op`]): Bison
    /// decides at the `OPERATOR` token, whose level is `Op`'s, so the
    /// reductions come first (the oracle: `SELECT a + b OPERATOR(*) c` is
    /// `(a + b) OPERATOR(*) c`, `SELECT a < b OPERATOR(<) c` is
    /// `a < (b OPERATOR(<) c)`, and `OPERATOR(=)` is left associative,
    /// never `%nonassoc`).
    ///
    /// `IS`, `ISNULL` and `NOTNULL` are [`Parser::test_step`]'s, `COLLATE`
    /// and `AT` [`Parser::collate_or_at_step`]'s (M2d-9); after a postfix
    /// form the token after it is read here again. `LIKE`, `ILIKE`,
    /// `SIMILAR` and `NOT_LA` before one are [`Parser::pattern_step`]'s,
    /// `ESCAPE` is [`Parser::escape_step`]'s (M2d-6); `NOT_LA` before
    /// anything else (`IN`, `BETWEEN`) ends the expression.
    ///
    /// `AND` and `OR` ([`bool_operator`]) reduce what binds tighter, as any
    /// binary operator does. Both are `BARE_LABEL` keywords, so after the
    /// reductions, with nothing pending, the keyword is the target's label
    /// when the token after it is the end of input, `;`, `,` or a clause
    /// keyword ([`SELECT_CLAUSES`]), which no `a_expr` starts: the
    /// expression ends at the keyword and the target decides
    /// (parser/mod.rs: the label before `,`, `;` and the end; Unsupported
    /// before a clause, M3). The oracle names the target `and` in
    /// `SELECT 1 and`, `SELECT a AND b AND, c` and `SELECT NOT a AND`. With
    /// an operator still pending (`SELECT a OR b AND`), or any other token
    /// next, it is the operator, and its operand reports what does not
    /// start an `a_expr` (`SELECT (a AND)` at the `)`).
    ///
    /// A binary operator then `ANY`, `SOME` or `ALL` is
    /// `a_expr subquery_Op sub_type '(' ...` (each operator token is a
    /// `MathOp` or an `Op`, so with `OPERATOR(...)` a `subquery_Op`),
    /// [`Parser::sub_step`]'s, after the reductions (a `%nonassoc` error
    /// comes first: `a < b < ANY (c)` is rejected at the second `<`). (`ANY`
    /// and `SOME` start no `a_expr`: after a prefix operator, `AND` or `IS
    /// DISTINCT FROM` they are the syntax error of [`Parser::parse_atom`],
    /// `SELECT - ANY (ARRAY[1])`.) `IN` and `NOT_LA` before it are
    /// [`Parser::in_step`]'s (M2d-8). With an IN list or an ANY operand
    /// open ([`Operators::lists`]), `,` and `)` end the element
    /// ([`Parser::close_step`]).
    ///
    /// `BETWEEN` and `NOT_LA` before it are [`Parser::between_step`]'s
    /// (M2d-7). In a BETWEEN's lower bound ([`Operators::lower_bound`]),
    /// gram.y's `b_expr`, only an operator token, `OPERATOR(...)` and the
    /// two IS forms b_expr has may follow an operand; `AND` ends the bound
    /// ([`Parser::between_and`]); anything else, the end included, is the
    /// oracle's syntax error at it (`a BETWEEN b LIKE c AND d` at LIKE,
    /// `a BETWEEN b OR c AND d` at OR, `a BETWEEN b COLLATE "C" AND d` at
    /// COLLATE, `a BETWEEN b` at the end; `a BETWEEN b operator AND c` at
    /// the AND, since qual_Op takes the keyword), except `(`: a call reads
    /// its own `(` with its name (M2e-2), so this one follows what is no
    /// function name (`a BETWEEN null(k) AND c`), which the oracle rejects;
    /// it is Unsupported, as after a target. b_expr has no `subquery_Op`, so
    /// `ANY` after an operator there is the operand's syntax error
    /// (`a BETWEEN b = ANY (c) AND d` at ANY).
    fn after_operand(&mut self, ops: &mut Operators<'a>) -> Result<()> {
        let token = loop {
            let Some(token) = self.peek() else {
                if ops.lower_bound {
                    return Err(self.syntax(None));
                }
                return self.end_operators(ops, None);
            };
            if ops.lists > 0
                && super::select::starts_select_tail(token)
                && self.extend_list_query(ops)?
            {
                continue;
            }
            if let Some(symbol) = test_keyword(token) {
                if !self.test_step(ops, token, symbol)? {
                    return Ok(());
                }
                continue;
            }
            if is_keyword(token, PgToken::Collate) || is_keyword(token, PgToken::At) {
                if !self.collate_or_at_step(ops, token)? {
                    return Ok(());
                }
                continue;
            }
            if ops.lists > 0 && matches!(token.kind, TokenKind::Comma | TokenKind::RParen) {
                // A BETWEEN in the element has no AND yet:
                // `a IN (b BETWEEN c)`, `a IN (b BETWEEN c, d)`.
                if ops.lower_bound {
                    return Err(self.syntax(Some(token)));
                }
                if !self.close_step(ops, token)? {
                    return Ok(());
                }
                continue;
            }
            break token;
        };
        let next = Some(token);
        let offset = token.span.start;
        let (name, symbol) = if self.at_qual_op() {
            (None, "OPERATOR")
        } else if let Some((name, symbol)) = binary_operator(self.sql, token) {
            (Some(OpName::Token(name)), symbol)
        } else if ops.lower_bound {
            if is_keyword(token, PgToken::And) && !ops.b_expr {
                return self.between_and(ops, token);
            }
            // `OPERATOR` with no `(` after it: b_expr's qual_Op shifts the
            // keyword, so the error is at the token after it.
            if is_keyword(token, PgToken::Operator) {
                return Err(self.syntax(self.tokens.get(self.pos + 1)));
            }
            // `(` after an operand: a call reads its `(` with its name
            // (M2e-2: `a BETWEEN coalesce(b) AND c` never gets here), so
            // this follows a keyword no call takes (`a BETWEEN null(k) AND
            // c`), which the oracle rejects. Proving it needs the call
            // grammar to know every keyword: Unsupported, as after a target.
            if token.kind == TokenKind::LParen {
                return Err(self.unsupported(token, "token after an operand"));
            }
            // A SQL-syntax function's b_expr (M2e-6) ends here: its caller
            // takes `IN` or `)` (`position(a IN b)`), or rejects the token.
            if ops.b_expr {
                return self.end_operators(ops, next);
            }
            return Err(self.syntax(next));
        } else if is_keyword(token, PgToken::Overlaps) {
            return self.overlaps_step(ops, token);
        } else if let Some((name, symbol)) = bool_operator(token) {
            (Some(name), symbol)
        } else if let Some((kind, symbol)) = pattern_keyword(token) {
            if ops.similar_ends && kind == PatternKind::Similar {
                return self.substr_similar(ops, token, symbol);
            }
            return self.pattern_step(ops, token, kind, symbol, false);
        } else if is_keyword(token, PgToken::Between) {
            return self.between_step(ops, token, false);
        } else if is_keyword(token, PgToken::InP) {
            return self.in_step(ops, token, false);
        } else if is_keyword(token, PgToken::NotLa) {
            let after = self.tokens.get(self.pos + 1);
            if after.is_some_and(|t| is_keyword(t, PgToken::Between)) {
                return self.between_step(ops, token, true);
            }
            if after.is_some_and(|t| is_keyword(t, PgToken::InP)) {
                return self.in_step(ops, token, true);
            }
            match after.and_then(pattern_keyword) {
                Some((kind, _)) => return self.pattern_step(ops, token, kind, "NOT_LA", true),
                None => return self.end_operators(ops, next),
            }
        } else if is_keyword(token, PgToken::Escape) {
            return self.escape_step(ops, token);
        } else {
            return self.end_operators(ops, next);
        };
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(offset, "a built operator has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        let name = match name {
            Some(name @ (OpName::And | OpName::Or)) => {
                if ops.pending.is_empty() && self.label_follows() {
                    return self.end_operators(ops, next);
                }
                self.bump();
                ops.pending.push(Pending {
                    name,
                    prefix: false,
                    signs: 0,
                    rank,
                    offset,
                });
                return Ok(());
            }
            Some(name) => {
                self.bump();
                name
            }
            None => OpName::Qualified(self.read_qual_op()?),
        };
        if let Some(all) = self.peek().and_then(sub_type).filter(|_| !ops.lower_bound) {
            let name = match name {
                OpName::Token(name) => vec![name.to_owned()],
                OpName::Qualified(name) => name,
                _ => return Err(internal(offset, "a subquery_Op that is no operator")),
            };
            return self.sub_step(ops, token, name, all, rank);
        }
        ops.pending.push(Pending {
            name,
            prefix: false,
            signs: 0,
            rank,
            offset,
        });
        Ok(())
    }

    /// A pattern operator at `token` (the cursor) after an operand
    /// (M2d-6): `LIKE`, `ILIKE` or `SIMILAR TO`, or `NOT_LA` before one
    /// (`negated`), whose gram.y symbol is `symbol`.
    ///
    /// gram.y: `%nonassoc BETWEEN IN_P LIKE ILIKE SIMILAR NOT_LA`, above the
    /// comparisons and below `Op`. What binds tighter reduces first, and a
    /// pending operator of this row is the `%nonassoc` error at the token
    /// (the oracle rejects `SELECT a LIKE b LIKE c` and
    /// `SELECT a LIKE b NOT LIKE c` at the second operator). Then:
    ///
    /// - `LIKE`, `ILIKE` and `SIMILAR` are `BARE_LABEL` keywords: with
    ///   nothing pending and the target ending right after the keyword
    ///   ([`Parser::label_follows`]), it is the target's label, as `AND` is
    ///   (the oracle names the target `like` in `SELECT 1 like` and
    ///   `SELECT a || b like`, and rejects `SELECT a < b like` at the end).
    ///   `NOT_LA` is no label;
    /// - `SIMILAR` takes `TO` (the oracle rejects `SELECT a SIMILAR b` at
    ///   `b`);
    /// - `LIKE`, `ILIKE`, `NOT LIKE` and `NOT ILIKE` before `ANY`, `SOME` or
    ///   `ALL` are `subquery_Op` ([`Parser::sub_step`], M2d-8), named `~~`,
    ///   `~~*`, `!~~` and `!~~*` and located at the operator's first token.
    ///   `SIMILAR TO` is no `subquery_Op`: its operand reports `ANY`;
    /// - else the operator waits for its pattern, at this row, located at
    ///   its first token (`@2`: the `NOT` of `a NOT LIKE b`).
    fn pattern_step(
        &mut self,
        ops: &mut Operators<'a>,
        token: &Token,
        kind: PatternKind,
        symbol: &str,
        negated: bool,
    ) -> Result<()> {
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(token.span.start, "a pattern operator has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        if !negated && ops.pending.is_empty() && self.label_follows() {
            return self.end_operators(ops, Some(token));
        }
        // The operator keyword, and the `NOT_LA` before it.
        self.pos += 1 + usize::from(negated);
        if kind == PatternKind::Similar {
            let to = self.peek();
            if !to.is_some_and(|t| is_keyword(t, PgToken::To)) {
                return Err(self.syntax(to));
            }
            self.bump();
        }
        let pattern = Pattern {
            kind,
            negated,
            escaped: false,
        };
        if let Some(all) = self
            .peek()
            .and_then(sub_type)
            .filter(|_| kind != PatternKind::Similar)
        {
            let (_, name) = pattern.expr();
            return self.sub_step(ops, token, vec![name.to_owned()], all, rank);
        }
        ops.pending.push(Pending {
            name: OpName::Pattern(pattern),
            prefix: false,
            signs: 0,
            rank,
            offset: token.span.start,
        });
        Ok(())
    }

    /// `SIMILAR` at `token` (the cursor) after an operand of SUBSTRING's
    /// first `a_expr` ([`Operators::similar_ends`], M2e-6): gram.y's
    /// `substr_list: a_expr SIMILAR a_expr ESCAPE a_expr` beside `a_expr
    /// SIMILAR TO a_expr`. Bison reduces what binds tighter than the
    /// `SIMILAR` row (a pending operator of the row is the `%nonassoc`
    /// error: `substring(a similar to b similar c escape d)` at the second
    /// SIMILAR); with nothing left pending the `SIMILAR` is the
    /// `substr_list`'s when no `TO` follows, and the expression ends before
    /// it (`substring(a || b similar c escape d)`). With an operator still
    /// pending the `SIMILAR` is in its right operand, where only `SIMILAR
    /// TO` is, so [`Parser::pattern_step`] decides (the oracle rejects
    /// `substring(a < b similar c escape d)` at `c`).
    fn substr_similar(
        &mut self,
        ops: &mut Operators<'a>,
        token: &Token,
        symbol: &str,
    ) -> Result<()> {
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(token.span.start, "SIMILAR has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        let to = self
            .tokens
            .get(self.pos + 1)
            .is_some_and(|t| is_keyword(t, PgToken::To));
        if !to && ops.pending.is_empty() {
            return self.end_operators(ops, Some(token));
        }
        self.pattern_step(ops, token, PatternKind::Similar, symbol, false)
    }

    /// `BETWEEN` at `token` (the cursor) after an operand, or `NOT_LA`
    /// before it (`negated`) (M2d-7): gram.y's `a_expr [NOT_LA] BETWEEN
    /// [opt_asymmetric | SYMMETRIC] b_expr AND a_expr`, `%prec BETWEEN`
    /// (or `NOT_LA`, the same row).
    ///
    /// The row is `%nonassoc BETWEEN IN_P LIKE ILIKE SIMILAR NOT_LA`,
    /// above the comparisons and below `Op`: what binds tighter reduces
    /// first (`a + b BETWEEN c AND d`), and a pending operator of this row
    /// is the `%nonassoc` error at the token (the oracle rejects
    /// `SELECT a BETWEEN b AND c BETWEEN d AND e` and `SELECT a LIKE b
    /// BETWEEN c AND d` at the second operator). Then:
    ///
    /// - `BETWEEN` is a `BARE_LABEL` keyword: with nothing pending and the
    ///   target ending right after it ([`Parser::label_follows`]), it is
    ///   the target's label, as LIKE is (the oracle names the target
    ///   `between` in `SELECT 1 between` and `SELECT a between, 2`, and
    ///   rejects `SELECT a < b between` and `SELECT a NOT between` at the
    ///   end). `NOT_LA` is no label;
    /// - an `ASYMMETRIC` or `SYMMETRIC` after it is read (both are
    ///   reserved, so neither is a bound: `a BETWEEN symmetric AND c` is
    ///   rejected at AND, and a second one at itself);
    /// - the operator waits for its lower bound, at this row, located at
    ///   its first token (`@2`: the `NOT` of `a NOT BETWEEN b AND c`), as
    ///   a barrier, and the loop reads a `b_expr`
    ///   ([`Operators::lower_bound`]) until the AND.
    ///
    /// **No recursion.** The lower bound is read by this same loop on the
    /// same stack, not by a nested [`Parser::parse_expr`]: it costs no
    /// stack frame and no nesting level. A BETWEEN is two nodes high (the
    /// `A_Expr` over a `List`) and opens no level: without parentheses one
    /// can only nest in another's upper bound under a NOT (`a BETWEEN b AND
    /// NOT c BETWEEN d AND e`), and the NOT opens one.
    fn between_step(
        &mut self,
        ops: &mut Operators<'a>,
        token: &Token,
        negated: bool,
    ) -> Result<()> {
        let symbol = if negated { "NOT_LA" } else { "BETWEEN" };
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(token.span.start, "BETWEEN has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        if !negated && ops.pending.is_empty() && self.label_follows() {
            return self.end_operators(ops, Some(token));
        }
        // `BETWEEN`, and the `NOT_LA` before it.
        self.pos += 1 + usize::from(negated);
        let symmetric = match self.peek() {
            Some(t) if is_keyword(t, PgToken::Symmetric) => {
                self.bump();
                true
            }
            Some(t) if is_keyword(t, PgToken::Asymmetric) => {
                self.bump();
                false
            }
            _ => false,
        };
        ops.pending.push(Pending {
            name: OpName::Between(Between {
                negated,
                symmetric,
                lower: true,
            }),
            prefix: false,
            signs: 0,
            rank,
            offset: token.span.start,
        });
        ops.lower_bound = true;
        Ok(())
    }

    /// `AND` at `token` (the cursor) after an operand in a BETWEEN's lower
    /// bound (M2d-7): b_expr has no AND, so it is BETWEEN's, never a
    /// `BoolExpr` (`a BETWEEN b AND c AND d` is an AND over the BETWEEN and
    /// `d`; `a BETWEEN (b AND c) AND d` has the AND in parentheses, inside
    /// the lower bound). The lower bound ends: every operator above the
    /// BETWEEN reduces into it, and the BETWEEN waits at its row for its
    /// upper bound, an `a_expr`, as any binary operator waits for its right
    /// operand (so `a BETWEEN b AND c = d` is `(a BETWEEN b AND c) = d`,
    /// `a BETWEEN b AND c + d` has `c + d` as the upper bound).
    fn between_and(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<()> {
        loop {
            match ops.pending.last_mut() {
                Some(Pending {
                    name: OpName::Between(between),
                    ..
                }) if between.lower => {
                    between.lower = false;
                    break;
                }
                Some(_) => self.reduce(ops)?,
                None => {
                    return Err(internal(
                        token.span.start,
                        "the AND of a lower bound lost its BETWEEN",
                    ))
                }
            }
        }
        ops.lower_bound = false;
        self.bump();
        Ok(())
    }

    /// `IN` at `token` (the cursor) after an operand, or `NOT_LA` before it
    /// (`negated`) (M2d-8): gram.y's `a_expr IN_P in_expr` and `a_expr
    /// NOT_LA IN_P in_expr %prec NOT_LA`, with `in_expr: '(' expr_list ')'`
    /// (or `select_with_parens`, M3).
    ///
    /// The row is `%nonassoc BETWEEN IN_P LIKE ILIKE SIMILAR NOT_LA`: what
    /// binds tighter reduces first (`a + b IN (c)`, `- a IN (b)`), and a
    /// pending operator of the row is the `%nonassoc` error at the token
    /// (the oracle rejects `SELECT a LIKE b IN (c)` and `SELECT a BETWEEN b
    /// AND c IN (d)` at IN). Then:
    ///
    /// - `IN` is a `BARE_LABEL` keyword: with nothing pending and the target
    ///   ending right after it ([`Parser::label_follows`]), it is the
    ///   target's label, as LIKE is (the oracle names the target `in` in
    ///   `SELECT a IN`, `SELECT a IN, b` and `SELECT a + b IN`, and rejects
    ///   `SELECT a < b IN` and `SELECT (a IN)` at the token after it).
    ///   `NOT_LA` is no label;
    /// - the list opens at the `(` after it ([`Parser::open_list`]), located
    ///   at its first token (`@2`: the `NOT` of `a NOT IN (b)`).
    ///
    /// Bison reduces the rule at its `)`, whatever follows (no rule shifts
    /// a token after `in_expr`), so the form is built there over the
    /// operand on top, as a postfix form is, and nothing of the row stays
    /// pending: the oracle accepts `SELECT a IN (b) IN (c)` and `SELECT a
    /// IN (b) LIKE c`.
    fn in_step(&mut self, ops: &mut Operators<'a>, token: &Token, negated: bool) -> Result<()> {
        let symbol = if negated { "NOT_LA" } else { "IN_P" };
        let (rank, assoc) =
            precedence(symbol).ok_or_else(|| internal(token.span.start, "IN has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        if !negated && ops.pending.is_empty() && self.label_follows() {
            return self.end_operators(ops, Some(token));
        }
        // `IN`, and the `NOT_LA` before it.
        self.pos += 1 + usize::from(negated);
        self.open_list(ops, token, OpenKind::In { negated }, rank)
    }

    /// `ANY`, `SOME` or `ALL` (`all`) at the cursor, after the `subquery_Op`
    /// at `op` named `name`, which [`Parser::reduce_before`] already took at
    /// its own precedence (M2d-8): gram.y's `a_expr subquery_Op sub_type
    /// '(' a_expr ')' %prec Op`. The operand opens at the `(`
    /// ([`Parser::open_list`]) and the form is built at its `)`, over the
    /// operand on top, as a postfix form is (the oracle accepts
    /// `SELECT a = ANY (b) = c`). The oracle rejects `SELECT a = ANY` and
    /// `SELECT a = ANY b` at the token after `ANY`.
    fn sub_step(
        &mut self,
        ops: &mut Operators<'a>,
        op: &Token,
        name: Vec<String>,
        all: bool,
        rank: usize,
    ) -> Result<()> {
        self.bump();
        self.open_list(ops, op, OpenKind::Sub { name, all }, rank)
    }

    /// The `(` of an IN list or an ANY operand at the cursor, for the
    /// operator at `op`: the oracle's syntax error at any other token (or
    /// the end). A subquery right after it ([`Parser::select_follows`]) is
    /// the `select_with_parens` (M2e-8): [`Parser::operator_step`] reads it
    /// next ([`Operators::subquery`]). Else it opens a nesting level at the `(`
    /// ([`Parser::enter`]), as a parenthesis does (PostgreSQL's parser
    /// stack holds it until the `)`), and waits on the stack as an
    /// [`Open`] barrier; the loop reads the first element next.
    ///
    /// **No recursion.** The elements are read by this same loop on the
    /// same stack, not by a nested [`Parser::parse_expr`]: a nest
    /// `a IN (a IN (...))` costs no stack frame, only a level each.
    fn open_list(
        &mut self,
        ops: &mut Operators<'a>,
        op: &Token,
        kind: OpenKind,
        rank: usize,
    ) -> Result<()> {
        let open = self.peek();
        let Some(open) = open.filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(open));
        };
        if self.select_follows() {
            // One more level than the subquery's own `(` opens, closed when
            // its form is built ([`Parser::subquery_form`]): a level of
            // `1 IN (SELECT 1 IN (SELECT ...))` costs about 1660 bytes of
            // stack (M2e-8, measured: 157 levels parse and drop on a
            // 256 KiB debug thread with the bound lifted), more than the
            // 1000 a level that `max_depth` levels allow, so it counts as
            // two (D-c).
            self.enter(op)?;
            ops.subquery = Some(Subquery {
                kind,
                offset: op.span.start,
            });
            return Ok(());
        }
        self.enter(open)?;
        self.bump();
        let first = self.peek().map_or(self.sql.len(), |t| t.span.start);
        ops.pending.push(Pending {
            name: OpName::Open(Open {
                kind,
                start: ops.operands.len(),
                first,
                element: first,
            }),
            prefix: false,
            signs: 0,
            rank,
            offset: op.span.start,
        });
        ops.lists += 1;
        Ok(())
    }

    /// Whether a `select_no_parens` starts right after the `(` at the
    /// cursor ([`starts_select`]: `SELECT`, `TABLE`, `WITH`, `WITH_LA`, or
    /// `VALUES (`), so the `(` is a `select_with_parens`' own: none of
    /// those starts an `a_expr` (the oracle makes `a IN (values)` and
    /// `a IN (values.x)` a list, `a IN (VALUES (1))` a SubLink). With more
    /// `(` first (`a IN ((SELECT 1))`) the list opens, and
    /// [`Parser::build_open`] decides at its `)`: Bison shifts the inner
    /// `select_with_parens`' `)` into the outer one only when nothing else
    /// is in it (`a IN ((SELECT 1), 2)` is a list).
    fn select_follows(&self) -> bool {
        starts_select(self.tokens.get(self.pos + 1), self.tokens.get(self.pos + 2))
    }

    /// The `select` (or its error; its height is [`Parser::height`]) after
    /// the IN or ANY `subquery` (M2e-8): the SubLink over the operand on
    /// top ([`Parser::subquery_link`]), a postfix form
    /// ([`Parser::push_form`]: `a IN (SELECT 1)::int` casts the whole
    /// form, `a IN (SELECT 1)[1]` and `.b` are the oracle's syntax error),
    /// then the token after it, as after an operand.
    #[inline(never)]
    fn push_subquery(
        &mut self,
        ops: &mut Operators<'a>,
        subquery: Subquery,
        select: Result<Box<Node>>,
    ) {
        if let Err(e) = self.subquery_form(ops, subquery, select) {
            ops.error = Some(e);
        }
    }

    fn subquery_form(
        &mut self,
        ops: &mut Operators<'a>,
        subquery: Subquery,
        select: Result<Box<Node>>,
    ) -> Result<()> {
        let select = (select?, self.height);
        // The level [`Parser::open_list`] opened at the operator.
        self.leave();
        let Some(left) = ops.operands.pop() else {
            return Err(internal(
                subquery.offset,
                "a subquery lost its left operand",
            ));
        };
        let (form, height) = self.subquery_link(subquery.kind, left, select, subquery.offset)?;
        if self.push_form(ops, form, height)? {
            self.after_operand(ops)?;
        }
        Ok(())
    }

    /// The SubLink of IN or ANY (`kind`, the operator at byte `offset`)
    /// over `left` and the subquery's `select`, each with its height, as
    /// gram.y builds it: IN is `ANY_SUBLINK` with `testexpr` `$1`, no
    /// `operName`, at `@2`, and NOT IN `makeNotExpr` over it at `@2` (the
    /// `NOT`); `subquery_Op sub_type select_with_parens` is `ANY_SUBLINK`
    /// or `ALL_SUBLINK` with `operName` the operator's name, at `@2`. One
    /// node higher than the taller of `left` and `select` (the NOT one
    /// more), RecursionLimit at the operator past `max_depth`.
    #[inline(never)]
    fn subquery_link(
        &self,
        kind: OpenKind,
        (left, left_height): (Box<Node>, usize),
        (select, select_height): (Box<Node>, usize),
        offset: usize,
    ) -> Result<(Box<Node>, usize)> {
        let location = offset_i32(offset)?;
        let height = self.bounded_height(left_height.max(select_height) + 1, offset)?;
        let string = |sval: String| Node {
            node: Some(node::Node::String(PgString { sval })),
        };
        let (link_type, oper_name, negated) = match kind {
            OpenKind::In { negated } => (SubLinkType::AnySublink, Vec::new(), negated),
            OpenKind::Sub { name, all } => {
                let link_type = if all {
                    SubLinkType::AllSublink
                } else {
                    SubLinkType::AnySublink
                };
                (link_type, name.into_iter().map(string).collect(), false)
            }
        };
        let link = sublink(link_type, Some(left), oper_name, select, location);
        if !negated {
            return Ok((link, height));
        }
        let height = self.bounded_height(height + 1, offset)?;
        let not = Box::new(Node {
            node: Some(node::Node::BoolExpr(Box::new(BoolExpr {
                xpr: None,
                boolop: BoolExprType::NotExpr.into(),
                args: vec![*link],
                location,
            }))),
        });
        Ok((not, height))
    }

    /// `,` or `)` at `token` (the cursor) after an element, with an IN list
    /// or an ANY operand open (M2d-8). Every operator above the innermost
    /// [`Open`] is in the element and reduces now. Then:
    ///
    /// - `,` in an IN list: the next element follows (false). An ANY
    ///   operand is one `a_expr`, so a `,` there is the oracle's syntax
    ///   error at it (`SELECT a = ANY (b, c)`);
    /// - `)`: the level closes and the form is built
    ///   ([`Parser::build_open`]) over the operand below its elements, then
    ///   [`Parser::push_form`].
    fn close_step(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<bool> {
        loop {
            match ops.pending.last() {
                Some(Pending {
                    name: OpName::Open(open),
                    ..
                }) => {
                    if token.kind == TokenKind::RParen {
                        break;
                    }
                    if !matches!(open.kind, OpenKind::In { .. }) {
                        return Err(self.syntax(Some(token)));
                    }
                    self.bump();
                    let next = self.peek().map_or(self.sql.len(), |t| t.span.start);
                    if let Some(Pending {
                        name: OpName::Open(open),
                        ..
                    }) = ops.pending.last_mut()
                    {
                        open.element = next;
                    }
                    return Ok(false);
                }
                Some(_) => self.reduce(ops)?,
                None => return Err(internal(token.span.start, "a `)` lost its list")),
            }
        }
        let Some(Pending {
            name: OpName::Open(open),
            offset,
            ..
        }) = ops.pending.pop()
        else {
            return Err(internal(token.span.start, "a `)` lost its list"));
        };
        ops.lists = ops.lists.saturating_sub(1);
        self.leave();
        self.bump();
        let (form, height) = self.build_open(ops, open, offset)?;
        self.push_form(ops, form, height)
    }

    /// The form of `open`, its operator at byte `offset`, over its
    /// elements (the operands from `open.start` on) and the left operand
    /// below them, as gram.y builds it: `makeSimpleA_Expr(AEXPR_IN, "="
    /// (or "<>" after NOT), $1, (Node *) list, @2)`, or `makeA_Expr(
    /// AEXPR_OP_ANY (or AEXPR_OP_ALL), name, $1, $5, @2)`. With its height.
    ///
    /// **Height.** The `List` is one node higher than its tallest element,
    /// and the IN `A_Expr` one higher than it or the left operand; the ANY
    /// `A_Expr` is one higher than its taller operand. Past `max_depth` is
    /// RecursionLimit at the operator. A list of any length is two high
    /// over its elements, built in one pass.
    fn build_open(
        &mut self,
        ops: &mut Operators<'a>,
        open: Open,
        offset: usize,
    ) -> Result<(Box<Node>, usize)> {
        if open.start == 0 || open.start > ops.operands.len() {
            return Err(internal(offset, "a list lost its operands"));
        }
        let mut elements = ops.operands.split_off(open.start);
        let Some((left, left_height)) = ops.operands.pop() else {
            return Err(internal(offset, "a list lost its left operand"));
        };
        // One element that is a whole `select_with_parens` starting right
        // after the `(`: the `(` is that one's too, so the form is a
        // SubLink (M2e-8; the oracle: `a IN ((SELECT 1))`, `a = ANY
        // (((SELECT 1)))`). Its SelectStmt is one lower than its SubLink.
        if let [(element, height)] = elements.as_mut_slice() {
            let first = offset_i32(open.first)?;
            if let Some((subselect, location)) = bare_select(element) {
                if *location == first {
                    if let Some(select) = subselect.take() {
                        let select = (select, height.saturating_sub(1));
                        return self.subquery_link(open.kind, (left, left_height), select, offset);
                    }
                }
            }
        }
        let string = |sval: String| Node {
            node: Some(node::Node::String(PgString { sval })),
        };
        let (expr, right_height) = match open.kind {
            OpenKind::In { negated } => {
                let mut tallest = 0;
                let items: Vec<Node> = elements
                    .into_iter()
                    .map(|(element, height)| {
                        tallest = tallest.max(height);
                        *element
                    })
                    .collect();
                if items.is_empty() {
                    return Err(internal(offset, "an IN list with no element"));
                }
                let list_height = self.bounded_height(tallest + 1, offset)?;
                let name = if negated { "<>" } else { "=" };
                let expr = AExpr {
                    kind: AExprKind::AexprIn.into(),
                    name: vec![string(name.to_owned())],
                    lexpr: Some(left),
                    rexpr: Some(Box::new(Node {
                        node: Some(node::Node::List(List { items })),
                    })),
                    location: offset_i32(offset)?,
                };
                (expr, list_height)
            }
            OpenKind::Sub { name, all } => {
                let mut elements = elements.into_iter();
                let (Some((right, height)), None) = (elements.next(), elements.next()) else {
                    return Err(internal(offset, "an ANY operand is not one a_expr"));
                };
                let kind = if all {
                    AExprKind::AexprOpAll
                } else {
                    AExprKind::AexprOpAny
                };
                let expr = AExpr {
                    kind: kind.into(),
                    name: name.into_iter().map(string).collect(),
                    lexpr: Some(left),
                    rexpr: Some(right),
                    location: offset_i32(offset)?,
                };
                (expr, height)
            }
        };
        let height = self.bounded_height(left_height.max(right_height) + 1, offset)?;
        let form = Box::new(Node {
            node: Some(node::Node::AExpr(Box::new(expr))),
        });
        Ok((form, height))
    }

    /// `ESCAPE` at `token` (the cursor) after an operand (M2d-6).
    ///
    /// gram.y has `ESCAPE` only in `a_expr LIKE a_expr ESCAPE a_expr` and
    /// its five siblings, each `%prec LIKE` (or `NOT_LA`, `ILIKE`,
    /// `SIMILAR`: the same row). The `%nonassoc ESCAPE` row just above
    /// LIKE resolves one conflict: right after a pattern, `ESCAPE` is
    /// shifted, never the pattern rule reduced. In every other state no
    /// rule shifts `ESCAPE`, so the parser reduces until it reaches one
    /// that does, or the target:
    ///
    /// - the nearest pending pattern operator with no `ESCAPE` yet takes it:
    ///   every operator above it is in its pattern and reduces now, whatever
    ///   its precedence (the oracle: `SELECT a LIKE NOT b ESCAPE c` is
    ///   `a LIKE (NOT b) ESCAPE c`, and `SELECT a LIKE NOT b LIKE c ESCAPE d
    ///   ESCAPE e` gives each LIKE its own). It stays pending at its row, so
    ///   after the escape operand `||` binds into it (`ESCAPE c || d`), `=`
    ///   reduces it, and another pattern operator is the `%nonassoc` error
    ///   (`SELECT a LIKE b ESCAPE c LIKE d` at the second LIKE). The search
    ///   stops at an IN list or an ANY operand ([`Open`]): a pattern
    ///   operator below one is outside its parentheses
    ///   (`x LIKE a + ANY (b ESCAPE c)`);
    /// - with none, the expression ends at `ESCAPE`, which the target reads
    ///   as its label (`SELECT a = b escape`,
    ///   `SELECT a LIKE b ESCAPE c escape`); a token after that label is
    ///   the target's error (`SELECT a = b ESCAPE c` at `c`).
    fn escape_step(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<()> {
        let open = ops
            .pending
            .iter()
            .rposition(|op| {
                matches!(
                    op.name,
                    OpName::Pattern(Pattern { escaped: false, .. }) | OpName::Open(_)
                )
            })
            .filter(|&at| {
                ops.pending
                    .get(at)
                    .is_some_and(|op| matches!(op.name, OpName::Pattern(_)))
            });
        let Some(at) = open else {
            return self.end_operators(ops, Some(token));
        };
        while ops.pending.len() > at + 1 {
            self.reduce(ops)?;
        }
        match ops.pending.last_mut() {
            Some(Pending {
                name: OpName::Pattern(pattern),
                ..
            }) => pattern.escaped = true,
            _ => {
                return Err(internal(
                    token.span.start,
                    "ESCAPE lost its pattern operator",
                ))
            }
        }
        self.bump();
        Ok(())
    }

    /// Whether the token after the one at the cursor ends a target after a
    /// `BareColLabel` and starts no `a_expr`: the end of input, `;`, `,` or
    /// a clause keyword ([`SELECT_CLAUSES`], all reserved); and a
    /// subquery's `)` when this expression is a target of that subquery,
    /// at the depth its targets start at ([`Parser::subquery`], M2e-8: the
    /// oracle names the target `and` in `SELECT (SELECT 1 and)` and in
    /// `(SELECT a < b and)`, and rejects `(SELECT (1 and))` and
    /// `(SELECT a OR b and)` at the `)`). Every nested expression is a
    /// nesting level deeper.
    fn label_follows(&self) -> bool {
        self.tokens.get(self.pos + 1).is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || matches!(t.kind, TokenKind::Keyword { token: id, .. } if SELECT_CLAUSES.contains(&id))
                || self.ends_query_suffix(t)
                || (self.subquery == Some(self.depth) && self.closes_subquery(t))
        })
    }

    /// `IS`, `ISNULL` or `NOTNULL` at `token` (the cursor, [`test_keyword`])
    /// after an operand (M2d-5). Whether a postfix form was built and the
    /// token after it is read as after an operand (the caller's loop).
    ///
    /// gram.y: `%nonassoc IS ISNULL NOTNULL`, above `NOT` and below the
    /// comparisons. What binds tighter reduces first
    /// ([`Parser::reduce_before`]), and a pending `IS DISTINCT FROM` at
    /// this level is the `%nonassoc` error at the token (the oracle rejects
    /// `SELECT a IS DISTINCT FROM b IS NULL` and `... b ISNULL` at the
    /// second keyword). Then:
    ///
    /// - `IS` is a `BARE_LABEL` keyword, so with nothing pending and the
    ///   target ending right after it ([`Parser::label_follows`]), it is
    ///   the target's label, as `AND` is (the oracle names the target `is`
    ///   in `SELECT a IS`, `SELECT a < b is` and `SELECT a IS NULL is`, and
    ///   rejects `SELECT a OR b is` and `SELECT NOT a is` at the end);
    /// - `ISNULL` and `NOTNULL` are always the operator (`SELECT 1 isnull`
    ///   is a `NullTest`);
    /// - `IS [NOT] DISTINCT FROM` waits on the stack for its right operand,
    ///   at this level;
    /// - a postfix form ([`Parser::read_is_form`]) is built over the
    ///   operand on top at once: every one ends at its last keyword, so
    ///   nothing is pending at this level and they chain
    ///   (`a IS NULL IS NULL`, `a ISNULL = b`). It is one node higher than
    ///   its operand, two with a `NOT` over it, and adds no nesting level.
    ///
    /// A postfix form is an `a_expr`, not a `c_expr`: `::` casts the whole
    /// form (`a_expr TYPECAST Typename`: `SELECT a IS NULL::int` is
    /// `(a IS NULL)::int`), so it waits in [`Operators::recast`] for
    /// [`Parser::operator_step`] to cast it; `[` and `.` are the oracle's
    /// syntax error there (`SELECT a IS NULL[1]`, `SELECT a IS NULL.b`).
    fn test_step(&mut self, ops: &mut Operators<'a>, token: &Token, symbol: &str) -> Result<bool> {
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(token.span.start, "an IS form has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        if symbol == "IS" && ops.pending.is_empty() && self.label_follows() {
            self.end_operators(ops, Some(token))?;
            return Ok(false);
        }
        if ops.lower_bound {
            self.b_expr_is_form(symbol)?;
        }
        self.bump();
        let (test, negated) = match symbol {
            "ISNULL" => (Test::Null(NullTestType::IsNull), false),
            "NOTNULL" => (Test::Null(NullTestType::IsNotNull), false),
            _ => match self.read_is_form()? {
                IsForm::Postfix(test, negated) => (test, negated),
                IsForm::Distinct(kind) => {
                    ops.pending.push(Pending {
                        name: OpName::Distinct(kind),
                        prefix: false,
                        signs: 0,
                        rank,
                        offset: token.span.start,
                    });
                    return Ok(false);
                }
            },
        };
        let Some((arg, height)) = ops.operands.pop() else {
            return Err(internal(token.span.start, "an IS form lost its operand"));
        };
        let offset = token.span.start;
        let height = self.bounded_height(height + 1 + usize::from(negated), offset)?;
        let location = match test {
            Test::Json(..) => self.operand_start(ops, offset)?,
            _ => offset,
        };
        let form = test_node(arg, test, negated, offset_i32(location)?)?;
        self.push_form(ops, form, height)
    }

    /// The byte offset of the first token of the operand on top, which an
    /// IS form at `is` takes (M2e-12): gram.y's `@1` of the `IS JSON`
    /// rule. [`Parser::reduce_before`] at IS's level ran, so what is still
    /// pending binds less tightly than IS, and the operand starts right
    /// after it: after a prefix `NOT` (`NOT_LA`), `AND` or `OR` (one token
    /// each), after an IN list's `(` or last `,` or ANY's `(`
    /// ([`Open::element`]), or, with nothing pending, where the whole
    /// expression does ([`Operators::start`]: `- a`, `x + (a)` and
    /// `a IS NULL` start at their first token). A BETWEEN reading its lower
    /// bound is a barrier too, but `b_expr` has no IS JSON
    /// ([`Parser::b_expr_is_form`] rejected it). Anything else here is a
    /// bug: an internal error, never a wrong location.
    fn operand_start(&self, ops: &Operators<'a>, is: usize) -> Result<usize> {
        let Some(top) = ops.pending.last() else {
            return Ok(ops.start);
        };
        match &top.name {
            OpName::Open(open) => Ok(open.element),
            OpName::Not | OpName::And | OpName::Or => {
                let after = self.tokens.partition_point(|t| t.span.start <= top.offset);
                Ok(self
                    .tokens
                    .get(after)
                    .map_or(self.sql.len(), |t| t.span.start))
            }
            _ => Err(internal(
                is,
                "an IS form over an operator that binds tighter",
            )),
        }
    }

    /// A postfix form just built (an IS form, an IN list, an ANY form), of
    /// `height`: it is an `a_expr`, not a `c_expr`, so a `::` casts it
    /// ([`Operators::recast`]: false), `[` and `.` are the oracle's syntax
    /// error after it (`SELECT a IS NULL[1]`, `SELECT a IN (b).c`), and
    /// anything else is read after it as after an operand (true).
    fn push_form(
        &mut self,
        ops: &mut Operators<'a>,
        form: Box<Node>,
        height: usize,
    ) -> Result<bool> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Typecast => {
                self.height = height;
                ops.recast = Some(form);
                Ok(false)
            }
            Some(t) if matches!(t.kind, TokenKind::LBracket | TokenKind::Dot) => {
                Err(self.syntax(Some(t)))
            }
            _ => {
                ops.operands.push((form, height));
                Ok(true)
            }
        }
    }

    /// `COLLATE` or `AT` at `token` (the cursor) after an operand (M2d-9).
    /// Whether a postfix form was built and the token after it is read as
    /// after an operand (the caller's loop), as [`Parser::test_step`]'s.
    ///
    /// gram.y: `a_expr COLLATE any_name` (the rule's precedence is
    /// `COLLATE`'s, its last terminal), `a_expr AT TIME ZONE a_expr %prec
    /// AT` and `a_expr AT LOCAL %prec AT`, with `%left AT` below `%left
    /// COLLATE` below `%right UMINUS`, all above `'^'`. b_expr has none of
    /// them, so in a BETWEEN's lower bound the keyword is the oracle's
    /// syntax error at it (`a BETWEEN b COLLATE "C" AND d`). Else what
    /// binds tighter reduces first: only a prefix `+` or `-` (`- a COLLATE
    /// c` is `(- a) COLLATE c`), and a pending `AT TIME ZONE` before `AT`
    /// (left associative: `a AT TIME ZONE b AT LOCAL` is over the first
    /// one). Everything else pending stays, and the form takes the operand
    /// on top (`a + b COLLATE c`, `~ a AT LOCAL`, `a AT TIME ZONE b
    /// COLLATE c`, `x LIKE a ESCAPE b COLLATE c`). Then the token after
    /// the keyword decides:
    ///
    /// - after `COLLATE`, a `ColId` starts the `any_name`
    ///   ([`Parser::parse_any_name`]): `makeNode(CollateClause)` with `arg`
    ///   the operand, `collname` the names (`"C"` is `C`, `pg_catalog.
    ///   "default"` two names, `Foo` `foo`) and `location` the `COLLATE`;
    /// - after `AT`, `TIME` must take `ZONE` (the oracle rejects `SELECT a
    ///   AT TIME` at the end and `SELECT a AT TIME x` at `x`), and the
    ///   operator waits at AT's row for its zone, an `a_expr` (`a AT TIME
    ///   ZONE b + c` is `(a AT TIME ZONE b) + c`); `LOCAL` is
    ///   `makeFuncCall(SystemFuncName("timezone"), list_make1($1),
    ///   COERCE_SQL_SYNTAX, -1)` over the operand;
    /// - else no rule takes the keyword as an operator. `AT` and `COLLATE`
    ///   are `BARE_LABEL` keywords, so with nothing pending and the target
    ///   ending right after the keyword ([`Parser::label_follows`]) it is
    ///   the target's label (the oracle names the target `at` in
    ///   `SELECT 1 at`, `SELECT -1 at` and `SELECT a COLLATE c at`, and
    ///   `collate` in `SELECT 1 collate, 2`). With an operator pending, the
    ///   keyword was shifted inside its right operand, so the token after
    ///   it is the oracle's syntax error (`SELECT 1 + 2 at` and `SELECT a
    ///   AT TIME ZONE b collate` at the end, `SELECT a COLLATE 'x'` at the
    ///   string, `SELECT a COLLATE select` at `select`, `SELECT a AT ZONE
    ///   b` at `ZONE`, `SELECT (1 at)` at the `)`).
    ///
    /// Each postfix form is an `a_expr`, no `c_expr` ([`Parser::push_form`]:
    /// `a COLLATE c::text` casts the whole form, `a COLLATE "C"[1]` and
    /// `a AT LOCAL.b` are the oracle's syntax error at the `[` and the `.`).
    /// It is one node higher than its operand; `AT TIME ZONE` one higher
    /// than its taller operand ([`Parser::reduce`]). None opens a nesting
    /// level: PostgreSQL reduces a postfix form at once, and the left
    /// associative `AT TIME ZONE` before the next one, so neither holds
    /// its parser stack.
    #[inline(never)]
    fn collate_or_at_step(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<bool> {
        if ops.lower_bound {
            return Err(self.syntax(Some(token)));
        }
        let collate = is_keyword(token, PgToken::Collate);
        let symbol = if collate { "COLLATE" } else { "AT" };
        let (rank, assoc) = precedence(symbol)
            .ok_or_else(|| internal(token.span.start, "COLLATE or AT has no precedence"))?;
        self.reduce_before(ops, rank, assoc, token)?;
        let offset = token.span.start;
        let next = self.tokens.get(self.pos + 1);
        let collname = if collate && next.is_some_and(|t| is_col_id(&t.kind)) {
            self.bump();
            Some(self.parse_any_name()?)
        } else if !collate && next.is_some_and(|t| is_keyword(t, PgToken::Time)) {
            let zone = self.tokens.get(self.pos + 2);
            if !zone.is_some_and(|t| is_keyword(t, PgToken::Zone)) {
                return Err(self.syntax(zone));
            }
            self.pos += 3;
            ops.pending.push(Pending {
                name: OpName::AtTimeZone,
                prefix: false,
                signs: 0,
                rank,
                offset,
            });
            return Ok(false);
        } else if !collate && next.is_some_and(|t| is_keyword(t, PgToken::Local)) {
            self.pos += 2;
            None
        } else {
            if ops.pending.is_empty() && self.label_follows() {
                self.end_operators(ops, Some(token))?;
                return Ok(false);
            }
            return Err(self.syntax(next));
        };
        let Some((arg, height)) = ops.operands.pop() else {
            return Err(internal(offset, "COLLATE or AT lost its operand"));
        };
        let height = self.bounded_height(height + 1, offset)?;
        let form = match collname {
            Some(names) => node::Node::CollateClause(Box::new(CollateClause {
                arg: Some(arg),
                collname: names.into_iter().map(string_node).collect(),
                location: offset_i32(offset)?,
            })),
            None => timezone_call(vec![*arg], -1),
        };
        self.push_form(ops, Box::new(Node { node: Some(form) }), height)
    }

    /// `OVERLAPS` at `token` (the cursor) after an operand (M2e-7): gram.y's
    /// `a_expr: row OVERLAPS row`, where a `row` is `ROW (...)` or an
    /// implicit row as it is, with nothing around it or after it. So the
    /// operand on top must be a row that starts where the operand did
    /// ([`Parser::is_row`]); anything else (no row, a row in parentheses, a
    /// cast or a form over one, an OVERLAPS form) is the oracle's syntax
    /// error at `OVERLAPS` (`SELECT a overlaps`, `SELECT ((a, b)) OVERLAPS
    /// (c, d)`, `SELECT ROW(a, b)::t OVERLAPS (c, d)`). OVERLAPS is no
    /// `BARE_LABEL`, and b_expr has no OVERLAPS (the lower-bound branch of
    /// [`Parser::after_operand`] rejects it first).
    ///
    /// Nothing reduces first: the rule takes the row itself, so whatever
    /// is pending takes the whole form (`x + (a, b) OVERLAPS (c, d)` is
    /// `x + overlaps(...)`, `- (a, b) OVERLAPS (c, d)` the minus over it).
    /// The right row is read next ([`Operators::overlaps`]).
    fn overlaps_step(&mut self, ops: &mut Operators<'a>, token: &Token) -> Result<()> {
        let row = ops
            .operands
            .last()
            .is_some_and(|(operand, _)| self.is_row(operand, ops.operand_start));
        if !row {
            return Err(self.syntax(Some(token)));
        }
        self.bump();
        ops.overlaps = Some(token.span.start);
        Ok(())
    }

    /// The `right` row of the `OVERLAPS` at byte `at` (its height is
    /// [`Parser::height`]) over the row on top: the call
    /// ([`Parser::overlaps_call`]), a postfix form ([`Parser::push_form`]:
    /// `::` casts the whole form, `[` and `.` are the oracle's syntax
    /// error), then the token after it, as after an operand.
    #[inline(never)]
    fn push_overlaps(&mut self, ops: &mut Operators<'a>, right: Result<Box<Node>>, at: usize) {
        if let Err(e) = self.overlaps_form(ops, right, at) {
            ops.error = Some(e);
        }
    }

    fn overlaps_form(
        &mut self,
        ops: &mut Operators<'a>,
        right: Result<Box<Node>>,
        at: usize,
    ) -> Result<()> {
        let right = (right?, self.height);
        let Some(left) = ops.operands.pop() else {
            return Err(internal(at, "OVERLAPS lost its row"));
        };
        let (form, height) = self.overlaps_call(left, right, at)?;
        if self.push_form(ops, form, height)? {
            self.after_operand(ops)?;
        }
        Ok(())
    }

    /// In a BETWEEN's lower bound (M2d-7), the IS form at the cursor
    /// (`symbol` is [`test_keyword`]'s) must be one gram.y's `b_expr` has:
    /// `IS [NOT] DISTINCT FROM` or `IS [NOT] DOCUMENT`. Any other is the
    /// oracle's syntax error at its first token that b_expr cannot take:
    /// `ISNULL` and `NOTNULL` themselves, else the token after `IS [NOT]`
    /// (`a BETWEEN b IS NULL AND c` at NULL, `b IS NOT NULL` at NULL,
    /// `b IS NFC NORMALIZED` at NFC, `b IS JSON` at JSON, `b IS` at the
    /// end, `b IS NOT AND c` at AND). [`Parser::read_is_form`] then reads a
    /// form this lets through, with its own errors (`b IS DISTINCT c`).
    fn b_expr_is_form(&self, symbol: &str) -> Result<()> {
        let at = self.peek();
        if symbol != "IS" {
            return Err(self.syntax(at));
        }
        let mut next = self.pos + 1;
        if self
            .tokens
            .get(next)
            .is_some_and(|t| is_keyword(t, PgToken::Not))
        {
            next += 1;
        }
        let form = self.tokens.get(next);
        if form
            .is_some_and(|t| is_keyword(t, PgToken::Distinct) || is_keyword(t, PgToken::DocumentP))
        {
            return Ok(());
        }
        Err(self.syntax(form))
    }

    /// What follows `IS` (at `is`; the cursor is past it), up to the
    /// form's last keyword. gram.y's `a_expr IS ...` rules: `[NOT] NULL_P`,
    /// `[NOT] TRUE_P`, `FALSE_P`, `UNKNOWN`, `[NOT] DISTINCT FROM`,
    /// `[NOT] DOCUMENT_P`, `[NOT] [unicode_normal_form] NORMALIZED`
    /// (`NFC`, `NFD`, `NFKC`, `NFKD`, whose value is upper case) and
    /// `[NOT] json_predicate_type_constraint`. Every other token is the
    /// oracle's syntax error at it (`SELECT a IS NOT`, `SELECT a IS NFC`
    /// and `SELECT a IS DISTINCT` at the end, `SELECT a IS DISTINCT b` at
    /// `b`, `SELECT a IS BOGUS NORMALIZED` at `BOGUS`, `SELECT a IS NOT NOT
    /// NULL` at the second `NOT`, and `SELECT a IS NOT LIKE b` at `NOT`,
    /// which is `NOT_LA` there).
    ///
    /// `[NOT] JSON ...` (M2e-12) is read by parser/json.rs's
    /// [`Parser::read_json_predicate`]: `IS NOT JSON` is a `NOT` over the
    /// predicate.
    fn read_is_form(&mut self) -> Result<IsForm> {
        let not = self.peek().is_some_and(|t| is_keyword(t, PgToken::Not));
        if not {
            self.bump();
        }
        let token = self.peek();
        let id = match token.map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => id,
            _ => return Err(self.syntax(token)),
        };
        let test = match id {
            PgToken::NullP => Test::Null(pick(not, NullTestType::IsNull, NullTestType::IsNotNull)),
            PgToken::TrueP => Test::Bool(pick(not, BoolTestType::IsTrue, BoolTestType::IsNotTrue)),
            PgToken::FalseP => {
                Test::Bool(pick(not, BoolTestType::IsFalse, BoolTestType::IsNotFalse))
            }
            PgToken::Unknown => Test::Bool(pick(
                not,
                BoolTestType::IsUnknown,
                BoolTestType::IsNotUnknown,
            )),
            PgToken::DocumentP => Test::Document,
            PgToken::Normalized => Test::Normalized(None),
            PgToken::Nfc | PgToken::Nfd | PgToken::Nfkc | PgToken::Nfkd => {
                let name = match id {
                    PgToken::Nfc => "NFC",
                    PgToken::Nfd => "NFD",
                    PgToken::Nfkc => "NFKC",
                    _ => "NFKD",
                };
                let at = token.map_or(0, |t| t.span.start);
                self.bump();
                let next = self.peek();
                if !next.is_some_and(|t| is_keyword(t, PgToken::Normalized)) {
                    return Err(self.syntax(next));
                }
                Test::Normalized(Some((name, at)))
            }
            PgToken::Distinct => {
                self.bump();
                let next = self.peek();
                if !next.is_some_and(|t| is_keyword(t, PgToken::From)) {
                    return Err(self.syntax(next));
                }
                self.bump();
                let kind = pick(not, AExprKind::AexprDistinct, AExprKind::AexprNotDistinct);
                return Ok(IsForm::Distinct(kind));
            }
            PgToken::Json => {
                let (item_type, unique) = self.read_json_predicate()?;
                return Ok(IsForm::Postfix(Test::Json(item_type, unique), not));
            }
            _ => return Err(self.syntax(token)),
        };
        self.bump();
        // `IS NOT NULL` and `IS NOT TRUE` (...) are folded into the type.
        let negated = not && matches!(test, Test::Document | Test::Normalized(_));
        Ok(IsForm::Postfix(test, negated))
    }

    /// Bison's shift-reduce choice at `token`, whose precedence is `rank`
    /// and `assoc`, after an operand: reduce each pending operator that
    /// binds tighter (its rank is higher, or equal and the level is left
    /// associative). Equal and `%nonassoc` is a syntax error at `token`.
    /// What is still pending binds less tightly: `token` takes the operand.
    fn reduce_before(
        &mut self,
        ops: &mut Operators<'a>,
        rank: usize,
        assoc: Associativity,
        token: &Token,
    ) -> Result<()> {
        while let Some(top) = ops.pending.last() {
            // A BETWEEN reading its lower bound is a barrier, as a `(` is,
            // and so is an IN list or an ANY operand.
            if matches!(
                top.name,
                OpName::Between(Between { lower: true, .. }) | OpName::Open(_)
            ) {
                break;
            }
            let reduce = match top.rank.cmp(&rank) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => match assoc {
                    Left => true,
                    Right => false,
                    NonAssoc => return Err(self.syntax(Some(token))),
                },
            };
            if !reduce {
                break;
            }
            self.reduce(ops)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn extend_list_query(&mut self, ops: &mut Operators<'a>) -> Result<bool> {
        let Some(Pending {
            name: OpName::Open(open),
            ..
        }) = ops.pending.last()
        else {
            return Ok(false);
        };
        if ops.operands.len() != open.start + 1 {
            return Ok(false);
        }
        let Some((expr, height)) = ops.operands.last_mut() else {
            return Ok(false);
        };
        self.height = *height;
        let extended = self.extend_subquery_expr(expr, offset_i32(open.first)?)?;
        if extended {
            *height = self.height;
        }
        Ok(extended)
    }

    /// The end of the expression, at `next` (no operator token): reduce
    /// every pending operator.
    ///
    /// An operator keyword ([`continuing_keyword`]: `OPERATOR` with no `(`
    /// after it) that binds tighter than a pending operator takes that
    /// operator's right operand, as Bison shifts it there: it is
    /// Unsupported at the keyword, never the target's bare label nor a
    /// token after a whole expression. `OPERATOR` binds tighter than the
    /// comparisons and less tightly than `Op`: the oracle rejects
    /// `SELECT a < b operator` at the end of input and makes `operator`
    /// the label of `SELECT a || b operator`. (M2d-1 had this rule for AT
    /// and COLLATE too; M2d-9 built both, and
    /// [`Parser::collate_or_at_step`] decides each case it covered: the
    /// oracle rejects `SELECT 1 + 2 at` at the end and accepts
    /// `SELECT 1 + 2 at local`. The LIKE family, BETWEEN, IN and `NOT_LA`
    /// decide it in their own steps.)
    ///
    /// Every other token that may follow an `a_expr` binds less tightly
    /// than every operator built here, or is `::`,
    /// `.`, `[`, which the operand took, so the operators reduce before it
    /// and it sees the state an operand alone leaves.
    ///
    /// In an IN list or an ANY operand ([`Operators::lists`]) only `,` and
    /// `)` end an element ([`Parser::close_step`]), and no keyword is a
    /// label, so anything else here is an error, by the rule of
    /// `close_paren` (parser/expr.rs): the end, `;`, `]` and what
    /// [`ends_expression`] names are the oracle's syntax error at it
    /// (`a IN (1`, `a IN (b c)`, `a IN (1 'x')`, `a = ANY (b c)`); any other
    /// token may continue the element with grammar not built (a call's
    /// `(`), so it is Unsupported.
    fn end_operators(&mut self, ops: &mut Operators<'a>, next: Option<&Token>) -> Result<()> {
        if ops.lists > 0 {
            return Err(match next {
                Some(t)
                    if !matches!(t.kind, TokenKind::Semicolon | TokenKind::RBracket)
                        && !ends_expression(t) =>
                {
                    self.unsupported(t, "token inside parentheses")
                }
                other => self.syntax(other),
            });
        }
        if let Some(t) = next {
            if let Some(symbol) = continuing_keyword(t) {
                let (rank, assoc) = precedence(symbol).ok_or_else(|| {
                    internal(t.span.start, "an operator keyword has no precedence")
                })?;
                self.reduce_before(ops, rank, assoc, t)?;
                if !ops.pending.is_empty() {
                    return Err(self.unsupported(t, "an operator keyword after an operator"));
                }
            }
        }
        while !ops.pending.is_empty() {
            self.reduce(ops)?;
        }
        ops.done = true;
        Ok(())
    }

    /// Reduce the operator on top of the stack over its operands: a prefix
    /// minus token folds into a constant ([`negate`]; `OPERATOR(-) 1` does
    /// not: the oracle keeps the `A_Expr` over ival 1); `AND`, `OR` and
    /// `NOT` are a `BoolExpr` ([`Parser::reduce_bool`]); anything else is an
    /// `A_Expr` (`makeSimpleA_Expr(AEXPR_OP, name, lexpr, rexpr, @op)`),
    /// one node higher than its tallest operand, which past `max_depth` is
    /// RecursionLimit at the operator.
    fn reduce(&mut self, ops: &mut Operators<'a>) -> Result<()> {
        if let Some(Pending {
            name: OpName::Pattern(pattern),
            offset,
            ..
        }) = ops.pending.last()
        {
            let (pattern, offset) = (*pattern, *offset);
            ops.pending.pop();
            return self.reduce_pattern(ops, pattern, offset);
        }
        if let Some(Pending {
            name: OpName::Between(between),
            offset,
            ..
        }) = ops.pending.last()
        {
            let (between, offset) = (*between, *offset);
            if between.lower {
                return Err(internal(offset, "a BETWEEN reduced before its AND"));
            }
            ops.pending.pop();
            return self.reduce_between(ops, between, offset);
        }
        let (Some(op), Some((mut right, right_height))) = (ops.pending.pop(), ops.operands.pop())
        else {
            return Err(internal(self.sql.len(), "an operator lost its operand"));
        };
        let location = offset_i32(op.offset)?;
        let (left, left_height) = if op.prefix {
            if op.opened_level() {
                self.leave();
            }
            if matches!(op.name, OpName::Token("-")) {
                if op.signs > 1
                    && matches!(
                        right.node.as_ref(),
                        Some(node::Node::AConst(c))
                            if matches!(
                                c.val.as_ref(),
                                Some(a_const::Val::Ival(_) | a_const::Val::Fval(_))
                            )
                    )
                {
                    let mut count = 1usize;
                    let mut outer_offset = op.offset;
                    while count < op.signs {
                        let Some(prev) = ops.pending.pop() else {
                            return Err(internal(op.offset, "minus run lost its prefix"));
                        };
                        if prev.opened_level() {
                            self.leave();
                        }
                        outer_offset = prev.offset;
                        count += 1;
                    }
                    let outer_loc = offset_i32(outer_offset)?;
                    negate_run(&mut right, outer_loc, count);
                    ops.operands.push((right, right_height));
                    return Ok(());
                }
                if negate(&mut right, location) {
                    ops.operands.push((right, right_height));
                    return Ok(());
                }
            }
            (None, 0)
        } else {
            match ops.operands.pop() {
                Some((left, height)) => (Some(left), height),
                None => return Err(internal(op.offset, "an operator lost its operand")),
            }
        };
        let string = |sval: String| Node {
            node: Some(node::Node::String(PgString { sval })),
        };
        let (kind, name) = match op.name {
            OpName::Token(name) => (AExprKind::AexprOp, vec![string(name.to_owned())]),
            OpName::Qualified(name) => (AExprKind::AexprOp, name.into_iter().map(string).collect()),
            OpName::Distinct(kind) => (kind, vec![string("=".to_owned())]),
            OpName::Pattern(_) | OpName::Between(_) | OpName::Open(_) => {
                return Err(internal(
                    op.offset,
                    "a pattern operator, BETWEEN or list reduced as a plain one",
                ))
            }
            OpName::AtTimeZone => {
                let left = (left, left_height);
                return self.reduce_at_time_zone(ops, left, (right, right_height), op.offset);
            }
            OpName::And => {
                let left = (left, left_height);
                return self.reduce_bool(
                    ops,
                    BoolExprType::AndExpr,
                    left,
                    right,
                    right_height,
                    op.offset,
                );
            }
            OpName::Or => {
                let left = (left, left_height);
                return self.reduce_bool(
                    ops,
                    BoolExprType::OrExpr,
                    left,
                    right,
                    right_height,
                    op.offset,
                );
            }
            OpName::Not => {
                let left = (None, 0);
                return self.reduce_bool(
                    ops,
                    BoolExprType::NotExpr,
                    left,
                    right,
                    right_height,
                    op.offset,
                );
            }
        };
        let height = self.bounded_height(left_height.max(right_height) + 1, op.offset)?;
        let expr = AExpr {
            kind: kind.into(),
            name,
            lexpr: left,
            rexpr: Some(right),
            location,
        };
        ops.operands.push((
            Box::new(Node {
                node: Some(node::Node::AExpr(Box::new(expr))),
            }),
            height,
        ));
        Ok(())
    }

    /// `a_expr AT TIME ZONE a_expr` at byte `offset` (M2d-9) over `left`
    /// and the zone `right`, each with its height: `makeFuncCall(
    /// SystemFuncName("timezone"), list_make2($5, $1), COERCE_SQL_SYNTAX,
    /// @2)`, one node higher than its taller operand. Past `max_depth` is
    /// RecursionLimit at the `AT`. Its own frame, so [`Parser::reduce`],
    /// which is on the stack under every reduction, stays as small as it
    /// was.
    #[inline(never)]
    fn reduce_at_time_zone(
        &mut self,
        ops: &mut Operators<'a>,
        left: (Option<Box<Node>>, usize),
        right: (Box<Node>, usize),
        offset: usize,
    ) -> Result<()> {
        let ((Some(left), left_height), (right, right_height)) = (left, right) else {
            return Err(internal(offset, "AT TIME ZONE lost its operand"));
        };
        let height = self.bounded_height(left_height.max(right_height) + 1, offset)?;
        let call = timezone_call(vec![*right, *left], offset_i32(offset)?);
        ops.operands
            .push((Box::new(Node { node: Some(call) }), height));
        Ok(())
    }

    /// The pattern operator `pattern` at byte `offset`, taken off the stack,
    /// over its operands: the left one, the pattern and, if `escaped`, the
    /// escape on top. As gram.y builds it: the pattern, with the escape, in
    /// `makeFuncCall(SystemFuncName(f), args, COERCE_EXPLICIT_CALL, @2)`
    /// where [`Pattern::escape_function`] names `f` (`SIMILAR TO` with one
    /// argument when there is no `ESCAPE`), then
    /// `makeSimpleA_Expr(kind, name, lexpr, rexpr, @2)`.
    ///
    /// **Height.** The `FuncCall` is one node higher than its tallest
    /// argument, and the `A_Expr` one higher than its tallest operand. Past
    /// `max_depth` is RecursionLimit at the operator.
    fn reduce_pattern(
        &mut self,
        ops: &mut Operators<'a>,
        pattern: Pattern,
        offset: usize,
    ) -> Result<()> {
        let escape = if pattern.escaped {
            Some(ops.operands.pop())
        } else {
            None
        };
        let (Some((mut right, mut right_height)), Some((left, left_height))) =
            (ops.operands.pop(), ops.operands.pop())
        else {
            return Err(internal(offset, "a pattern operator lost its operand"));
        };
        let location = offset_i32(offset)?;
        if let Some(function) = pattern.escape_function() {
            let mut args = vec![*right];
            match escape {
                Some(Some((escape, height))) => {
                    right_height = right_height.max(height);
                    args.push(*escape);
                }
                Some(None) => return Err(internal(offset, "ESCAPE lost its operand")),
                None => {}
            }
            let string = |sval: &str| Node {
                node: Some(node::Node::String(PgString {
                    sval: sval.to_owned(),
                })),
            };
            right_height = self.bounded_height(right_height + 1, offset)?;
            right = Box::new(Node {
                node: Some(node::Node::FuncCall(Box::new(FuncCall {
                    funcname: vec![string("pg_catalog"), string(function)],
                    args,
                    funcformat: CoercionForm::CoerceExplicitCall.into(),
                    location,
                    ..FuncCall::default()
                }))),
            });
        }
        let height = self.bounded_height(left_height.max(right_height) + 1, offset)?;
        let (kind, name) = pattern.expr();
        let expr = AExpr {
            kind: kind.into(),
            name: vec![Node {
                node: Some(node::Node::String(PgString {
                    sval: name.to_owned(),
                })),
            }],
            lexpr: Some(left),
            rexpr: Some(right),
            location,
        };
        ops.operands.push((
            Box::new(Node {
                node: Some(node::Node::AExpr(Box::new(expr))),
            }),
            height,
        ));
        Ok(())
    }

    /// The BETWEEN `between` at byte `offset`, taken off the stack after its
    /// AND, over its operands: the left one, the lower bound and the upper
    /// bound on top. As gram.y builds it: `makeSimpleA_Expr(kind, name, $1,
    /// (Node *) list_make2(lower, upper), @2)`.
    ///
    /// **Height.** The `List` is one node higher than its taller bound, and
    /// the `A_Expr` one higher than it or the left operand. Past
    /// `max_depth` is RecursionLimit at the operator.
    fn reduce_between(
        &mut self,
        ops: &mut Operators<'a>,
        between: Between,
        offset: usize,
    ) -> Result<()> {
        let (Some((upper, upper_height)), Some((lower, lower_height)), Some((left, left_height))) =
            (ops.operands.pop(), ops.operands.pop(), ops.operands.pop())
        else {
            return Err(internal(offset, "a BETWEEN lost its operand"));
        };
        let list_height = self.bounded_height(lower_height.max(upper_height) + 1, offset)?;
        let height = self.bounded_height(left_height.max(list_height) + 1, offset)?;
        let (kind, name) = between.expr();
        let expr = AExpr {
            kind: kind.into(),
            name: vec![Node {
                node: Some(node::Node::String(PgString {
                    sval: name.to_owned(),
                })),
            }],
            lexpr: Some(left),
            rexpr: Some(Box::new(Node {
                node: Some(node::Node::List(List {
                    items: vec![*lower, *upper],
                })),
            })),
            location: offset_i32(offset)?,
        };
        ops.operands.push((
            Box::new(Node {
                node: Some(node::Node::AExpr(Box::new(expr))),
            }),
            height,
        ));
        Ok(())
    }

    /// `AND`, `OR` or `NOT` (`boolop`) at byte `offset` over `left` (none
    /// for NOT) and `right`, as gram.y's `makeAndExpr`, `makeOrExpr` and
    /// `makeNotExpr` build it: a `left` that is a `BoolExpr` of the same
    /// kind takes `right` as its last argument and keeps its location
    /// (the oracle: `(a AND b) AND c` is one AND over `[a, b, c]` at the
    /// first AND; `a AND (b AND c)` stays nested, since only the left
    /// operand is looked at). Else a new `BoolExpr` at `offset`.
    ///
    /// **Height.** A `BoolExpr` is one node higher than its tallest
    /// argument; an appended argument raises it only if it is taller than
    /// the others, so a chain of any length is one high and is built in
    /// place, without recursion or copying (the `Vec` push is amortized
    /// O(1)). Past `max_depth` is RecursionLimit at the operator.
    fn reduce_bool(
        &mut self,
        ops: &mut Operators<'a>,
        boolop: BoolExprType,
        left: (Option<Box<Node>>, usize),
        right: Box<Node>,
        right_height: usize,
        offset: usize,
    ) -> Result<()> {
        let (left, left_height) = left;
        let args = match left {
            Some(mut left) => {
                if let Some(node::Node::BoolExpr(expr)) = left.node.as_mut() {
                    if expr.boolop == i32::from(boolop) {
                        let height =
                            self.bounded_height(left_height.max(right_height + 1), offset)?;
                        expr.args.push(*right);
                        ops.operands.push((left, height));
                        return Ok(());
                    }
                }
                vec![*left, *right]
            }
            None => vec![*right],
        };
        let height = self.bounded_height(left_height.max(right_height) + 1, offset)?;
        let expr = BoolExpr {
            xpr: None,
            boolop: boolop.into(),
            args,
            location: offset_i32(offset)?,
        };
        ops.operands.push((
            Box::new(Node {
                node: Some(node::Node::BoolExpr(Box::new(expr))),
            }),
            height,
        ));
        Ok(())
    }

    /// `height`, or RecursionLimit at the operator at byte `offset` if it is
    /// past `max_depth`.
    fn bounded_height(&self, height: usize, offset: usize) -> Result<usize> {
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset,
            });
        }
        Ok(height)
    }

    /// The one operand left once the expression ended, and its height in
    /// [`Parser::height`]; or the error.
    #[inline(never)]
    fn finish_operators(&mut self, ops: &mut Operators<'a>) -> Result<Box<Node>> {
        if let Some(e) = ops.error.take() {
            return Err(e);
        }
        match ops.operands.pop() {
            Some((expr, height)) if ops.operands.is_empty() && ops.pending.is_empty() => {
                self.height = height;
                Ok(expr)
            }
            _ => Err(internal(self.sql.len(), "operators left unreduced")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse, parse_with_options, ParserOptions};
    use super::SIGNS_PER_LEVEL;
    use crate::error::Error;
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, BoolExpr, BoolExprType, BoolTestType, Boolean,
        BooleanTest, CoercionForm, CollateClause, ColumnRef, Float, FuncCall, Integer,
        JsonEncoding, JsonFormat, JsonFormatType, JsonIsPredicate, JsonValueType, List, Node,
        NullTest, NullTestType, ParamRef, String as PgString, TypeCast, TypeName, XmlExpr,
        XmlExprOp, XmlOptionType,
    };

    /// Each gram.y symbol is in one row, and each built operator has a
    /// level: `+ -` below `* / %` below `^` below UMINUS, all left
    /// associative but UMINUS.
    #[test]
    fn the_precedence_table_holds_every_symbol_once() {
        let mut seen = std::collections::HashSet::new();
        for level in &super::PRECEDENCE {
            for symbol in level.symbols {
                assert!(seen.insert(*symbol), "{symbol} twice");
            }
        }
        let rank = |symbol| super::precedence(symbol).expect(symbol);
        for (a, b) in [("'+'", "'-'"), ("'*'", "'/'"), ("'*'", "'%'")] {
            assert_eq!(rank(a), rank(b), "{a} {b}");
        }
        for (low, high) in [("'+'", "'*'"), ("'*'", "'^'"), ("'^'", "UMINUS")] {
            assert!(rank(low).0 < rank(high).0, "{low} {high}");
        }
        for symbol in ["'+'", "'*'", "'^'"] {
            assert_eq!(rank(symbol).1, super::Associativity::Left, "{symbol}");
        }
        assert_eq!(rank("UMINUS").1, super::Associativity::Right);
        // M2d-2: the comparisons are one %nonassoc level, below `Op`, which
        // is left associative and below `+`.
        let comparisons = [
            "'<'",
            "'>'",
            "'='",
            "LESS_EQUALS",
            "GREATER_EQUALS",
            "NOT_EQUALS",
        ];
        for symbol in comparisons {
            assert_eq!(rank(symbol), rank("'<'"), "{symbol}");
        }
        assert_eq!(rank("'<'").1, super::Associativity::NonAssoc);
        assert_eq!(rank("Op").1, super::Associativity::Left);
        for (low, high) in [("'<'", "Op"), ("Op", "'+'"), ("LIKE", "Op")] {
            assert!(rank(low).0 < rank(high).0, "{low} {high}");
        }
        // M2d-5: IS, ISNULL and NOTNULL are one %nonassoc level, above NOT
        // and below the comparisons.
        for symbol in ["IS", "ISNULL", "NOTNULL"] {
            assert_eq!(rank(symbol), rank("IS"), "{symbol}");
        }
        assert_eq!(rank("IS").1, super::Associativity::NonAssoc);
        for (low, high) in [("NOT", "IS"), ("IS", "'<'")] {
            assert!(rank(low).0 < rank(high).0, "{low} {high}");
        }
    }

    /// Each operator token is one gram.y symbol: scan.l's own characters,
    /// the two-character comparisons, `!=` as `NOT_EQUALS` named `<>`, and
    /// every other run as `Op`, named by its text. Only `+`, `-` and `Op`
    /// are prefix operators.
    #[test]
    fn operator_tokens_map_to_gram_y_symbols() {
        let token = |sql: &str| {
            let tokens = super::super::base_tokens(sql).expect("lex").tokens;
            assert_eq!(tokens.len(), 1, "{sql}");
            tokens.into_iter().next().expect("one token")
        };
        for (text, name, symbol, prefix) in [
            ("+", "+", "'+'", Some("UMINUS")),
            ("-", "-", "'-'", Some("UMINUS")),
            ("*", "*", "'*'", None),
            ("<", "<", "'<'", None),
            (">", ">", "'>'", None),
            ("=", "=", "'='", None),
            ("<=", "<=", "LESS_EQUALS", None),
            (">=", ">=", "GREATER_EQUALS", None),
            ("<>", "<>", "NOT_EQUALS", None),
            ("!=", "<>", "NOT_EQUALS", None),
            ("||", "||", "Op", Some("Op")),
            ("~", "~", "Op", Some("Op")),
            ("->>", "->>", "Op", Some("Op")),
            ("!=-", "!=-", "Op", Some("Op")),
            ("<=>", "<=>", "Op", Some("Op")),
        ] {
            let t = token(text);
            assert_eq!(
                super::binary_operator(text, &t),
                Some((name, symbol)),
                "{text}"
            );
            assert_eq!(
                super::prefix_operator(text, &t),
                prefix.map(|p| (name, p)),
                "{text}"
            );
        }
    }

    /// The value of the first target of `sql`'s first statement.
    fn value(sql: &str) -> Result<Node, Error> {
        let result = parse(sql)?;
        let stmt = result
            .protobuf
            .stmts
            .into_iter()
            .next()
            .expect("a statement");
        let Some(node::Node::SelectStmt(select)) = stmt.stmt.and_then(|s| s.node) else {
            panic!("{sql:?}: not a SELECT");
        };
        let Some(node::Node::ResTarget(target)) =
            select.target_list.into_iter().next().and_then(|t| t.node)
        else {
            panic!("{sql:?}: no target");
        };
        Ok(*target.val.expect("a value"))
    }

    fn wrap(node: node::Node) -> Node {
        Node { node: Some(node) }
    }

    fn aconst(val: Option<a_const::Val>, location: i32) -> Node {
        wrap(node::Node::AConst(AConst {
            isnull: val.is_none(),
            location,
            val,
        }))
    }

    fn int(ival: i32, location: i32) -> Node {
        aconst(Some(a_const::Val::Ival(Integer { ival })), location)
    }

    fn float(fval: &str, location: i32) -> Node {
        aconst(
            Some(a_const::Val::Fval(Float {
                fval: fval.to_owned(),
            })),
            location,
        )
    }

    fn sval(sval: &str, location: i32) -> Node {
        aconst(
            Some(a_const::Val::Sval(PgString {
                sval: sval.to_owned(),
            })),
            location,
        )
    }

    fn col(name: &str, location: i32) -> Node {
        wrap(node::Node::ColumnRef(ColumnRef {
            fields: vec![wrap(node::Node::String(PgString {
                sval: name.to_owned(),
            }))],
            location,
        }))
    }

    /// `makeSimpleA_Expr(AEXPR_OP, name, lexpr, rexpr, location)`.
    fn op(name: &str, lexpr: Option<Node>, rexpr: Node, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: AExprKind::AexprOp.into(),
            name: vec![wrap(node::Node::String(PgString {
                sval: name.to_owned(),
            }))],
            lexpr: lexpr.map(Box::new),
            rexpr: Some(Box::new(rexpr)),
            location,
        })))
    }

    fn bin(name: &str, lexpr: Node, rexpr: Node, location: i32) -> Node {
        op(name, Some(lexpr), rexpr, location)
    }

    fn int4_cast(arg: Node, type_at: i32, location: i32) -> Node {
        wrap(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(Box::new(arg)),
            type_name: Some(TypeName {
                names: ["pg_catalog", "int4"]
                    .iter()
                    .map(|s| {
                        wrap(node::Node::String(PgString {
                            sval: (*s).to_owned(),
                        }))
                    })
                    .collect(),
                typemod: -1,
                location: type_at,
                ..TypeName::default()
            }),
            location,
        })))
    }

    /// Each tree is the one `cargo run -p pg-parser-oracle -- dump-ast`
    /// prints (pg_query 6.1.1). The oracle crate compares many more in
    /// tests/operator_pairs.rs.
    #[test]
    fn operator_trees_match_the_oracle_dump() {
        for (sql, want) in [
            // doNegate: a numeric constant takes the minus, at the minus.
            ("SELECT -1", int(-1, 7)),
            ("SELECT - 1", int(-1, 7)),
            ("SELECT -(1)", int(-1, 7)),
            ("SELECT -(-(1))", int(1, 7)),
            ("SELECT - -1", int(1, 7)),
            // 2147483648 is no int4, so an fval; the minus is prepended.
            ("SELECT - 2147483648", float("-2147483648", 7)),
            ("SELECT -2147483648", float("-2147483648", 7)),
            ("SELECT - - 2147483648", float("2147483648", 7)),
            ("SELECT -0x80000000", float("-0x80000000", 7)),
            ("SELECT -1.5", float("-1.5", 7)),
            ("SELECT - -1.5", float("1.5", 7)),
            // Any other constant moves to the minus, under an A_Expr.
            ("SELECT -'1'", op("-", None, sval("1", 7), 7)),
            ("SELECT -NULL", op("-", None, aconst(None, 7), 7)),
            ("SELECT -a", op("-", None, col("a", 8), 7)),
            (
                "SELECT -$1",
                op(
                    "-",
                    None,
                    wrap(node::Node::ParamRef(ParamRef {
                        number: 1,
                        location: 8,
                    })),
                    7,
                ),
            ),
            // A cast binds tighter than a prefix minus, so no fold.
            (
                "SELECT -a::int",
                op("-", None, int4_cast(col("a", 8), 11, 9), 7),
            ),
            (
                "SELECT -1::int",
                op("-", None, int4_cast(int(1, 8), 11, 9), 7),
            ),
            (
                "SELECT -(1)::int",
                op("-", None, int4_cast(int(1, 9), 13, 11), 7),
            ),
            // A prefix plus is never folded.
            ("SELECT +1", op("+", None, int(1, 8), 7)),
            // The binary operators, at their token.
            ("SELECT 1 - -1", bin("-", int(1, 7), int(-1, 11), 9)),
            ("SELECT 1 + 2", bin("+", int(1, 7), int(2, 11), 9)),
            // `^` is left associative.
            (
                "SELECT 2 ^ 3 ^ 4",
                bin("^", bin("^", int(2, 7), int(3, 11), 9), int(4, 15), 13),
            ),
            // UMINUS binds tighter than `^`.
            ("SELECT -2 ^ 2", bin("^", int(-2, 7), int(2, 12), 10)),
            // `*` binds tighter than `+`, in either order.
            (
                "SELECT 1 + 2 * 3",
                bin("+", int(1, 7), bin("*", int(2, 11), int(3, 15), 13), 9),
            ),
            (
                "SELECT 2 * 3 + 4",
                bin("+", bin("*", int(2, 7), int(3, 11), 9), int(4, 15), 13),
            ),
            (
                "SELECT 1 - 2 / 3 % 4 ^ 5",
                bin(
                    "-",
                    int(1, 7),
                    bin(
                        "%",
                        bin("/", int(2, 11), int(3, 15), 13),
                        bin("^", int(4, 19), int(5, 23), 21),
                        17,
                    ),
                    9,
                ),
            ),
            // Left associative at one level.
            (
                "SELECT a - b + c",
                bin(
                    "+",
                    bin("-", col("a", 7), col("b", 11), 9),
                    col("c", 15),
                    13,
                ),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// M2d-2: the comparisons and `Op`, binary and prefix. Each tree is the
    /// one the oracle dumps (pg_query 6.1.1).
    #[test]
    fn comparison_and_op_trees_match_the_oracle_dump() {
        for (sql, want) in [
            ("SELECT a < b", bin("<", col("a", 7), col("b", 11), 9)),
            ("SELECT a > b", bin(">", col("a", 7), col("b", 11), 9)),
            ("SELECT a = b", bin("=", col("a", 7), col("b", 11), 9)),
            ("SELECT a <= b", bin("<=", col("a", 7), col("b", 12), 9)),
            ("SELECT a >= b", bin(">=", col("a", 7), col("b", 12), 9)),
            ("SELECT a <> b", bin("<>", col("a", 7), col("b", 12), 9)),
            // NOT_EQUALS: `!=` is named `<>`.
            ("SELECT a != b", bin("<>", col("a", 7), col("b", 12), 9)),
            ("SELECT a<>b", bin("<>", col("a", 7), col("b", 10), 8)),
            // Op: the name is the token's text.
            ("SELECT a || b", bin("||", col("a", 7), col("b", 12), 9)),
            (
                "SELECT a ->> 'k'",
                bin("->>", col("a", 7), sval("k", 13), 9),
            ),
            ("SELECT a->>'k'", bin("->>", col("a", 7), sval("k", 11), 8)),
            ("SELECT a @> b", bin("@>", col("a", 7), col("b", 12), 9)),
            // scan.l keeps a trailing `-` in a run that has a non-SQL
            // operator character (`!`, `@`), and trims it otherwise.
            ("SELECT a!=-1", bin("!=-", col("a", 7), int(1, 11), 8)),
            ("SELECT a@-1", bin("@-", col("a", 7), int(1, 10), 8)),
            ("SELECT a>=-1", bin(">=", col("a", 7), int(-1, 10), 8)),
            ("SELECT a=-1", bin("=", col("a", 7), int(-1, 9), 8)),
            ("SELECT a<-1", bin("<", col("a", 7), int(-1, 9), 8)),
            // A prefix Op: `qual_Op a_expr`, never folded.
            ("SELECT ~ a", op("~", None, col("a", 9), 7)),
            ("SELECT @ - 1", op("@", None, int(-1, 9), 7)),
            ("SELECT ~ 1", op("~", None, int(1, 9), 7)),
            // `+` binds tighter than Op, Op tighter than `=`.
            (
                "SELECT a || b + c",
                bin(
                    "||",
                    col("a", 7),
                    bin("+", col("b", 12), col("c", 16), 14),
                    9,
                ),
            ),
            (
                "SELECT a = b || c",
                bin(
                    "=",
                    col("a", 7),
                    bin("||", col("b", 11), col("c", 16), 13),
                    9,
                ),
            ),
            (
                "SELECT a || b = c",
                bin(
                    "=",
                    bin("||", col("a", 7), col("b", 12), 9),
                    col("c", 16),
                    14,
                ),
            ),
            // Op is left associative.
            (
                "SELECT a || b ->> c",
                bin(
                    "->>",
                    bin("||", col("a", 7), col("b", 12), 9),
                    col("c", 18),
                    14,
                ),
            ),
            // A prefix Op is `%prec Op`: it reduces before another Op (left
            // associative), not before `+`; UMINUS reduces before both.
            (
                "SELECT ~ a || b",
                bin("||", op("~", None, col("a", 9), 7), col("b", 14), 11),
            ),
            (
                "SELECT ~ a + b",
                op("~", None, bin("+", col("a", 9), col("b", 13), 11), 7),
            ),
            (
                "SELECT - a || b",
                bin("||", op("-", None, col("a", 9), 7), col("b", 14), 11),
            ),
            (
                "SELECT a || ~ b || c",
                bin(
                    "||",
                    bin("||", col("a", 7), op("~", None, col("b", 14), 12), 9),
                    col("c", 19),
                    16,
                ),
            ),
            (
                "SELECT a < ~ b",
                bin("<", col("a", 7), op("~", None, col("b", 13), 11), 9),
            ),
            // Mixed prefix operators: the innermost minus folds.
            (
                "SELECT ~ - ~ - 1",
                op(
                    "~",
                    None,
                    op("-", None, op("~", None, int(-1, 13), 11), 9),
                    7,
                ),
            ),
            (
                "SELECT a ~ ~ b",
                bin("~", col("a", 7), op("~", None, col("b", 13), 11), 9),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// `OPERATOR '(' any_operator ')'`: an `A_Expr` named by `names`.
    fn qop(names: &[&str], lexpr: Option<Node>, rexpr: Node, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: AExprKind::AexprOp.into(),
            name: names
                .iter()
                .map(|s| {
                    wrap(node::Node::String(PgString {
                        sval: (*s).to_owned(),
                    }))
                })
                .collect(),
            lexpr: lexpr.map(Box::new),
            rexpr: Some(Box::new(rexpr)),
            location,
        })))
    }

    /// M2d-3: `qual_Op`'s `OPERATOR '(' any_operator ')'`, binary and
    /// prefix, at the `OPERATOR` keyword. Each tree is the one the oracle
    /// dumps (pg_query 6.1.1).
    #[test]
    fn qualified_operator_trees_match_the_oracle_dump() {
        let (a, b, c) = (|at| col("a", at), |at| col("b", at), |at| col("c", at));
        for (sql, want) in [
            (
                "SELECT a OPERATOR(pg_catalog.+) b",
                qop(&["pg_catalog", "+"], Some(a(7)), b(32), 9),
            ),
            ("SELECT a OPERATOR(+) b", qop(&["+"], Some(a(7)), b(21), 9)),
            ("SELECT a OPERATOR (+) b", qop(&["+"], Some(a(7)), b(22), 9)),
            (
                "SELECT a OPERATOR( + ) b",
                qop(&["+"], Some(a(7)), b(23), 9),
            ),
            (
                "SELECT a OPERATOR( /*c*/ pg_catalog . -- x\n + ) b",
                qop(&["pg_catalog", "+"], Some(a(7)), b(48), 9),
            ),
            (
                "SELECT a OPERATOR(s.~) b",
                qop(&["s", "~"], Some(a(7)), b(23), 9),
            ),
            (
                "SELECT a OPERATOR(a.b.+) b",
                qop(&["a", "b", "+"], Some(a(7)), b(25), 9),
            ),
            (
                "SELECT a OPERATOR(a.b.c.d.e.+) b",
                qop(&["a", "b", "c", "d", "e", "+"], Some(a(7)), b(31), 9),
            ),
            // `!=` is NOT_EQUALS, named `<>`, qualified or not.
            (
                "SELECT a OPERATOR(pg_catalog.!=) b",
                qop(&["pg_catalog", "<>"], Some(a(7)), b(33), 9),
            ),
            ("SELECT a OPERATOR(=) b", qop(&["="], Some(a(7)), b(21), 9)),
            (
                "SELECT a OPERATOR(<=) b",
                qop(&["<="], Some(a(7)), b(22), 9),
            ),
            // The schema is a ColId: IDENT (downcased, or quoted as
            // written, or U& decoded), an unreserved or col_name keyword.
            (
                "SELECT a OPERATOR(abort.+) b",
                qop(&["abort", "+"], Some(a(7)), b(27), 9),
            ),
            (
                "SELECT a OPERATOR(coalesce.+) b",
                qop(&["coalesce", "+"], Some(a(7)), b(30), 9),
            ),
            (
                "SELECT a OPERATOR(operator.+) b",
                qop(&["operator", "+"], Some(a(7)), b(30), 9),
            ),
            (
                "SELECT a OPERATOR(nulls.+) b",
                qop(&["nulls", "+"], Some(a(7)), b(27), 9),
            ),
            (
                "SELECT a OPERATOR(\"Foo\".+) b",
                qop(&["Foo", "+"], Some(a(7)), b(27), 9),
            ),
            (
                "SELECT a OPERATOR(FOO.+) b",
                qop(&["foo", "+"], Some(a(7)), b(25), 9),
            ),
            (
                "SELECT a OPERATOR(U&\"d\\0061t\".+) b",
                qop(&["dat", "+"], Some(a(7)), b(33), 9),
            ),
            // Prefix: `qual_Op a_expr %prec Op`, never folded.
            ("SELECT OPERATOR(-) 1", qop(&["-"], None, int(1, 19), 7)),
            ("SELECT OPERATOR(!=) 1", qop(&["<>"], None, int(1, 20), 7)),
            (
                "SELECT OPERATOR(pg_catalog.-) 1",
                qop(&["pg_catalog", "-"], None, int(1, 30), 7),
            ),
            ("SELECT OPERATOR(-) - 1", qop(&["-"], None, int(-1, 19), 7)),
            (
                "SELECT - OPERATOR(-) 1",
                op("-", None, qop(&["-"], None, int(1, 21), 9), 7),
            ),
            (
                "SELECT OPERATOR(-) OPERATOR(~) a",
                qop(&["-"], None, qop(&["~"], None, a(31), 19), 7),
            ),
            (
                "SELECT 1 + OPERATOR(-) 1",
                bin("+", int(1, 7), qop(&["-"], None, int(1, 23), 11), 9),
            ),
            ("SELECT (OPERATOR(-) 1)", qop(&["-"], None, int(1, 20), 8)),
            (
                "SELECT operator(t.*) $1",
                qop(
                    &["t", "*"],
                    None,
                    wrap(node::Node::ParamRef(ParamRef {
                        number: 1,
                        location: 21,
                    })),
                    7,
                ),
            ),
            (
                "SELECT operator(+) 'x'",
                qop(&["+"], None, sval("x", 19), 7),
            ),
            (
                "SELECT a operator(+) 'x'",
                qop(&["+"], Some(a(7)), sval("x", 21), 9),
            ),
            // The level of Op: below `+` and `*`, above `<`, left
            // associative, also for a comparison's name.
            (
                "SELECT a OPERATOR(+) b * c",
                qop(&["+"], Some(a(7)), bin("*", b(21), c(25), 23), 9),
            ),
            (
                "SELECT a OPERATOR(*) b + c",
                qop(&["*"], Some(a(7)), bin("+", b(21), c(25), 23), 9),
            ),
            (
                "SELECT a + b OPERATOR(*) c",
                qop(&["*"], Some(bin("+", a(7), b(11), 9)), c(25), 13),
            ),
            (
                "SELECT a OPERATOR(=) b OPERATOR(=) c",
                qop(&["="], Some(qop(&["="], Some(a(7)), b(21), 9)), c(35), 23),
            ),
            (
                "SELECT a OPERATOR(<) b < c",
                bin("<", qop(&["<"], Some(a(7)), b(21), 9), c(25), 23),
            ),
            (
                "SELECT a < b OPERATOR(<) c",
                bin("<", a(7), qop(&["<"], Some(b(11)), c(25), 13), 9),
            ),
            (
                "SELECT a OPERATOR(||) b || c",
                bin("||", qop(&["||"], Some(a(7)), b(22), 9), c(27), 24),
            ),
            (
                "SELECT a || b OPERATOR(||) c",
                qop(&["||"], Some(bin("||", a(7), b(12), 9)), c(27), 14),
            ),
            (
                "SELECT a OPERATOR(+) - b",
                qop(&["+"], Some(a(7)), op("-", None, b(23), 21), 9),
            ),
            (
                "SELECT OPERATOR(-) a + b",
                qop(&["-"], None, bin("+", a(19), b(23), 21), 7),
            ),
            (
                "SELECT OPERATOR(-) a || b",
                bin("||", qop(&["-"], None, a(19), 7), b(24), 21),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
        assert_eq!(label("SELECT a OPERATOR(+) b c"), Ok("c".to_owned()));
        assert_eq!(label("SELECT a operator"), Ok("operator".to_owned()));
    }

    /// The oracle rejects each one at the byte named; with a prefix
    /// `OPERATOR '('` too, so no `operator(...)` is a typed literal or a
    /// call (the M2c review fix: `SELECT operator(a) 'x'`).
    #[test]
    fn invalid_qualified_operators_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT a OPERATOR(left.+) b", 18),
            ("SELECT a OPERATOR(select.+) b", 18),
            ("SELECT a OPERATOR() b", 18),
            ("SELECT a OPERATOR(a) b", 19),
            ("SELECT a OPERATOR(a.) b", 20),
            ("SELECT a OPERATOR(a b) b", 20),
            ("SELECT a OPERATOR(a.b) b", 21),
            ("SELECT a OPERATOR(=>) b", 18),
            ("SELECT a OPERATOR(::) b", 18),
            ("SELECT a OPERATOR(:) b", 18),
            ("SELECT a OPERATOR(+ +) b", 20),
            ("SELECT a OPERATOR(a.1) b", 19),
            ("SELECT a OPERATOR(.+) b", 18),
            ("SELECT a OPERATOR(a..+) b", 19),
            ("SELECT a OPERATOR(a.+.+) b", 21),
            ("SELECT a OPERATOR(+", 19),
            ("SELECT a OPERATOR(+)", 20),
            ("SELECT (a OPERATOR(+))", 21),
            ("SELECT OPERATOR(+)", 18),
            ("SELECT OPERATOR() 1", 16),
            ("SELECT OPERATOR(a) 1", 17),
            ("SELECT OPERATOR(a.) 1", 18),
            ("SELECT OPERATOR(=) ANY (b)", 19),
            ("SELECT operator(a) 'x'", 17),
            ("SELECT OPERATOR(a) 'x'", 17),
            ("SELECT operator(1, 2) $1", 16),
            ("SELECT operator(54) 'x'", 16),
            ("SELECT operator(1) $1", 16),
            ("SELECT operator (1) 'x'", 17),
            ("SELECT operator(a)", 17),
            ("SELECT (operator(1) 'x')", 17),
            ("SELECT a[operator(1) 'x']", 18),
            ("SELECT CAST(operator(1) 'x' AS int)", 21),
            ("SELECT 1::t(operator(1) 'x')", 21),
            ("SELECT f(operator(1) 'x') 'y'", 18),
            ("SELECT 1, operator(1) $1", 19),
        ] {
            syntax_at(sql, offset);
        }
        for sql in [
            "SELECT a OPERATOR(=) ANY (SELECT 1 FROM t WINDOW w AS ())",
            "SELECT a OPERATOR(pg_catalog.<) all (SELECT b FROM t WINDOW w AS ())",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// `makeBoolExpr(boolop, args, location)`.
    fn boolean(boolop: BoolExprType, args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::BoolExpr(Box::new(BoolExpr {
            xpr: None,
            boolop: boolop.into(),
            args,
            location,
        })))
    }

    fn and(args: Vec<Node>, location: i32) -> Node {
        boolean(BoolExprType::AndExpr, args, location)
    }

    fn or(args: Vec<Node>, location: i32) -> Node {
        boolean(BoolExprType::OrExpr, args, location)
    }

    fn not(arg: Node, location: i32) -> Node {
        boolean(BoolExprType::NotExpr, vec![arg], location)
    }

    /// M2d-4: `AND` and `OR` (`makeAndExpr`, `makeOrExpr`: a left operand
    /// that is a BoolExpr of the same kind takes the right operand as one
    /// more argument, parenthesized or not; a right one never does), and
    /// prefix `NOT` and `NOT_LA` (`makeNotExpr`), each at its token. Each
    /// tree is the one the oracle dumps (pg_query 6.1.1).
    #[test]
    fn boolean_trees_match_the_oracle_dump() {
        let (a, b, c, d) = (
            |at| col("a", at),
            |at| col("b", at),
            |at| col("c", at),
            |at| col("d", at),
        );
        for (sql, want) in [
            ("SELECT a AND b", and(vec![a(7), b(13)], 9)),
            ("SELECT a OR b", or(vec![a(7), b(12)], 9)),
            ("SELECT NOT a", not(a(11), 7)),
            // One flat AND under one OR, at the first AND.
            (
                "SELECT a AND b AND c OR d",
                or(vec![and(vec![a(7), b(13), c(19)], 9), d(24)], 21),
            ),
            ("SELECT a OR b OR c", or(vec![a(7), b(12), c(17)], 9)),
            // Parentheses make no node, so a left AND still flattens, at its
            // own AND; a right one stays nested.
            ("SELECT (a AND b) AND c", and(vec![a(8), b(14), c(21)], 10)),
            (
                "SELECT ((a AND b)) AND c",
                and(vec![a(9), b(15), c(23)], 11),
            ),
            (
                "SELECT a AND (b AND c)",
                and(vec![a(7), and(vec![b(14), c(20)], 16)], 9),
            ),
            ("SELECT (a OR b) OR c", or(vec![a(8), b(13), c(19)], 10)),
            (
                "SELECT a OR (b OR c)",
                or(vec![a(7), or(vec![b(13), c(18)], 15)], 9),
            ),
            (
                "SELECT a OR b OR (c OR d) OR e",
                or(
                    vec![a(7), b(12), or(vec![c(18), d(23)], 20), col("e", 29)],
                    9,
                ),
            ),
            // AND binds tighter than OR; an AND under an OR never flattens
            // into it.
            (
                "SELECT a OR b AND c",
                or(vec![a(7), and(vec![b(12), c(18)], 14)], 9),
            ),
            (
                "SELECT a AND b OR c AND d",
                or(
                    vec![and(vec![a(7), b(13)], 9), and(vec![c(18), d(24)], 20)],
                    15,
                ),
            ),
            (
                "SELECT (a AND b) OR c",
                or(vec![and(vec![a(8), b(14)], 10), c(20)], 17),
            ),
            // NOT binds tighter than AND and OR, less tightly than `=`,
            // `+` and `::`.
            ("SELECT NOT a = b", not(bin("=", a(11), b(15), 13), 7)),
            ("SELECT a = NOT b", bin("=", a(7), not(b(15), 11), 9)),
            ("SELECT NOT NOT a", not(not(a(15), 11), 7)),
            ("SELECT NOT (NOT a)", not(not(a(16), 12), 7)),
            ("SELECT NOT a AND b", and(vec![not(a(11), 7), b(17)], 13)),
            ("SELECT a AND NOT b", and(vec![a(7), not(b(17), 13)], 9)),
            ("SELECT NOT a OR b", or(vec![not(a(11), 7), b(16)], 13)),
            (
                "SELECT NOT (a AND b) AND c",
                and(vec![not(and(vec![a(12), b(18)], 14), 7), c(25)], 21),
            ),
            ("SELECT - NOT a", op("-", None, not(a(13), 9), 7)),
            ("SELECT NOT - a", not(op("-", None, a(13), 11), 7)),
            ("SELECT a + NOT b", bin("+", a(7), not(b(15), 11), 9)),
            // A prefix NOT over a binary operator takes its whole right
            // side: `a + NOT (b + c)`, `a = NOT (b = c)`.
            (
                "SELECT a + NOT b + c",
                bin("+", a(7), not(bin("+", b(15), c(19), 17), 11), 9),
            ),
            (
                "SELECT a = NOT b = c",
                bin("=", a(7), not(bin("=", b(15), c(19), 17), 11), 9),
            ),
            (
                "SELECT a = NOT b AND c",
                and(vec![bin("=", a(7), not(b(15), 11), 9), c(21)], 17),
            ),
            (
                "SELECT a || b and c",
                and(vec![bin("||", a(7), b(12), 9), c(18)], 14),
            ),
            (
                "SELECT 1 + not true",
                bin(
                    "+",
                    int(1, 7),
                    not(
                        aconst(Some(a_const::Val::Boolval(Boolean { boolval: true })), 15),
                        11,
                    ),
                    9,
                ),
            ),
            // NOT_LA (NOT before BETWEEN, IN, LIKE, ILIKE, SIMILAR) is a
            // prefix NOT too: `NOT_LA a_expr %prec NOT`.
            ("SELECT NOT between", not(col("between", 11), 7)),
            (
                "SELECT a = NOT between",
                bin("=", a(7), not(col("between", 15), 11), 9),
            ),
            (
                "SELECT NOT between AND b",
                and(vec![not(col("between", 11), 7), b(23)], 19),
            ),
            (
                "SELECT NOT between = 1",
                not(bin("=", col("between", 11), int(1, 21), 19), 7),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
        // `NOT like 'x'` is NOT over the typed literal `like 'x'`.
        let Ok(Node {
            node: Some(node::Node::BoolExpr(expr)),
        }) = value("SELECT NOT like 'x'")
        else {
            panic!("SELECT NOT like 'x': no BoolExpr");
        };
        assert_eq!(
            (expr.boolop(), expr.location, expr.args.len()),
            (BoolExprType::NotExpr, 7, 1)
        );
        assert!(matches!(expr.args[0].node, Some(node::Node::TypeCast(_))));
    }

    /// `AND` and `OR` are `BARE_LABEL` keywords: when nothing pending binds
    /// less tightly and the target ends right after one, it is the label
    /// (the oracle: `SELECT 1 and`, `SELECT a AND b AND, c`,
    /// `SELECT NOT a AND`, `SELECT a = NOT b AND`, `SELECT a AND b OR`).
    /// `NOT` after an operand is no operator, so it is the label too.
    #[test]
    fn and_or_not_after_a_whole_target_are_its_label() {
        for (sql, name, want) in [
            ("SELECT 1 and", "and", int(1, 7)),
            ("SELECT 1 or", "or", int(1, 7)),
            ("SELECT 1 not", "not", int(1, 7)),
            ("SELECT 1 AND;", "and", int(1, 7)),
            (
                "SELECT a AND b AND, c",
                "and",
                and(vec![col("a", 7), col("b", 13)], 9),
            ),
            ("SELECT NOT a AND", "and", not(col("a", 11), 7)),
            (
                "SELECT a = NOT b AND",
                "and",
                bin("=", col("a", 7), not(col("b", 15), 11), 9),
            ),
            (
                "SELECT a AND b OR",
                "or",
                and(vec![col("a", 7), col("b", 13)], 9),
            ),
            (
                "SELECT a AND b not",
                "not",
                and(vec![col("a", 7), col("b", 13)], 9),
            ),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// The oracle rejects each one at the byte named.
    #[test]
    fn invalid_boolean_operator_uses_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT NOT", 10),
            ("SELECT NOT NOT", 14),
            ("SELECT AND a", 7),
            ("SELECT a OR OR b", 12),
            ("SELECT a AND AND b", 13),
            ("SELECT a not b", 13),
            ("SELECT (NOT)", 11),
            ("SELECT NOT ,", 11),
            ("SELECT not.a", 10),
            ("SELECT NOT::int", 10),
            ("SELECT a[NOT]", 12),
            ("SELECT NOT in", 11),
            ("SELECT NOT like", 15),
            ("SELECT NOT similar", 18),
            ("SELECT NOT a < b < c", 17),
            // Nothing completes an operator that binds tighter than the
            // pending OR, so no label: `a OR (b AND <end>)`.
            ("SELECT a OR b AND", 17),
            ("SELECT a AND NOT", 16),
            ("SELECT (a AND)", 13),
            ("SELECT a AND)", 12),
            ("SELECT a AND ANY (b)", 13),
        ] {
            syntax_at(sql, offset);
        }
    }

    #[test]
    fn subqueries_and_window_clauses_follow_boolean_operators() {
        for sql in [
            "SELECT a not in (SELECT b FROM t WINDOW w AS ())",
            "SELECT a NOT IN ((SELECT b FROM t WINDOW w AS ()))",
            "SELECT NOT a NOT IN (SELECT b FROM t WINDOW w AS ())",
            "SELECT a AND b NOT IN (SELECT c FROM t WINDOW w AS ())",
            "SELECT a AND b IN (VALUES (c) UNION SELECT 1)",
            "SELECT NOT a IN (TABLE b UNION TABLE c)",
            "SELECT a and window w as ()",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// `makeNode(NullTest)`: `argisrow` false, at the `IS`, `ISNULL` or
    /// `NOTNULL` token.
    fn null_test(arg: Node, nulltesttype: NullTestType, location: i32) -> Node {
        wrap(node::Node::NullTest(Box::new(NullTest {
            xpr: None,
            arg: Some(Box::new(arg)),
            nulltesttype: nulltesttype.into(),
            argisrow: false,
            location,
        })))
    }

    fn bool_test(arg: Node, booltesttype: BoolTestType, location: i32) -> Node {
        wrap(node::Node::BooleanTest(Box::new(BooleanTest {
            xpr: None,
            arg: Some(Box::new(arg)),
            booltesttype: booltesttype.into(),
            location,
        })))
    }

    /// `makeXmlExpr(IS_DOCUMENT, NULL, NIL, list_make1(arg), @2)`. The C
    /// node's `xmloption` is 0, `XMLOPTION_DOCUMENT`.
    fn is_document(arg: Node, location: i32) -> Node {
        wrap(node::Node::XmlExpr(Box::new(XmlExpr {
            op: XmlExprOp::IsDocument.into(),
            args: vec![arg],
            xmloption: XmlOptionType::XmloptionDocument.into(),
            location,
            ..XmlExpr::default()
        })))
    }

    /// `makeFuncCall(SystemFuncName("is_normalized"), args,
    /// COERCE_SQL_SYNTAX, @2)`; the form is `makeStringConst` at its token.
    fn is_normalized(arg: Node, form: Option<(&str, i32)>, location: i32) -> Node {
        let mut args = vec![arg];
        if let Some((form, at)) = form {
            args.push(sval(form, at));
        }
        wrap(node::Node::FuncCall(Box::new(FuncCall {
            funcname: ["pg_catalog", "is_normalized"]
                .iter()
                .map(|s| {
                    wrap(node::Node::String(PgString {
                        sval: (*s).to_owned(),
                    }))
                })
                .collect(),
            args,
            funcformat: CoercionForm::CoerceSqlSyntax.into(),
            location,
            ..FuncCall::default()
        })))
    }

    /// `makeSimpleA_Expr(AEXPR_DISTINCT or AEXPR_NOT_DISTINCT, "=", ...)`.
    fn distinct(kind: AExprKind, lexpr: Node, rexpr: Node, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: kind.into(),
            name: vec![wrap(node::Node::String(PgString {
                sval: "=".to_owned(),
            }))],
            lexpr: Some(Box::new(lexpr)),
            rexpr: Some(Box::new(rexpr)),
            location,
        })))
    }

    /// M2d-5: the IS forms, `ISNULL` and `NOTNULL`, each node at its `IS`
    /// (or `ISNULL`, `NOTNULL`) token. Each tree is the one the oracle dumps
    /// (pg_query 6.1.1).
    #[test]
    fn is_form_trees_match_the_oracle_dump() {
        use AExprKind::{AexprDistinct, AexprNotDistinct};
        use BoolTestType::{IsFalse, IsNotFalse, IsNotTrue, IsNotUnknown, IsTrue, IsUnknown};
        use NullTestType::{IsNotNull, IsNull};
        let (a, b, c, d) = (
            |at| col("a", at),
            |at| col("b", at),
            |at| col("c", at),
            |at| col("d", at),
        );
        for (sql, want) in [
            ("SELECT a IS NULL", null_test(a(7), IsNull, 9)),
            ("SELECT a IS NOT NULL", null_test(a(7), IsNotNull, 9)),
            ("SELECT a ISNULL", null_test(a(7), IsNull, 9)),
            ("SELECT a NOTNULL", null_test(a(7), IsNotNull, 9)),
            ("SELECT 1 isnull", null_test(int(1, 7), IsNull, 9)),
            ("SELECT 1 notnull", null_test(int(1, 7), IsNotNull, 9)),
            ("SELECT a IS TRUE", bool_test(a(7), IsTrue, 9)),
            ("SELECT a IS NOT TRUE", bool_test(a(7), IsNotTrue, 9)),
            ("SELECT a IS FALSE", bool_test(a(7), IsFalse, 9)),
            ("SELECT a IS NOT FALSE", bool_test(a(7), IsNotFalse, 9)),
            ("SELECT a IS UNKNOWN", bool_test(a(7), IsUnknown, 9)),
            ("SELECT a IS NOT UNKNOWN", bool_test(a(7), IsNotUnknown, 9)),
            (
                "SELECT a IS DISTINCT FROM b",
                distinct(AexprDistinct, a(7), b(26), 9),
            ),
            (
                "SELECT a IS NOT DISTINCT FROM b",
                distinct(AexprNotDistinct, a(7), b(30), 9),
            ),
            ("SELECT a IS DOCUMENT", is_document(a(7), 9)),
            ("SELECT a IS NOT DOCUMENT", not(is_document(a(7), 9), 9)),
            ("SELECT a IS NORMALIZED", is_normalized(a(7), None, 9)),
            (
                "SELECT a IS NOT NORMALIZED",
                not(is_normalized(a(7), None, 9), 9),
            ),
            // The form's value is upper case however it is spelled, at its
            // own token.
            (
                "SELECT a IS NFC NORMALIZED",
                is_normalized(a(7), Some(("NFC", 12)), 9),
            ),
            (
                "SELECT a IS nfd normalized",
                is_normalized(a(7), Some(("NFD", 12)), 9),
            ),
            (
                "SELECT a IS nfkc normalized",
                is_normalized(a(7), Some(("NFKC", 12)), 9),
            ),
            (
                "SELECT a IS NOT NFKD NORMALIZED",
                not(is_normalized(a(7), Some(("NFKD", 16)), 9), 9),
            ),
            // The postfix forms reduce at once, so they chain, with
            // themselves and with each other: no %nonassoc error.
            (
                "SELECT a IS NULL IS NULL",
                null_test(null_test(a(7), IsNull, 9), IsNull, 17),
            ),
            (
                "SELECT a IS TRUE IS FALSE",
                bool_test(bool_test(a(7), IsTrue, 9), IsFalse, 17),
            ),
            (
                "SELECT a ISNULL ISNULL",
                null_test(null_test(a(7), IsNull, 9), IsNull, 16),
            ),
            (
                "SELECT a NOTNULL IS NULL",
                null_test(null_test(a(7), IsNotNull, 9), IsNull, 17),
            ),
            (
                "SELECT a IS NULL ISNULL",
                null_test(null_test(a(7), IsNull, 9), IsNull, 17),
            ),
            // A comparison binds tighter than IS; a postfix form is a whole
            // operand of what follows it.
            (
                "SELECT a = b IS NULL",
                null_test(bin("=", a(7), b(11), 9), IsNull, 13),
            ),
            (
                "SELECT a IS NULL = b",
                bin("=", null_test(a(7), IsNull, 9), b(19), 17),
            ),
            (
                "SELECT a ISNULL = b",
                bin("=", null_test(a(7), IsNull, 9), b(18), 16),
            ),
            (
                "SELECT a + b is null",
                null_test(bin("+", a(7), b(11), 9), IsNull, 13),
            ),
            (
                "SELECT a IS NULL + 1",
                bin("+", null_test(a(7), IsNull, 9), int(1, 19), 17),
            ),
            (
                "SELECT a IS NULL || b",
                bin("||", null_test(a(7), IsNull, 9), b(20), 17),
            ),
            (
                "SELECT a < b IS DISTINCT FROM c",
                distinct(AexprDistinct, bin("<", a(7), b(11), 9), c(30), 13),
            ),
            (
                "SELECT a IS DISTINCT FROM b = c",
                distinct(AexprDistinct, a(7), bin("=", b(26), c(30), 28), 9),
            ),
            (
                "SELECT a < b IS DISTINCT FROM c < d",
                distinct(
                    AexprDistinct,
                    bin("<", a(7), b(11), 9),
                    bin("<", c(30), d(34), 32),
                    13,
                ),
            ),
            // UMINUS binds tighter than IS; NOT, AND and OR less tightly.
            (
                "SELECT - a IS NULL",
                null_test(op("-", None, a(9), 7), IsNull, 11),
            ),
            ("SELECT NOT a IS NULL", not(null_test(a(11), IsNull, 13), 7)),
            ("SELECT NOT a isnull", not(null_test(a(11), IsNull, 13), 7)),
            (
                "SELECT a IS NULL AND b",
                and(vec![null_test(a(7), IsNull, 9), b(21)], 17),
            ),
            (
                "SELECT a AND b IS NULL",
                and(vec![a(7), null_test(b(13), IsNull, 15)], 9),
            ),
            (
                "SELECT a OR b isnull",
                or(vec![a(7), null_test(b(12), IsNull, 14)], 9),
            ),
            (
                "SELECT a IS DISTINCT FROM b AND c",
                and(vec![distinct(AexprDistinct, a(7), b(26), 9), c(32)], 28),
            ),
            (
                "SELECT a IS DISTINCT FROM NOT b",
                distinct(AexprDistinct, a(7), not(b(30), 26), 9),
            ),
            (
                "SELECT a IS DISTINCT FROM NOT b IS NULL",
                distinct(
                    AexprDistinct,
                    a(7),
                    not(null_test(b(30), IsNull, 32), 26),
                    9,
                ),
            ),
            (
                "SELECT a IS DISTINCT FROM - b",
                distinct(AexprDistinct, a(7), op("-", None, b(28), 26), 9),
            ),
            // `::` binds tighter than everything, but a postfix form is
            // whole before it: `(a IS NULL)::int`.
            (
                "SELECT a IS NULL::int",
                int4_cast(null_test(a(7), IsNull, 9), 18, 16),
            ),
            (
                "SELECT a IS NULL::int IS NULL",
                null_test(int4_cast(null_test(a(7), IsNull, 9), 18, 16), IsNull, 22),
            ),
            (
                "SELECT a IS NOT DOCUMENT::int",
                int4_cast(not(is_document(a(7), 9), 9), 26, 24),
            ),
            ("SELECT (a IS NULL)", null_test(a(8), IsNull, 10)),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// `IS` is a `BARE_LABEL` keyword: with nothing pending that binds less
    /// tightly than IS, and the target ending right after it, it is the
    /// label (the AND rule). `ISNULL` and `NOTNULL` after an operand are
    /// always the operator. A label may follow a postfix form.
    #[test]
    fn is_after_a_whole_target_is_its_label() {
        use NullTestType::{IsNotNull, IsNull};
        for (sql, name, want) in [
            ("SELECT a IS", "is", col("a", 7)),
            ("SELECT 1 is", "is", int(1, 7)),
            ("SELECT a is;", "is", col("a", 7)),
            ("SELECT a is, b", "is", col("a", 7)),
            (
                "SELECT a < b is",
                "is",
                bin("<", col("a", 7), col("b", 11), 9),
            ),
            (
                "SELECT a = b is",
                "is",
                bin("=", col("a", 7), col("b", 11), 9),
            ),
            (
                "SELECT a + b is",
                "is",
                bin("+", col("a", 7), col("b", 11), 9),
            ),
            (
                "SELECT a OPERATOR(+) b is",
                "is",
                qop(&["+"], Some(col("a", 7)), col("b", 21), 9),
            ),
            (
                "SELECT a IS NULL is",
                "is",
                null_test(col("a", 7), IsNull, 9),
            ),
            ("SELECT a IS NULL x", "x", null_test(col("a", 7), IsNull, 9)),
            ("SELECT 1 isnull x", "x", null_test(int(1, 7), IsNull, 9)),
            (
                "SELECT a IS NULL NULL",
                "null",
                null_test(col("a", 7), IsNull, 9),
            ),
            (
                "SELECT a IS NOT NULL NOT",
                "not",
                null_test(col("a", 7), IsNotNull, 9),
            ),
            (
                "SELECT a IS NFC NORMALIZED x",
                "x",
                is_normalized(col("a", 7), Some(("NFC", 12)), 9),
            ),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// The oracle rejects each one at the byte named.
    #[test]
    fn invalid_is_forms_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT a IS NOT", 15),
            ("SELECT a IS NOT DISTINCT", 24),
            ("SELECT a IS DISTINCT", 20),
            ("SELECT a IS DISTINCT b", 21),
            ("SELECT a IS NOT DISTINCT b", 25),
            ("SELECT a IS DISTINCT FROM", 25),
            ("SELECT a IS NFC", 15),
            ("SELECT a IS NOT NFC", 19),
            ("SELECT a IS BOGUS NORMALIZED", 12),
            ("SELECT a IS NOT NOT NULL", 16),
            // `NOT` before `LIKE` is `NOT_LA`, which no IS form takes.
            ("SELECT a IS NOT LIKE b", 12),
            ("SELECT 1 is is", 12),
            ("SELECT a is x", 12),
            // Nothing pending binds less tightly than IS only after the
            // reductions: under OR or NOT, `is` is the operator.
            ("SELECT a OR b is", 16),
            ("SELECT NOT a is", 15),
            ("SELECT a OR b is, c", 16),
            ("SELECT (a is)", 12),
            ("SELECT a[b is]", 13),
            ("SELECT CAST(a is AS int)", 17),
            // IS DISTINCT FROM is %nonassoc with every IS form.
            ("SELECT a IS DISTINCT FROM b IS NULL", 28),
            ("SELECT a IS DISTINCT FROM b IS", 28),
            ("SELECT a IS DISTINCT FROM b ISNULL", 28),
            ("SELECT a IS DISTINCT FROM b IS DISTINCT FROM c", 28),
            ("SELECT a IS NOT DISTINCT FROM b IS NOT NULL", 32),
            ("SELECT a IS DISTINCT FROM - b IS NULL", 30),
            // No subquery_Op: ANY and ALL start no a_expr.
            ("SELECT a IS DISTINCT FROM ANY (b)", 26),
            // A postfix form is no c_expr, so no indirection follows it.
            ("SELECT a IS NULL[1]", 16),
            ("SELECT a ISNULL[1]", 15),
            ("SELECT a IS NULL.b", 16),
            ("SELECT a IS NULL .5", 17),
        ] {
            syntax_at(sql, offset);
        }
    }

    /// `makeNode(JsonIsPredicate)` (M2e-12): the format
    /// `makeJsonFormat(JS_FORMAT_DEFAULT, JS_ENC_DEFAULT, -1)`, at gram.y's
    /// `@1`, the first token of the operand.
    fn json_is(arg: Node, item_type: JsonValueType, unique_keys: bool, location: i32) -> Node {
        wrap(node::Node::JsonIsPredicate(Box::new(JsonIsPredicate {
            expr: Some(Box::new(arg)),
            format: Some(JsonFormat {
                format_type: JsonFormatType::JsFormatDefault.into(),
                encoding: JsonEncoding::JsEncDefault.into(),
                location: -1,
            }),
            item_type: item_type.into(),
            unique_keys,
            location,
        })))
    }

    /// M2e-12: `a_expr IS [NOT] json_predicate_type_constraint
    /// json_key_uniqueness_constraint_opt %prec IS`, a `JsonIsPredicate` at
    /// the operand's first token (a `(` too, a prefix minus, the left
    /// operand of a tighter operator), and `IS NOT` a `BoolExpr` NOT over
    /// it at the same byte. It chains with the IS forms and takes a cast
    /// over the whole form. Each tree is the one the oracle dumps (pg_query
    /// 6.1.1).
    #[test]
    fn is_json_trees_match_the_oracle_dump() {
        use JsonValueType::{JsTypeAny as Any, JsTypeArray as Array};
        use JsonValueType::{JsTypeObject as Object, JsTypeScalar as Scalar};
        let (a, b, c) = (|at| col("a", at), |at| col("b", at), |at| col("c", at));
        for (sql, want) in [
            ("SELECT a IS JSON", json_is(a(7), Any, false, 7)),
            ("SELECT a is json", json_is(a(7), Any, false, 7)),
            ("SELECT a IS JSON VALUE", json_is(a(7), Any, false, 7)),
            ("SELECT a IS JSON ARRAY", json_is(a(7), Array, false, 7)),
            ("SELECT a IS JSON OBJECT", json_is(a(7), Object, false, 7)),
            ("SELECT a IS JSON SCALAR", json_is(a(7), Scalar, false, 7)),
            ("SELECT a IS JSON WITH UNIQUE", json_is(a(7), Any, true, 7)),
            (
                "SELECT a IS JSON WITH UNIQUE KEYS",
                json_is(a(7), Any, true, 7),
            ),
            (
                "SELECT a IS JSON WITHOUT UNIQUE",
                json_is(a(7), Any, false, 7),
            ),
            (
                "SELECT a IS JSON SCALAR WITHOUT UNIQUE KEYS",
                json_is(a(7), Scalar, false, 7),
            ),
            ("SELECT a IS NOT JSON", not(json_is(a(7), Any, false, 7), 7)),
            (
                "SELECT a IS NOT JSON OBJECT WITH UNIQUE KEYS",
                not(json_is(a(7), Object, true, 7), 7),
            ),
            // The location is the operand's first token: `(`, the minus
            // (a folded constant's too), the tighter operator's left one.
            ("SELECT (a) IS JSON", json_is(a(8), Any, false, 7)),
            ("SELECT -1 IS JSON", json_is(int(-1, 7), Any, false, 7)),
            (
                "SELECT - a IS JSON",
                json_is(op("-", None, a(9), 7), Any, false, 7),
            ),
            (
                "SELECT x + (a) IS JSON SCALAR",
                json_is(bin("+", col("x", 7), a(12), 9), Scalar, false, 7),
            ),
            (
                "SELECT a = b IS JSON ARRAY WITHOUT UNIQUE KEYS",
                json_is(bin("=", a(7), b(11), 9), Array, false, 7),
            ),
            // What binds less tightly than IS stays pending: the operand
            // starts after NOT, AND, OR, an IN list's `(` or `,`, ANY's `(`.
            (
                "SELECT NOT a IS JSON",
                not(json_is(a(11), Any, false, 11), 7),
            ),
            (
                "SELECT a AND b IS NOT JSON",
                and(vec![a(7), not(json_is(b(13), Any, false, 13), 13)], 9),
            ),
            (
                "SELECT a OR NOT b IS JSON",
                or(vec![a(7), not(json_is(b(16), Any, false, 16), 12)], 9),
            ),
            (
                "SELECT a IN (b, c IS JSON)",
                in_list("=", a(7), vec![b(13), json_is(c(16), Any, false, 16)], 9),
            ),
            (
                "SELECT a = ANY (b IS JSON)",
                sub_op(false, &["="], a(7), json_is(b(16), Any, false, 16), 9),
            ),
            // Chains: each form is built at once, over the one before.
            (
                "SELECT a IS JSON IS NOT JSON ARRAY",
                not(json_is(json_is(a(7), Any, false, 7), Array, false, 7), 7),
            ),
            (
                "SELECT a IS NULL IS JSON",
                json_is(null_test(a(7), NullTestType::IsNull, 9), Any, false, 7),
            ),
            (
                "SELECT a IS JSON IS NULL",
                null_test(json_is(a(7), Any, false, 7), NullTestType::IsNull, 17),
            ),
            (
                "SELECT a IS JSON = b",
                bin("=", json_is(a(7), Any, false, 7), b(19), 17),
            ),
            (
                "SELECT a IS JSON::int",
                int4_cast(json_is(a(7), Any, false, 7), 18, 16),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
        // A keyword after the form that the form does not take is the
        // target's label.
        for (sql, name) in [
            ("SELECT a IS JSON keys", "keys"),
            ("SELECT a IS JSON VALUE VALUE", "value"),
            ("SELECT a IS JSON UNIQUE", "unique"),
            ("SELECT a IS JSON WITH UNIQUE KEYS KEYS", "keys"),
            ("SELECT a IS NOT JSON OBJECT x", "x"),
            ("SELECT a IS JSON VALUE", ""),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
        }
    }

    /// M2e-12: what the oracle rejects around `IS JSON`, at the byte named.
    /// gram.y has the rule in `a_expr` only: in a BETWEEN's lower bound and
    /// in a SQL-syntax function's `b_expr` (POSITION) it is the error at
    /// `JSON`. `WITH` and `WITHOUT` need `UNIQUE` (`WITH TIME`,
    /// `WITHOUT TIME` and `WITH ORDINALITY` are scan.l's `WITH_LA`,
    /// `WITHOUT_LA`: no form takes them); the commented-out
    /// `a_expr json_format_clause IS ...` is not in gram.y; the form is no
    /// `c_expr`; it is `%nonassoc` with a pending `IS DISTINCT FROM`.
    #[test]
    fn is_json_rejections_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT a BETWEEN b IS JSON AND c", 22),
            ("SELECT a BETWEEN b IS NOT JSON AND c", 26),
            ("SELECT a BETWEEN b IS NOT JSON OBJECT AND c", 26),
            ("SELECT a BETWEEN (b) IS JSON AND c", 24),
            ("SELECT a BETWEEN f(b) IS JSON AND c", 25),
            ("SELECT position(a IS JSON in b)", 21),
            ("SELECT position(a in b IS JSON)", 26),
            ("SELECT a IS JSON WITH", 21),
            ("SELECT a IS JSON OBJECT WITH", 28),
            ("SELECT a IS JSON WITHOUT", 24),
            ("SELECT a IS JSON WITH KEYS", 22),
            ("SELECT a IS JSON WITHOUT KEYS", 25),
            ("SELECT a IS JSON WITH TIME", 17),
            ("SELECT a IS JSON WITHOUT TIME", 17),
            ("SELECT a IS JSON WITH ORDINALITY", 17),
            ("SELECT a IS JSON WITH UNIQUE KEYS WITH UNIQUE", 34),
            ("SELECT a IS JSON FORMAT JSON", 17),
            ("SELECT a FORMAT JSON IS JSON", 9),
            ("SELECT a IS JSON[1]", 16),
            ("SELECT a IS JSON.b", 16),
            ("SELECT a IS NOT JSON ARRAY[1]", 26),
            ("SELECT a IS JSON WITH UNIQUE KEYS[1]", 33),
            ("SELECT a IS DISTINCT FROM b IS JSON", 28),
            ("SELECT a IS NOT NOT JSON", 16),
            ("SELECT a IS JSON ARRAY ARRAY", 23),
            ("SELECT a IS JSON SCALAR ARRAY", 24),
            ("SELECT a IS JSON OVERLAPS b", 17),
        ] {
            syntax_at(sql, offset);
        }
    }

    /// `makeSimpleA_Expr(kind, name, lexpr, rexpr, location)` of a pattern
    /// rule: `AEXPR_LIKE` (`~~`, `!~~`), `AEXPR_ILIKE` (`~~*`, `!~~*`) or
    /// `AEXPR_SIMILAR` (`~`, `!~`).
    fn pattern(kind: AExprKind, name: &str, lexpr: Node, rexpr: Node, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: kind.into(),
            name: vec![wrap(node::Node::String(PgString {
                sval: name.to_owned(),
            }))],
            lexpr: Some(Box::new(lexpr)),
            rexpr: Some(Box::new(rexpr)),
            location,
        })))
    }

    fn like(lexpr: Node, rexpr: Node, location: i32) -> Node {
        pattern(AExprKind::AexprLike, "~~", lexpr, rexpr, location)
    }

    /// `makeFuncCall(SystemFuncName(name), args, COERCE_EXPLICIT_CALL, @2)`:
    /// `like_escape` or `similar_to_escape`.
    fn escape_call(name: &str, args: Vec<Node>, location: i32) -> Node {
        let string = |sval: &str| {
            wrap(node::Node::String(PgString {
                sval: sval.to_owned(),
            }))
        };
        wrap(node::Node::FuncCall(Box::new(FuncCall {
            funcname: vec![string("pg_catalog"), string(name)],
            args,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            location,
            ..FuncCall::default()
        })))
    }

    fn like_escape(pattern: Node, escape: Node, location: i32) -> Node {
        escape_call("like_escape", vec![pattern, escape], location)
    }

    /// M2d-6: the twelve pattern rules of gram.y (`LIKE`, `ILIKE`,
    /// `SIMILAR TO`, each with `NOT_LA` and with `ESCAPE`), and how they
    /// mix, each tree as the oracle dumps it. The `A_Expr` and the
    /// `FuncCall` are both at the operator (`LIKE`, or `NOT`). `SIMILAR TO`
    /// always wraps its pattern in `similar_to_escape`, with one argument
    /// when there is no `ESCAPE`. The `ESCAPE` rules are `%prec LIKE` (the
    /// row), so after the escape operand `||` binds into it and `=`
    /// reduces the whole form. `ESCAPE` belongs to the nearest pattern
    /// operator below it whatever is between (`a LIKE NOT b ESCAPE c` is
    /// `a LIKE (NOT b) ESCAPE c`): no state in between can shift it.
    #[test]
    fn pattern_trees_match_the_oracle_dump() {
        use AExprKind::{AexprIlike, AexprLike, AexprSimilar};
        let a = |at| col("a", at);
        let b = |at| col("b", at);
        let c = |at| col("c", at);
        let d = |at| col("d", at);
        let similar = |args, at| escape_call("similar_to_escape", args, at);
        for (sql, want) in [
            ("SELECT a LIKE b", like(a(7), b(14), 9)),
            (
                "SELECT a LIKE b ESCAPE c",
                like(a(7), like_escape(b(14), c(23), 9), 9),
            ),
            (
                "SELECT a NOT LIKE b",
                pattern(AexprLike, "!~~", a(7), b(18), 9),
            ),
            (
                "SELECT a NOT LIKE b ESCAPE c",
                pattern(AexprLike, "!~~", a(7), like_escape(b(18), c(27), 9), 9),
            ),
            (
                "SELECT a ILIKE b",
                pattern(AexprIlike, "~~*", a(7), b(15), 9),
            ),
            (
                "SELECT a ILIKE b ESCAPE c",
                pattern(AexprIlike, "~~*", a(7), like_escape(b(15), c(24), 9), 9),
            ),
            (
                "SELECT a NOT ILIKE b",
                pattern(AexprIlike, "!~~*", a(7), b(19), 9),
            ),
            (
                "SELECT a NOT ILIKE b ESCAPE c",
                pattern(AexprIlike, "!~~*", a(7), like_escape(b(19), c(28), 9), 9),
            ),
            (
                "SELECT a SIMILAR TO b",
                pattern(AexprSimilar, "~", a(7), similar(vec![b(20)], 9), 9),
            ),
            (
                "SELECT a SIMILAR TO b ESCAPE c",
                pattern(AexprSimilar, "~", a(7), similar(vec![b(20), c(29)], 9), 9),
            ),
            (
                "SELECT a NOT SIMILAR TO b",
                pattern(AexprSimilar, "!~", a(7), similar(vec![b(24)], 9), 9),
            ),
            (
                "SELECT a NOT SIMILAR TO b ESCAPE c",
                pattern(AexprSimilar, "!~", a(7), similar(vec![b(24), c(33)], 9), 9),
            ),
            // Against the comparisons, Op, IS and AND.
            (
                "SELECT a = b LIKE c",
                bin("=", a(7), like(b(11), c(18), 13), 9),
            ),
            (
                "SELECT a LIKE b = c",
                bin("=", like(a(7), b(14), 9), c(18), 16),
            ),
            (
                "SELECT a || b LIKE c",
                like(bin("||", a(7), b(12), 9), c(19), 14),
            ),
            (
                "SELECT a LIKE b || c",
                like(a(7), bin("||", b(14), c(19), 16), 9),
            ),
            (
                "SELECT a LIKE b IS NULL",
                null_test(like(a(7), b(14), 9), NullTestType::IsNull, 16),
            ),
            (
                "SELECT a LIKE b ISNULL",
                null_test(like(a(7), b(14), 9), NullTestType::IsNull, 16),
            ),
            ("SELECT NOT a LIKE b", not(like(a(11), b(18), 13), 7)),
            (
                "SELECT a LIKE b AND c",
                and(vec![like(a(7), b(14), 9), c(20)], 16),
            ),
            (
                "SELECT a LIKE b AND c LIKE d",
                and(vec![like(a(7), b(14), 9), like(c(20), d(27), 22)], 16),
            ),
            (
                "SELECT NOT a NOT LIKE b",
                not(pattern(AexprLike, "!~~", a(11), b(22), 13), 7),
            ),
            (
                "SELECT a < b NOT LIKE c",
                bin("<", a(7), pattern(AexprLike, "!~~", b(11), c(22), 13), 9),
            ),
            (
                "SELECT a < b similar TO c",
                bin(
                    "<",
                    a(7),
                    pattern(AexprSimilar, "~", b(11), similar(vec![c(24)], 13), 13),
                    9,
                ),
            ),
            (
                "SELECT a LIKE (b LIKE c)",
                like(a(7), like(b(15), c(22), 17), 9),
            ),
            ("SELECT - a like b", like(op("-", None, a(9), 7), b(16), 11)),
            ("SELECT - 1 like b", like(int(-1, 7), b(16), 11)),
            // ESCAPE's operand, and what follows it (`%prec LIKE`).
            (
                "SELECT a LIKE b ESCAPE c || d",
                like(a(7), like_escape(b(14), bin("||", c(23), d(28), 25), 9), 9),
            ),
            (
                "SELECT a LIKE b ESCAPE c = d",
                bin("=", like(a(7), like_escape(b(14), c(23), 9), 9), d(27), 25),
            ),
            (
                "SELECT a + b LIKE c + d ESCAPE e + f",
                like(
                    bin("+", a(7), b(11), 9),
                    like_escape(
                        bin("+", c(18), d(22), 20),
                        bin("+", col("e", 31), col("f", 35), 33),
                        13,
                    ),
                    13,
                ),
            ),
            (
                "SELECT a LIKE b ESCAPE c IS NULL",
                null_test(
                    like(a(7), like_escape(b(14), c(23), 9), 9),
                    NullTestType::IsNull,
                    25,
                ),
            ),
            (
                "SELECT a LIKE b ESCAPE c AND d",
                and(vec![like(a(7), like_escape(b(14), c(23), 9), 9), d(29)], 25),
            ),
            (
                "SELECT a LIKE b ESCAPE NOT c = d",
                like(
                    a(7),
                    like_escape(b(14), not(bin("=", c(27), d(31), 29), 23), 9),
                    9,
                ),
            ),
            (
                "SELECT a LIKE b ESCAPE c, d",
                like(a(7), like_escape(b(14), c(23), 9), 9),
            ),
            // ESCAPE finds its pattern operator under a prefix operator.
            (
                "SELECT a LIKE NOT b ESCAPE c",
                like(a(7), like_escape(not(b(18), 14), c(27), 9), 9),
            ),
            (
                "SELECT a LIKE - b ESCAPE c",
                like(a(7), like_escape(op("-", None, b(16), 14), c(25), 9), 9),
            ),
            (
                "SELECT a LIKE NOT b = c ESCAPE d",
                like(
                    a(7),
                    like_escape(not(bin("=", b(18), c(22), 20), 14), d(31), 9),
                    9,
                ),
            ),
            (
                "SELECT a LIKE NOT b LIKE c ESCAPE d ESCAPE e",
                like(
                    a(7),
                    like_escape(
                        not(like(b(18), like_escape(c(25), d(34), 20), 20), 14),
                        col("e", 43),
                        9,
                    ),
                    9,
                ),
            ),
            (
                "SELECT a LIKE NOT b IS NULL ESCAPE c",
                like(
                    a(7),
                    like_escape(
                        not(null_test(b(18), NullTestType::IsNull, 20), 14),
                        c(35),
                        9,
                    ),
                    9,
                ),
            ),
            (
                "SELECT a LIKE NOT b IS DISTINCT FROM c ESCAPE d",
                like(
                    a(7),
                    like_escape(
                        not(distinct(AExprKind::AexprDistinct, b(18), c(37), 20), 14),
                        d(46),
                        9,
                    ),
                    9,
                ),
            ),
            // `escape` is a column name where an operand is read.
            ("SELECT a LIKE escape", like(a(7), col("escape", 14), 9)),
            (
                "SELECT a ILIKE ESCAPE",
                pattern(AexprIlike, "~~*", a(7), col("escape", 15), 9),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// `LIKE`, `ILIKE`, `SIMILAR` and `ESCAPE` are `BARE_LABEL` keywords.
    /// After the reductions, with nothing pending and the target ending
    /// right after it, a pattern keyword is the label (the oracle:
    /// `SELECT 1 like`, `SELECT a similar, b`, `SELECT a || b similar`,
    /// `SELECT a IS NULL like`). `ESCAPE` with no pattern operator to take
    /// it ends the expression (`SELECT a = b escape`, and after a whole
    /// `ESCAPE` form, `SELECT a LIKE b ESCAPE c escape`). `NOT LIKE` is
    /// never a label: `NOT_LA` is no `BareColLabel`.
    #[test]
    fn pattern_keywords_after_a_whole_target_are_its_label() {
        let a = col("a", 7);
        let like_bc = like(col("a", 7), like_escape(col("b", 14), col("c", 23), 9), 9);
        for (sql, name, want) in [
            ("SELECT 1 like", "like", int(1, 7)),
            ("SELECT a like", "like", a.clone()),
            ("SELECT a LIKE", "like", a.clone()),
            ("SELECT a like;", "like", a.clone()),
            ("SELECT a like, b", "like", a.clone()),
            ("SELECT a ilike", "ilike", a.clone()),
            ("SELECT a similar", "similar", a.clone()),
            ("SELECT a similar, b", "similar", a.clone()),
            ("SELECT 1 escape", "escape", int(1, 7)),
            ("SELECT a escape", "escape", a.clone()),
            (
                "SELECT a || b similar",
                "similar",
                bin("||", col("a", 7), col("b", 12), 9),
            ),
            (
                "SELECT a || b escape",
                "escape",
                bin("||", col("a", 7), col("b", 12), 9),
            ),
            (
                "SELECT a IS NULL like",
                "like",
                null_test(col("a", 7), NullTestType::IsNull, 9),
            ),
            (
                "SELECT a = b escape",
                "escape",
                bin("=", col("a", 7), col("b", 11), 9),
            ),
            ("SELECT a LIKE b ESCAPE c escape", "escape", like_bc.clone()),
            ("SELECT a LIKE b ESCAPE c ESCAPE", "escape", like_bc),
            (
                "SELECT a SIMILAR TO b ESCAPE c escape",
                "escape",
                pattern(
                    AExprKind::AexprSimilar,
                    "~",
                    col("a", 7),
                    escape_call("similar_to_escape", vec![col("b", 20), col("c", 29)], 9),
                    9,
                ),
            ),
            (
                "SELECT a LIKE b IS NULL escape",
                "escape",
                null_test(like(col("a", 7), col("b", 14), 9), NullTestType::IsNull, 16),
            ),
            (
                "SELECT a LIKE b < c escape",
                "escape",
                bin("<", like(col("a", 7), col("b", 14), 9), col("c", 18), 16),
            ),
            (
                "SELECT a LIKE b ESCAPE c || d escape",
                "escape",
                like(
                    col("a", 7),
                    like_escape(col("b", 14), bin("||", col("c", 23), col("d", 28), 25), 9),
                    9,
                ),
            ),
            (
                "SELECT a LIKE ESCAPE b",
                "b",
                like(col("a", 7), col("escape", 14), 9),
            ),
            (
                "SELECT a NOT LIKE ESCAPE b",
                "b",
                pattern(
                    AExprKind::AexprLike,
                    "!~~",
                    col("a", 7),
                    col("escape", 18),
                    9,
                ),
            ),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// The oracle rejects each one at the byte named: the pattern row is
    /// `%nonassoc` (with `NOT_LA`, `IN`, `BETWEEN`, and after a whole
    /// `ESCAPE` form, which is `%prec LIKE`); `SIMILAR` needs `TO`; a pattern
    /// operator needs its operand; `ESCAPE` with no pattern operator below it
    /// is the target's label, so what follows it is a stray token.
    #[test]
    fn invalid_pattern_uses_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT a LIKE b LIKE c", 16),
            ("SELECT a LIKE b like", 16),
            ("SELECT a ILIKE b like c", 17),
            ("SELECT a LIKE b ilike c", 16),
            ("SELECT a SIMILAR TO b SIMILAR TO c", 22),
            ("SELECT a SIMILAR TO b like c", 22),
            ("SELECT a LIKE b similar TO c", 16),
            ("SELECT a LIKE b not LIKE c", 16),
            ("SELECT a LIKE b NOT IN (c)", 16),
            ("SELECT a LIKE b in (c)", 16),
            ("SELECT a LIKE b between c AND d", 16),
            ("SELECT a LIKE b ESCAPE c LIKE d", 25),
            ("SELECT a LIKE b escape c like", 25),
            ("SELECT a ILIKE b ESCAPE c ILIKE d", 26),
            ("SELECT a SIMILAR TO b ESCAPE c SIMILAR TO d", 31),
            ("SELECT a NOT LIKE b ESCAPE c not LIKE d", 29),
            ("SELECT a LIKE b ESCAPE c ESCAPE d", 32),
            ("SELECT a LIKE b ESCAPE c escape d", 32),
            ("SELECT a ESCAPE b", 16),
            ("SELECT a = b ESCAPE c", 20),
            ("SELECT a LIKE b < c ESCAPE d", 27),
            ("SELECT a LIKE b IS NULL ESCAPE c", 31),
            ("SELECT a SIMILAR b", 17),
            ("SELECT a NOT SIMILAR b", 21),
            ("SELECT a SIMILAR x", 17),
            ("SELECT a similar to", 19),
            ("SELECT a similar to, b", 19),
            ("SELECT a not similar", 20),
            ("SELECT a NOT SIMILAR TO", 23),
            ("SELECT a SIMILAR TO", 19),
            ("SELECT a SIMILAR TO b ESCAPE", 28),
            ("SELECT a NOT LIKE", 17),
            ("SELECT a not like", 17),
            ("SELECT a LIKE b ESCAPE", 22),
            ("SELECT a like b escape, c", 22),
            ("SELECT a like escape escape", 27),
            ("SELECT a LIKE ESCAPE ESCAPE", 27),
            ("SELECT a < b like", 17),
            ("SELECT a < b like, 1", 17),
            ("SELECT (a < b like)", 18),
            ("SELECT (a like)", 14),
            ("SELECT a like as x", 14),
            ("SELECT a OR b like", 18),
            ("SELECT NOT a like", 17),
            // SIMILAR TO is no subquery_Op, and ESCAPE takes an a_expr.
            ("SELECT a SIMILAR TO ANY (b)", 20),
            ("SELECT a NOT SIMILAR TO ANY (b)", 24),
            ("SELECT a LIKE b ESCAPE ANY (c)", 23),
        ] {
            syntax_at(sql, offset);
        }
    }

    #[test]
    fn pattern_operators_with_subqueries() {
        for sql in [
            "SELECT a LIKE ANY (SELECT b FROM t WINDOW w AS ())",
            "SELECT a NOT LIKE ALL (SELECT b FROM t WINDOW w AS ())",
            "SELECT a ILIKE SOME (SELECT b FROM t WINDOW w AS ())",
            "SELECT a NOT ILIKE ANY (SELECT b FROM t WINDOW w AS ())",
            "SELECT a < b LIKE ANY (SELECT c FROM t WINDOW w AS ())",
            "SELECT a NOT IN (SELECT b FROM t WINDOW w AS ())",
            "SELECT a NOT IN ((SELECT b FROM t WINDOW w AS ()))",
            "SELECT a LIKE b AND c NOT IN (SELECT d FROM t WINDOW w AS ())",
            "SELECT a like window w as ()",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// `makeSimpleA_Expr(kind, name, $1, list_make2(lower, upper), @2)`:
    /// gram.y's four BETWEEN rules, the bounds in a `List`.
    fn between_expr(
        kind: AExprKind,
        name: &str,
        lexpr: Node,
        bounds: [Node; 2],
        location: i32,
    ) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: kind.into(),
            name: vec![wrap(node::Node::String(PgString {
                sval: name.to_owned(),
            }))],
            lexpr: Some(Box::new(lexpr)),
            rexpr: Some(Box::new(wrap(node::Node::List(List {
                items: bounds.into(),
            })))),
            location,
        })))
    }

    fn btw(lexpr: Node, lower: Node, upper: Node, location: i32) -> Node {
        between_expr(
            AExprKind::AexprBetween,
            "BETWEEN",
            lexpr,
            [lower, upper],
            location,
        )
    }

    fn not_btw(lexpr: Node, lower: Node, upper: Node, location: i32) -> Node {
        between_expr(
            AExprKind::AexprNotBetween,
            "NOT BETWEEN",
            lexpr,
            [lower, upper],
            location,
        )
    }

    /// M2d-7: gram.y's `a_expr [NOT_LA] BETWEEN [opt_asymmetric | SYMMETRIC]
    /// b_expr AND a_expr`, at `BETWEEN` (or the `NOT`), its bounds in a
    /// `List`. `ASYMMETRIC` is plain BETWEEN. The lower bound is a `b_expr`
    /// (math, comparisons, `Op`, `OPERATOR(...)`, prefix `+ - Op`, `::`,
    /// `IS [NOT] DISTINCT FROM`, `IS [NOT] DOCUMENT`), and the first `AND`
    /// after it is BETWEEN's; the upper bound is an `a_expr` at BETWEEN's
    /// `%nonassoc` row. Each tree is the one the oracle dumps (pg_query
    /// 6.1.1).
    #[test]
    fn between_trees_match_the_oracle_dump() {
        let c = |name: &str, at: i32| col(name, at);
        let distinct_of = |l: Node, r: Node, at: i32| distinct(AExprKind::AexprDistinct, l, r, at);
        for (sql, want) in [
            // The six forms.
            (
                "SELECT a BETWEEN b AND c",
                btw(c("a", 7), c("b", 17), c("c", 23), 9),
            ),
            (
                "SELECT a NOT BETWEEN b AND c",
                not_btw(c("a", 7), c("b", 21), c("c", 27), 9),
            ),
            (
                "SELECT a BETWEEN SYMMETRIC b AND c",
                between_expr(
                    AExprKind::AexprBetweenSym,
                    "BETWEEN SYMMETRIC",
                    c("a", 7),
                    [c("b", 27), c("c", 33)],
                    9,
                ),
            ),
            (
                "SELECT a NOT BETWEEN SYMMETRIC b AND c",
                between_expr(
                    AExprKind::AexprNotBetweenSym,
                    "NOT BETWEEN SYMMETRIC",
                    c("a", 7),
                    [c("b", 31), c("c", 37)],
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN ASYMMETRIC b AND c",
                btw(c("a", 7), c("b", 28), c("c", 34), 9),
            ),
            (
                "SELECT a NOT BETWEEN ASYMMETRIC b AND c",
                not_btw(c("a", 7), c("b", 32), c("c", 38), 9),
            ),
            // The AND after the upper bound is a BoolExpr over the BETWEEN;
            // an AND in parentheses is in the lower bound.
            (
                "SELECT a BETWEEN b AND c AND d",
                and(
                    vec![btw(c("a", 7), c("b", 17), c("c", 23), 9), c("d", 29)],
                    25,
                ),
            ),
            (
                "SELECT a NOT BETWEEN SYMMETRIC b AND c AND d",
                and(
                    vec![
                        between_expr(
                            AExprKind::AexprNotBetweenSym,
                            "NOT BETWEEN SYMMETRIC",
                            c("a", 7),
                            [c("b", 31), c("c", 37)],
                            9,
                        ),
                        c("d", 43),
                    ],
                    39,
                ),
            ),
            (
                "SELECT a BETWEEN (b AND c) AND d",
                btw(
                    c("a", 7),
                    and(vec![c("b", 18), c("c", 24)], 20),
                    c("d", 31),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c AND d AND e",
                and(
                    vec![
                        btw(c("a", 7), c("b", 17), c("c", 23), 9),
                        c("d", 29),
                        c("e", 35),
                    ],
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c AND d BETWEEN e AND f",
                and(
                    vec![
                        btw(c("a", 7), c("b", 17), c("c", 23), 9),
                        btw(c("d", 29), c("e", 39), c("f", 45), 31),
                    ],
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND (c AND d)",
                btw(
                    c("a", 7),
                    c("b", 17),
                    and(vec![c("c", 24), c("d", 30)], 26),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c OR d",
                or(
                    vec![btw(c("a", 7), c("b", 17), c("c", 23), 9), c("d", 28)],
                    25,
                ),
            ),
            // The lower bound: every b_expr operator.
            (
                "SELECT a BETWEEN b + c AND d",
                btw(
                    c("a", 7),
                    bin("+", c("b", 17), c("c", 21), 19),
                    c("d", 27),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b || c AND d",
                btw(
                    c("a", 7),
                    bin("||", c("b", 17), c("c", 22), 19),
                    c("d", 28),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b ~ ~ c AND d",
                btw(
                    c("a", 7),
                    bin("~", c("b", 17), op("~", None, c("c", 23), 21), 19),
                    c("d", 29),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b OPERATOR(pg_catalog.+) c AND d",
                btw(
                    c("a", 7),
                    qop(&["pg_catalog", "+"], Some(c("b", 17)), c("c", 42), 19),
                    c("d", 48),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN - b AND c",
                btw(c("a", 7), op("-", None, c("b", 19), 17), c("c", 25), 9),
            ),
            (
                "SELECT a BETWEEN - - b AND c",
                btw(
                    c("a", 7),
                    op("-", None, op("-", None, c("b", 21), 19), 17),
                    c("c", 27),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN - 1 AND 2",
                btw(c("a", 7), int(-1, 17), int(2, 25), 9),
            ),
            (
                "SELECT a BETWEEN ~ b AND c",
                btw(c("a", 7), op("~", None, c("b", 19), 17), c("c", 25), 9),
            ),
            (
                "SELECT a BETWEEN OPERATOR(pg_catalog.-) b AND c",
                btw(
                    c("a", 7),
                    qop(&["pg_catalog", "-"], None, c("b", 40), 17),
                    c("c", 46),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b::int AND c",
                btw(c("a", 7), int4_cast(c("b", 17), 20, 18), c("c", 28), 9),
            ),
            (
                "SELECT a BETWEEN b < c AND d",
                btw(
                    c("a", 7),
                    bin("<", c("b", 17), c("c", 21), 19),
                    c("d", 27),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b = c AND d",
                btw(
                    c("a", 7),
                    bin("=", c("b", 17), c("c", 21), 19),
                    c("d", 27),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b ^ c * d + e < f AND g",
                btw(
                    c("a", 7),
                    bin(
                        "<",
                        bin(
                            "+",
                            bin("*", bin("^", c("b", 17), c("c", 21), 19), c("d", 25), 23),
                            c("e", 29),
                            27,
                        ),
                        c("f", 33),
                        31,
                    ),
                    c("g", 39),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DISTINCT FROM c AND d",
                btw(
                    c("a", 7),
                    distinct_of(c("b", 17), c("c", 36), 19),
                    c("d", 42),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS NOT DISTINCT FROM c AND d",
                btw(
                    c("a", 7),
                    distinct(AExprKind::AexprNotDistinct, c("b", 17), c("c", 40), 19),
                    c("d", 46),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b < c IS DISTINCT FROM d AND e",
                btw(
                    c("a", 7),
                    distinct_of(bin("<", c("b", 17), c("c", 21), 19), c("d", 40), 23),
                    c("e", 46),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DISTINCT FROM c < d AND e",
                btw(
                    c("a", 7),
                    distinct_of(c("b", 17), bin("<", c("c", 36), c("d", 40), 38), 19),
                    c("e", 46),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DISTINCT FROM c AND d AND e",
                and(
                    vec![
                        btw(
                            c("a", 7),
                            distinct_of(c("b", 17), c("c", 36), 19),
                            c("d", 42),
                            9,
                        ),
                        c("e", 48),
                    ],
                    44,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DOCUMENT AND d",
                btw(c("a", 7), is_document(c("b", 17), 19), c("d", 35), 9),
            ),
            (
                "SELECT a BETWEEN b IS NOT DOCUMENT AND d",
                btw(
                    c("a", 7),
                    not(is_document(c("b", 17), 19), 19),
                    c("d", 39),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DOCUMENT IS DOCUMENT AND c",
                btw(
                    c("a", 7),
                    is_document(is_document(c("b", 17), 19), 31),
                    c("c", 47),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b IS DOCUMENT::int AND d",
                btw(
                    c("a", 7),
                    int4_cast(is_document(c("b", 17), 19), 32, 30),
                    c("d", 40),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN (b) AND c",
                btw(c("a", 7), c("b", 18), c("c", 25), 9),
            ),
            (
                "SELECT a BETWEEN (b BETWEEN c AND d) AND e",
                btw(
                    c("a", 7),
                    btw(c("b", 18), c("c", 28), c("d", 34), 20),
                    c("e", 41),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN 'x' AND $1",
                btw(
                    c("a", 7),
                    sval("x", 17),
                    wrap(node::Node::ParamRef(ParamRef {
                        number: 1,
                        location: 25,
                    })),
                    9,
                ),
            ),
            // `between` is a col_name keyword, so a column name.
            (
                "SELECT between BETWEEN between AND between",
                btw(c("between", 7), c("between", 23), c("between", 35), 15),
            ),
            // The upper bound: an a_expr at BETWEEN's row. What binds
            // tighter (`+`, `^`, `::`, prefix `-`) is in it; what binds less
            // tightly (`=`, IS, ISNULL, IS DISTINCT FROM, OR) is over it; a
            // NOT starts it and takes what binds tighter than NOT, a nested
            // BETWEEN too.
            (
                "SELECT a BETWEEN b AND c + d",
                btw(
                    c("a", 7),
                    c("b", 17),
                    bin("+", c("c", 23), c("d", 27), 25),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c ^ d",
                btw(
                    c("a", 7),
                    c("b", 17),
                    bin("^", c("c", 23), c("d", 27), 25),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND - c",
                btw(c("a", 7), c("b", 17), op("-", None, c("c", 25), 23), 9),
            ),
            (
                "SELECT a BETWEEN b AND c::int",
                btw(c("a", 7), c("b", 17), int4_cast(c("c", 23), 26, 24), 9),
            ),
            (
                "SELECT a BETWEEN b AND c = d",
                bin(
                    "=",
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    c("d", 27),
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS NULL",
                null_test(
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    NullTestType::IsNull,
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS NOT NULL",
                null_test(
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    NullTestType::IsNotNull,
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c ISNULL",
                null_test(
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    NullTestType::IsNull,
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS NOT DOCUMENT",
                not(
                    is_document(btw(c("a", 7), c("b", 17), c("c", 23), 9), 25),
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS DISTINCT FROM d",
                distinct_of(btw(c("a", 7), c("b", 17), c("c", 23), 9), c("d", 42), 25),
            ),
            (
                "SELECT a BETWEEN b AND NOT c",
                btw(c("a", 7), c("b", 17), not(c("c", 27), 23), 9),
            ),
            (
                "SELECT a BETWEEN b AND NOT c = d",
                btw(
                    c("a", 7),
                    c("b", 17),
                    not(bin("=", c("c", 27), c("d", 31), 29), 23),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND NOT c IS NULL",
                btw(
                    c("a", 7),
                    c("b", 17),
                    not(null_test(c("c", 27), NullTestType::IsNull, 29), 23),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND NOT c AND d",
                and(
                    vec![
                        btw(c("a", 7), c("b", 17), not(c("c", 27), 23), 9),
                        c("d", 33),
                    ],
                    29,
                ),
            ),
            (
                "SELECT a BETWEEN b AND NOT c BETWEEN d AND e",
                btw(
                    c("a", 7),
                    c("b", 17),
                    not(btw(c("c", 27), c("d", 37), c("e", 43), 29), 23),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND NOT c NOT BETWEEN d AND e",
                btw(
                    c("a", 7),
                    c("b", 17),
                    not(not_btw(c("c", 27), c("d", 41), c("e", 47), 29), 23),
                    9,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c = d BETWEEN e AND f",
                bin(
                    "=",
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    btw(c("d", 27), c("e", 37), c("f", 43), 29),
                    25,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS NULL BETWEEN d AND e",
                btw(
                    null_test(
                        btw(c("a", 7), c("b", 17), c("c", 23), 9),
                        NullTestType::IsNull,
                        25,
                    ),
                    c("d", 41),
                    c("e", 47),
                    33,
                ),
            ),
            (
                "SELECT a BETWEEN b AND c IS DISTINCT FROM d BETWEEN e AND f",
                distinct_of(
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    btw(c("d", 42), c("e", 52), c("f", 58), 44),
                    25,
                ),
            ),
            // BETWEEN as the right operand: it binds tighter than the
            // comparisons, IS, NOT, AND and OR, less tightly than `+` and
            // the postfix forms.
            (
                "SELECT a < b BETWEEN c AND d",
                bin(
                    "<",
                    c("a", 7),
                    btw(c("b", 11), c("c", 21), c("d", 27), 13),
                    9,
                ),
            ),
            (
                "SELECT a = b BETWEEN c AND d",
                bin(
                    "=",
                    c("a", 7),
                    btw(c("b", 11), c("c", 21), c("d", 27), 13),
                    9,
                ),
            ),
            (
                "SELECT a < b NOT BETWEEN c AND d",
                bin(
                    "<",
                    c("a", 7),
                    not_btw(c("b", 11), c("c", 25), c("d", 31), 13),
                    9,
                ),
            ),
            (
                "SELECT a + b BETWEEN c AND d",
                btw(
                    bin("+", c("a", 7), c("b", 11), 9),
                    c("c", 21),
                    c("d", 27),
                    13,
                ),
            ),
            (
                "SELECT -a BETWEEN -b AND -c",
                btw(
                    op("-", None, c("a", 8), 7),
                    op("-", None, c("b", 19), 18),
                    op("-", None, c("c", 26), 25),
                    10,
                ),
            ),
            (
                "SELECT a IS NULL BETWEEN c AND d",
                btw(
                    null_test(c("a", 7), NullTestType::IsNull, 9),
                    c("c", 25),
                    c("d", 31),
                    17,
                ),
            ),
            (
                "SELECT a IS DISTINCT FROM b BETWEEN c AND d",
                distinct_of(c("a", 7), btw(c("b", 26), c("c", 36), c("d", 42), 28), 9),
            ),
            (
                "SELECT NOT a BETWEEN b AND c",
                not(btw(c("a", 11), c("b", 21), c("c", 27), 13), 7),
            ),
            (
                "SELECT NOT a NOT BETWEEN b AND c",
                not(not_btw(c("a", 11), c("b", 25), c("c", 31), 13), 7),
            ),
            (
                "SELECT a AND b BETWEEN c AND d",
                and(
                    vec![c("a", 7), btw(c("b", 13), c("c", 23), c("d", 29), 15)],
                    9,
                ),
            ),
            (
                "SELECT a OR b BETWEEN c AND d",
                or(
                    vec![c("a", 7), btw(c("b", 12), c("c", 22), c("d", 28), 14)],
                    9,
                ),
            ),
            (
                "SELECT (a AND b) BETWEEN c AND d",
                btw(
                    and(vec![c("a", 8), c("b", 14)], 10),
                    c("c", 25),
                    c("d", 31),
                    17,
                ),
            ),
            // In a LIKE's pattern: ESCAPE finds the LIKE below the NOT.
            (
                "SELECT a LIKE NOT b BETWEEN c AND d ESCAPE e",
                like(
                    c("a", 7),
                    like_escape(
                        not(btw(c("b", 18), c("c", 28), c("d", 34), 20), 14),
                        c("e", 43),
                        9,
                    ),
                    9,
                ),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// `BETWEEN`, `SYMMETRIC` and `ASYMMETRIC` are `BARE_LABEL` keywords:
    /// with nothing pending and the target ending right after it, BETWEEN
    /// is the label, as LIKE is. After a whole BETWEEN, `AND`, `OR`, `IS`,
    /// `NOT`, `ESCAPE` and `SYMMETRIC` are the label too (the oracle).
    #[test]
    fn between_keywords_after_a_whole_target_are_its_label() {
        let whole = btw(col("a", 7), col("b", 17), col("c", 23), 9);
        for (sql, name, want) in [
            ("SELECT 1 between", "between", int(1, 7)),
            ("SELECT a between, 2", "between", col("a", 7)),
            ("SELECT 1 symmetric", "symmetric", int(1, 7)),
            ("SELECT 1 asymmetric", "asymmetric", int(1, 7)),
            ("SELECT a BETWEEN b AND c AND", "and", whole.clone()),
            ("SELECT a BETWEEN b and c and", "and", whole.clone()),
            ("SELECT a BETWEEN b AND c AND, 1", "and", whole.clone()),
            ("SELECT a BETWEEN b AND c or", "or", whole.clone()),
            ("SELECT a BETWEEN b AND c is", "is", whole.clone()),
            ("SELECT a BETWEEN b AND c not", "not", whole.clone()),
            ("SELECT a BETWEEN b AND c escape", "escape", whole.clone()),
            (
                "SELECT a BETWEEN b AND c symmetric",
                "symmetric",
                whole.clone(),
            ),
            ("SELECT a BETWEEN b AND c AS x", "x", whole.clone()),
            ("SELECT a BETWEEN b AND c x", "x", whole.clone()),
            (
                "SELECT a BETWEEN b AND c AND d AND",
                "and",
                and(vec![whole.clone(), col("d", 29)], 25),
            ),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// The lower bound is gram.y's `b_expr`: no `AND` (the first one is
    /// BETWEEN's), `OR`, `NOT`, `IS [NOT] NULL / TRUE / FALSE / UNKNOWN /
    /// NORMALIZED / JSON`, `ISNULL`, `NOTNULL`, LIKE family, `ESCAPE`,
    /// `BETWEEN`, `IN`, `NOT_LA`, `COLLATE`, `AT` or `subquery_Op`
    /// (`= ANY`). The oracle rejects each one at the byte named; a
    /// parenthesis is an `a_expr` again (see the trees). Then each
    /// malformed BETWEEN.
    #[test]
    fn the_lower_bound_is_a_b_expr() {
        for (sql, offset) in [
            ("SELECT a BETWEEN NOT b AND c", 17),
            ("SELECT a BETWEEN NOT", 17),
            ("SELECT a BETWEEN b = NOT c AND d", 21),
            ("SELECT a BETWEEN b IS DISTINCT FROM NOT c AND d", 36),
            ("SELECT a BETWEEN b OR c AND d", 19),
            ("SELECT a BETWEEN b IS NULL AND c", 22),
            ("SELECT a BETWEEN b IS NOT NULL AND c", 26),
            ("SELECT a BETWEEN b IS TRUE AND c", 22),
            ("SELECT a BETWEEN b IS NORMALIZED AND c", 22),
            ("SELECT a BETWEEN b IS NFC NORMALIZED AND c", 22),
            ("SELECT a BETWEEN b IS JSON AND c", 22),
            ("SELECT a BETWEEN b IS NOT JSON AND c", 26),
            ("SELECT a BETWEEN b IS DOCUMENT IS NULL AND c", 34),
            ("SELECT a BETWEEN b IS NOT AND c", 26),
            ("SELECT a BETWEEN b IS AND c", 22),
            ("SELECT a BETWEEN b IS", 21),
            ("SELECT a BETWEEN b IS NULL", 22),
            ("SELECT a BETWEEN b IS NOT DISTINCT c AND d", 35),
            ("SELECT a BETWEEN b ISNULL AND c", 19),
            ("SELECT a BETWEEN b ISNULL", 19),
            ("SELECT a BETWEEN b NOTNULL AND c", 19),
            ("SELECT a BETWEEN b LIKE c AND d", 19),
            ("SELECT a BETWEEN b ILIKE c AND d", 19),
            ("SELECT a BETWEEN b SIMILAR TO c AND d", 19),
            ("SELECT a BETWEEN b NOT LIKE c AND d", 19),
            ("SELECT a BETWEEN b ESCAPE c AND d", 19),
            ("SELECT a BETWEEN b BETWEEN c AND d AND e", 19),
            ("SELECT a BETWEEN b NOT BETWEEN c AND d AND e", 19),
            ("SELECT a BETWEEN b IN (c) AND d", 19),
            ("SELECT a BETWEEN b NOT IN (c) AND d", 19),
            ("SELECT a BETWEEN b COLLATE \"C\" AND d", 19),
            ("SELECT a BETWEEN b AT TIME ZONE c AND d", 19),
            ("SELECT a BETWEEN b AT LOCAL AND d", 19),
            ("SELECT a BETWEEN b = ANY (c) AND d", 21),
            ("SELECT a BETWEEN b = SOME (c) AND d", 21),
            (
                "SELECT a BETWEEN b OPERATOR(pg_catalog.=) ANY (c) AND d",
                42,
            ),
            ("SELECT a BETWEEN b operator AND c", 28),
            ("SELECT a BETWEEN b operator", 27),
            ("SELECT a BETWEEN b operator + c AND d", 28),
            ("SELECT a BETWEEN b OPERATOR() AND d", 28),
            ("SELECT a BETWEEN b < c < d AND e", 23),
            (
                "SELECT a BETWEEN b IS DISTINCT FROM c IS DISTINCT FROM d AND e",
                38,
            ),
            ("SELECT a BETWEEN b ~ AND c", 21),
            ("SELECT a BETWEEN b + AND c", 21),
            ("SELECT a BETWEEN b, c", 18),
            ("SELECT a BETWEEN b c AND d", 19),
            ("SELECT a BETWEEN b symmetric AND c", 19),
            ("SELECT a BETWEEN b NOT", 19),
            ("SELECT a BETWEEN b", 18),
            ("SELECT (a BETWEEN b)", 19),
            ("SELECT a[b BETWEEN c]", 20),
            ("SELECT a BETWEEN AND c", 17),
            ("SELECT a BETWEEN SYMMETRIC", 26),
            ("SELECT a BETWEEN SYMMETRIC SYMMETRIC b AND c", 27),
            ("SELECT a BETWEEN ASYMMETRIC SYMMETRIC b AND c", 28),
            ("SELECT a BETWEEN SYMMETRIC ASYMMETRIC b AND c", 27),
            ("SELECT a BETWEEN symmetric AND c", 27),
            ("SELECT a BETWEEN asymmetric AND c", 28),
            ("SELECT a NOT between", 20),
            ("SELECT a not between, 1", 20),
        ] {
            syntax_at(sql, offset);
        }
    }

    /// b_expr has no DEFAULT (`a_expr: DEFAULT` is no c_expr): an operand
    /// of a lower bound that is DEFAULT is the oracle's error at DEFAULT,
    /// first, after a prefix operator, a binary operator, `OPERATOR(-)` or
    /// `IS DISTINCT FROM`, and before `::` or `IS DOCUMENT`. A new `a_expr`
    /// inside the bound (a parenthesis, a CAST, a subscript, a type
    /// modifier) and the upper bound take it, as the oracle does.
    #[test]
    fn default_is_no_lower_bound_operand() {
        for sql in [
            "SELECT 1 BETWEEN DEFAULT AND 2",
            "SELECT 1 BETWEEN 0 + DEFAULT AND 2",
            "SELECT 1 BETWEEN - DEFAULT AND 2",
            "SELECT 1 NOT BETWEEN SYMMETRIC DEFAULT AND 2",
            "SELECT 1 BETWEEN DEFAULT::int AND 2",
            "SELECT 1 BETWEEN 0 IS DISTINCT FROM DEFAULT AND 2",
            "SELECT 1 BETWEEN 0 IS NOT DISTINCT FROM DEFAULT AND 2",
            "SELECT 1 BETWEEN DEFAULT IS DOCUMENT AND 2",
            "SELECT 1 BETWEEN OPERATOR(-) DEFAULT AND 2",
            "SELECT 1 BETWEEN 0 OPERATOR(+) DEFAULT AND 2",
            "SELECT a IN (1 BETWEEN DEFAULT AND 2)",
        ] {
            let offset = sql.find("DEFAULT").expect("a DEFAULT");
            syntax_at(sql, offset);
        }
        for (sql, offset) in [
            ("SELECT 1 BETWEEN DEFAULT AND 2", 17),
            ("SELECT 1 BETWEEN 0 IS DISTINCT FROM DEFAULT AND 2", 36),
        ] {
            syntax_at(sql, offset);
        }
        for sql in [
            "SELECT 1 BETWEEN (DEFAULT) AND 2",
            "SELECT 1 BETWEEN CAST(DEFAULT AS int) AND 2",
            "SELECT 1 BETWEEN a[DEFAULT] AND 2",
            "SELECT 1 BETWEEN 1::numeric(DEFAULT) AND 2",
            "SELECT 1 BETWEEN numeric(DEFAULT) 'x' AND 2",
            "SELECT 1 BETWEEN 0 AND DEFAULT",
            "SELECT 1 BETWEEN 0 AND - DEFAULT",
            "SELECT 1 BETWEEN 0 AND DEFAULT::int",
            "SELECT DEFAULT BETWEEN 0 AND 1",
        ] {
            let result = parse(sql);
            assert!(result.is_ok(), "{sql}: {result:?}");
        }
    }

    /// A BETWEEN lower bound takes a `c_expr`, including a window call.
    #[test]
    fn calls_and_windows_in_a_lower_bound_parse() {
        // M2e-2 and M2e-3 built calls and their decorations, M2e-5 coalesce,
        // nullif, greatest and least, M2e-8 `exists (SELECT 1)`, M2e-9 the
        // XML forms, M2e-10 the JSON constructors and M2e-6 the plain
        // `substring()` call, the last shape that was here (its tree:
        // parser/sqlfunc.rs's tests).
        for sql in [
            "SELECT a BETWEEN substring() AND c",
            "SELECT a BETWEEN overlay(b, c) AND d",
            "SELECT a BETWEEN - substring(b from c) AND d",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for sql in [
            "SELECT a BETWEEN f(b) OVER () AND c",
            "SELECT a BETWEEN - f(b) OVER () AND c",
            "SELECT a BETWEEN b + f(1) OVER () AND c",
            "SELECT a BETWEEN b IS DISTINCT FROM f(a) OVER () AND c",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// BETWEEN is `%nonassoc` with `IN`, the LIKE family and `NOT_LA`, so
    /// one of them right after a whole BETWEEN (or a pattern) is the
    /// oracle's error at it; the upper bound must be there; a pending
    /// comparison is `%nonassoc` with the one after the BETWEEN.
    #[test]
    fn invalid_between_uses_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT a BETWEEN b AND", 22),
            ("SELECT a NOT BETWEEN b AND", 26),
            ("SELECT a BETWEEN b AND c AND AND", 29),
            ("SELECT a BETWEEN b AND c BETWEEN d AND e", 25),
            ("SELECT a BETWEEN b AND c between", 25),
            ("SELECT a BETWEEN b AND c between, 1", 25),
            ("SELECT a BETWEEN b AND c between AND d", 25),
            ("SELECT a NOT BETWEEN b AND c between", 29),
            ("SELECT a BETWEEN b AND c NOT BETWEEN d AND e", 25),
            ("SELECT a NOT BETWEEN b AND c NOT BETWEEN d AND e", 29),
            ("SELECT a BETWEEN b AND c LIKE d", 25),
            ("SELECT a BETWEEN b AND c LIKE", 25),
            ("SELECT a BETWEEN b AND c like, 1", 25),
            ("SELECT a BETWEEN b AND c LIKE d ESCAPE e", 25),
            ("SELECT a BETWEEN b AND c in", 25),
            ("SELECT a BETWEEN b AND c IN (d)", 25),
            ("SELECT a BETWEEN b AND c ESCAPE d", 32),
            ("SELECT a = b NOT BETWEEN SYMMETRIC c AND d = e", 43),
            ("SELECT a LIKE b BETWEEN c AND d", 16),
            ("SELECT a LIKE b ESCAPE c BETWEEN d AND e", 25),
            ("SELECT a LIKE b BETWEEN c AND d ESCAPE e", 16),
            ("SELECT a < b between", 20),
            ("SELECT a < b between c", 22),
            ("SELECT a < b between c and", 26),
        ] {
            syntax_at(sql, offset);
        }
    }

    #[test]
    fn between_with_windows_and_subqueries() {
        for sql in [
            "SELECT a between window w as ()",
            "SELECT a BETWEEN b AND c = ANY (SELECT d FROM t WINDOW w AS ())",
            "SELECT a BETWEEN b(f(c) OVER ()) AND c",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for (sql, offset) in [
            ("SELECT a BETWEEN b = ALL (c) AND d", 21),
            ("SELECT a BETWEEN b = all AND c", 21),
        ] {
            unsupported_at(sql, offset);
        }
    }

    /// `makeSimpleA_Expr(AEXPR_IN, name, $1, (Node *) list, @2)`: gram.y's
    /// scalar `IN` (`=`) and `NOT IN` (`<>`), the elements in a `List`.
    fn in_list(name: &str, lexpr: Node, items: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: AExprKind::AexprIn.into(),
            name: vec![wrap(node::Node::String(PgString {
                sval: name.to_owned(),
            }))],
            lexpr: Some(Box::new(lexpr)),
            rexpr: Some(Box::new(wrap(node::Node::List(List { items })))),
            location,
        })))
    }

    /// `makeA_Expr(AEXPR_OP_ANY or AEXPR_OP_ALL, subquery_Op, $1, $5, @2)`.
    fn sub_op(all: bool, names: &[&str], lexpr: Node, rexpr: Node, location: i32) -> Node {
        let kind = if all {
            AExprKind::AexprOpAll
        } else {
            AExprKind::AexprOpAny
        };
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: kind.into(),
            name: names
                .iter()
                .map(|s| {
                    wrap(node::Node::String(PgString {
                        sval: (*s).to_owned(),
                    }))
                })
                .collect(),
            lexpr: Some(Box::new(lexpr)),
            rexpr: Some(Box::new(rexpr)),
            location,
        })))
    }

    fn any(names: &[&str], lexpr: Node, rexpr: Node, location: i32) -> Node {
        sub_op(false, names, lexpr, rexpr, location)
    }

    fn all(names: &[&str], lexpr: Node, rexpr: Node, location: i32) -> Node {
        sub_op(true, names, lexpr, rexpr, location)
    }

    /// M2d-8: `a_expr [NOT_LA] IN_P '(' expr_list ')'` at `IN` (or the
    /// `NOT`), and `a_expr subquery_Op sub_type '(' a_expr ')'` at the
    /// operator's first token (`subquery_Op` is an operator token,
    /// `OPERATOR(...)`, `[NOT] LIKE` or `[NOT] ILIKE`; `SOME` is `ANY`).
    /// Each is built at its `)` over the operand on top, as a postfix form
    /// is: it chains (`a IN (b) IN (c)`, `a = ANY (b) = c`) and binds into
    /// what follows. Each tree is the one the oracle dumps (pg_query 6.1.1).
    #[test]
    fn in_and_any_trees_match_the_oracle_dump() {
        let c = |name: &str, at: i32| col(name, at);
        let int4_array = wrap(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(Box::new(sval("{1}", 16))),
            type_name: Some(TypeName {
                names: ["pg_catalog", "int4"]
                    .iter()
                    .map(|s| {
                        wrap(node::Node::String(PgString {
                            sval: (*s).to_owned(),
                        }))
                    })
                    .collect(),
                typemod: -1,
                array_bounds: vec![int_node(-1)],
                location: 23,
                ..TypeName::default()
            }),
            location: 21,
        })));
        for (sql, want) in [
            // The brief's check cases.
            (
                "SELECT a IN (1, 2)",
                in_list("=", c("a", 7), vec![int(1, 13), int(2, 16)], 9),
            ),
            (
                "SELECT a NOT IN (1)",
                in_list("<>", c("a", 7), vec![int(1, 17)], 9),
            ),
            ("SELECT a = ANY (b)", any(&["="], c("a", 7), c("b", 16), 9)),
            (
                "SELECT a < ALL ('{1}'::int[])",
                all(&["<"], c("a", 7), int4_array, 9),
            ),
            (
                "SELECT a LIKE ANY (b)",
                any(&["~~"], c("a", 7), c("b", 19), 9),
            ),
            (
                "SELECT a NOT ILIKE ALL (b)",
                all(&["!~~*"], c("a", 7), c("b", 24), 9),
            ),
            (
                "SELECT a OPERATOR(pg_catalog.=) SOME (b)",
                any(&["pg_catalog", "="], c("a", 7), c("b", 38), 9),
            ),
            // Every subquery_Op: MathOp, Op, `!=` as `<>`, OPERATOR(...),
            // the four LIKE forms.
            (
                "SELECT a NOT LIKE SOME (b)",
                any(&["!~~"], c("a", 7), c("b", 24), 9),
            ),
            (
                "SELECT a ILIKE ALL (b)",
                all(&["~~*"], c("a", 7), c("b", 20), 9),
            ),
            ("SELECT a + ANY (b)", any(&["+"], c("a", 7), c("b", 16), 9)),
            ("SELECT a ^ SOME (b)", any(&["^"], c("a", 7), c("b", 17), 9)),
            (
                "SELECT a || ANY (b)",
                any(&["||"], c("a", 7), c("b", 17), 9),
            ),
            (
                "SELECT a ->> ALL (b)",
                all(&["->>"], c("a", 7), c("b", 18), 9),
            ),
            ("SELECT a ~ ANY (b)", any(&["~"], c("a", 7), c("b", 16), 9)),
            (
                "SELECT a != ALL (b)",
                all(&["<>"], c("a", 7), c("b", 17), 9),
            ),
            (
                "SELECT a operator(pg_catalog.~~) all (b)",
                all(&["pg_catalog", "~~"], c("a", 7), c("b", 38), 9),
            ),
            // The operand is an a_expr in parentheses that make no node.
            (
                "SELECT a = ANY (- b)",
                any(&["="], c("a", 7), op("-", None, c("b", 18), 16), 9),
            ),
            (
                "SELECT a = ANY ((b))",
                any(&["="], c("a", 7), c("b", 17), 9),
            ),
            // Each element is an a_expr; a parenthesis around one makes no
            // node, and `values` is a column unless `(` follows it.
            (
                "SELECT a IN (b + c)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![bin("+", c("b", 13), c("c", 17), 15)],
                    9,
                ),
            ),
            (
                "SELECT a IN ((1))",
                in_list("=", c("a", 7), vec![int(1, 14)], 9),
            ),
            (
                "SELECT a IN ((1), 2)",
                in_list("=", c("a", 7), vec![int(1, 14), int(2, 18)], 9),
            ),
            (
                "SELECT a IN (values)",
                in_list("=", c("a", 7), vec![c("values", 13)], 9),
            ),
            (
                "SELECT a IN ((values))",
                in_list("=", c("a", 7), vec![c("values", 14)], 9),
            ),
            (
                "SELECT a IN (values.x)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![wrap(node::Node::ColumnRef(ColumnRef {
                        fields: ["values", "x"]
                            .iter()
                            .map(|s| {
                                wrap(node::Node::String(PgString {
                                    sval: (*s).to_owned(),
                                }))
                            })
                            .collect(),
                        location: 13,
                    }))],
                    9,
                ),
            ),
            (
                "SELECT a IN (NOT b, - c)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![not(c("b", 17), 13), op("-", None, c("c", 22), 20)],
                    9,
                ),
            ),
            (
                "SELECT a IN (b BETWEEN c AND d, e)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![btw(c("b", 13), c("c", 23), c("d", 29), 15), c("e", 32)],
                    9,
                ),
            ),
            (
                "SELECT a IN (b LIKE c ESCAPE d)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![like_escape_tree(c("b", 13), c("c", 20), c("d", 29), 15)],
                    9,
                ),
            ),
            // Built at its `)`, over the operand on top: it chains.
            (
                "SELECT a = ANY (b) = c",
                bin("=", any(&["="], c("a", 7), c("b", 16), 9), c("c", 21), 19),
            ),
            (
                "SELECT a IN (b) IN (c)",
                in_list(
                    "=",
                    in_list("=", c("a", 7), vec![c("b", 13)], 9),
                    vec![c("c", 20)],
                    16,
                ),
            ),
            (
                "SELECT a IN (b) NOT IN (c)",
                in_list(
                    "<>",
                    in_list("=", c("a", 7), vec![c("b", 13)], 9),
                    vec![c("c", 24)],
                    16,
                ),
            ),
            (
                "SELECT a IN (b) = c",
                bin(
                    "=",
                    in_list("=", c("a", 7), vec![c("b", 13)], 9),
                    c("c", 18),
                    16,
                ),
            ),
            (
                "SELECT a IN (b) LIKE c",
                like(in_list("=", c("a", 7), vec![c("b", 13)], 9), c("c", 21), 16),
            ),
            (
                "SELECT a + ANY (b) * c",
                bin("*", any(&["+"], c("a", 7), c("b", 16), 9), c("c", 21), 19),
            ),
            (
                "SELECT a OPERATOR(=) ANY (b) OPERATOR(=) c",
                qop(
                    &["="],
                    Some(any(&["="], c("a", 7), c("b", 26), 9)),
                    c("c", 41),
                    29,
                ),
            ),
            (
                "SELECT a NOT IN (b) IS NULL",
                null_test(
                    in_list("<>", c("a", 7), vec![c("b", 17)], 9),
                    NullTestType::IsNull,
                    20,
                ),
            ),
            (
                "SELECT a = ANY (b) ISNULL",
                null_test(
                    any(&["="], c("a", 7), c("b", 16), 9),
                    NullTestType::IsNull,
                    19,
                ),
            ),
            (
                "SELECT a = ANY (b) BETWEEN c AND d",
                btw(
                    any(&["="], c("a", 7), c("b", 16), 9),
                    c("c", 27),
                    c("d", 33),
                    19,
                ),
            ),
            (
                "SELECT a IN (b) AND c IN (d)",
                and(
                    vec![
                        in_list("=", c("a", 7), vec![c("b", 13)], 9),
                        in_list("=", c("c", 20), vec![c("d", 26)], 22),
                    ],
                    16,
                ),
            ),
            // `::` casts the whole form (`a_expr TYPECAST Typename`).
            (
                "SELECT a IN (b)::int",
                int4_cast(in_list("=", c("a", 7), vec![c("b", 13)], 9), 17, 15),
            ),
            (
                "SELECT x = a IN (b)::int",
                bin(
                    "=",
                    c("x", 7),
                    int4_cast(in_list("=", c("a", 11), vec![c("b", 17)], 13), 21, 19),
                    9,
                ),
            ),
            // Before it, what binds tighter reduces (`+`, UMINUS, a postfix
            // form, LIKE before `=`); what binds less tightly waits (NOT).
            (
                "SELECT NOT a IN (b)",
                not(in_list("=", c("a", 11), vec![c("b", 17)], 13), 7),
            ),
            (
                "SELECT x + a IN (b)",
                in_list(
                    "=",
                    bin("+", c("x", 7), c("a", 11), 9),
                    vec![c("b", 17)],
                    13,
                ),
            ),
            (
                "SELECT - a IN (b)",
                in_list("=", op("-", None, c("a", 9), 7), vec![c("b", 15)], 11),
            ),
            (
                "SELECT a IS NULL IN (b)",
                in_list(
                    "=",
                    null_test(c("a", 7), NullTestType::IsNull, 9),
                    vec![c("b", 21)],
                    17,
                ),
            ),
            (
                "SELECT x LIKE a = ANY (b)",
                any(&["="], like(c("x", 7), c("a", 14), 9), c("b", 23), 16),
            ),
            (
                "SELECT a BETWEEN b AND c = ANY (d)",
                any(
                    &["="],
                    btw(c("a", 7), c("b", 17), c("c", 23), 9),
                    c("d", 32),
                    25,
                ),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
        // A 10^5-element list is one flat List, built in linear time.
        let long = format!("SELECT a IN (1{})", ", 1".repeat(99_999));
        let Ok(Node {
            node: Some(node::Node::AExpr(expr)),
        }) = value(&long)
        else {
            panic!("the long IN list is no A_Expr");
        };
        let Some(node::Node::List(list)) = expr.rexpr.and_then(|r| r.node) else {
            panic!("the long IN list has no List");
        };
        assert_eq!((expr.location, list.items.len()), (9, 100_000));
    }

    /// `like_escape` under a LIKE: `a LIKE like_escape(b, c)` at `location`.
    fn like_escape_tree(lexpr: Node, pattern: Node, escape: Node, location: i32) -> Node {
        like(
            lexpr,
            escape_call("like_escape", vec![pattern, escape], location),
            location,
        )
    }

    fn int_node(ival: i32) -> Node {
        wrap(node::Node::Integer(Integer { ival }))
    }

    /// IN is a `BARE_LABEL` keyword: with nothing pending and the target
    /// ending after it, it is the label (the oracle names the target `in`
    /// in `SELECT a IN`, `SELECT a IN, b` and `SELECT a + b IN`), as `ANY`,
    /// `SOME` and `ALL` are after an operand. After a whole IN or ANY form
    /// the target's label rules apply as after any operand.
    #[test]
    fn in_and_any_after_a_whole_target_are_its_label() {
        for (sql, name) in [
            ("SELECT a IN", "in"),
            ("SELECT a in;", "in"),
            ("SELECT a IN, b", "in"),
            ("SELECT a + b IN", "in"),
            ("SELECT a any", "any"),
            ("SELECT a + b any", "any"),
            ("SELECT a some", "some"),
            ("SELECT a all", "all"),
            ("SELECT a IN (b) c", "c"),
            ("SELECT a = ANY (b) c", "c"),
            ("SELECT a IN (b) is", "is"),
            ("SELECT a IN (b) AND", "and"),
            ("SELECT a LIKE ANY (b) ESCAPE", "escape"),
            ("SELECT a = ANY (b) ESCAPE", "escape"),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
        }
        assert_eq!(
            value("SELECT a + b IN"),
            Ok(bin("+", col("a", 7), col("b", 11), 9))
        );
    }

    /// The oracle rejects each one at the byte named.
    #[test]
    fn invalid_in_and_any_uses_are_syntax_errors() {
        for (sql, offset) in [
            // `(` must follow IN and sub_type, and an a_expr must follow it.
            ("SELECT a IN b", 12),
            ("SELECT a = ANY b", 15),
            ("SELECT a < b IN", 15),
            ("SELECT a < b in", 15),
            ("SELECT a NOT IN", 15),
            ("SELECT 1 like any", 17),
            ("SELECT (a IN)", 12),
            ("SELECT a = ANY", 14),
            ("SELECT a = any, b", 14),
            ("SELECT a LIKE ANY", 17),
            ("SELECT a NOT LIKE all", 21),
            ("SELECT a IN ()", 13),
            ("SELECT a = ANY ()", 16),
            ("SELECT a IN (,1)", 13),
            ("SELECT a IN (*)", 13),
            // An IN list is one or more a_exprs, an ANY operand one.
            ("SELECT a IN (1,)", 15),
            ("SELECT a = ANY (b, c)", 17),
            ("SELECT a = ANY ((b), c)", 19),
            // What may not follow an element: the end, `;`, `]`, a name, a
            // constant; and in a list no keyword is a label.
            ("SELECT a IN (1", 14),
            ("SELECT a IN (1;", 14),
            ("SELECT a IN (1]", 14),
            ("SELECT a IN (b c)", 15),
            ("SELECT a IN (1 'x')", 15),
            ("SELECT a = ANY (b c)", 18),
            ("SELECT a IN (b AND, c)", 18),
            ("SELECT a IN (b IS, c)", 17),
            ("SELECT a IN (b IN, c)", 17),
            ("SELECT a IN (b LIKE, c)", 19),
            ("SELECT a IN (b BETWEEN c, d)", 24),
            ("SELECT a IN (b BETWEEN c)", 24),
            // A whole form is no c_expr: no indirection after it.
            ("SELECT a IN (b)[1]", 15),
            ("SELECT a IN (b).c", 15),
            ("SELECT a = ANY (b)[1]", 18),
            // `%nonassoc`: IN is in LIKE's row, `=` in `<`'s.
            ("SELECT x LIKE a IN (b)", 16),
            ("SELECT a IN (b) LIKE c LIKE d", 23),
            ("SELECT x = a + ANY (b) = c", 23),
            ("SELECT a < b = ANY (c)", 13),
            // No subquery_Op: AND, IS DISTINCT FROM, SIMILAR TO.
            ("SELECT a AND ANY (b)", 13),
            ("SELECT a IS DISTINCT FROM ANY (b)", 26),
            // ANY, SOME and ALL start no a_expr (M2c hand-off 1).
            ("SELECT - ANY (b)", 9),
            ("SELECT (any)", 8),
        ] {
            syntax_at(sql, offset);
        }
    }

    #[test]
    fn subqueries_after_in_and_any_take_query_clauses() {
        for sql in [
            "SELECT a OPERATOR(=) ALL (VALUES (1) ORDER BY 1)",
            "SELECT a IN (VALUES (1) LIMIT 1)",
            "SELECT a IN (values (1), (2) UNION SELECT 1)",
            "SELECT a IN ((values (1)) UNION SELECT 1)",
            "SELECT a IN (TABLE t FOR UPDATE)",
            "SELECT a IN (((SELECT 1)) UNION (SELECT 2))",
            "SELECT a IN ((SELECT 1) UNION (SELECT 2))",
            "SELECT a IN (SELECT 1 FROM t WINDOW w AS ())",
            "SELECT a = ANY ((SELECT 1 UNION SELECT 2))",
            "SELECT a IN (1, (SELECT 1 FROM t WINDOW w AS ()))",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    #[test]
    fn in_and_any_with_windows() {
        for sql in [
            "SELECT a in window w as ()",
            "SELECT a IN (f(a) OVER ())",
            "SELECT a = ANY ((b, f(c) OVER ()))",
            "SELECT 1 + any(f(b) OVER ())",
            "SELECT a IN (b) COLLATE \"C\" + f(a) OVER ()",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for (sql, offset) in [
            ("SELECT a SIMILAR TO ALL (b)", 20),
            ("SELECT a AND ALL (b)", 13),
            ("SELECT a IN ((values) (1))", 22),
        ] {
            unsupported_at(sql, offset);
        }
        // `values` here is a column, a col_name keyword: no `func_name`, so
        // the oracle rejects the `(` (parser/expr.rs, report to83i4).
        syntax_at("SELECT a IN (1, values (1))", 23);
    }

    /// `makeNode(CollateClause)`: `arg`, `collname` (one `String` a name),
    /// `location` at the `COLLATE`.
    fn collate(arg: Node, names: &[&str], location: i32) -> Node {
        wrap(node::Node::CollateClause(Box::new(CollateClause {
            arg: Some(Box::new(arg)),
            collname: names
                .iter()
                .map(|name| {
                    wrap(node::Node::String(PgString {
                        sval: (*name).to_owned(),
                    }))
                })
                .collect(),
            location,
        })))
    }

    /// `makeFuncCall(SystemFuncName("timezone"), args, COERCE_SQL_SYNTAX,
    /// location)`.
    fn timezone(args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::FuncCall(Box::new(FuncCall {
            funcname: ["pg_catalog", "timezone"]
                .iter()
                .map(|s| {
                    wrap(node::Node::String(PgString {
                        sval: (*s).to_owned(),
                    }))
                })
                .collect(),
            args,
            funcformat: CoercionForm::CoerceSqlSyntax.into(),
            location,
            ..FuncCall::default()
        })))
    }

    /// `a AT TIME ZONE zone` at the `AT`: the zone is the first argument.
    fn at_tz(arg: Node, zone: Node, location: i32) -> Node {
        timezone(vec![zone, arg], location)
    }

    /// `a AT LOCAL`: one argument, at -1.
    fn at_local(arg: Node) -> Node {
        timezone(vec![arg], -1)
    }

    /// M2d-9: `a_expr COLLATE any_name`, `a_expr AT TIME ZONE a_expr` and
    /// `a_expr AT LOCAL`, and how they mix, each tree as the oracle dumps
    /// it. `collname` is `any_name`'s values (`ColId`, then `attr_name`s,
    /// which take any keyword); `%left AT` is below `%left COLLATE`, both
    /// above `'^'` and below UMINUS and `::`.
    #[test]
    fn collate_and_at_trees_match_the_oracle_dump() {
        let c = |name: &str, at: i32| col(name, at);
        let null = NullTestType::IsNull;
        for (sql, want) in [
            ("SELECT a COLLATE \"C\"", collate(c("a", 7), &["C"], 9)),
            (
                "SELECT a COLLATE pg_catalog.\"default\"",
                collate(c("a", 7), &["pg_catalog", "default"], 9),
            ),
            // ColId: IDENT (downcased), unreserved and col_name keywords.
            ("SELECT a COLLATE Foo", collate(c("a", 7), &["foo"], 9)),
            ("SELECT a COLLATE abort", collate(c("a", 7), &["abort"], 9)),
            (
                "SELECT a COLLATE coalesce",
                collate(c("a", 7), &["coalesce"], 9),
            ),
            ("SELECT a COLLATE time", collate(c("a", 7), &["time"], 9)),
            ("SELECT a COLLATE nulls", collate(c("a", 7), &["nulls"], 9)),
            // attr_name is a ColLabel: any keyword.
            (
                "SELECT a COLLATE c.select",
                collate(c("a", 7), &["c", "select"], 9),
            ),
            (
                "SELECT a COLLATE c.left.e",
                collate(c("a", 7), &["c", "left", "e"], 9),
            ),
            ("SELECT a COLLATE c .d", collate(c("a", 7), &["c", "d"], 9)),
            (
                "SELECT a COLLATE \"C\".f",
                collate(c("a", 7), &["C", "f"], 9),
            ),
            // COLLATE binds tighter than every binary operator built, and
            // less tightly than a prefix minus and `::`.
            (
                "SELECT a + b COLLATE c",
                bin("+", c("a", 7), collate(c("b", 11), &["c"], 13), 9),
            ),
            (
                "SELECT a ^ b COLLATE c",
                bin("^", c("a", 7), collate(c("b", 11), &["c"], 13), 9),
            ),
            (
                "SELECT a::int COLLATE c",
                collate(int4_cast(c("a", 7), 10, 8), &["c"], 14),
            ),
            (
                "SELECT a COLLATE c::int",
                int4_cast(collate(c("a", 7), &["c"], 9), 20, 18),
            ),
            (
                "SELECT - a COLLATE c",
                collate(op("-", None, c("a", 9), 7), &["c"], 11),
            ),
            (
                "SELECT NOT a COLLATE c",
                not(collate(c("a", 11), &["c"], 13), 7),
            ),
            (
                "SELECT a COLLATE b COLLATE c",
                collate(collate(c("a", 7), &["b"], 9), &["c"], 19),
            ),
            // AT TIME ZONE: the zone first, at the AT; left associative.
            (
                "SELECT a AT TIME ZONE 'UTC'",
                at_tz(c("a", 7), sval("UTC", 22), 9),
            ),
            ("SELECT a AT LOCAL", at_local(c("a", 7))),
            (
                "SELECT a AT TIME ZONE b AT TIME ZONE c",
                at_tz(at_tz(c("a", 7), c("b", 22), 9), c("c", 37), 24),
            ),
            (
                "SELECT a AT TIME ZONE b + c",
                bin("+", at_tz(c("a", 7), c("b", 22), 9), c("c", 26), 24),
            ),
            (
                "SELECT a AT TIME ZONE b ^ c",
                bin("^", at_tz(c("a", 7), c("b", 22), 9), c("c", 26), 24),
            ),
            (
                "SELECT a ^ b AT TIME ZONE c",
                bin("^", c("a", 7), at_tz(c("b", 11), c("c", 26), 13), 9),
            ),
            (
                "SELECT a < b at time zone c",
                bin("<", c("a", 7), at_tz(c("b", 11), c("c", 26), 13), 9),
            ),
            (
                "SELECT - a AT TIME ZONE b",
                at_tz(op("-", None, c("a", 9), 7), c("b", 24), 11),
            ),
            (
                "SELECT a AT TIME ZONE - b",
                at_tz(c("a", 7), op("-", None, c("b", 24), 22), 9),
            ),
            (
                "SELECT a AT TIME ZONE NOT b + c",
                at_tz(c("a", 7), not(bin("+", c("b", 26), c("c", 30), 28), 22), 9),
            ),
            (
                "SELECT a AT TIME ZONE int '1'",
                at_tz(c("a", 7), int4_cast(sval("1", 26), 22, -1), 9),
            ),
            // COLLATE binds inside the zone; AT LOCAL is postfix at AT's
            // row, so a pending AT TIME ZONE reduces before it.
            (
                "SELECT a AT TIME ZONE b COLLATE c",
                at_tz(c("a", 7), collate(c("b", 22), &["c"], 24), 9),
            ),
            (
                "SELECT a COLLATE c AT TIME ZONE d",
                at_tz(collate(c("a", 7), &["c"], 9), c("d", 32), 19),
            ),
            (
                "SELECT a AT TIME ZONE b AT LOCAL",
                at_local(at_tz(c("a", 7), c("b", 22), 9)),
            ),
            ("SELECT a AT LOCAL AT LOCAL", at_local(at_local(c("a", 7)))),
            (
                "SELECT a AT LOCAL COLLATE c",
                collate(at_local(c("a", 7)), &["c"], 18),
            ),
            (
                "SELECT a COLLATE c AT LOCAL",
                at_local(collate(c("a", 7), &["c"], 9)),
            ),
            (
                "SELECT a + b AT LOCAL",
                bin("+", c("a", 7), at_local(c("b", 11)), 9),
            ),
            (
                "SELECT 1 + 2 at local",
                bin("+", int(1, 7), at_local(int(2, 11)), 9),
            ),
            ("SELECT - a AT LOCAL", at_local(op("-", None, c("a", 9), 7))),
            (
                "SELECT a AT LOCAL::int",
                int4_cast(at_local(c("a", 7)), 19, 17),
            ),
            // After a postfix form, an IN list and an ANY form; on
            // BETWEEN's upper bound (an a_expr) and in parentheses in its
            // lower bound; in a list element; in a LIKE's escape.
            (
                "SELECT a IS NULL COLLATE c",
                collate(null_test(c("a", 7), null, 9), &["c"], 17),
            ),
            (
                "SELECT a IS NULL AT TIME ZONE b",
                at_tz(null_test(c("a", 7), null, 9), c("b", 30), 17),
            ),
            (
                "SELECT a IN (b) AT LOCAL",
                at_local(in_list("=", c("a", 7), vec![c("b", 13)], 9)),
            ),
            (
                "SELECT a IN (b) COLLATE \"C\"",
                collate(in_list("=", c("a", 7), vec![c("b", 13)], 9), &["C"], 16),
            ),
            (
                "SELECT a = ANY (b) COLLATE c",
                collate(any(&["="], c("a", 7), c("b", 16), 9), &["c"], 19),
            ),
            (
                "SELECT a BETWEEN b AND c COLLATE d",
                btw(c("a", 7), c("b", 17), collate(c("c", 23), &["d"], 25), 9),
            ),
            (
                "SELECT a BETWEEN b AND c AT LOCAL",
                btw(c("a", 7), c("b", 17), at_local(c("c", 23)), 9),
            ),
            (
                "SELECT a BETWEEN (b COLLATE c) AND d",
                btw(c("a", 7), collate(c("b", 18), &["c"], 20), c("d", 35), 9),
            ),
            (
                "SELECT a IN (b COLLATE c, d AT LOCAL)",
                in_list(
                    "=",
                    c("a", 7),
                    vec![collate(c("b", 13), &["c"], 15), at_local(c("d", 26))],
                    9,
                ),
            ),
            (
                "SELECT a = ANY (b AT TIME ZONE c)",
                any(&["="], c("a", 7), at_tz(c("b", 16), c("c", 31), 18), 9),
            ),
            (
                "SELECT a LIKE b COLLATE c",
                like(c("a", 7), collate(c("b", 14), &["c"], 16), 9),
            ),
            (
                "SELECT a LIKE b ESCAPE c COLLATE d",
                like_escape_tree(c("a", 7), c("b", 14), collate(c("c", 23), &["d"], 25), 9),
            ),
            (
                "SELECT a COLLATE c LIKE b",
                like(collate(c("a", 7), &["c"], 9), c("b", 24), 19),
            ),
        ] {
            assert_eq!(value(sql), Ok(want), "{sql}");
        }
    }

    /// AT and COLLATE are `BARE_LABEL` keywords: with nothing pending and
    /// the target ending after the keyword, it is the target's label (the
    /// oracle names the target `at` in `SELECT 1 at`, `SELECT -1 at` and
    /// `SELECT a AT TIME ZONE b at`). `LOCAL`, `TIME` and `ZONE` are labels
    /// after an operand as any `BARE_LABEL` keyword is.
    #[test]
    fn collate_and_at_after_a_whole_target_are_its_label() {
        for (sql, name) in [
            ("SELECT 1 at", "at"),
            ("SELECT 1 AT;", "at"),
            ("SELECT 1 collate", "collate"),
            ("SELECT 1 at, 2", "at"),
            ("SELECT 1 collate, 2", "collate"),
            ("SELECT -1 at", "at"),
            ("SELECT -a collate", "collate"),
            ("SELECT (1 + 2) at", "at"),
            ("SELECT a COLLATE c at", "at"),
            ("SELECT a COLLATE c collate", "collate"),
            ("SELECT a AT LOCAL at", "at"),
            ("SELECT a AT LOCAL collate", "collate"),
            ("SELECT a AT TIME ZONE b at", "at"),
            ("SELECT a IS NULL at", "at"),
            ("SELECT a IS NULL collate", "collate"),
            ("SELECT a = ANY (b) at", "at"),
            ("SELECT a COLLATE c AS d", "d"),
            ("SELECT 1 local", "local"),
            ("SELECT 1 time", "time"),
            ("SELECT 1 zone", "zone"),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
        }
        assert_eq!(value("SELECT -1 at"), Ok(int(-1, 7)));
        assert_eq!(
            value("SELECT a AT TIME ZONE b at"),
            Ok(at_tz(col("a", 7), col("b", 22), 9))
        );
    }

    /// The oracle rejects each one at the byte named.
    #[test]
    fn invalid_collate_and_at_uses_are_syntax_errors() {
        for (sql, offset) in [
            // AT takes TIME ZONE or LOCAL.
            ("SELECT a AT TIME", 16),
            ("SELECT a AT TIME x", 17),
            ("SELECT a AT ZONE b", 12),
            ("SELECT a AT TIME ZONE", 21),
            ("SELECT 1 at x", 12),
            // COLLATE takes an any_name: a ColId, then `.` attr_name.
            ("SELECT a COLLATE 'x'", 17),
            ("SELECT 1 collate 1", 17),
            ("SELECT a COLLATE left", 17),
            ("SELECT a COLLATE select", 17),
            ("SELECT a COLLATE nulls first", 17),
            ("SELECT a COLLATE without time", 17),
            ("SELECT a COLLATE format json", 17),
            ("SELECT a COLLATE c.", 19),
            ("SELECT a COLLATE \"C\".*", 21),
            ("SELECT a COLLATE c.nulls first", 19),
            // A whole form is no c_expr: no indirection after it.
            ("SELECT a COLLATE \"C\"[1]", 20),
            ("SELECT a AT LOCAL[1]", 17),
            ("SELECT a AT LOCAL.b", 17),
            // With an operator pending, AT and COLLATE bind tighter and
            // take its right operand: no label, so the token after the
            // keyword is the error.
            ("SELECT 1 + 2 at", 15),
            ("SELECT 1 + 2 collate", 20),
            ("SELECT 1 + -2 at", 16),
            ("SELECT 1 ^ 2 collate", 20),
            ("SELECT a < b at", 15),
            ("SELECT ~ a at", 13),
            ("SELECT ~ a collate", 18),
            ("SELECT a || b collate", 21),
            ("SELECT a = b at", 15),
            ("SELECT a AND b at", 17),
            ("SELECT a AT TIME ZONE b collate", 31),
            ("SELECT a BETWEEN b AND c collate", 32),
            // No label outside a target.
            ("SELECT (1 at)", 12),
            ("SELECT (1 collate)", 17),
            ("SELECT (1 + 2 at)", 16),
            ("SELECT a IN (b at, c)", 17),
            ("SELECT a IN (b collate)", 22),
            ("SELECT a[1 collate]", 18),
            ("SELECT CAST(1 at AS int)", 17),
            // ANY starts no a_expr, and AT TIME ZONE is no subquery_Op.
            ("SELECT a AT TIME ZONE ANY (b)", 22),
        ] {
            syntax_at(sql, offset);
        }
    }

    /// The target's name, for `sql`'s first target.
    fn label(sql: &str) -> Result<String, Error> {
        let result = parse(sql)?;
        let stmt = result
            .protobuf
            .stmts
            .into_iter()
            .next()
            .expect("a statement");
        let Some(node::Node::SelectStmt(select)) = stmt.stmt.and_then(|s| s.node) else {
            panic!("{sql:?}: not a SELECT");
        };
        let Some(node::Node::ResTarget(target)) =
            select.target_list.into_iter().next().and_then(|t| t.node)
        else {
            panic!("{sql:?}: no target");
        };
        Ok(target.name)
    }

    /// A keyword that binds less tightly than every pending operator ends
    /// the expression, and may be its label: the oracle names the target
    /// `like` in `SELECT a || b like` (Op binds tighter than LIKE),
    /// `operator` in `SELECT a || b operator` (one level, left
    /// associative), `not` in `SELECT a < b not` and `escape` in
    /// `SELECT a < b escape`.
    #[test]
    fn keywords_that_bind_less_tightly_end_the_expression() {
        for (sql, name) in [
            ("SELECT a || b like", "like"),
            ("SELECT a || b operator", "operator"),
            ("SELECT ~ a like", "like"),
            ("SELECT a < b not", "not"),
            ("SELECT a < b escape", "escape"),
            ("SELECT a < b x", "x"),
            ("SELECT a < b as x", "x"),
        ] {
            assert_eq!(label(sql), Ok(name.to_owned()), "{sql}");
        }
        assert_eq!(
            value("SELECT a || b like"),
            Ok(bin("||", col("a", 7), col("b", 12), 9))
        );
    }

    /// Every position that takes an `a_expr` takes the operators: the
    /// oracle accepts `SELECT (1+2)`, `a[1+2]`, `a[1+2:3-1]`,
    /// `CAST(1+2 AS int)`, `1::numeric(1+2)`, `1::bit(1+2)`,
    /// `numeric(1+2) '1'` and `a(1+2) 'x'`, and rejects `1::char(1+2)` and
    /// `1::interval(1+2)` (an `Iconst`) at the `+`.
    #[test]
    fn every_a_expr_position_takes_operators() {
        for sql in [
            "SELECT (1+2)",
            "SELECT a[1+2]",
            "SELECT a[1+2:3-1]",
            "SELECT CAST(1+2 AS int)",
            "SELECT 1::numeric(1+2)",
            "SELECT 1::bit(1+2)",
            "SELECT numeric(1+2) '1'",
            "SELECT a(1+2) 'x'",
            "SELECT a.* * 2",
            "SELECT 1::int + 1",
            "SELECT 1 + a 'x'",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        assert_eq!(
            value("SELECT (1+2)"),
            Ok(bin("+", int(1, 8), int(2, 10), 9))
        );
        for (sql, offset) in [("SELECT 1::char(1+2)", 16), ("SELECT 1::interval(1+2)", 20)] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "{sql}: {result:?}"
            );
        }
    }

    fn syntax_at(sql: &str, offset: usize) {
        let result = parse(sql);
        assert!(
            matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
            "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
        );
    }

    fn unsupported_at(sql: &str, offset: usize) {
        let result = parse(sql);
        assert!(
            matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
            "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
        );
    }

    /// The oracle rejects each one at the byte named.
    #[test]
    fn invalid_operator_uses_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT 1 +", 10),
            ("SELECT -", 8),
            ("SELECT 1 + )", 11),
            ("SELECT 1 + *", 11),
            ("SELECT 1 * * 2", 11),
            ("SELECT 1 + and", 11),
            ("SELECT 1 + 2 'x'", 13),
            ("SELECT (1 + 2", 13),
            ("SELECT - any(array[1])", 9),
            ("SELECT 1 + 2 3", 13),
            // M2d-2: two comparisons at one %nonassoc level, at the second.
            ("SELECT a < b < c", 13),
            ("SELECT a = b = c", 13),
            ("SELECT a <= b > c", 14),
            ("SELECT a <> b != c", 14),
            ("SELECT a < b + c < d", 17),
            ("SELECT (a > b >= c)", 14),
            ("SELECT a[a = b = c]", 15),
            // The %nonassoc error comes before `subquery_Op sub_type`.
            ("SELECT a >= b >= ANY (c)", 14),
            ("SELECT a = b = any(c)", 13),
            // No postfix operators in PostgreSQL 17.
            ("SELECT a ~", 10),
            ("SELECT a !", 10),
            ("SELECT a || b ||", 16),
            ("SELECT ~", 8),
            ("SELECT ~ )", 9),
        ] {
            syntax_at(sql, offset);
        }
    }

    #[test]
    fn operators_with_windows_and_subqueries() {
        for sql in [
            "SELECT a < b in (SELECT c FROM t WINDOW w AS ())",
            "SELECT a < b not in (SELECT c FROM t WINDOW w AS ())",
            "SELECT a < b in (VALUES (c) EXCEPT SELECT 1)",
            "SELECT a = ANY (SELECT b FROM t WINDOW w AS ())",
            "SELECT a || some (TABLE b INTERSECT TABLE c)",
            "SELECT a < b not in ((SELECT c FROM t WINDOW w AS ()))",
            "SELECT - 1 in (SELECT b FROM t WINDOW w AS ())",
            "SELECT 1 + any(f(b) OVER ())",
            "SELECT 1 * some(f(b) OVER ())",
            "SELECT 1 - all(f(b) OVER ())",
            "SELECT 1 + f(b) OVER ()",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        unsupported_at("SELECT a < b operator", 13);
    }

    fn limit(sql: &str, max_depth: usize) -> Option<usize> {
        match parse_with_options(sql, ParserOptions { max_depth }) {
            Err(Error::RecursionLimit { offset, .. }) => Some(offset),
            Ok(_) => None,
            other => panic!("{sql} (max_depth {max_depth}): {other:?}"),
        }
    }

    /// An `A_Expr` is one node higher than its tallest operand, and a tree
    /// higher than `max_depth` is RecursionLimit at the operator that would
    /// make it so. A prefix operator also opens a nesting level.
    #[test]
    fn operator_height_is_bounded_by_max_depth() {
        assert_eq!(limit("SELECT 1 + 2", 0), Some(9));
        assert_eq!(limit("SELECT 1 + 2", 1), None);
        assert_eq!(limit("SELECT 1 + 2 + 3", 1), Some(13));
        assert_eq!(limit("SELECT 1 + 2 + 3", 2), None);
        // Siblings do not add up: `(1 * 2) + (3 * 4)` is two high.
        assert_eq!(limit("SELECT 1 * 2 + 3 * 4", 1), Some(13));
        assert_eq!(limit("SELECT 1 * 2 + 3 * 4", 2), None);
        // A cast under an operator: `+(::(1))` is two high.
        assert_eq!(limit("SELECT 1::a + 2", 1), Some(12));
        assert_eq!(limit("SELECT 1::a + 2", 2), None);
        // A prefix operator opens a level, and its A_Expr is one higher.
        assert_eq!(limit("SELECT -a", 0), Some(7));
        assert_eq!(limit("SELECT -a", 1), None);
        // A run of minus opens one level per SIGNS_PER_LEVEL (jtlkpl): the
        // second minus opens none, so the tree bound stops `- -a` at the
        // outer minus.
        assert_eq!(limit("SELECT - -a", 1), Some(7));
        assert_eq!(limit("SELECT - -a", 2), None);
        // A folded constant is no node: `- -1` is the constant, height 0,
        // and its run of two opens one level.
        assert_eq!(limit("SELECT - -1", 0), Some(7));
        assert_eq!(limit("SELECT - -1", 1), None);
        let run = |n: usize| format!("SELECT {}1", "- ".repeat(n));
        assert_eq!(limit(&run(SIGNS_PER_LEVEL), 1), None);
        assert_eq!(
            limit(&run(SIGNS_PER_LEVEL + 1), 1),
            Some(7 + 2 * SIGNS_PER_LEVEL)
        );
        assert_eq!(
            limit(&run(2 * SIGNS_PER_LEVEL + 1), 2),
            Some(7 + 4 * SIGNS_PER_LEVEL)
        );
        // A `-` that is not a prefix one ends the run: `1 - - 1` has one.
        assert_eq!(limit("SELECT 1 - - 1", 1), None);
        // So does any other prefix operator: `- ~ - 1` is three levels.
        assert_eq!(limit("SELECT - ~ - 1", 2), Some(11));
        assert_eq!(limit("SELECT - ~ - 1", 3), None);
        // `1 + (-a)`: the minus opens a level inside the operand, and the
        // tree is two high.
        assert_eq!(limit("SELECT 1 + -a", 1), Some(9));
        assert_eq!(limit("SELECT 1 + -a", 2), None);
        // M2d-2: a comparison or an Op is one node; a prefix Op opens a
        // level and is one node.
        assert_eq!(limit("SELECT a < b", 0), Some(9));
        assert_eq!(limit("SELECT a < b", 1), None);
        assert_eq!(limit("SELECT a || b || c", 1), Some(14));
        assert_eq!(limit("SELECT a || b || c", 2), None);
        assert_eq!(limit("SELECT ~ a", 0), Some(7));
        assert_eq!(limit("SELECT ~ a", 1), None);
        assert_eq!(limit("SELECT ~ ~ a", 1), Some(9));
        assert_eq!(limit("SELECT ~ ~ a", 2), None);
        // M2d-3: a prefix OPERATOR(...) opens a level, as `~` does; a
        // binary one is one node; each `ColId '.'` of its name opens a
        // level until the operator (right recursion in gram.y).
        assert_eq!(limit("SELECT OPERATOR(-) a", 0), Some(7));
        assert_eq!(limit("SELECT OPERATOR(-) a", 1), None);
        assert_eq!(limit("SELECT OPERATOR(-) OPERATOR(-) a", 1), Some(19));
        assert_eq!(limit("SELECT OPERATOR(-) OPERATOR(-) a", 2), None);
        assert_eq!(limit("SELECT a OPERATOR(+) b", 0), Some(9));
        assert_eq!(limit("SELECT a OPERATOR(+) b", 1), None);
        assert_eq!(limit("SELECT a OPERATOR(s.+) b", 0), Some(18));
        assert_eq!(limit("SELECT a OPERATOR(s.+) b", 1), None);
        assert_eq!(limit("SELECT a OPERATOR(s.t.+) b", 1), Some(20));
        assert_eq!(limit("SELECT a OPERATOR(s.t.+) b", 2), None);
        assert_eq!(limit("SELECT OPERATOR(s.-) a", 1), Some(16));
        assert_eq!(limit("SELECT OPERATOR(s.-) a", 2), None);
        // The name's levels close at the operator: they do not add up.
        assert_eq!(limit("SELECT a OPERATOR(s.+) b OPERATOR(s.+) c", 2), None);
        // M2d-4: a BoolExpr is one node higher than its tallest argument,
        // and a flattened argument adds none: `a AND b AND c` is one high,
        // `a AND (b AND c)` two. A prefix NOT opens a level and is one node.
        assert_eq!(limit("SELECT a AND b", 0), Some(9));
        assert_eq!(limit("SELECT a AND b", 1), None);
        assert_eq!(limit("SELECT a AND b AND c OR d", 1), Some(21));
        assert_eq!(limit("SELECT a AND b AND c OR d", 2), None);
        assert_eq!(limit("SELECT a AND b AND c", 1), None);
        assert_eq!(limit("SELECT (a AND b) AND c", 1), None);
        assert_eq!(limit("SELECT a AND (b AND c)", 1), Some(9));
        assert_eq!(limit("SELECT a AND (b AND c)", 2), None);
        // Appending a taller argument raises the flat node to one above it.
        assert_eq!(limit("SELECT a AND b AND c + d", 1), Some(15));
        assert_eq!(limit("SELECT a AND b AND c + d", 2), None);
        assert_eq!(limit("SELECT NOT a", 0), Some(7));
        assert_eq!(limit("SELECT NOT a", 1), None);
        assert_eq!(limit("SELECT NOT NOT a", 1), Some(11));
        assert_eq!(limit("SELECT NOT NOT a", 2), None);
        assert_eq!(limit("SELECT NOT between", 0), Some(7));
        // M2d-5: a postfix IS form is one node over its operand and opens
        // no level; IS NOT DOCUMENT and IS NOT NORMALIZED are two (a NOT
        // over the node). IS DISTINCT FROM is one node, like `=`.
        assert_eq!(limit("SELECT a IS NULL", 0), Some(9));
        assert_eq!(limit("SELECT a IS NULL", 1), None);
        assert_eq!(limit("SELECT a ISNULL ISNULL", 1), Some(16));
        assert_eq!(limit("SELECT a ISNULL ISNULL", 2), None);
        assert_eq!(limit("SELECT a IS TRUE IS NULL", 1), Some(17));
        assert_eq!(limit("SELECT a IS NOT DOCUMENT", 1), Some(9));
        assert_eq!(limit("SELECT a IS NOT DOCUMENT", 2), None);
        assert_eq!(limit("SELECT a IS NOT NFC NORMALIZED", 1), Some(9));
        assert_eq!(limit("SELECT a IS NOT NFC NORMALIZED", 2), None);
        assert_eq!(limit("SELECT a IS NFC NORMALIZED", 1), None);
        assert_eq!(limit("SELECT a IS DISTINCT FROM b", 0), Some(9));
        assert_eq!(limit("SELECT a IS DISTINCT FROM b", 1), None);
        assert_eq!(limit("SELECT a = b IS NULL", 1), Some(13));
        assert_eq!(limit("SELECT a = b IS NULL", 2), None);
        // A cast after a postfix form wraps it: `(a IS NULL)::t` is two.
        assert_eq!(limit("SELECT a IS NULL::t", 1), Some(16));
        assert_eq!(limit("SELECT a IS NULL::t", 2), None);
        // M2d-6: a pattern A_Expr is one node; the FuncCall under it
        // (`like_escape`, `similar_to_escape`) is one more, so an ESCAPE form
        // and every SIMILAR TO is two high. Both are at the operator.
        assert_eq!(limit("SELECT a LIKE b", 0), Some(9));
        assert_eq!(limit("SELECT a LIKE b", 1), None);
        assert_eq!(limit("SELECT a NOT ILIKE b", 1), None);
        assert_eq!(limit("SELECT a LIKE b ESCAPE c", 1), Some(9));
        assert_eq!(limit("SELECT a LIKE b ESCAPE c", 2), None);
        assert_eq!(limit("SELECT a SIMILAR TO b", 1), Some(9));
        assert_eq!(limit("SELECT a SIMILAR TO b", 2), None);
        assert_eq!(limit("SELECT a NOT SIMILAR TO b ESCAPE c", 1), Some(9));
        assert_eq!(limit("SELECT a NOT SIMILAR TO b ESCAPE c", 2), None);
        assert_eq!(limit("SELECT a || b LIKE c", 1), Some(14));
        assert_eq!(limit("SELECT a || b LIKE c", 2), None);
        // `a LIKE like_escape(b || c, d)`: the `||` is one, the FuncCall two,
        // the A_Expr three.
        assert_eq!(limit("SELECT a LIKE b || c ESCAPE d", 2), Some(9));
        assert_eq!(limit("SELECT a LIKE b || c ESCAPE d", 3), None);
        // M2d-7: a BETWEEN is two nodes (the A_Expr over the List of its
        // bounds), at BETWEEN (or its NOT), and opens no level. The List is
        // one higher than its taller bound, the A_Expr one higher than the
        // List or the left operand.
        assert_eq!(limit("SELECT a BETWEEN b AND c", 1), Some(9));
        assert_eq!(limit("SELECT a BETWEEN b AND c", 2), None);
        assert_eq!(limit("SELECT a NOT BETWEEN b AND c", 1), Some(9));
        assert_eq!(limit("SELECT a BETWEEN b + c AND d", 2), Some(9));
        assert_eq!(limit("SELECT a BETWEEN b + c AND d", 3), None);
        assert_eq!(limit("SELECT a BETWEEN b AND c + d", 2), Some(9));
        assert_eq!(limit("SELECT a BETWEEN b AND c + d", 3), None);
        assert_eq!(limit("SELECT a + b BETWEEN c AND d", 1), Some(13));
        assert_eq!(limit("SELECT a + b BETWEEN c AND d", 2), None);
        assert_eq!(limit("SELECT a BETWEEN b AND c AND d", 2), Some(25));
        assert_eq!(limit("SELECT a BETWEEN b AND c AND d", 3), None);
        // `a BETWEEN b AND NOT (c BETWEEN d AND e)`: the inner one is two,
        // the NOT three, the List four, the outer A_Expr five.
        let nested = "SELECT a BETWEEN b AND NOT c BETWEEN d AND e";
        assert_eq!(limit(nested, 4), Some(9));
        assert_eq!(limit(nested, 5), None);
        // M2d-8: an IN list opens a level at its `(`, closed at its `)`,
        // and is two nodes (the A_Expr over the List, one higher than its
        // tallest element); an ANY form opens one and is one node. Both
        // are at the IN (or its NOT) and the operator.
        assert_eq!(limit("SELECT a IN (b)", 0), Some(12));
        assert_eq!(limit("SELECT a IN (b)", 1), Some(9));
        assert_eq!(limit("SELECT a IN (b)", 2), None);
        assert_eq!(limit("SELECT a NOT IN (b, c + d)", 2), Some(9));
        assert_eq!(limit("SELECT a NOT IN (b, c + d)", 3), None);
        assert_eq!(limit("SELECT a + b IN (c)", 1), Some(13));
        assert_eq!(limit("SELECT a + b IN (c)", 2), None);
        assert_eq!(limit("SELECT a IN (b) IN (c)", 2), Some(16));
        assert_eq!(limit("SELECT a IN (b) IN (c)", 3), None);
        assert_eq!(limit("SELECT a IN ((b))", 1), Some(13));
        assert_eq!(limit("SELECT a IN ((b))", 2), None);
        assert_eq!(limit("SELECT a = ANY (b)", 0), Some(15));
        assert_eq!(limit("SELECT a = ANY (b)", 1), None);
        assert_eq!(limit("SELECT a = ANY (b + c)", 1), Some(9));
        assert_eq!(limit("SELECT a = ANY (b + c)", 2), None);
        assert_eq!(limit("SELECT a = ANY (a = ANY (b))", 1), Some(24));
        assert_eq!(limit("SELECT a = ANY (a = ANY (b))", 2), None);
        assert_eq!(limit("SELECT a LIKE ALL (b)", 0), Some(18));
        assert_eq!(limit("SELECT a OPERATOR(s.=) ANY (b)", 0), Some(18));
        // The levels close at the `)`: siblings do not add up.
        assert_eq!(limit("SELECT a = ANY (b) = ANY (c)", 1), Some(19));
        assert_eq!(limit("SELECT a = ANY (b) AND c = ANY (d)", 2), None);
        // A 10^5-element list is two high.
        let long = format!("SELECT a IN (1{})", ", 1".repeat(99_999));
        assert_eq!(limit(&long, 2), None);
        assert_eq!(limit(&long, 1), Some(9));
        // 5000 terms are one flat AND, one high, built without recursion.
        let chain = format!("SELECT a{}", " AND a".repeat(4999));
        assert_eq!(limit(&chain, 1), None);
        assert_eq!(limit(&chain, 0), Some(9));
        let Ok(Node {
            node: Some(node::Node::BoolExpr(expr)),
        }) = value(&chain)
        else {
            panic!("the AND chain is no BoolExpr");
        };
        assert_eq!(
            (expr.boolop(), expr.args.len(), expr.location),
            (BoolExprType::AndExpr, 5000, 9)
        );

        // M2d-9: a CollateClause and a timezone FuncCall are one node over
        // their operand (AT TIME ZONE over its taller one), at the COLLATE
        // or the AT; none opens a level (`- a COLLATE c` at 0 levels left
        // is the minus's limit, not COLLATE's).
        assert_eq!(limit("SELECT a COLLATE c", 0), Some(9));
        assert_eq!(limit("SELECT a COLLATE c", 1), None);
        assert_eq!(limit("SELECT a COLLATE c COLLATE d", 1), Some(19));
        assert_eq!(limit("SELECT a COLLATE c COLLATE d", 2), None);
        assert_eq!(limit("SELECT a COLLATE c.d.e", 1), None);
        assert_eq!(limit("SELECT a AT LOCAL", 0), Some(9));
        assert_eq!(limit("SELECT a AT LOCAL", 1), None);
        assert_eq!(limit("SELECT a AT TIME ZONE b", 0), Some(9));
        assert_eq!(limit("SELECT a AT TIME ZONE b", 1), None);
        assert_eq!(limit("SELECT a AT TIME ZONE b AT TIME ZONE c", 1), Some(24));
        assert_eq!(limit("SELECT a AT TIME ZONE b AT TIME ZONE c", 2), None);
        assert_eq!(limit("SELECT a AT TIME ZONE b COLLATE c", 1), Some(9));
        assert_eq!(limit("SELECT a AT TIME ZONE b COLLATE c", 2), None);
        assert_eq!(limit("SELECT a + b COLLATE c", 1), Some(9));
        assert_eq!(limit("SELECT - a COLLATE c", 0), Some(7));
        assert_eq!(limit("SELECT - a COLLATE c", 1), Some(11));
        assert_eq!(limit("SELECT - a COLLATE c", 2), None);

        // The default bound: 256 `+` (257 terms) parse and drop; the 257th
        // `+` is RecursionLimit at itself.
        let max = ParserOptions::default().max_depth;
        let chain = |terms: usize| format!("SELECT 1{}", " + 1".repeat(terms - 1));
        assert!(parse(&chain(max + 1)).is_ok());
        let result = parse(&chain(max + 2));
        assert_eq!(
            result.map(|_| ()),
            Err(Error::RecursionLimit {
                limit: max,
                offset: 7 + 4 * max + 2,
            })
        );
    }

    /// 256 KiB, the bound the other stack tests hold (parser/mod.rs,
    /// parser/typename.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_child`] parse one [`deep_sql`] case.
    const STACK_CASE: &str = "PG_PARSER_OPERATORS_STACK_CASE";

    /// The SQL of a deep case `"<shape> <n>"`:
    ///
    /// - `plus_chain`: `1 + 1 + ...`, `n` terms, a left-deep tree;
    /// - `minus_chain`: `- - ... 1`, `n` prefix minus (folded into the
    ///   constant, so one node, and one level per [`SIGNS_PER_LEVEL`]);
    /// - `minus_name_chain`: `- - ... a`, `n` A_Expr nodes;
    /// - `paren_plus`: `(1 + (1 + (...)))`, `n` levels, `n` nodes;
    /// - `minus_paren`: `-(-(...(1)))`, two levels per repeat;
    /// - `typmod_plus`: `1::a(1 + 1::a(1 + ...))`, a modifier holding an
    ///   operator over the next cast: one level and two nodes per repeat;
    /// - `subscript_minus`: `a[-a[-a[...]]]`, two levels and three nodes
    ///   per repeat;
    /// - `cast_expr_times`: `CAST(2 * CAST(2 * ... AS a) AS a)`;
    /// - `casts_plus_chain`: `1::a + 1::a + ...`, `n` terms;
    /// - `mixed_chain`: `1 + 2 * 3 ^ 4 - ...`, `n` repeats of `+ 2 * 3 ^ 4`
    ///   after `1`;
    /// - `times_minus_chain`: `a * -a * -a ...`, `n` terms;
    /// - `tilde_chain`: `~ ~ ... a`, `n` prefix Op, `n` levels and nodes;
    /// - `tilde_minus_chain`: `~ - ~ - ... 1`, `n` prefix operators;
    /// - `concat_chain`: `a || a || ...`, `n` terms, a left-deep tree;
    /// - `concat_tilde_chain`: `a || ~a || ~a ...`, `n` terms;
    /// - `paren_cmp`: `(a < (a < (...)))`, `n` levels, `n` nodes;
    /// - `qual_prefix_chain`: `OPERATOR(-) OPERATOR(-) ... a`, `n` prefix
    ///   qualified operators, `n` levels and nodes;
    /// - `qual_binary_chain`: `a OPERATOR(+) a OPERATOR(+) ...`, `n` terms;
    /// - `qual_name_parts`: `a OPERATOR(s.s. ... .+) a`, `n` schema parts,
    ///   `n` levels, one node;
    /// - `qual_paren`: `OPERATOR(s.-) (OPERATOR(s.-) (...a))`, two levels
    ///   per repeat, and one more for its part while it is read.
    /// - `and_chain`, `or_chain`: `a AND a AND ...`, `n` terms, one flat
    ///   BoolExpr, one high;
    /// - `and_not_chain`: `a AND NOT a AND NOT a ...`, `n` terms, two high;
    /// - `or_and_chain`: `a AND a OR a AND a OR ...`, `n` repeats of
    ///   `a AND a`, one flat OR over flat ANDs, two high;
    /// - `not_chain`: `NOT NOT ... a`, `n` prefix NOT, `n` levels and nodes;
    /// - `not_minus_chain`: `NOT - NOT - ... a`, `n` prefix operators;
    /// - `not_paren`: `NOT (NOT (...a))`, two levels per repeat;
    /// - `and_paren_left`: `(((a AND a) AND a) AND a)`, `n` levels, one
    ///   flat AND, one high;
    /// - `and_paren_right`: `(a AND (a AND (...a)))`, `n` levels, `n` nodes.
    /// - `is_null_chain`, `isnull_chain`: `a IS NULL IS NULL ...` and
    ///   `a ISNULL ISNULL ...`, `n` postfix forms, `n` nodes, no level;
    /// - `is_not_document_chain`: `a IS NOT DOCUMENT IS NOT DOCUMENT ...`,
    ///   `n` forms, two nodes each (a NOT over the XmlExpr);
    /// - `paren_is_null`: `((a IS NULL) IS NULL ...)`, `n` levels, `n` nodes;
    /// - `paren_distinct`: `(a IS DISTINCT FROM (a IS DISTINCT FROM (...a)))`,
    ///   `n` levels, `n` nodes;
    /// - `not_paren_is_null`: `NOT (NOT (... a IS NULL))`, two levels per
    ///   repeat;
    /// - `typmod_is_null`: `a IS NULL::t(a IS NULL::t(...a))`, a cast over a
    ///   postfix form whose modifier holds the next one: one level per
    ///   repeat, and the tree is one higher than the repeats.
    /// - `paren_like`: `(a LIKE (a LIKE (...a)))`, `n` levels, `n` nodes;
    /// - `paren_like_escape`: `(a LIKE (a LIKE (...a) ESCAPE a) ESCAPE a)`,
    ///   the next level in the pattern: one level and two nodes a repeat;
    /// - `paren_escape`: `(a LIKE a ESCAPE (a LIKE a ESCAPE (...a)))`, the
    ///   next level in the escape: one level and two nodes a repeat;
    /// - `paren_similar`: `(a SIMILAR TO (a SIMILAR TO (...a)))`, one level
    ///   and two nodes a repeat;
    /// - `like_not_escape_chain`: `a LIKE NOT a LIKE NOT ... a ESCAPE a
    ///   ESCAPE a ...`, `n` repeats on the explicit stack: each ESCAPE finds
    ///   its LIKE under a NOT. One level (the NOT) and three nodes a repeat.
    /// - `paren_between_lower`: `(a BETWEEN (a BETWEEN (...a) AND a) AND
    ///   a)`, the next level in the lower bound (M2d-7): one level and two
    ///   nodes a repeat;
    /// - `paren_between_upper`: `(a BETWEEN a AND (a BETWEEN a AND (...a)))`,
    ///   the next level in the upper bound: one level and two nodes a repeat;
    /// - `between_not_chain`: `a BETWEEN a AND NOT a BETWEEN a AND NOT ...
    ///   a`, `n` repeats on the explicit stack: one level (the NOT) and three
    ///   nodes a repeat;
    /// - `between_lower_minus_chain`: `a BETWEEN - - ... a AND a`, `n` prefix
    ///   minus in the lower bound, `n` levels and nodes.
    /// - `in_nest`: `a IN (a IN (...a))`, the next list in an element
    ///   (M2d-8): one level and two nodes (the A_Expr and its List) a
    ///   repeat, read on the explicit stack;
    /// - `any_nest`: `a = ANY (a = ANY (...a))`: one level and one node a
    ///   repeat;
    /// - `in_paren_nest`, `any_paren_nest`: `a IN ((a IN ((...a))))` and
    ///   `a = ANY ((...))`: the element in parentheses, two levels a repeat
    ///   (one recursion through `parse_paren_expr`);
    /// - `in_chain`, `any_chain`: `a IN (a) IN (a) ...` and
    ///   `a = ANY (a) = ANY (a) ...`, `n` forms over each other, one node
    ///   each (and the first IN's List);
    /// - `in_list`, `in_list_minus`: `a IN (1, 1, ...)` and
    ///   `a IN (-a, -a, ...)`, `n` elements in one flat List.
    /// - `collate_chain`, `at_local_chain`: `a COLLATE c COLLATE c ...` and
    ///   `a AT LOCAL AT LOCAL ...` (M2d-9), `n` postfix forms, `n` nodes,
    ///   no level;
    /// - `at_tz_chain`: `a AT TIME ZONE a AT TIME ZONE a ...`, `n` terms,
    ///   left associative, `n - 1` nodes;
    /// - `paren_collate`: `((a COLLATE c) COLLATE c ...)`, `n` levels, `n`
    ///   nodes;
    /// - `zone_paren_nest`: `a AT TIME ZONE (a AT TIME ZONE (...a))`, the
    ///   next level in the zone: `n` levels, `n` nodes;
    /// - `paren_zone_collate`: `(a AT TIME ZONE (...a) COLLATE c)`, the
    ///   next level in a collated zone: one level and two nodes a repeat;
    /// - `zone_not_chain`: `a AT TIME ZONE NOT a AT TIME ZONE NOT ... a`,
    ///   `n` repeats on the explicit stack: one level (the NOT) and two
    ///   nodes a repeat;
    /// - `typmod_collate`: `a COLLATE c::t(a COLLATE c::t(...a))`, a cast
    ///   over a CollateClause whose modifier holds the next one: one level
    ///   a repeat, as `typmod_is_null`.
    ///
    /// And `mix:<w1>,<w2>,... n` (M2d-10): `n` [`MIX_WRAPPERS`] nested
    /// inside each other, cycling through the list from the outside in
    /// ([`mix_sql`]).
    fn deep_sql(case: &str) -> String {
        let (shape, n) = case.split_once(' ').expect("case");
        let n: usize = n.parse().expect("n");
        if let Some(names) = shape.strip_prefix("mix:") {
            return format!("SELECT {}", mix_sql(names, n));
        }
        let nest = |open: &str, inner: &str, close: &str, repeats: usize| {
            format!("{}{inner}{}", open.repeat(repeats), close.repeat(repeats))
        };
        let body = match shape {
            "plus_chain" => format!("1{}", " + 1".repeat(n.saturating_sub(1))),
            "minus_chain" => format!("{}1", "- ".repeat(n)),
            "minus_name_chain" => format!("{}a", "- ".repeat(n)),
            "paren_plus" => nest("(1 + ", "1", ")", n),
            "minus_paren" => nest("-(", "1", ")", n / 2),
            "typmod_plus" => nest("1::a(1 + ", "1", ")", n),
            "subscript_minus" => nest("a[-", "1", "]", n / 2),
            "cast_expr_times" => nest("CAST(2 * ", "1", " AS a)", n),
            "casts_plus_chain" => format!("1::a{}", " + 1::a".repeat(n.saturating_sub(1))),
            "mixed_chain" => format!("1{}", " + 2 * 3 ^ 4".repeat(n)),
            "times_minus_chain" => format!("a{}", " * -a".repeat(n.saturating_sub(1))),
            "tilde_chain" => format!("{}a", "~ ".repeat(n)),
            "tilde_minus_chain" => format!(
                "{}{}1",
                "~ - ".repeat(n / 2),
                if n % 2 == 1 { "~ " } else { "" }
            ),
            "concat_chain" => format!("a{}", " || a".repeat(n.saturating_sub(1))),
            "concat_tilde_chain" => format!("a{}", " || ~a".repeat(n.saturating_sub(1))),
            "paren_cmp" => nest("(a < ", "a", ")", n),
            "qual_prefix_chain" => format!("{}a", "OPERATOR(-) ".repeat(n)),
            "qual_binary_chain" => format!("a{}", " OPERATOR(+) a".repeat(n.saturating_sub(1))),
            "qual_name_parts" => format!("a OPERATOR({}+) a", "s.".repeat(n)),
            "qual_paren" => nest("OPERATOR(s.-) (", "a", ")", n / 2),
            "and_chain" => format!("a{}", " AND a".repeat(n.saturating_sub(1))),
            "or_chain" => format!("a{}", " OR a".repeat(n.saturating_sub(1))),
            "and_not_chain" => format!("a{}", " AND NOT a".repeat(n.saturating_sub(1))),
            "or_and_chain" => format!("a AND a{}", " OR a AND a".repeat(n.saturating_sub(1))),
            "not_chain" => format!("{}a", "NOT ".repeat(n)),
            "not_minus_chain" => format!(
                "{}{}a",
                "NOT - ".repeat(n / 2),
                if n % 2 == 1 { "NOT " } else { "" }
            ),
            "not_paren" => nest("NOT (", "a", ")", n / 2),
            "and_paren_left" => nest("(", "a", " AND a)", n),
            "and_paren_right" => nest("(a AND ", "a", ")", n),
            "is_null_chain" => format!("a{}", " IS NULL".repeat(n)),
            "isnull_chain" => format!("a{}", " ISNULL".repeat(n)),
            "is_not_document_chain" => format!("a{}", " IS NOT DOCUMENT".repeat(n)),
            "paren_is_null" => nest("(", "a", " IS NULL)", n),
            "paren_distinct" => nest("(a IS DISTINCT FROM ", "a", ")", n),
            "not_paren_is_null" => nest("NOT (", "a IS NULL", ")", n / 2),
            "typmod_is_null" => nest("a IS NULL::t(", "a", ")", n),
            "paren_like" => nest("(a LIKE ", "a", ")", n),
            "paren_like_escape" => nest("(a LIKE ", "a", " ESCAPE a)", n),
            "paren_escape" => nest("(a LIKE a ESCAPE ", "a", ")", n),
            "paren_similar" => nest("(a SIMILAR TO ", "a", ")", n),
            "like_not_escape_chain" => {
                format!("{}a{}", "a LIKE NOT ".repeat(n), " ESCAPE a".repeat(n))
            }
            "paren_between_lower" => nest("(a BETWEEN ", "a", " AND a)", n),
            "paren_between_upper" => nest("(a BETWEEN a AND ", "a", ")", n),
            "between_not_chain" => format!("{}a", "a BETWEEN a AND NOT ".repeat(n)),
            "between_lower_minus_chain" => format!("a BETWEEN {}a AND a", "- ".repeat(n)),
            "in_nest" => nest("a IN (", "a", ")", n),
            "any_nest" => nest("a = ANY (", "a", ")", n),
            "in_paren_nest" => nest("a IN ((", "a", "))", n / 2),
            "any_paren_nest" => nest("a = ANY ((", "a", "))", n / 2),
            "in_chain" => format!("a{}", " IN (a)".repeat(n)),
            "any_chain" => format!("a{}", " = ANY (a)".repeat(n)),
            "in_list" => format!("a IN (1{})", ", 1".repeat(n.saturating_sub(1))),
            "in_list_minus" => format!("a IN (-a{})", ", -a".repeat(n.saturating_sub(1))),
            "collate_chain" => format!("a{}", " COLLATE c".repeat(n)),
            "at_local_chain" => format!("a{}", " AT LOCAL".repeat(n)),
            "at_tz_chain" => format!("a{}", " AT TIME ZONE a".repeat(n.saturating_sub(1))),
            "paren_collate" => nest("(", "a", " COLLATE c)", n),
            "zone_paren_nest" => nest("a AT TIME ZONE (", "a", ")", n),
            "paren_zone_collate" => nest("(a AT TIME ZONE ", "a", " COLLATE c)", n),
            "zone_not_chain" => format!("{}a", "a AT TIME ZONE NOT ".repeat(n)),
            "typmod_collate" => nest("a COLLATE c::t(", "a", ")", n),
            _ => panic!("shape {shape:?}"),
        };
        format!("SELECT {body}")
    }

    /// One level of nesting for the mix test: a name, its kind (the six
    /// kinds of ARCHITECTURE.md §3 invariant 2's "every mix") and the text
    /// before and after the inner expression. Each one's inner slot takes
    /// any a_expr, so every mix of them is valid SQL: the oracle accepts
    /// every pair at 1 to 5 levels and pg-parser gives the same tree
    /// (corpus/sql/m2d/nesting_mixes.sql holds 2 and 3 levels).
    const MIX_WRAPPERS: &[(&str, &str, &str, &str)] = &[
        ("paren", "paren", "(", ")"),
        ("subscript", "subscript", "a[", "]"),
        ("slice", "subscript", "a[1:", "]"),
        ("typmod", "cast", "1::t(", ")"),
        ("cast_fn", "cast", "CAST(", " AS t)"),
        ("cast", "cast", "", "::t"),
        ("literal", "typed-literal", "t(", ") 'x'"),
        ("neg", "prefix", "- ", ""),
        ("not", "prefix", "NOT ", ""),
        ("tilde", "prefix", "~ ", ""),
        ("qual_prefix", "prefix", "OPERATOR(s.-) ", ""),
        ("plus_left", "operator", "", " + 1"),
        ("plus_right", "operator", "1 + ", ""),
        ("times_right", "operator", "2 * ", ""),
        ("pow_left", "operator", "", " ^ 2"),
        ("and_left", "operator", "", " AND a"),
        ("and_right", "operator", "a AND ", ""),
        ("or_left", "operator", "", " OR a"),
        ("concat_right", "operator", "a || ", ""),
        ("qual_binary", "operator", "a OPERATOR(s.+) ", ""),
        ("zone", "operator", "a AT TIME ZONE ", ""),
        ("in_list", "operator", "a IN (", ")"),
        ("any", "operator", "a = ANY (", ")"),
        ("is_null", "operator", "", " IS NULL"),
        ("isnull", "operator", "", " ISNULL"),
        ("is_not_document", "operator", "", " IS NOT DOCUMENT"),
        ("collate", "operator", "", " COLLATE c"),
        ("at_local", "operator", "", " AT LOCAL"),
    ];

    /// `n` of the comma-separated [`MIX_WRAPPERS`] `names`, nested from the
    /// outside in, cycling through the list, around the column `a`:
    /// `mix_sql("neg,paren", 3)` is `- (- a)`.
    fn mix_sql(names: &str, n: usize) -> String {
        let wrappers: Vec<(&str, &str)> = names
            .split(',')
            .map(|name| {
                let (_, _, open, close) = MIX_WRAPPERS
                    .iter()
                    .find(|w| w.0 == name)
                    .unwrap_or_else(|| panic!("wrapper {name:?}"));
                (*open, *close)
            })
            .collect();
        let k = wrappers.len();
        let cycle_open: String = wrappers.iter().map(|w| w.0).collect();
        let cycle_close: String = wrappers.iter().rev().map(|w| w.1).collect();
        let (whole, rest) = (n / k, n % k);
        let mut sql = cycle_open.repeat(whole);
        sql.extend(wrappers[..rest].iter().map(|w| w.0));
        sql.push('a');
        sql.extend(wrappers[..rest].iter().rev().map(|w| w.1));
        sql.push_str(&cycle_close.repeat(whole));
        sql
    }

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set,
    /// parse that case on a [`SMALL_STACK`] thread, drop the tree there,
    /// and print the outcome. Without it (a normal test run) it does
    /// nothing.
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
    fn outcome_in_child(case: &str) -> String {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::operators::tests::stack_child",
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

    /// Every operator shape gives `Ok` at the bound and RecursionLimit past
    /// it, and RecursionLimit at 10^5, on a [`SMALL_STACK`] debug thread,
    /// never a stack overflow, with the tree dropped on that thread.
    #[test]
    fn deep_operators_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        // (shape, the largest n that parses).
        for (shape, at_bound) in [
            // 257 terms are 256 `+`, 256 high.
            ("plus_chain", max + 1),
            // 4096 minus are 256 levels (jtlkpl), one per SIGNS_PER_LEVEL.
            ("minus_chain", max * SIGNS_PER_LEVEL),
            // 256 minus are 256 nodes.
            ("minus_name_chain", max),
            // 256 levels, 256 nodes.
            ("paren_plus", max),
            // A repeat is a minus and a `(`: two levels, so 128 repeats.
            ("minus_paren", max),
            // A repeat is a `TypeCast` over an `A_Expr`: two nodes, so 128.
            ("typmod_plus", max / 2),
            // A repeat (`-` and `[`) is two levels and three nodes
            // (`A_Indirection`, `A_Indices`, the minus; the innermost minus
            // folds): r repeats are 3r - 1 high, so 85 are 254 and the tree
            // bound stops the 86th (257).
            ("subscript_minus", 2 * 85),
            // A repeat is a `TypeCast` over an `A_Expr`: two nodes.
            ("cast_expr_times", max / 2),
            // `::` and `+` per term: the first term is one high, each later
            // `+` adds one, so 256 terms are 256 high.
            ("casts_plus_chain", max),
            // A repeat adds one `+` level on the left spine.
            ("mixed_chain", max - 2),
            ("times_minus_chain", max),
            // M2d-2: 256 prefix Op are 256 levels and 256 nodes.
            ("tilde_chain", max),
            ("tilde_minus_chain", max),
            // 257 terms are 256 `||`, 256 high.
            ("concat_chain", max + 1),
            // Each `~a` is one high and reduces before the next `||`.
            ("concat_tilde_chain", max),
            ("paren_cmp", max),
            // M2d-3: 256 prefix OPERATOR(-) are 256 levels and nodes.
            ("qual_prefix_chain", max),
            // 257 terms are 256 OPERATOR(+), 256 high.
            ("qual_binary_chain", max + 1),
            // 256 schema parts are 256 levels.
            ("qual_name_parts", max),
            // A repeat is the operator and a `(`, two levels (its part's
            // level closes before the `(`), so 128 repeats.
            ("qual_paren", max),
            // M2d-4: 256 prefix NOT are 256 levels and 256 nodes.
            ("not_chain", max),
            ("not_minus_chain", max),
            // A repeat is a NOT and a `(`: two levels, so 128 repeats.
            ("not_paren", max),
            // 256 levels; the left AND flattens, so one node.
            ("and_paren_left", max),
            ("and_paren_right", max),
            // M2d-5: 256 postfix forms are 256 high; IS NOT DOCUMENT is two
            // nodes a form, so 128.
            ("is_null_chain", max),
            ("isnull_chain", max),
            ("is_not_document_chain", max / 2),
            ("paren_is_null", max),
            ("paren_distinct", max),
            // A repeat is a NOT and a `(`: two levels, so 128 repeats.
            ("not_paren_is_null", max),
            // n repeats are n levels and n + 1 high: the tree bound stops
            // the 256th.
            ("typmod_is_null", max - 1),
            // M2d-6: 256 levels, 256 nodes.
            ("paren_like", max),
            // Two nodes a level (the A_Expr and its FuncCall), so 128.
            ("paren_like_escape", max / 2),
            ("paren_escape", max / 2),
            ("paren_similar", max / 2),
            // Three nodes a repeat: 85 are 255 high, the 86th 258.
            ("like_not_escape_chain", 85),
            // M2d-7: two nodes a level (the A_Expr and its List), so 128.
            ("paren_between_lower", max / 2),
            ("paren_between_upper", max / 2),
            // Three nodes a repeat (the NOT, the List, the A_Expr): 85 are
            // 255 high, the 86th 258.
            ("between_not_chain", 85),
            // 255 minus are 255 nodes, the List 256; the A_Expr over it
            // is 257.
            ("between_lower_minus_chain", max - 2),
            // M2d-8: two nodes a level, so 128.
            ("in_nest", max / 2),
            // One level and one node a repeat.
            ("any_nest", max),
            // Two levels a repeat (the list's `(` and the element's), so
            // 128 repeats; two nodes or one a repeat.
            ("in_paren_nest", max),
            ("any_paren_nest", max),
            // n IN forms are n + 1 high (the first one's List), n ANY n.
            ("in_chain", max - 1),
            ("any_chain", max),
            // M2d-9: 256 postfix forms are 256 high.
            ("collate_chain", max),
            ("at_local_chain", max),
            // 257 terms are 256 AT TIME ZONE, 256 high.
            ("at_tz_chain", max + 1),
            // 256 levels, 256 nodes.
            ("paren_collate", max),
            ("zone_paren_nest", max),
            // Two nodes a level (the FuncCall and the CollateClause), so 128.
            ("paren_zone_collate", max / 2),
            // Two nodes a repeat (the NOT and the FuncCall), so 128.
            ("zone_not_chain", max / 2),
            // n repeats are n levels and n + 1 high, as typmod_is_null.
            ("typmod_collate", max - 1),
        ] {
            assert_eq!(
                outcome_in_child(&format!("{shape} {at_bound}")),
                "Ok",
                "{shape} x{at_bound}"
            );
            let past = if matches!(
                shape,
                "subscript_minus"
                    | "minus_paren"
                    | "qual_paren"
                    | "not_paren"
                    | "not_paren_is_null"
                    | "in_paren_nest"
                    | "any_paren_nest"
            ) {
                at_bound + 2
            } else {
                at_bound + 1
            };
            for n in [past, 100_000] {
                let outcome = outcome_in_child(&format!("{shape} {n}"));
                assert!(
                    outcome.starts_with("RecursionLimit { limit: 256,"),
                    "{shape} x{n}: {outcome}"
                );
            }
        }
        // The 10^5-term chain stops at its 257th `+`; the 10^5 minus chain
        // at its 4097th minus, the first of its 257th level.
        assert_eq!(
            outcome_in_child("plus_chain 100000"),
            limit_at(7 + 4 * max + 2)
        );
        assert_eq!(
            outcome_in_child("minus_chain 100000"),
            limit_at(7 + 2 * max * SIGNS_PER_LEVEL)
        );
        // The 10^5 prefix Op chain stops at its 257th `~`; the `||` chain
        // at its 257th `||`.
        assert_eq!(
            outcome_in_child("tilde_chain 100000"),
            limit_at(7 + 2 * max)
        );
        assert_eq!(
            outcome_in_child("concat_chain 100000"),
            limit_at(7 + 5 * max + 2)
        );
        // M2d-3: the 257th prefix OPERATOR(-), the 257th binary OPERATOR(+)
        // (its height), the 257th schema part.
        assert_eq!(
            outcome_in_child("qual_prefix_chain 100000"),
            limit_at(7 + 12 * max)
        );
        assert_eq!(
            outcome_in_child("qual_binary_chain 100000"),
            limit_at(7 + 1 + 14 * max + 1)
        );
        assert_eq!(
            outcome_in_child("qual_name_parts 100000"),
            limit_at(7 + 11 + 2 * max)
        );
        // M2d-4: the 257th prefix NOT.
        assert_eq!(outcome_in_child("not_chain 100000"), limit_at(7 + 4 * max));
        // M2d-5: the 257th IS NULL and the 257th ISNULL (their height).
        assert_eq!(
            outcome_in_child("is_null_chain 100000"),
            limit_at(7 + 2 + 8 * max)
        );
        assert_eq!(
            outcome_in_child("isnull_chain 100000"),
            limit_at(7 + 2 + 7 * max)
        );
        // M2d-9: the 257th COLLATE and the 257th AT TIME ZONE (their
        // height).
        assert_eq!(
            outcome_in_child("collate_chain 100000"),
            limit_at(7 + 2 + 10 * max)
        );
        assert_eq!(
            outcome_in_child("at_tz_chain 100000"),
            limit_at(7 + 2 + 15 * max)
        );
        // A flat AND or OR has no bound on its terms: 5000 and 10^5 terms
        // build iteratively, one or two high, and drop on the small stack.
        // M2d-8: the 257th `(` of an ANY nest; an IN list of 10^5 elements
        // is one flat List, two high (three with the minus).
        assert_eq!(
            outcome_in_child("any_nest 100000"),
            limit_at(7 + 9 * max + 8)
        );
        for shape in [
            "and_chain",
            "or_chain",
            "and_not_chain",
            "or_and_chain",
            "in_list",
            "in_list_minus",
        ] {
            for n in [5000, 100_000] {
                assert_eq!(
                    outcome_in_child(&format!("{shape} {n}")),
                    "Ok",
                    "{shape} x{n}"
                );
            }
        }
    }

    #[test]
    fn mixes_nest_as_documented() {
        assert_eq!(mix_sql("neg,paren", 3), "- (- a)");
        assert_eq!(mix_sql("neg,paren", 4), "- (- (a))");
        assert_eq!(mix_sql("cast,literal", 3), "t(a::t) 'x'::t");
        assert_eq!(mix_sql("plus_left,in_list,not", 4), "a IN (NOT a + 1) + 1");
        assert_eq!(mix_sql("paren", 0), "a");
        assert_eq!(deep_sql("mix:subscript,typmod 2"), "SELECT a[1::t(a)]");
    }

    /// Every mix of operator, prefix, paren, cast, subscript and
    /// typed-literal nesting (M2d-10, ARCHITECTURE.md §3 invariant 2):
    /// each pair of [`MIX_WRAPPERS`] (a wrapper with itself included),
    /// alternated, and the whole list cycled in both orders, nested
    /// `max_depth`, `max_depth + 1` and 10^5 times, gives `Ok` or
    /// RecursionLimit on a [`SMALL_STACK`] debug thread, in a child
    /// process, never a crash. Which of the two it gives depends on the
    /// tree: `a IS NULL AND a IS NULL AND ...` is one flat AND, so the
    /// test does not predict it, except that a wrapper repeated on its
    /// own 10^5 times is RecursionLimit unless it is a flat AND or OR.
    #[test]
    fn every_nesting_mix_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        let names: Vec<&str> = MIX_WRAPPERS.iter().map(|w| w.0).collect();
        let kinds = [
            "operator",
            "prefix",
            "paren",
            "cast",
            "subscript",
            "typed-literal",
        ];
        for kind in kinds {
            assert!(
                MIX_WRAPPERS.iter().any(|w| w.1 == kind),
                "no wrapper of kind {kind}"
            );
        }
        let mut mixes: Vec<String> = Vec::new();
        for (i, a) in names.iter().enumerate() {
            for b in &names[i..] {
                mixes.push(if a == b {
                    (*a).to_owned()
                } else {
                    format!("{a},{b}")
                });
            }
        }
        mixes.push(names.join(","));
        let reversed: Vec<&str> = names.iter().rev().copied().collect();
        mixes.push(reversed.join(","));
        let cases: Vec<(String, usize)> = mixes
            .iter()
            .flat_map(|m| [max, max + 1, 100_000].map(|n| (m.clone(), n)))
            .collect();
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let outcomes: Vec<(usize, String)> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    s.spawn(|| {
                        let mut out = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((mix, n)) = cases.get(i) else {
                                break out;
                            };
                            out.push((i, outcome_in_child(&format!("mix:{mix} {n}"))));
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("a mix worker panicked"))
                .collect()
        });
        assert_eq!(outcomes.len(), cases.len(), "every case ran");
        let limit = "RecursionLimit { limit: 256,";
        let flat = ["and_left", "and_right", "or_left"];
        let (mut ok, mut limited) = ([0usize; 3], [0usize; 3]);
        for (i, outcome) in &outcomes {
            let (mix, n) = &cases[*i];
            let at = [max, max + 1, 100_000]
                .iter()
                .position(|d| d == n)
                .expect("depth");
            if outcome == "Ok" {
                ok[at] += 1;
            } else if outcome.starts_with(limit) {
                limited[at] += 1;
            } else {
                panic!("mix:{mix} x{n}: {outcome} (want Ok or RecursionLimit)");
            }
            if *n == 100_000 && !mix.contains(',') {
                let want_ok = flat.contains(&mix.as_str());
                assert_eq!(outcome == "Ok", want_ok, "{mix} x{n}: {outcome}");
            }
        }
        println!(
            "{} mixes: Ok/RecursionLimit at {max}: {}/{}, at {}: {}/{}, at 10^5: {}/{}",
            mixes.len(),
            ok[0],
            limited[0],
            max + 1,
            ok[1],
            limited[1],
            ok[2],
            limited[2]
        );
        assert!(ok[0] > 0 && limited[2] > 0, "the bound is reached and held");
    }

    /// Regression test for report `6r5raf`: recasting an `IN (SELECT ...)` /
    /// `ANY (SELECT ...)` / `NOT IN (SELECT ...)` operand with a type modifier
    /// (`::t(...)`), alone or inside `OVERLAPS`, must never overflow a 256 KiB
    /// debug stack under default `max_depth = 256` (parse and drop).
    #[test]
    fn recast_subquery_and_overlaps_mixes_stay_within_256k_stack() {
        let shapes: &[(&str, &str, &str)] = &[
            ("in_select_recast", "a IN (SELECT 1)::t(", ")"),
            ("any_select_recast", "a = ANY (SELECT 1)::t(", ")"),
            ("not_in_select_recast", "a NOT IN (SELECT 1)::t(", ")"),
            (
                "overlaps_in_select_recast",
                "(1, 2) OVERLAPS (1, a IN (SELECT 1)::t(",
                "))",
            ),
        ];
        for &(name, open, close) in shapes {
            for n in [115usize, 116, 190, 191, 255, 256, 260, 1_000] {
                let sql = format!("SELECT {}1{}", open.repeat(n), close.repeat(n));
                let handle = std::thread::Builder::new()
                    .name(format!("{name}-{n}"))
                    .stack_size(SMALL_STACK)
                    .spawn(move || {
                        let res = crate::parse(&sql);
                        match &res {
                            Ok(_) | Err(Error::RecursionLimit { limit: 256, .. }) => {}
                            Err(other) => panic!("unexpected error on {name} x{n}: {other:?}"),
                        }
                        if n >= 260 {
                            assert!(
                                matches!(res, Err(Error::RecursionLimit { limit: 256, .. })),
                                "{name} x{n} must hit RecursionLimit"
                            );
                        }
                        drop(res);
                    })
                    .expect("spawn 256 KiB thread");
                handle
                    .join()
                    .unwrap_or_else(|e| panic!("{name} x{n} panicked on 256 KiB stack: {e:?}"));
            }
        }
    }
}
