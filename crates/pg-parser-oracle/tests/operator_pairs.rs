//! Every ordered pair of M2d operator forms, against the oracle (M2d-0).
//!
//! [`FORMS`] is the one table of the operator forms of gram.y's `a_expr`
//! (precedence table: `third_party/postgresql/gram.y`, the `%left` /
//! `%nonassoc` / `%right` lines after "Precedence: lowest to highest").
//! Each row has a stable id, a [`Shape`] and its SQL text. Later M2d slices
//! extend this table; they never add a second one. (The review fix of M2d
//! added 22 rows, A2: the other BETWEEN, ESCAPE and IS spellings, prefix
//! `NOT_LA`, and more operator and quantifier mixes.)
//!
//! The test writes every ordered pair `(op1, op2)` of forms, op1 first in
//! the text, as one complete statement in two variants, and parses each case
//! with both parsers. It also writes each form alone, in two variants.
//! [`pg_parser_oracle::classify`] (the same function `check --mode parse`
//! uses) sorts each case into a bucket. 84 forms x (84 op2 forms + the form
//! alone) x 2 variants = 14280 cases: 14112 pairs and 168 single forms.
//!
//! # Shapes
//!
//! | Shape     | Operands it takes             | Example                    |
//! | --------- | ----------------------------- | -------------------------- |
//! | `Binary`  | left and right                | `a + b`, `a AT TIME ZONE b`|
//! | `Ternary` | left, one inside, and right   | `a BETWEEN b AND c`        |
//! | `Postfix` | left only                     | `a IS NULL`, `a ::int`     |
//! | `Prefix`  | right only                    | `- a`, `NOT a`             |
//! | `List`    | left, and its own inside `()` | `a IN (b, c)`, `a = ANY (b)` |
//!
//! A `{}` in a form's text is an operand inside the form (`BETWEEN {} AND`,
//! `IN ({}, {})`). Operands are the column names `a`, `b`, `c`, ... in the
//! order the text reads them, so every operand is a plain `ColumnRef`.
//!
//! # How the cases are written
//!
//! `X` is op1 with its own operands: its left operand if it takes one, its
//! text, and its inside operands (`a +`, `a BETWEEN b AND`, `- `,
//! `a IS NULL`). Then:
//!
//! - **plain**: `SELECT X [s] op2 [r]`. The shared operand `s` is written
//!   only when op1 takes a right operand and op2 takes a left one; `r` only
//!   when op2 takes a right one. So the two operators compete for the same
//!   operand, and the tree shows which one binds it:
//!   - binary/binary: `a op1 b op2 c`
//!   - prefix then binary: `op1 a op2 b`; binary then prefix: `a op1 op2 b`
//!   - binary then postfix: `a op1 b op2`; postfix then binary: `a op1 op2 b`
//!   - ternary: its inside operand is plain and its right operand is the
//!     shared one: `a BETWEEN b AND c op2 d`, `a op1 b BETWEEN c AND d`
//!   - postfix then prefix (`a IS NULL NOT b`): no operand to share; written
//!     anyway, as a complete statement for the oracle to judge.
//! - **paren**: the same operators, with one group in parentheses so the
//!   tree is the one precedence did NOT pick (or the same one, if it did).
//!   - op2 takes a left operand: op1's whole expression is grouped,
//!     `(X [s]) op2 [r]`: `(a + b) * c`, `(- a) IS NULL`,
//!     `(a BETWEEN b AND c) = d`, `(a IS NULL) = b`.
//!   - op2 is a prefix: op2's expression is grouped, `X (op2 r)`:
//!     `a + (- b)`, `NOT (NOT a)`, `a IS NULL (NOT b)`.
//!
//! **single**: the form alone with all its operands, `X [r]`. Plain is
//! `SELECT X [r]`: `a + b`, `- a`, `a IS NULL`, `a BETWEEN b AND c`,
//! `a IN (b, c)`. Paren is the whole expression grouped, `SELECT (X [r])`:
//! `(a + b)`, `(- a)`. The group is the form's own result in parentheses,
//! the same group the pair paren variant puts before op2; grouping an
//! operand instead (`(a) + b`) would test operand parsing, not the form.
//! A slice that builds one form sees its own line fall at once, before the
//! forms it pairs with exist.
//!
//! Every ordered pair is generated, so each pair is tested in both orders
//! (`a + b * c` and `a * b + c`), and each form against itself (`a < b < c`).
//!
//! # Keywords after a form (M2d-1b)
//!
//! A third family, [`every_keyword_after_every_form`]: each form's plain
//! single expression `X` (as above), then each of the 491 keywords of
//! `third_party/libpg_query/kwlist.h`, as kwlist.h spells it (lower case)
//! and in upper case, in two variants:
//!
//! - **bare**: `SELECT X kw`: `SELECT a + b at`, `SELECT a IS NULL AND`.
//! - **completed**: `SELECT X kw n`, where `n` is the next operand name:
//!   `SELECT a + b at c`, `SELECT a IS NULL AND b`, `SELECT - a like b`.
//!
//! Why: M2d-1 found that `SELECT 1 + 2 at` is a syntax error in the oracle
//! while `SELECT 1 at` is an alias. AT binds tighter than `+`, so it takes
//! the right operand, and the label reading is gone. Every later M2d slice
//! turns keywords into operators (AND, OR, IS, LIKE, BETWEEN, IN, COLLATE,
//! AT), and each one moves this line between "the target's bare label" and
//! "an operator over the operand". The bare variant catches a label that
//! pg-parser keeps where the oracle has none. The completed variant gives
//! the keyword an operand, so the statement is whole either way: an
//! operator keyword (`AND b`, `LIKE b`, `COLLATE b`, `AS b`, `FROM b`)
//! is accepted with a tree to compare, and a label followed by a stray
//! name (`SELECT a + b abort c`) must be rejected; a parser that reads
//! one keyword too many, or too few, shows as a fail-open or a mismatch.
//! The next operand is a column name, not `1`, because a name completes
//! more keywords: `AS c`, `COLLATE c` (`any_name`) and `FROM c` are valid,
//! `AS 1`, `COLLATE 1` and `FROM 1` are not.
//!
//! 84 forms x 491 keywords x 2 spellings x 2 variants = 164976 cases,
//! 1964 a form. Every case runs (no sampling): about 9 s on a debug build
//! (aarch64), so no sampling rule is needed.
//!
//! Cases the oracle rejects stay in, unchanged: both rejecting is `equal`,
//! and they are the cases that catch a fail-open once the grammar exists.
//! Every case is a complete statement: a sweep of prefixes cannot see a
//! false accept.
//!
//! # An operator inside a ternary form (M2d-7)
//!
//! A fourth family, [`every_form_inside_every_ternary_slot`]: each
//! `Ternary` op1 with op2's whole single expression in its inside slot,
//! in two variants:
//!
//! - **plain**: `SELECT a BETWEEN <op2> AND z`: `SELECT a BETWEEN b + c
//!   AND d`, `SELECT a BETWEEN NOT b AND c`, `SELECT a LIKE b IS NULL
//!   ESCAPE c`;
//! - **paren**: the slot in parentheses, `SELECT a BETWEEN (<op2>) AND z`.
//!
//! Why: BETWEEN's slot is gram.y's `b_expr`, which lacks most a_expr
//! operators (`NOT`, `AND`, `OR`, the IS forms but `DISTINCT FROM` and
//! `DOCUMENT`, LIKE, BETWEEN, IN, `ANY`, COLLATE, AT). The pair family puts
//! op2 after the shared right operand, never in the slot, so it cannot see
//! a b_expr that takes too much (a fail-open) or too little. The plain
//! variant does; the paren variant checks that a parenthesis is an `a_expr`
//! again.
//!
//! **LIKE ... ESCAPE.** The pattern slot of `a_expr LIKE a_expr ESCAPE
//! a_expr` (and SIMILAR TO's) is an `a_expr`, not a `b_expr`: no operator
//! is missing there. The family still sweeps it, because the slot has the
//! same shape (ended by a keyword, not by precedence) and its end has its
//! own rule: ESCAPE reduces every operator above the nearest pattern
//! operator, whatever its precedence (parser/operators.rs `escape_step`),
//! and only an op2 inside the slot reaches that rule. It costs 248 cases.
//!
//! **IN lists and ANY operands (M2d-8).** The `List` forms have a slot
//! too: op2's whole single expression as the first element of the IN
//! list (`SELECT a IN (<op2>, z)`) or as the ANY operand (`SELECT a = ANY
//! (<op2>)`), plain and in parentheses (`SELECT a IN ((<op2>), z)`). The
//! element is an `a_expr` read by the same loop above a barrier
//! (parser/operators.rs `open_list`), ended by `,` or `)`, not by
//! precedence: only an op2 inside it reaches that rule, and an operator
//! that reduced past the barrier, or a label inside the list, would show
//! as a mismatch or a fail-open.
//!
//! (12 ternary + 12 list forms) x 84 op2 forms x 2 variants = 4032 cases,
//! 168 a form.
//!
//! # Every operand kind in every operand slot (the M2d review fix)
//!
//! A fifth family, [`every_operand_kind_in_every_slot`]. The families above
//! write every operand as a plain name (`a`, `b`, `c`), so none could see a
//! slot that takes the wrong kind of operand. The review of M2d found two:
//! `SELECT 1 BETWEEN DEFAULT AND 2` was accepted (gram.y's `b_expr` has no
//! DEFAULT; a fail-open), and `SELECT a BETWEEN coalesce(b) AND c` was a
//! syntax error (the oracle accepts the call; a mismatch). This family puts
//! each operand kind ([`operand_kinds`]) in each operand slot of each form
//! ([`operand_slots`]), one slot at a time, the other operands plain names,
//! as one complete statement ([`case_operand`]):
//!
//! - **kinds**: DEFAULT, NULL, TRUE, FALSE, each constant kind (integer,
//!   float, string, bit string, hex string, `$1`), a typed literal
//!   `text 'x'`, `(k)`, `(DEFAULT)`, a cast `k::int`, a subscript `k[1]`,
//!   `k.l`; each `Prefix` form over `k` (`- k`, `NOT between . k`) and
//!   each `Postfix` form (`k IS NULL`, `k ::int`); and every kwlist.h
//!   keyword (lower case) alone (`default`, `abort`) and in three call
//!   shapes, `kw(k)`, `kw(k, 1)` and `kw()`. 2011 kinds.
//! - **slots**: the left operand; each `{}` inside the form (a BETWEEN's
//!   lower bound, an ESCAPE form's pattern, the first and the later IN
//!   element, the ANY operand); the right operand (a BETWEEN's upper bound,
//!   the ESCAPE operand, the AT TIME ZONE zone, a prefix or `OPERATOR`
//!   operand); and, for a ternary form, six contexts in its first `{}`
//!   ([`LOWER_CONTEXTS`]): after `-`, `m +`, `OPERATOR(+)` and
//!   `m IS DISTINCT FROM`, before `::int` and `IS DOCUMENT`
//!   (`SELECT a BETWEEN m + DEFAULT AND b`). 222 slots.
//!
//! No sampling: 222 slots x 2011 kinds = 446442 cases, about 23 s on a
//! debug build (aarch64). The keyword kinds are lower case only: the
//! keyword family above already sweeps both spellings, and the lexer folds
//! case before the grammar sees a keyword.
//!
//! # The gate
//!
//! - `mismatch`, `fail-open`, `depth` and `oracle-error` must all be 0.
//!   `depth` is a failure here (it is not in `check --mode parse`): no case
//!   nests more than a few nodes, so a RecursionLimit would be a bug.
//! - `unsupported` per op1 form is pinned in
//!   `corpus/operator-pairs-baseline.txt`, one line `<op1-id> unsupported=<n>`
//!   per form (all op2 forms and the form alone, both variants: 126 cases a
//!   line) plus
//!   `total unsupported=<n>`.
//! - The keyword family has its own lines in the same file:
//!   `kw:<id> unsupported=<n>` per form (1964 cases a line) and
//!   `kw:total unsupported=<n>`, with the same gate and ratchet. One line
//!   per form, so the slice that builds a form lowers that form's line.
//! - The slot family too: `slot:<id> unsupported=<n>` per `Ternary` or
//!   `List` form (168 cases a line) and `slot:total unsupported=<n>`. A
//!   `slot:` line for a form of another shape is an error.
//! - The operand-kind family: `operand:<id> unsupported=<n>` per form (its
//!   slots x 2011 kinds a line) and `operand:total unsupported=<n>`.
//!
//! **"May only go down".** The baseline is a ratchet, like
//! `corpus/keyword-contexts-baseline.txt`: a count above its line fails; a
//! count below its line passes and prints
//! `NOTICE ... lower corpus/operator-pairs-baseline.txt`, so the grammar slice
//! that lowered it writes the new number in its own commit. A line that is
//! missing, unknown, repeated, or a `total` that is not the sum of the lines
//! also fails. The cost of a ratchet: until a slice lowers the file, a later
//! regression back up to the old count is not caught. Run with
//! `--nocapture` to see the notice and the tables.
//!
//! # Why the rest is Unsupported (M2d-10, the review fix)
//!
//! Every Unsupported case must match a row of [`REASONS`]: its family,
//! pg-parser's `Error::Unsupported` context, the token it stopped at (in
//! upper case) and the oracle's verdict. A case no row explains fails the
//! test, so a new kind of Unsupported cannot hide under a baseline line.
//! At the review fix, the first four families (2847 cases):
//!
//! | Family | Stops at | Example | Cases | Oracle accepts | Why it is not built or not proven Syntax |
//! | --- | --- | --- | --- | --- | --- |
//! | `kw` | `FROM` `WHERE` `HAVING` `INTO` `LIMIT` `OFFSET` | `SELECT a + b from c` | 1008 | 1008 | the SELECT clauses are M3 |
//! | `kw` | `GROUP` `ORDER` `WINDOW` `FETCH` `FOR` `UNION` `INTERSECT` `EXCEPT` | `SELECT a + b group c` | 1344 | 0 | the oracle wants `GROUP BY`, `ORDER BY`, a window name and `AS`, ...; proving that needs each clause's grammar (M3), and `after_target` reads one token past the keyword |
//! | `kw` | `OPERATOR` after a whole target | `SELECT a + b operator c` | 106 | 0 | `OPERATOR` with no `(` is a syntax error at the next token; `after_target` leaves every operator-start keyword Unsupported |
//! | `kw` | `OPERATOR` after a nonassociative form's right operand | `SELECT a < b operator` | 124 | 0 | the reported item "an operator keyword after a nonassociative operator" (`a < b like`): the reduce cannot tell a syntax error from grammar not built |
//! | pairs | `(` after a postfix or list form | `SELECT a IS NULL (- b)` | 216 | 0 | `after_target` does not know which form ended the target; after a name or a type a `(` starts a call or a modifier list (M2e) |
//! | pairs | `.` after `NOT_LA BETWEEN` | `SELECT a IS NULL NOT between . b` | 37 | 0 | `NOT` before `between` is `NOT_LA`, so the BETWEEN form starts and its lower bound starts at `.`, which an expression start leaves Unsupported |
//! | `slot` | `ALL` in a BETWEEN lower bound | `SELECT a BETWEEN b < ALL (c) AND d` | 12 | 0 | the reported item `SELECT - ALL`: b_expr has no subquery_Op, and `ALL` at an expression start is Unsupported |
//!
//! The operand-kind family (293786 of its 446442 cases; the test prints a
//! count per row). Almost all are a call or a construct of a later
//! milestone; the rest is where pg-parser does not yet prove the oracle's
//! syntax error, always Unsupported, never accepted:
//!
//! | Stops at | Example | Oracle accepts | Why |
//! | --- | --- | --- | --- |
//! | a call's `(` | `SELECT abort(k) + a` | both | function calls are M2e |
//! | `(` after a whole target, in a lower bound or in a list element | `SELECT a BETWEEN coalesce(k) AND b`, `SELECT a IN (between(k), b)` | both | a call (M2e); after a keyword that is no function name the oracle rejects, which needs the call grammar to prove |
//! | a SQL value function | `SELECT current_date + a` | both | M2e |
//! | `ALL`, `DISTINCT`, `FROM`, `HAVING`, `LIMIT`, `OFFSET`, `WHERE` first | `SELECT where + a` | yes | `SELECT ALL`, `SELECT DISTINCT`, an empty target list and a clause (M3) |
//! | another reserved keyword at an operand | `SELECT a + case` | no | it may start another construct (`CASE`, `ARRAY`, a subquery, a clause) |
//! | a label keyword before a clause keyword | `SELECT a AND having(k)` | both | the label and the clause (M3) |
//! | `,` of a row after `NOT` | `SELECT not(k, 1) + a` | both | `NOT (k, 1)` is a row (M2e) |
//! | the operator of a `List` form before `(select` | `SELECT a IN (select)` | both | a subquery (M3) |
//! | `::` after `SYMMETRIC` | `SELECT a BETWEEN asymmetric::int AND b` | no | the lower bound starts at `::` |
//! | a binary operator after `NOT` | `SELECT not / a` | no | an operator token at an expression start |
//!
//! No case of the first four families stops at a subquery, a row, `IS
//! JSON`, a function call or `ARRAY`: the form table writes none of them.
//!
//! # What the oracle showed (pg_query 6.1.1)
//!
//! Confirmed with `cargo run -p pg-parser-oracle -- dump-ast "<sql>"`:
//! `SELECT a < b < c`, `SELECT a BETWEEN b AND c BETWEEN d AND e`,
//! `SELECT a LIKE b ESCAPE c ESCAPE d` and `SELECT a IS NULL NOT b` are
//! syntax errors; `SELECT a IS NULL IS NULL`, `SELECT - a IS NULL` and
//! `SELECT a = ANY (b) = c` are accepted. The per-shape-pair table this test
//! prints (`--nocapture`) has the oracle's accept and reject counts for
//! every pair class, and per shape for the single forms. Of the 14112 pairs
//! the oracle accepts 13241 and rejects 871; it accepts all 168 single
//! forms.
//!
//! At M2d-0 (main 4f818de, no operators in pg-parser) the sweep gave
//! equal=4 both-reject=6 unsupported=7802 mismatch=0 fail-open=0 depth=0
//! oracle-error=0. The 10 that are not unsupported all have op1 `cast`:
//! `a ::int`, `(a ::int)`, `a ::int ::int` and `(a ::int) ::int` are equal;
//! `a ::int NOT b` and the five `a ::int (op2 b)` with a prefix op2 are
//! rejected by both.

