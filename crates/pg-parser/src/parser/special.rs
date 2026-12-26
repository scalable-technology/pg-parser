//! Special expressions: gram.y's `case_expr` (third_party/postgresql/gram.y
//! line 16726, with `when_clause_list`, `when_clause`, `case_default` and
//! `case_arg`, lines 16739 to 16762), and the `func_expr_common_subexpr`
//! forms (line 15639) that are no SQL-syntax function of parser/sqlfunc.rs:
//! `COLLATION FOR (a_expr)` (line 15640), `COALESCE`, `NULLIF`, `GREATEST`
//! and `LEAST` (lines 15837 to 15858), `MERGE_ACTION()` (line 16035); the
//! SQL value functions `CURRENT_DATE`, `CURRENT_TIME [(p)]`,
//! `CURRENT_TIMESTAMP [(p)]`, `LOCALTIME [(p)]`, `LOCALTIMESTAMP [(p)]`,
//! `CURRENT_ROLE`, `CURRENT_USER`, `SESSION_USER`, `SYSTEM_USER`, `USER`,
//! `CURRENT_CATALOG` and `CURRENT_SCHEMA` (lines 15647 to 15710); and
//! c_expr's `GROUPING (expr_list)` (line 15475).
//!
//! Lane: M2e-4 (CASE: [`Parser::parse_case_expr`]) and M2e-5 (the other
//! forms). parser/expr.rs routes each start here ([`Parser::parse_c_expr`]):
//! `CASE`, a SQL value function with any token after it, `COLLATION FOR`,
//! and the col_name keywords `COALESCE`, `NULLIF`, `GREATEST`, `LEAST`,
//! `GROUPING` and `MERGE_ACTION` only before `(` (alone each is a column:
//! `SELECT coalesce`, `SELECT coalesce.a`).
//!
//! **The trees (M2e-5)**, as the oracle dumps them: `COALESCE` a
//! `CoalesceExpr`, `GREATEST` and `LEAST` a `MinMaxExpr` (`IS_GREATEST`,
//! `IS_LEAST`), `GROUPING` a `GroupingFunc`, `NULLIF` an `A_Expr`
//! `AEXPR_NULLIF` named `=` over its two arguments, `COLLATION FOR` the
//! call `pg_catalog.pg_collation_for` and `SYSTEM_USER` the call
//! `pg_catalog.system_user` (`COERCE_SQL_SYNTAX`), `MERGE_ACTION()` a
//! `MergeSupportFunc` of type `TEXTOID` (25), and every other value
//! function a `SQLValueFunction`: typmod -1, or the `Iconst` of
//! `CURRENT_TIME`, `CURRENT_TIMESTAMP`, `LOCALTIME` or `LOCALTIMESTAMP
//! '(' Iconst ')'`, kept as gram.y keeps it (`current_time(100)` is
//! accepted; parse analysis checks the range). Each is at its first
//! keyword. `CURRENT_SCHEMA` is a `type_function_name` too:
//! `current_schema()` is a call and `current_schema 'x'` a typed literal,
//! both read before this (parser/typename.rs).
//!
//! **What may follow.** Each is a `func_expr` (GROUPING a `c_expr`) with
//! no indirection: `.` and `[` after it are the oracle's syntax error, and
//! so is `(`, which no `a_expr` takes there (`SELECT coalesce(a)[1]`,
//! `SELECT current_date.a`, `SELECT user[1]`, `SELECT current_date(1)`,
//! `SELECT coalesce(a)(1)`, in every context). `::` casts it, and an
//! operator, a BETWEEN lower bound (a `b_expr`) included, takes it.
//!
//! **Depth, height and stack.** The `(` of a form with arguments opens one
//! nesting level ([`Parser::enter`]), closed at its `)`. Its node is one
//! higher than its tallest argument, and RecursionLimit at the `(` past
//! `max_depth`; a value function and `MERGE_ACTION()` are leaves (no
//! recursion). The arguments are a loop ([`Parser::parse_special_args`]):
//! one level is that frame and one [`Parser::parse_expr`], with the state
//! on the heap and the nodes built in frames off the recursion, as a CASE
//! level is.

use super::expr::{ends_expression, starts_no_expression};
use super::{internal, is_keyword, offset_i32, Parser, SELECT_CLAUSES};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AExpr, AExprKind, CaseExpr, CaseWhen, CoalesceExpr, CoercionForm, FuncCall, GroupingFunc,
    MergeSupportFunc, MinMaxExpr, MinMaxOp, Node, SqlValueFunction, SqlValueFunctionOp,
    String as PgString, Token as PgToken,
};
use crate::values::numbers::{self, ConstValue};

/// The keywords of `case_expr`. Each is reserved, and in an expression
/// gram.y has it only in `case_expr`, so where the next part of a CASE is
/// expected, one that is not that part is a syntax error at it (the oracle:
/// `SELECT CASE a END`, `SELECT CASE WHEN a END`, `SELECT CASE a THEN`,
/// `SELECT CASE a ELSE 1 END`, `... THEN 1 THEN`, `... ELSE 2 WHEN`).
const CASE_KEYWORDS: [PgToken; 4] = [PgToken::When, PgToken::Then, PgToken::Else, PgToken::EndP];

/// The operator keywords that are a target's label in parser/operators.rs
/// when the target ends right after them (`SELECT a AND`, `SELECT a IS`,
/// `SELECT a COLLATE`). Inside a CASE no label is possible, so such a
/// keyword is the operator, and the token after it, which ends a target,
/// starts nothing that may follow the operator: the oracle's syntax error
/// at that token (`SELECT CASE WHEN a AND, b` at `,`, `... a OR, b`,
/// `... a IS from`, `... a LIKE ;`, `... a ILIKE` at the end,
/// `... a SIMILAR from`, `... a BETWEEN ,`, `... a IN into`,
/// `... a COLLATE from`, `... a AT for`).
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

/// The keywords that may continue an `a_expr` and so may end a CASE part
/// in [`Parser::parse_expr`] without an error of their own: the
/// [`LABEL_OPERATORS`], `ISNULL`, `NOTNULL`, `OPERATOR` with no `(` and
/// `NOT_LA`, and the suffixes of forms not built yet (`OVER`, `FILTER` and
/// `WITHIN` after a call, `OVERLAPS` after a row). The oracle rejects every
/// other kwlist.h keyword at the keyword, after `a`, `(a)` and `1` in each
/// part (`SELECT CASE WHEN a <kw>`, `SELECT CASE a <kw>`,
/// `... THEN 1 <kw>`, `... ELSE 2 <kw>`, `SELECT CASE WHEN (a) <kw>`,
/// `SELECT CASE WHEN 1 <kw>`: 491 keywords, M2e-4), so by the correct
/// prefix property (parser/expr.rs) no keyword outside this list continues
/// an `a_expr` there.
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

/// The part of a `case_expr` the next `a_expr` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// `case_arg`, after `CASE`.
    Arg,
    /// A `when_clause`'s condition, after `WHEN`.
    When,
    /// A `when_clause`'s result, after `THEN`.
    Then,
    /// `case_default`, after `ELSE`.
    Else,
}

/// The `case_expr` [`Parser::parse_case_expr`] is reading. On the heap:
/// the frame that holds it is on the recursion.
struct Case {
    /// The byte offset of `CASE`: the CaseExpr's location.
    at: usize,
    arg: Option<Box<Node>>,
    /// The `CaseWhen` nodes read so far.
    args: Vec<Node>,
    /// The byte offset of the `WHEN` being read.
    when_at: usize,
    /// Its condition and the condition's height, once read.
    condition: Option<(Box<Node>, usize)>,
    defresult: Option<Box<Node>>,
    /// The height of the tallest child so far (an arg, a `CaseWhen`, the
    /// default).
    height: usize,
    /// What the next `a_expr` is.
    part: Part,
    /// `END` was read.
    done: bool,
    /// The error that ended the CASE, if any.
    error: Option<Error>,
}

/// The reader of a start of this module ([`Parser::special_start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// `CASE`.
    Case,
    /// A form with arguments ([`ArgsForm`]).
    Args,
    /// `MERGE_ACTION '(' ')'`.
    MergeAction,
    /// A SQL value function.
    ValueFunction,
}

/// A `func_expr_common_subexpr` form (or `GROUPING`) with arguments in
/// parentheses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArgsForm {
    /// `COALESCE '(' expr_list ')'`.
    Coalesce,
    /// `GREATEST '(' expr_list ')'`.
    Greatest,
    /// `LEAST '(' expr_list ')'`.
    Least,
    /// `GROUPING '(' expr_list ')'`.
    Grouping,
    /// `NULLIF '(' a_expr ',' a_expr ')'`.
    Nullif,
    /// `COLLATION FOR '(' a_expr ')'`.
    CollationFor,
}

