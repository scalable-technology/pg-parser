//! Function calls: gram.y's `func_application` (third_party/postgresql/gram.y
//! line 15485): `func_name '(' [func_arg_list] [opt_sort_clause] ')'`, with
//! named arguments (`func_arg_expr`, line 16542: `param_name => a_expr`,
//! `param_name := a_expr`), `VARIADIC`, `ALL`, `DISTINCT` and `'*'`; and
//! `func_expr` (line 15574): a call then `within_group_clause` (line 16189),
//! `filter_clause` (line 16194) and `over_clause` (line 16224).
//!
//! Lane: M2e-2 (calls and their arguments) and M2e-3 (ORDER BY in the
//! arguments, with parser/sort.rs; WITHIN GROUP, FILTER, OVER).
//!
//! **Built (M2e-2).** `func_name '(' ')'`, `func_name '(' func_arg_list ')'`
//! with positional `a_expr` arguments, `func_name '(' '*' ')'` and
//! `func_name '(' ALL func_arg_list ')'`: `makeFuncCall(name, args,
//! COERCE_EXPLICIT_CALL, @1)`, a `FuncCall` at the name's first token, with
//! `agg_star` for `*`. `ALL` changes nothing in the tree. The `func_name` is
//! `type_function_name` or `ColId indirection` ([`Parser::func_name_end`]):
//! `f`, `"F"`, `left`, `a.b.f`, `int.f`, `a.select`.
//!
//! **Not built (Unsupported, never Ok).** Named arguments, `VARIADIC`,
//! `DISTINCT`, `ORDER BY` in the arguments, and `WITHIN GROUP`, `FILTER`
//! (M2e-3) and `OVER` (M3) after the `)`.
//!
//! **Where the arguments are read.** A `func_name '('` is read by the
//! typed-literal reader (parser/typename.rs), since gram.y's `AexprConst`
//! has `func_name '(' func_arg_list opt_sort_clause ')' Sconst` too: the
//! arguments are read once, each a whole `a_expr` ([`Parser::parse_expr`],
//! as every type modifier is), and the token after the `)` decides. A
//! string or `$n` there makes a typed literal; anything else makes a call,
//! which [`Parser::func_application`] builds. `()`, `*` and `ALL` are only
//! a call's, so a string or `$n` after them is a syntax error.
//!
//! **Depth and stack.** A call is one node higher than its tallest
//! argument ([`Parser::height`]), and RecursionLimit past `max_depth`; its
//! `(` opens one nesting level. One call level is the typed-literal
//! reader's frame and one [`Parser::parse_expr`], as a typed literal's
//! level is: the arguments are a loop, and the `FuncCall` is built here,
//! never on the recursion. Measured at M2e-2 (debug, aarch64): the deepest
//! nesting that parses and drops on a 256 KiB thread with the depth bound
//! lifted, bisected, one child process a probe, is 428 levels for
//! `f(f(...))`, `f(1, f(1, ...))` and `f(ALL f(ALL ...))` (about 612
//! bytes a level, so 256 levels need about 153 KiB), 394 for
//! `f(f(...)::a)::a`, 421 for nested typed literals and 369 for
//! parentheses (710 bytes a level, as before). So a call opens one level.

