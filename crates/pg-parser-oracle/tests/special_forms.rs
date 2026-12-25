//! Every M2e special form against the oracle, in four families (M2e-0b).
//!
//! M2e builds PostgreSQL's special expressions (calls, CASE, the SQL-syntax
//! functions, arrays and rows, subqueries, XML, SQL/JSON) in seven lanes,
//! one parser module each, and several lanes run at once. This sweep is
//! their one harness. The forms are in one table per lane,
//! `tests/special_forms/<lane>.rs` ([`lanes`]), and each lane's
//! unsupported counts are pinned in its own file,
//! `corpus/special-forms/<lane>-baseline.txt`: a lane slice edits its own
//! table and its own baseline, never a file another lane edits.
//!
//! Each case is a complete statement, parsed by both parsers and sorted by
//! [`pg_parser_oracle::classify`] (the function `check --mode parse`
//! uses). A sweep of prefixes cannot see a false accept, so no case stops
//! early. A form's `{}` slots are filled with the column names `a`, `b`,
//! ... ("plain operands"), except where a family puts something else in.
//!
//! # The families
//!
//! - **alone** (`alone:<id>`, 2 cases a form): `SELECT <form>` and
//!   `SELECT (<form>)`. The oracle must accept the plain case: a table row
//!   it rejects fails the test, so a seed cannot be invalid SQL.
//! - **op** (`op:<id>`, 235 cases a form): the form as an operand of the
//!   M2d operator forms, with `k`, `l` in its slots. First in each of the
//!   229 operand slots of `tests/common/operators.rs` (`operand_slots`:
//!   each form's left, inside and right operands, and six contexts in a
//!   ternary form's first slot, so the BETWEEN lower bound), written by
//!   the same `case_operand` as `operator_pairs.rs`' operand-kind family;
//!   then in [`EXPLICIT_LOWER`]: `SELECT a BETWEEN <f> AND c`, `b + <f>`,
//!   `- <f>`, `<f> IS JSON`, `<f> IS NOT JSON` and `b IS DISTINCT FROM
//!   <f>` as the lower bound. gram.y's lower bound is a `b_expr`, which
//!   takes every c_expr but has no `IS JSON`.
//! - **operand** (`operand:<id>`, the form's slots x 2018 cases): each
//!   operand kind of `operand_kinds` (`tests/common/operators.rs`: DEFAULT,
//!   the constants, a typed literal, a parenthesis, a cast, a subscript, a
//!   qualified name, each prefix and postfix form, every kwlist.h keyword
//!   alone and in three call shapes) in each `{}` slot of the form, one
//!   slot at a time, the other slots plain. A sweep with plain names only
//!   cannot see a slot that takes the wrong kind of operand (M2d's review
//!   found `SELECT 1 BETWEEN DEFAULT AND 2` accepted that way).
//! - **kw** (`kw:<id>`, 1964 cases a form): each of the 491 kwlist.h
//!   keywords right after the form, lower and upper case, bare
//!   (`SELECT coalesce(a, 1) from`) and completed with the next name
//!   (`SELECT coalesce(a, 1) from b`), as `operator_pairs.rs`' keyword
//!   family writes them.
//!
//! **Nesting.** A row may have a nesting template; [`lanes::SpecialForm::nested`]
//! gives the expression `depth` levels deep, built without recursion. A
//! later slice uses it in the 256 KiB stack tests; here
//! [`nesting_builds_valid_sql`] checks that the oracle accepts depths 1 to
//! 3 and that pg-parser gives the same tree or Unsupported.
//!
//! **Why the op family is here and not in `operator_pairs.rs`.** The M2e-0b
//! brief also asked `operator_pairs.rs`' operand-kind family to take each
//! lane form as a kind. Those are exactly the op family's first 229 cases
//! a form. Running them there too would run them twice, and pinning them
//! in `corpus/operator-pairs-baseline.txt` would make every lane slice
//! edit that one file. So they run once, here, pinned in the lane's file,
//! and `operator_pairs.rs`' counts did not change.
//!
//! # The gate
//!
//! The shared gate of `tests/common/sweep.rs`: `mismatch`, `fail-open`,
//! `depth` and `oracle-error` must be 0 on every line; `unsupported` per
//! form and family is a ratchet, one line `<family>:<id> unsupported=<n>`
//! per form plus `<family>:total unsupported=<n>` per family, in the lane's
//! file. A count above its line fails; a count below it passes and prints
//! `NOTICE ... lower corpus/special-forms/<lane>-baseline.txt`. A line that
//! is missing, unknown (another lane's form too), repeated, or a total that
//! is not the sum of its lines fails. Run with `--nocapture` to see the
//! notices and the tables.
//!
//! No sampling: at M2e-0b the four families were 124 + 14136 + 110605 +
//! 121768 = 246633 cases (62 forms, 55 slots), about 12 s on one thread of
//! a debug build (aarch64). At M2e-13 they are 278 + 32665 + 373330 +
//! 272996 = 679269 cases (139 forms, 185 slots): op about 10 s, kw about
//! 33 s, operand about 79 s; each family is its own test, so they run in
//! parallel (about 80 s).
//!
//! # Why the rest is Unsupported (M2e-13)
//!
//! Every Unsupported case must match a row of [`REASONS`]: its families,
//! pg-parser's `Error::Unsupported` context, the token it stopped at (in
//! upper case) and a [`Why`], which also gives the oracle's verdict. A
//! case no row explains fails its family's test, so a new kind of
//! Unsupported cannot hide under a baseline line; a row a family's cases
//! never reach prints a `NOTICE`. `M3` rows are cases the oracle accepts
//! that hold an M3 construct; `FailClosed` rows are cases the oracle
//! rejects where pg-parser does not prove the error's place; a `Gap` row is
//! a case the oracle accepts with no M3 construct in it, which an M2e form
//! should parse: reported, and never to grow. At M2e-13 (base 042299d):
//!
//! | Family | Why | Example | Cases |
//! | --- | --- | --- | --- |
//! | all | M3 | a window: `f(a) FILTER (WHERE true) OVER ()` | alone 2, op 221, kw 984, operand 1554 |
//! | op, kw | FailClosed | OVER, then a token the oracle rejects: `... OVER () abort b` | op 14, kw 1028 |
//! | kw | M3 | a SELECT clause: `SELECT f() from a` (FROM, WHERE, HAVING, INTO, LIMIT, OFFSET) | 1656 |
//! | kw | FailClosed | a clause keyword, then a name: `SELECT f() group a` | 2208 |
//! | kw | FailClosed | OPERATOR with no `(`: `SELECT f() operator a` | 276 |
//! | op | FailClosed | a form's syntax after a qualified name: `SELECT NOT between . extract(year from k)` is the call `between.extract` | 39 |
//! | op | FailClosed | ALL in a BETWEEN lower bound: `a BETWEEN k > ALL (SELECT 1) AND b` (b_expr has no subquery_Op) | 48 |
//! | operand | FailClosed | `(` after a keyword that is no function name: `f(between(k))` | 8769 |
//! | operand | FailClosed | a reserved keyword that starts another construct: `f(from)` | 11911 |
//! | operand | M3 | SELECT ALL, DISTINCT or a clause first: `(SELECT distinct(k))` | 230 |
//! | operand | FailClosed | ORDER after the keyword `case`: `f(VARIADIC case ORDER BY a)` | 284 |
//! | operand | FailClosed | an operator or `:` after the keyword `case`: `case > 1` | 12 |
//! | operand | FailClosed | a subquery start that is no seed SELECT: `(table, 1)` | 42 |
//! | operand | M3 | a VALUES subquery: `json_array(values(k))` | 2 |
//! | operand | FailClosed | `xmlparse(content not preserve whitespace)` | 2 |
//! | operand | FailClosed | `xmlexists(OPERATOR(pg_catalog.-) k passing a)` | 3 |
//! | operand | **Gap** | the call `operator(k)` first in XMLEXISTS: `xmlexists(operator(k) passing a)`, `xmlexists(a passing operator(k, 1))` | 9 |
//!
//! At M2e-0b (base 5b48bf7, no special form built) every case is
//! Unsupported but 339 of the op family, which pg-parser and the oracle
//! both reject (`SELECT a BETWEEN (k, 1) IS JSON AND c`, `SELECT a IS
//! DISTINCT FROM k IS JSON`, a NOT_LA BETWEEN column reference before a
//! form) or both accept (`SELECT NOT between . current_date`, a qualified
//! column reference), and 2953 of the operand family (both reject).
//!
//! # What the oracle showed (pg_query 6.1.1)
//!
//! - `SELECT ARRAY[a][1]` is a syntax error: `ARRAY array_expr` takes no
//!   indirection (`(ARRAY[a])[1]` does), but `(SELECT a)[1]` is accepted.
//! - `SELECT (a, 1, 2) OVERLAPS (2, 3)` is rejected by gram.y's action
//!   ("wrong number of parameters on left side of OVERLAPS expression"),
//!   not by the grammar.
//! - `SELECT a IS NOT JSON OBJECT` is a `BoolExpr` NOT over a
//!   `JsonIsPredicate`, not a predicate with a negated flag.
//! - In a BETWEEN lower bound, `b IS JSON` and `k IN (SELECT 1)` are
//!   syntax errors; `- EXISTS (SELECT 1)` and `(a, 1)` are accepted.