impl ArgsForm {
    fn of(id: PgToken) -> Option<Self> {
        Some(match id {
            PgToken::Coalesce => ArgsForm::Coalesce,
            PgToken::Greatest => ArgsForm::Greatest,
            PgToken::Least => ArgsForm::Least,
            PgToken::Grouping => ArgsForm::Grouping,
            PgToken::Nullif => ArgsForm::Nullif,
            PgToken::Collation => ArgsForm::CollationFor,
            _ => return None,
        })
    }

    /// How many arguments the form takes: an `expr_list` one or more.
    fn arity(self) -> (usize, usize) {
        match self {
            ArgsForm::Nullif => (2, 2),
            ArgsForm::CollationFor => (1, 1),
            _ => (1, usize::MAX),
        }
    }
}

/// The form with arguments [`Parser::parse_special_args`] is reading. On
/// the heap: the frame that holds it is on the recursion.
struct Args {
    form: ArgsForm,
    /// The byte offset of the first keyword: the node's location.
    at: usize,
    /// The byte offset of the `(`: where its RecursionLimit is.
    open: usize,
    /// The arguments read so far.
    args: Vec<Node>,
    /// The height of the tallest argument.
    tallest: usize,
    /// The `)` was read.
    done: bool,
    /// The error that ended the form, if any.
    error: Option<Error>,
}

/// The `SQLValueFunction` op of a value function keyword, and the op of
/// its `'(' Iconst ')'` form if it has one. `SYSTEM_USER` is a call, not
/// a `SQLValueFunction` ([`Parser::parse_sql_value_function`]).
fn value_function_op(id: PgToken) -> Option<(SqlValueFunctionOp, Option<SqlValueFunctionOp>)> {
    use SqlValueFunctionOp as Op;
    Some(match id {
        PgToken::CurrentDate => (Op::SvfopCurrentDate, None),
        PgToken::CurrentTime => (Op::SvfopCurrentTime, Some(Op::SvfopCurrentTimeN)),
        PgToken::CurrentTimestamp => (Op::SvfopCurrentTimestamp, Some(Op::SvfopCurrentTimestampN)),
        PgToken::Localtime => (Op::SvfopLocaltime, Some(Op::SvfopLocaltimeN)),
        PgToken::Localtimestamp => (Op::SvfopLocaltimestamp, Some(Op::SvfopLocaltimestampN)),
        PgToken::CurrentRole => (Op::SvfopCurrentRole, None),
        PgToken::CurrentUser => (Op::SvfopCurrentUser, None),
        PgToken::SessionUser => (Op::SvfopSessionUser, None),
        PgToken::User => (Op::SvfopUser, None),
        PgToken::CurrentCatalog => (Op::SvfopCurrentCatalog, None),
        PgToken::CurrentSchema => (Op::SvfopCurrentSchema, None),
        _ => return None,
    })
}

/// `SystemFuncName(func)`: `pg_catalog.<func>`.
fn system_func_name(func: &str) -> Vec<Node> {
    ["pg_catalog", func]
        .into_iter()
        .map(|sval| Node {
            node: Some(node::Node::String(PgString {
                sval: sval.to_owned(),
            })),
        })
        .collect()
}

/// `makeFuncCall(SystemFuncName(func), args, COERCE_SQL_SYNTAX, location)`.
fn sql_syntax_call(func: &str, args: Vec<Node>, location: i32) -> node::Node {
    node::Node::FuncCall(Box::new(FuncCall {
        funcname: system_func_name(func),
        args,
        funcformat: CoercionForm::CoerceSqlSyntax.into(),
        location,
        ..FuncCall::default()
    }))
}

/// The node of the form `form` at `location` over `args`, as gram.y's
/// action makes it. Never inlined: a `Node` is 584 bytes, and this frame
/// is never on the recursion.
#[inline(never)]
fn args_node(form: ArgsForm, location: i32, args: Vec<Node>) -> Result<Box<Node>> {
    let node = match form {
        ArgsForm::Coalesce => node::Node::CoalesceExpr(Box::new(CoalesceExpr {
            args,
            location,
            ..CoalesceExpr::default()
        })),
        ArgsForm::Greatest | ArgsForm::Least => {
            let op = if form == ArgsForm::Greatest {
                MinMaxOp::IsGreatest
            } else {
                MinMaxOp::IsLeast
            };
            node::Node::MinMaxExpr(Box::new(MinMaxExpr {
                op: op.into(),
                args,
                location,
                ..MinMaxExpr::default()
            }))
        }
        ArgsForm::Grouping => node::Node::GroupingFunc(Box::new(GroupingFunc {
            args,
            location,
            ..GroupingFunc::default()
        })),
        // makeSimpleA_Expr(AEXPR_NULLIF, "=", $3, $5, @1)
        ArgsForm::Nullif => {
            let mut args = args.into_iter();
            let (Some(lexpr), Some(rexpr), None) = (args.next(), args.next(), args.next()) else {
                return Err(internal(
                    usize::try_from(location).unwrap_or_default(),
                    "NULLIF without two arguments",
                ));
            };
            node::Node::AExpr(Box::new(AExpr {
                kind: AExprKind::AexprNullif.into(),
                name: vec![Node {
                    node: Some(node::Node::String(PgString { sval: "=".into() })),
                }],
                lexpr: Some(Box::new(lexpr)),
                rexpr: Some(Box::new(rexpr)),
                location,
            }))
        }
        ArgsForm::CollationFor => sql_syntax_call("pg_collation_for", args, location),
    };
    Ok(Box::new(Node { node: Some(node) }))
}