use super::names::is_col_id;
use super::{is_keyword, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{node, CoercionForm, FuncCall, Node, Token as PgToken};

/// A `func_application` whose `)` was just read (parser/typename.rs reads
/// it): what [`Parser::func_application`] builds the `FuncCall` from.
pub(super) struct Call {
    /// The `func_name`'s `String` nodes.
    pub(super) funcname: Vec<Node>,
    /// The arguments, in order.
    pub(super) args: Vec<Node>,
    /// `func_name '(' '*' ')'`.
    pub(super) agg_star: bool,
    /// The byte offset of the name's first token.
    pub(super) location: i32,
    /// The token index of the `(`.
    pub(super) open: usize,
    /// Whether an argument is named (`param_name => a_expr`): M2e-3.
    pub(super) named: bool,
}

impl Parser<'_> {
    /// The `FuncCall` of `call`, the cursor just past its `)`, and the
    /// check of the token after it.
    ///
    /// `func_expr` is a `c_expr` with no indirection, so `.`, `[` and `(`
    /// after the `)` are syntax errors at them (the oracle:
    /// `SELECT f(1).a`, `SELECT f(1)[1]`, `SELECT f(1)(2)`); in parentheses
    /// a call takes indirection (`(f(1)).a`). `FILTER`, `WITHIN` and `OVER`
    /// after the `)` always start their clause ([`Parser::call_clause`]).
    #[inline(never)]
    pub(super) fn func_application(&self, call: Call) -> Result<Box<Node>> {
        if call.named {
            return Err(match self.tokens.get(call.open) {
                Some(open) => self.unsupported(open, "function call"),
                None => super::internal(self.sql.len(), "a call lost its '('"),
            });
        }
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) {
                return Err(self.syntax(Some(next)));
            }
            self.call_clause(next)?;
        }
        Ok(func_call(call))
    }

    /// `FILTER`, `WITHIN` or `OVER` at `token`, just after a call's `)`:
    /// Unsupported (M2e-3 and M3) once the tokens after it can start the
    /// clause, else a syntax error at the first one that cannot. gram.y
    /// has `%expect 0`, and after `func_application` each of these is
    /// shifted into its clause, never read as a column label: the oracle
    /// rejects `SELECT f(1) filter`, `f(1) over FROM t`,
    /// `f(1) within group x` and `f(1) over left` (no ColId), and takes
    /// `SELECT f(1) AS filter`. The clauses: `FILTER '(' WHERE a_expr ')'`,
    /// `WITHIN GROUP_P '(' sort_clause ')'`, `OVER window_specification`
    /// (`'('`) and `OVER ColId`. After a cast or a `)` these keywords are
    /// no call's (`SELECT f(1)::int over` is the target list's error).
    fn call_clause(&self, token: &Token) -> Result<()> {
        let at = |i: usize| self.tokens.get(self.pos + i);
        let paren = |t: Option<&Token>| t.is_some_and(|t| t.kind == TokenKind::LParen);
        let bad = if is_keyword(token, PgToken::Filter) {
            if !paren(at(1)) {
                Some(at(1))
            } else if !at(2).is_some_and(|t| is_keyword(t, PgToken::Where)) {
                Some(at(2))
            } else {
                None
            }
        } else if is_keyword(token, PgToken::Within) {
            if !at(1).is_some_and(|t| is_keyword(t, PgToken::GroupP)) {
                Some(at(1))
            } else if !paren(at(2)) {
                Some(at(2))
            } else {
                None
            }
        } else if is_keyword(token, PgToken::Over) {
            let next = at(1);
            (!(paren(next) || next.is_some_and(|t| is_col_id(&t.kind)))).then_some(next)
        } else {
            return Ok(());
        };
        Err(match bad {
            Some(t) => self.syntax(t),
            None => self.unsupported(token, "call clause"),
        })
    }
}