use pg_parser_oracle::{classify, Outcome};

/// One reason a case may still be Unsupported. See the module doc.
struct Reason {
    family: Family,
    /// The context of pg-parser's `Error::Unsupported` feature text (the
    /// part before ` starting with`).
    context: &'static str,
    /// The token it stopped at, in upper case: any of these.
    tokens: &'static [&'static str],
    /// Whether the oracle accepts the case.
    oracle_ok: bool,
    /// The module doc's row, for the printed table.
    label: &'static str,
}

const AFTER_TARGET: &str = "token after a target";
const AFTER_OPERAND: &str = "token after an operand";

/// Every reason a case of this test may be Unsupported (M2d-10). A case
/// that matches no row fails the test.
const REASONS: &[Reason] = &[
    Reason {
        family: Family::Keywords,
        context: AFTER_TARGET,
        tokens: &["FROM", "WHERE", "HAVING", "INTO", "LIMIT", "OFFSET"],
        oracle_ok: true,
        label: "a SELECT clause (M3)",
    },
    Reason {
        family: Family::Keywords,
        context: AFTER_TARGET,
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
        oracle_ok: false,
        label: "a SELECT clause keyword, then a name (M3)",
    },
    Reason {
        family: Family::Keywords,
        context: AFTER_TARGET,
        tokens: &["OPERATOR"],
        oracle_ok: false,
        label: "OPERATOR with no ( after a target",
    },
    Reason {
        family: Family::Keywords,
        context: "an operator keyword after an operator",
        tokens: &["OPERATOR"],
        oracle_ok: false,
        label: "OPERATOR after a nonassociative form",
    },
    Reason {
        family: Family::Pairs,
        context: AFTER_TARGET,
        tokens: &["("],
        oracle_ok: false,
        label: "( after a postfix or list form",
    },
    Reason {
        family: Family::Slots,
        context: "expression",
        tokens: &["ALL"],
        oracle_ok: false,
        label: "ALL in a BETWEEN lower bound",
    },
    Reason {
        family: Family::Pairs,
        context: "expression",
        tokens: &["."],
        oracle_ok: false,
        label: ". after NOT_LA BETWEEN",
    },
    Reason {
        family: Family::Operands,
        context: "function call",
        tokens: &["("],
        oracle_ok: true,
        label: "a call (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: "function call",
        tokens: &["("],
        oracle_ok: false,
        label: "a call, rejected around it",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_TARGET,
        tokens: &["("],
        oracle_ok: true,
        label: "( after a whole target, a call (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_TARGET,
        tokens: &["("],
        oracle_ok: false,
        label: "( after a whole target, no function name",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_OPERAND,
        tokens: &["("],
        oracle_ok: true,
        label: "( in a lower bound, a call (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_OPERAND,
        tokens: &["("],
        oracle_ok: false,
        label: "( in a lower bound, no function name",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: VALUE_FUNCTIONS,
        oracle_ok: true,
        label: "a SQL value function (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: VALUE_FUNCTIONS,
        oracle_ok: false,
        label: "a SQL value function, then a call",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: &[
            "ALL", "DISTINCT", "FROM", "HAVING", "LIMIT", "OFFSET", "WHERE",
        ],
        oracle_ok: true,
        label: "SELECT ALL, DISTINCT or a clause first (M3)",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: OTHER_STARTS,
        oracle_ok: false,
        label: "a reserved keyword that starts another construct",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_TARGET,
        tokens: &["AND", "OR", "BETWEEN", "LIKE", "ILIKE"],
        oracle_ok: true,
        label: "a label keyword before a clause (M3)",
    },
    Reason {
        family: Family::Operands,
        context: AFTER_TARGET,
        tokens: &["AND", "OR", "BETWEEN", "LIKE", "ILIKE"],
        oracle_ok: false,
        label: "a label keyword before a clause keyword, then a name",
    },
    Reason {
        family: Family::Operands,
        context: "token inside parentheses",
        tokens: &[","],
        oracle_ok: true,
        label: "a row after NOT (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: "token inside parentheses",
        tokens: &[","],
        oracle_ok: false,
        label: "a row after NOT, rejected around it",
    },
    Reason {
        family: Family::Operands,
        context: "token inside parentheses",
        tokens: &["("],
        oracle_ok: true,
        label: "( in a list element, a call (M2e)",
    },
    Reason {
        family: Family::Operands,
        context: "token inside parentheses",
        tokens: &["("],
        oracle_ok: false,
        label: "( in a list element, no function name",
    },
    Reason {
        family: Family::Operands,
        context: "a subquery after IN or ANY",
        tokens: SUBQUERY_OPS,
        oracle_ok: true,
        label: "a subquery, `a IN (select)` (M3)",
    },
    Reason {
        family: Family::Operands,
        context: "a subquery after IN or ANY",
        tokens: SUBQUERY_OPS,
        oracle_ok: false,
        label: "a subquery start, `a IN (select())`",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: &["::"],
        oracle_ok: false,
        label: ":: after SYMMETRIC or ASYMMETRIC",
    },
    Reason {
        family: Family::Operands,
        context: "expression",
        tokens: &["/", "%", "^", "<", ">", "=", "<=", ">=", "<>", "!="],
        oracle_ok: false,
        label: "a binary operator after NOT",
    },
];

/// The first token of each `List` form, where pg-parser reports a
/// subquery after IN or ANY.
const SUBQUERY_OPS: &[&str] = &[
    "IN", "NOT", "=", "<", "<>", ">=", "LIKE", "ILIKE", "OPERATOR",
];

