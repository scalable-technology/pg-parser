//! Every PostgreSQL 17 keyword in every identifier context, against the
//! oracle (M2c-3).
//!
//! The test reads the 491 keywords of `third_party/libpg_query/kwlist.h` and
//! checks that `pg_parser::keywords::KEYWORDS` holds the same names, with the
//! same categories, in the same order. Then it writes each keyword into each
//! template below in four spellings: as kwlist.h spells it (lowercase), in
//! upper case (`KW`, M2c-12: the same keyword, whose value must still be the
//! lowercase kwlist.h name, so a value taken from the SQL text without
//! downcasing shows here), and both quoted (`"kw"`, `"KW"`) as controls:
//! a quoted name is an identifier, never a keyword, and `"KW"` keeps its
//! case. Both parsers parse each case, and [`pg_parser_oracle::classify`]
//! (the same function `check --mode parse` uses) sorts it into a bucket.
//! 491 keywords x 16 templates x 4 spellings = 31424 cases.
//!
//! | Template id          | SQL                    | Grammar context (gram.y)        |
//! | -------------------- | ---------------------- | ------------------------------- |
//! | `colid-expr`         | `SELECT kw`            | `columnref: ColId`              |
//! | `colid-qualifier`    | `SELECT kw.a`          | `columnref: ColId indirection`  |
//! | `collabel-as`        | `SELECT 1 AS kw`       | `target_el: a_expr AS ColLabel` |
//! | `collabel-attr`      | `SELECT a.kw`          | `attr_name: ColLabel`           |
//! | `barecollabel`       | `SELECT 1 kw`          | `target_el: a_expr BareColLabel`|
//! | `typefunc-cast`      | `SELECT 'x'::kw`       | `Typename` (`GenericType: type_function_name`) |
//! | `typefunc-literal`   | `SELECT kw 'x'`        | `AexprConst: func_name Sconst` / `ConstTypename Sconst` |
//! | `typefunc-castfn`    | `SELECT CAST(1 AS kw)` | `Typename`                      |
//! | `typefunc-call`      | `SELECT kw(1) 'x'`     | `AexprConst: func_name '(' func_arg_list opt_sort_clause ')' Sconst` |
//! | `typefunc-call-param`| `SELECT kw(1) $1`      | the same with `PARAM` (libpg_query patch 01) |
//! | `collate-name`       | `SELECT a COLLATE kw`  | `a_expr COLLATE any_name` (`any_name: ColId`) |
//! | `collate-name-completed` | `SELECT a COLLATE kw + 1` | the same, then an operator |
//! | `collate-qualifier`  | `SELECT a COLLATE kw.x`| `any_name: ColId attrs`         |
//! | `collate-qualifier-completed` | `SELECT a COLLATE kw.x + 1` | the same, then an operator |
//! | `collate-attr`       | `SELECT a COLLATE c.kw`| `attrs: '.' attr_name` (`ColLabel`) |
//! | `collate-attr-completed` | `SELECT a COLLATE c.kw + 1` | the same, then an operator |
//!
//! Each id with `.quoted` is the same template with `"kw"`, `.upper` with
//! `KW` and `.upper-quoted` with `"KW"`.
//!
//! The six `collate-` templates (M2d-10) check M2d-9's `any_name`: its
//! first name is a `ColId` (no type_func_name or reserved keyword), each
//! later one a `ColLabel` (any keyword). Each is written bare and
//! completed with ` + 1`, so a name read one token too far, or a keyword
//! taken as a name where gram.y has none, is a whole statement either
//! way: a fail-open or a mismatch, never an Unsupported prefix. They were
//! shown to catch a `COLLATE` whose first name takes any keyword (the
//! surviving mutant of M2d-9).
//!
//! The two `typefunc-call` templates are completed: the typed literal is
//! whole, so a keyword that pg-parser reads as a `func_name` but gram.y
//! does not shows as a fail-open, not as an Unsupported prefix. They were
//! added after the M2c review found `SELECT operator(1) 'x'` accepted: at
//! an expression start gram.y shifts `OPERATOR '('` into `qual_Op`
//! (`%left Op OPERATOR` is below `%left '(' ')'`), so it is never a
//! `func_name` there.
//!
//! # The gate
//!
//! - `mismatch`, `fail-open`, `depth` and `oracle-error` must all be 0.
//!   `depth` is a failure here (it is not in `check --mode parse`): no case
//!   is deeper than three nodes, so a RecursionLimit would be a bug.
//! - `unsupported` per template is pinned in
//!   `corpus/keyword-contexts-baseline.txt`, one line `<id> unsupported=<n>`
//!   per template plus `total unsupported=<n>`.
//!
//! **"May only go down".** `check --mode parse --baseline` holds
//! `corpus/parse-unsupported.txt` to the count *exactly*, both ways. This
//! file is a ratchet instead: a count above its line fails; a count below its
//! line passes and prints `NOTICE ... lower corpus/keyword-contexts-baseline.txt`,
//! so the grammar slice that lowered it (M2c-8..12) writes the new number in
//! its own commit. A line that is missing, unknown, repeated, or a `total`
//! that is not the sum of the lines also fails. The cost of a ratchet: until
//! a slice lowers the file, a later regression back up to the old count is
//! not caught. Run with `--nocapture` to see the notice and the table.
//!
//! # What the oracle trees showed (pg_query 6.1.1)
//!
//! Confirmed with `cargo run -p pg-parser-oracle -- dump-ast "<sql>"` for
//! `abort` (unreserved), `int` and `time` (col_name), `left`
//! (type_func_name) and `from`, `not`, `with` (reserved), and `nulls`,
//! `without`, `format` (the lookahead rewrites them):
//!
//! - `SELECT abort` / `SELECT abort.a`: a `ColumnRef` with fields `[abort]` /
//!   `[abort, a]`. `SELECT left` and `SELECT from` are syntax errors (not
//!   ColId).
//! - `SELECT 1 AS from`, `SELECT 1 abort`: `ResTarget.name` is the keyword.
//!   `SELECT 1 not` is accepted too (NOT is reserved but `BARE_LABEL`);
//!   `SELECT 1 from` and `SELECT 1 with` are rejected.
//! - `SELECT a.from`: a `ColumnRef` with fields `[a, from]`.
//! - `SELECT 'x'::abort`, `SELECT abort 'x'`, `SELECT CAST(1 AS abort)`: a
//!   `TypeCast` whose `TypeName.names` is `[abort]`.
//!
//! Templates that do not always reach the context their name says:
//!
//! - **The type templates and col_name keywords.** `int` and `time` are not
//!   `type_function_name`; gram.y's own type rules (`Numeric`,
//!   `ConstDatetime`, ...) catch them, so `SELECT 'x'::int` gives
//!   `TypeName.names = [pg_catalog, int4]`. Still a type context, so the
//!   test counts it as `special`, not as `other`;
//!   19 col_name keywords per type template are `special` this way.
//! - **`colid-expr` (`SELECT kw`), 17 cases.** Reserved words that are an
//!   expression of their own: `true`, `false`, `null` (an `AConst`),
//!   `default` (a `SetToDefault`), the SQL value functions `current_date`,
//!   `current_time`, `current_timestamp`, `localtime`, `localtimestamp`,
//!   `current_catalog`, `current_role`, `current_schema`, `current_user`,
//!   `session_user`, `system_user`, `user` (a `SqlvalueFunction`), and
//!   `all` (`SELECT ALL` with no target list).
//! - **`barecollabel` (`SELECT 1 kw`), 2 cases.** `isnull` and `notnull`
//!   are postfix operators: `1 ISNULL` is a `NullTest`, not an alias.
//! - **`typefunc-literal` (`SELECT kw 'x'`), 7 cases.** `not 'x'` is a
//!   `BoolExpr`; `all 'x'` and `distinct 'x'` are the ALL and DISTINCT
//!   clauses; `where`, `having`, `limit` and `offset` start a clause after
//!   an empty target list (`SELECT WHERE 'x'`). None is a type context.
//! - **`collate-name-completed` (`SELECT a COLLATE kw + 1`), 4 cases.**
//!   `COLLATE` is reserved but `BARE_LABEL`, so before a clause keyword
//!   it is the target's label: `SELECT a COLLATE where + 1` is
//!   `SELECT a AS collate WHERE +1`, and so with `having`, `limit` and
//!   `offset`. Before each of the 14 clause keywords of parser/mod.rs
//!   `SELECT_CLAUSES`, pg-parser stops at the `COLLATE` as Unsupported
//!   (a label, then a clause: M3), so each bare and completed
//!   `collate-name` and `collate-qualifier` template has 14 Unsupported
//!   cases a keyword spelling.
//!
//! The upper case spelling has the same off-context cases (the `.upper`
//! ids); the quoted ones have none.
//!
//! How this is handled: the oracle's verdict is the truth either way, so
//! every case is still classified. A second check reads each tree the oracle
//! accepts and sorts it as `named` (the keyword is in the named context),
//! `special` (the context's node is there, but with a rewritten name) or
//! `other` (a different construct). The `other` cases are pinned in
//! [`EXPECTED_OTHER`], so the list above cannot go stale: pg_query is pinned
//! at 6.1.1, and these cases come from its trees alone.
//!
//! Lookahead keywords: `NULLS`, `WITHOUT` and `FORMAT` reach every
//! unreserved context (`SELECT nulls`, `SELECT 'x'::without`,
//! `SELECT format 'x'`); `SELECT 1 without` is rejected (`WITHOUT` is
//! `AS_LABEL`). `NOT` and `WITH` are reserved and behave as above.
//! Statement-start keywords (`select`, `insert`, `with`, ...) are reserved
//! or unreserved like any other; the oracle decides.

