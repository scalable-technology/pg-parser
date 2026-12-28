//! Function and aggregate signatures whose argument type holds a deep
//! type modifier, on a small stack (reports jzzpd2 and n3hjks).
//!
//! `function_with_argtypes` and `aggregate_with_argtypes` keep each
//! argument's `TypeName` twice: in `objfuncargs` (the `FunctionParameter`)
//! and in `objargs` (`extractArgTypes`, gram.y 18785). A `TABLE` function
//! with one column keeps that column's type twice too: in its
//! `FunctionParameter` and as the `SETOF` return type
//! (`TableFuncTypeName`, gram.y 19133). A type's modifiers
//! are an `expr_list` (`opt_type_modifiers`, gram.y 14156), so
//! `f(t(g(g(...))))` is a type whose modifier is a call nested `n` deep,
//! and the second copy of it is as deep as the first.
//!
//! Each [`SHAPES`] entry puts `{x}`, a deep expression from [`EXPRS`], in
//! the type modifier of a signature's argument. Each `(shape, expr,
//! stack)` runs in a child process (this test binary, running only
//! [`signature_stack_child`]), which parses every `n` of [`depths`] on
//! its own thread of that stack and drops the tree there: each must give
//! `Ok` or `RecursionLimit`, never a crash (a stack overflow aborts the
//! process) and never another error.
//!
//! [`signatures_fail_closed_on_a_256_kib_stack`] is the contract;
//! [`signatures_fit_the_canary_stack`] the margin ([`CANARY_STACK`]);
//! [`measure_signature_stacks`] (ignored) prints the smallest stack each
//! shape needs at `max_depth` and `max_depth + 1`.
//!
//! Before the fix (aarch64 macOS, debug, rustc 1.100, 2026-12-28) the
//! derived `Clone` of the second copy needed about 19 KiB of stack per
//! level: on 256 KiB, `f(` died at 13 or 14 levels, `JSON_ARRAY(` at 7
//! and `(SELECT` at 5 (in a routine body nested 1 deep), in every
//! function and aggregate signature here. The fix reads the arguments
//! twice instead (parser/ddl/signature.rs), and each argument's type
//! charges `ARG_TYPE_LEVELS` for the readers it nests under.
//!
//! Report n3hjks (same machine, 2026-12-28): `RETURNS TABLE (a t(...))`
//! cloned the one column's type the same way, and on 256 KiB died at 5
//! `(SELECT` levels, `CASE` 7, `JSON_ARRAY` 8, `f`, `ROW`, `ARRAY` and
//! `XMLSERIALIZE` 15, a cast, `+` and `JSON_SCALAR` 16. The columns are
//! read twice now too (parser/ddl/routine_function.rs).

use pg_parser_oracle::{classify, Outcome};

/// The stack of the contract: what the depth tests of crates/pg-parser
/// use (parser/mod.rs).
const SMALL_STACK: usize = 256 * 1024;

/// The canary's stack, as in ddl_stack.rs: 32 KiB under [`SMALL_STACK`]
/// in a debug build, smaller in an optimized one.
const CANARY_STACK: usize = if cfg!(debug_assertions) {
    224 * 1024
} else {
    96 * 1024
};

/// The variable that makes [`signature_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_SIGNATURE_STACK_CASE";

