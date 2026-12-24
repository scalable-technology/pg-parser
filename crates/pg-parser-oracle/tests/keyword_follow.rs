//! Every keyword, in every context where pg-parser decides what a keyword
//! may be, before every follow token, against the oracle (M2c-12).
//!
//! The keyword sweep (`keyword_contexts.rs`) puts each keyword in one
//! position with one fixed follow token. The Syntax rules of M2c-12
//! (parser/expr.rs `expression_start_error`, parser/mod.rs
//! `target_start_error` and `after_target`) decide by the keyword *and* the
//! token after it, so this test checks them over the follow tokens too:
//! each case is `<prefix><kw><follow><suffix>` for the 491 kwlist.h
//! keywords, each context below and each follow token, and
//! [`pg_parser_oracle::classify`] sorts it. Most contexts are a prefix
//! alone (the suffix is empty); [`COMPLETED`] closes the construct the
//! prefix opens, so a keyword read as the wrong construct shows as a
//! fail-open rather than hiding behind the error at the end of input. `mismatch`, `fail-open`, `depth` and `oracle-error` must be 0:
//! a rule widened to a follow token the oracle accepts is a `mismatch`, a
//! rule that accepts what the oracle rejects is a `fail-open`.
//!
//! Unsupported cases are counted and printed, not pinned: this test proves
//! the rules, the keyword sweep and `corpus/parse-unsupported.txt` hold the
//! ratchets.

use pg_parser::keywords::KEYWORDS;
use pg_parser_oracle::{classify, Outcome};

/// One context: the SQL before the keyword, and after its follow token.
type Context = (&'static str, &'static str);

/// Where an expression starts: every context in which `parse_atom` reads
/// the first token of an expression (parser/expr.rs).
const EXPRESSION_STARTS: &[Context] = &[
    ("SELECT ", ""),
    ("SELECT 1, ", ""),
    ("SELECT (", ""),
    ("SELECT f(", ""),
    ("SELECT f(1, ", ""),
    ("SELECT f(a => ", ""),
    ("SELECT a[", ""),
    ("SELECT a[1:", ""),
    ("SELECT a[:", ""),
    ("SELECT CAST(", ""),
    ("SELECT 1::t(", ""),
    ("SELECT 1::t(1, ", ""),
    ("SELECT numeric(", ""),
];

/// Expression starts inside a construct that the suffix completes: a
/// whole `CAST(... AS int)` (M2c review: `CAST(operator(1) 'x' AS int)`
/// was accepted), a whole type modifier list and a whole subscript.
const COMPLETED: &[Context] = &[
    ("SELECT CAST(", " AS int)"),
    ("SELECT CAST(1::t(", ") AS int)"),
    ("SELECT 1::t(", ")"),
    ("SELECT a[", "]"),
];

/// After a whole target: each kind of expression pg-parser builds, a
/// labeled target, and `*` (parser/mod.rs `after_target`).
const AFTER_TARGETS: &[Context] = &[
    ("SELECT 1 ", ""),
    ("SELECT a ", ""),
    ("SELECT a.b ", ""),
    ("SELECT (1) ", ""),
    ("SELECT a[1] ", ""),
    ("SELECT $1 ", ""),
    ("SELECT 'x' ", ""),
    ("SELECT 1::int ", ""),
    ("SELECT 1::int[] ", ""),
    ("SELECT 1::interval ", ""),
    ("SELECT 1::interval(1) ", ""),
    ("SELECT 1::interval day ", ""),
    ("SELECT 'x'::time ", ""),
    ("SELECT 1::bit ", ""),
    ("SELECT 1::char ", ""),
    ("SELECT CAST(1 AS int) ", ""),
    ("SELECT int 'x' ", ""),
    ("SELECT interval '1' ", ""),
    ("SELECT interval '1' second ", ""),
    ("SELECT f(1) 'x' ", ""),
    ("SELECT double ", ""),
    ("SELECT national ", ""),
    ("SELECT char ", ""),
    ("SELECT time ", ""),
    ("SELECT interval ", ""),
    ("SELECT 1 AS b ", ""),
    ("SELECT 1 b ", ""),
    ("SELECT * ", ""),
    ("SELECT 1, 2 ", ""),
];

/// Follow tokens: one of each token class, the closing and joining tokens,
/// keywords that change the lookahead rewrites (`time`, `first`, `json`,
/// `in`) or start a clause or an argument form, and whole typed-literal
/// tails (`(1) 'x'`, `(1) $1`), which only a `func_name` keyword takes.
const FOLLOWS: &[&str] = &[
    "", ";", ",", ")", "(", ".", ".a", "[", "]", "::", "::int", "'x'", "$1", "1", "1.5", "B'1'",
    "a", "\"q\"", "+", "*", "=>", ":=", ":", "..", "from", "by", "as", "and", "for", "json",
    "time", "zone", "first", "in", "nulls", "select", "when", "all", "distinct", "day", "to",
    "abort", "with", "(1) 'x'", "(1) $1",
];

#[derive(Default, Clone, Copy)]
struct Counts {
    equal: usize,
    both_reject: usize,
    unsupported: usize,
}