use pg_parser::keywords::KEYWORDS;
use pg_parser::protobuf::KeywordKind;
use pg_parser_oracle::{classify, Outcome};
use pg_query::protobuf::node::Node as N;

const KWLIST: &str = include_str!("../../../third_party/libpg_query/kwlist.h");
const BASELINE: &str = include_str!("../../../corpus/keyword-contexts-baseline.txt");
const BASELINE_PATH: &str = "corpus/keyword-contexts-baseline.txt";
const KEYWORD_COUNT: usize = 491;

/// What the oracle's tree must show for a case to reach its template's
/// context.
#[derive(Clone, Copy, Debug)]
enum Context {
    /// A `ColumnRef` with fields `[kw]`.
    ColumnRef,
    /// A `ColumnRef` with fields `[kw, a]`.
    ColumnRefQualifier,
    /// A `ColumnRef` with fields `[a, kw]`.
    ColumnRefAttr,
    /// `ResTarget.name == kw` over the constant `1`.
    TargetName,
    /// A `TypeCast` of a constant (or a `$n`) whose `TypeName.names` is
    /// `[kw]`.
    TypeCast,
    /// A `CollateClause` over the column `a` whose `collname` is `[kw]`,
    /// alone or as the left operand of the completing `+`.
    CollateName,
    /// The same with `collname` `[kw, x]`.
    CollateQualifier,
    /// The same with `collname` `[c, kw]`.
    CollateAttr,
}