/// The statements: a name and the SQL, with `{x}` for the deep
/// expression in an argument type's modifier ([`case_sql`]).
const SHAPES: &[(&str, &str)] = &[
    ("comment_function", "COMMENT ON FUNCTION fn(t({x})) IS NULL"),
    ("alter_function", "ALTER FUNCTION fn(t({x})) OWNER TO r"),
    ("alter_function_named", "ALTER FUNCTION fn(a t({x})) STRICT"),
    ("drop_function", "DROP FUNCTION fn(t({x}))"),
    (
        "drop_function_two",
        "DROP FUNCTION fn(VARIADIC t({x})), fn(IN a t({x}))",
    ),
    (
        "grant_function",
        "GRANT EXECUTE ON FUNCTION fn(t({x})) TO r",
    ),
    (
        "security_label_function",
        "SECURITY LABEL ON FUNCTION fn(t({x})) IS NULL",
    ),
    ("alter_aggregate", "ALTER AGGREGATE ag(t({x})) OWNER TO r"),
    ("drop_aggregate", "DROP AGGREGATE ag(t({x}))"),
    (
        "comment_aggregate",
        "COMMENT ON AGGREGATE ag(t({x})) IS NULL",
    ),
    (
        "comment_aggregate_ordered",
        "COMMENT ON AGGREGATE ag(t({x}) ORDER BY t({x})) IS NULL",
    ),
    (
        "create_aggregate",
        "CREATE AGGREGATE ag(t({x})) (sfunc = f, stype = int)",
    ),
    (
        "create_function",
        "CREATE FUNCTION fn(a t({x})) RETURNS int AS 'x'",
    ),
    // A `TABLE` function with one column returns `SETOF` its type: the
    // type is in the tree twice (report n3hjks). With two columns it
    // returns `SETOF pg_catalog.record`, and each type is there once.
    (
        "returns_table",
        "CREATE FUNCTION fn() RETURNS TABLE (a t({x})) AS 'x'",
    ),
    (
        "returns_table_two",
        "CREATE FUNCTION fn() RETURNS TABLE (a t({x}), b t({x})) AS 'x'",
    ),
    ("returns_type", "CREATE FUNCTION fn() RETURNS t({x}) AS 'x'"),
    (
        "returns_table_args",
        "CREATE OR REPLACE FUNCTION fn(a t({x})) RETURNS TABLE (b t({x})) AS 'x'",
    ),
    // An `OUT` argument's type is in `objfuncargs` only.
    (
        "comment_function_out",
        "COMMENT ON FUNCTION fn(OUT t({x})) IS NULL",
    ),
    ("nested_drop_function", "{a}DROP FUNCTION fn(t({x})){z}"),
    (
        "nested_comment_aggregate",
        "{a}COMMENT ON AGGREGATE ag(t({x})) IS NULL{z}",
    ),
    (
        "nested_returns_table",
        "{a}CREATE FUNCTION fn() RETURNS TABLE (a t({x})) AS 'x'{z}",
    ),
];

/// How deep `{x}` is in a shape that nests `n` routine bodies (`{a}`
/// opens them, `{z}` closes them): 5 `(SELECT` levels in a type modifier
/// overflowed 256 KiB in one body before the fix.
const NESTED_EXPR_DEPTH: usize = 5;

/// A deep expression's text at `n` levels.
type Expr = fn(usize) -> String;

/// What a child printed: each depth's outcome, and whether it exited
/// cleanly ([`outcomes_in_child`]).
type ChildRun = (Vec<(usize, String)>, bool);

/// The deep expressions: a name and the text at `n` levels.
const EXPRS: &[(&str, Expr)] = &[
    ("f", |n| format!("{}1{}", "f(".repeat(n), ")".repeat(n))),
    ("json_scalar", |n| {
        format!("{}1{}", "JSON_SCALAR(".repeat(n), ")".repeat(n))
    }),
    ("json_array", |n| {
        format!("{}1{}", "JSON_ARRAY(".repeat(n), ")".repeat(n))
    }),
    ("parens", |n| format!("{}1{}", "(".repeat(n), ")".repeat(n))),
    ("cast", |n| format!("1{}", "::a".repeat(n))),
    ("plus", |n| format!("1{}", " + 1".repeat(n))),
    ("subquery", |n| {
        format!("{}1{}", "(SELECT ".repeat(n), ")".repeat(n))
    }),
    ("array", |n| {
        format!("{}1{}", "ARRAY[".repeat(n), "]".repeat(n))
    }),
    ("case", |n| {
        format!("{}1{}", "CASE WHEN a THEN ".repeat(n), " END".repeat(n))
    }),
    ("row", |n| format!("{}1{}", "ROW(".repeat(n), ")".repeat(n))),
    ("xmlserialize", |n| {
        format!(
            "{}x{}",
            "XMLSERIALIZE(CONTENT ".repeat(n),
            " AS text)".repeat(n)
        )
    }),
];

/// The SQL of shape `shape` with expression `expr` at `n` levels.
fn case_sql(shape: usize, expr: usize, n: usize) -> String {
    let template = SHAPES[shape].1;
    if template.contains("{a}") {
        return template
            .replace(
                "{a}",
                &"CREATE FUNCTION g() RETURNS int BEGIN ATOMIC ".repeat(n),
            )
            .replace("{z}", &"; END".repeat(n))
            .replace("{x}", &(EXPRS[expr].1)(NESTED_EXPR_DEPTH));
    }
    template.replace("{x}", &(EXPRS[expr].1)(n))
}

/// Every depth a child parses: 1 to 260, and 10 000.
fn depths() -> impl Iterator<Item = usize> {
    (1..=260).chain([10_000])
}

/// `Ok`, or the error's `Debug` text, of `sql` parsed and dropped on a
/// thread of `stack` bytes.
fn outcome_on_stack(sql: String, stack: usize) -> String {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(_) => "Ok".to_owned(),
            Err(e) => format!("{e:?}"),
        })
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked")
}

