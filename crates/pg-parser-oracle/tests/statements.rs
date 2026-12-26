//! Every M3 statement form against the oracle, in four families (M3a-0b).
//!
//! M3 builds SELECT's clauses, FROM, joins, CTEs, DML, set operations,
//! windows, MERGE and the table functions in seven lanes, one parser
//! module (or two) each, and several lanes run at once. This sweep is
//! their one harness. The statements are in one table per lane,
//! `tests/statements/<lane>.rs` ([`lanes`]), and each lane's unsupported
//! counts are pinned in its own file, `corpus/statements/<lane>-baseline.txt`:
//! a lane slice edits its own table and its own baseline, never a file
//! another lane edits. It is `special_forms.rs`' pattern (M2e-0b), for
//! whole statements.
//!
//! A row is a complete statement with `{}` slots, each of a kind
//! ([`lanes::Slot`]): an expression, a relation (a `table_ref`), a name or
//! a sub-statement. Each case is a complete statement, parsed by both
//! parsers and sorted by [`pg_parser_oracle::classify`] (the function
//! `check --mode parse` uses). A row's slots are filled plainly
//! ([`lanes::Statement::plain`]: `a`, `b`, ... for expressions, `r`, `q`,
//! ... for relations, `x`, `y`, ... for names, `SELECT 1` for
//! sub-statements) except where a family puts something else in.
//!
//! # The families
//!
//! - **alone** (`alone:<id>`, 2 cases a row): the row, and the row
//!   followed by `; SELECT 1`. The oracle must accept the row: a table row
//!   it rejects fails the test, so a seed cannot be invalid SQL.
//! - **context** (`context:<id>`, 7 cases a row): the row in each statement
//!   context of [`lanes::CONTEXTS`]: a scalar subquery `SELECT (<row>)`, a
//!   FROM subquery, a CTE body, an INSERT source, a set operation's left
//!   and right operand, and a parenthesized statement. A row lists the
//!   contexts gram.y allows it in ([`lanes::Statement::allowed`]); the
//!   oracle must accept the row in exactly those, and reject it in the
//!   others, so the list is checked too. A rejected case is both-reject or
//!   fails closed (Unsupported), never accepted.
//! - **kw** (`kw:<id>`, 1964 cases a row): each of the 491 kwlist.h
//!   keywords right after the row, lower and upper case, bare (`DELETE FROM
//!   t returning`) and completed with a name (`DELETE FROM t RETURNING z`),
//!   as `special_forms.rs`' kw family writes them.
//! - **operand** (`operand:<id>`): each kind of [`Kinds`] for the slot's
//!   kind in each `{}` slot, one slot at a time, the others plain.
//!   Expression slots take `tests/common/operators.rs`' 2018
//!   `operand_kinds`, the [`EXTRA_EXPR_KINDS`] the M2e review found missing
//!   (report akuq8j item 5: binary and list expressions, `*`, `k.*`, a seed
//!   subquery, named and VARIADIC arguments), and each M2e special form of
//!   `tests/special_forms/` as one kind. Relation slots take
//!   [`RELATION_KINDS`], name slots every kwlist.h keyword and
//!   [`NAME_KINDS`], sub-statement slots [`STMT_KINDS`].
//!
//! **Nesting.** A row may have a nesting generator ([`lanes::Nest`]): a
//! FROM subquery in a FROM subquery, a JOIN chain, a parenthesized JOIN,
//! a UNION chain, parenthesized SELECTs, a CTE in a CTE, a window in a
//! window's PARTITION BY, a data-modifying CTE in a data-modifying CTE,
//! JSON_TABLE's NESTED PATH. [`nesting_builds_valid_sql`] checks that the
//! oracle accepts levels 1 to 3 and that pg-parser gives the same tree or
//! Unsupported. Each is a [`common::stack::Shape`] in a
//! [`common::stack::Frame`]: the slice that builds it passes it to
//! [`common::stack::check_frame`], the 256 KiB checker (module doc there),
//! and states its measured levels.
//!
//! # The gate
//!
//! The shared gate of `tests/common/sweep.rs`: `mismatch`, `fail-open`,
//! `depth` and `oracle-error` must be 0 on every line; `unsupported` per
//! row and family is a ratchet, one line `<family>:<id> unsupported=<n>`
//! per row plus `<family>:total unsupported=<n>` per family, in the lane's
//! file. A count above its line fails; a count below it passes and prints
//! `NOTICE ... lower corpus/statements/<lane>-baseline.txt`. A line that is
//! missing, unknown (another lane's row too), repeated, or a total that is
//! not the sum of its lines fails. Run with `--nocapture` to see the
//! notices and the tables.
//!
//! No sampling: at M3a-0b the four families are 138 + 483 + 135516 +
//! 216702 = 352839 cases (69 rows, 135 slots); kw about 3 s and operand
//! about 10 s on one thread of a debug build (aarch64), as most cases stop
//! at their first keyword. Each family is its own test, so they run in
//! parallel.
//!
//! # Why the rest is Unsupported
//!
//! Every Unsupported case must match a row of [`REASONS`]: its family,
//! pg-parser's `Error::Unsupported` context, the token it stopped at (in
//! upper case) and a [`Why`], which also gives the oracle's verdict. A row
//! names one family and one context, and only the tokens its cause stops
//! at (report akuq8j item 4: an M2e row covered every context times every
//! token). A case no row explains fails its family's test, so a new kind
//! of Unsupported cannot hide under a baseline line; a row a family's
//! cases never reach prints a `NOTICE`, and the slice that built its
//! construct removes it. `Slice` rows are cases the oracle accepts that a
//! named later slice builds; `FailClosed` rows are cases the oracle
//! rejects where pg-parser does not prove the error's place.
//!
//! At M3a-0b (base 25cd7f1, no M3 construct built) every case is
//! Unsupported but 2 of the context family and 4269 of the operand family,
//! which both parsers reject: a statement that starts with INSERT, UPDATE,
//! DELETE, MERGE, WITH, VALUES, TABLE or `(` at that token, a SELECT at its
//! FROM, INTO, DISTINCT, or a call's OVER. Mismatch 0 and fail-open 0.
//!
//! # What the oracle showed (pg_query 6.1.1)
//!
//! - `DELETE FROM t RETURNING` is a syntax error at end of input.
//! - Of the seven contexts, INSERT, UPDATE, DELETE and MERGE are accepted
//!   only as a CTE body. `INSERT INTO t VALUES (a) UNION SELECT 1` is
//!   accepted, but as one InsertStmt: the UNION extends its source.
//! - `WITH m AS (MERGE ... RETURNING *) SELECT 1` is accepted (PG17).
//! - `WITH ... SELECT ... UNION SELECT 1` is accepted (the WITH covers the
//!   set operation); `SELECT 1 UNION WITH ...` is a syntax error.
//! - A SELECT with ORDER BY, LIMIT or FOR UPDATE is no left operand of a
//!   UNION without parentheses, but `SELECT 1 UNION SELECT a FROM t ORDER
//!   BY b LIMIT c` is accepted: the clauses apply to the whole UNION.
//! - `SELECT a INTO x FROM t` is accepted by the grammar in every context
//!   (a subquery, a CTE body, an INSERT source); analysis rejects it later.
//! - `MERGE INTO ONLY t * ...` is a syntax error (`ONLY t` is accepted).

mod common;
#[path = "statements/mod.rs"]
mod lanes;
#[allow(dead_code)]
#[path = "special_forms/mod.rs"]
mod special_lanes;

use common::operators::operand_kinds;
use common::stack::{self, Depth, Frame, Shape};
use common::sweep::{
    self, expect_gate, failure_detail, header, kwlist_keywords, on_big_stack, row, run_case,
    sum_counts, Counts, Group, KEYWORD_COUNT,
};
use lanes::{all_rows, Lane, Slot, Statement, CONTEXTS, LANES};
use pg_parser_oracle::{classify, Outcome};

/// The expression kinds the M2e review found missing from `operand_kinds`
/// (report akuq8j item 5).
const EXTRA_EXPR_KINDS: &[(&str, &str)] = &[
    ("binary", "k + 1"),
    ("and", "k AND l"),
    ("in-list", "k IN (1, 2)"),
    ("between", "k BETWEEN 1 AND 2"),
    ("star", "*"),
    ("qualified-star", "k.*"),
    ("seed-subquery", "(SELECT k)"),
    ("named-arg", "f(k => 1)"),
    ("named-arg-colon", "f(k := 1)"),
    ("variadic", "f(VARIADIC k)"),
    ("row", "(k, l)"),
    ("overlaps", "(k, l) OVERLAPS (1, 2)"),
];

