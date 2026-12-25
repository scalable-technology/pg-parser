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
//! ([`Parser::reduce_bool`]), and prefix `NOT` and `NOT_LA`. Every other
//! operator keyword (`IS`, `LIKE`, `a NOT LIKE b`, ...) is not built: it
//! ends the expression where it stands (see [`Parser::end_operators`]).
//!
//! **No recursion per operator.** Binary and prefix operators wait on an
//! explicit stack and are reduced by [`PRECEDENCE`], as Bison does: on an
//! operator token, the pending operator on top is reduced while its level is
//! higher, or equal and left associative; equal and `%nonassoc` is a syntax
//! error at the token ([`Parser::reduce_before`]): the oracle rejects
//! `SELECT a < b < c` at the second `<` and `SELECT a <= b > c` at the `>`.
//! The rule is the row's, so every `%nonassoc` level gets it. Only an
//! operand recurses (parentheses, `CAST`, type modifiers, subscripts), each
//! through [`Parser::enter`].
//!
//! **Depth.** A prefix operator opens a nesting level ([`Parser::enter`])
//! and closes it when it is reduced, as a `(` does: PostgreSQL's parser
//! stack holds each one, so `- - ... - 1` and `~ ~ ... ~ a` are bounded
//! like `((...(1)))`. An
//! `A_Expr` is one node higher than its tallest operand
//! ([`Parser::height`]), and one higher than `max_depth` is
//! [`Error::RecursionLimit`] at its operator token. So `1 + 1 + ...` past
//! 256 terms is RecursionLimit though PostgreSQL accepts it, and every tree
//! stays shallow enough to drop and walk on a small stack.

use super::names::is_col_id;
use super::{internal, is_keyword, offset_i32, Parser, SELECT_CLAUSES};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AExpr, AExprKind, BoolExpr, BoolExprType, Node, String as PgString,
    Token as PgToken,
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
fn binary_operator<'a>(sql: &'a str, token: &Token) -> Option<(&'a str, &'static str)> {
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
fn prefix_operator<'a>(sql: &'a str, token: &Token) -> Option<(&'a str, &'static str)> {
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

/// The gram.y symbol of an operator keyword that may follow an `a_expr`
/// as the left operand of a larger one, and is not built: `IS ...`,
/// `ISNULL`, `NOTNULL`, `BETWEEN`, `IN_P`, `LIKE`, `ILIKE`, `SIMILAR TO`,
/// `NOT_LA` (`NOT LIKE`, `NOT IN`, ...), `qual_Op`'s `OPERATOR`,
/// `AT TIME ZONE` / `AT LOCAL` and `COLLATE`; see
/// [`Parser::end_operators`]. (`ESCAPE` follows only the pattern of `LIKE`
/// or `SIMILAR TO`, never an operator's right operand, so it is not here.
/// `AND` and `OR` are built: [`bool_operator`].)
fn continuing_keyword(token: &Token) -> Option<&'static str> {
    let TokenKind::Keyword { token: id, .. } = token.kind else {
        return None;
    };
    Some(match id {
        PgToken::Is => "IS",
        PgToken::Isnull => "ISNULL",
        PgToken::Notnull => "NOTNULL",
        PgToken::Between => "BETWEEN",
        PgToken::InP => "IN_P",
        PgToken::Like => "LIKE",
        PgToken::Ilike => "ILIKE",
        PgToken::Similar => "SIMILAR",
        PgToken::NotLa => "NOT_LA",
        PgToken::Operator => "OPERATOR",
        PgToken::At => "AT",
        PgToken::Collate => "COLLATE",
        _ => return None,
    })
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
}

impl<'a> Pending<'a> {
    fn new(name: OpName<'a>, symbol: &str, prefix: bool, offset: usize) -> Option<Self> {
        let (rank, _) = precedence(symbol)?;
        Some(Self {
            name,
            prefix,
            rank,
            offset,
        })
    }
}

/// The state of one [`Parser::parse_expr`], on the heap: the operands read,
/// each with its height, and the operators not reduced yet.
struct Operators<'a> {
    operands: Vec<(Box<Node>, usize)>,
    pending: Vec<Pending<'a>>,
    /// The expression ended.
    done: bool,
    /// [`Parser::prefix_step`] read a prefix operator.
    more: bool,
    /// The error that ends the parse, once one happened.
    error: Option<Error>,
}

