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
//! Lane: M2e-4 (CASE, built: [`Parser::parse_case_expr`]) and M2e-5 (the
//! other forms, not built yet). parser/expr.rs routes each start here
//! ([`Parser::parse_c_expr`]).

use super::expr::{ends_expression, starts_no_expression};
use super::{is_keyword, offset_i32, Parser, SELECT_CLAUSES};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{node, CaseExpr, CaseWhen, Node, Token as PgToken};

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

impl Parser<'_> {
    /// The `case_expr`, `func_expr_common_subexpr` form or `GROUPING` at the
    /// cursor (`CASE`; `COALESCE`, `NULLIF`, `GREATEST`, `LEAST`, `GROUPING`
    /// or `MERGE_ACTION` before `(`; `COLLATION FOR`; a SQL value function).
    ///
    /// `CASE` is [`Parser::parse_case_expr`]'s. The other forms are not
    /// built yet: read as before M2e-0 ([`Parser::parse_unbuilt_c_expr`],
    /// parser/expr.rs), so the error is the one the parser gave for this
    /// start before the module existed.
    #[inline(never)]
    pub(super) fn parse_special_expr(&mut self) -> Result<Box<Node>> {
        if self.peek().is_some_and(|t| is_keyword(t, PgToken::Case)) {
            return self.parse_case_expr();
        }
        self.parse_unbuilt_c_expr()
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
