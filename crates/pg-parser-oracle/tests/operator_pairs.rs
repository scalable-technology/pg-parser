//! Every ordered pair of M2d operator forms, against the oracle (M2d-0).
//!
//! [`FORMS`] is the one table of the operator forms of gram.y's `a_expr`
//! (precedence table: `third_party/postgresql/gram.y`, the `%left` /
//! `%nonassoc` / `%right` lines after "Precedence: lowest to highest").
//! Each row has a stable id, a [`Shape`] and its SQL text. Later M2d slices
//! extend this table; they never add a second one.
//!
//! The test writes every ordered pair `(op1, op2)` of forms, op1 first in
//! the text, as one complete statement in two variants, and parses each case
//! with both parsers. It also writes each form alone, in two variants.
//! [`pg_parser_oracle::classify`] (the same function `check --mode parse`
//! uses) sorts each case into a bucket. 62 forms x (62 op2 forms + the form
//! alone) x 2 variants = 7812 cases: 7688 pairs and 124 single forms.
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
//! Cases the oracle rejects stay in, unchanged: both rejecting is `equal`,
//! and they are the cases that catch a fail-open once the grammar exists.
//! Every case is a complete statement: a sweep of prefixes cannot see a
//! false accept.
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
//! # What the oracle showed (pg_query 6.1.1)
//!
//! Confirmed with `cargo run -p pg-parser-oracle -- dump-ast "<sql>"`:
//! `SELECT a < b < c`, `SELECT a BETWEEN b AND c BETWEEN d AND e`,
//! `SELECT a LIKE b ESCAPE c ESCAPE d` and `SELECT a IS NULL NOT b` are
//! syntax errors; `SELECT a IS NULL IS NULL`, `SELECT - a IS NULL` and
//! `SELECT a = ANY (b) = c` are accepted. The per-shape-pair table this test
//! prints (`--nocapture`) has the oracle's accept and reject counts for
//! every pair class, and per shape for the single forms. Of the 7688 pairs
//! the oracle accepts 7276 and rejects 412; it accepts all 124 single forms.
//!
//! At M2d-0 (main 4f818de, no operators in pg-parser) the sweep gave
//! equal=4 both-reject=6 unsupported=7802 mismatch=0 fail-open=0 depth=0
//! oracle-error=0. The 10 that are not unsupported all have op1 `cast`:
//! `a ::int`, `(a ::int)`, `a ::int ::int` and `(a ::int) ::int` are equal;
//! `a ::int NOT b` and the five `a ::int (op2 b)` with a prefix op2 are
//! rejected by both.

use pg_parser_oracle::{classify, Outcome};

const BASELINE: &str = include_str!("../../../corpus/operator-pairs-baseline.txt");
const BASELINE_PATH: &str = "corpus/operator-pairs-baseline.txt";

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
    form("collate", Postfix, "COLLATE \"C\""),
    form("at-local", Postfix, "AT LOCAL"),
    form("cast", Postfix, "::int"),
    // Prefix.
    form("neg", Prefix, "-"),
    form("pos", Prefix, "+"),
    form("not", Prefix, "NOT"),
    form("prefix-tilde", Prefix, "~"),
    form("operator-minus", Prefix, "OPERATOR(pg_catalog.-)"),
    // List and array: operands inside their own parentheses.
    form("in", List, "IN ({}, {})"),
    form("not-in", List, "NOT IN ({})"),
    form("eq-any", List, "= ANY ({})"),
    form("lt-all", List, "< ALL ({})"),
    form("like-any", List, "LIKE ANY ({})"),
    form("eq-some", List, "= SOME ({})"),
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
    let mut names = Names(0);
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
    match variant {
        Variant::Plain => format!("SELECT {x}"),
        Variant::Paren => format!("SELECT ({x})"),
    }
}

/// Cases per baseline line: every op2 and the form alone, in each variant.
const PER_OP1: usize = (FORMS.len() + 1) * VARIANTS.len();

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
        let detail = match o {
            Outcome::Mismatch(d) => Some(format!("mismatch: {d}")),
            Outcome::FailOpen(d) => Some(format!("fail-open: {d}")),
            Outcome::Depth => Some("depth: RecursionLimit on a shallow case".to_owned()),
            Outcome::OracleError(d) => Some(format!("oracle-error: {d}")),
            Outcome::Equal | Outcome::Unsupported => None,
        };
        if let Some(d) = detail {
            let op2 = op2.map_or("single", |i| FORMS[i].id);
            self.failures
                .push(format!("{} {op2} {sql:?}: {d}", FORMS[op1].id));
        }
    }

    fn total(&self) -> Counts {
        let mut sum = Counts::default();
        for c in &self.by_op1 {
            sum.sum(c);
        }
        sum
    }
}

/// The baseline file: `<op1-id> unsupported=<n>` per form, then
/// `total unsupported=<n>`. Blank lines and `#` comments are skipped. Every
/// id must appear once, no other id may appear, and `total` must be the sum.
fn parse_baseline(text: &str) -> Result<Vec<usize>, String> {
    let mut counts: Vec<Option<usize>> = vec![None; FORMS.len()];
    let mut total = None;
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
        let (id, value) = line.split_once(' ').ok_or_else(bad)?;
        let n: usize = value
            .trim()
            .strip_prefix("unsupported=")
            .and_then(|n| n.parse().ok())
            .ok_or_else(bad)?;
        let slot = if id == "total" {
            &mut total
        } else {
            let i = FORMS
                .iter()
                .position(|f| f.id == id)
                .ok_or_else(|| format!("{BASELINE_PATH}:{}: unknown form id {id:?}", no + 1))?;
            &mut counts[i]
        };
        if slot.replace(n).is_some() {
            return Err(format!("{BASELINE_PATH}:{}: {id} appears twice", no + 1));
        }
    }
    let counts: Vec<usize> = counts
        .into_iter()
        .zip(FORMS)
        .map(|(n, f)| n.ok_or_else(|| format!("{BASELINE_PATH}: no line for {}", f.id)))
        .collect::<Result<_, _>>()?;
    let total = total.ok_or_else(|| format!("{BASELINE_PATH}: no `total` line"))?;
    let sum: usize = counts.iter().sum();
    if total != sum {
        return Err(format!(
            "{BASELINE_PATH}: total={total} but the lines sum to {sum}"
        ));
    }
    Ok(counts)
}