struct Template {
    id: &'static str,
    prefix: &'static str,
    suffix: &'static str,
    context: Context,
}

const TEMPLATES: &[Template] = &[
    Template {
        id: "colid-expr",
        prefix: "SELECT ",
        suffix: "",
        context: Context::ColumnRef,
    },
    Template {
        id: "colid-qualifier",
        prefix: "SELECT ",
        suffix: ".a",
        context: Context::ColumnRefQualifier,
    },
    Template {
        id: "collabel-as",
        prefix: "SELECT 1 AS ",
        suffix: "",
        context: Context::TargetName,
    },
    Template {
        id: "collabel-attr",
        prefix: "SELECT a.",
        suffix: "",
        context: Context::ColumnRefAttr,
    },
    Template {
        id: "barecollabel",
        prefix: "SELECT 1 ",
        suffix: "",
        context: Context::TargetName,
    },
    Template {
        id: "typefunc-cast",
        prefix: "SELECT 'x'::",
        suffix: "",
        context: Context::TypeCast,
    },
    Template {
        id: "typefunc-literal",
        prefix: "SELECT ",
        suffix: " 'x'",
        context: Context::TypeCast,
    },
    Template {
        id: "typefunc-castfn",
        prefix: "SELECT CAST(1 AS ",
        suffix: ")",
        context: Context::TypeCast,
    },
    Template {
        id: "typefunc-call",
        prefix: "SELECT ",
        suffix: "(1) 'x'",
        context: Context::TypeCast,
    },
    Template {
        id: "typefunc-call-param",
        prefix: "SELECT ",
        suffix: "(1) $1",
        context: Context::TypeCast,
    },
    Template {
        id: "collate-name",
        prefix: "SELECT a COLLATE ",
        suffix: "",
        context: Context::CollateName,
    },
    Template {
        id: "collate-name-completed",
        prefix: "SELECT a COLLATE ",
        suffix: " + 1",
        context: Context::CollateName,
    },
    Template {
        id: "collate-qualifier",
        prefix: "SELECT a COLLATE ",
        suffix: ".x",
        context: Context::CollateQualifier,
    },
    Template {
        id: "collate-qualifier-completed",
        prefix: "SELECT a COLLATE ",
        suffix: ".x + 1",
        context: Context::CollateQualifier,
    },
    Template {
        id: "collate-attr",
        prefix: "SELECT a COLLATE c.",
        suffix: "",
        context: Context::CollateAttr,
    },
    Template {
        id: "collate-attr-completed",
        prefix: "SELECT a COLLATE c.",
        suffix: " + 1",
        context: Context::CollateAttr,
    },
];