impl Parser<'_> {
    /// The `case_expr`, `func_expr_common_subexpr` form or `GROUPING` at the
    /// cursor (`CASE`; `COALESCE`, `NULLIF`, `GREATEST`, `LEAST`, `GROUPING`
    /// or `MERGE_ACTION` before `(`; `COLLATION FOR`; a SQL value function).
    ///
    /// `CASE` is [`Parser::parse_case_expr`]'s, the forms with arguments
    /// [`Parser::parse_special_args`]'s, `MERGE_ACTION()`
    /// [`Parser::parse_merge_action`]'s and the SQL value functions
    /// [`Parser::parse_sql_value_function`]'s. This frame is on the
    /// recursion: it holds only the choice, which [`Parser::special_start`]
    /// makes.
    #[inline(never)]
    pub(super) fn parse_special_expr(&mut self) -> Result<Box<Node>> {
        match self.special_start() {
            Start::Case => self.parse_case_expr(),
            Start::Args => self.parse_special_args(),
            Start::MergeAction => self.parse_merge_action(),
            Start::ValueFunction => self.parse_sql_value_function(),
        }
    }

    /// Which reader of [`Parser::parse_special_expr`] the keyword at the
    /// cursor starts. parser/expr.rs routes only this module's starts
    /// here; anything else is a value function, which reports it.
    #[inline(never)]
    fn special_start(&self) -> Start {
        match self.peek().map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => match id {
                PgToken::Case => Start::Case,
                PgToken::MergeAction => Start::MergeAction,
                _ if ArgsForm::of(id).is_some() => Start::Args,
                _ => Start::ValueFunction,
            },
            _ => Start::ValueFunction,
        }
    }

    /// `CASE case_arg when_clause_list case_default END_P` at `CASE` (the
    /// cursor), then zero or more `:: Typename`. gram.y: `case_arg: a_expr
    /// | /*EMPTY*/`, `when_clause: WHEN a_expr THEN a_expr` (one or more),
    /// `case_default: ELSE a_expr | /*EMPTY*/`. The tree is a `CaseExpr` at
    /// `CASE` (`arg`, `args`, `defresult`), each `when_clause` a `CaseWhen`
    /// at its `WHEN` (`expr`, `result`), as the oracle dumps them.
    ///
    /// Each part is a whole `a_expr` ([`Parser::parse_expr`], with its own
    /// operator state: a BETWEEN lower bound or an IN list around the CASE
    /// does not reach into it). `WHEN`, `THEN`, `ELSE` and `END` are
    /// reserved and continue no `a_expr`, so the operators end at each of
    /// them (`SELECT CASE WHEN a AND b THEN 1 END`, `... a BETWEEN b AND c
    /// THEN ...`). A `case_expr` is a `c_expr` with no indirection: it is an
    /// operand of every operator, a BETWEEN lower bound included
    /// (`a BETWEEN CASE WHEN b THEN 1 END AND c`), a `::` after `END` casts
    /// it, and `.` and `[` there are the oracle's syntax error
    /// (`SELECT CASE WHEN a THEN 1 END[1]`; `(CASE ... END)[1]` is valid,
    /// read by parser/expr.rs).
    ///
    /// **Errors.** Each part is an `a_expr`, so a token that starts none
    /// ([`starts_no_expression`]: the end, `;`, `,`, `)`, `]`, `.`, `::`)
    /// where one is expected is a syntax error at it (`SELECT case`,
    /// `SELECT case.a`, `SELECT CASE WHEN .a`, `... THEN ]`). After a part,
    /// what [`Parser::case_error`] names is a syntax error; anything else
    /// may continue the part with grammar not built (a call's `(`), so it is
    /// Unsupported.
    ///
    /// **Depth.** The `CASE` opens one nesting level ([`Parser::enter`]),
    /// closed at its `END`, so nested CASEs are bounded as nested
    /// parentheses are. The `when_clause_list` is a loop, not a recursion.
    /// In [`Parser::height`] a `CaseWhen` is one more than the higher of its
    /// condition and result, and the `CaseExpr` one more than its tallest
    /// child (arg, `CaseWhen`, default): `CASE WHEN a THEN 1 END` is two
    /// high. Past `max_depth` either is [`Error::RecursionLimit`] at its
    /// `WHEN` or `CASE`. So a CASE nested in a condition or a result adds
    /// two to the height (its `CaseWhen` and itself), and the tree bound
    /// stops it at `max_depth / 2` levels; nested in the arg or the default
    /// it adds one, and `max_depth - 1` levels parse (the innermost is two
    /// high).
    ///
    /// **Stack.** One CASE level is this frame and one
    /// [`Parser::parse_expr`], with the loop of
    /// [`Parser::parse_typecasts`]: the state is on the heap, an error waits
    /// in it, and the work is in [`Parser::open_case`],
    /// [`Parser::case_step`], [`Parser::push_case_item`] and
    /// [`Parser::finish_case`], which are never on the recursion.
    #[inline(never)]
    fn parse_case_expr(&mut self) -> Result<Box<Node>> {
        let mut case = self.open_case();
        while self.case_step(&mut case) {
            let item = self.parse_expr();
            self.push_case_item(&mut case, item);
        }
        self.finish_case(&mut case)
    }

    /// `CASE` at the cursor: open its nesting level, move past it and past
    /// a `WHEN` right after it (no `case_arg`), and make the state.
    #[inline(never)]
    fn open_case(&mut self) -> Box<Case> {
        let mut case = Box::new(Case {
            at: self.sql.len(),
            arg: None,
            args: Vec::new(),
            when_at: 0,
            condition: None,
            defresult: None,
            height: 0,
            part: Part::Arg,
            done: false,
            error: None,
        });
        let Some(token) = self.peek() else {
            case.error = Some(super::internal(self.sql.len(), "no CASE at the cursor"));
            return case;
        };
        case.at = token.span.start;
        if let Err(e) = self.enter(token) {
            case.error = Some(e);
            return case;
        }
        self.bump();
        if let Some(when) = self.peek().filter(|t| is_keyword(t, PgToken::When)) {
            case.when_at = when.span.start;
            case.part = Part::When;
            self.bump();
        }
        case
    }

    /// Whether [`Parser::parse_case_expr`] parses the next part: false once
    /// `END` was read or an error waits. A token that starts no `a_expr` is
    /// the syntax error at it.
    #[inline(never)]
    fn case_step(&mut self, case: &mut Case) -> bool {
        if case.done || case.error.is_some() {
            return false;
        }
        let next = self.peek();
        if starts_no_expression(next) {
            case.error = Some(self.syntax(next));
            return false;
        }
        true
    }

    /// Add the part [`Parser::parse_expr`] returned, or keep its error.
    #[inline(never)]
    fn push_case_item(&mut self, case: &mut Case, item: Result<Box<Node>>) {
        let result = match item {
            Ok(expr) => self.case_item(case, expr),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            case.error = Some(e);
        }
    }

    /// Store `expr` (just parsed, so [`Parser::height`] is its height) as
    /// the current part, then read the keyword after it: `WHEN` after the
    /// arg, `THEN` after a condition, `WHEN`, `ELSE` or `END` after a
    /// result, `END` after the default.
    fn case_item(&mut self, case: &mut Case, expr: Box<Node>) -> Result<()> {
        let height = self.height;
        let next = self.peek();
        let at = |id| next.filter(|t| is_keyword(t, id));
        match case.part {
            Part::Arg => {
                case.arg = Some(expr);
                case.height = case.height.max(height);
                let Some(when) = at(PgToken::When) else {
                    return Err(self.case_error());
                };
                case.when_at = when.span.start;
                case.part = Part::When;
            }
            Part::When => {
                case.condition = Some((expr, height));
                if at(PgToken::Then).is_none() {
                    return Err(self.case_error());
                }
                case.part = Part::Then;
            }
            Part::Then => {
                let when = self.case_when(case, expr, height)?;
                case.args.push(when);
                if let Some(when) = at(PgToken::When) {
                    case.when_at = when.span.start;
                    case.part = Part::When;
                } else if at(PgToken::Else).is_some() {
                    case.part = Part::Else;
                } else if at(PgToken::EndP).is_some() {
                    case.done = true;
                } else {
                    return Err(self.case_error());
                }
            }
            Part::Else => {
                case.defresult = Some(expr);
                case.height = case.height.max(height);
                if at(PgToken::EndP).is_none() {
                    return Err(self.case_error());
                }
                case.done = true;
            }
        }
        self.bump();
        Ok(())
    }

    /// The `CaseWhen` of the condition waiting in `case` and `result` (of
    /// height `result_height`), at its `WHEN`: one higher than the higher
    /// of the two, which past `max_depth` is RecursionLimit at the `WHEN`.
    #[inline(never)]
    fn case_when(&self, case: &mut Case, result: Box<Node>, result_height: usize) -> Result<Node> {
        let Some((condition, condition_height)) = case.condition.take() else {
            return Err(super::internal(case.when_at, "a THEN with no WHEN"));
        };
        let height = self.case_height(condition_height.max(result_height) + 1, case.when_at)?;
        case.height = case.height.max(height);
        Ok(Node {
            node: Some(node::Node::CaseWhen(Box::new(CaseWhen {
                xpr: None,
                expr: Some(condition),
                result: Some(result),
                location: offset_i32(case.when_at)?,
            }))),
        })
    }

    /// The whole CASE once its `END` was read, or the error that ended it:
    /// close its level, build the `CaseExpr`, then read the `::` casts
    /// after it ([`Parser::parse_typecasts`], which rejects `.` and `[`
    /// after a node that takes no indirection).
    #[inline(never)]
    fn finish_case(&mut self, case: &mut Case) -> Result<Box<Node>> {
        if let Some(e) = case.error.take() {
            return Err(e);
        }
        self.leave();
        let height = self.case_height(case.height + 1, case.at)?;
        let node = Box::new(Node {
            node: Some(node::Node::CaseExpr(Box::new(CaseExpr {
                xpr: None,
                casetype: 0,
                casecollid: 0,
                arg: case.arg.take(),
                args: std::mem::take(&mut case.args),
                defresult: case.defresult.take(),
                location: offset_i32(case.at)?,
            }))),
        });
        self.height = height;
        self.parse_typecasts(node)
    }

    /// `height`, or RecursionLimit at byte `offset` past `max_depth` (as
    /// parser/operators.rs bounds an `A_Expr`).
    fn case_height(&self, height: usize, offset: usize) -> Result<usize> {
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset,
            });
        }
        Ok(height)
    }

    /// The error at the cursor, after a part of a CASE, where the keyword
    /// that must follow the part is not. The part's [`Parser::parse_expr`]
    /// ended there, so no operator built continues it. A syntax error at
    /// the token:
    ///
    /// - the end, `;`, `,`, `)` and `]`: each closes something the CASE
    ///   is inside, or nothing, and the CASE needs its `END` first
    ///   (`SELECT CASE WHEN a; ...`, `SELECT CASE WHEN a, b`,
    ///   `SELECT (case a)`, `SELECT case 'x'` at the end);
    /// - what [`ends_expression`] names, which no `a_expr` continues with
    ///   (`SELECT CASE WHEN a b`, `... a 1`, `... a B'1'`, `... a..b`);
    /// - a CASE keyword ([`CASE_KEYWORDS`]) that is not the one expected;
    /// - any other keyword but the [`CONTINUING_KEYWORDS`] (`SELECT case at
    ///   TIME ZONE a` at TIME, `SELECT case between SYMMETRIC a AND b`,
    ///   `SELECT CASE (k) ESCAPE b`).
    ///
    /// A [`LABEL_OPERATORS`] keyword that ended the part as a label is the
    /// syntax error at the token after it. Anything else is Unsupported.
    #[cold]
    #[inline(never)]
    fn case_error(&self) -> Error {
        let Some(token) = self.peek() else {
            return self.syntax(None);
        };
        if matches!(
            token.kind,
            TokenKind::Semicolon | TokenKind::Comma | TokenKind::RParen | TokenKind::RBracket
        ) || ends_expression(token)
            || CASE_KEYWORDS.iter().any(|&id| is_keyword(token, id))
        {
            return self.syntax(Some(token));
        }
        let next = self.tokens.get(self.pos + 1);
        let ends_target = next.is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || matches!(t.kind, TokenKind::Keyword { token: id, .. } if SELECT_CLAUSES.contains(&id))
        });
        if ends_target && LABEL_OPERATORS.iter().any(|&id| is_keyword(token, id)) {
            return self.syntax(next);
        }
        if let TokenKind::Keyword { token: id, .. } = token.kind {
            if !CONTINUING_KEYWORDS.contains(&id) {
                return self.syntax(Some(token));
            }
        }
        self.unsupported(token, "token in a CASE expression")
    }
}