/// The SQL value functions of gram.y's `func_expr_common_subexpr` that
/// are reserved keywords: `SELECT current_date + a`.
const VALUE_FUNCTIONS: &[&str] = &[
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

/// The reserved keywords that start no operand here but another construct
/// (a clause, a subquery, `ARRAY`, `CASE`, ...), so pg-parser does not yet
/// prove the syntax error the oracle gives.
const OTHER_STARTS: &[&str] = &[
    "ALL",
    "ARRAY",
    "CASE",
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
    "UNIQUE",
    "VARIADIC",
    "WHERE",
    "WINDOW",
    "WITH",
];

/// The row of [`REASONS`] that explains an Unsupported case, if one does.
fn reason_of(family: Family, oracle_ok: bool, feature: &str) -> Option<usize> {
    let (context, rest) = feature.split_once(" starting with '")?;
    let (token, _) = rest.split_once('\'')?;
    let token = token.to_ascii_uppercase();
    REASONS.iter().position(|r| {
        r.family == family
            && r.context == context
            && r.oracle_ok == oracle_ok
            && r.tokens.contains(&token.as_str())
    })
}

/// The Unsupported cases of one family, per row of [`REASONS`], and the
/// ones no row explains.
struct Reasons {
    counts: Vec<usize>,
    unexplained: Vec<String>,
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
        sql: &str,
        oracle_ok: bool,
        pure: &pg_parser::Result<pg_parser::protobuf::ParseResult>,
    ) {
        let Err(pg_parser::Error::Unsupported { feature, .. }) = pure else {
            return;
        };
        match reason_of(family, oracle_ok, feature) {
            Some(i) => self.counts[i] += 1,
            None => self.unexplained.push(format!(
                "{family:?} {sql:?} (oracle accepts: {oracle_ok}): {feature}"
            )),
        }
    }

    /// Print the family's rows; fail on a case no row explains.
    fn check(&self, family: Family) {
        println!();
        println!("{family:?}: Unsupported cases by reason");
        for (r, n) in REASONS.iter().zip(&self.counts) {
            if r.family == family {
                println!("  {n:>5}  {} (oracle accepts: {})", r.label, r.oracle_ok);
                if *n == 0 {
                    println!(
                        "NOTICE no case is Unsupported for {:?}: remove the row",
                        r.label
                    );
                }
            }
        }
        assert!(
            self.unexplained.is_empty(),
            "{} Unsupported cases match no row of REASONS; add a row and the module doc's table:\n{}",
            self.unexplained.len(),
            self.unexplained
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

const BASELINE: &str = include_str!("../../../corpus/operator-pairs-baseline.txt");
const BASELINE_PATH: &str = "corpus/operator-pairs-baseline.txt";
const KWLIST: &str = include_str!("../../../third_party/libpg_query/kwlist.h");
const KEYWORD_COUNT: usize = 491;

/// Which operands a form takes. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Binary,
    Ternary,
    Postfix,
    Prefix,
    List,
}

const SHAPES: [Shape; 5] = [
    Shape::Binary,
    Shape::Ternary,
    Shape::Postfix,
    Shape::Prefix,
    Shape::List,
];

impl Shape {
    fn takes_left(self) -> bool {
        self != Shape::Prefix
    }

    fn takes_right(self) -> bool {
        matches!(self, Shape::Binary | Shape::Ternary | Shape::Prefix)
    }

    /// How many `{}` operands the form's text holds inside it.
    fn inside_operands(self) -> std::ops::RangeInclusive<usize> {
        match self {
            Shape::Ternary => 1..=1,
            Shape::List => 1..=2,
            Shape::Binary | Shape::Postfix | Shape::Prefix => 0..=0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Shape::Binary => "binary",
            Shape::Ternary => "ternary",
            Shape::Postfix => "postfix",
            Shape::Prefix => "prefix",
            Shape::List => "list",
        }
    }
}

/// One operator form: a stable id, its shape and its SQL text.
struct Form {
    id: &'static str,
    shape: Shape,
    text: &'static str,
}

const fn form(id: &'static str, shape: Shape, text: &'static str) -> Form {
    Form { id, shape, text }
}

use Shape::{Binary, List, Postfix, Prefix, Ternary};

/// The M2d forms (gram.y `a_expr` / `b_expr`). The single source of the
/// sweep: later slices add rows here.
const FORMS: &[Form] = &[
    // Binary infix: the math and comparison operators, generic `Op`
    // samples, `OPERATOR(...)`, the boolean and pattern operators.
    form("plus", Binary, "+"),
    form("minus", Binary, "-"),
    form("mul", Binary, "*"),
    form("div", Binary, "/"),
    form("mod", Binary, "%"),
    form("pow", Binary, "^"),
    form("lt", Binary, "<"),
    form("gt", Binary, ">"),
    form("eq", Binary, "="),
    form("le", Binary, "<="),
    form("ge", Binary, ">="),
    form("ne", Binary, "<>"),
    form("ne-bang", Binary, "!="),
    form("op-concat", Binary, "||"),
    form("op-arrow", Binary, "->>"),
    form("op-contains", Binary, "@>"),
    form("op-tilde", Binary, "~"),
    form("operator-plus", Binary, "OPERATOR(pg_catalog.+)"),
    form("and", Binary, "AND"),
    form("or", Binary, "OR"),
    form("like", Binary, "LIKE"),
    form("ilike", Binary, "ILIKE"),
    form("similar", Binary, "SIMILAR TO"),
    form("not-like", Binary, "NOT LIKE"),
    form("not-ilike", Binary, "NOT ILIKE"),
    form("not-similar", Binary, "NOT SIMILAR TO"),
    form("is-distinct", Binary, "IS DISTINCT FROM"),
    form("is-not-distinct", Binary, "IS NOT DISTINCT FROM"),
    form("at-time-zone", Binary, "AT TIME ZONE"),
    // Ternary-shaped: one operand inside the form.
    form("between", Ternary, "BETWEEN {} AND"),
    form("not-between", Ternary, "NOT BETWEEN {} AND"),
    form("between-symmetric", Ternary, "BETWEEN SYMMETRIC {} AND"),
    form("between-asymmetric", Ternary, "BETWEEN ASYMMETRIC {} AND"),
    form("like-escape", Ternary, "LIKE {} ESCAPE"),
    form("similar-escape", Ternary, "SIMILAR TO {} ESCAPE"),
    // The review fix of M2d (A2): the rest of BETWEEN's and ESCAPE's
    // spellings.
    form(
        "not-between-symmetric",
        Ternary,
        "NOT BETWEEN SYMMETRIC {} AND",
    ),
    form(
        "not-between-asymmetric",
        Ternary,
        "NOT BETWEEN ASYMMETRIC {} AND",
    ),
    form("ilike-escape", Ternary, "ILIKE {} ESCAPE"),
    form("not-like-escape", Ternary, "NOT LIKE {} ESCAPE"),
    form("not-ilike-escape", Ternary, "NOT ILIKE {} ESCAPE"),
    form("not-similar-escape", Ternary, "NOT SIMILAR TO {} ESCAPE"),
    // Postfix. `::int` was built in M2c; it is here so later slices test
    // mixes with casts.
    form("is-null", Postfix, "IS NULL"),
    form("is-not-null", Postfix, "IS NOT NULL"),
    form("isnull", Postfix, "ISNULL"),
    form("notnull", Postfix, "NOTNULL"),
    form("is-true", Postfix, "IS TRUE"),
    form("is-not-true", Postfix, "IS NOT TRUE"),
    form("is-false", Postfix, "IS FALSE"),
    form("is-unknown", Postfix, "IS UNKNOWN"),
    form("is-not-unknown", Postfix, "IS NOT UNKNOWN"),
    form("is-document", Postfix, "IS DOCUMENT"),
    form("is-normalized", Postfix, "IS NORMALIZED"),
    form("is-nfc-normalized", Postfix, "IS NFC NORMALIZED"),
    form("is-not-nfkd-normalized", Postfix, "IS NOT NFKD NORMALIZED"),
    // The review fix of M2d (A2): the other IS spellings.
    form("is-not-false", Postfix, "IS NOT FALSE"),
    form("is-not-document", Postfix, "IS NOT DOCUMENT"),
    form("is-not-normalized", Postfix, "IS NOT NORMALIZED"),
    form("is-nfd-normalized", Postfix, "IS NFD NORMALIZED"),
    form("is-nfkc-normalized", Postfix, "IS NFKC NORMALIZED"),
    form("is-nfkd-normalized", Postfix, "IS NFKD NORMALIZED"),
    form("is-not-nfc-normalized", Postfix, "IS NOT NFC NORMALIZED"),
    form("is-not-nfd-normalized", Postfix, "IS NOT NFD NORMALIZED"),
    form("is-not-nfkc-normalized", Postfix, "IS NOT NFKC NORMALIZED"),
    form("collate", Postfix, "COLLATE \"C\""),
    form("at-local", Postfix, "AT LOCAL"),
    form("cast", Postfix, "::int"),
    // Prefix.
    form("neg", Prefix, "-"),
    form("pos", Prefix, "+"),
    form("not", Prefix, "NOT"),
    form("prefix-tilde", Prefix, "~"),
    form("operator-minus", Prefix, "OPERATOR(pg_catalog.-)"),
    // `NOT` before `BETWEEN` is scan.l's `NOT_LA` (parser.c's lookahead),
    // and gram.y has `NOT_LA a_expr %prec NOT`: BETWEEN is a col_name
    // keyword, so `between . a` is a column reference (review fix, A2).
    form("not-la", Prefix, "NOT between ."),
    // List and array: operands inside their own parentheses.
    form("in", List, "IN ({}, {})"),
    form("not-in", List, "NOT IN ({})"),
    form("eq-any", List, "= ANY ({})"),
    form("lt-all", List, "< ALL ({})"),
    form("like-any", List, "LIKE ANY ({})"),
    form("eq-some", List, "= SOME ({})"),
    // The review fix of M2d (A2): more operator and quantifier mixes.
    form("ilike-any", List, "ILIKE ANY ({})"),
    form("not-like-all", List, "NOT LIKE ALL ({})"),
    form("not-ilike-all", List, "NOT ILIKE ALL ({})"),
    form("ne-all", List, "<> ALL ({})"),
    form("gt-some", List, ">= SOME ({})"),
    form("operator-some", List, "OPERATOR(pg_catalog.=) SOME ({})"),
];

/// The two ways a pair is written. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Plain,
    Paren,
}

const VARIANTS: [Variant; 2] = [Variant::Plain, Variant::Paren];

/// Hands out the operand names `a`, `b`, `c`, ... in text order.
struct Names(u8);

impl Names {
    fn next(&mut self) -> String {
        assert!(self.0 < 26, "out of operand names");
        let name = char::from(b'a' + self.0).to_string();
        self.0 += 1;
        name
    }

    /// The form's text with each `{}` replaced by the next name.
    fn fill(&mut self, text: &str) -> String {
        let mut parts = text.split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for rest in parts {
            out.push_str(&self.next());
            out.push_str(rest);
        }
        out
    }
}

/// The statement for one ordered pair in one variant.
fn case_sql(op1: &Form, op2: &Form, variant: Variant) -> String {
    let mut names = Names(0);
    // X: op1 with its left operand and inside operands.
    let mut x = String::new();
    if op1.shape.takes_left() {
        x.push_str(&names.next());
        x.push(' ');
    }
    x.push_str(&names.fill(op1.text));
    let shares = op1.shape.takes_right() && op2.shape.takes_left();
    if shares {
        x.push(' ');
        x.push_str(&names.next());
    }
    let mut y = names.fill(op2.text);
    if op2.shape.takes_right() {
        y.push(' ');
        y.push_str(&names.next());
    }
    match variant {
        Variant::Plain => format!("SELECT {x} {y}"),
        Variant::Paren if op2.shape.takes_left() => format!("SELECT ({x}) {y}"),
        Variant::Paren => format!("SELECT {x} ({y})"),
    }
}

/// The statement for one form alone in one variant: plain `SELECT X`, paren
/// `SELECT (X)`, where `X` is the form with all its operands.
fn case_single(op: &Form, variant: Variant) -> String {
    let x = single_expr(op, &mut Names(0));
    match variant {
        Variant::Plain => format!("SELECT {x}"),
        Variant::Paren => format!("SELECT ({x})"),
    }
}

/// The statement for `op2` inside the first slot of the `Ternary` or
/// `List` form `op1`, in one variant: `SELECT a BETWEEN <op2> AND z`,
/// `SELECT a IN (<op2>, z)`, `SELECT a = ANY (<op2>)`, or with `(<op2>)`.
/// A list's other `{}` take the next names, and a list takes no right
/// operand.
fn case_slot(op1: &Form, op2: &Form, variant: Variant) -> String {
    assert!(
        matches!(op1.shape, Shape::Ternary | Shape::List),
        "{}: no slot",
        op1.id
    );
    let (before, after) = op1
        .text
        .split_once("{}")
        .unwrap_or_else(|| panic!("{}: no `{{}}` slot", op1.id));
    let mut names = Names(0);
    let left = names.next();
    let inside = single_expr(op2, &mut names);
    let inside = match variant {
        Variant::Plain => inside,
        Variant::Paren => format!("({inside})"),
    };
    let after = names.fill(after);
    if op1.shape == Shape::List {
        return format!("SELECT {left} {before}{inside}{after}");
    }
    let right = names.next();
    format!("SELECT {left} {before}{inside}{after} {right}")
}

/// The form with all its operands, `X [r]`, taking names from `names`.
fn single_expr(op: &Form, names: &mut Names) -> String {
    let mut x = String::new();
    if op.shape.takes_left() {
        x.push_str(&names.next());
        x.push(' ');
    }
    x.push_str(&names.fill(op.text));
    if op.shape.takes_right() {
        x.push(' ');
        x.push_str(&names.next());
    }
    x
}

/// Cases per baseline line: every op2 and the form alone, in each variant.
const PER_OP1: usize = (FORMS.len() + 1) * VARIANTS.len();

/// Cases per `slot:` baseline line: every op2 form, in each variant.
const PER_SLOT: usize = FORMS.len() * VARIANTS.len();

/// The two ways the keyword family writes a keyword after a form. See the
/// module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KwVariant {
    Bare,
    Completed,
}