/// The cases the oracle accepts whose tree is not the template's context
/// (`<template-id> <keyword>`), in keyword order, for the lowercase
/// spelling; [`expected_other`] adds the same for upper case. See the
/// module doc.
const EXPECTED_OTHER: &[&str] = &[
    "colid-expr all",
    "typefunc-literal all",
    "colid-expr current_catalog",
    "colid-expr current_date",
    "colid-expr current_role",
    "colid-expr current_schema",
    "colid-expr current_time",
    "colid-expr current_timestamp",
    "colid-expr current_user",
    "colid-expr default",
    "typefunc-literal distinct",
    "colid-expr false",
    "typefunc-literal having",
    "collate-name-completed having",
    "barecollabel isnull",
    "typefunc-literal limit",
    "collate-name-completed limit",
    "colid-expr localtime",
    "colid-expr localtimestamp",
    "typefunc-literal not",
    "barecollabel notnull",
    "colid-expr null",
    "typefunc-literal offset",
    "collate-name-completed offset",
    "colid-expr session_user",
    "colid-expr system_user",
    "colid-expr true",
    "colid-expr user",
    "typefunc-literal where",
    "collate-name-completed where",
];

/// Keyword categories in kwlist.h order of strength.
const CATEGORIES: [KeywordKind; 4] = [
    KeywordKind::UnreservedKeyword,
    KeywordKind::ColNameKeyword,
    KeywordKind::TypeFuncNameKeyword,
    KeywordKind::ReservedKeyword,
];

fn category_label(kind: KeywordKind) -> &'static str {
    match kind {
        KeywordKind::UnreservedKeyword => "Unreserved",
        KeywordKind::ColNameKeyword => "ColName",
        KeywordKind::TypeFuncNameKeyword => "TypeFuncName",
        KeywordKind::ReservedKeyword => "Reserved",
        KeywordKind::NoKeyword => "NoKeyword",
    }
}

/// How a case writes its keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    /// `kw`, as kwlist.h spells it.
    Lower,
    /// `"kw"`: an identifier.
    Quoted,
    /// `KW`: the same keyword.
    Upper,
    /// `"KW"`: an identifier that keeps its case.
    UpperQuoted,
}

const SPELLINGS: [Spelling; 4] = [
    Spelling::Lower,
    Spelling::Quoted,
    Spelling::Upper,
    Spelling::UpperQuoted,
];

