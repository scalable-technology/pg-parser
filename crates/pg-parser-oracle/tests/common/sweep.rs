//! The sweep gate shared by `keyword_contexts.rs`, `operator_pairs.rs` and
//! `special_forms.rs` (M2e-0b; it was copied between the first two).
//!
//! A sweep parses each case with both parsers, sorts it into a bucket with
//! [`pg_parser_oracle::classify`] (the function `check --mode parse` uses)
//! and counts the buckets per baseline line ([`Counts`]). The gate:
//!
//! - `mismatch`, `fail-open`, `depth` and `oracle-error` must be 0 on every
//!   line. `depth` is a failure in a sweep (it is not in `check --mode
//!   parse`): no sweep case nests deep, so a RecursionLimit is a bug.
//! - `unsupported` per line is pinned in a baseline file, one line
//!   `<key> unsupported=<n>` per key plus one `<total key> unsupported=<n>`
//!   per group of keys ([`Group`]). Blank lines and `#` comments are
//!   skipped. A line that is missing, unknown or repeated fails, and so
//!   does a total that is not the sum of its group's lines.
//!
//! **"May only go down".** The file is a ratchet: a count above its line
//! fails; a count below its line passes and prints `NOTICE ... lower
//! <file>`, so the grammar slice that lowered it writes the new number in
//! its own commit. The cost: until a slice lowers the file, a later
//! regression back up to the old count is not caught.

use pg_parser_oracle::{classify, Outcome};

const KWLIST: &str = include_str!("../../../../third_party/libpg_query/kwlist.h");

/// The `PG_KEYWORD` lines of kwlist.h.
pub const KEYWORD_COUNT: usize = 491;

/// `(name, category)` of every `PG_KEYWORD(...)` line of kwlist.h, in
/// order.
pub fn kwlist_keywords() -> Vec<(String, String)> {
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

/// One case, parsed by both parsers and classified.
pub struct Case {
    /// Whether the oracle accepts it.
    pub oracle_ok: bool,
    pub outcome: Outcome,
    /// pg-parser's own result, for a test that reads its Unsupported text.
    pub pure: pg_parser::Result<pg_parser::protobuf::ParseResult>,
}

/// Parse `sql` with both parsers and classify it.
pub fn run_case(sql: &str) -> Case {
    let oracle = pg_query::parse(sql).map(|r| r.protobuf);
    let pure = pg_parser::parse(sql).map(|r| r.protobuf);
    let outcome = classify(sql, &oracle, &pure);
    Case {
        oracle_ok: oracle.is_ok(),
        outcome,
        pure,
    }
}

/// Run `f` on a thread with a 64 MiB stack. A sweep runs there: the debug
/// oracle's own recursion overflows the default main stack on a long chain.
pub fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, f)
            .expect("start the sweep thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    })
}

/// The bucket counts of one baseline line.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub equal: usize,
    pub both_reject: usize,
    pub unsupported: usize,
    /// Of `unsupported`, how many the oracle accepts.
    pub unsupported_oracle_ok: usize,
    pub mismatch: usize,
    pub fail_open: usize,
    pub depth: usize,
    pub oracle_error: usize,
}