const KW_VARIANTS: [KwVariant; 2] = [KwVariant::Bare, KwVariant::Completed];

/// How the keyword is spelled: as kwlist.h has it, or in upper case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    Lower,
    Upper,
}

const SPELLINGS: [Spelling; 2] = [Spelling::Lower, Spelling::Upper];

impl Spelling {
    fn write(self, kw: &str) -> String {
        match self {
            Spelling::Lower => kw.to_owned(),
            Spelling::Upper => kw.to_ascii_uppercase(),
        }
    }
}

/// The kwlist.h categories, in the order the keyword table prints them.
const CATEGORIES: [&str; 4] = [
    "UNRESERVED_KEYWORD",
    "COL_NAME_KEYWORD",
    "TYPE_FUNC_NAME_KEYWORD",
    "RESERVED_KEYWORD",
];

/// Cases per `kw:` baseline line: every keyword, spelling and variant.
const PER_FORM_KW: usize = KEYWORD_COUNT * SPELLINGS.len() * KW_VARIANTS.len();

/// The statement for one form, then one keyword, in one variant:
/// `SELECT X kw` or `SELECT X kw n` with `n` the next operand name.
fn case_keyword(op: &Form, kw: &str, variant: KwVariant) -> String {
    let mut names = Names(0);
    let x = single_expr(op, &mut names);
    match variant {
        KwVariant::Bare => format!("SELECT {x} {kw}"),
        KwVariant::Completed => format!("SELECT {x} {kw} {}", names.next()),
    }
}

/// `(name, category)` of every `PG_KEYWORD(...)` line of kwlist.h, in
/// order (the same reading as `keyword_contexts.rs`).
fn kwlist_keywords() -> Vec<(String, String)> {
    KWLIST
        .lines()
        .filter_map(|line| line.trim().strip_prefix("PG_KEYWORD("))
        .map(|rest| {
            let fields: Vec<&str> = rest
                .split_once(')')
                .unwrap_or_else(|| panic!("no `)` in kwlist entry {rest:?}"))
                .0
                .split(',')
                .map(str::trim)
                .collect();
            let name = fields[0]
                .strip_prefix('"')
                .and_then(|n| n.strip_suffix('"'))
                .unwrap_or_else(|| panic!("unquoted kwlist name {rest:?}"));
            (name.to_owned(), fields[2].to_owned())
        })
        .collect()
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Counts {
    equal: usize,
    both_reject: usize,
    unsupported: usize,
    /// Of `unsupported`, how many the oracle accepts.
    unsupported_oracle_ok: usize,
    mismatch: usize,
    fail_open: usize,
    depth: usize,
    oracle_error: usize,
}

impl Counts {
    fn add(&mut self, oracle_ok: bool, outcome: &Outcome) {
        match outcome {
            Outcome::Equal if oracle_ok => self.equal += 1,
            Outcome::Equal => self.both_reject += 1,
            Outcome::Unsupported => {
                self.unsupported += 1;
                if oracle_ok {
                    self.unsupported_oracle_ok += 1;
                }
            }
            Outcome::Mismatch(_) => self.mismatch += 1,
            Outcome::FailOpen(_) => self.fail_open += 1,
            Outcome::Depth => self.depth += 1,
            Outcome::OracleError(_) => self.oracle_error += 1,
        }
    }

    fn failures(&self) -> usize {
        self.mismatch + self.fail_open + self.depth + self.oracle_error
    }

    fn total(&self) -> usize {
        self.equal + self.both_reject + self.unsupported + self.failures()
    }

    fn sum(&mut self, other: &Counts) {
        self.equal += other.equal;
        self.both_reject += other.both_reject;
        self.unsupported += other.unsupported;
        self.unsupported_oracle_ok += other.unsupported_oracle_ok;
        self.mismatch += other.mismatch;
        self.fail_open += other.fail_open;
        self.depth += other.depth;
        self.oracle_error += other.oracle_error;
    }
}

/// Every count, per op1 form (the baseline lines), per shape pair, and per
/// shape for the single-form cases.
struct Tally {
    by_op1: Vec<Counts>,
    /// `[op1 shape][op2 shape]`, in [`SHAPES`] order.
    by_shapes: [[Counts; 5]; 5],
    /// Oracle accepts per `[op1 shape][op2 shape]`.
    oracle_ok_by_shapes: [[usize; 5]; 5],
    /// The single-form cases per shape, and the oracle accepts among them.
    single: [Counts; 5],
    oracle_ok_single: [usize; 5],
    /// One line per failing case, for the failure message.
    failures: Vec<String>,
}

fn shape_index(shape: Shape) -> usize {
    SHAPES
        .iter()
        .position(|&s| s == shape)
        .unwrap_or_else(|| panic!("shape {shape:?} not in SHAPES"))
}

impl Tally {
    fn new() -> Self {
        Tally {
            by_op1: vec![Counts::default(); FORMS.len()],
            by_shapes: [[Counts::default(); 5]; 5],
            oracle_ok_by_shapes: [[0; 5]; 5],
            single: [Counts::default(); 5],
            oracle_ok_single: [0; 5],
            failures: Vec::new(),
        }
    }

    /// Count one case: op1 with op2, or op1 alone when `op2` is `None`.
    fn record(&mut self, op1: usize, op2: Option<usize>, sql: &str, oracle_ok: bool, o: &Outcome) {
        self.by_op1[op1].add(oracle_ok, o);
        let s1 = shape_index(FORMS[op1].shape);
        let (counts, ok) = match op2 {
            Some(op2) => {
                let s2 = shape_index(FORMS[op2].shape);
                (
                    &mut self.by_shapes[s1][s2],
                    &mut self.oracle_ok_by_shapes[s1][s2],
                )
            }
            None => (&mut self.single[s1], &mut self.oracle_ok_single[s1]),
        };
        counts.add(oracle_ok, o);
        if oracle_ok {
            *ok += 1;
        }
        if let Some(d) = failure_detail(o) {
            let op2 = op2.map_or("single", |i| FORMS[i].id);
            self.failures
                .push(format!("{} {op2} {sql:?}: {d}", FORMS[op1].id));
        }
    }

    fn total(&self) -> Counts {
        sum_counts(&self.by_op1)
    }
}

/// The failure line for a failing outcome; `None` for equal and
/// unsupported.
fn failure_detail(o: &Outcome) -> Option<String> {
    match o {
        Outcome::Mismatch(d) => Some(format!("mismatch: {d}")),
        Outcome::FailOpen(d) => Some(format!("fail-open: {d}")),
        Outcome::Depth => Some("depth: RecursionLimit on a shallow case".to_owned()),
        Outcome::OracleError(d) => Some(format!("oracle-error: {d}")),
        Outcome::Equal | Outcome::Unsupported => None,
    }
}

fn sum_counts(counts: &[Counts]) -> Counts {
    let mut sum = Counts::default();
    for c in counts {
        sum.sum(c);
    }
    sum
}

/// Every count of the keyword family: per form (the `kw:` baseline lines),
/// and per keyword category, spelling and variant.
struct KwTally {
    by_form: Vec<Counts>,
    /// `[category][spelling][variant]`, in [`CATEGORIES`], [`SPELLINGS`]
    /// and [`KW_VARIANTS`] order, with the oracle accepts among them.
    by_class: [[[Counts; 2]; 2]; 4],
    oracle_ok_by_class: [[[usize; 2]; 2]; 4],
    /// One line per failing case, for the failure message.
    failures: Vec<String>,
}

impl KwTally {
    fn new() -> Self {
        KwTally {
            by_form: vec![Counts::default(); FORMS.len()],
            by_class: [[[Counts::default(); 2]; 2]; 4],
            oracle_ok_by_class: [[[0; 2]; 2]; 4],
            failures: Vec::new(),
        }
    }

    /// Count one case: form `op` then a keyword of `category`.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        op: usize,
        category: usize,
        spelling: Spelling,
        variant: KwVariant,
        sql: &str,
        oracle_ok: bool,
        o: &Outcome,
    ) {
        self.by_form[op].add(oracle_ok, o);
        let s = SPELLINGS
            .iter()
            .position(|&x| x == spelling)
            .unwrap_or_else(|| panic!("{spelling:?} not in SPELLINGS"));
        let v = KW_VARIANTS
            .iter()
            .position(|&x| x == variant)
            .unwrap_or_else(|| panic!("{variant:?} not in KW_VARIANTS"));
        self.by_class[category][s][v].add(oracle_ok, o);
        if oracle_ok {
            self.oracle_ok_by_class[category][s][v] += 1;
        }
        if let Some(d) = failure_detail(o) {
            self.failures
                .push(format!("kw:{} {sql:?}: {d}", FORMS[op].id));
        }
    }
}

/// Every count of the slot family: per `Ternary` or `List` op1 form (the
/// `slot:` baseline lines; 0 for the other forms), and per op2 shape and
/// variant.
struct SlotTally {
    by_form: Vec<Counts>,
    /// `[op2 shape][variant]`, in [`SHAPES`] and [`VARIANTS`] order, with
    /// the oracle accepts among them.
    by_shape: [[Counts; 2]; 5],
    oracle_ok_by_shape: [[usize; 2]; 5],
    /// One line per failing case, for the failure message.
    failures: Vec<String>,
}

impl SlotTally {
    fn new() -> Self {
        SlotTally {
            by_form: vec![Counts::default(); FORMS.len()],
            by_shape: [[Counts::default(); 2]; 5],
            oracle_ok_by_shape: [[0; 2]; 5],
            failures: Vec::new(),
        }
    }

    /// Count one case: op2 inside the slot of op1.
    fn record(
        &mut self,
        op1: usize,
        op2: usize,
        variant: Variant,
        sql: &str,
        oracle_ok: bool,
        o: &Outcome,
    ) {
        self.by_form[op1].add(oracle_ok, o);
        let s = shape_index(FORMS[op2].shape);
        let v = VARIANTS
            .iter()
            .position(|&x| x == variant)
            .unwrap_or_else(|| panic!("{variant:?} not in VARIANTS"));
        self.by_shape[s][v].add(oracle_ok, o);
        if oracle_ok {
            self.oracle_ok_by_shape[s][v] += 1;
        }
        if let Some(d) = failure_detail(o) {
            self.failures.push(format!(
                "slot:{} {} {sql:?}: {d}",
                FORMS[op1].id, FORMS[op2].id
            ));
        }
    }
}

/// The three families the baseline file pins, each with one line per form
/// it covers ([`Family::covers`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// The pair and single-form cases: `<id>` and `total`.
    Pairs,
    /// The keyword-after-form cases: `kw:<id>` and `kw:total`.
    Keywords,
    /// An operator inside a ternary or list form's slot: `slot:<id>` and
    /// `slot:total`, for the `Ternary` and `List` forms only.
    Slots,
    /// Each operand kind in each operand slot of a form: `operand:<id>` and
    /// `operand:total`.
    Operands,
}