impl Spelling {
    fn suffix(self) -> &'static str {
        match self {
            Spelling::Lower => "",
            Spelling::Quoted => ".quoted",
            Spelling::Upper => ".upper",
            Spelling::UpperQuoted => ".upper-quoted",
        }
    }

    /// The keyword as the SQL writes it.
    fn write(self, kw: &str) -> String {
        match self {
            Spelling::Lower => kw.to_owned(),
            Spelling::Quoted => format!("\"{kw}\""),
            Spelling::Upper => kw.to_ascii_uppercase(),
            Spelling::UpperQuoted => format!("\"{}\"", kw.to_ascii_uppercase()),
        }
    }

    /// The name the oracle's tree holds: a keyword's is its lowercase
    /// kwlist.h name whatever its case; a quoted name keeps its case.
    fn value(self, kw: &str) -> String {
        match self {
            Spelling::UpperQuoted => kw.to_ascii_uppercase(),
            _ => kw.to_owned(),
        }
    }

    /// Whether the SQL holds the keyword itself (not an identifier).
    fn is_keyword(self) -> bool {
        matches!(self, Spelling::Lower | Spelling::Upper)
    }
}

/// `(template index, spelling)` for every template id, in table order.
fn cells() -> Vec<(usize, Spelling)> {
    (0..TEMPLATES.len())
        .flat_map(|t| SPELLINGS.map(|sp| (t, sp)))
        .collect()
}

fn cell_id(t: usize, spelling: Spelling) -> String {
    format!("{}{}", TEMPLATES[t].id, spelling.suffix())
}

fn case_sql(t: usize, spelling: Spelling, kw: &str) -> String {
    let tpl = &TEMPLATES[t];
    format!("{}{}{}", tpl.prefix, spelling.write(kw), tpl.suffix)
}

/// [`EXPECTED_OTHER`] for both keyword spellings, in the order
/// [`run_sweep`] finds them (keyword, then cell).
fn expected_other() -> Vec<String> {
    let mut expected = Vec::new();
    for entry in KEYWORDS {
        for (t, sp) in cells() {
            let lower = format!("{} {}", TEMPLATES[t].id, entry.name);
            if sp.is_keyword() && EXPECTED_OTHER.contains(&lower.as_str()) {
                expected.push(format!("{} {}", cell_id(t, sp), entry.name));
            }
        }
    }
    expected
}

/// `(name, kind)` of every `PG_KEYWORD(...)` line of kwlist.h, in order.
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
}

/// Every count, per template id and per keyword category x template id.
struct Tally {
    by_cell: Vec<Counts>,
    by_category: Vec<[Counts; 4]>,
    /// One line per failing case, for the failure message.
    failures: Vec<String>,
}

impl Tally {
    fn new() -> Self {
        let n = cells().len();
        Tally {
            by_cell: vec![Counts::default(); n],
            by_category: vec![[Counts::default(); 4]; n],
            failures: Vec::new(),
        }
    }

    fn record(&mut self, cell: usize, kind: KeywordKind, sql: &str, oracle_ok: bool, o: &Outcome) {
        self.by_cell[cell].add(oracle_ok, o);
        let cat = CATEGORIES
            .iter()
            .position(|&c| c == kind)
            .unwrap_or_else(|| panic!("{sql:?}: keyword kind {kind:?}"));
        self.by_category[cell][cat].add(oracle_ok, o);
        let detail = match o {
            Outcome::Mismatch(d) => Some(format!("mismatch: {d}")),
            Outcome::FailOpen(d) => Some(format!("fail-open: {d}")),
            Outcome::Depth => Some("depth: RecursionLimit on a shallow case".to_owned()),
            Outcome::OracleError(d) => Some(format!("oracle-error: {d}")),
            Outcome::Equal | Outcome::Unsupported => None,
        };
        if let Some(d) = detail {
            self.failures
                .push(format!("{} {sql:?}: {d}", cell_id_of(cell)));
        }
    }
}

fn cell_id_of(cell: usize) -> String {
    let (t, sp) = cells()[cell];
    cell_id(t, sp)
}