/// `makeFuncCall(funcname, args, COERCE_EXPLICIT_CALL, location)`. Never
/// inlined: the `Node` it builds is 584 bytes, and this frame must not sit
/// on the recursion.
#[inline(never)]
fn func_call(call: Call) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::FuncCall(Box::new(FuncCall {
            funcname: call.funcname,
            args: call.args,
            agg_star: call.agg_star,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            location: call.location,
            ..FuncCall::default()
        }))),
    })
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::typename::tests::outcome_in_child;
    use crate::parser::{parse, ParserOptions};
    use crate::protobuf::{
        a_const, node, AConst, AExpr, AExprKind, CoercionForm, ColumnRef, FuncCall, Integer, Node,
        ResTarget, SelectStmt, String as PgString,
    };

    /// The value of the one target of the one `SELECT` in `sql`.
    fn target_value(sql: &str) -> Result<Node, Error> {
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

    fn string(sval: &str) -> Node {
        Node {
            node: Some(node::Node::String(PgString { sval: sval.into() })),
        }
    }

    fn int(ival: i32, location: i32) -> Node {
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Ival(Integer { ival })),
            })),
        }
    }

    fn column(name: &str, location: i32) -> Node {
        Node {
            node: Some(node::Node::ColumnRef(ColumnRef {
                fields: vec![string(name)],
                location,
            })),
        }
    }

    /// `makeFuncCall(names, args, COERCE_EXPLICIT_CALL, location)`, with
    /// `agg_star` for `func_name '(' '*' ')'`.
    fn call(names: &[&str], args: Vec<Node>, agg_star: bool, location: i32) -> Node {
        Node {
            node: Some(node::Node::FuncCall(Box::new(FuncCall {
                funcname: names.iter().map(|n| string(n)).collect(),
                args,
                agg_star,
                funcformat: CoercionForm::CoerceExplicitCall.into(),
                location,
                ..FuncCall::default()
            }))),
        }
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every call in corpus/sql/m2e/function_calls.sql and
    /// the func lane of tests/special_forms.rs.
    #[test]
    fn call_trees_match_the_oracle_dump() {
        let plus = Node {
            node: Some(node::Node::AExpr(Box::new(AExpr {
                kind: AExprKind::AexprOp.into(),
                name: vec![string("+")],
                lexpr: Some(Box::new(column("b", 12))),
                rexpr: Some(Box::new(int(1, 16))),
                location: 14,
            }))),
        };
        for (sql, tree) in [
            ("SELECT f()", call(&["f"], vec![], false, 7)),
            ("SELECT f(1)", call(&["f"], vec![int(1, 9)], false, 7)),
            (
                "SELECT f(a, b + 1)",
                call(&["f"], vec![column("a", 9), plus], false, 7),
            ),
            (
                "SELECT a.b.f(1)",
                call(&["a", "b", "f"], vec![int(1, 13)], false, 7),
            ),
            (
                "SELECT left(a, 1)",
                call(&["left"], vec![column("a", 12), int(1, 15)], false, 7),
            ),
            ("SELECT \"F\"(1)", call(&["F"], vec![int(1, 11)], false, 7)),
            ("SELECT count(*)", call(&["count"], vec![], true, 7)),
            // `ALL` is only noise: makeFuncCall as without it.
            (
                "SELECT f(ALL a)",
                call(&["f"], vec![column("a", 13)], false, 7),
            ),
            (
                "SELECT f(ALL a, 1)",
                call(&["f"], vec![column("a", 13), int(1, 16)], false, 7),
            ),
            // A col_name keyword or a reserved one in a qualified name.
            (
                "SELECT int.f(1)",
                call(&["int", "f"], vec![int(1, 13)], false, 7),
            ),
            (
                "SELECT a.select(1)",
                call(&["a", "select"], vec![int(1, 16)], false, 7),
            ),
            // Calls as arguments.
            (
                "SELECT f(f(), count(*))",
                call(
                    &["f"],
                    vec![
                        call(&["f"], vec![], false, 9),
                        call(&["count"], vec![], true, 14),
                    ],
                    false,
                    7,
                ),
            ),
        ] {
            assert_eq!(target_value(sql), Ok(tree), "{sql}");
        }
    }

    /// A call is a `c_expr`: operators, casts, `COLLATE` and the IS tests
    /// take it as an operand, and a typed literal still wins when a string
    /// or `$n` follows the `)`.
    #[test]
    fn calls_are_operands() {
        for sql in [
            "SELECT f(1)::int",
            "SELECT f(*)::int[]",
            "SELECT 1 + f(1) * g()",
            "SELECT - f(1)",
            "SELECT f(1) IS NULL",
            "SELECT f(1) COLLATE c",
            "SELECT a BETWEEN f(1) AND g(2)",
            "SELECT f(a.*)",
            "SELECT f(DEFAULT)",
            "SELECT f(1) AS filter",
            "SELECT f(1) x",
            "SELECT (f(1)).a",
            "SELECT f(1) 'x'",
            "SELECT a.b(1) $1",
            "SELECT a(a(1)) 'x'",
            "SELECT 1::numeric(1 + 2)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }

    /// Each one is rejected by the oracle at the last `at` in it, or at the
    /// end of input for `""`.
    #[test]
    fn invalid_calls_are_syntax_errors() {
        for (sql, at) in [
            ("SELECT f(*, 1)", ","),
            ("SELECT f(1,)", ")"),
            ("SELECT f(,1)", ","),
            ("SELECT count(* 1)", "1"),
            ("SELECT count(*", ""),
            ("SELECT f(1", ""),
            ("SELECT f(ALL)", ")"),
            ("SELECT f(ALL *)", "*"),
            // Only a call takes `()`, `*` and `ALL`: no string after them.
            ("SELECT a() 'x'", "'x'"),
            ("SELECT count(*) 'x'", "'x'"),
            ("SELECT f(ALL a) 'x'", "'x'"),
            ("SELECT f(ALL a => 1) 'x'", "'x'"),
            // func_expr takes no indirection.
            ("SELECT f(1).a", "."),
            ("SELECT f(1)[1]", "["),
            ("SELECT f(1)(2)", "("),
            ("SELECT count(*).a", "."),
            // FILTER, WITHIN and OVER after a call start their clause.
            ("SELECT f(1) filter", ""),
            ("SELECT f(1) filter FROM t", "FROM"),
            ("SELECT f(1) FILTER, 1", ","),
            ("SELECT f(1) filter (x)", "x"),
            ("SELECT count(*) filter", ""),
            ("SELECT f(1) within", ""),
            ("SELECT f(1) within, 1", ","),
            ("SELECT f(1) within group", ""),
            ("SELECT f(1) within group x", "x"),
            ("SELECT f(1) over", ""),
            ("SELECT f(1) over FROM t", "FROM"),
            ("SELECT f(1) over nulls first", "nulls"),
            ("SELECT f(1) over left", "left"),
            ("SELECT f(1) over select", "select"),
            // After a cast or a `)` they are no call's clause.
            ("SELECT f(1)::int over", "over"),
            ("SELECT (f(1)) over", "over"),
            ("SELECT a BETWEEN f(1) IS JSON AND c", "JSON"),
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

    /// What M2e-3 (named arguments, VARIADIC, DISTINCT, ORDER BY, WITHIN
    /// GROUP, FILTER) and M3 (OVER) build stays Unsupported, never Ok.
    #[test]
    fn unbuilt_call_forms_are_unsupported() {
        for (sql, at) in [
            ("SELECT f(a => 1)", "("),
            ("SELECT f(1, b := 2)", "("),
            ("SELECT f(ALL a => 1)", "("),
            ("SELECT f(VARIADIC a)", "VARIADIC"),
            ("SELECT f(a, VARIADIC b)", "VARIADIC"),
            ("SELECT count(DISTINCT a)", "DISTINCT"),
            ("SELECT f(a ORDER BY a)", "ORDER"),
            ("SELECT f(1) WITHIN GROUP (ORDER BY a)", "WITHIN"),
            ("SELECT f(1) FILTER (WHERE a)", "FILTER"),
            ("SELECT f(1) OVER ()", "OVER"),
            ("SELECT count(*) OVER w", "OVER"),
            ("SELECT f(1) over int", "over"),
            ("SELECT f(1) over over", "over"),
        ] {
            let offset = sql.find(at).expect("the token is in the SQL");
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    fn limit_at(offset: usize) -> String {
        format!("{:?}", Error::RecursionLimit { limit: 256, offset })
    }

    /// `max_depth` nested calls parse and drop on a 256 KiB debug thread
    /// in a child process; one more is RecursionLimit at its `(`, and 10^5
    /// fail the same way. A call is one node higher than its tallest
    /// argument, so with one more `(` level per call the height bound and
    /// the nesting bound meet.
    #[test]
    fn nested_calls_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        // `calls`: `f(f(...(1)))`; `call_args`: `f(1, f(1, ...(1)))`.
        for (shape, repeat) in [("calls", 2), ("call_args", 5)] {
            assert_eq!(outcome_in_child(&format!("{shape} {max} 0")), "Ok");
            // `SELECT ` is 7 bytes; the `(` of level 257 is the second
            // byte of the 257th repeat.
            for levels in [max + 1, 100_000] {
                assert_eq!(
                    outcome_in_child(&format!("{shape} {levels} 0")),
                    limit_at(7 + repeat * max + 1),
                    "{shape} x{levels}"
                );
            }
        }
        // 200 nested calls are 200 high: 56 `::a` after them parse, and the
        // 57th is RecursionLimit at its `::` (height 257).
        let chain_start = 7 + 2 * 200 + 1 + 200;
        assert_eq!(outcome_in_child("calls 200 56"), "Ok");
        assert_eq!(
            outcome_in_child("calls 200 100"),
            limit_at(chain_start + 3 * 56)
        );
    }
}