/// Apply the gate: `Err` lists every failure; `Ok` lists the notices (a
/// count that fell below its baseline line).
fn gate(tally: &Tally, baseline: &[usize]) -> Result<Vec<String>, Vec<String>> {
    let mut failures = Vec::new();
    let mut notices = Vec::new();
    for ((form, counts), &pinned) in FORMS.iter().zip(&tally.by_op1).zip(baseline) {
        let id = form.id;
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
                "NOTICE {id}: unsupported={} is below baseline={pinned}: lower {BASELINE_PATH} to `{id} unsupported={}` (and its total) in this slice",
                counts.unsupported, counts.unsupported
            ));
        }
    }
    failures.extend(tally.failures.iter().take(50).cloned());
    if failures.is_empty() {
        Ok(notices)
    } else {
        Err(failures)
    }
}

fn run_sweep() -> Tally {
    let mut tally = Tally::new();
    let mut run = |op1: usize, op2: Option<usize>, sql: String| {
        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
        let outcome = classify(&sql, &oracle, &pure);
        tally.record(op1, op2, &sql, oracle.is_ok(), &outcome);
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
    tally
}

fn print_tables(tally: &Tally) {
    let header = |first: &str| {
        println!(
            "{first:<32} {:>6} {:>11} {:>11} {:>11} {:>8} {:>9} {:>5} {:>12}",
            "equal",
            "both-reject",
            "unsupported",
            "(oracle-ok)",
            "mismatch",
            "fail-open",
            "depth",
            "oracle-error"
        );
    };
    let row = |label: &str, c: &Counts| {
        println!(
            "{label:<32} {:>6} {:>11} {:>11} {:>11} {:>8} {:>9} {:>5} {:>12}",
            c.equal,
            c.both_reject,
            c.unsupported,
            c.unsupported_oracle_ok,
            c.mismatch,
            c.fail_open,
            c.depth,
            c.oracle_error
        );
    };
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
            f.id != "total" && !f.id.contains(' '),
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
    let tally = std::thread::scope(|s| {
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

    match gate(&tally, &baseline) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("operator-pair gate failed:\n{}", failures.join("\n")),
    }
}

/// The baseline file itself is well formed and covers every form id.
#[test]
fn baseline_parser_is_strict() {
    let good: String = FORMS
        .iter()
        .map(|f| format!("{} unsupported=1\n", f.id))
        .chain([format!("total unsupported={}\n", FORMS.len())])
        .collect();
    assert_eq!(parse_baseline(&good), Ok(vec![1; FORMS.len()]));
    let first = FORMS[0].id;
    let missing = good.replacen(&format!("{first} unsupported=1\n"), "", 1);
    assert!(parse_baseline(&missing).is_err(), "a missing id fails");
    let twice = format!("{good}{first} unsupported=1\n");
    assert!(parse_baseline(&twice).is_err(), "a repeated id fails");
    let unknown = format!("{good}nope unsupported=0\n");
    assert!(parse_baseline(&unknown).is_err(), "an unknown id fails");
    let bad_total = good.replace(
        &format!("total unsupported={}", FORMS.len()),
        "total unsupported=0",
    );
    assert!(parse_baseline(&bad_total).is_err(), "a wrong total fails");
    let garbage = good.replacen("unsupported=1", "unsupported=x", 1);
    assert!(parse_baseline(&garbage).is_err(), "a bad number fails");
}

/// The ratchet: a rise fails, a fall passes with a notice, equal is silent.
#[test]
fn gate_is_a_ratchet() {
    let mut tally = Tally::new();
    tally.record(0, Some(0), "SELECT a + b + c", true, &Outcome::Unsupported);
    let mut lower = vec![0; FORMS.len()];
    assert!(
        gate(&tally, &lower).is_err(),
        "a rise above the baseline fails"
    );
    lower[0] = 1;
    assert_eq!(gate(&tally, &lower), Ok(vec![]), "equal passes silently");
    lower[0] = 2;
    let notices = gate(&tally, &lower).expect("a fall passes");
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0].contains("lower corpus/operator-pairs-baseline.txt"),
        "{notices:?}"
    );
}

/// The failure counters reach the gate: a real tree difference from
/// `classify` (two parsers, different SQL), a fail-open from `classify` (an
/// oracle reject against a pg-parser accept), a depth hit and an oracle
/// error each fail it, even under a generous baseline.
#[test]
fn gate_fails_on_every_failure_bucket() {
    let generous = vec![PER_OP1; FORMS.len()];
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
    for outcome in [
        differs,
        open,
        Outcome::Depth,
        Outcome::OracleError("injected".to_owned()),
    ] {
        let mut tally = Tally::new();
        tally.record(lt, Some(lt), "SELECT a < b < c", false, &outcome);
        let err = gate(&tally, &generous).expect_err("a failure bucket must fail the gate");
        assert!(err.iter().any(|e| e.contains("lt")), "{outcome:?}: {err:?}");
    }
    let mut tally = Tally::new();
    tally.record(lt, Some(lt), "SELECT a < b < c", false, &Outcome::Equal);
    assert!(gate(&tally, &generous).is_ok(), "both-reject passes");
}
