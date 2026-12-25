//! Every mix of M2e nesting shapes on a 256 KiB debug stack (M2e-13).
//!
//! M2d-10's `every_nesting_mix_fails_closed_on_a_small_stack`
//! (crates/pg-parser/src/parser/operators.rs) nests each pair of 28
//! operator, prefix, paren, cast, subscript and typed-literal wrappers. This
//! test does the same for the nesting shapes M2e built: calls and their
//! decorations, CASE, the COALESCE family, the SQL-syntax functions, arrays
//! and rows, SubLinks, XML, the JSON constructors and query functions, and
//! `IS JSON`, with a few M2d wrappers among them so the two kinds mix.
//!
//! [`WRAPPERS`] is the table: a name, its lane, and the text before and
//! after the inner expression. Each inner slot takes any `a_expr`, so every
//! mix is valid SQL: [`every_pair_mix_is_valid_sql`] has the oracle accept
//! each pair at 2 and 3 levels, and pg-parser give the same tree.
//!
//! [`every_pair_mix_fails_closed_on_a_small_stack`] nests each pair (a
//! wrapper with itself included), alternated, and the whole table cycled in
//! both orders, `max_depth`, `max_depth + 1` and 10^5 times. Each case runs
//! in a child process (this test binary, running only [`stack_child`]),
//! which parses on a 256 KiB thread and drops the tree there: it must give
//! `Ok` or `RecursionLimit`, never a crash and never another error. A
//! wrapper repeated on its own 10^5 times must be `RecursionLimit`, unless
//! it is a flat `AND`. Which of the two a mix gives at `max_depth` depends
//! on how many tree levels a wrapper adds (`ARRAY[[[` is three), so the
//! test does not predict it.
//!
//! Pure bracket nesting (`ARRAY[[[[...]]]]`) takes no other wrapper
//! inside, so it is no wrapper here: parser/array_row.rs' stack tests hold
//! it.
//!
//! Size and time (aarch64 debug, at M2e-13): 57 wrappers, 1655 mixes
//! (1653 pairs and 2 cycles), 4965 child processes, about 115 s on 8
//! workers (the 10^5-level cases are most of it). At 256 levels 699 mixes
//! are `Ok` and 956 `RecursionLimit`; at 257, 13 and 1642; at 10^5, 5 and
//! 1650 (`and_left` alone, and mixes whose tree stays flat enough). Not
//! all triples: that would be about 30000 mixes.

use pg_parser_oracle::{classify, Outcome};

/// The stack of the child's parse thread.
const SMALL_STACK: usize = 256 * 1024;

/// The variable that makes [`stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_STACK_MIX_CASE";

