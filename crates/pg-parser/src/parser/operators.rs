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
//! **Built (M2d-1):** binary `+ - * / % ^` and prefix `+` and `-`. Every
//! other operator token ends the expression where it stands, so what comes
//! after it is decided as before this slice (Unsupported, or a syntax error
//! where one is proven).
//!
//! **No recursion per operator.** Binary and prefix operators wait on an
//! explicit stack and are reduced by [`PRECEDENCE`], as Bison does: on an
//! operator token, the pending operator on top is reduced while its level is
//! higher, or equal and left associative; equal and `%nonassoc` is a syntax
//! error at the token. Only an operand recurses (parentheses, `CAST`, type
//! modifiers, subscripts), each through [`Parser::enter`].
//!
//! **Depth.** A prefix operator opens a nesting level ([`Parser::enter`])
//! and closes it when it is reduced, as a `(` does: PostgreSQL's parser
//! stack holds each one, so `- - ... - 1` is bounded like `((...(1)))`. An
//! `A_Expr` is one node higher than its tallest operand
//! ([`Parser::height`]), and one higher than `max_depth` is
//! [`Error::RecursionLimit`] at its operator token. So `1 + 1 + ...` past
//! 256 terms is RecursionLimit though PostgreSQL accepts it, and every tree
//! stays shallow enough to drop and walk on a small stack.

use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AExpr, AExprKind, Node, String as PgString, Token as PgToken,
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

/// The binary operators built so far, at `token`: the `A_Expr` name and
/// the gram.y symbol (`a_expr '+' a_expr`, ...). scan.l returns a lone
/// `+ - * / % ^` as the character itself, and anything longer (`+*`, `**`)
/// as `Op`, which is not built.
fn binary_operator(sql: &str, token: &Token) -> Option<(&'static str, &'static str)> {
    if token.kind != TokenKind::Operator {
        return None;
    }
    Some(match token.text(sql) {
        "+" => ("+", "'+'"),
        "-" => ("-", "'-'"),
        "*" => ("*", "'*'"),
        "/" => ("/", "'/'"),
        "%" => ("%", "'%'"),
        "^" => ("^", "'^'"),
        _ => return None,
    })
}

/// The prefix operators built so far, at `token`: the `A_Expr` name of
/// `'+' a_expr %prec UMINUS` and `'-' a_expr %prec UMINUS`.
fn prefix_operator(sql: &str, token: &Token) -> Option<&'static str> {
    if token.kind != TokenKind::Operator {
        return None;
    }
    match token.text(sql) {
        "+" => Some("+"),
        "-" => Some("-"),
        _ => None,
    }
}

/// An operator read and not reduced yet.
#[derive(Clone, Copy)]
struct Pending {
    /// The `A_Expr` name.
    name: &'static str,
    /// `'+' a_expr` or `'-' a_expr`; else a binary operator.
    prefix: bool,
    /// Its rank in [`PRECEDENCE`]: the token's for a binary operator,
    /// `UMINUS` for a prefix one.
    rank: usize,
    assoc: Associativity,
    /// The byte offset of its token: the `A_Expr`'s location.
    offset: usize,
}

impl Pending {
    fn new(name: &'static str, symbol: &str, prefix: bool, offset: usize) -> Option<Self> {
        let (rank, assoc) = precedence(symbol)?;
        Some(Self {
            name,
            prefix,
            rank,
            assoc,
            offset,
        })
    }
}

/// The state of one [`Parser::parse_expr`], on the heap: the operands read,
/// each with its height, and the operators not reduced yet.
struct Operators {
    operands: Vec<(Box<Node>, usize)>,
    pending: Vec<Pending>,
    /// A binary operator was read (see [`Parser::end_operators`]).
    binary: bool,
    /// The expression ended.
    done: bool,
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

impl Parser<'_> {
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
    /// existed. A fast path that skips the state for a lone operand made the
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
    fn start_operators(&self) -> Box<Operators> {
        Box::new(Operators {
            operands: Vec::new(),
            pending: Vec::new(),
            binary: false,
            done: false,
            error: None,
        })
    }