/// The child side of [`outcomes_in_child`]: with [`STACK_CASE`] set
/// (`<shape> <expr> <stack bytes> <n, or 0 for every depth>`), parse each
/// case on its own thread of that stack and print `OUTCOME <n>
/// <outcome>`. Without it (a normal test run) it does nothing.
#[test]
fn signature_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let mut parts = case.split(' ').map(|s| s.parse::<usize>().expect("number"));
    let (Some(shape), Some(expr), Some(stack), Some(n)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        panic!("case {case:?}");
    };
    let ns: Vec<usize> = if n == 0 { depths().collect() } else { vec![n] };
    for n in ns {
        let outcome = outcome_on_stack(case_sql(shape, expr, n), stack);
        println!("OUTCOME {n} {outcome}");
    }
}

/// Parse shape `shape` with expression `expr` at depth `n` (0: every
/// depth of [`depths`]) on `stack`-byte threads in a child process: each
/// depth's outcome, and whether the child exited cleanly (a stack
/// overflow aborts it, so the depths after the last outcome are missing).
fn outcomes_in_child(shape: usize, expr: usize, n: usize, stack: usize) -> ChildRun {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "signature_stack_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STACK_CASE, format!("{shape} {expr} {stack} {n}"))
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let outcomes = stdout
        .lines()
        // The first one shares its line with libtest's `test ... `.
        .filter_map(|line| line.split_once("OUTCOME ").map(|(_, rest)| rest))
        .filter_map(|rest| rest.split_once(' '))
        .map(|(n, o)| (n.parse().expect("a depth"), o.to_owned()))
        .collect();
    (outcomes, out.status.success())
}