/// The baseline file: `<id> unsupported=<n>` per template id, then
/// `total unsupported=<n>`. Blank lines and `#` comments are skipped. Every
/// id must appear once, no other id may appear, and `total` must be the sum.
fn parse_baseline(text: &str) -> Result<Vec<usize>, String> {
    let ids: Vec<String> = cells().iter().map(|&(t, sp)| cell_id(t, sp)).collect();
    let mut counts: Vec<Option<usize>> = vec![None; ids.len()];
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
            let i = ids
                .iter()
                .position(|known| known == id)
                .ok_or_else(|| format!("{BASELINE_PATH}:{}: unknown template id {id:?}", no + 1))?;
            &mut counts[i]
        };
        if slot.replace(n).is_some() {
            return Err(format!("{BASELINE_PATH}:{}: {id} appears twice", no + 1));
        }
    }
    let counts: Vec<usize> = counts
        .into_iter()
        .zip(&ids)
        .map(|(n, id)| n.ok_or_else(|| format!("{BASELINE_PATH}: no line for {id}")))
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
    for (cell, (counts, &pinned)) in tally.by_cell.iter().zip(baseline).enumerate() {
        let id = cell_id_of(cell);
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

/// Where the oracle's tree puts the keyword, for a case it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// The keyword sits in the template's context.
    Named,
    /// The context's node is there, but gram.y rewrote the name (for
    /// example `int` becomes `pg_catalog.int4`).
    Special,
    /// A different construct (for example `SELECT not 'x'` is `NOT 'x'`).
    Other,
}

fn sval(node: &pg_query::protobuf::Node) -> Option<&str> {
    match node.node.as_ref()? {
        N::String(s) => Some(&s.sval),
        _ => None,
    }
}

fn svals(nodes: &[pg_query::protobuf::Node]) -> Option<Vec<&str>> {
    nodes.iter().map(sval).collect()
}

fn is_const(node: Option<&pg_query::protobuf::Node>) -> bool {
    matches!(node.and_then(|n| n.node.as_ref()), Some(N::AConst(_)))
}

/// A constant or a `$n`: the argument of a typed literal.
fn is_literal_arg(node: Option<&pg_query::protobuf::Node>) -> bool {
    is_const(node) || matches!(node.and_then(|n| n.node.as_ref()), Some(N::ParamRef(_)))
}

fn reach(context: Context, name: &str, tree: &pg_query::protobuf::ParseResult) -> Reach {
    let target = (|| {
        let [raw] = tree.stmts.as_slice() else {
            return None;
        };
        let N::SelectStmt(select) = raw.stmt.as_ref()?.node.as_ref()? else {
            return None;
        };
        let [target] = select.target_list.as_slice() else {
            return None;
        };
        match target.node.as_ref()? {
            N::ResTarget(rt) => Some(rt.clone()),
            _ => None,
        }
    })();
    let Some(rt) = target else {
        return Reach::Other;
    };
    let val = rt.val.as_deref();
    let val_node = val.and_then(|v| v.node.as_ref());
    let named = |ok: bool| if ok { Reach::Named } else { Reach::Other };
    match context {
        Context::ColumnRef | Context::ColumnRefQualifier | Context::ColumnRefAttr => {
            let Some(N::ColumnRef(cr)) = val_node else {
                return Reach::Other;
            };
            let want: Vec<&str> = match context {
                Context::ColumnRef => vec![name],
                Context::ColumnRefQualifier => vec![name, "a"],
                _ => vec!["a", name],
            };
            named(rt.name.is_empty() && svals(&cr.fields) == Some(want))
        }
        Context::TargetName => named(rt.name == name && is_const(val)),
        Context::TypeCast => {
            let Some(N::TypeCast(tc)) = val_node else {
                return Reach::Other;
            };
            let Some(type_name) = tc.type_name.as_ref() else {
                return Reach::Other;
            };
            if !is_literal_arg(tc.arg.as_deref()) {
                return Reach::Other;
            }
            if svals(&type_name.names) == Some(vec![name]) {
                Reach::Named
            } else {
                Reach::Special
            }
        }
        Context::CollateName | Context::CollateQualifier | Context::CollateAttr => {
            // The completed templates put the clause under the `+`.
            let clause = match val_node {
                Some(N::AExpr(e)) => e.lexpr.as_deref().and_then(|l| l.node.as_ref()),
                other => other,
            };
            let Some(N::CollateClause(cc)) = clause else {
                return Reach::Other;
            };
            let over_a = matches!(
                cc.arg.as_deref().and_then(|a| a.node.as_ref()),
                Some(N::ColumnRef(cr)) if svals(&cr.fields) == Some(vec!["a"])
            );
            let want: Vec<&str> = match context {
                Context::CollateName => vec![name],
                Context::CollateQualifier => vec![name, "x"],
                _ => vec!["c", name],
            };
            named(rt.name.is_empty() && over_a && svals(&cc.collname) == Some(want))
        }
    }
}