const FAMILIES: [Family; 4] = [
    Family::Pairs,
    Family::Keywords,
    Family::Slots,
    Family::Operands,
];

impl Family {
    /// The baseline key of a form id (or of `total`) in this family.
    fn key(self, id: &str) -> String {
        match self {
            Family::Pairs => id.to_owned(),
            Family::Keywords => format!("kw:{id}"),
            Family::Slots => format!("slot:{id}"),
            Family::Operands => format!("operand:{id}"),
        }
    }

    /// The family a key belongs to, and the key without its prefix.
    fn of_key(key: &str) -> (Family, &str) {
        if let Some(id) = key.strip_prefix("kw:") {
            (Family::Keywords, id)
        } else if let Some(id) = key.strip_prefix("slot:") {
            (Family::Slots, id)
        } else if let Some(id) = key.strip_prefix("operand:") {
            (Family::Operands, id)
        } else {
            (Family::Pairs, key)
        }
    }

    fn index(self) -> usize {
        match self {
            Family::Pairs => 0,
            Family::Keywords => 1,
            Family::Slots => 2,
            Family::Operands => 3,
        }
    }

    /// Whether the family has a line for `form`: the slot family only for
    /// the `Ternary` and `List` forms, the others for every form.
    fn covers(self, form: &Form) -> bool {
        self != Family::Slots || matches!(form.shape, Shape::Ternary | Shape::List)
    }
}

/// The pinned `unsupported` counts, per form, of each family (0 for a form
/// the family does not cover).
#[derive(Debug, PartialEq, Eq)]
struct Baseline {
    pairs: Vec<usize>,
    keywords: Vec<usize>,
    slots: Vec<usize>,
    operands: Vec<usize>,
}

/// The baseline file: `<op1-id> unsupported=<n>` per form, then
/// `total unsupported=<n>`, and the same with a `kw:` prefix for the
/// keyword family and a `slot:` prefix for the slot family. Blank lines and
/// `#` comments are skipped. Every key must appear once, no other key may
/// appear (a `slot:` line only for a `Ternary` form), and each `total` must
/// be the sum of its family's lines.
fn parse_baseline(text: &str) -> Result<Baseline, String> {
    let mut counts: [Vec<Option<usize>>; 4] = [
        vec![None; FORMS.len()],
        vec![None; FORMS.len()],
        vec![None; FORMS.len()],
        vec![None; FORMS.len()],
    ];
    let mut totals: [Option<usize>; 4] = [None; 4];
    for (no, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || {
            format!(
                "{BASELINE_PATH}:{}: expected `<id> unsupported=<n>`, got {raw:?}",
                no + 1
            )
        };
        let (key, value) = line.split_once(' ').ok_or_else(bad)?;
        let n: usize = value
            .trim()
            .strip_prefix("unsupported=")
            .and_then(|n| n.parse().ok())
            .ok_or_else(bad)?;
        let (family, id) = Family::of_key(key);
        let f = family.index();
        let slot = if id == "total" {
            &mut totals[f]
        } else {
            let i = FORMS
                .iter()
                .position(|f| f.id == id)
                .ok_or_else(|| format!("{BASELINE_PATH}:{}: unknown form id {key:?}", no + 1))?;
            if !family.covers(&FORMS[i]) {
                return Err(format!(
                    "{BASELINE_PATH}:{}: {key:?} is no ternary or list form",
                    no + 1
                ));
            }
            &mut counts[f][i]
        };
        if slot.replace(n).is_some() {
            return Err(format!("{BASELINE_PATH}:{}: {key} appears twice", no + 1));
        }
    }
    let mut pinned: [Vec<usize>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for family in FAMILIES {
        let f = family.index();
        let lines: Vec<usize> = counts[f]
            .iter()
            .zip(FORMS)
            .map(|(n, form)| match n {
                Some(n) => Ok(*n),
                None if !family.covers(form) => Ok(0),
                None => Err(format!(
                    "{BASELINE_PATH}: no line for {}",
                    family.key(form.id)
                )),
            })
            .collect::<Result<_, _>>()?;
        let total_key = family.key("total");
        let total = totals[f].ok_or_else(|| format!("{BASELINE_PATH}: no `{total_key}` line"))?;
        let sum: usize = lines.iter().sum();
        if total != sum {
            return Err(format!(
                "{BASELINE_PATH}: {total_key}={total} but its lines sum to {sum}"
            ));
        }
        pinned[f] = lines;
    }
    let [pairs, keywords, slots, operands] = pinned;
    Ok(Baseline {
        pairs,
        keywords,
        slots,
        operands,
    })
}

/// Apply the gate to one family: `by_form` holds its counts per form,
/// `case_failures` its failing cases, `baseline` its pinned lines. `Err`
/// lists every failure; `Ok` lists the notices (a count that fell below its
/// baseline line).
fn gate(
    family: Family,
    by_form: &[Counts],
    case_failures: &[String],
    baseline: &[usize],
) -> Result<Vec<String>, Vec<String>> {
    let mut failures = Vec::new();
    let mut notices = Vec::new();
    let total = family.key("total");
    for ((form, counts), &pinned) in FORMS.iter().zip(by_form).zip(baseline) {
        if !family.covers(form) {
            continue;
        }
        let id = family.key(form.id);
        if counts.failures() > 0 {
            failures.push(format!(
                "{id}: mismatch={} fail-open={} depth={} oracle-error={} (must be 0)",
                counts.mismatch, counts.fail_open, counts.depth, counts.oracle_error
            ));
        }
        if counts.unsupported > pinned {
            failures.push(format!(
                "{id}: unsupported={} rose above baseline={pinned} in {BASELINE_PATH}",
                counts.unsupported
            ));
        } else if counts.unsupported < pinned {
            notices.push(format!(
                "NOTICE {id}: unsupported={} is below baseline={pinned}: lower {BASELINE_PATH} to `{id} unsupported={}` (and `{total}`) in this slice",
                counts.unsupported, counts.unsupported
            ));
        }
    }
    failures.extend(case_failures.iter().take(50).cloned());
    if failures.is_empty() {
        Ok(notices)
    } else {
        Err(failures)
    }
}

fn run_sweep() -> (Tally, Reasons) {
    let mut tally = Tally::new();
    let mut reasons = Reasons::new();
    let mut run = |op1: usize, op2: Option<usize>, sql: String| {
        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
        let outcome = classify(&sql, &oracle, &pure);
        tally.record(op1, op2, &sql, oracle.is_ok(), &outcome);
        reasons.record(Family::Pairs, &sql, oracle.is_ok(), &pure);
    };
    for (i1, op1) in FORMS.iter().enumerate() {
        for variant in VARIANTS {
            run(i1, None, case_single(op1, variant));
        }
        for (i2, op2) in FORMS.iter().enumerate() {
            for variant in VARIANTS {
                run(i1, Some(i2), case_sql(op1, op2, variant));
            }
        }
    }
    (tally, reasons)
}

fn run_keyword_sweep() -> (KwTally, Reasons) {
    let keywords = kwlist_keywords();
    let mut tally = KwTally::new();
    let mut reasons = Reasons::new();
    for (i, op) in FORMS.iter().enumerate() {
        for (name, category) in &keywords {
            let c = CATEGORIES
                .iter()
                .position(|k| k == category)
                .unwrap_or_else(|| panic!("{name}: unknown kwlist category {category}"));
            for spelling in SPELLINGS {
                let kw = spelling.write(name);
                for variant in KW_VARIANTS {
                    let sql = case_keyword(op, &kw, variant);
                    let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                    let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                    let outcome = classify(&sql, &oracle, &pure);
                    tally.record(i, c, spelling, variant, &sql, oracle.is_ok(), &outcome);
                    reasons.record(Family::Keywords, &sql, oracle.is_ok(), &pure);
                }
            }
        }
    }
    (tally, reasons)
}

fn run_slot_sweep() -> (SlotTally, Reasons) {
    let mut tally = SlotTally::new();
    let mut reasons = Reasons::new();
    for (i1, op1) in FORMS.iter().enumerate() {
        if !Family::Slots.covers(op1) {
            continue;
        }
        for (i2, op2) in FORMS.iter().enumerate() {
            for variant in VARIANTS {
                let sql = case_slot(op1, op2, variant);
                let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                let outcome = classify(&sql, &oracle, &pure);
                tally.record(i1, i2, variant, &sql, oracle.is_ok(), &outcome);
                reasons.record(Family::Slots, &sql, oracle.is_ok(), &pure);
            }
        }
    }
    (tally, reasons)
}

fn print_slot_tables(tally: &SlotTally) {
    header("slot: form");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        if Family::Slots.covers(form) {
            row(&Family::Slots.key(form.id), c);
        }
    }
    row("slot:total", &sum_counts(&tally.by_form));
    println!();
    println!("per op2 shape and variant: cases, oracle accepts");
    header("slot: op2 shape");
    for (s, shape) in SHAPES.iter().enumerate() {
        for (v, variant) in VARIANTS.iter().enumerate() {
            let counts = &tally.by_shape[s][v];
            let label = format!(
                "{}/{variant:?} ok={}/{}",
                shape.label(),
                tally.oracle_ok_by_shape[s][v],
                counts.total()
            );
            row(&label, counts);
        }
    }
}

/// What an operand kind of the operand-kind family is. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KindClass {
    /// [`VALUE_KINDS`]: DEFAULT, the constants, a typed literal, a
    /// parenthesis, a cast, a subscript, a qualified name.
    Value,
    /// A [`Shape::Prefix`] form over `k`.
    Prefix,
    /// A [`Shape::Postfix`] form over `k`.
    Postfix,
    /// A kwlist.h keyword alone, as a name: `abort`, `default`.
    Keyword,
    /// A call shape of a kwlist.h keyword: `kw(k)`, `kw(k, 1)`, `kw()`.
    Call,
}

const KIND_CLASSES: [KindClass; 5] = [
    KindClass::Value,
    KindClass::Prefix,
    KindClass::Postfix,
    KindClass::Keyword,
    KindClass::Call,
];

/// One operand kind: an id for the failure lines, its class and its text.
struct OperandKind {
    id: String,
    class: KindClass,
    text: String,
}

/// The operand kinds that are no form and no call. Their own names are
/// `k` and `l`, so a case reads apart from the form's `a`, `b`, ...
const VALUE_KINDS: &[(&str, &str)] = &[
    ("default", "DEFAULT"),
    ("null", "NULL"),
    ("true", "TRUE"),
    ("false", "FALSE"),
    ("integer", "1"),
    ("float", "1.5"),
    ("string", "'x'"),
    ("bit-string", "B'101'"),
    ("hex-string", "X'1F'"),
    ("param", "$1"),
    ("typed-literal", "text 'x'"),
    ("paren", "(k)"),
    ("paren-default", "(DEFAULT)"),
    ("cast", "k::int"),
    ("subscript", "k[1]"),
    ("qualified", "k.l"),
];

/// The call shapes, `{}` the keyword.
const CALL_SHAPES: [&str; 3] = ["{}(k)", "{}(k, 1)", "{}()"];

/// Every operand kind: [`VALUE_KINDS`], each prefix and postfix form of
/// [`FORMS`] over `k`, and every kwlist.h keyword (lower case) alone and
/// in the three [`CALL_SHAPES`].
fn operand_kinds() -> Vec<OperandKind> {
    let mut kinds: Vec<OperandKind> = VALUE_KINDS
        .iter()
        .map(|(id, text)| OperandKind {
            id: (*id).to_owned(),
            class: KindClass::Value,
            text: (*text).to_owned(),
        })
        .collect();
    for f in FORMS {
        let (class, text) = match f.shape {
            Shape::Prefix => (KindClass::Prefix, format!("{} k", f.text)),
            Shape::Postfix => (KindClass::Postfix, format!("k {}", f.text)),
            _ => continue,
        };
        kinds.push(OperandKind {
            id: f.id.to_owned(),
            class,
            text,
        });
    }
    for (kw, _) in kwlist_keywords() {
        kinds.push(OperandKind {
            id: kw.clone(),
            class: KindClass::Keyword,
            text: kw.clone(),
        });
        for shape in CALL_SHAPES {
            let text = shape.replace("{}", &kw);
            kinds.push(OperandKind {
                id: text.clone(),
                class: KindClass::Call,
                text,
            });
        }
    }
    kinds
}