mod common;
#[path = "special_forms/mod.rs"]
mod lanes;

use common::operators::{case_operand, operand_kinds, operand_slots, Names, FORMS};
use common::sweep::{
    self, expect_gate, failure_detail, header, kwlist_keywords, on_big_stack, row, run_case,
    sum_counts, Counts, Group, KEYWORD_COUNT,
};
use lanes::{all_forms, Lane, SpecialForm, LANES};
use pg_parser_oracle::{classify, Outcome};

/// The lower-bound contexts of the op family, `{}` the form.
const EXPLICIT_LOWER: [&str; 6] = [
    "SELECT a BETWEEN {} AND c",
    "SELECT a BETWEEN b + {} AND c",
    "SELECT a BETWEEN - {} AND c",
    "SELECT a BETWEEN {} IS JSON AND c",
    "SELECT a BETWEEN {} IS NOT JSON AND c",
    "SELECT a BETWEEN b IS DISTINCT FROM {} AND c",
];

/// The names a form takes in its slots when it is itself an operand (the
/// op family), apart from the operator forms' `a`, `b`, ... and the `m` of
/// their lower-bound contexts.
const KIND_NAMES: [&str; 4] = ["k", "l", "j", "n"];

/// The four families. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Alone,
    Op,
    Operand,
    Keyword,
}