/// One level of nesting: a name, its lane (the parser module, or `m2d`),
/// and the text before and after the inner expression.
const WRAPPERS: &[(&str, &str, &str, &str)] = &[
    // M2d, for the mixes across milestones.
    ("paren", "m2d", "(", ")"),
    ("neg", "m2d", "- ", ""),
    ("not", "m2d", "NOT ", ""),
    ("cast", "m2d", "", "::t"),
    ("subscript", "m2d", "a[", "]"),
    ("plus_left", "m2d", "", " + 1"),
    ("and_left", "m2d", "", " AND a"),
    ("is_null", "m2d", "", " IS NULL"),
    // Calls (parser/func.rs, parser/sort.rs).
    ("call", "func", "f(", ")"),
    ("call_arg", "func", "f(1, ", ")"),
    ("named_arg", "func", "f(x => ", ")"),
    ("variadic", "func", "f(VARIADIC ", ")"),
    ("filter", "func", "count(*) FILTER (WHERE ", ")"),
    ("order_by_arg", "func", "f(a ORDER BY ", ")"),
    (
        "within_group",
        "func",
        "percentile_cont(0.5) WITHIN GROUP (ORDER BY ",
        ")",
    ),
    // CASE, the COALESCE family (parser/special.rs).
    ("case_arg", "special", "CASE ", " WHEN 1 THEN 2 END"),
    ("case_when", "special", "CASE WHEN ", " THEN 1 END"),
    ("case_then", "special", "CASE WHEN a THEN ", " END"),
    ("case_else", "special", "CASE WHEN a THEN 1 ELSE ", " END"),
    ("coalesce", "special", "coalesce(", ", 1)"),
    ("greatest", "special", "greatest(1, ", ")"),
    ("nullif", "special", "nullif(", ", 1)"),
    ("collation_for", "special", "collation for (", ")"),
    // The SQL-syntax functions (parser/sqlfunc.rs). POSITION's operands
    // are b_exprs, so its slot is in parentheses.
    ("extract", "sqlfunc", "extract(year from ", ")"),
    ("substring", "sqlfunc", "substring(", " from 1 for 2)"),
    ("substring_from", "sqlfunc", "substring(a from ", ")"),
    ("trim", "sqlfunc", "trim(both 'x' from ", ")"),
    ("position", "sqlfunc", "position((", ") in a)"),
    ("overlay", "sqlfunc", "overlay(a placing ", " from 1)"),
    ("normalize", "sqlfunc", "normalize(", ")"),
    ("treat", "sqlfunc", "treat(", " as int)"),
    // Arrays and rows (parser/array_row.rs).
    ("array", "array_row", "ARRAY[", "]"),
    ("brackets", "array_row", "ARRAY[[[", "]]]"),
    ("row", "array_row", "ROW(", ", 1)"),
    ("row_one", "array_row", "ROW(", ")"),
    ("implicit_row", "array_row", "(", ", 1)"),
    ("overlaps", "array_row", "(", ", 1) OVERLAPS (2, 3)"),
    // SubLinks (parser/sublink.rs).
    ("subquery", "sublink", "(SELECT ", ")"),
    ("subquery_subquery", "sublink", "(SELECT (SELECT ", "))"),
    ("paren_subquery", "sublink", "((SELECT ", "))"),
    ("exists", "sublink", "EXISTS (SELECT ", ")"),
    ("array_subquery", "sublink", "ARRAY(SELECT ", ")"),
    ("in_subquery", "sublink", "a IN (SELECT ", ")"),
    ("any_subquery", "sublink", "a = ANY ((SELECT ", "))"),
    // XML (parser/xml.rs). XMLEXISTS's operand is a c_expr: a paren.
    ("xmlelement", "xml", "xmlelement(name x, ", ")"),
    ("xmlconcat", "xml", "xmlconcat(", ")"),
    ("xmlparse", "xml", "xmlparse(document ", ")"),
    ("xmlexists", "xml", "xmlexists('x' PASSING (", "))"),
    // SQL/JSON (parser/json.rs).
    ("json_object", "json", "json_object('k' : ", ")"),
    ("json_array", "json", "json_array(", ")"),
    ("json_array_query", "json", "json_array(SELECT ", ")"),
    ("json_objectagg", "json", "json_objectagg('k' : ", ")"),
    ("json_arrayagg", "json", "json_arrayagg(", ")"),
    ("json_value", "json", "json_value(", ", '$')"),
    (
        "json_value_passing",
        "json",
        "json_value(a, '$' PASSING ",
        " AS x)",
    ),
    (
        "json_value_default",
        "json",
        "json_value(a, '$' DEFAULT ",
        " ON ERROR)",
    ),
    ("is_json", "json", "", " IS JSON"),
];

/// The wrappers whose own 10^5 repeats are one flat node, so `Ok`.
const FLAT: &[&str] = &["and_left"];

/// `n` of the comma-separated [`WRAPPERS`] `names`, nested from the
/// outside in, cycling through the list, around the column `a`:
/// `mix_sql("neg,call", 3)` is `- f(- a)`.
fn mix_sql(names: &str, n: usize) -> String {
    let wrappers: Vec<(&str, &str)> = names
        .split(',')
        .map(|name| {
            let (_, _, open, close) = WRAPPERS
                .iter()
                .find(|w| w.0 == name)
                .unwrap_or_else(|| panic!("wrapper {name:?}"));
            (*open, *close)
        })
        .collect();
    let k = wrappers.len();
    let cycle_open: String = wrappers.iter().map(|w| w.0).collect();
    let cycle_close: String = wrappers.iter().rev().map(|w| w.1).collect();
    let (whole, rest) = (n / k, n % k);
    let mut sql = String::from("SELECT ");
    sql.push_str(&cycle_open.repeat(whole));
    sql.extend(wrappers[..rest].iter().map(|w| w.0));
    sql.push('a');
    sql.extend(wrappers[..rest].iter().rev().map(|w| w.1));
    sql.push_str(&cycle_close.repeat(whole));
    sql
}