/// The contexts a kind takes inside a ternary form's slot, `{}` the kind:
/// in a BETWEEN's lower bound (gram.y's `b_expr`), after a prefix operator,
/// a binary operator, `OPERATOR(+)` or `IS DISTINCT FROM`, and before a
/// cast or `IS DOCUMENT`.
const LOWER_CONTEXTS: [&str; 6] = [
    "- {}",
    "m + {}",
    "OPERATOR(+) {}",
    "m IS DISTINCT FROM {}",
    "{}::int",
    "{} IS DOCUMENT",
];

/// Where the operand-kind family puts the kind in a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OperandSlot {
    /// The left operand.
    Left,
    /// The `n`th `{}` inside the form: BETWEEN's lower bound, the pattern
    /// of an ESCAPE form, an IN element, the ANY operand.
    Inside(usize),
    /// The right operand: a BETWEEN's upper bound, the ESCAPE operand, the
    /// AT TIME ZONE zone, a prefix or `OPERATOR` operand.
    Right,
    /// The first `{}` of a ternary form, in the [`LOWER_CONTEXTS`] entry.
    Lower(usize),
}

const SLOT_LABELS: [&str; 4] = ["left", "inside", "right", "lower"];

impl OperandSlot {
    fn label_index(self) -> usize {
        match self {
            OperandSlot::Left => 0,
            OperandSlot::Inside(_) => 1,
            OperandSlot::Right => 2,
            OperandSlot::Lower(_) => 3,
        }
    }
}

/// Every operand slot of `form`, in text order, then the lower-bound
/// contexts of a ternary form.
fn operand_slots(form: &Form) -> Vec<OperandSlot> {
    let mut slots = Vec::new();
    if form.shape.takes_left() {
        slots.push(OperandSlot::Left);
    }
    slots.extend((0..form.text.matches("{}").count()).map(OperandSlot::Inside));
    if form.shape.takes_right() {
        slots.push(OperandSlot::Right);
    }
    if form.shape == Shape::Ternary {
        slots.extend((0..LOWER_CONTEXTS.len()).map(OperandSlot::Lower));
    }
    slots
}

/// The statement for `kind` in `slot` of `form`: the form's single
/// expression ([`single_expr`]) with `kind` in place of one operand name.
fn case_operand(form: &Form, slot: OperandSlot, kind: &str) -> String {
    let mut names = Names(0);
    let operand = |here: bool, names: &mut Names| {
        if here {
            kind.to_owned()
        } else {
            names.next()
        }
    };
    let mut x = String::new();
    if form.shape.takes_left() {
        x.push_str(&operand(slot == OperandSlot::Left, &mut names));
        x.push(' ');
    }
    let mut parts = form.text.split("{}");
    x.push_str(parts.next().unwrap_or_default());
    for (i, rest) in parts.enumerate() {
        match slot {
            OperandSlot::Lower(c) if i == 0 => {
                x.push_str(&LOWER_CONTEXTS[c].replace("{}", kind));
            }
            _ => x.push_str(&operand(slot == OperandSlot::Inside(i), &mut names)),
        }
        x.push_str(rest);
    }
    if form.shape.takes_right() {
        x.push(' ');
        x.push_str(&operand(slot == OperandSlot::Right, &mut names));
    }
    format!("SELECT {x}")
}

/// Every count of the operand-kind family: per form (the `operand:`
/// baseline lines), and per kind class and slot.
struct OperandTally {
    by_form: Vec<Counts>,
    /// `[kind class][slot]`, in [`KIND_CLASSES`] and [`SLOT_LABELS`] order,
    /// with the oracle accepts among them.
    by_class: [[Counts; 4]; 5],
    oracle_ok_by_class: [[usize; 4]; 5],
    /// One line per failing case, for the failure message.
    failures: Vec<String>,
}

impl OperandTally {
    fn new() -> Self {
        OperandTally {
            by_form: vec![Counts::default(); FORMS.len()],
            by_class: [[Counts::default(); 4]; 5],
            oracle_ok_by_class: [[0; 4]; 5],
            failures: Vec::new(),
        }
    }

    /// Count one case: `kind` in `slot` of form `op`.
    fn record(
        &mut self,
        op: usize,
        kind: &OperandKind,
        slot: OperandSlot,
        sql: &str,
        oracle_ok: bool,
        o: &Outcome,
    ) {
        self.by_form[op].add(oracle_ok, o);
        let class = kind.class;
        let c = KIND_CLASSES
            .iter()
            .position(|&x| x == class)
            .unwrap_or_else(|| panic!("{class:?} not in KIND_CLASSES"));
        let s = slot.label_index();
        self.by_class[c][s].add(oracle_ok, o);
        if oracle_ok {
            self.oracle_ok_by_class[c][s] += 1;
        }
        if let Some(d) = failure_detail(o) {
            self.failures.push(format!(
                "operand:{} {slot:?} {} {sql:?}: {d}",
                FORMS[op].id, kind.id
            ));
        }
    }
}

/// Cases per `operand:` baseline line of `form`: every kind in every slot.
fn per_form_operand(form: &Form, kinds: usize) -> usize {
    operand_slots(form).len() * kinds
}

fn run_operand_sweep() -> (OperandTally, Reasons) {
    let kinds = operand_kinds();
    let mut tally = OperandTally::new();
    let mut reasons = Reasons::new();
    for (i, form) in FORMS.iter().enumerate() {
        for slot in operand_slots(form) {
            for kind in &kinds {
                let sql = case_operand(form, slot, &kind.text);
                let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                let outcome = classify(&sql, &oracle, &pure);
                tally.record(i, kind, slot, &sql, oracle.is_ok(), &outcome);
                reasons.record(Family::Operands, &sql, oracle.is_ok(), &pure);
            }
        }
    }
    (tally, reasons)
}

fn print_operand_tables(tally: &OperandTally) {
    header("operand: form");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        row(&Family::Operands.key(form.id), c);
    }
    row("operand:total", &sum_counts(&tally.by_form));
    println!();
    println!("per kind class and slot: cases, oracle accepts");
    header("operand: class");
    for (c, class) in KIND_CLASSES.iter().enumerate() {
        for (s, slot) in SLOT_LABELS.iter().enumerate() {
            let counts = &tally.by_class[c][s];
            let label = format!(
                "{class:?}/{slot} ok={}/{}",
                tally.oracle_ok_by_class[c][s],
                counts.total()
            );
            row(&label, counts);
        }
    }
}

fn print_keyword_tables(tally: &KwTally) {
    header("kw: form");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        row(&Family::Keywords.key(form.id), c);
    }
    row("kw:total", &sum_counts(&tally.by_form));
    println!();
    println!("per keyword category, spelling and variant: cases, oracle accepts");
    header("kw: class");
    for (c, category) in CATEGORIES.iter().enumerate() {
        for (s, spelling) in SPELLINGS.iter().enumerate() {
            for (v, variant) in KW_VARIANTS.iter().enumerate() {
                let counts = &tally.by_class[c][s][v];
                let label = format!(
                    "{}/{spelling:?}/{variant:?} ok={}/{}",
                    category.trim_end_matches("_KEYWORD").to_ascii_lowercase(),
                    tally.oracle_ok_by_class[c][s][v],
                    counts.total()
                );
                row(&label, counts);
            }
        }
    }
}

fn header(first: &str) {
    println!(
        "{first:<44} {:>6} {:>11} {:>11} {:>11} {:>8} {:>9} {:>5} {:>12}",
        "equal",
        "both-reject",
        "unsupported",
        "(oracle-ok)",
        "mismatch",
        "fail-open",
        "depth",
        "oracle-error"
    );
}

fn row(label: &str, c: &Counts) {
    println!(
        "{label:<44} {:>6} {:>11} {:>11} {:>11} {:>8} {:>9} {:>5} {:>12}",
        c.equal,
        c.both_reject,
        c.unsupported,
        c.unsupported_oracle_ok,
        c.mismatch,
        c.fail_open,
        c.depth,
        c.oracle_error
    );
}

fn print_tables(tally: &Tally) {
    header("op1");
    for (form, c) in FORMS.iter().zip(&tally.by_op1) {
        row(form.id, c);
    }
    row("total", &tally.total());
    println!();
    println!("per shape pair (op1 then op2): cases, oracle accepts");
    header("shapes");
    for (s1, shape1) in SHAPES.iter().enumerate() {
        for (s2, shape2) in SHAPES.iter().enumerate() {
            let c = &tally.by_shapes[s1][s2];
            let label = format!(
                "{}/{} ok={}/{}",
                shape1.label(),
                shape2.label(),
                tally.oracle_ok_by_shapes[s1][s2],
                c.total()
            );
            row(&label, c);
        }
    }
    println!();
    println!("single forms per shape: cases, oracle accepts");
    header("shape");
    for (i, shape) in SHAPES.iter().enumerate() {
        let c = &tally.single[i];
        let label = format!(
            "{} ok={}/{}",
            shape.label(),
            tally.oracle_ok_single[i],
            c.total()
        );
        row(&label, c);
    }
}

/// The form table is well formed: unique ids, and each text holds the
/// inside operands its shape says.
#[test]
fn form_table_is_well_formed() {
    for (i, f) in FORMS.iter().enumerate() {
        assert!(
            FORMS[..i].iter().all(|g| g.id != f.id),
            "form id {} appears twice",
            f.id
        );
        assert!(
            f.id != "total" && !f.id.contains(' ') && !f.id.contains(':'),
            "form id {:?} cannot be a baseline id",
            f.id
        );
        let inside = f.text.matches("{}").count();
        assert!(
            f.shape.inside_operands().contains(&inside),
            "{}: {inside} inside operands for shape {:?}",
            f.id,
            f.shape
        );
    }
}

/// The composition rule, on one pair of each shape class.
#[test]
fn pairs_compose_as_documented() {
    let by_id = |id: &str| {
        FORMS
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let cases = [
        ("plus", "mul", "SELECT a + b * c", "SELECT (a + b) * c"),
        ("lt", "lt", "SELECT a < b < c", "SELECT (a < b) < c"),
        ("neg", "plus", "SELECT - a + b", "SELECT (- a) + b"),
        ("plus", "neg", "SELECT a + - b", "SELECT a + (- b)"),
        ("not", "not", "SELECT NOT NOT a", "SELECT NOT (NOT a)"),
        (
            "eq",
            "is-null",
            "SELECT a = b IS NULL",
            "SELECT (a = b) IS NULL",
        ),
        (
            "is-null",
            "eq",
            "SELECT a IS NULL = b",
            "SELECT (a IS NULL) = b",
        ),
        (
            "is-null",
            "not",
            "SELECT a IS NULL NOT b",
            "SELECT a IS NULL (NOT b)",
        ),
        (
            "between",
            "plus",
            "SELECT a BETWEEN b AND c + d",
            "SELECT (a BETWEEN b AND c) + d",
        ),
        (
            "plus",
            "between",
            "SELECT a + b BETWEEN c AND d",
            "SELECT (a + b) BETWEEN c AND d",
        ),
        (
            "in",
            "eq-any",
            "SELECT a IN (b, c) = ANY (d)",
            "SELECT (a IN (b, c)) = ANY (d)",
        ),
        (
            "like-escape",
            "collate",
            "SELECT a LIKE b ESCAPE c COLLATE \"C\"",
            "SELECT (a LIKE b ESCAPE c) COLLATE \"C\"",
        ),
    ];
    for (op1, op2, plain, paren) in cases {
        let (f1, f2) = (by_id(op1), by_id(op2));
        assert_eq!(case_sql(f1, f2, Variant::Plain), plain, "{op1} {op2} plain");
        assert_eq!(case_sql(f1, f2, Variant::Paren), paren, "{op1} {op2} paren");
    }
}

/// The single-form rule, on one form of each shape.
#[test]
fn single_forms_compose_as_documented() {
    let by_id = |id: &str| {
        FORMS
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let cases = [
        ("plus", "SELECT a + b", "SELECT (a + b)"),
        (
            "at-time-zone",
            "SELECT a AT TIME ZONE b",
            "SELECT (a AT TIME ZONE b)",
        ),
        (
            "between",
            "SELECT a BETWEEN b AND c",
            "SELECT (a BETWEEN b AND c)",
        ),
        ("is-null", "SELECT a IS NULL", "SELECT (a IS NULL)"),
        ("cast", "SELECT a ::int", "SELECT (a ::int)"),
        ("neg", "SELECT - a", "SELECT (- a)"),
        ("not", "SELECT NOT a", "SELECT (NOT a)"),
        ("in", "SELECT a IN (b, c)", "SELECT (a IN (b, c))"),
        ("eq-any", "SELECT a = ANY (b)", "SELECT (a = ANY (b))"),
    ];
    for (id, plain, paren) in cases {
        let f = by_id(id);
        assert_eq!(case_single(f, Variant::Plain), plain, "{id} plain");
        assert_eq!(case_single(f, Variant::Paren), paren, "{id} paren");
    }
}

/// The sweep: every ordered pair in both variants, gated by the baseline.
#[test]
fn every_operator_pair() {
    let baseline = parse_baseline(BASELINE).unwrap_or_else(|e| panic!("{e}"));
    let (tally, reasons) = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, run_sweep)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    print_tables(&tally);

    assert_eq!(
        tally.total().total(),
        FORMS.len() * PER_OP1,
        "cases generated"
    );
    for (form, c) in FORMS.iter().zip(&tally.by_op1) {
        assert_eq!(
            c.total(),
            PER_OP1,
            "{}: one case per op2 (and alone) and variant",
            form.id
        );
    }
    let singles: usize = tally.single.iter().map(Counts::total).sum();
    assert_eq!(singles, FORMS.len() * VARIANTS.len(), "single-form cases");

    match gate(
        Family::Pairs,
        &tally.by_op1,
        &tally.failures,
        &baseline.pairs,
    ) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("operator-pair gate failed:\n{}", failures.join("\n")),
    }
    reasons.check(Family::Pairs);
}