const FAMILIES: [Family; 4] = [Family::Alone, Family::Op, Family::Operand, Family::Keyword];

impl Family {
    fn prefix(self) -> &'static str {
        match self {
            Family::Alone => "alone",
            Family::Op => "op",
            Family::Operand => "operand",
            Family::Keyword => "kw",
        }
    }

    /// The baseline key of a form id (or of `total`) in this family.
    fn key(self, id: &str) -> String {
        format!("{}:{id}", self.prefix())
    }

    fn index(self) -> usize {
        match self {
            Family::Alone => 0,
            Family::Op => 1,
            Family::Operand => 2,
            Family::Keyword => 3,
        }
    }
}

/// Why a [`Reason`] row is not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The oracle accepts the case, and it holds a construct of M3 (a
    /// window, a SELECT clause, a subquery that is no seed SELECT).
    M3,
    /// The oracle rejects the case; pg-parser does not prove where, so it
    /// fails closed.
    FailClosed,
    /// The oracle accepts the case, it holds no M3 construct, and an M2e
    /// form does not parse it: a gap, reported, never to grow.
    Gap,
}

impl Why {
    /// Whether the oracle accepts the cases of a row of this kind.
    fn oracle_ok(self) -> bool {
        self != Why::FailClosed
    }
}

/// One reason a case may still be Unsupported. See the module doc.
struct Reason {
    /// The families it may explain cases of.
    families: &'static [Family],
    /// The contexts of pg-parser's `Error::Unsupported` feature text (the
    /// part before ` starting with`): any of these.
    contexts: &'static [&'static str],
    /// The token it stopped at, in upper case: any of these.
    tokens: &'static [&'static str],
    /// Why it is not built; it also says the oracle's verdict.
    why: Why,
    /// The module doc's row, for the printed table.
    label: &'static str,
}

use Family::{Alone, Keyword, Op, Operand};

const ALL_FAMILIES: &[Family] = &[Alone, Op, Operand, Keyword];
const EXPRESSION: &str = "expression";
const AFTER_TARGET: &str = "token after a target";
const AFTER_CALL_ARGUMENT: &str = "token after a call argument";

/// Every context in which a `(` after a keyword that is no function name
/// stops pg-parser (`f(between(k))`): the call grammar does not know every
/// keyword, so it does not prove the oracle's syntax error.
const NO_CALL_CONTEXTS: &[&str] = &[
    AFTER_CALL_ARGUMENT,
    AFTER_TARGET,
    "token in type modifiers",
    "token after an operand",
    "token in a sort clause",
    "token in a FILTER clause",
    "token in a CASE expression",
    "token inside parentheses",
    "token inside brackets",
    "token in a SQL-syntax function",
    "token in an XML function",
    "token in a SQL/JSON expression",
];