/// The relation kinds (a `table_ref` and its decorations).
const RELATION_KINDS: &[&str] = &[
    "t",
    "ONLY t",
    "ONLY (t)",
    "t *",
    "s.t",
    "t AS a",
    "t a(b)",
    "(t)",
    "(SELECT 1) AS s",
    "(SELECT 1)",
    "LATERAL (SELECT 1) s",
    "f() AS g",
    "ROWS FROM (f())",
    "t TABLESAMPLE system(1)",
    "t JOIN u ON true",
    "(t JOIN u ON true)",
    "XMLTABLE('/r' PASSING k COLUMNS c int)",
    "JSON_TABLE(k, '$' COLUMNS (c int))",
];

/// The name kinds besides every kwlist.h keyword (lower case).
const NAME_KINDS: &[&str] = &["n", "\"Q\"", "s.n"];

/// The sub-statement kinds.
const STMT_KINDS: &[&str] = &[
    "SELECT 1",
    "SELECT k FROM t WHERE l",
    "SELECT",
    "VALUES (1)",
    "TABLE t",
    "(SELECT 1)",
    "SELECT 1 UNION SELECT 2",
    "SELECT 1 ORDER BY 1 LIMIT 1",
    "WITH q AS (SELECT 1) SELECT * FROM q",
    "WITH time AS (SELECT 1) SELECT 1",
    "DELETE FROM t",
    "DELETE FROM t RETURNING *",
    "INSERT INTO t VALUES (1) RETURNING *",
    "UPDATE t SET a = 1 RETURNING *",
    "MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
    "",
];

/// The names an M2e special form takes in its slots when it is an
/// expression kind, as in `special_forms.rs`.
const KIND_NAMES: [&str; 4] = ["k", "l", "j", "n"];

/// One kind a slot takes: the printed table's group and its text.
struct Kind {
    group: &'static str,
    text: String,
}

/// Every kind, per slot kind. See the module doc.
struct Kinds {
    expr: Vec<Kind>,
    relation: Vec<Kind>,
    name: Vec<Kind>,
    stmt: Vec<Kind>,
}

impl Kinds {
    fn new() -> Self {
        let mut expr: Vec<Kind> = operand_kinds()
            .into_iter()
            .map(|k| Kind {
                group: match k.class {
                    common::operators::KindClass::Value => "value",
                    common::operators::KindClass::Prefix => "prefix",
                    common::operators::KindClass::Postfix => "postfix",
                    common::operators::KindClass::Keyword => "keyword",
                    common::operators::KindClass::Call => "call",
                },
                text: k.text,
            })
            .collect();
        expr.extend(EXTRA_EXPR_KINDS.iter().map(|(_, text)| Kind {
            group: "extra",
            text: (*text).to_owned(),
        }));
        expr.extend(special_lanes::all_forms().map(|f| Kind {
            group: "special",
            text: f.fill(|i| KIND_NAMES[i].to_owned()),
        }));
        let fixed = |group: &'static str, texts: &[&str]| -> Vec<Kind> {
            texts
                .iter()
                .map(|t| Kind {
                    group,
                    text: (*t).to_owned(),
                })
                .collect()
        };
        let mut name: Vec<Kind> = kwlist_keywords()
            .into_iter()
            .map(|(kw, _)| Kind {
                group: "keyword",
                text: kw,
            })
            .collect();
        name.extend(fixed("name", NAME_KINDS));
        Kinds {
            expr,
            relation: fixed("relation", RELATION_KINDS),
            name,
            stmt: fixed("stmt", STMT_KINDS),
        }
    }

    fn of(&self, slot: Slot) -> &[Kind] {
        match slot {
            Slot::Expr => &self.expr,
            Slot::Relation => &self.relation,
            Slot::Name => &self.name,
            Slot::Stmt => &self.stmt,
        }
    }
}

/// The four families. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Alone,
    Context,
    Operand,
    Keyword,
}

const FAMILIES: [Family; 4] = [
    Family::Alone,
    Family::Context,
    Family::Operand,
    Family::Keyword,
];

impl Family {
    fn prefix(self) -> &'static str {
        match self {
            Family::Alone => "alone",
            Family::Context => "context",
            Family::Operand => "operand",
            Family::Keyword => "kw",
        }
    }

    /// The baseline key of a row id (or of `total`) in this family.
    fn key(self, id: &str) -> String {
        format!("{}:{id}", self.prefix())
    }

    fn index(self) -> usize {
        match self {
            Family::Alone => 0,
            Family::Context => 1,
            Family::Operand => 2,
            Family::Keyword => 3,
        }
    }
}

/// Why a [`Reason`] row is not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The oracle accepts the case; the named later M3 slice builds it.
    Slice(&'static str),
    /// The oracle rejects the case; pg-parser does not prove where, so it
    /// fails closed.
    FailClosed,
}

impl Why {
    /// Whether the oracle accepts the cases of a row of this kind.
    fn oracle_ok(self) -> bool {
        self != Why::FailClosed
    }
}

/// One reason a case may still be Unsupported. See the module doc.
struct Reason {
    family: Family,
    /// pg-parser's `Error::Unsupported` context (the feature text before
    /// ` starting with`).
    context: &'static str,
    /// The token it stopped at, in upper case: any of these.
    tokens: &'static [&'static str],
    why: Why,
    label: &'static str,
}

use Family::{Alone, Context, Keyword, Operand};

const STATEMENT: &str = "statement";
const AFTER_TARGET: &str = "token after a target";
const EXPRESSION: &str = "expression";
const CALL_CLAUSE: &str = "call clause";
const SUBQUERY: &str = "subquery";
const FROM_CLAUSE: &str = "clause after a FROM list";
const JOIN: &str = "join";
const PAREN_JOIN: &str = "parenthesized join";
const FUNC_FROM: &str = "function in FROM";
const TABLE_FUNC: &str = "table function in FROM";
const SAMPLE: &str = "token in a TABLESAMPLE clause";

/// The clause keywords after a FROM list (parser/from.rs).
const FROM_CLAUSES: &[&str] = &[
    "WHERE",
    "GROUP",
    "HAVING",
    "WINDOW",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "FOR",
];

/// The join keywords after a FROM item (M3a-3).
const JOIN_KEYWORDS: &[&str] = &["CROSS", "FULL", "INNER", "JOIN", "LEFT", "NATURAL", "RIGHT"];

/// The first tokens of the function tables of the rows and kinds (M3a-4).
const FUNC_TOKENS: &[&str] = &[
    "F",
    "UNNEST",
    "ROWS",
    "CURRENT_CATALOG",
    "CURRENT_DATE",
    "CURRENT_ROLE",
    "CURRENT_SCHEMA",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "SESSION_USER",
    "SYSTEM_USER",
    "USER",
];

const fn reason(
    family: Family,
    context: &'static str,
    tokens: &'static [&'static str],
    why: Why,
    label: &'static str,
) -> Reason {
    Reason {
        family,
        context,
        tokens,
        why,
        label,
    }
}

/// Every statement start whose statement is not built: a case the oracle
/// rejects that stops at one fails closed.
const STATEMENT_STARTS: &[&str] = &[
    "(", "VALUES", "TABLE", "WITH", "INSERT", "UPDATE", "DELETE", "MERGE",
];

/// The reserved keywords that start no operand but another construct (a
/// clause, a subquery, a set operation), as `special_forms.rs`'
/// `OTHER_STARTS`, with `ORDER`.
const OTHER_STARTS: &[&str] = &[
    "ALL",
    "DISTINCT",
    "EXCEPT",
    "FETCH",
    "FOR",
    "FROM",
    "GROUP",
    "HAVING",
    "INTERSECT",
    "INTO",
    "LIMIT",
    "OFFSET",
    "ORDER",
    "SELECT",
    "TABLE",
    "UNION",
    "WHERE",
    "WINDOW",
    "WITH",
];

use Why::{FailClosed, Slice};