/// The keyword cases compose as the module doc says.
#[test]
fn keyword_cases_compose_as_documented() {
    let by_id = |id: &str| {
        FORMS
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let cases = [
        ("plus", "at", "SELECT a + b at", "SELECT a + b at c"),
        ("neg", "LIKE", "SELECT - a LIKE", "SELECT - a LIKE b"),
        (
            "is-null",
            "and",
            "SELECT a IS NULL and",
            "SELECT a IS NULL and b",
        ),
        (
            "between",
            "COLLATE",
            "SELECT a BETWEEN b AND c COLLATE",
            "SELECT a BETWEEN b AND c COLLATE d",
        ),
        (
            "in",
            "as",
            "SELECT a IN (b, c) as",
            "SELECT a IN (b, c) as d",
        ),
        (
            "cast",
            "from",
            "SELECT a ::int from",
            "SELECT a ::int from b",
        ),
    ];
    for (id, kw, bare, completed) in cases {
        let f = by_id(id);
        assert_eq!(case_keyword(f, kw, KwVariant::Bare), bare, "{id} {kw} bare");
        assert_eq!(
            case_keyword(f, kw, KwVariant::Completed),
            completed,
            "{id} {kw} completed"
        );
    }
    let keywords = kwlist_keywords();
    assert_eq!(keywords.len(), KEYWORD_COUNT, "kwlist.h PG_KEYWORD lines");
    assert_eq!(keywords[0].0, "abort");
    for (name, category) in &keywords {
        assert!(
            CATEGORIES.contains(&category.as_str()),
            "{name}: unknown category {category}"
        );
    }
}

/// The keyword family: every form, then every kwlist.h keyword, in both
/// spellings and both variants, gated by the `kw:` baseline lines.
#[test]
fn every_keyword_after_every_form() {
    let baseline = parse_baseline(BASELINE).unwrap_or_else(|e| panic!("{e}"));
    let started = std::time::Instant::now();
    let (tally, reasons) = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, run_keyword_sweep)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    println!("keyword sweep: {:?}", started.elapsed());
    print_keyword_tables(&tally);

    let total = sum_counts(&tally.by_form);
    assert_eq!(total.total(), FORMS.len() * PER_FORM_KW, "cases generated");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        assert_eq!(
            c.total(),
            PER_FORM_KW,
            "kw:{}: one case per keyword, spelling and variant",
            form.id
        );
    }

    match gate(
        Family::Keywords,
        &tally.by_form,
        &tally.failures,
        &baseline.keywords,
    ) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("keyword-after-form gate failed:\n{}", failures.join("\n")),
    }
    reasons.check(Family::Keywords);
}

/// The slot cases compose as the module doc says.
#[test]
fn slot_cases_compose_as_documented() {
    let by_id = |id: &str| {
        FORMS
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let cases = [
        (
            "between",
            "plus",
            "SELECT a BETWEEN b + c AND d",
            "SELECT a BETWEEN (b + c) AND d",
        ),
        (
            "between",
            "not",
            "SELECT a BETWEEN NOT b AND c",
            "SELECT a BETWEEN (NOT b) AND c",
        ),
        (
            "not-between",
            "is-null",
            "SELECT a NOT BETWEEN b IS NULL AND c",
            "SELECT a NOT BETWEEN (b IS NULL) AND c",
        ),
        (
            "between-symmetric",
            "between",
            "SELECT a BETWEEN SYMMETRIC b BETWEEN c AND d AND e",
            "SELECT a BETWEEN SYMMETRIC (b BETWEEN c AND d) AND e",
        ),
        (
            "between",
            "in",
            "SELECT a BETWEEN b IN (c, d) AND e",
            "SELECT a BETWEEN (b IN (c, d)) AND e",
        ),
        (
            "like-escape",
            "and",
            "SELECT a LIKE b AND c ESCAPE d",
            "SELECT a LIKE (b AND c) ESCAPE d",
        ),
        (
            "similar-escape",
            "cast",
            "SELECT a SIMILAR TO b ::int ESCAPE c",
            "SELECT a SIMILAR TO (b ::int) ESCAPE c",
        ),
        (
            "in",
            "plus",
            "SELECT a IN (b + c, d)",
            "SELECT a IN ((b + c), d)",
        ),
        (
            "not-in",
            "not",
            "SELECT a NOT IN (NOT b)",
            "SELECT a NOT IN ((NOT b))",
        ),
        (
            "eq-any",
            "between",
            "SELECT a = ANY (b BETWEEN c AND d)",
            "SELECT a = ANY ((b BETWEEN c AND d))",
        ),
        (
            "like-any",
            "in",
            "SELECT a LIKE ANY (b IN (c, d))",
            "SELECT a LIKE ANY ((b IN (c, d)))",
        ),
    ];
    for (op1, op2, plain, paren) in cases {
        let (f1, f2) = (by_id(op1), by_id(op2));
        assert_eq!(
            case_slot(f1, f2, Variant::Plain),
            plain,
            "{op1} {op2} plain"
        );
        assert_eq!(
            case_slot(f1, f2, Variant::Paren),
            paren,
            "{op1} {op2} paren"
        );
    }
    let slotted = FORMS.iter().filter(|f| Family::Slots.covers(f)).count();
    assert_eq!(slotted, 24, "the ternary and list forms");
}

/// The slot family: every form inside every ternary or list form's slot,
/// in both variants, gated by the `slot:` baseline lines.
#[test]
fn every_form_inside_every_ternary_slot() {
    let baseline = parse_baseline(BASELINE).unwrap_or_else(|e| panic!("{e}"));
    let (tally, reasons) = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, run_slot_sweep)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    print_slot_tables(&tally);

    let slotted = FORMS.iter().filter(|f| Family::Slots.covers(f)).count();
    let total = sum_counts(&tally.by_form);
    assert_eq!(total.total(), slotted * PER_SLOT, "cases generated");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        let want = if Family::Slots.covers(form) {
            PER_SLOT
        } else {
            0
        };
        assert_eq!(
            c.total(),
            want,
            "slot:{}: one case per op2 and variant",
            form.id
        );
    }

    match gate(
        Family::Slots,
        &tally.by_form,
        &tally.failures,
        &baseline.slots,
    ) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("ternary-slot gate failed:\n{}", failures.join("\n")),
    }
    reasons.check(Family::Slots);
}

/// The operand cases compose as the module doc says.
#[test]
fn operand_cases_compose_as_documented() {
    let by_id = |id: &str| {
        FORMS
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form {id}"))
    };
    let cases = [
        ("plus", OperandSlot::Left, "DEFAULT", "SELECT DEFAULT + a"),
        ("plus", OperandSlot::Right, "k[1]", "SELECT a + k[1]"),
        (
            "between",
            OperandSlot::Inside(0),
            "DEFAULT",
            "SELECT a BETWEEN DEFAULT AND b",
        ),
        (
            "between",
            OperandSlot::Right,
            "DEFAULT",
            "SELECT a BETWEEN b AND DEFAULT",
        ),
        (
            "not-between-symmetric",
            OperandSlot::Lower(1),
            "coalesce(k)",
            "SELECT a NOT BETWEEN SYMMETRIC m + coalesce(k) AND b",
        ),
        (
            "between",
            OperandSlot::Lower(4),
            "k IS NULL",
            "SELECT a BETWEEN k IS NULL::int AND b",
        ),
        ("in", OperandSlot::Inside(0), "1.5", "SELECT a IN (1.5, b)"),
        ("in", OperandSlot::Inside(1), "$1", "SELECT a IN (b, $1)"),
        (
            "eq-any",
            OperandSlot::Inside(0),
            "k.l",
            "SELECT a = ANY (k.l)",
        ),
        (
            "like-escape",
            OperandSlot::Right,
            "'x'",
            "SELECT a LIKE b ESCAPE 'x'",
        ),
        (
            "at-time-zone",
            OperandSlot::Right,
            "row()",
            "SELECT a AT TIME ZONE row()",
        ),
        ("neg", OperandSlot::Right, "NULL", "SELECT - NULL"),
        (
            "operator-minus",
            OperandSlot::Right,
            "TRUE",
            "SELECT OPERATOR(pg_catalog.-) TRUE",
        ),
        (
            "cast",
            OperandSlot::Left,
            "text 'x'",
            "SELECT text 'x' ::int",
        ),
    ];
    for (id, slot, kind, sql) in cases {
        assert_eq!(case_operand(by_id(id), slot, kind), sql, "{id} {slot:?}");
    }
    assert_eq!(
        operand_slots(by_id("between")),
        [
            vec![
                OperandSlot::Left,
                OperandSlot::Inside(0),
                OperandSlot::Right
            ],
            (0..LOWER_CONTEXTS.len()).map(OperandSlot::Lower).collect(),
        ]
        .concat()
    );
    assert_eq!(
        operand_slots(by_id("in")),
        [
            OperandSlot::Left,
            OperandSlot::Inside(0),
            OperandSlot::Inside(1)
        ]
    );
    assert_eq!(operand_slots(by_id("is-null")), [OperandSlot::Left]);
    assert_eq!(operand_slots(by_id("not")), [OperandSlot::Right]);
    let kinds = operand_kinds();
    let calls = kinds.iter().filter(|k| k.class == KindClass::Call).count();
    assert_eq!(calls, KEYWORD_COUNT * CALL_SHAPES.len(), "call kinds");
    let keywords = kinds
        .iter()
        .filter(|k| k.class == KindClass::Keyword)
        .count();
    assert_eq!(keywords, KEYWORD_COUNT, "keyword kinds");
    for (class, shape) in [(KindClass::Prefix, Prefix), (KindClass::Postfix, Postfix)] {
        let n = kinds.iter().filter(|k| k.class == class).count();
        let forms = FORMS.iter().filter(|f| f.shape == shape).count();
        assert_eq!(n, forms, "{class:?} kinds");
    }
    assert!(kinds.iter().any(|k| k.text == "DEFAULT"));
    assert!(kinds.iter().any(|k| k.text == "coalesce(k, 1)"));
}