/// gram.y's `doNegate` over the operand of a prefix minus at `location`:
/// a constant moves to the minus (`con->location = location`, whatever its
/// value), and an integer or float takes the sign and is the result (true).
/// Any other operand is not folded (false), and the minus becomes an
/// `A_Expr`. The oracle: `SELECT -1` is ival -1 at the minus, `-(1)` too,
/// `- 2147483648` fval `-2147483648`, `- -1.5` fval `1.5`, `-'1'` and
/// `-NULL` an `A_Expr` over the constant at the minus.
fn negate(operand: &mut Node, location: i32) -> bool {
    let Some(node::Node::AConst(constant)) = operand.node.as_mut() else {
        return false;
    };
    constant.location = location;
    match constant.val.as_mut() {
        Some(a_const::Val::Ival(integer)) => {
            // The scanner makes no negative ival, so no ival is i32::MIN.
            integer.ival = integer.ival.wrapping_neg();
            true
        }
        Some(a_const::Val::Fval(float)) => {
            // doNegateFloat: drop a leading '+', then strip a '-' or add one.
            let old = float.fval.strip_prefix('+').unwrap_or(&float.fval);
            float.fval = match old.strip_prefix('-') {
                Some(rest) => rest.to_owned(),
                None => format!("-{old}"),
            };
            true
        }
        _ => false,
    }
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
    /// nested parentheses need 184 KiB of stack, 136 KiB before this frame
    /// existed; 176 KiB at M2d-4 (also `(a AND (a AND ...))` and
    /// `((a AND a) AND a ...)`, 256 levels; `NOT (NOT (...))`, 128 repeats,
    /// 96 KiB). A fast path that skips the state for a lone operand made the
    /// frame larger (232 KiB), and a separate frame for the operand step too
    /// (200 KiB).
    #[inline(never)]
    pub(super) fn parse_expr(&mut self) -> Result<Box<Node>> {
        let mut ops = self.start_operators();
        while self.operator_step(&mut ops) {
            let operand = self.parse_operand();
            self.push_operand(&mut ops, operand);
        }
        self.finish_operators(&mut ops)
    }

    #[inline(never)]
    fn start_operators(&self) -> Box<Operators<'a>> {
        Box::new(Operators {
            operands: Vec::new(),
            pending: Vec::new(),
            done: false,
            more: false,
            error: None,
        })
    }

    /// Read the prefix operators before the next operand, each opening a
    /// nesting level. Whether an operand is to be read next: false once the
    /// expression ended or failed.
    #[inline(never)]
    fn operator_step(&mut self, ops: &mut Operators<'a>) -> bool {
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
        true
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
            self.enter(token)?;
            self.bump();
            (OpName::Token(name), symbol)
        } else {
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
    fn read_qual_op(&mut self) -> Result<Vec<String>> {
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
    #[inline(never)]
    fn push_operand(&mut self, ops: &mut Operators<'a>, operand: Result<Box<Node>>) {
        let result = match operand {
            Ok(operand) => {
                ops.operands.push((operand, self.height));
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
    /// `a_expr subquery_Op sub_type '(' ...` (each built operator is a
    /// `MathOp`, an `Op` or `OPERATOR(...)`, so a `subquery_Op`):
    /// `SELECT 1 + ANY (ARRAY[1])`, `SELECT a = ANY (b)` and
    /// `SELECT a OPERATOR(=) ANY (b)` are valid, not built, so Unsupported
    /// at the operator, after the reductions (a `%nonassoc` error comes
    /// first: `a < b < ANY (c)` is rejected at the second `<`). (`ANY` and
    /// `SOME` start no `a_expr`: after a prefix operator they are the syntax
    /// error of [`Parser::parse_atom`], `SELECT - ANY (ARRAY[1])`.)
    fn after_operand(&mut self, ops: &mut Operators<'a>) -> Result<()> {
        let next = self.peek();
        let Some(token) = next else {
            return self.end_operators(ops, None);
        };
        let offset = token.span.start;
        let (name, symbol) = if self.at_qual_op() {
            (None, "OPERATOR")
        } else if let Some((name, symbol)) = binary_operator(self.sql, token) {
            (Some(OpName::Token(name)), symbol)
        } else if let Some((name, symbol)) = bool_operator(token) {
            (Some(name), symbol)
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
        if self.peek().is_some_and(|t| {
            is_keyword(t, PgToken::Any)
                || is_keyword(t, PgToken::Some)
                || is_keyword(t, PgToken::All)
        }) {
            return Err(self.unsupported(token, "an operator over ANY, SOME or ALL"));
        }
        ops.pending.push(Pending {
            name,
            prefix: false,
            rank,
            offset,
        });
        Ok(())
    }

    /// Whether the token after the one at the cursor ends a target after a
    /// `BareColLabel` and starts no `a_expr`: the end of input, `;`, `,` or
    /// a clause keyword ([`SELECT_CLAUSES`], all reserved).
    fn label_follows(&self) -> bool {
        self.tokens.get(self.pos + 1).is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || matches!(t.kind, TokenKind::Keyword { token: id, .. } if SELECT_CLAUSES.contains(&id))
        })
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

    /// The end of the expression, at `next` (no operator token): reduce
    /// every pending operator.
    ///
    /// An operator keyword ([`continuing_keyword`]) that binds tighter than
    /// a pending operator takes that operator's right operand, as Bison
    /// shifts it there: it is Unsupported at the keyword, never the
    /// target's bare label nor a token after a whole expression. AT and
    /// COLLATE bind tighter than every binary operator built here
    /// (`a_expr AT TIME ZONE a_expr`, `a_expr AT LOCAL`,
    /// `a_expr COLLATE any_name`): the oracle rejects `SELECT 1 + 2 at`,
    /// `SELECT 1 + -2 collate` and `SELECT ~ a at` at the end of input and
    /// accepts `SELECT 1 + 2 at local`. `LIKE`, `ILIKE`, `SIMILAR`,
    /// `BETWEEN`, `IN`, `NOT_LA` and `OPERATOR` bind tighter than the
    /// comparisons and less tightly than `Op`: the oracle makes
    /// `SELECT a < b like c` a `<` over the LIKE, rejects `SELECT a < b like`
    /// and `SELECT a < b operator` at the end of input, and makes `like` and
    /// `operator` the label of `SELECT a || b like` and
    /// `SELECT a || b operator`. UMINUS binds tighter than all of them, so
    /// `SELECT -1 at` is a label, as `SELECT 1 at` is.
    ///
    /// Every other token that may follow an `a_expr` binds less tightly
    /// than every operator built here, or is `::`,
    /// `.`, `[`, which the operand took, so the operators reduce before it
    /// and it sees the state an operand alone leaves.
    fn end_operators(&mut self, ops: &mut Operators<'a>, next: Option<&Token>) -> Result<()> {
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
        let (Some(op), Some((mut right, right_height))) = (ops.pending.pop(), ops.operands.pop())
        else {
            return Err(internal(self.sql.len(), "an operator lost its operand"));
        };
        let location = offset_i32(op.offset)?;
        let (left, left_height) = if op.prefix {
            self.leave();
            if matches!(op.name, OpName::Token("-")) && negate(&mut right, location) {
                ops.operands.push((right, right_height));
                return Ok(());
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
        let name = match op.name {
            OpName::Token(name) => vec![string(name.to_owned())],
            OpName::Qualified(name) => name.into_iter().map(string).collect(),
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
            kind: AExprKind::AexprOp.into(),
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
    use crate::error::Error;
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, BoolExpr, BoolExprType, Boolean, ColumnRef, Float,
        Integer, Node, ParamRef, String as PgString, TypeCast, TypeName,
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
        // `subquery_Op sub_type`: valid, not built.
        unsupported_at("SELECT a OPERATOR(=) ANY (b)", 9);
        unsupported_at("SELECT a OPERATOR(pg_catalog.<) all (b)", 9);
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

    /// What M2d-4 does not build stays Unsupported: the infix `NOT_LA`
    /// forms (`a NOT LIKE b`, `a NOT IN (...)`, `a NOT BETWEEN ...`), `IS`
    /// under AND or NOT (it binds tighter, so it takes their operand), and
    /// the label `and` before a clause (M3).
    #[test]
    fn unbuilt_forms_next_to_boolean_operators_stay_unsupported() {
        for (sql, offset) in [
            ("SELECT a NOT LIKE b", 9),
            ("SELECT a not in (b)", 9),
            ("SELECT a NOT BETWEEN b AND c", 9),
            ("SELECT NOT a NOT LIKE b", 13),
            ("SELECT a AND b NOT LIKE c", 15),
            ("SELECT a AND b IS NULL", 15),
            ("SELECT NOT a IS NULL", 13),
            ("SELECT a and from t", 9),
        ] {
            unsupported_at(sql, offset);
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

    /// What this slice does not build stays Unsupported:
    /// - the other operators (`IS`, `LIKE`, ...);
    /// - `MathOp sub_type` (`1 + ANY (...)`, `SOME`, `ALL`): the oracle
    ///   accepts it, so never the syntax error `ANY` is at an expression
    ///   start;
    /// - `AT` or `COLLATE` after a binary operator's right operand: both
    ///   bind tighter than every arithmetic operator, so they extend that
    ///   operand, never end the target. The oracle rejects
    ///   `SELECT 1 + 2 at` (and accepts `SELECT 1 + 2 at local`), though
    ///   `SELECT 1 at` and `SELECT -1 at` are an alias.
    /// - (M2d-2) an operator keyword that binds tighter than a pending
    ///   operator: it takes that operator's right operand, so it is never
    ///   a label (the oracle rejects `SELECT a < b like`, `a < b operator`,
    ///   `a < b in`, `a < b between`, `~ a at`, `~ a collate` at the end).
    #[test]
    fn unbuilt_operators_are_unsupported() {
        for (sql, offset) in [
            ("SELECT a < b like c", 13),
            ("SELECT a < b like", 13),
            ("SELECT a < b like, 1", 13),
            ("SELECT (a < b like)", 14),
            ("SELECT a < b ilike c", 13),
            ("SELECT a < b similar to c", 13),
            ("SELECT a < b not like c", 13),
            ("SELECT a < b in (c)", 13),
            ("SELECT a < b in", 13),
            ("SELECT a < b between", 13),
            ("SELECT a < b operator", 13),
            ("SELECT a < b at", 13),
            ("SELECT ~ a at", 11),
            ("SELECT ~ a collate", 11),
            ("SELECT a || b collate", 14),
            ("SELECT a = ANY (b)", 9),
            ("SELECT a || some (b)", 9),
            ("SELECT a < b is null", 13),
            ("SELECT - 1 is null", 11),
            ("SELECT 1 + any(array[1])", 9),
            ("SELECT 1 * some(array[1])", 9),
            ("SELECT 1 - all(array[1])", 9),
            ("SELECT 1 + 2 at", 13),
            ("SELECT 1 + 2 at local", 13),
            ("SELECT 1 + -2 at", 14),
            ("SELECT 1 ^ 2 collate", 13),
            ("SELECT (1 + 2 at)", 14),
            ("SELECT 1 + current_date", 11),
        ] {
            unsupported_at(sql, offset);
        }
        // With no binary operator, `AT` and `COLLATE` are the alias.
        for sql in ["SELECT -1 at", "SELECT -a collate", "SELECT (1 + 2) at"] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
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
        assert_eq!(limit("SELECT - -a", 1), Some(9));
        assert_eq!(limit("SELECT - -a", 2), None);
        // A folded constant is no node: `- -1` is the constant, height 0,
        // but each minus still opens a level.
        assert_eq!(limit("SELECT - -1", 1), Some(9));
        assert_eq!(limit("SELECT - -1", 2), None);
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
    ///   constant, so one node, but `n` levels);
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
    fn deep_sql(case: &str) -> String {
        let (shape, n) = case.split_once(' ').expect("case");
        let n: usize = n.parse().expect("n");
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
            _ => panic!("shape {shape:?}"),
        };
        format!("SELECT {body}")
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
            // 256 minus are 256 levels.
            ("minus_chain", max),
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
        ] {
            assert_eq!(
                outcome_in_child(&format!("{shape} {at_bound}")),
                "Ok",
                "{shape} x{at_bound}"
            );
            let past = if matches!(
                shape,
                "subscript_minus" | "minus_paren" | "qual_paren" | "not_paren"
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
        // at its 257th minus.
        assert_eq!(
            outcome_in_child("plus_chain 100000"),
            limit_at(7 + 4 * max + 2)
        );
        assert_eq!(
            outcome_in_child("minus_chain 100000"),
            limit_at(7 + 2 * max)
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
        // A flat AND or OR has no bound on its terms: 5000 and 10^5 terms
        // build iteratively, one or two high, and drop on the small stack.
        for shape in ["and_chain", "or_chain", "and_not_chain", "or_and_chain"] {
            for n in [5000, 100_000] {
                assert_eq!(
                    outcome_in_child(&format!("{shape} {n}")),
                    "Ok",
                    "{shape} x{n}"
                );
            }
        }
    }
}