fn run_sweep() -> (Tally, Vec<[usize; 3]>, Vec<String>) {
    let mut tally = Tally::new();
    let mut reaches = vec![[0usize; 3]; cells().len()];
    let mut other = Vec::new();
    for entry in KEYWORDS {
        for (cell, &(t, sp)) in cells().iter().enumerate() {
            let sql = case_sql(t, sp, entry.name);
            let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
            let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
            let outcome = classify(&sql, &oracle, &pure);
            tally.record(cell, entry.kind, &sql, oracle.is_ok(), &outcome);
            if let Ok(tree) = &oracle {
                let r = reach(TEMPLATES[t].context, &sp.value(entry.name), tree);
                reaches[cell][r as usize] += 1;
                if r == Reach::Other {
                    other.push(format!("{} {}", cell_id(t, sp), entry.name));
                }
            }
        }
    }
    (tally, reaches, other)
}

fn print_tables(tally: &Tally, reaches: &[[usize; 3]]) {
    println!(
        "{:<30} {:>6} {:>11} {:>11} {:>9} {:>8} {:>9} | {:>5} {:>7} {:>5}",
        "template",
        "equal",
        "both-reject",
        "unsupported",
        "(oracle-ok)",
        "mismatch",
        "fail-open",
        "named",
        "special",
        "other"
    );
    let mut sum = Counts::default();
    for (cell, c) in tally.by_cell.iter().enumerate() {
        let [named, special, other] = reaches[cell];
        println!(
            "{:<30} {:>6} {:>11} {:>11} {:>9} {:>8} {:>9} | {:>5} {:>7} {:>5}",
            cell_id_of(cell),
            c.equal,
            c.both_reject,
            c.unsupported,
            c.unsupported_oracle_ok,
            c.mismatch,
            c.fail_open,
            named,
            special,
            other
        );
        sum.equal += c.equal;
        sum.both_reject += c.both_reject;
        sum.unsupported += c.unsupported;
        sum.unsupported_oracle_ok += c.unsupported_oracle_ok;
        sum.mismatch += c.mismatch;
        sum.fail_open += c.fail_open;
    }
    println!(
        "{:<30} {:>6} {:>11} {:>11} {:>9} {:>8} {:>9}",
        "total",
        sum.equal,
        sum.both_reject,
        sum.unsupported,
        sum.unsupported_oracle_ok,
        sum.mismatch,
        sum.fail_open
    );
    println!();
    println!("per category x template: equal/both-reject/unsupported/mismatch/fail-open");
    print!("{:<30}", "template");
    for kind in CATEGORIES {
        print!(" {:>18}", category_label(kind));
    }
    println!();
    for (cell, row) in tally.by_category.iter().enumerate() {
        print!("{:<30}", cell_id_of(cell));
        for c in row {
            print!(
                " {:>18}",
                format!(
                    "{}/{}/{}/{}/{}",
                    c.equal, c.both_reject, c.unsupported, c.mismatch, c.fail_open
                )
            );
        }
        println!();
    }
}

/// kwlist.h and pg_parser's table agree: 491 names, same kinds, same order.
#[test]
fn keyword_table_matches_kwlist() {
    let kwlist = kwlist_keywords();
    assert_eq!(kwlist.len(), KEYWORD_COUNT, "kwlist.h PG_KEYWORD lines");
    assert_eq!(KEYWORDS.len(), KEYWORD_COUNT, "pg_parser KEYWORDS entries");
    let ours: Vec<(String, String)> = KEYWORDS
        .iter()
        .map(|k| (k.name.to_owned(), k.kind.as_str_name().to_owned()))
        .collect();
    assert_eq!(ours, kwlist, "pg_parser KEYWORDS vs kwlist.h, in order");
}