/// The operand-kind family: every operand kind in every operand slot of
/// every form, gated by the `operand:` baseline lines.
#[test]
fn every_operand_kind_in_every_slot() {
    let baseline = parse_baseline(BASELINE).unwrap_or_else(|e| panic!("{e}"));
    let started = std::time::Instant::now();
    let (tally, reasons) = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, run_operand_sweep)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    println!("operand sweep: {:?}", started.elapsed());
    print_operand_tables(&tally);

    let kinds = operand_kinds().len();
    let want: usize = FORMS.iter().map(|f| per_form_operand(f, kinds)).sum();
    let total = sum_counts(&tally.by_form);
    assert_eq!(total.total(), want, "cases generated");
    for (form, c) in FORMS.iter().zip(&tally.by_form) {
        assert_eq!(
            c.total(),
            per_form_operand(form, kinds),
            "operand:{}: one case per kind and slot",
            form.id
        );
    }

    match gate(
        Family::Operands,
        &tally.by_form,
        &tally.failures,
        &baseline.operands,
    ) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("operand-kind gate failed:\n{}", failures.join("\n")),
    }
    reasons.check(Family::Operands);
}

/// The first form a family covers.
fn first_covered(family: Family) -> &'static Form {
    FORMS
        .iter()
        .find(|f| family.covers(f))
        .unwrap_or_else(|| panic!("{family:?} covers no form"))
}

/// A baseline text with every line of every family set to 1.
fn ones_baseline() -> String {
    FAMILIES
        .iter()
        .flat_map(|&family| {
            let covered: Vec<&Form> = FORMS.iter().filter(|f| family.covers(f)).collect();
            let total = format!("{} unsupported={}\n", family.key("total"), covered.len());
            covered
                .into_iter()
                .map(move |f| format!("{} unsupported=1\n", family.key(f.id)))
                .chain([total])
        })
        .collect()
}

/// The baseline file itself is well formed and covers every form id, in
/// both families.
#[test]
fn baseline_parser_is_strict() {
    let good = ones_baseline();
    let slots: Vec<usize> = FORMS
        .iter()
        .map(|f| usize::from(Family::Slots.covers(f)))
        .collect();
    assert_eq!(
        parse_baseline(&good),
        Ok(Baseline {
            pairs: vec![1; FORMS.len()],
            keywords: vec![1; FORMS.len()],
            slots,
            operands: vec![1; FORMS.len()],
        })
    );
    for family in FAMILIES {
        let n = FORMS.iter().filter(|f| family.covers(f)).count();
        let first = family.key(first_covered(family).id);
        let total = family.key("total");
        let missing = good.replacen(&format!("{first} unsupported=1\n"), "", 1);
        assert!(
            parse_baseline(&missing).is_err(),
            "{family:?}: a missing id fails"
        );
        let twice = format!("{good}{first} unsupported=1\n");
        assert!(
            parse_baseline(&twice).is_err(),
            "{family:?}: a repeated id fails"
        );
        let unknown = format!("{good}{} unsupported=0\n", family.key("nope"));
        assert!(
            parse_baseline(&unknown).is_err(),
            "{family:?}: an unknown id fails"
        );
        let no_total = good.replacen(&format!("\n{total} unsupported={n}\n"), "\n", 1);
        assert_ne!(no_total, good, "{family:?}: the total line was removed");
        assert!(
            parse_baseline(&no_total).is_err(),
            "{family:?}: a missing total fails"
        );
        let bad_total = good.replacen(
            &format!("\n{total} unsupported={n}\n"),
            &format!("\n{total} unsupported=0\n"),
            1,
        );
        assert_ne!(bad_total, good, "{family:?}: the total line was changed");
        assert!(
            parse_baseline(&bad_total).is_err(),
            "{family:?}: a wrong total fails"
        );
    }
    let garbage = good.replacen("unsupported=1", "unsupported=x", 1);
    assert!(parse_baseline(&garbage).is_err(), "a bad number fails");
    // A `slot:` line for a form that is not ternary or a list fails.
    let not_slotted = format!("{good}slot:plus unsupported=0\n");
    assert!(
        parse_baseline(&not_slotted).is_err(),
        "a slot line for a binary form fails"
    );
}

/// The ratchet: a rise fails, a fall passes with a notice, equal is silent,
/// in both families.
#[test]
fn gate_is_a_ratchet() {
    let mut pairs = Tally::new();
    pairs.record(0, Some(0), "SELECT a + b + c", true, &Outcome::Unsupported);
    let mut keywords = KwTally::new();
    keywords.record(
        0,
        0,
        Spelling::Lower,
        KwVariant::Bare,
        "SELECT a + b abort",
        true,
        &Outcome::Unsupported,
    );
    let between = FORMS
        .iter()
        .position(|f| f.id == "between")
        .unwrap_or_else(|| panic!("no form between"));
    let mut slots = SlotTally::new();
    slots.record(
        between,
        0,
        Variant::Plain,
        "SELECT a BETWEEN b + c AND d",
        true,
        &Outcome::Unsupported,
    );
    let kinds = operand_kinds();
    let mut operands = OperandTally::new();
    operands.record(
        0,
        &kinds[0],
        OperandSlot::Left,
        "SELECT DEFAULT + a",
        true,
        &Outcome::Unsupported,
    );
    for (family, at, by_form, failures) in [
        (Family::Pairs, 0, &pairs.by_op1, &pairs.failures),
        (Family::Keywords, 0, &keywords.by_form, &keywords.failures),
        (Family::Slots, between, &slots.by_form, &slots.failures),
        (Family::Operands, 0, &operands.by_form, &operands.failures),
    ] {
        let mut lower = vec![0; FORMS.len()];
        assert!(
            gate(family, by_form, failures, &lower).is_err(),
            "{family:?}: a rise above the baseline fails"
        );
        lower[at] = 1;
        assert_eq!(
            gate(family, by_form, failures, &lower),
            Ok(vec![]),
            "{family:?}: equal passes silently"
        );
        lower[at] = 2;
        let notices = gate(family, by_form, failures, &lower).expect("a fall passes");
        assert_eq!(notices.len(), 1);
        let line = format!("`{} unsupported=1`", family.key(FORMS[at].id));
        assert!(
            notices[0].contains("lower corpus/operator-pairs-baseline.txt")
                && notices[0].contains(&line),
            "{notices:?}"
        );
    }
}

/// The failure counters reach the gate: a real tree difference from
/// `classify` (two parsers, different SQL), a fail-open from `classify` (an
/// oracle reject against a pg-parser accept), a depth hit and an oracle
/// error each fail it, even under a generous baseline, in both families.
#[test]
fn gate_fails_on_every_failure_bucket() {
    let generous = vec![PER_FORM_KW.max(PER_OP1); FORMS.len()];
    let oracle = pg_query::parse("SELECT 1 AS a").map(|r| r.protobuf);
    let pure = pg_parser::parse("SELECT 1 AS b").map(|r| r.protobuf);
    let differs = classify("SELECT 1 AS a", &oracle, &pure);
    assert!(matches!(differs, Outcome::Mismatch(_)), "{differs:?}");
    let rejected = pg_query::parse("SELECT a < b < c").map(|r| r.protobuf);
    assert!(rejected.is_err(), "the oracle rejects a < b < c");
    let accepted = pg_parser::parse("SELECT 1").map(|r| r.protobuf);
    let open = classify("SELECT a < b < c", &rejected, &accepted);
    assert!(matches!(open, Outcome::FailOpen(_)), "{open:?}");
    let lt = FORMS
        .iter()
        .position(|f| f.id == "lt")
        .unwrap_or_else(|| panic!("no form lt"));
    let between = FORMS
        .iter()
        .position(|f| f.id == "between")
        .unwrap_or_else(|| panic!("no form between"));
    let kinds = operand_kinds();
    assert_eq!(kinds[0].text, "DEFAULT");
    for outcome in [
        differs,
        open,
        Outcome::Depth,
        Outcome::OracleError("injected".to_owned()),
    ] {
        let mut tally = Tally::new();
        tally.record(lt, Some(lt), "SELECT a < b < c", false, &outcome);
        let err = gate(Family::Pairs, &tally.by_op1, &tally.failures, &generous)
            .expect_err("a failure bucket must fail the gate");
        assert!(err.iter().any(|e| e.contains("lt")), "{outcome:?}: {err:?}");
        let mut kw = KwTally::new();
        kw.record(
            lt,
            0,
            Spelling::Upper,
            KwVariant::Completed,
            "SELECT a < b AT c",
            false,
            &outcome,
        );
        let err = gate(Family::Keywords, &kw.by_form, &kw.failures, &generous)
            .expect_err("a keyword failure bucket must fail the gate");
        assert!(
            err.iter().any(|e| e.contains("kw:lt")),
            "{outcome:?}: {err:?}"
        );
        let mut slot = SlotTally::new();
        slot.record(
            between,
            lt,
            Variant::Plain,
            "SELECT a BETWEEN b < c AND d",
            false,
            &outcome,
        );
        let err = gate(Family::Slots, &slot.by_form, &slot.failures, &generous)
            .expect_err("a slot failure bucket must fail the gate");
        assert!(
            err.iter().any(|e| e.contains("slot:between")),
            "{outcome:?}: {err:?}"
        );
        let mut operand = OperandTally::new();
        operand.record(
            between,
            &kinds[0],
            OperandSlot::Inside(0),
            "SELECT a BETWEEN DEFAULT AND b",
            false,
            &outcome,
        );
        let err = gate(
            Family::Operands,
            &operand.by_form,
            &operand.failures,
            &generous,
        )
        .expect_err("an operand failure bucket must fail the gate");
        assert!(
            err.iter().any(|e| e.contains("operand:between")),
            "{outcome:?}: {err:?}"
        );
    }
    let mut tally = Tally::new();
    tally.record(lt, Some(lt), "SELECT a < b < c", false, &Outcome::Equal);
    assert!(
        gate(Family::Pairs, &tally.by_op1, &tally.failures, &generous).is_ok(),
        "both-reject passes"
    );
    let mut kw = KwTally::new();
    kw.record(
        lt,
        0,
        Spelling::Lower,
        KwVariant::Bare,
        "SELECT a < b at",
        false,
        &Outcome::Equal,
    );
    assert!(
        gate(Family::Keywords, &kw.by_form, &kw.failures, &generous).is_ok(),
        "keyword both-reject passes"
    );
}

/// A reason row matches by family, context, token (any case) and the
/// oracle's verdict, and a case no row explains fails the check.
#[test]
fn reasons_match_exactly_and_fail_when_unexplained() {
    let after = |token: &str| {
        format!("{AFTER_TARGET} starting with '{token}' (not in the seed grammar yet)")
    };
    let from = REASONS
        .iter()
        .position(|r| r.tokens.contains(&"FROM"))
        .unwrap_or_else(|| panic!("no FROM row"));
    assert_eq!(
        reason_of(Family::Keywords, true, &after("from")),
        Some(from)
    );
    assert_eq!(
        reason_of(Family::Keywords, true, &after("FROM")),
        Some(from)
    );
    // The wrong verdict, family, token or context matches no row.
    assert_eq!(reason_of(Family::Keywords, false, &after("from")), None);
    assert_eq!(reason_of(Family::Pairs, true, &after("from")), None);
    assert_eq!(reason_of(Family::Keywords, true, &after("select")), None);
    assert_eq!(
        reason_of(
            Family::Pairs,
            false,
            "function call starting with '(' (not in the seed grammar yet)"
        ),
        None
    );
    let unsupported: pg_parser::Result<pg_parser::protobuf::ParseResult> =
        Err(pg_parser::Error::Unsupported {
            feature: "a subquery after IN or ANY starting with '(' (not in the seed grammar yet)"
                .to_owned(),
            offset: 0,
        });
    let mut reasons = Reasons::new();
    reasons.record(Family::Pairs, "SELECT a IN (SELECT 1)", true, &unsupported);
    assert_eq!(reasons.unexplained.len(), 1);
    let failed = std::panic::catch_unwind(|| reasons.check(Family::Pairs));
    assert!(failed.is_err(), "an unexplained case fails the check");
    // A case that is not Unsupported is not counted.
    let mut reasons = Reasons::new();
    let ok = pg_parser::parse("SELECT 1").map(|r| r.protobuf);
    reasons.record(Family::Pairs, "SELECT 1", true, &ok);
    assert!(reasons.unexplained.is_empty() && reasons.counts.iter().all(|&n| n == 0));
}