/// Every pair of wrapper names (a wrapper with itself included, as one
/// name), then the whole table in order and reversed.
fn mixes() -> Vec<String> {
    let names: Vec<&str> = WRAPPERS.iter().map(|w| w.0).collect();
    let mut mixes = Vec::new();
    for (i, a) in names.iter().enumerate() {
        for b in &names[i..] {
            mixes.push(if a == b {
                (*a).to_owned()
            } else {
                format!("{a},{b}")
            });
        }
    }
    mixes.push(names.join(","));
    let reversed: Vec<&str> = names.iter().rev().copied().collect();
    mixes.push(reversed.join(","));
    mixes
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<mix> <n>`), parse that case on a [`SMALL_STACK`] thread, drop the
/// tree there, and print the outcome. Without it (a normal test run) it
/// does nothing.
#[test]
fn stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let (mix, n) = case.split_once(' ').expect("case");
    let sql = mix_sql(mix, n.parse().expect("n"));
    let outcome = std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(_) => "Ok".to_owned(),
            Err(e) => format!("{e:?}"),
        })
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked");
    println!("OUTCOME {outcome}");
}

/// Parse `case` in a child process, so a stack overflow, which aborts the
/// process, fails the calling test instead of ending the test run. `"Ok"`
/// or the error's `Debug` text.
fn outcome_in_child(case: &str) -> String {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "stack_child", "--nocapture", "--test-threads=1"])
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

#[test]
fn mixes_nest_as_documented() {
    assert_eq!(mix_sql("neg,call", 3), "SELECT - f(- a)");
    assert_eq!(mix_sql("is_json,array", 2), "SELECT ARRAY[a] IS JSON");
    assert_eq!(mix_sql("subquery", 0), "SELECT a");
    let names: Vec<&str> = WRAPPERS.iter().map(|w| w.0).collect();
    for (i, name) in names.iter().enumerate() {
        assert!(!names[..i].contains(name), "wrapper {name} twice");
    }
    let n = WRAPPERS.len();
    assert_eq!(mixes().len(), n * (n + 1) / 2 + 2);
    for lane in [
        "func",
        "special",
        "sqlfunc",
        "array_row",
        "sublink",
        "xml",
        "json",
    ] {
        assert!(
            WRAPPERS.iter().any(|w| w.1 == lane),
            "no wrapper of lane {lane}"
        );
    }
}

/// Each pair mix at 2 and 3 levels is SQL the oracle accepts, and
/// pg-parser gives the same tree: the wrappers' slots take any `a_expr`.
#[test]
fn every_pair_mix_is_valid_sql() {
    let failures: Vec<String> = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(s, || {
                let mut failures = Vec::new();
                for mix in mixes().iter().filter(|m| m.matches(',').count() <= 1) {
                    for n in [2, 3] {
                        let sql = mix_sql(mix, n);
                        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                        if oracle.is_err() {
                            failures.push(format!("{mix} x{n}: the oracle rejects {sql:?}"));
                            continue;
                        }
                        let outcome = classify(&sql, &oracle, &pure);
                        if outcome != Outcome::Equal {
                            failures.push(format!("{mix} x{n} {sql:?}: {outcome:?}"));
                        }
                    }
                }
                failures
            })
            .expect("start the check thread")
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    });
    assert!(
        failures.is_empty(),
        "{} mixes:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every mix at `max_depth`, `max_depth + 1` and 10^5 levels gives `Ok` or
/// `RecursionLimit` on a [`SMALL_STACK`] debug thread, in a child process,
/// never a crash. See the module doc.
#[test]
fn every_pair_mix_fails_closed_on_a_small_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let depths = [max, max + 1, 100_000];
    let mixes = mixes();
    let cases: Vec<(String, usize)> = mixes
        .iter()
        .flat_map(|m| depths.map(|n| (m.clone(), n)))
        .collect();
    let started = std::time::Instant::now();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let outcomes: Vec<(usize, String)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((mix, n)) = cases.get(i) else {
                            break out;
                        };
                        out.push((i, outcome_in_child(&format!("{mix} {n}"))));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a mix worker panicked"))
            .collect()
    });
    assert_eq!(outcomes.len(), cases.len(), "every case ran");
    let limit = "RecursionLimit { limit: 256,";
    let (mut ok, mut limited) = ([0usize; 3], [0usize; 3]);
    for (i, outcome) in &outcomes {
        let (mix, n) = &cases[*i];
        let at = depths.iter().position(|d| d == n).expect("depth");
        if outcome == "Ok" {
            ok[at] += 1;
        } else if outcome.starts_with(limit) {
            limited[at] += 1;
        } else {
            panic!("{mix} x{n}: {outcome} (want Ok or RecursionLimit)");
        }
        if *n == 100_000 && !mix.contains(',') {
            let want_ok = FLAT.contains(&mix.as_str());
            assert_eq!(outcome == "Ok", want_ok, "{mix} x{n}: {outcome}");
        }
    }
    println!(
        "{} wrappers, {} mixes, {} child processes in {:?}: Ok/RecursionLimit at {max}: {}/{}, at {}: {}/{}, at 10^5: {}/{}",
        WRAPPERS.len(),
        mixes.len(),
        cases.len(),
        started.elapsed(),
        ok[0],
        limited[0],
        max + 1,
        ok[1],
        limited[1],
        ok[2],
        limited[2]
    );
    assert!(ok[0] > 0 && limited[2] > 0, "the bound is reached and held");
}