impl Counts {
    pub fn add(&mut self, oracle_ok: bool, outcome: &Outcome) {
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

    pub fn failures(&self) -> usize {
        self.mismatch + self.fail_open + self.depth + self.oracle_error
    }

    pub fn total(&self) -> usize {
        self.equal + self.both_reject + self.unsupported + self.failures()
    }

    pub fn sum(&mut self, other: &Counts) {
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

pub fn sum_counts(counts: &[Counts]) -> Counts {
    let mut sum = Counts::default();
    for c in counts {
        sum.sum(c);
    }
    sum
}

/// The failure line for a failing outcome; `None` for equal and
/// unsupported.
pub fn failure_detail(o: &Outcome) -> Option<String> {
    match o {
        Outcome::Mismatch(d) => Some(format!("mismatch: {d}")),
        Outcome::FailOpen(d) => Some(format!("fail-open: {d}")),
        Outcome::Depth => Some("depth: RecursionLimit on a shallow case".to_owned()),
        Outcome::OracleError(d) => Some(format!("oracle-error: {d}")),
        Outcome::Equal | Outcome::Unsupported => None,
    }
}

/// One group of lines of a baseline file: its keys, in order, and the key
/// of its total.
#[derive(Clone, Debug)]
pub struct Group {
    pub keys: Vec<String>,
    pub total: String,
}

/// Parse a baseline file (`path` names it in the errors): the pinned count
/// of every key of every group, in the order of `groups` and their keys.
/// See the module doc for the format and what fails.
pub fn parse_baseline(path: &str, text: &str, groups: &[Group]) -> Result<Vec<Vec<usize>>, String> {
    let mut counts: Vec<Vec<Option<usize>>> =
        groups.iter().map(|g| vec![None; g.keys.len()]).collect();
    let mut totals: Vec<Option<usize>> = vec![None; groups.len()];
    for (no, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || {
            format!(
                "{path}:{}: expected `<id> unsupported=<n>`, got {raw:?}",
                no + 1
            )
        };
        let (key, value) = line.split_once(' ').ok_or_else(bad)?;
        let n: usize = value
            .trim()
            .strip_prefix("unsupported=")
            .and_then(|n| n.parse().ok())
            .ok_or_else(bad)?;
        let entry = find_entry(groups, &mut counts, &mut totals, key)
            .ok_or_else(|| format!("{path}:{}: unknown id {key:?}", no + 1))?;
        if entry.replace(n).is_some() {
            return Err(format!("{path}:{}: {key} appears twice", no + 1));
        }
    }
    let mut pinned = Vec::with_capacity(groups.len());
    for ((group, lines), total) in groups.iter().zip(counts).zip(totals) {
        let lines: Vec<usize> = lines
            .into_iter()
            .zip(&group.keys)
            .map(|(n, key)| n.ok_or_else(|| format!("{path}: no line for {key}")))
            .collect::<Result<_, _>>()?;
        let total_key = &group.total;
        let total = total.ok_or_else(|| format!("{path}: no `{total_key}` line"))?;
        let sum: usize = lines.iter().sum();
        if total != sum {
            return Err(format!(
                "{path}: {total_key}={total} but its lines sum to {sum}"
            ));
        }
        pinned.push(lines);
    }
    Ok(pinned)
}

/// The slot a baseline key fills: a group's total or one of its lines.
fn find_entry<'a>(
    groups: &[Group],
    counts: &'a mut [Vec<Option<usize>>],
    totals: &'a mut [Option<usize>],
    key: &str,
) -> Option<&'a mut Option<usize>> {
    for (g, group) in groups.iter().enumerate() {
        if group.total == key {
            return Some(&mut totals[g]);
        }
        if let Some(i) = group.keys.iter().position(|k| k == key) {
            return Some(&mut counts[g][i]);
        }
    }
    None
}

/// Apply the gate to one group of a baseline file (`path`): `keys`,
/// `counts` and `pinned` are its lines, in the same order, `total` its
/// total key, `case_failures` one line per failing case. `Err` lists every
/// failure; `Ok` lists the notices (a count that fell below its line).
pub fn gate(
    path: &str,
    total: &str,
    keys: &[String],
    counts: &[Counts],
    pinned: &[usize],
    case_failures: &[String],
) -> Result<Vec<String>, Vec<String>> {
    assert_eq!(keys.len(), counts.len(), "{total}: one count per key");
    assert_eq!(
        keys.len(),
        pinned.len(),
        "{total}: one baseline line per key"
    );
    let mut failures = Vec::new();
    let mut notices = Vec::new();
    for ((id, counts), &pinned) in keys.iter().zip(counts).zip(pinned) {
        if counts.failures() > 0 {
            failures.push(format!(
                "{id}: mismatch={} fail-open={} depth={} oracle-error={} (must be 0)",
                counts.mismatch, counts.fail_open, counts.depth, counts.oracle_error
            ));
        }
        if counts.unsupported > pinned {
            failures.push(format!(
                "{id}: unsupported={} rose above baseline={pinned} in {path}",
                counts.unsupported
            ));
        } else if counts.unsupported < pinned {
            notices.push(format!(
                "NOTICE {id}: unsupported={} is below baseline={pinned}: lower {path} to `{id} unsupported={}` (and `{total}`) in this slice",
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

/// Print a gate's notices, or panic with its failures under `what`.
pub fn expect_gate(what: &str, result: Result<Vec<String>, Vec<String>>) {
    match result {
        Ok(notices) => {
            for n in notices {
                println!("{n}");
            }
        }
        Err(failures) => panic!("{what} gate failed:\n{}", failures.join("\n")),
    }
}

/// The header of a counts table.
pub fn header(first: &str) {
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

/// One row of a counts table.
pub fn row(label: &str, c: &Counts) {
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