/// The reserved keywords that start no operand but another construct (a
/// clause, a subquery, ...), as `operator_pairs.rs`' `OTHER_STARTS`.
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
    "SELECT",
    "TABLE",
    "UNION",
    "VARIADIC",
    "WHERE",
    "WINDOW",
    "WITH",
];

/// Every reason a case of this test may be Unsupported (M2e-13). A case
/// that matches no row fails the test.
const REASONS: &[Reason] = &[
    Reason {
        families: ALL_FAMILIES,
        contexts: &["call clause"],
        tokens: &["OVER"],
        why: Why::M3,
        label: "a window call's OVER (M3): `f(a) FILTER (WHERE true) OVER ()`",
    },
    Reason {
        families: &[Op, Keyword],
        contexts: &["call clause"],
        tokens: &["OVER"],
        why: Why::FailClosed,
        label: "OVER, then a token the oracle rejects: `... OVER () abort b`",
    },
    Reason {
        families: &[Keyword],
        contexts: &[AFTER_TARGET],
        tokens: &["FROM", "WHERE", "HAVING", "INTO", "LIMIT", "OFFSET"],
        why: Why::M3,
        label: "a SELECT clause (M3): `SELECT f() from a`",
    },
    Reason {
        families: &[Keyword],
        contexts: &[AFTER_TARGET],
        tokens: &[
            "GROUP",
            "ORDER",
            "WINDOW",
            "FETCH",
            "FOR",
            "UNION",
            "INTERSECT",
            "EXCEPT",
        ],
        why: Why::FailClosed,
        label: "a SELECT clause keyword, then a name: `SELECT f() group a`",
    },
    Reason {
        families: &[Keyword],
        contexts: &[AFTER_TARGET],
        tokens: &["OPERATOR"],
        why: Why::FailClosed,
        label: "OPERATOR with no ( after a target: `SELECT f() operator a`",
    },
    Reason {
        families: &[Op],
        contexts: &[
            AFTER_CALL_ARGUMENT,
            AFTER_TARGET,
            EXPRESSION,
            "token in a sort clause",
        ],
        tokens: &[
            "FROM",
            "FOR",
            "PLACING",
            "AS",
            "SELECT",
            "NO",
            "PASSING",
            ":",
            "FORMAT",
            "VALUE",
            "RETURNING",
            "ABSENT",
            "[",
        ],
        why: Why::FailClosed,
        label: "a form's own syntax after a qualified name: `NOT between . extract(year from k)` is the call `between.extract`",
    },
    Reason {
        families: &[Op],
        contexts: &[EXPRESSION],
        tokens: &["ALL"],
        why: Why::FailClosed,
        label: "ALL in a BETWEEN lower bound: `a BETWEEN k > ALL (SELECT 1) AND b`",
    },
    Reason {
        families: &[Operand],
        contexts: NO_CALL_CONTEXTS,
        tokens: &["("],
        why: Why::FailClosed,
        label: "( after a keyword that is no function name: `f(between(k))`",
    },
    Reason {
        families: &[Operand],
        contexts: &[EXPRESSION],
        tokens: OTHER_STARTS,
        why: Why::FailClosed,
        label: "a reserved keyword that starts another construct: `f(from)`",
    },
    Reason {
        families: &[Operand],
        contexts: &[EXPRESSION],
        tokens: &["ALL", "DISTINCT", "HAVING", "LIMIT", "OFFSET", "WHERE"],
        why: Why::M3,
        label: "SELECT ALL, DISTINCT or a clause first (M3): `(SELECT distinct(k))`",
    },
    Reason {
        families: &[Operand],
        contexts: &[EXPRESSION],
        tokens: &["ORDER"],
        why: Why::FailClosed,
        label: "ORDER after the keyword `case` as an operand: `f(VARIADIC case ORDER BY a)`",
    },
    Reason {
        families: &[Operand],
        contexts: &[EXPRESSION, "token in a CASE expression"],
        tokens: &[">", "=", ":"],
        why: Why::FailClosed,
        label: "an operator or `:` after the keyword `case`: `case > 1`, `json_objectagg(case : a)`",
    },
    Reason {
        families: &[Operand],
        contexts: &["subquery"],
        tokens: &["TABLE", "VALUES", "WITH"],
        why: Why::FailClosed,
        label: "a subquery start that is no seed SELECT: `(table, 1)`",
    },
    Reason {
        families: &[Operand],
        contexts: &["subquery"],
        tokens: &["VALUES"],
        why: Why::M3,
        label: "a VALUES subquery (M3): `json_array(values(k))`",
    },
    Reason {
        families: &[Operand],
        contexts: &["token in an XML function"],
        tokens: &["WHITESPACE"],
        why: Why::FailClosed,
        label: "`not` as an operand before PRESERVE: `xmlparse(content not preserve whitespace)`",
    },
    Reason {
        families: &[Operand],
        contexts: &["operator in an XMLEXISTS operand"],
        tokens: &["OPERATOR"],
        why: Why::FailClosed,
        label: "a qualified operator first in XMLEXISTS: `xmlexists(OPERATOR(pg_catalog.-) k passing a)`",
    },
    Reason {
        families: &[Operand],
        contexts: &["operator in an XMLEXISTS operand"],
        tokens: &["OPERATOR"],
        why: Why::Gap,
        label: "GAP (reported): the call `operator(k)` first in XMLEXISTS: `xmlexists(operator(k) passing a)`",
    },
];