    /// Read the prefix operators before the next operand, each opening a
    /// nesting level. Whether an operand is to be read next: false once the
    /// expression ended or failed.
    #[inline(never)]
    fn operator_step(&mut self, ops: &mut Operators) -> bool {
        if ops.done || ops.error.is_some() {
            return false;
        }
        while let Some(token) = self.peek() {
            let Some(name) = prefix_operator(self.sql, token) else {
                break;
            };
            let Some(op) = Pending::new(name, "UMINUS", true, token.span.start) else {
                ops.error = Some(internal(token.span.start, "UMINUS has no precedence"));
                return false;
            };
            if let Err(e) = self.enter(token) {
                ops.error = Some(e);
                return false;
            }
            ops.pending.push(op);
            self.bump();
        }
        true
    }

    /// Add `operand` (just parsed, so [`Parser::height`] is its height),
    /// then read the binary operator after it, or end the expression.
    #[inline(never)]
    fn push_operand(&mut self, ops: &mut Operators, operand: Result<Box<Node>>) {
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
    /// tighter than it, then waits for its right operand; anything else
    /// ends the expression ([`Parser::end_operators`]).
    ///
    /// A binary operator then `ANY`, `SOME` or `ALL` is
    /// `a_expr subquery_Op sub_type '(' ...` (each built operator is a
    /// `MathOp`, so a `subquery_Op`): `SELECT 1 + ANY (ARRAY[1])` is valid,
    /// not built, so Unsupported at the operator. (`ANY` and `SOME` start
    /// no `a_expr`: after a prefix operator they are the syntax error of
    /// [`Parser::parse_atom`], `SELECT - ANY (ARRAY[1])`.)
    fn after_operand(&mut self, ops: &mut Operators) -> Result<()> {
        let next = self.peek();
        let Some(token) = next else {
            return self.end_operators(ops, None);
        };
        let Some((name, symbol)) = binary_operator(self.sql, token) else {
            return self.end_operators(ops, next);
        };
        let offset = token.span.start;
        let incoming = Pending::new(name, symbol, false, offset)
            .ok_or_else(|| internal(offset, "a built operator has no precedence"))?;
        if self.tokens.get(self.pos + 1).is_some_and(|t| {
            is_keyword(t, PgToken::Any)
                || is_keyword(t, PgToken::Some)
                || is_keyword(t, PgToken::All)
        }) {
            return Err(self.unsupported(token, "an operator over ANY, SOME or ALL"));
        }
        while let Some(top) = ops.pending.last() {
            let reduce = match top.rank.cmp(&incoming.rank) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => match incoming.assoc {
                    Left => true,
                    Right => false,
                    NonAssoc => return Err(self.syntax(next)),
                },
            };
            if !reduce {
                break;
            }
            self.reduce(ops)?;
        }
        ops.pending.push(incoming);
        ops.binary = true;
        self.bump();
        Ok(())
    }

    /// The end of the expression, at `next` (no built operator): reduce
    /// every pending operator.
    ///
    /// `AT` and `COLLATE` after a binary operator's right operand are
    /// Unsupported at that keyword. Both bind tighter than every operator
    /// built here (`a_expr AT TIME ZONE a_expr`, `a_expr AT LOCAL`,
    /// `a_expr COLLATE any_name`), so the right operand takes them and they
    /// can never be the target's bare label: the oracle rejects
    /// `SELECT 1 + 2 at` and `SELECT 1 + -2 collate` at the end of input
    /// and accepts `SELECT 1 + 2 at local`. With prefix operators only, the
    /// prefix reduces first (UMINUS binds tighter than both), and
    /// `SELECT -1 at` is a label, as `SELECT 1 at` is. Every other token
    /// that may follow an `a_expr` binds less tightly than `+` (or is
    /// `::`, `.`, `[`, which the operand took), so the operators reduce
    /// before it and it sees the state an operand alone leaves.
    fn end_operators(&mut self, ops: &mut Operators, next: Option<&Token>) -> Result<()> {
        if let Some(t) = next {
            if ops.binary && (is_keyword(t, PgToken::At) || is_keyword(t, PgToken::Collate)) {
                return Err(self.unsupported(t, "AT or COLLATE after an operator"));
            }
        }
        while !ops.pending.is_empty() {
            self.reduce(ops)?;
        }
        ops.done = true;
        Ok(())
    }