/// Classify every case of `prefixes` x `words` x `follows`: the counts
/// per prefix, and the failures.
fn sweep(
    prefixes: &[Context],
    words: &[&'static str],
    follows: &[&'static str],
) -> (Vec<Counts>, Vec<String>) {
    let cases: Vec<(usize, String)> = prefixes
        .iter()
        .enumerate()
        .flat_map(|(p, (prefix, suffix))| {
            words.iter().flat_map(move |word| {
                follows.iter().map(move |follow| {
                    let sep = if follow.is_empty() { "" } else { " " };
                    (p, format!("{prefix}{word}{sep}{follow}{suffix}"))
                })
            })
        })
        .collect();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = cases.len().div_ceil(workers);
    let results: Vec<(Vec<Counts>, Vec<String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(chunk)
            .map(|part| {
                std::thread::Builder::new()
                    .stack_size(16 * 1024 * 1024)
                    .spawn_scoped(s, move || {
                        let mut counts = vec![Counts::default(); prefixes.len()];
                        let mut failures = Vec::new();
                        for (p, sql) in part {
                            let oracle = pg_query::parse(sql).map(|r| r.protobuf);
                            let pure = pg_parser::parse(sql).map(|r| r.protobuf);
                            let c = &mut counts[*p];
                            match classify(sql, &oracle, &pure) {
                                Outcome::Equal if oracle.is_ok() => c.equal += 1,
                                Outcome::Equal => c.both_reject += 1,
                                Outcome::Unsupported => c.unsupported += 1,
                                other => failures.push(format!("{sql:?}: {other:?}")),
                            }
                        }
                        (counts, failures)
                    })
                    .expect("start a sweep thread")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    let mut counts = vec![Counts::default(); prefixes.len()];
    let mut failures = Vec::new();
    for (part, f) in results {
        for (sum, c) in counts.iter_mut().zip(part) {
            sum.equal += c.equal;
            sum.both_reject += c.both_reject;
            sum.unsupported += c.unsupported;
        }
        failures.extend(f);
    }
    (counts, failures)
}

fn report(title: &str, prefixes: &[Context], counts: &[Counts], words: usize, follows: usize) {
    println!("{title}: {words} words x {follows} follow tokens");
    println!(
        "{:<36} {:>7} {:>11} {:>11}",
        "context", "equal", "both-reject", "unsupported"
    );
    for ((prefix, suffix), c) in prefixes.iter().zip(counts) {
        println!(
            "{:<36} {:>7} {:>11} {:>11}",
            format!("{prefix:?}..{suffix:?}"),
            c.equal,
            c.both_reject,
            c.unsupported
        );
    }
}

fn check(title: &str, prefixes: &[Context]) {
    let words: Vec<&'static str> = KEYWORDS.iter().map(|kw| kw.name).collect();
    check_words(title, prefixes, &words);
}

fn check_words(title: &str, prefixes: &[Context], words: &[&'static str]) {
    let (counts, failures) = sweep(prefixes, words, FOLLOWS);
    report(title, prefixes, &counts, words.len(), FOLLOWS.len());
    let total: usize = counts
        .iter()
        .map(|c| c.equal + c.both_reject + c.unsupported)
        .sum();
    assert_eq!(
        total + failures.len(),
        prefixes.len() * words.len() * FOLLOWS.len(),
        "cases generated"
    );
    assert!(
        failures.is_empty(),
        "{} failing cases (mismatch, fail-open, depth or oracle-error must be 0):\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Every keyword at the start of an expression, before every follow token.
#[test]
fn keywords_at_an_expression_start() {
    check("expression starts", EXPRESSION_STARTS);
}

/// Every keyword at the start of an expression inside a completed
/// construct, before every follow token.
#[test]
fn keywords_in_a_completed_construct() {
    check("completed constructs", COMPLETED);
}

/// Every keyword after a whole target, before every follow token.
#[test]
fn keywords_after_a_target() {
    check("after a target", AFTER_TARGETS);
}

/// Where a name follows a `.` or `AS`: the `N` of `N'x'` is the keyword
/// NCHAR there (scan.l), a ColLabel (M2c review: `SELECT a.N'x'` is the
/// typed literal `a.nchar 'x'`).
const AFTER_DOTS: &[Context] = &[
    ("SELECT a.", ""),
    ("SELECT a.b.", ""),
    ("SELECT (a).", ""),
    ("SELECT $1.", ""),
    ("SELECT f(a.", ") 'y'"),
    ("SELECT 1::a.", ""),
    ("SELECT CAST(1 AS a.", ")"),
    ("SELECT 1 AS ", ""),
];

/// `N'x'` (the keyword NCHAR, then a string) in every context above,
/// before every follow token.
#[test]
fn national_strings_in_every_context() {
    let contexts: Vec<Context> = [EXPRESSION_STARTS, COMPLETED, AFTER_TARGETS, AFTER_DOTS].concat();
    check_words("N'x' and n'x'", &contexts, &["N'x'", "n'x'"]);
}