/// Every shape and expression at every depth of [`depths`] on a
/// `stack`-byte thread: `Ok` or `RecursionLimit`, never a crash or
/// another error. The child processes run on up to 8 workers.
fn assert_signatures_fail_closed(stack: usize) {
    let max = pg_parser::ParserOptions::default().max_depth;
    let cases: Vec<(usize, usize)> = (0..SHAPES.len())
        .flat_map(|shape| (0..EXPRS.len()).map(move |expr| (shape, expr)))
        .collect();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<(usize, ChildRun)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(shape, expr)) = cases.get(i) else {
                            break out;
                        };
                        out.push((i, outcomes_in_child(shape, expr, 0, stack)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a signature worker panicked"))
            .collect()
    });
    assert_eq!(results.len(), cases.len(), "every case ran");
    let limit = format!("RecursionLimit {{ limit: {max},");
    let want: Vec<usize> = depths().collect();
    let mut failures = Vec::new();
    for (i, (outcomes, clean)) in &results {
        let (shape, expr) = cases[*i];
        let name = format!("{} {}", SHAPES[shape].0, EXPRS[expr].0);
        let seen: Vec<usize> = outcomes.iter().map(|(n, _)| *n).collect();
        if !clean || seen != want {
            let died_at = want.get(seen.len()).copied().unwrap_or(0);
            failures.push(format!(
                "{name} x{died_at} on a {stack}-byte stack: the child died, so the \
                 parser overflowed its stack"
            ));
        }
        for (n, o) in outcomes {
            if o != "Ok" && !o.starts_with(&limit) {
                failures.push(format!("{name} x{n}: {o} (want Ok or RecursionLimit)"));
            }
        }
        // The deep cases must reach the bound, not pass by an early error.
        if let Some((_, o)) = outcomes.iter().find(|(n, _)| *n == 10_000) {
            if !o.starts_with(&limit) {
                failures.push(format!("{name} x10000: {o} (want RecursionLimit)"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Each shape and expression at 1 to 3 levels is SQL the oracle accepts,
/// and pg-parser gives the same tree: so the deep cases reach the type
/// modifier, and no early syntax error passes them for free.
#[test]
fn signatures_are_valid_sql() {
    for (shape, (name, _)) in SHAPES.iter().enumerate() {
        for (expr, (expr_name, _)) in EXPRS.iter().enumerate() {
            for n in 1..=3 {
                let sql = case_sql(shape, expr, n);
                let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                assert!(
                    oracle.is_ok(),
                    "{name} {expr_name}: the oracle rejects {sql:?}"
                );
                let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                assert_eq!(
                    classify(&sql, &oracle, &pure),
                    Outcome::Equal,
                    "{name} {expr_name} x{n}"
                );
            }
        }
    }
}

/// Signatures whose second read ([`pg_parser`]'s replay of the argument
/// list) passes the parser state that a first read leaves behind: a cast
/// (`last_cast`), a JSON key and an `OFFSET ... ROWS` (`last_operand`), a
/// multi-column `UPDATE` source (`assignment_copies`), several arguments
/// and modes, and an ordered-set aggregate. Each is the oracle's tree.
const REPLAY_CASES: &[&str] = &[
    "DROP FUNCTION fn(t(1::int), u(json_object('a' : 1)), v((SELECT 1 OFFSET 1 ROWS)))",
    "DROP FUNCTION fn(t(a.b::c), u(1)), fn2(w(x[1]))",
    "COMMENT ON FUNCTION fn(a t(1), OUT b u(2), INOUT c v(3), VARIADIC d w(4)) IS NULL",
    "GRANT EXECUTE ON FUNCTION fn(int, text), fn2(t(1)), fn3 TO r",
    "DROP FUNCTION fn(t((WITH x AS (UPDATE u SET (a, b) = (SELECT 1, 2) RETURNING 1) SELECT 1)))",
    "ALTER FUNCTION fn(t(JSON_SCALAR(1)), u(JSON_ARRAY(1, 2))) RENAME TO g",
    "SECURITY LABEL ON FUNCTION fn(numeric(10, 2), varchar(3)[]) IS 'x'",
    "DROP AGGREGATE ag(t(1::int) ORDER BY u(x[1]), v(2)), ag2(*), ag3(ORDER BY t(1))",
    "COMMENT ON AGGREGATE ag(VARIADIC t(1) ORDER BY VARIADIC t(1)) IS NULL",
    "ALTER AGGREGATE ag(a t(1), u(2)) OWNER TO r",
    "CREATE FUNCTION g() RETURNS int BEGIN ATOMIC DROP FUNCTION fn(t(1::int)); END",
    // `RETURNS TABLE`: the columns are read twice (report n3hjks).
    "CREATE FUNCTION fn() RETURNS TABLE (a t(1::int)) AS 'x'",
    "CREATE FUNCTION fn(a int, VARIADIC b t(2)) RETURNS TABLE (c u(json_object('a' : 1))) AS 'x'",
    "CREATE FUNCTION fn() RETURNS TABLE (a numeric(10, 2)[], b t((SELECT 1 OFFSET 1 ROWS))) AS 'x'",
    "CREATE OR REPLACE FUNCTION fn() RETURNS TABLE (a pg_catalog.varchar(3)) LANGUAGE sql RETURN 1",
    "CREATE FUNCTION fn() RETURNS TABLE (a t(a.b::c), b int, c text[]) STRICT AS 'x'",
    "CREATE FUNCTION g() RETURNS int BEGIN ATOMIC CREATE FUNCTION fn() RETURNS TABLE (a t(1::int)) AS 'x'; END",
];

#[test]
fn replayed_signatures_match_the_oracle() {
    for sql in REPLAY_CASES {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        assert!(oracle.is_ok(), "the oracle rejects {sql:?}");
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        assert_eq!(classify(sql, &oracle, &pure), Outcome::Equal, "{sql}");
    }
}

/// The contract: every shape and expression at every depth of [`depths`]
/// on a 256 KiB thread is `Ok` or `RecursionLimit`.
#[test]
fn signatures_fail_closed_on_a_256_kib_stack() {
    assert_signatures_fail_closed(SMALL_STACK);
}

/// The margin: the same on [`CANARY_STACK`] (module doc).
#[test]
fn signatures_fit_the_canary_stack() {
    assert_signatures_fail_closed(CANARY_STACK);
}

/// Prints, for each shape and expression, the smallest stack (a 4 KiB
/// step) that its `max_depth` and `max_depth + 1` cases both fit.
/// Ignored: run with `--ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn measure_signature_stacks() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let step = 4 * 1024;
    let fits = |shape: usize, expr: usize, stack: usize| {
        [max, max + 1].iter().all(|&n| {
            let (outcomes, clean) = outcomes_in_child(shape, expr, n, stack);
            clean
                && outcomes
                    .iter()
                    .all(|(_, o)| o == "Ok" || o.starts_with("RecursionLimit"))
        })
    };
    let mut worst = 0;
    for (shape, (shape_name, _)) in SHAPES.iter().enumerate() {
        for (expr, (expr_name, _)) in EXPRS.iter().enumerate() {
            // The smallest multiple of `step` in (lo, hi] that fits.
            let (mut lo, mut hi) = (0, 2 * 1024 * 1024 / step);
            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                if fits(shape, expr, mid * step) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            worst = worst.max(hi * step);
            println!("{shape_name} {expr_name}: {} KiB", hi * step / 1024);
        }
    }
    println!("every shape: {} KiB", worst / 1024);
}