/// The row of [`REASONS`] that explains an Unsupported case, if one does.
fn reason_of(family: Family, oracle_ok: bool, feature: &str) -> Option<usize> {
    let (context, token) = split_feature(feature)?;
    REASONS.iter().position(|r| {
        r.families.contains(&family)
            && r.contexts.contains(&context)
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
        form: &SpecialForm,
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
            None => self.unexplained.push((
                group,
                1,
                format!("{}:{} {sql:?}", family.prefix(), form.id),
            )),
        }
    }

    /// Print the family's rows.
    fn print(&self, family: Family) {
        println!();
        println!("{}: Unsupported cases by reason", family.prefix());
        for (r, n) in REASONS.iter().zip(&self.counts) {
            if r.families.contains(&family) {
                println!("  {n:>6}  {:?}: {}", r.why, r.label);
                if *n == 0 {
                    println!(
                        "NOTICE no {} case is Unsupported for {:?}: take {} out of the row's families",
                        family.prefix(),
                        r.label,
                        family.prefix()
                    );
                }
            }
        }
    }

    /// Fail on a case no row explains.
    fn assert_explained(&self) {
        assert!(
            self.unexplained.is_empty(),
            "{} groups of Unsupported cases match no row of REASONS; add a row and the module doc's table:\n{}",
            self.unexplained.len(),
            self.unexplained
                .iter()
                .map(|(g, n, first)| format!("{n:>6}  {g}: {first}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// Every form, in [`all_forms`] order: the index a tally uses.
fn forms() -> Vec<&'static SpecialForm> {
    all_forms().collect()
}

fn lane_index(lane: Lane) -> usize {
    LANES
        .iter()
        .position(|&l| l == lane)
        .unwrap_or_else(|| panic!("{lane:?} not in LANES"))
}

/// The form's text with its slots filled with `a`, `b`, ... from `names`.
fn plain(form: &SpecialForm, names: &mut Names) -> String {
    form.fill(|_| names.next())
}

/// The form as an operand kind: its slots filled with [`KIND_NAMES`].
fn as_kind(form: &SpecialForm) -> String {
    form.fill(|i| KIND_NAMES[i].to_owned())
}

/// Every case of `family` for `form`: `(part, sql)`, `part` the row of the
/// printed table it counts in.
fn cases(
    family: Family,
    form: &SpecialForm,
    kinds: &[common::operators::OperandKind],
    keywords: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match family {
        Family::Alone => {
            let x = plain(form, &mut Names(0));
            out.push(("plain".to_owned(), format!("SELECT {x}")));
            out.push(("paren".to_owned(), format!("SELECT ({x})")));
        }
        Family::Op => {
            let kind = as_kind(form);
            for op in FORMS {
                for slot in operand_slots(op) {
                    let part = format!("{}/{}", op.shape.label(), slot_label(slot));
                    out.push((part, case_operand(op, slot, &kind)));
                }
            }
            for context in EXPLICIT_LOWER {
                out.push(("explicit-lower".to_owned(), context.replace("{}", &kind)));
            }
        }
        Family::Operand => {
            for slot in 0..form.slots() {
                for kind in kinds {
                    let mut names = Names(0);
                    let x = form.fill(|i| {
                        if i == slot {
                            kind.text.clone()
                        } else {
                            names.next()
                        }
                    });
                    out.push((format!("{:?}", kind.class), format!("SELECT {x}")));
                }
            }
        }
        Family::Keyword => {
            for (name, category) in keywords {
                let category = category.trim_end_matches("_KEYWORD").to_ascii_lowercase();
                for kw in [name.clone(), name.to_ascii_uppercase()] {
                    let mut names = Names(0);
                    let x = plain(form, &mut names);
                    out.push((format!("{category}/bare"), format!("SELECT {x} {kw}")));
                    let n = names.next();
                    out.push((
                        format!("{category}/completed"),
                        format!("SELECT {x} {kw} {n}"),
                    ));
                }
            }
        }
    }
    out
}

fn slot_label(slot: common::operators::OperandSlot) -> &'static str {
    common::operators::SLOT_LABELS[slot.label_index()]
}

/// How many cases `family` has for `form`.
fn per_form(family: Family, form: &SpecialForm) -> usize {
    match family {
        Family::Alone => 2,
        Family::Op => {
            FORMS.iter().map(|f| operand_slots(f).len()).sum::<usize>() + EXPLICIT_LOWER.len()
        }
        Family::Operand => form.slots() * operand_kinds().len(),
        Family::Keyword => KEYWORD_COUNT * 2 * 2,
    }
}

/// The counts of one family: per form (the baseline lines), per printed
/// part, and the failing cases per lane.
struct Tally {
    by_form: Vec<Counts>,
    parts: Vec<(String, Counts)>,
    /// One line per failing case, per lane in [`LANES`] order.
    failures: Vec<Vec<String>>,
    family: Family,
    /// Every Unsupported case, by row of [`REASONS`].
    reasons: Reasons,
}

impl Tally {
    fn new(family: Family) -> Self {
        Tally {
            by_form: vec![Counts::default(); forms().len()],
            parts: Vec::new(),
            failures: vec![Vec::new(); LANES.len()],
            family,
            reasons: Reasons::new(),
        }
    }

    /// Count one case of the form at `index` of [`forms`].
    fn record(&mut self, index: usize, part: &str, sql: &str, oracle_ok: bool, o: &Outcome) {
        let form = forms()[index];
        self.by_form[index].add(oracle_ok, o);
        let at = match self.parts.iter().position(|(p, _)| p == part) {
            Some(at) => at,
            None => {
                self.parts.push((part.to_owned(), Counts::default()));
                self.parts.len() - 1
            }
        };
        self.parts[at].1.add(oracle_ok, o);
        if let Some(d) = failure_detail(o) {
            self.failures[lane_index(form.lane)]
                .push(format!("{} {sql:?}: {d}", self.family.key(form.id)));
        }
    }

    /// The counts of `lane`'s forms, in table order.
    fn lane_counts(&self, lane: Lane) -> Vec<Counts> {
        forms()
            .iter()
            .zip(&self.by_form)
            .filter(|(f, _)| f.lane == lane)
            .map(|(_, c)| *c)
            .collect()
    }
}

fn run_family(family: Family) -> Tally {
    let kinds = operand_kinds();
    let keywords = kwlist_keywords();
    let mut tally = Tally::new(family);
    for (i, form) in forms().into_iter().enumerate() {
        for (part, sql) in cases(family, form, &kinds, &keywords) {
            let case = run_case(&sql);
            tally.record(i, &part, &sql, case.oracle_ok, &case.outcome);
            tally
                .reasons
                .record(family, form, &sql, case.oracle_ok, &case.pure);
        }
    }
    tally
}

/// The baseline keys of `lane` in `family`, one per form, in table order.
fn lane_keys(lane: Lane, family: Family) -> Vec<String> {
    lane.forms().iter().map(|f| family.key(f.id)).collect()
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
    header(&format!("{}: form", family.prefix()));
    for lane in LANES {
        for (form, c) in lane.forms().iter().zip(tally.lane_counts(lane)) {
            row(&format!("{}/{}", lane.id(), family.key(form.id)), &c);
        }
    }
    for lane in LANES {
        let label = format!("{}/{}", lane.id(), family.key("total"));
        row(&label, &sum_counts(&tally.lane_counts(lane)));
    }
    row(&family.key("total"), &sum_counts(&tally.by_form));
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

    for (form, c) in forms().iter().zip(&tally.by_form) {
        assert_eq!(
            c.total(),
            per_form(family, form),
            "{}: cases generated",
            family.key(form.id)
        );
    }
    for (lane, pinned) in LANES.iter().zip(&baselines) {
        let what = format!("{} {}", lane.baseline_path(), family.prefix());
        expect_gate(&what, gate(&tally, *lane, &pinned[family.index()]));
    }
    tally.reasons.assert_explained();
}

/// Each lane table is well formed: 4 to 24 rows, every row in its file's
/// lane, ids unique over all lanes and usable as baseline ids, no more
/// slots than [`KIND_NAMES`], and a nesting template with one `{}`.
#[test]
fn form_tables_are_well_formed() {
    let all = forms();
    for lane in LANES {
        let n = lane.forms().len();
        assert!((4..=24).contains(&n), "{}: {n} rows", lane.id());
        for f in lane.forms() {
            assert_eq!(f.lane, lane, "{} is in {}.rs", f.id, lane.id());
        }
    }
    for (i, f) in all.iter().enumerate() {
        assert!(
            all[..i].iter().all(|g| g.id != f.id),
            "form id {} appears twice",
            f.id
        );
        assert!(
            f.id != "total" && !f.id.contains(' ') && !f.id.contains(':') && !f.id.is_empty(),
            "form id {:?} cannot be a baseline id",
            f.id
        );
        assert!(f.slots() <= KIND_NAMES.len(), "{}: too many slots", f.id);
        if let Some(t) = f.nest {
            assert_eq!(t.matches("{}").count(), 1, "{}: nesting template", f.id);
        }
    }
}

/// The cases compose as the module doc says.
#[test]
fn cases_compose_as_documented() {
    let by_id = |id: &str| {
        all_forms()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let kinds = operand_kinds();
    let keywords = kwlist_keywords();
    let has = |family: Family, id: &str, sql: &str| {
        let all = cases(family, by_id(id), &kinds, &keywords);
        assert!(
            all.iter().any(|(_, s)| s == sql),
            "{family:?} {id}: no case {sql:?}"
        );
    };
    has(Family::Alone, "coalesce", "SELECT coalesce(a, 1)");
    has(Family::Alone, "coalesce", "SELECT (coalesce(a, 1))");
    has(Family::Alone, "call-qualified", "SELECT s.f(a, 1)");
    has(Family::Op, "coalesce", "SELECT coalesce(k, 1) + a");
    has(
        Family::Op,
        "coalesce",
        "SELECT a BETWEEN coalesce(k, 1) AND b",
    );
    has(
        Family::Op,
        "case-searched",
        "SELECT a BETWEEN m + CASE WHEN k THEN 1 END AND b",
    );
    has(
        Family::Op,
        "row-implicit",
        "SELECT a BETWEEN (k, 1) IS JSON AND c",
    );
    has(
        Family::Op,
        "json-array",
        "SELECT a BETWEEN b IS DISTINCT FROM json_array(k) AND c",
    );
    has(
        Family::Op,
        "exists",
        "SELECT a BETWEEN - EXISTS (SELECT k) AND c",
    );
    has(Family::Operand, "coalesce", "SELECT coalesce(DEFAULT, 1)");
    has(
        Family::Operand,
        "position",
        "SELECT position(abort(k, 1) in 'a')",
    );
    has(
        Family::Operand,
        "in-subquery",
        "SELECT k IS NULL IN (SELECT 1)",
    );
    has(Family::Keyword, "coalesce", "SELECT coalesce(a, 1) from");
    has(Family::Keyword, "coalesce", "SELECT coalesce(a, 1) FROM b");
    has(Family::Keyword, "current-date", "SELECT current_date at");
    has(Family::Keyword, "current-date", "SELECT current_date at a");
    for family in FAMILIES {
        for form in all_forms() {
            assert_eq!(
                cases(family, form, &kinds, &keywords).len(),
                per_form(family, form),
                "{} cases",
                family.key(form.id)
            );
        }
    }
    let op_slots: usize = FORMS.iter().map(|f| operand_slots(f).len()).sum();
    // M2e-12 added 7 postfix forms (`IS [NOT] JSON ...`): 7 slots, 7 kinds.
    assert_eq!(op_slots, 229, "the operand slots of the M2d forms");
    assert_eq!(kinds.len(), 2018, "operand kinds");
}

/// Family alone: each form alone, plain and in parentheses. The oracle
/// accepts every plain case.
#[test]
fn every_form_alone() {
    for form in all_forms() {
        let sql = format!("SELECT {}", plain(form, &mut Names(0)));
        assert!(
            pg_query::parse(&sql).is_ok(),
            "{}: the oracle rejects {sql:?}",
            form.id
        );
    }
    sweep_family(Family::Alone);
}

/// Family op: each form in each operand slot of each M2d operator form,
/// and in each explicit lower-bound context.
#[test]
fn every_form_in_every_operator_slot() {
    sweep_family(Family::Op);
}

/// Family operand: each operand kind in each slot of each form.
#[test]
fn every_operand_kind_in_every_form_slot() {
    sweep_family(Family::Operand);
}

/// Family kw: each kwlist.h keyword after each form.
#[test]
fn every_keyword_after_every_form() {
    sweep_family(Family::Keyword);
}

/// The nesting generator builds SQL the oracle accepts at depths 1 to 3,
/// and pg-parser gives the same tree or Unsupported. The depth targets of
/// the later stack tests each have a template.
#[test]
fn nesting_builds_valid_sql() {
    for id in [
        "case-searched",
        "case-simple",
        "array",
        "row",
        "row-implicit",
        "call-arg",
        "json-object",
        "json-array",
        "xmlelement",
    ] {
        let form = all_forms()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"));
        assert!(form.nest.is_some(), "{id}: no nesting template");
    }
    let case = all_forms()
        .find(|f| f.id == "case-searched")
        .unwrap_or_else(|| panic!("no form case-searched"));
    assert_eq!(
        case.nested(2).as_deref(),
        Some("CASE WHEN CASE WHEN a THEN 1 END THEN 1 END")
    );
    assert_eq!(case.nested(0).as_deref(), Some("a"));
    let mut checked = 0;
    on_big_stack(|| {
        for form in all_forms() {
            for depth in 1..=3 {
                let Some(expr) = form.nested(depth) else {
                    continue;
                };
                let sql = format!("SELECT {expr}");
                let case = run_case(&sql);
                assert!(
                    case.oracle_ok,
                    "{} depth {depth}: oracle rejects {sql:?}",
                    form.id
                );
                assert!(
                    matches!(case.outcome, Outcome::Equal | Outcome::Unsupported),
                    "{} depth {depth} {sql:?}: {:?}",
                    form.id,
                    case.outcome
                );
                checked += 1;
            }
        }
    });
    assert!(checked >= 9 * 3, "{checked} nesting cases");
}

/// A baseline text for `lane` with every line set to 1.
fn ones_baseline(lane: Lane) -> String {
    let n = lane.forms().len();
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
/// (another lane's form included), each total the sum of its lines.
#[test]
fn baseline_parser_is_strict() {
    for lane in LANES {
        let n = lane.forms().len();
        let good = ones_baseline(lane);
        assert_eq!(parse_lane_baseline(lane, &good), Ok(vec![vec![1; n]; 4]));
        for family in FAMILIES {
            let first = family.key(lane.forms()[0].id);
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
        // A line of another lane's form fails: each lane pins its own forms.
        let other = LANES
            .iter()
            .find(|&&l| l != lane)
            .unwrap_or_else(|| panic!("one lane only"));
        let stray = format!("{good}alone:{} unsupported=0\n", other.forms()[0].id);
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
            let at = forms()
                .iter()
                .position(|f| f.lane == lane)
                .unwrap_or_else(|| panic!("{lane:?} has no form"));
            let mut tally = Tally::new(family);
            tally.record(at, "plain", "SELECT x", true, &Outcome::Unsupported);
            let n = lane.forms().len();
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
            let line = format!("`{} unsupported=1`", family.key(lane.forms()[0].id));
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
    let sql = "SELECT a BETWEEN coalesce(k, 1) IS JSON AND c";
    let rejected = pg_query::parse(sql).map(|r| r.protobuf);
    assert!(
        rejected.is_err(),
        "the oracle rejects IS JSON in a lower bound"
    );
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
                let at = forms()
                    .iter()
                    .position(|f| f.lane == lane)
                    .unwrap_or_else(|| panic!("{lane:?} has no form"));
                let mut tally = Tally::new(family);
                tally.record(at, "plain", sql, false, &outcome);
                let n = lane.forms().len();
                let err = gate(&tally, lane, &generous[..n])
                    .expect_err("a failure bucket must fail the gate");
                let key = family.key(lane.forms()[0].id);
                assert!(err.iter().any(|e| e.contains(&key)), "{outcome:?}: {err:?}");
                // Another lane's gate does not see this lane's failure.
                let other = LANES
                    .iter()
                    .copied()
                    .find(|&l| l != lane)
                    .unwrap_or_else(|| panic!("one lane only"));
                let m = other.forms().len();
                assert!(gate(&tally, other, &generous[..m]).is_ok());
            }
        }
        let mut tally = Tally::new(family);
        tally.record(0, "plain", sql, false, &Outcome::Equal);
        let n = LANES[0].forms().len();
        assert!(
            gate(&tally, LANES[0], &generous[..n]).is_ok(),
            "both-reject passes"
        );
    }
}