/// Every reason a case of this test may be Unsupported (M3a-0b). A case
/// that matches no row fails the test. Each row: one family, one context,
/// the tokens of one cause.
#[rustfmt::skip]
const REASONS: &[Reason] = &[
    // Family alone: each row stops at its first unbuilt construct.
    reason(Alone, AFTER_TARGET, &["INTO"], Slice("M3a-1"), "SELECT INTO: `SELECT a INTO x FROM t`"),
    reason(Alone, EXPRESSION, &["DISTINCT"], Slice("M3a-1"), "SELECT DISTINCT ON: `SELECT DISTINCT ON (a) b ...`"),
    reason(Alone, EXPRESSION, &["WITH"], Slice("M3b-1"), "a WITH in a subquery: `SELECT (WITH time AS (SELECT 1) SELECT a) ...`"),
    reason(Alone, CALL_CLAUSE, &["OVER"], Slice("M3c-3"), "a window: `SELECT f(a) OVER (PARTITION BY b ...)`"),
    reason(Alone, STATEMENT, &["("], Slice("M3c-1"), "a parenthesized SELECT as a statement: `(SELECT a FROM t) UNION ALL ...`"),
    reason(Alone, STATEMENT, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES and TABLE: `VALUES (a, b), (c, 1)`, `TABLE r`"),
    reason(Alone, STATEMENT, &["WITH"], Slice("M3b-1"), "a WITH statement: `WITH x AS (SELECT 1) SELECT * FROM r`"),
    reason(Alone, STATEMENT, &["INSERT"], Slice("M3b-2"), "INSERT: `INSERT INTO t VALUES (a)`"),
    reason(Alone, STATEMENT, &["UPDATE", "DELETE"], Slice("M3b-4"), "UPDATE and DELETE: `DELETE FROM t USING u WHERE a RETURNING *`"),
    reason(Alone, STATEMENT, &["MERGE"], Slice("M3d-1"), "MERGE: `MERGE INTO t USING s ON a ...`"),
    // Family context: the same, and the contexts the oracle rejects.
    reason(Context, AFTER_TARGET, &["INTO"], Slice("M3a-1"), "SELECT INTO in a context: `SELECT (SELECT a INTO x FROM t)`"),
    reason(Context, AFTER_TARGET, &["UNION"], Slice("M3c-1"), "a set operation: `SELECT 1 UNION SELECT a FROM t WHERE b`"),
    reason(Context, EXPRESSION, &["DISTINCT"], Slice("M3a-1"), "SELECT DISTINCT ON in a context: `SELECT (SELECT DISTINCT ON (a) b ...)`"),
    reason(Context, EXPRESSION, &["WITH"], Slice("M3b-1"), "a WITH in a subquery: `SELECT (WITH time AS (SELECT a) SELECT * FROM time)`"),
    reason(Context, CALL_CLAUSE, &["OVER"], Slice("M3c-3"), "a window in a context: `SELECT (SELECT f(a) OVER (...))`"),
    reason(Context, SUBQUERY, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES or TABLE as a subquery: `SELECT (TABLE r)`"),
    reason(Context, SUBQUERY, &["WITH"], Slice("M3b-1"), "a WITH subquery: `SELECT (WITH x AS (SELECT 1) SELECT * FROM r)`"),
    reason(Context, STATEMENT, &["("], Slice("M3c-1"), "a parenthesized statement: `(SELECT a FROM t WHERE b)`"),
    reason(Context, STATEMENT, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES or TABLE first: `TABLE r UNION SELECT 1`"),
    reason(Context, STATEMENT, &["WITH"], Slice("M3b-1"), "the CTE-body context: `WITH w AS (SELECT a FROM t WHERE b) SELECT 1`"),
    reason(Context, STATEMENT, &["INSERT"], Slice("M3b-2"), "the INSERT-source context: `INSERT INTO v SELECT a FROM t WHERE b`"),
    reason(Context, AFTER_TARGET, &["UNION"], FailClosed, "a context the row may not be in: `SELECT a FROM t ORDER BY b ... UNION SELECT 1`, `SELECT 1 UNION WITH ...`"),
    reason(Context, SUBQUERY, &["WITH"], FailClosed, "a WITH before DML in a subquery: `SELECT (WITH u AS (...) INSERT INTO v ...)`"),
    reason(Context, STATEMENT, STATEMENT_STARTS, FailClosed, "DML outside a CTE body: `DELETE FROM t ... RETURNING * UNION SELECT 1`, `(WITH u AS (...) INSERT ...)`"),
    reason(Context, "token inside parentheses", &["INTO", "FROM"], FailClosed, "DML as a scalar subquery: `SELECT (INSERT INTO t VALUES (a))`"),
    // Family kw: a keyword after each row.
    reason(Keyword, AFTER_TARGET, &["INTO"], Slice("M3a-1"), "SELECT INTO, then a keyword the oracle takes: `SELECT a INTO x FROM t abort`"),
    reason(Keyword, EXPRESSION, &["DISTINCT"], Slice("M3a-1"), "SELECT DISTINCT ON, then a keyword the oracle takes"),
    reason(Keyword, EXPRESSION, &["WITH"], Slice("M3b-1"), "a WITH in a subquery, then a keyword the oracle takes"),
    reason(Keyword, CALL_CLAUSE, &["OVER"], Slice("M3c-3"), "a window, then a keyword the oracle takes: `... OVER (...) abort` (a label)"),
    reason(Keyword, STATEMENT, &["("], Slice("M3c-1"), "a parenthesized SELECT, then a keyword the oracle takes: `... (SELECT c ORDER BY 1) limit z`"),
    reason(Keyword, STATEMENT, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES or TABLE, then a keyword the oracle takes: `TABLE r limit z`"),
    reason(Keyword, STATEMENT, &["WITH"], Slice("M3b-1"), "a WITH statement, then a keyword the oracle takes: `... SELECT * FROM r abort`"),
    reason(Keyword, STATEMENT, &["INSERT"], Slice("M3b-2"), "INSERT, then a keyword the oracle takes: `INSERT INTO t VALUES (a) limit z`"),
    reason(Keyword, STATEMENT, &["UPDATE", "DELETE"], Slice("M3b-4"), "UPDATE or DELETE, then a keyword the oracle takes: `DELETE FROM t abort` (an alias)"),
    reason(Keyword, STATEMENT, &["MERGE"], Slice("M3d-1"), "MERGE, then a keyword the oracle takes: `... VALUES (a) returning z`"),
    reason(Keyword, AFTER_TARGET, &["INTO"], FailClosed, "an INTO clause, then a keyword the oracle rejects: `SELECT a INTO x FROM t abort`"),
    reason(Keyword, EXPRESSION, &["DISTINCT", "WITH"], FailClosed, "SELECT DISTINCT ON or a WITH subquery, then a keyword the oracle rejects"),
    reason(Keyword, CALL_CLAUSE, &["OVER"], FailClosed, "a window, then a keyword the oracle rejects: `... OVER (...) abort z`"),
    reason(Keyword, STATEMENT, STATEMENT_STARTS, FailClosed, "an unbuilt statement, then a keyword the oracle rejects: `DELETE FROM t RETURNING`"),
    // Family operand: each kind in each slot.
    reason(Operand, AFTER_TARGET, &["INTO"], Slice("M3a-1"), "SELECT INTO: `SELECT DEFAULT INTO x FROM t`"),
    reason(Operand, EXPRESSION, &["ALL", "DISTINCT"], Slice("M3a-1"), "SELECT ALL or DISTINCT: `SELECT distinct(k) FROM t WHERE b`"),
    reason(Operand, EXPRESSION, &["WITH"], Slice("M3b-1"), "a WITH in a subquery: `SELECT (WITH time AS (SELECT 1) SELECT DEFAULT) ...`"),
    reason(Operand, CALL_CLAUSE, &["OVER"], Slice("M3c-3"), "a window: `SELECT f(k) FILTER (WHERE true) OVER () FROM t WHERE b`"),
    reason(Operand, STATEMENT, &["("], Slice("M3c-1"), "a parenthesized SELECT as a statement: `(SELECT DEFAULT FROM t) UNION ALL ...`"),
    reason(Operand, STATEMENT, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES and TABLE: `VALUES (DEFAULT, b), (c, 1)`, `TABLE t`"),
    reason(Operand, STATEMENT, &["WITH"], Slice("M3b-1"), "a WITH statement: `WITH abort AS (SELECT 1) SELECT * FROM r`"),
    reason(Operand, STATEMENT, &["INSERT"], Slice("M3b-2"), "INSERT: `INSERT INTO t VALUES (DEFAULT)`"),
    reason(Operand, STATEMENT, &["UPDATE", "DELETE"], Slice("M3b-4"), "UPDATE and DELETE: `UPDATE t SET a = DEFAULT FROM u ...`"),
    reason(Operand, STATEMENT, &["MERGE"], Slice("M3d-1"), "MERGE: `MERGE INTO t USING s ON DEFAULT ...`"),
    reason(Operand, AFTER_TARGET, &["INTO"], FailClosed, "an INTO clause with a kind the oracle rejects: `SELECT a INTO x FROM t WHERE all`"),
    reason(Operand, AFTER_TARGET, &["("], FailClosed, "( after a keyword that is no function name, as a target: `SELECT between(k) FROM t`"),
    reason(Operand, "token after a call argument", &["("], FailClosed, "( after a keyword that is no function name, as an argument: `f(between(k))`"),
    reason(Operand, "token in a FILTER clause", &["("], FailClosed, "( after a keyword that is no function name, in FILTER: `FILTER (WHERE between(k))`"),
    reason(Operand, "token in a SQL/JSON expression", &["("], FailClosed, "( after a keyword that is no function name, in a JSON aggregate: `json_objectagg(between(k) : b)`"),
    reason(Operand, EXPRESSION, OTHER_STARTS, FailClosed, "a reserved keyword that starts another construct: `SELECT where FROM t`, `f(with)`"),
    reason(Operand, EXPRESSION, &[":"], FailClosed, "`:` after the keyword `case`: `json_objectagg(case : b)`"),
    reason(Operand, "token in a CASE expression", &[":"], FailClosed, "`:` after `case(k)`: `json_objectagg(case(k) : b)`"),
    reason(Operand, CALL_CLAUSE, &["OVER"], FailClosed, "a window with a kind the oracle rejects: `OVER (PARTITION BY all ...)`"),
    reason(Operand, STATEMENT, STATEMENT_STARTS, FailClosed, "an unbuilt statement with a kind the oracle rejects: `INSERT INTO t VALUES (all)`"),
    // M3a-2 built FROM (parser/from.rs): what follows it, and the FROM
    // items it does not build, in every family.
    reason(Alone, FROM_CLAUSE, &["WHERE", "GROUP"], Slice("M3a-1"), "WHERE or GROUP BY after FROM: `SELECT a FROM t WHERE b`"),
    reason(Alone, FROM_CLAUSE, &["ORDER", "OFFSET", "FOR"], Slice("M3c-2"), "ORDER BY, LIMIT, OFFSET or locking after FROM: `SELECT a FROM r FOR UPDATE`"),
    reason(Alone, JOIN, JOIN_KEYWORDS, Slice("M3a-3"), "a join: `SELECT * FROM r JOIN q ON a`"),
    reason(Alone, PAREN_JOIN, &["("], Slice("M3a-3"), "a parenthesized join: `SELECT * FROM (t JOIN u ON a) AS x`"),
    reason(Alone, FUNC_FROM, FUNC_TOKENS, Slice("M3a-4"), "a function table: `SELECT * FROM unnest(a, b) WITH ORDINALITY`"),
    reason(Alone, SUBQUERY, &["VALUES"], Slice("M3a-5"), "VALUES in FROM: `SELECT * FROM (VALUES (a, b)) AS x (y, z)`"),
    reason(Alone, TABLE_FUNC, &["XMLTABLE"], Slice("M3c-4"), "XMLTABLE: `SELECT * FROM XMLTABLE (...) AS x`"),
    reason(Alone, TABLE_FUNC, &["JSON_TABLE"], Slice("M3c-5"), "JSON_TABLE: `SELECT * FROM JSON_TABLE (...) AS jt`"),
    reason(Context, FROM_CLAUSE, &["WHERE", "GROUP"], Slice("M3a-1"), "WHERE or GROUP BY after FROM in a context: `SELECT (SELECT a FROM t WHERE b)`"),
    reason(Context, FROM_CLAUSE, &["UNION"], Slice("M3c-1"), "a set operation after FROM: `SELECT a FROM t UNION SELECT 1`"),
    reason(Context, FROM_CLAUSE, &["ORDER", "OFFSET", "FOR"], Slice("M3c-2"), "ORDER BY, LIMIT, OFFSET or locking after FROM in a context"),
    reason(Context, FROM_CLAUSE, FROM_CLAUSES, FailClosed, "a clause after FROM in a context the row may not be in: `SELECT a FROM t ORDER BY b UNION SELECT 1`"),
    reason(Context, JOIN, JOIN_KEYWORDS, Slice("M3a-3"), "a join in a context: `SELECT (SELECT * FROM r JOIN q ON a)`"),
    reason(Context, PAREN_JOIN, &["("], Slice("M3a-3"), "a parenthesized join in a context"),
    reason(Context, PAREN_JOIN, &["("], FailClosed, "a parenthesized join or a SELECT the oracle rejects in FROM: `SELECT * FROM (DELETE FROM t) s`"),
    reason(Context, FUNC_FROM, FUNC_TOKENS, Slice("M3a-4"), "a function table in a context"),
    reason(Context, TABLE_FUNC, &["XMLTABLE"], Slice("M3c-4"), "XMLTABLE in a context"),
    reason(Context, TABLE_FUNC, &["JSON_TABLE"], Slice("M3c-5"), "JSON_TABLE in a context"),
    reason(Context, "a set operation or clause after a subquery", &["UNION"], Slice("M3c-1"), "a set operation after a parenthesized FROM subquery: `SELECT * FROM ((SELECT 1) UNION SELECT 1) s`"),
    reason(Context, "token inside parentheses", &["UNION"], Slice("M3c-1"), "a set operation after a parenthesized SELECT in an expression"),
    reason(Keyword, FROM_CLAUSE, &["WHERE", "GROUP", "HAVING"], Slice("M3a-1"), "a FROM list, then WHERE, GROUP BY or HAVING: `SELECT * FROM r where z`"),
    reason(Keyword, FROM_CLAUSE, &["ORDER", "LIMIT", "OFFSET", "FOR"], Slice("M3c-2"), "a FROM list, then LIMIT, OFFSET or locking: `SELECT * FROM r limit z`"),
    reason(Keyword, FROM_CLAUSE, FROM_CLAUSES, FailClosed, "a FROM list, then a clause keyword and a name the oracle rejects: `SELECT * FROM r group z`"),
    reason(Keyword, JOIN, JOIN_KEYWORDS, Slice("M3a-3"), "a join, then a keyword the oracle takes"),
    reason(Keyword, JOIN, JOIN_KEYWORDS, FailClosed, "a join keyword and a name, or a join then a keyword the oracle rejects: `SELECT * FROM r cross z`"),
    reason(Keyword, PAREN_JOIN, &["("], Slice("M3a-3"), "a parenthesized join, then a keyword the oracle takes"),
    reason(Keyword, PAREN_JOIN, &["("], FailClosed, "a parenthesized join, then a keyword the oracle rejects"),
    reason(Keyword, FUNC_FROM, FUNC_TOKENS, Slice("M3a-4"), "a function table, then a keyword the oracle takes (an alias)"),
    reason(Keyword, FUNC_FROM, FUNC_TOKENS, FailClosed, "a function table, then a keyword the oracle rejects"),
    reason(Keyword, SUBQUERY, &["VALUES"], Slice("M3a-5"), "VALUES in FROM, then a keyword the oracle takes"),
    reason(Keyword, SUBQUERY, &["VALUES"], FailClosed, "VALUES in FROM, then a keyword the oracle rejects"),
    reason(Keyword, TABLE_FUNC, &["XMLTABLE"], Slice("M3c-4"), "XMLTABLE, then a keyword the oracle takes"),
    reason(Keyword, TABLE_FUNC, &["JSON_TABLE"], Slice("M3c-5"), "JSON_TABLE, then a keyword the oracle takes"),
    reason(Keyword, TABLE_FUNC, &["XMLTABLE", "JSON_TABLE"], FailClosed, "XMLTABLE or JSON_TABLE, then a keyword the oracle rejects"),
    reason(Operand, FROM_CLAUSE, &["WHERE", "GROUP"], Slice("M3a-1"), "WHERE or GROUP BY after FROM: `SELECT DEFAULT FROM t WHERE b`"),
    reason(Operand, FROM_CLAUSE, &["ORDER", "OFFSET", "FOR"], Slice("M3c-2"), "ORDER BY, LIMIT, OFFSET or locking after FROM"),
    reason(Operand, FROM_CLAUSE, FROM_CLAUSES, FailClosed, "a clause after FROM with a kind the oracle rejects: `SELECT all FROM t WHERE b`"),
    reason(Operand, JOIN, JOIN_KEYWORDS, Slice("M3a-3"), "a join: `SELECT * FROM r JOIN q ON DEFAULT`"),
    reason(Operand, JOIN, JOIN_KEYWORDS, FailClosed, "a join with a kind the oracle rejects"),
    reason(Operand, PAREN_JOIN, &["("], Slice("M3a-3"), "a parenthesized join: `SELECT * FROM (t JOIN u ON true)`"),
    reason(Operand, PAREN_JOIN, &["("], FailClosed, "a parenthesized join, or a sub-statement the oracle rejects in FROM: `SELECT * FROM (DELETE FROM t) s`"),
    reason(Operand, FUNC_FROM, FUNC_TOKENS, Slice("M3a-4"), "a function table: `SELECT * FROM f() AS g`"),
    reason(Operand, FUNC_FROM, FUNC_TOKENS, FailClosed, "a function table with a kind the oracle rejects"),
    reason(Operand, SUBQUERY, &["VALUES", "TABLE"], Slice("M3a-5"), "VALUES or TABLE in FROM: `SELECT * FROM (TABLE t) AS x`"),
    reason(Operand, SUBQUERY, &["WITH"], Slice("M3b-1"), "a WITH subquery in FROM: `SELECT * FROM (WITH q AS (SELECT 1) SELECT * FROM q) AS x`"),
    reason(Operand, SUBQUERY, &["VALUES"], FailClosed, "VALUES in FROM with a kind the oracle rejects"),
    reason(Operand, TABLE_FUNC, &["XMLTABLE"], Slice("M3c-4"), "XMLTABLE: `SELECT * FROM XMLTABLE(...)`"),
    reason(Operand, TABLE_FUNC, &["JSON_TABLE"], Slice("M3c-5"), "JSON_TABLE: `SELECT * FROM JSON_TABLE(...)`"),
    reason(Operand, TABLE_FUNC, &["XMLTABLE", "JSON_TABLE"], FailClosed, "XMLTABLE or JSON_TABLE with a kind the oracle rejects"),
    reason(Operand, AFTER_TARGET, &["UNION"], Slice("M3c-1"), "a set operation after a sub-statement's target list: `SELECT * FROM (SELECT 1 UNION SELECT 2) AS x`"),
    reason(Operand, AFTER_TARGET, &["ORDER"], Slice("M3c-2"), "ORDER BY after a sub-statement's target list: `SELECT * FROM (SELECT 1 ORDER BY 1 LIMIT 1) AS x`"),
    reason(Operand, EXPRESSION, &["WHERE", "HAVING"], Slice("M3a-1"), "an empty target list, then WHERE or HAVING: `SELECT where(k) IN (SELECT b FROM r)`"),
    reason(Operand, EXPRESSION, &["LIMIT", "OFFSET"], Slice("M3c-2"), "an empty target list, then LIMIT or OFFSET: `SELECT limit(k) IN (SELECT b FROM r)`"),
    reason(Keyword, AFTER_TARGET, &["WHERE", "HAVING"], Slice("M3a-1"), "a subquery with a FROM as a target, then WHERE or HAVING: `SELECT (SELECT a FROM r x) where z`"),
    reason(Keyword, AFTER_TARGET, &["LIMIT", "OFFSET"], Slice("M3c-2"), "a subquery with a FROM as a target, then LIMIT or OFFSET: `SELECT (SELECT a FROM r x) limit z`"),
    reason(Keyword, AFTER_TARGET, &["EXCEPT", "FETCH", "FOR", "GROUP", "INTERSECT", "OPERATOR", "ORDER", "UNION", "WINDOW"], FailClosed, "a subquery with a FROM as a target, then a clause keyword and a name the oracle rejects: `SELECT (SELECT a FROM r x) group z`"),
    reason(Operand, EXPRESSION, &["VARIADIC"], FailClosed, "VARIADIC at an expression start: `TABLESAMPLE bernoulli (f(VARIADIC k))`"),
    reason(Operand, SAMPLE, &["("], FailClosed, "( after a keyword that is no function name, in TABLESAMPLE: `TABLESAMPLE bernoulli (between(k))`"),
];

/// The row of [`REASONS`] that explains an Unsupported case, if one does.
fn reason_of(family: Family, oracle_ok: bool, feature: &str) -> Option<usize> {
    let (context, token) = split_feature(feature)?;
    REASONS.iter().position(|r| {
        r.family == family
            && r.context == context
            && r.why.oracle_ok() == oracle_ok
            && r.tokens.contains(&token.as_str())
    })
}

/// An Unsupported feature text's context and its token, in upper case.
fn split_feature(feature: &str) -> Option<(&str, String)> {
    let (context, rest) = feature.split_once(" starting with '")?;
    let (token, _) = rest.rsplit_once("' (")?;
    Some((context, token.to_ascii_uppercase()))
}

/// The Unsupported cases of one family, per row of [`REASONS`], and the
/// ones no row explains, grouped by context, token and verdict.
struct Reasons {
    counts: Vec<usize>,
    /// `(group, count, first case)` per group of unexplained cases.
    unexplained: Vec<(String, usize, String)>,
}

impl Reasons {
    fn new() -> Self {
        Reasons {
            counts: vec![0; REASONS.len()],
            unexplained: Vec::new(),
        }
    }

    /// Count one case if pg-parser returned Unsupported for it.
    fn record(
        &mut self,
        family: Family,
        row: &Statement,
        sql: &str,
        oracle_ok: bool,
        pure: &pg_parser::Result<pg_parser::protobuf::ParseResult>,
    ) {
        let Err(pg_parser::Error::Unsupported { feature, .. }) = pure else {
            return;
        };
        if let Some(i) = reason_of(family, oracle_ok, feature) {
            self.counts[i] += 1;
            return;
        }
        let group = match split_feature(feature) {
            Some((context, token)) => {
                format!("{context} at {token:?} (oracle accepts: {oracle_ok})")
            }
            None => format!("{feature} (oracle accepts: {oracle_ok})"),
        };
        match self.unexplained.iter_mut().find(|(g, _, _)| *g == group) {
            Some((_, n, _)) => *n += 1,
            None => {
                self.unexplained
                    .push((group, 1, format!("{}:{} {sql:?}", family.prefix(), row.id)))
            }
        }
    }

    /// Print the family's rows, with a notice for a row no case reached.
    fn print(&self, family: Family) {
        println!();
        println!("{}: Unsupported cases by reason", family.prefix());
        for (r, n) in REASONS.iter().zip(&self.counts) {
            if r.family == family {
                println!("  {n:>6}  {:?}: {}", r.why, r.label);
                if *n == 0 {
                    println!(
                        "NOTICE no {} case is Unsupported for {:?}: remove the row (its construct is built)",
                        family.prefix(),
                        r.label
                    );
                }
            }
        }
    }

    /// Fail on a case no row explains.
    fn assert_explained(&self) {
        assert!(
            self.unexplained.is_empty(),
            "{} groups of Unsupported cases match no row of REASONS; add a row:\n{}",
            self.unexplained.len(),
            self.unexplained
                .iter()
                .map(|(g, n, first)| format!("{n:>6}  {g}: {first}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// Every row, in [`all_rows`] order: the index a tally uses.
fn rows() -> Vec<&'static Statement> {
    all_rows().collect()
}

fn lane_index(lane: Lane) -> usize {
    LANES
        .iter()
        .position(|&l| l == lane)
        .unwrap_or_else(|| panic!("{lane:?} not in LANES"))
}

/// Every case of `family` for `row`: `(part, sql)`, `part` the row of the
/// printed table it counts in.
fn cases(
    family: Family,
    row: &Statement,
    kinds: &Kinds,
    keywords: &[(String, String)],
) -> Vec<(String, String)> {
    let plain = row.plain();
    let mut out = Vec::new();
    match family {
        Family::Alone => {
            out.push(("plain".to_owned(), plain.clone()));
            out.push(("then-select".to_owned(), format!("{plain}; SELECT 1")));
        }
        Family::Context => {
            for ctx in CONTEXTS {
                let allowed = if row.allowed.contains(&ctx) {
                    "allowed"
                } else {
                    "rejected"
                };
                out.push((
                    format!("{}/{allowed}", ctx.id()),
                    ctx.template().replace("{}", &plain),
                ));
            }
        }
        Family::Operand => {
            for (slot, &kind) in row.slots.iter().enumerate() {
                for k in kinds.of(kind) {
                    out.push((
                        format!("{}/{}", kind.label(), k.group),
                        row.with_slot(Some(slot), &k.text),
                    ));
                }
            }
        }
        Family::Keyword => {
            for (name, category) in keywords {
                let category = category.trim_end_matches("_KEYWORD").to_ascii_lowercase();
                for kw in [name.clone(), name.to_ascii_uppercase()] {
                    out.push((format!("{category}/bare"), format!("{plain} {kw}")));
                    out.push((format!("{category}/completed"), format!("{plain} {kw} z")));
                }
            }
        }
    }
    out
}

/// How many cases `family` has for `row`.
fn per_row(family: Family, row: &Statement, kinds: &Kinds) -> usize {
    match family {
        Family::Alone => 2,
        Family::Context => CONTEXTS.len(),
        Family::Operand => row.slots.iter().map(|&s| kinds.of(s).len()).sum(),
        Family::Keyword => KEYWORD_COUNT * 2 * 2,
    }
}

/// The counts of one family: per row (the baseline lines), per printed
/// part, and the failing cases per lane.
struct Tally {
    by_row: Vec<Counts>,
    parts: Vec<(String, Counts)>,
    /// One line per failing case, per lane in [`LANES`] order.
    failures: Vec<Vec<String>>,
    family: Family,
    /// Every Unsupported case, by row of [`REASONS`].
    reasons: Reasons,
    /// Context cases where the oracle's verdict is not the row's
    /// `allowed` list's.
    verdicts: Vec<String>,
}

impl Tally {
    fn new(family: Family) -> Self {
        Tally {
            by_row: vec![Counts::default(); rows().len()],
            parts: Vec::new(),
            failures: vec![Vec::new(); LANES.len()],
            family,
            reasons: Reasons::new(),
            verdicts: Vec::new(),
        }
    }

    /// Count one case of the row at `index` of [`rows`].
    fn record(&mut self, index: usize, part: &str, sql: &str, oracle_ok: bool, o: &Outcome) {
        let row = rows()[index];
        self.by_row[index].add(oracle_ok, o);
        let at = match self.parts.iter().position(|(p, _)| p == part) {
            Some(at) => at,
            None => {
                self.parts.push((part.to_owned(), Counts::default()));
                self.parts.len() - 1
            }
        };
        self.parts[at].1.add(oracle_ok, o);
        if let Some(d) = failure_detail(o) {
            self.failures[lane_index(row.lane)]
                .push(format!("{} {sql:?}: {d}", self.family.key(row.id)));
        }
    }

    /// The counts of `lane`'s rows, in table order.
    fn lane_counts(&self, lane: Lane) -> Vec<Counts> {
        rows()
            .iter()
            .zip(&self.by_row)
            .filter(|(r, _)| r.lane == lane)
            .map(|(_, c)| *c)
            .collect()
    }
}

fn run_family(family: Family) -> Tally {
    let kinds = Kinds::new();
    let keywords = kwlist_keywords();
    let mut tally = Tally::new(family);
    for (i, row) in rows().into_iter().enumerate() {
        for (part, sql) in cases(family, row, &kinds, &keywords) {
            let case = run_case(&sql);
            tally.record(i, &part, &sql, case.oracle_ok, &case.outcome);
            tally
                .reasons
                .record(family, row, &sql, case.oracle_ok, &case.pure);
            if family == Family::Context && part.ends_with("/allowed") != case.oracle_ok {
                tally.verdicts.push(format!(
                    "context:{} {part}: the oracle {} {sql:?}",
                    row.id,
                    if case.oracle_ok { "accepts" } else { "rejects" }
                ));
            }
        }
    }
    tally
}

/// The baseline keys of `lane` in `family`, one per row, in table order.
fn lane_keys(lane: Lane, family: Family) -> Vec<String> {
    lane.rows().iter().map(|r| family.key(r.id)).collect()
}

/// A lane's baseline file: the pinned lines of each family, in
/// [`FAMILIES`] order, each in the lane table's order.
fn parse_lane_baseline(lane: Lane, text: &str) -> Result<Vec<Vec<usize>>, String> {
    let groups: Vec<Group> = FAMILIES
        .iter()
        .map(|&family| Group {
            keys: lane_keys(lane, family),
            total: family.key("total"),
        })
        .collect();
    sweep::parse_baseline(&lane.baseline_path(), text, &groups)
}

/// The gate of `family` for `lane`, against its pinned lines `pinned`.
fn gate(tally: &Tally, lane: Lane, pinned: &[usize]) -> Result<Vec<String>, Vec<String>> {
    sweep::gate(
        &lane.baseline_path(),
        &tally.family.key("total"),
        &lane_keys(lane, tally.family),
        &tally.lane_counts(lane),
        pinned,
        &tally.failures[lane_index(lane)],
    )
}

fn print_tables(tally: &Tally) {
    let family = tally.family;
    header(&format!("{}: row", family.prefix()));
    for lane in LANES {
        for (r, c) in lane.rows().iter().zip(tally.lane_counts(lane)) {
            row(&format!("{}/{}", lane.id(), family.key(r.id)), &c);
        }
    }
    for lane in LANES {
        let label = format!("{}/{}", lane.id(), family.key("total"));
        row(&label, &sum_counts(&tally.lane_counts(lane)));
    }
    row(&family.key("total"), &sum_counts(&tally.by_row));
    println!();
    header(&format!("{}: part", family.prefix()));
    for (part, c) in &tally.parts {
        row(part, c);
    }
}

/// Sweep one family, print its tables and apply each lane's gate.
fn sweep_family(family: Family) {
    let baselines: Vec<Vec<Vec<usize>>> = LANES
        .iter()
        .map(|&lane| parse_lane_baseline(lane, lane.baseline()).unwrap_or_else(|e| panic!("{e}")))
        .collect();
    let started = std::time::Instant::now();
    let tally = on_big_stack(|| run_family(family));
    println!("{} sweep: {:?}", family.prefix(), started.elapsed());
    print_tables(&tally);
    tally.reasons.print(family);

    let kinds = Kinds::new();
    for (r, c) in rows().iter().zip(&tally.by_row) {
        assert_eq!(
            c.total(),
            per_row(family, r, &kinds),
            "{}: cases generated",
            family.key(r.id)
        );
    }
    assert!(
        tally.verdicts.is_empty(),
        "{} context cases where the oracle disagrees with the row's allowed contexts:\n{}",
        tally.verdicts.len(),
        tally.verdicts.join("\n")
    );
    for (lane, pinned) in LANES.iter().zip(&baselines) {
        let what = format!("{} {}", lane.baseline_path(), family.prefix());
        expect_gate(&what, gate(&tally, *lane, &pinned[family.index()]));
    }
    tally.reasons.assert_explained();
}

/// Each lane table is well formed: 6 to 24 rows, every row in its file's
/// lane, ids unique over all lanes and usable as baseline ids, at most 4
/// slots and one kind per slot, a non-empty context list, and a nesting
/// generator whose frame has one `{}` and whose shape costs a level.
#[test]
fn statement_tables_are_well_formed() {
    let all = rows();
    for lane in LANES {
        let n = lane.rows().len();
        assert!((6..=24).contains(&n), "{}: {n} rows", lane.id());
        for r in lane.rows() {
            assert_eq!(r.lane, lane, "{} is in {}.rs", r.id, lane.id());
        }
    }
    for (i, r) in all.iter().enumerate() {
        assert!(
            all[..i].iter().all(|g| g.id != r.id),
            "row id {} appears twice",
            r.id
        );
        assert!(
            r.id != "total" && !r.id.contains(' ') && !r.id.contains(':') && !r.id.is_empty(),
            "row id {:?} cannot be a baseline id",
            r.id
        );
        assert!(r.slot_count() <= 4, "{}: more than 4 slots", r.id);
        assert_eq!(r.slots.len(), r.slot_count(), "{}: one kind per slot", r.id);
        assert!(!r.allowed.is_empty(), "{}: no context", r.id);
        if let Some(n) = r.nest {
            assert_eq!(n.frame.outer.matches("{}").count(), 1, "{}: frame", r.id);
            assert!(n.shape.levels >= 1, "{}: levels", r.id);
        }
    }
}

/// The cases compose as the module doc says.
#[test]
fn cases_compose_as_documented() {
    let by_id = |id: &str| {
        all_rows()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("no row {id}"))
    };
    let kinds = Kinds::new();
    let keywords = kwlist_keywords();
    let has = |family: Family, id: &str, sql: &str| {
        let all = cases(family, by_id(id), &kinds, &keywords);
        assert!(
            all.iter().any(|(_, s)| s == sql),
            "{family:?} {id}: no case {sql:?}"
        );
    };
    has(Alone, "select-where", "SELECT a FROM t WHERE b");
    has(Alone, "select-where", "SELECT a FROM t WHERE b; SELECT 1");
    has(
        Alone,
        "insert-target-source",
        "INSERT INTO r AS x (y) OVERRIDING SYSTEM VALUE SELECT 1",
    );
    has(Context, "table", "SELECT (TABLE r)");
    has(Context, "table", "SELECT * FROM (TABLE r) s");
    has(
        Context,
        "values",
        "WITH w AS (VALUES (a, b), (c, 1)) SELECT 1",
    );
    has(
        Context,
        "insert-values",
        "INSERT INTO v INSERT INTO t VALUES (a)",
    );
    has(
        Context,
        "select-where",
        "SELECT a FROM t WHERE b UNION SELECT 1",
    );
    has(
        Context,
        "select-where",
        "SELECT 1 UNION SELECT a FROM t WHERE b",
    );
    has(
        Context,
        "with-la-time",
        "(WITH time AS (SELECT a) SELECT * FROM time)",
    );
    has(Keyword, "delete-plain", "DELETE FROM t RETURNING");
    has(Keyword, "delete-plain", "DELETE FROM t returning z");
    has(
        Operand,
        "select-where",
        "SELECT a FROM t WHERE k BETWEEN 1 AND 2",
    );
    has(Operand, "select-where", "SELECT k.* FROM t WHERE b");
    has(
        Operand,
        "select-where",
        "SELECT a FROM t WHERE coalesce(k, 1)",
    );
    has(Operand, "select-where", "SELECT a FROM t WHERE DEFAULT");
    has(
        Operand,
        "from-relation",
        "SELECT * FROM LATERAL (SELECT 1) s",
    );
    has(
        Operand,
        "from-alias-columns",
        "SELECT * FROM t AS ordinality (y)",
    );
    has(
        Operand,
        "cte-basic",
        "WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM r",
    );
    for family in FAMILIES {
        for r in all_rows() {
            assert_eq!(
                cases(family, r, &kinds, &keywords).len(),
                per_row(family, r, &kinds),
                "{} cases",
                family.key(r.id)
            );
        }
    }
    assert_eq!(
        kinds.expr.len(),
        2018 + EXTRA_EXPR_KINDS.len() + special_lanes::all_forms().count()
    );
    assert_eq!(kinds.name.len(), KEYWORD_COUNT + NAME_KINDS.len());
}

/// Family alone: each row, and each row then another statement. The
/// oracle accepts every row.
#[test]
fn every_row_alone() {
    for r in all_rows() {
        let sql = r.plain();
        assert!(
            pg_query::parse(&sql).is_ok(),
            "{}: the oracle rejects {sql:?}",
            r.id
        );
    }
    sweep_family(Alone);
}

/// Family context: each row in each statement context; the oracle
/// accepts it in exactly the row's allowed contexts.
#[test]
fn every_row_in_every_context() {
    sweep_family(Context);
}

/// Family operand: each kind in each slot of each row.
#[test]
fn every_kind_in_every_slot() {
    sweep_family(Operand);
}

/// Family kw: each kwlist.h keyword after each row.
#[test]
fn every_keyword_after_every_row() {
    sweep_family(Keyword);
}

/// Each nesting generator builds SQL the oracle accepts at levels 1 to 3,
/// and pg-parser gives the same tree or Unsupported. Every nesting shape
/// the M3 milestone names has a generator.
#[test]
fn nesting_builds_valid_sql() {
    for name in [
        "from-subquery",
        "from-lateral",
        "join-chain",
        "join-parens",
        "union-chain",
        "select-parens",
        "with-in-with",
        "over-in-partition",
        "dml-cte-in-dml-cte",
        "json-table-nested-path",
    ] {
        assert!(
            all_rows().any(|r| r.nest.is_some_and(|n| n.shape.name == name)),
            "no nesting generator {name}"
        );
    }
    let join = all_rows()
        .find(|r| r.id == "from-join-on")
        .unwrap_or_else(|| panic!("no row from-join-on"));
    assert_eq!(
        join.nested_sql(2).as_deref(),
        Some("SELECT * FROM t JOIN u ON true JOIN u ON true")
    );
    assert_eq!(join.nested_sql(0).as_deref(), Some("SELECT * FROM t"));
    let mut checked = 0;
    on_big_stack(|| {
        for r in all_rows() {
            for depth in 1..=3 {
                let Some(sql) = r.nested_sql(depth) else {
                    continue;
                };
                let case = run_case(&sql);
                assert!(
                    case.oracle_ok,
                    "{} level {depth}: the oracle rejects {sql:?}",
                    r.id
                );
                assert!(
                    matches!(case.outcome, Outcome::Equal | Outcome::Unsupported),
                    "{} level {depth} {sql:?}: {:?}",
                    r.id,
                    case.outcome
                );
                checked += 1;
            }
        }
    });
    assert_eq!(checked, 10 * 3, "nesting cases");
}

/// A baseline text for `lane` with every line set to 1.
fn ones_baseline(lane: Lane) -> String {
    let n = lane.rows().len();
    FAMILIES
        .iter()
        .flat_map(|&family| {
            lane_keys(lane, family)
                .into_iter()
                .map(|k| format!("{k} unsupported=1\n"))
                .chain([format!("{} unsupported={n}\n", family.key("total"))])
        })
        .collect()
}

/// The lane baseline parser is strict: every key once, no unknown key
/// (another lane's row included), each total the sum of its lines.
#[test]
fn baseline_parser_is_strict() {
    for lane in LANES {
        let n = lane.rows().len();
        let good = ones_baseline(lane);
        assert_eq!(parse_lane_baseline(lane, &good), Ok(vec![vec![1; n]; 4]));
        for family in FAMILIES {
            let first = family.key(lane.rows()[0].id);
            let total = family.key("total");
            let missing = good.replacen(&format!("{first} unsupported=1\n"), "", 1);
            assert!(
                parse_lane_baseline(lane, &missing).is_err(),
                "{first}: missing"
            );
            let twice = format!("{good}{first} unsupported=1\n");
            assert!(parse_lane_baseline(lane, &twice).is_err(), "{first}: twice");
            let unknown = format!("{good}{} unsupported=0\n", family.key("nope"));
            assert!(parse_lane_baseline(lane, &unknown).is_err(), "unknown id");
            let no_total = good.replacen(&format!("{total} unsupported={n}\n"), "", 1);
            assert_ne!(no_total, good);
            assert!(
                parse_lane_baseline(lane, &no_total).is_err(),
                "{total}: missing"
            );
            let bad_total = good.replacen(
                &format!("{total} unsupported={n}\n"),
                &format!("{total} unsupported=0\n"),
                1,
            );
            assert_ne!(bad_total, good);
            assert!(
                parse_lane_baseline(lane, &bad_total).is_err(),
                "{total}: wrong"
            );
        }
        let garbage = good.replacen("unsupported=1", "unsupported=x", 1);
        assert!(parse_lane_baseline(lane, &garbage).is_err(), "a bad number");
        // A line of another lane's row fails: each lane pins its own rows.
        let other = LANES
            .iter()
            .find(|&&l| l != lane)
            .unwrap_or_else(|| panic!("one lane only"));
        let stray = format!("{good}alone:{} unsupported=0\n", other.rows()[0].id);
        assert!(
            parse_lane_baseline(lane, &stray).is_err(),
            "another lane's id"
        );
    }
}

/// The ratchet: a rise fails, a fall passes with a notice to lower the
/// lane's file, equal is silent, in every family.
#[test]
fn gate_is_a_ratchet() {
    for family in FAMILIES {
        for lane in LANES {
            let at = rows()
                .iter()
                .position(|r| r.lane == lane)
                .unwrap_or_else(|| panic!("{lane:?} has no row"));
            let mut tally = Tally::new(family);
            tally.record(at, "plain", "TABLE x", true, &Outcome::Unsupported);
            let n = lane.rows().len();
            let mut pinned = vec![0; n];
            let err = gate(&tally, lane, &pinned).expect_err("a rise fails");
            assert!(
                err.iter()
                    .any(|e| e.contains("rose above baseline=0")
                        && e.contains(&lane.baseline_path())),
                "{err:?}"
            );
            pinned[0] = 1;
            assert_eq!(gate(&tally, lane, &pinned), Ok(vec![]), "equal is silent");
            pinned[0] = 2;
            let notices = gate(&tally, lane, &pinned).expect("a fall passes");
            assert_eq!(notices.len(), 1);
            let line = format!("`{} unsupported=1`", family.key(lane.rows()[0].id));
            assert!(
                notices[0].contains(&format!("lower {}", lane.baseline_path()))
                    && notices[0].contains(&line),
                "{notices:?}"
            );
        }
    }
}

/// Every failure bucket fails the gate, even under a generous baseline: a
/// real tree difference and a real fail-open from `classify`, a depth hit
/// and an oracle error. Both-reject passes.
#[test]
fn gate_fails_on_every_failure_bucket() {
    let oracle = pg_query::parse("SELECT 1 AS a").map(|r| r.protobuf);
    let pure = pg_parser::parse("SELECT 1 AS b").map(|r| r.protobuf);
    let differs = classify("SELECT 1 AS a", &oracle, &pure);
    assert!(matches!(differs, Outcome::Mismatch(_)), "{differs:?}");
    let sql = "DELETE FROM t RETURNING";
    let rejected = pg_query::parse(sql).map(|r| r.protobuf);
    assert!(rejected.is_err(), "the oracle rejects a bare RETURNING");
    let accepted = pg_parser::parse("SELECT 1").map(|r| r.protobuf);
    let open = classify(sql, &rejected, &accepted);
    assert!(matches!(open, Outcome::FailOpen(_)), "{open:?}");
    let generous = [usize::MAX / 2; 24];
    for family in FAMILIES {
        for outcome in [
            differs.clone(),
            open.clone(),
            Outcome::Depth,
            Outcome::OracleError("injected".to_owned()),
        ] {
            for lane in LANES {
                let at = rows()
                    .iter()
                    .position(|r| r.lane == lane)
                    .unwrap_or_else(|| panic!("{lane:?} has no row"));
                let mut tally = Tally::new(family);
                tally.record(at, "plain", sql, false, &outcome);
                let n = lane.rows().len();
                let err = gate(&tally, lane, &generous[..n])
                    .expect_err("a failure bucket must fail the gate");
                let key = family.key(lane.rows()[0].id);
                assert!(err.iter().any(|e| e.contains(&key)), "{outcome:?}: {err:?}");
                // Another lane's gate does not see this lane's failure.
                let other = LANES
                    .iter()
                    .copied()
                    .find(|&l| l != lane)
                    .unwrap_or_else(|| panic!("one lane only"));
                let m = other.rows().len();
                assert!(gate(&tally, other, &generous[..m]).is_ok());
            }
        }
        let mut tally = Tally::new(family);
        tally.record(0, "plain", sql, false, &Outcome::Equal);
        let n = LANES[0].rows().len();
        assert!(
            gate(&tally, LANES[0], &generous[..n]).is_ok(),
            "both-reject passes"
        );
    }
}

/// A reason row matches by family, context, token (any case) and the
/// oracle's verdict, and a case no row explains fails the check.
#[test]
fn reasons_match_exactly_and_fail_when_unexplained() {
    let at = |context: &str, token: &str| {
        format!("{context} starting with '{token}' (not in the seed grammar yet)")
    };
    let delete = REASONS
        .iter()
        .position(|r| {
            r.family == Alone
                && r.context == STATEMENT
                && r.tokens.contains(&"DELETE")
                && r.why.oracle_ok()
        })
        .unwrap_or_else(|| panic!("no alone DELETE row"));
    assert_eq!(
        reason_of(Alone, true, &at(STATEMENT, "delete")),
        Some(delete)
    );
    assert_eq!(
        reason_of(Alone, true, &at(STATEMENT, "DELETE")),
        Some(delete)
    );
    // The wrong verdict, family, token or context matches no row.
    assert_ne!(
        reason_of(Alone, false, &at(STATEMENT, "DELETE")),
        Some(delete)
    );
    assert_ne!(
        reason_of(Keyword, true, &at(STATEMENT, "DELETE")),
        Some(delete)
    );
    assert_eq!(reason_of(Alone, true, &at(STATEMENT, "CREATE")), None);
    assert_eq!(reason_of(Alone, true, &at(AFTER_TARGET, "DELETE")), None);
    let unsupported: pg_parser::Result<pg_parser::protobuf::ParseResult> =
        Err(pg_parser::Error::Unsupported {
            feature: at(STATEMENT, "CREATE"),
            offset: 0,
        });
    let row = rows()[0];
    let mut reasons = Reasons::new();
    reasons.record(Alone, row, "CREATE TABLE t ()", true, &unsupported);
    assert_eq!(reasons.unexplained.len(), 1);
    // `assert_explained`, not `print`: `print` would also show every other
    // row's "no case ... remove the row" notice for this one synthetic
    // case, which would read as dead rows in a real run's output (as in
    // operator_pairs.rs since M2e-13).
    let failed = std::panic::catch_unwind(|| reasons.assert_explained());
    assert!(failed.is_err(), "an unexplained case fails the check");
    // A case that is not Unsupported is not counted.
    let mut reasons = Reasons::new();
    let ok = pg_parser::parse("SELECT 1").map(|r| r.protobuf);
    reasons.record(Alone, row, "SELECT 1", true, &ok);
    assert!(reasons.unexplained.is_empty() && reasons.counts.iter().all(|&n| n == 0));
}

/// The child side of the stack checker ([`common::stack::child_main`]):
/// does nothing in a normal run.
#[test]
fn stack_child() {
    stack::child_main();
}

/// The checker's rule fails a fake `Ok` past `max_depth`, an `Ok` with no
/// height, a non-flat `Ok` at 10^5 repeats and any other error; it passes
/// RecursionLimit everywhere, a short `Ok` past `max_depth`, and a flat
/// `Ok` at 10^5 (report akuq8j item 2).
#[test]
fn stack_judge_fails_on_a_fake_ok() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let limit = format!("RecursionLimit {{ limit: {max}, offset: 9 }}");
    let tall = format!("Ok height={}", max + 1);
    for depth in stack::DEPTHS {
        assert_eq!(stack::judge(depth, false, &limit, max), Ok(()), "{depth:?}");
        assert!(stack::judge(depth, false, "Ok", max).is_err(), "no height");
        assert!(
            stack::judge(depth, false, "Syntax { offset: 1 }", max).is_err(),
            "another error"
        );
    }
    let fake = stack::judge(Depth::PastMax, false, &tall, max);
    assert!(
        fake.as_ref()
            .is_err_and(|e| e.contains("Ok past max_depth")),
        "{fake:?}"
    );
    assert_eq!(stack::judge(Depth::AtMax, false, &tall, max), Ok(()));
    assert_eq!(
        stack::judge(Depth::PastMax, false, "Ok height=3", max),
        Ok(())
    );
    assert!(stack::judge(Depth::Huge, false, "Ok height=3", max).is_err());
    assert_eq!(stack::judge(Depth::Huge, true, "Ok height=3", max), Ok(()));
    // The repeat counts honour a shape's levels: two levels a repeat reach
    // max_depth at half the repeats.
    let shape = |levels| Shape {
        name: "s",
        open: "(",
        close: ")",
        levels,
        flat: false,
    };
    assert_eq!(
        stack::repeats(&[shape(1)], max),
        [max, max + 1, stack::HUGE]
    );
    assert_eq!(
        stack::repeats(&[shape(2)], max),
        [max / 2, max / 2 + 1, stack::HUGE]
    );
    assert_eq!(
        stack::repeats(&[shape(1), shape(2)], 6),
        [4, 5, stack::HUGE]
    );
    assert_eq!(stack::mixes(3).len(), 3 + 3);
    let neg = Shape {
        name: "neg",
        open: "- ",
        close: "",
        levels: 1,
        flat: false,
    };
    let call = Shape {
        name: "call",
        open: "f(",
        close: ")",
        levels: 1,
        flat: false,
    };
    let frame = Frame {
        outer: "SELECT {}",
        base: "a",
    };
    assert_eq!(stack::nest_sql(&frame, &[neg, call], 3), "SELECT - f(- a)");
}

/// The checker end to end, on M2d shapes that parse today: a paren, a
/// prefix minus, and a flat AND chain, singly and in pairs, in child
/// processes on a 256 KiB stack. Later M3 slices call
/// [`stack::check_frame`] the same way for each nesting shape they build.
#[test]
fn stack_checker_runs_shapes_in_a_child() {
    let shapes = [
        Shape {
            name: "paren",
            open: "(",
            close: ")",
            levels: 1,
            flat: false,
        },
        Shape {
            name: "neg",
            open: "- ",
            close: "",
            levels: 1,
            flat: false,
        },
        Shape {
            name: "and",
            open: "",
            close: " AND a",
            levels: 1,
            flat: true,
        },
    ];
    let frame = Frame {
        outer: "SELECT {}",
        base: "a",
    };
    let report = stack::check_frame("stack_child", &frame, &shapes, &[]);
    assert!(report.failures.is_empty(), "{}", report.failures.join("\n"));
    // paren and neg reach the bound; the AND chain alone stays flat.
    assert_eq!(report.ok[2], 1, "{report:?}");
    assert_eq!(report.limited[2], 5, "{report:?}");
    assert!(report.limited[1] >= 2, "{report:?}");
}