impl Parser<'_> {
    /// `COALESCE`, `GREATEST`, `LEAST` or `GROUPING '(' expr_list ')'`,
    /// `NULLIF '(' a_expr ',' a_expr ')'` or `COLLATION FOR '(' a_expr
    /// ')'` at its first keyword (the cursor), then zero or more
    /// `:: Typename`. The node is [`args_node`]'s.
    ///
    /// Each argument is a whole `a_expr` ([`Parser::parse_expr`], with its
    /// own operator state). **Errors** (the oracle, each a syntax error at
    /// the token): after `COLLATION FOR` anything but `(`
    /// (`collation for a`, the end); where an argument is expected, a token
    /// that starts none ([`starts_no_expression`]: `coalesce()`,
    /// `coalesce(,a)`, `coalesce(a,)`, `coalesce(.a)`); after an argument
    /// what [`Parser::args_error`] names.
    ///
    /// **Depth and stack.** The `(` opens one nesting level, closed at its
    /// `)`; the node is one higher than its tallest argument, and past
    /// `max_depth` RecursionLimit at the `(`. One level is this frame and
    /// one [`Parser::parse_expr`]: the arguments are a loop, the state is
    /// on the heap, an error waits in it, and the work is in
    /// [`Parser::open_special_args`], [`Parser::args_step`],
    /// [`Parser::push_arg`] and [`Parser::finish_special_args`], which are
    /// never on the recursion.
    #[inline(never)]
    fn parse_special_args(&mut self) -> Result<Box<Node>> {
        let mut args = self.open_special_args();
        while self.args_step(&mut args) {
            let arg = self.parse_expr();
            self.push_arg(&mut args, arg);
        }
        self.finish_special_args(&mut args)
    }

    /// The form's keyword at the cursor: move past it (and `FOR`) and its
    /// `(`, open the level, and make the state.
    #[inline(never)]
    fn open_special_args(&mut self) -> Box<Args> {
        let mut args = Box::new(Args {
            form: ArgsForm::Coalesce,
            at: self.sql.len(),
            open: self.sql.len(),
            args: Vec::new(),
            tallest: 0,
            done: false,
            error: None,
        });
        if let Err(e) = self.open_args(&mut args) {
            args.error = Some(e);
        }
        args
    }

    /// [`Parser::open_special_args`], with `?`.
    fn open_args(&mut self, args: &mut Args) -> Result<()> {
        let keyword = self.peek();
        let form = match keyword.map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => ArgsForm::of(id),
            _ => None,
        };
        let (Some(keyword), Some(form)) = (keyword, form) else {
            return Err(internal(self.sql.len(), "no special form at the cursor"));
        };
        args.form = form;
        args.at = keyword.span.start;
        self.bump();
        // parser/expr.rs routes `COLLATION` here only before `FOR`.
        if form == ArgsForm::CollationFor {
            if !self.peek().is_some_and(|t| is_keyword(t, PgToken::For)) {
                return Err(internal(args.at, "COLLATION without FOR"));
            }
            self.bump();
        }
        let next = self.peek();
        let Some(open) = next.filter(|t| t.kind == TokenKind::LParen) else {
            return Err(self.syntax(next));
        };
        args.open = open.span.start;
        self.enter(open)?;
        self.bump();
        Ok(())
    }

    /// Whether [`Parser::parse_special_args`] parses the next argument:
    /// false once the `)` was read or an error waits. A token that starts
    /// no `a_expr` is the syntax error at it.
    #[inline(never)]
    fn args_step(&mut self, args: &mut Args) -> bool {
        if args.done || args.error.is_some() {
            return false;
        }
        let next = self.peek();
        if starts_no_expression(next) {
            args.error = Some(self.syntax(next));
            return false;
        }
        true
    }

    /// Add the argument [`Parser::parse_expr`] returned (its height is
    /// [`Parser::height`]), then read the `,` or the `)` after it; or keep
    /// the error.
    #[inline(never)]
    fn push_arg(&mut self, args: &mut Args, arg: Result<Box<Node>>) {
        let arg = match arg {
            Ok(arg) => arg,
            Err(e) => {
                args.error = Some(e);
                return;
            }
        };
        args.args.push(*arg);
        args.tallest = args.tallest.max(self.height);
        let (min, max) = args.form.arity();
        let n = args.args.len();
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma && n < max => self.bump(),
            Some(t) if t.kind == TokenKind::RParen && n >= min => {
                self.bump();
                self.leave();
                args.done = true;
            }
            token => args.error = Some(self.args_error(token)),
        }
    }

    /// The error at `token`, after an argument, where no `,` or `)` that
    /// the form takes is. The argument's [`Parser::parse_expr`] ended
    /// there, so no operator built continues it. A syntax error at the
    /// token (the oracle): the end; a `,` past the last argument
    /// (`nullif(a, b, c)`, `collation for (a, b)`) and a `)` before it
    /// (`nullif(a)`); `;` and `]` (`coalesce(a;`, `coalesce(a]`); what
    /// [`ends_expression`] names (`coalesce(a b)`, `nullif(a 1)`); `=>`
    /// and `:=`, which gram.y has only after a function argument's
    /// `param_name` (`coalesce(a => 1)`). Anything else may go on with the
    /// argument in grammar not built: Unsupported.
    #[cold]
    #[inline(never)]
    fn args_error(&self, token: Option<&Token>) -> Error {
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
                ) || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token inside parentheses"),
            None => self.syntax(None),
        }
    }

    /// The whole form once its `)` was read, or the error that ended it:
    /// the node, one higher than its tallest argument, and what follows it
    /// ([`Parser::after_special_function`]).
    #[inline(never)]
    fn finish_special_args(&mut self, args: &mut Args) -> Result<Box<Node>> {
        if let Some(e) = args.error.take() {
            return Err(e);
        }
        let height = args.tallest + 1;
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: args.open,
            });
        }
        let node = args_node(
            args.form,
            offset_i32(args.at)?,
            std::mem::take(&mut args.args),
        )?;
        self.height = height;
        self.after_special_function(node)
    }

    /// `MERGE_ACTION '(' ')'` at `MERGE_ACTION` (the cursor; parser/expr.rs
    /// routes it here only before `(`): a `MergeSupportFunc` of type
    /// `TEXTOID`, a leaf. Anything but `)` after the `(` is the oracle's
    /// syntax error at it (`merge_action(1)`, `merge_action(` at the end).
    #[inline(never)]
    fn parse_merge_action(&mut self) -> Result<Box<Node>> {
        let Some(keyword) = self.peek() else {
            return Err(internal(self.sql.len(), "no MERGE_ACTION at the cursor"));
        };
        let location = offset_i32(keyword.span.start)?;
        if !self
            .tokens
            .get(self.pos + 1)
            .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            return Err(internal(keyword.span.start, "MERGE_ACTION without '('"));
        }
        self.pos += 2;
        let next = self.peek();
        if !next.is_some_and(|t| t.kind == TokenKind::RParen) {
            return Err(self.syntax(next));
        }
        self.bump();
        let node = Box::new(Node {
            node: Some(node::Node::MergeSupportFunc(Box::new(MergeSupportFunc {
                // TEXTOID
                msftype: 25,
                location,
                ..MergeSupportFunc::default()
            }))),
        });
        self.height = 0;
        self.after_special_function(node)
    }

    /// The SQL value function at the cursor, a leaf: `SYSTEM_USER` is the
    /// call `pg_catalog.system_user()` (`COERCE_SQL_SYNTAX`), any other a
    /// `SQLValueFunction` ([`value_function_op`]) with typmod -1, or with
    /// the `Iconst` of `'(' Iconst ')'` after `CURRENT_TIME`,
    /// `CURRENT_TIMESTAMP`, `LOCALTIME` or `LOCALTIMESTAMP`. In that form a
    /// token that is not the next one gram.y takes is the oracle's syntax
    /// error at it: `current_time()` at `)`, `current_time(a)`,
    /// `current_time(-1)`, `current_time(1.0)`, `current_time(2147483648)`
    /// (an `FCONST`), `current_time((1))` at the inner `(`,
    /// `current_time(1, 2)` at `,`. The others take no `(`
    /// ([`Parser::after_special_function`]: `current_date(1)`).
    ///
    /// `CURRENT_SCHEMA` before `(`, a string or `$n` is a call or a typed
    /// literal, which parser/typename.rs reads before this is asked; if
    /// one got here it would be Unsupported, never a syntax error.
    #[inline(never)]
    fn parse_sql_value_function(&mut self) -> Result<Box<Node>> {
        let Some(keyword) = self.peek() else {
            return Err(internal(self.sql.len(), "no value function at the cursor"));
        };
        let TokenKind::Keyword { token: id, .. } = keyword.kind else {
            return Err(internal(
                keyword.span.start,
                "no value function at the cursor",
            ));
        };
        let location = offset_i32(keyword.span.start)?;
        self.bump();
        let paren = self.peek().is_some_and(|t| t.kind == TokenKind::LParen);
        let node = if id == PgToken::SystemUser {
            sql_syntax_call("system_user", Vec::new(), location)
        } else {
            let Some((op, with_precision)) = value_function_op(id) else {
                return Err(internal(
                    keyword.span.start,
                    "no value function at the cursor",
                ));
            };
            if id == PgToken::CurrentSchema && paren {
                return Err(self.unsupported(keyword, "expression"));
            }
            let (op, typmod) = match with_precision {
                Some(op) if paren => {
                    self.bump();
                    let precision = self.value_function_precision()?;
                    (op, precision)
                }
                _ => (op, -1),
            };
            node::Node::SqlvalueFunction(Box::new(SqlValueFunction {
                op: op.into(),
                typmod,
                location,
                ..SqlValueFunction::default()
            }))
        };
        self.height = 0;
        self.after_special_function(Box::new(Node { node: Some(node) }))
    }

    /// `Iconst ')'` at the cursor (after a value function's `(`): an
    /// integer literal whose value fits `i32` (`ICONST`; a larger one is
    /// `FCONST`), then `)`; else a syntax error at the first token that
    /// is not.
    fn value_function_precision(&mut self) -> Result<i32> {
        let token = self.peek();
        let value = match token {
            Some(t) if t.kind == TokenKind::IntegerLiteral => {
                match numbers::number(t.text(self.sql)) {
                    ConstValue::Integer(value) => value,
                    _ => return Err(self.syntax(token)),
                }
            }
            _ => return Err(self.syntax(token)),
        };
        self.bump();
        let close = self.peek();
        if !close.is_some_and(|t| t.kind == TokenKind::RParen) {
            return Err(self.syntax(close));
        }
        self.bump();
        Ok(value)
    }

    /// After a whole form of this module but CASE (`node`, its height in
    /// [`Parser::height`]): `.`, `[` and `(` are the oracle's syntax error
    /// at them (no indirection, and no `a_expr` takes `(` there); then the
    /// `::` casts ([`Parser::parse_typecasts`]).
    fn after_special_function(&mut self, node: Box<Node>) -> Result<Box<Node>> {
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) {
                return Err(self.syntax(Some(next)));
            }
        }
        self.parse_typecasts(node)
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{node, Node};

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

    /// A compact text of `node`: a CaseExpr is `case@at(arg; when..; else)`,
    /// a CaseWhen `when@at(expr => result)`, a column `name@at`, an
    /// integer `n@at`, anything else its variant's debug name.
    fn shape(node: &Node) -> String {
        let opt = |n: &Option<Box<Node>>| n.as_deref().map_or("-".to_owned(), shape);
        match &node.node {
            Some(node::Node::CaseExpr(c)) => format!(
                "case@{}({}; {}; {})",
                c.location,
                opt(&c.arg),
                c.args.iter().map(shape).collect::<Vec<_>>().join(", "),
                opt(&c.defresult)
            ),
            Some(node::Node::CaseWhen(w)) => {
                format!(
                    "when@{}({} => {})",
                    w.location,
                    opt(&w.expr),
                    opt(&w.result)
                )
            }
            Some(node::Node::ColumnRef(c)) => {
                let Some(node::Node::String(s)) = c.fields.first().and_then(|f| f.node.as_ref())
                else {
                    return "colref".into();
                };
                format!("{}@{}", s.sval, c.location)
            }
            Some(node::Node::AConst(c)) => match &c.val {
                Some(crate::protobuf::a_const::Val::Ival(i)) => {
                    format!("{}@{}", i.ival, c.location)
                }
                _ => "const".into(),
            },
            Some(node::Node::TypeCast(t)) => format!("cast({})", opt(&t.arg)),
            Some(other) => format!("{other:?}")
                .split('(')
                .next()
                .unwrap_or("")
                .to_owned(),
            None => "none".into(),
        }
    }

    /// The trees of `dump-ast` (pg_query 6.1.1): each part in its field,
    /// each location the oracle's.
    #[test]
    fn case_trees_match_the_oracle_dump() {
        for (sql, want) in [
            (
                "SELECT CASE WHEN a THEN 1 END",
                "case@7(-; when@12(a@17 => 1@24); -)",
            ),
            (
                "SELECT CASE a WHEN 1 THEN 2 WHEN 3 THEN 4 ELSE 5 END",
                "case@7(a@12; when@14(1@19 => 2@26), when@28(3@33 => 4@40); 5@47)",
            ),
            (
                "SELECT CASE a WHEN 1 THEN 2 ELSE 3 END",
                "case@7(a@12; when@14(1@19 => 2@26); 3@33)",
            ),
            (
                "SELECT CASE WHEN a THEN CASE b WHEN 1 THEN 2 END END",
                "case@7(-; when@12(a@17 => case@24(b@29; when@31(1@36 => 2@43); -)); -)",
            ),
            (
                "SELECT CASE CASE a WHEN 1 THEN 2 END WHEN 2 THEN 3 END",
                "case@7(case@12(a@17; when@19(1@24 => 2@31); -); when@37(2@42 => 3@49); -)",
            ),
            (
                "SELECT CASE WHEN a THEN 1 ELSE CASE WHEN b THEN 2 END END",
                "case@7(-; when@12(a@17 => 1@24); case@31(-; when@36(b@41 => 2@48); -))",
            ),
            (
                "SELECT CASE WHEN a THEN 1 END::int",
                "cast(case@7(-; when@12(a@17 => 1@24); -))",
            ),
            (
                "SELECT (CASE WHEN a THEN 1 END)",
                "case@8(-; when@13(a@18 => 1@25); -)",
            ),
            // The operators end at WHEN, THEN, ELSE and END.
            (
                "SELECT CASE WHEN a AND b THEN 1 END",
                "case@7(-; when@12(BoolExpr => 1@30); -)",
            ),
            (
                "SELECT CASE WHEN a BETWEEN b AND c THEN 1 END",
                "case@7(-; when@12(AExpr => 1@40); -)",
            ),
            (
                "SELECT CASE a + 1 WHEN b THEN c END",
                "case@7(AExpr; when@18(b@23 => c@30); -)",
            ),
            ("SELECT CASE WHEN a THEN 1 END + 1", "AExpr"),
            ("SELECT CASE a WHEN b THEN c END IS NULL", "NullTest"),
            ("SELECT a BETWEEN CASE WHEN b THEN 1 END AND c", "AExpr"),
            (
                "SELECT CASE WHEN DEFAULT THEN 1 END",
                "case@7(-; when@12(SetToDefault => 1@30); -)",
            ),
        ] {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
    }

    /// The oracle's rejections, each a syntax error at its token.
    #[test]
    fn invalid_case_is_a_syntax_error_at_the_oracle_token() {
        for (sql, error) in [
            ("SELECT CASE END", syntax("END", 12)),
            ("SELECT CASE a END", syntax("END", 14)),
            ("SELECT CASE WHEN a END", syntax("END", 19)),
            ("SELECT CASE a THEN", syntax("THEN", 14)),
            ("SELECT CASE a ELSE 1 END", syntax("ELSE", 14)),
            ("SELECT CASE WHEN a THEN 1 THEN", syntax("THEN", 26)),
            ("SELECT CASE WHEN a THEN 1 ELSE 2 WHEN", syntax("WHEN", 33)),
            ("SELECT CASE WHEN a THEN 1 ELSE 2 THEN", syntax("THEN", 33)),
            ("SELECT CASE WHEN a THEN 1 ELSE 2 ELSE", syntax("ELSE", 33)),
            (
                "SELECT CASE WHEN a THEN 1 WHEN",
                end("SELECT CASE WHEN a THEN 1 WHEN"),
            ),
            ("SELECT CASE WHEN a; SELECT 1", syntax(";", 18)),
            ("SELECT CASE WHEN a, b", syntax(",", 18)),
            ("SELECT CASE WHEN a THEN ]", syntax("]", 24)),
            ("SELECT CASE WHEN .a", syntax(".", 17)),
            ("SELECT CASE WHEN a 1", syntax("1", 19)),
            ("SELECT CASE WHEN a B'1'", syntax("B'1'", 19)),
            ("SELECT CASE WHEN a..b", syntax("..", 18)),
            ("SELECT CASE WHEN a $1", end("SELECT CASE WHEN a $1")),
            ("SELECT CASE WHEN a THEN 1 END[1]", syntax("[", 29)),
            ("SELECT CASE WHEN a THEN 1 END.a", syntax(".", 29)),
            ("SELECT CASE WHEN a THEN 1 END 'x'", syntax("'x'", 30)),
            // Kept from M2c-12 (parser/expr.rs).
            ("SELECT case", end("SELECT case")),
            ("SELECT case 'x'", end("SELECT case 'x'")),
            ("SELECT (case a)", syntax(")", 14)),
            ("SELECT case.a", syntax(".", 11)),
            ("SELECT case::int", syntax("::", 11)),
            // An operator keyword is no label inside a CASE.
            ("SELECT CASE WHEN a AND", end("SELECT CASE WHEN a AND")),
            ("SELECT CASE WHEN a AND, b", syntax(",", 22)),
            ("SELECT CASE WHEN a OR, b", syntax(",", 21)),
            ("SELECT CASE WHEN a AND from", syntax("from", 23)),
            ("SELECT CASE WHEN a IS", end("SELECT CASE WHEN a IS")),
            ("SELECT CASE WHEN a IS from", syntax("from", 22)),
            ("SELECT CASE WHEN a LIKE ;", syntax(";", 24)),
            ("SELECT CASE WHEN a ILIKE", end("SELECT CASE WHEN a ILIKE")),
            ("SELECT CASE WHEN a SIMILAR from", syntax("from", 27)),
            ("SELECT CASE WHEN a BETWEEN ,", syntax(",", 27)),
            ("SELECT CASE WHEN a IN into", syntax("into", 22)),
            ("SELECT CASE WHEN a COLLATE from", syntax("from", 27)),
            ("SELECT CASE WHEN a AT for", syntax("for", 22)),
            // Any other keyword but a continuing one is the error at itself.
            ("SELECT case at TIME ZONE a", syntax("TIME", 15)),
            (
                "SELECT case between SYMMETRIC a AND b",
                syntax("SYMMETRIC", 20),
            ),
            ("SELECT CASE (k) ESCAPE b", syntax("ESCAPE", 16)),
            ("SELECT CASE WHEN a abort THEN 1 END", syntax("abort", 19)),
            ("SELECT CASE WHEN a THEN 1 FROM t", syntax("FROM", 26)),
            ("SELECT CASE WHEN a NOT b", syntax("NOT", 19)),
            ("SELECT CASE WHEN a AS b", syntax("AS", 19)),
        ] {
            assert_eq!(parse(sql).map(|_| ()), Err(error), "{sql}");
        }
    }

    /// `n` CASEs nested in the `part` position, around `a`.
    pub(super) fn nested_case(part: &str, n: usize) -> String {
        let (open, close) = match part {
            "arg" => ("CASE ", " WHEN 1 THEN 2 END"),
            "when" => ("CASE WHEN ", " THEN 1 END"),
            "then" => ("CASE WHEN a THEN ", " END"),
            "else" => ("CASE WHEN a THEN 1 ELSE ", " END"),
            other => panic!("part {other:?}"),
        };
        let mut sql = String::from("SELECT ");
        sql.push_str(&open.repeat(n));
        sql.push('a');
        sql.push_str(&close.repeat(n));
        sql
    }

    /// The largest nesting of each position at `max_depth`: in the arg and
    /// the default a CASE adds one to the height (n CASEs are n + 1 high:
    /// the innermost is two), in a condition or a result two (the
    /// `CaseWhen` and the `CaseExpr`).
    fn at_bound(part: &str, max: usize) -> usize {
        if matches!(part, "arg" | "else") {
            max - 1
        } else {
            max / 2
        }
    }

    /// The bound in small: at `max_depth` 1 to 8, each position parses at
    /// its bound and one more is RecursionLimit; the CASE's level is the
    /// depth bound where the tree bound is not first.
    #[test]
    fn nested_case_is_bounded_by_height_and_depth() {
        for max_depth in 2..=8 {
            let opts = ParserOptions { max_depth };
            for part in ["arg", "when", "then", "else"] {
                let n = at_bound(part, max_depth);
                let ok = nested_case(part, n);
                assert!(
                    parse_with_options(&ok, opts).is_ok(),
                    "{part} x{n} at {max_depth}: {:?}",
                    parse_with_options(&ok, opts)
                );
                let over = nested_case(part, n + 1);
                assert!(
                    matches!(
                        parse_with_options(&over, opts),
                        Err(Error::RecursionLimit { limit, .. }) if limit == max_depth
                    ),
                    "{part} x{} at {max_depth}: {:?}",
                    n + 1,
                    parse_with_options(&over, opts)
                );
            }
        }
        // One CASE is one level: at max_depth 0 a CASE is RecursionLimit at
        // its CASE token, at 1 it parses unless it is more than one high.
        assert_eq!(
            parse_with_options(
                "SELECT CASE WHEN a THEN 1 END",
                ParserOptions { max_depth: 0 }
            )
            .map(|_| ()),
            Err(Error::RecursionLimit {
                limit: 0,
                offset: 7
            })
        );
        assert_eq!(
            parse_with_options(
                "SELECT (CASE WHEN a THEN 1 END)",
                ParserOptions { max_depth: 1 }
            )
            .map(|_| ()),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 8
            })
        );
        assert!(parse_with_options(
            "SELECT CASE WHEN a THEN 1 END",
            ParserOptions { max_depth: 2 }
        )
        .is_ok());
        // The height bound: a CASE two high is RecursionLimit at its CASE
        // when only one is allowed, a CaseWhen at its WHEN.
        assert_eq!(
            parse_with_options(
                "SELECT CASE WHEN a THEN 1 END",
                ParserOptions { max_depth: 1 }
            )
            .map(|_| ()),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 7
            })
        );
        assert_eq!(
            parse_with_options(
                "SELECT CASE WHEN a THEN 1 + 1 END",
                ParserOptions { max_depth: 1 }
            )
            .map(|_| ()),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 12
            })
        );
    }

    /// The thread stack of the child: 256 KiB, as parser/mod.rs's.
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that tells [`case_stack_child`] which case to run:
    /// `<part> <n> [<max_depth>]`.
    const STACK_CASE: &str = "PG_PARSER_CASE_STACK_CASE";

    /// The child side of [`case_outcome_in_child`]: with [`STACK_CASE`]
    /// set, parse that nesting on a [`SMALL_STACK`] thread (with the given
    /// `max_depth`, else the default), drop the tree there, and print the
    /// outcome. Without it (a normal test run) it does nothing.
    #[test]
    fn case_stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let mut words = case.split(' ');
        let part = words.next().unwrap_or_default().to_owned();
        let n: usize = words.next().and_then(|w| w.parse().ok()).expect("n");
        let max_depth = words
            .next()
            .and_then(|w| w.parse().ok())
            .unwrap_or(ParserOptions::default().max_depth);
        let sql = nested_case(&part, n);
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

    /// Parse and drop `case` ([`case_stack_child`]) on a [`SMALL_STACK`]
    /// thread in a child process (this test binary), so a stack overflow,
    /// which aborts the process, is `None` and not the end of the test
    /// run. `Some("Ok")` or the error's `Debug` text.
    fn case_outcome_in_child(case: &str) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::special::tests::case_stack_child",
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

    /// Nested CASE in the arg, a condition, a result and the default, at
    /// `max_depth` and one past it, parse and drop on a 256 KiB debug
    /// thread: `Ok` at the bound, RecursionLimit past it, never a stack
    /// overflow; and RecursionLimit at 10^4 levels.
    #[test]
    fn deep_case_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for part in ["arg", "when", "then", "else"] {
            let n = at_bound(part, max);
            assert_eq!(
                case_outcome_in_child(&format!("{part} {n}")).as_deref(),
                Some("Ok"),
                "{part} x{n}: overflowed or rejected"
            );
            for over in [n + 1, 10_000] {
                let outcome = case_outcome_in_child(&format!("{part} {over}"))
                    .unwrap_or_else(|| panic!("{part} x{over}: the child overflowed its stack"));
                assert!(
                    outcome.starts_with("RecursionLimit { limit: 256,"),
                    "{part} x{over}: {outcome}"
                );
            }
        }
    }

    /// Not a check: with `PG_PARSER_CASE_STACK_PROBE` set, print for each
    /// position the deepest nesting that parses and drops on a
    /// [`SMALL_STACK`] thread with `max_depth` lifted, bisected, one child
    /// process per probe. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_case_stack() {
        if std::env::var("PG_PARSER_CASE_STACK_PROBE").is_err() {
            return;
        }
        for part in ["arg", "when", "then", "else"] {
            let (mut ok, mut bad) = (1usize, 4096usize);
            while bad - ok > 1 {
                let mid = (ok + bad) / 2;
                match case_outcome_in_child(&format!("{part} {mid} 100000")).as_deref() {
                    Some("Ok") => ok = mid,
                    _ => bad = mid,
                }
            }
            println!(
                "PROBE {part}: {ok} levels parse and drop on {} KiB, {} B a level",
                SMALL_STACK / 1024,
                SMALL_STACK / ok
            );
        }
    }
}