    /// Reduce the operator on top of the stack over its operands: a prefix
    /// minus folds into a constant ([`negate`]); anything else is an
    /// `A_Expr` (`makeSimpleA_Expr(AEXPR_OP, name, lexpr, rexpr, @op)`),
    /// one node higher than its tallest operand, which past `max_depth` is
    /// RecursionLimit at the operator.
    fn reduce(&mut self, ops: &mut Operators) -> Result<()> {
        let (Some(op), Some((mut right, right_height))) = (ops.pending.pop(), ops.operands.pop())
        else {
            return Err(internal(self.sql.len(), "an operator lost its operand"));
        };
        let location = offset_i32(op.offset)?;
        let (left, left_height) = if op.prefix {
            self.leave();
            if op.name == "-" && negate(&mut right, location) {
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
        let height = left_height.max(right_height) + 1;
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: op.offset,
            });
        }
        let expr = AExpr {
            kind: AExprKind::AexprOp.into(),
            name: vec![Node {
                node: Some(node::Node::String(PgString {
                    sval: op.name.to_owned(),
                })),
            }],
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

    /// The one operand left once the expression ended, and its height in
    /// [`Parser::height`]; or the error.
    #[inline(never)]
    fn finish_operators(&mut self, ops: &mut Operators) -> Result<Box<Node>> {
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
        a_const, node, AConst, AExpr, AExprKind, ColumnRef, Float, Integer, Node, ParamRef,
        String as PgString, TypeCast, TypeName,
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
        ] {
            syntax_at(sql, offset);
        }
    }

    /// What this slice does not build stays Unsupported:
    /// - the other operators (`<`, `Op`, `AND`, `IS`, ...);
    /// - `MathOp sub_type` (`1 + ANY (...)`, `SOME`, `ALL`): the oracle
    ///   accepts it, so never the syntax error `ANY` is at an expression
    ///   start;
    /// - `AT` or `COLLATE` after a binary operator's right operand: both
    ///   bind tighter than every arithmetic operator, so they extend that
    ///   operand, never end the target. The oracle rejects
    ///   `SELECT 1 + 2 at` (and accepts `SELECT 1 + 2 at local`), though
    ///   `SELECT 1 at` and `SELECT -1 at` are an alias.
    #[test]
    fn unbuilt_operators_are_unsupported() {
        for (sql, offset) in [
            ("SELECT 1 < 2", 9),
            ("SELECT 1 + 2 < 3", 13),
            ("SELECT 1 || 2", 9),
            ("SELECT 1 +* 2", 9),
            ("SELECT - 1 is null", 11),
            ("SELECT 1 + any(array[1])", 9),
            ("SELECT 1 * some(array[1])", 9),
            ("SELECT 1 - all(array[1])", 9),
            ("SELECT 1 + 2 at", 13),
            ("SELECT 1 + 2 at local", 13),
            ("SELECT 1 + -2 at", 14),
            ("SELECT 1 ^ 2 collate", 13),
            ("SELECT (1 + 2 at)", 14),
            ("SELECT 1 + not true", 11),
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
    /// - `times_minus_chain`: `a * -a * -a ...`, `n` terms.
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
        ] {
            assert_eq!(
                outcome_in_child(&format!("{shape} {at_bound}")),
                "Ok",
                "{shape} x{at_bound}"
            );
            let past = if shape == "subscript_minus" || shape == "minus_paren" {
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
    }
}