/// The sweep: every keyword in every template, gated by the baseline.
#[test]
fn every_keyword_in_every_context() {
    let baseline = parse_baseline(BASELINE).unwrap_or_else(|e| panic!("{e}"));
    let (tally, reaches, other) = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, run_sweep)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    print_tables(&tally, &reaches);

    let cases: usize = tally.by_cell.iter().map(Counts::total).sum();
    assert_eq!(cases, KEYWORD_COUNT * cells().len(), "cases generated");
    for (cell, c) in tally.by_cell.iter().enumerate() {
        assert_eq!(
            c.total(),
            KEYWORD_COUNT,
            "{}: one case per keyword",
            cell_id_of(cell)
        );
    }

    println!();
    println!(
        "oracle accepts, but not in the template's context ({}):",
        other.len()
    );
    for case in &other {
        println!("  {case}");
    }
    assert_eq!(
        other,
        expected_other(),
        "the oracle's off-context cases changed; update EXPECTED_OTHER and the module doc"
    );

    match gate(&tally, &baseline) {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("keyword-context gate failed:\n{}", failures.join("\n")),
    }
}

/// The baseline file itself is well formed and covers every template id.
#[test]
fn baseline_parser_is_strict() {
    let ids: Vec<String> = cells().iter().map(|&(t, sp)| cell_id(t, sp)).collect();
    let good: String = ids
        .iter()
        .map(|id| format!("{id} unsupported=1\n"))
        .chain([format!("total unsupported={}\n", ids.len())])
        .collect();
    assert_eq!(parse_baseline(&good), Ok(vec![1; ids.len()]));
    let missing = good.replacen(&format!("{} unsupported=1\n", ids[0]), "", 1);
    assert!(parse_baseline(&missing).is_err(), "a missing id fails");
    let twice = format!("{}{} unsupported=1\n", good, ids[0]);
    assert!(parse_baseline(&twice).is_err(), "a repeated id fails");
    let unknown = format!("{good}nope unsupported=0\n");
    assert!(parse_baseline(&unknown).is_err(), "an unknown id fails");
    let bad_total = good.replace(
        &format!("total unsupported={}", ids.len()),
        "total unsupported=0",
    );
    assert!(parse_baseline(&bad_total).is_err(), "a wrong total fails");
    let garbage = good.replacen("unsupported=1", "unsupported=x", 1);
    assert!(parse_baseline(&garbage).is_err(), "a bad number fails");
}

/// A tally with `unsupported` at 1 in the first template, and a baseline.
fn one_unsupported() -> Tally {
    let mut tally = Tally::new();
    tally.record(
        0,
        KeywordKind::UnreservedKeyword,
        "SELECT abort",
        true,
        &Outcome::Unsupported,
    );
    tally
}

/// The ratchet: a rise fails, a fall passes with a notice, equal is silent.
#[test]
fn gate_is_a_ratchet() {
    let n = cells().len();
    let tally = one_unsupported();
    let mut lower = vec![0; n];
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
        notices[0].contains("lower corpus/keyword-contexts-baseline.txt"),
        "{notices:?}"
    );
}

/// The failure counters reach the gate: a real tree difference from
/// `classify` (two parsers, different SQL), a fail-open, a depth hit and an
/// oracle error each fail it, even under a generous baseline.
#[test]
fn gate_fails_on_every_failure_bucket() {
    let n = cells().len();
    let generous = vec![KEYWORD_COUNT; n];
    let oracle = pg_query::parse("SELECT 1 AS a").map(|r| r.protobuf);
    let pure = pg_parser::parse("SELECT 1 AS b").map(|r| r.protobuf);
    let differs = classify("SELECT 1 AS a", &oracle, &pure);
    assert!(matches!(differs, Outcome::Mismatch(_)), "{differs:?}");
    for outcome in [
        differs,
        Outcome::FailOpen("injected".to_owned()),
        Outcome::Depth,
        Outcome::OracleError("injected".to_owned()),
    ] {
        let mut tally = Tally::new();
        tally.record(
            3,
            KeywordKind::ReservedKeyword,
            "SELECT a.from",
            true,
            &outcome,
        );
        let err = gate(&tally, &generous).expect_err("a failure bucket must fail the gate");
        let id = cell_id_of(3);
        assert!(err.iter().any(|e| e.contains(&id)), "{outcome:?}: {err:?}");
    }
    let mut tally = Tally::new();
    tally.record(
        3,
        KeywordKind::ReservedKeyword,
        "SELECT a.from",
        true,
        &Outcome::Equal,
    );
    assert!(gate(&tally, &generous).is_ok(), "equal passes");
}