/// M2e-5: COALESCE, NULLIF, GREATEST, LEAST, GROUPING, `COLLATION FOR`,
/// MERGE_ACTION and the SQL value functions.
#[cfg(test)]
mod function_tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, CoalesceExpr, CoercionForm, ColumnRef, FuncCall,
        GroupingFunc, Integer, MergeSupportFunc, MinMaxExpr, MinMaxOp, Node, SqlValueFunction,
        SqlValueFunctionOp, String as PgString,
    };

    fn wrap(node: node::Node) -> Node {
        Node { node: Some(node) }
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

    fn int(ival: i32, location: i32) -> Node {
        wrap(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        }))
    }

    fn coalesce(args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::CoalesceExpr(Box::new(CoalesceExpr {
            args,
            location,
            ..CoalesceExpr::default()
        })))
    }

    fn min_max(op: MinMaxOp, args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::MinMaxExpr(Box::new(MinMaxExpr {
            op: op.into(),
            args,
            location,
            ..MinMaxExpr::default()
        })))
    }

    /// `makeSimpleA_Expr(AEXPR_NULLIF, "=", $3, $5, @1)`.
    fn nullif(left: Node, right: Node, location: i32) -> Node {
        wrap(node::Node::AExpr(Box::new(AExpr {
            kind: AExprKind::AexprNullif.into(),
            name: vec![name("=")],
            lexpr: Some(Box::new(left)),
            rexpr: Some(Box::new(right)),
            location,
        })))
    }

    fn sql_syntax_call(func: &str, args: Vec<Node>, location: i32) -> Node {
        wrap(node::Node::FuncCall(Box::new(FuncCall {
            funcname: vec![name("pg_catalog"), name(func)],
            args,
            funcformat: CoercionForm::CoerceSqlSyntax.into(),
            location,
            ..FuncCall::default()
        })))
    }

    fn value_function(op: SqlValueFunctionOp, typmod: i32, location: i32) -> Node {
        wrap(node::Node::SqlvalueFunction(Box::new(SqlValueFunction {
            op: op.into(),
            typmod,
            location,
            ..SqlValueFunction::default()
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

    /// The trees `dump-ast` prints for these (pg_query 6.1.1); the oracle
    /// side compares corpus/sql/m2e/special_functions.sql and the special
    /// lane of tests/special_forms.rs.
    #[test]
    fn special_function_trees_match_the_oracle_dump() {
        use MinMaxOp::{IsGreatest, IsLeast};
        use SqlValueFunctionOp as Op;
        let cases: Vec<(&str, Node)> = vec![
            (
                "SELECT coalesce(a, 1)",
                coalesce(vec![col("a", 16), int(1, 19)], 7),
            ),
            ("SELECT nullif(a, 1)", nullif(col("a", 14), int(1, 17), 7)),
            (
                "SELECT greatest(a)",
                min_max(IsGreatest, vec![col("a", 16)], 7),
            ),
            (
                "SELECT least(a, b)",
                min_max(IsLeast, vec![col("a", 13), col("b", 16)], 7),
            ),
            (
                "SELECT grouping(a, b)",
                wrap(node::Node::GroupingFunc(Box::new(GroupingFunc {
                    args: vec![col("a", 16), col("b", 19)],
                    location: 7,
                    ..GroupingFunc::default()
                }))),
            ),
            (
                "SELECT merge_action()",
                wrap(node::Node::MergeSupportFunc(Box::new(MergeSupportFunc {
                    // TEXTOID
                    msftype: 25,
                    location: 7,
                    ..MergeSupportFunc::default()
                }))),
            ),
            (
                "SELECT collation for (a)",
                sql_syntax_call("pg_collation_for", vec![col("a", 22)], 7),
            ),
            (
                "SELECT system_user",
                sql_syntax_call("system_user", vec![], 7),
            ),
            (
                "SELECT current_time(3)",
                value_function(Op::SvfopCurrentTimeN, 3, 7),
            ),
            (
                "SELECT current_time (3)",
                value_function(Op::SvfopCurrentTimeN, 3, 7),
            ),
            (
                "SELECT current_timestamp(0)",
                value_function(Op::SvfopCurrentTimestampN, 0, 7),
            ),
            (
                "SELECT localtime(6)",
                value_function(Op::SvfopLocaltimeN, 6, 7),
            ),
            // gram.y keeps any Iconst; parse analysis checks the range.
            (
                "SELECT localtimestamp(2147483647)",
                value_function(Op::SvfopLocaltimestampN, 2147483647, 7),
            ),
            (
                "SELECT current_time(0x10)",
                value_function(Op::SvfopCurrentTimeN, 16, 7),
            ),
            (
                "SELECT current_time(1_0)",
                value_function(Op::SvfopCurrentTimeN, 10, 7),
            ),
            (
                "SELECT current_date",
                value_function(Op::SvfopCurrentDate, -1, 7),
            ),
            (
                "SELECT current_time",
                value_function(Op::SvfopCurrentTime, -1, 7),
            ),
            (
                "SELECT current_timestamp",
                value_function(Op::SvfopCurrentTimestamp, -1, 7),
            ),
            (
                "SELECT localtime",
                value_function(Op::SvfopLocaltime, -1, 7),
            ),
            (
                "SELECT localtimestamp",
                value_function(Op::SvfopLocaltimestamp, -1, 7),
            ),
            (
                "SELECT current_role",
                value_function(Op::SvfopCurrentRole, -1, 7),
            ),
            (
                "SELECT current_user",
                value_function(Op::SvfopCurrentUser, -1, 7),
            ),
            (
                "SELECT session_user",
                value_function(Op::SvfopSessionUser, -1, 7),
            ),
            ("SELECT user", value_function(Op::SvfopUser, -1, 7)),
            (
                "SELECT current_catalog",
                value_function(Op::SvfopCurrentCatalog, -1, 7),
            ),
            (
                "SELECT current_schema",
                value_function(Op::SvfopCurrentSchema, -1, 7),
            ),
            (
                "SELECT COALESCE ( nullif(a, 1), greatest(b) )",
                coalesce(
                    vec![
                        nullif(col("a", 25), int(1, 28), 18),
                        min_max(IsGreatest, vec![col("b", 41)], 32),
                    ],
                    7,
                ),
            ),
            // In parentheses the node is the same, at the keyword.
            ("SELECT (coalesce(a))", coalesce(vec![col("a", 17)], 8)),
            // A col_name keyword with no `(` is a column.
            ("SELECT coalesce", col("coalesce", 7)),
            ("SELECT grouping", col("grouping", 7)),
            ("SELECT merge_action", col("merge_action", 7)),
            (
                "SELECT nullif.a",
                wrap(node::Node::ColumnRef(ColumnRef {
                    fields: vec![name("nullif"), name("a")],
                    location: 7,
                })),
            ),
        ];
        for (sql, tree) in cases {
            assert_eq!(value(sql), Ok(tree), "{sql}");
        }
    }

    /// Each is a c_expr: an operand of every operator, a BETWEEN lower
    /// bound included, and `::` casts it.
    #[test]
    fn special_functions_are_operands() {
        for sql in [
            "SELECT a BETWEEN coalesce(b) AND c",
            "SELECT a BETWEEN nullif(b, 1) AND c",
            "SELECT a BETWEEN b + greatest(1) AND c",
            "SELECT a BETWEEN - least(1) AND c",
            "SELECT a BETWEEN grouping(b) AND c",
            "SELECT a BETWEEN collation for (b) AND c",
            "SELECT a BETWEEN merge_action() AND c",
            "SELECT a BETWEEN current_time(3) AND c",
            "SELECT a BETWEEN user AND system_user",
            "SELECT a BETWEEN b IS DISTINCT FROM current_date AND c",
            "SELECT coalesce(a)::int",
            "SELECT current_time(3)::text[]",
            "SELECT - coalesce(a) * nullif(b, c)",
            "SELECT coalesce(a) IS NULL",
            "SELECT coalesce(a) COLLATE \"C\"",
            "SELECT (coalesce(a))[1]",
            "SELECT (current_date).a",
            "SELECT coalesce(a) AS x, current_date y",
            "SELECT coalesce(DEFAULT, a)",
            "SELECT current_schema 'x'",
            "SELECT current_schema()",
            "SELECT coalesce.f(1)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""`.
    #[test]
    fn invalid_special_functions_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT coalesce()", ")"),
            ("SELECT nullif(a)", ")"),
            ("SELECT nullif(a, b, c)", ","),
            ("SELECT nullif()", ")"),
            ("SELECT nullif(a,)", ")"),
            ("SELECT nullif(a b)", "b"),
            ("SELECT merge_action(1)", "1"),
            ("SELECT merge_action(", ""),
            ("SELECT current_time(a)", "a"),
            ("SELECT current_time()", ")"),
            ("SELECT current_time(-1)", "-"),
            ("SELECT current_time(1.0)", "1.0"),
            ("SELECT current_time(2147483648)", "2147483648"),
            ("SELECT current_time((1))", "("),
            ("SELECT current_time(1", ""),
            ("SELECT current_time(1, 2)", ","),
            ("SELECT current_date(1)", "("),
            ("SELECT current_user()", "("),
            ("SELECT user(1)", "("),
            ("SELECT system_user(1)", "("),
            ("SELECT current_date.a", "."),
            ("SELECT user[1]", "["),
            ("SELECT current_schema.a", "."),
            ("SELECT current_schema[1]", "["),
            ("SELECT current_time(3)[1]", "["),
            ("SELECT current_time(3).a", "."),
            ("SELECT current_time(3)(1)", "("),
            ("SELECT current_date 'x'", "'x'"),
            ("SELECT current_date $1", "$1"),
            ("SELECT current_time(3) 'x'", "'x'"),
            ("SELECT collation for a", "a"),
            ("SELECT collation for", ""),
            ("SELECT collation for (a, b)", ","),
            ("SELECT collation for ()", ")"),
            ("SELECT collation for (a)[1]", "["),
            ("SELECT coalesce(a,)", ")"),
            ("SELECT coalesce(,a)", ","),
            ("SELECT coalesce(.a)", "."),
            ("SELECT coalesce(a b)", "b"),
            ("SELECT coalesce(a", ""),
            ("SELECT coalesce(a;", ";"),
            ("SELECT coalesce(a]", "]"),
            ("SELECT coalesce(*)", "*"),
            ("SELECT coalesce(a => 1)", "=>"),
            ("SELECT coalesce(a)[1]", "["),
            ("SELECT coalesce(a).b", "."),
            ("SELECT coalesce(a)(1)", "("),
            ("SELECT coalesce(a) 'x'", "'x'"),
            ("SELECT grouping(a)[1]", "["),
            ("SELECT merge_action().a", "."),
            ("SELECT a BETWEEN coalesce(b)(1) AND c", "("),
            ("SELECT 1 + coalesce(a)(1)", "("),
            ("SELECT (coalesce(a)(1))", "("),
            // gram.y's lower bound is a b_expr: no IS JSON.
            ("SELECT a BETWEEN coalesce(b) IS JSON AND c", "JSON"),
            ("SELECT a BETWEEN current_date IS JSON AND c", "JSON"),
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

    /// `n` levels of the nesting `shape` around `a`: `coalesce(coalesce(a))`,
    /// `greatest(1, greatest(1, a))`, `nullif(nullif(a, 1), 1)`.
    pub(super) fn nested(shape: &str, n: usize) -> String {
        let (open, close) = match shape {
            "coalesce" => ("coalesce(", ")"),
            "greatest" => ("greatest(1, ", ")"),
            "nullif" => ("nullif(", ", 1)"),
            "collation" => ("collation for (", ")"),
            other => panic!("shape {other:?}"),
        };
        let mut sql = String::from("SELECT ");
        sql.push_str(&open.repeat(n));
        sql.push('a');
        sql.push_str(&close.repeat(n));
        sql
    }

    /// The byte offset of the `(` of level `level` (from 1) of `shape`.
    fn open_at(shape: &str, level: usize) -> usize {
        let (step, paren) = match shape {
            "coalesce" => (9, 8),
            "greatest" => (12, 8),
            "nullif" => (7, 6),
            "collation" => (15, 14),
            other => panic!("shape {other:?}"),
        };
        7 + step * (level - 1) + paren
    }

    const SHAPES: [&str; 4] = ["coalesce", "greatest", "nullif", "collation"];

    /// Each form is one node higher than its tallest argument and opens
    /// one nesting level at its `(`: at `max_depth` 1 to 8, `max_depth`
    /// levels parse and one more is RecursionLimit at its `(`.
    #[test]
    fn nested_special_functions_are_bounded_by_max_depth() {
        for max_depth in 1..=8 {
            let opts = ParserOptions { max_depth };
            for shape in SHAPES {
                let ok = nested(shape, max_depth);
                assert!(
                    parse_with_options(&ok, opts).is_ok(),
                    "{shape} x{max_depth}: {:?}",
                    parse_with_options(&ok, opts)
                );
                assert_eq!(
                    parse_with_options(&nested(shape, max_depth + 1), opts).map(|_| ()),
                    Err(Error::RecursionLimit {
                        limit: max_depth,
                        offset: open_at(shape, max_depth + 1)
                    }),
                    "{shape} x{}",
                    max_depth + 1
                );
            }
        }
        // The height bound: `a + 1` is one high, so the COALESCE over it is
        // two, RecursionLimit at its `(` when one is allowed; the depth
        // bound: in parentheses the `(` of the COALESCE is the second level.
        for (sql, max_depth, offset) in [
            ("SELECT coalesce(a + 1)", 1, 15),
            ("SELECT nullif(a, b + 1)", 1, 13),
            ("SELECT (coalesce(a))", 1, 16),
            ("SELECT coalesce(a)", 0, 15),
            ("SELECT collation for (a + 1)", 1, 21),
        ] {
            assert_eq!(
                parse_with_options(sql, ParserOptions { max_depth }).map(|_| ()),
                Err(Error::RecursionLimit {
                    limit: max_depth,
                    offset
                }),
                "{sql} at {max_depth}"
            );
        }
        // A leaf: a value function and MERGE_ACTION() are no deeper than a
        // column, and a cast over one is one high.
        for sql in [
            "SELECT current_time(3)",
            "SELECT merge_action()",
            "SELECT system_user",
        ] {
            assert!(parse_with_options(sql, ParserOptions { max_depth: 0 }).is_ok());
        }
        assert!(parse_with_options("SELECT coalesce(a)", ParserOptions { max_depth: 1 }).is_ok());
    }

    /// The thread stack of the child: 256 KiB, as parser/mod.rs's.
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that tells [`special_stack_child`] which case to run:
    /// `<shape> <n> [<max_depth>]`.
    const STACK_CASE: &str = "PG_PARSER_SPECIAL_STACK_CASE";

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set,
    /// parse that nesting on a [`SMALL_STACK`] thread (with the given
    /// `max_depth`, else the default), drop the tree there, and print the
    /// outcome. Without it (a normal test run) it does nothing.
    #[test]
    fn special_stack_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let mut words = case.split(' ');
        let shape = words.next().unwrap_or_default().to_owned();
        let n: usize = words.next().and_then(|w| w.parse().ok()).expect("n");
        let max_depth = words
            .next()
            .and_then(|w| w.parse().ok())
            .unwrap_or(ParserOptions::default().max_depth);
        let sql = nested(&shape, n);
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

    /// Parse and drop `case` ([`special_stack_child`]) on a [`SMALL_STACK`]
    /// thread in a child process (this test binary), so a stack overflow,
    /// which aborts the process, is `None` and not the end of the test
    /// run. `Some("Ok")` or the error's `Debug` text.
    fn outcome_in_child(case: &str) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::special::function_tests::special_stack_child",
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

    /// `coalesce(coalesce(...))`, `greatest(1, greatest(...))`,
    /// `nullif(nullif(...), 1)` and `collation for (collation for (...))`
    /// at `max_depth` and one past it parse and drop on a 256 KiB debug
    /// thread: `Ok` at the bound, RecursionLimit at the `(` past it (and at
    /// 10^4 levels), never a stack overflow.
    #[test]
    fn deep_special_functions_fail_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for shape in SHAPES {
            assert_eq!(
                outcome_in_child(&format!("{shape} {max}")).as_deref(),
                Some("Ok"),
                "{shape} x{max}: overflowed or rejected"
            );
            for over in [max + 1, 10_000] {
                let outcome = outcome_in_child(&format!("{shape} {over}"))
                    .unwrap_or_else(|| panic!("{shape} x{over}: the child overflowed its stack"));
                assert_eq!(
                    outcome,
                    format!(
                        "{:?}",
                        Error::RecursionLimit {
                            limit: max,
                            offset: open_at(shape, max + 1)
                        }
                    ),
                    "{shape} x{over}"
                );
            }
        }
    }

    /// Not a check: with `PG_PARSER_SPECIAL_STACK_PROBE` set, print for
    /// each shape the deepest nesting that parses and drops on a
    /// [`SMALL_STACK`] thread with `max_depth` lifted, bisected, one child
    /// process per probe. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_special_stack() {
        if std::env::var("PG_PARSER_SPECIAL_STACK_PROBE").is_err() {
            return;
        }
        for shape in SHAPES {
            let (mut ok, mut bad) = (1usize, 4096usize);
            while bad - ok > 1 {
                let mid = (ok + bad) / 2;
                match outcome_in_child(&format!("{shape} {mid} 100000")).as_deref() {
                    Some("Ok") => ok = mid,
                    _ => bad = mid,
                }
            }
            println!(
                "PROBE {shape}: {ok} levels parse and drop on {} KiB, {} B a level",
                SMALL_STACK / 1024,
                SMALL_STACK / ok
            );
        }
    }
}
