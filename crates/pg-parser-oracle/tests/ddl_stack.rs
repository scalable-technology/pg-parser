//! The DDL statements that hold an expression, nested to `max_depth` on a
//! small stack (M4a review F4).
//!
//! Each [`SHAPES`] entry puts a deep expression where a DDL statement
//! takes one: a column `DEFAULT`, `CHECK` or `GENERATED` in `CREATE TABLE`
//! and in `ALTER TABLE|SEQUENCE ... ADD`, `ALTER ... TYPE ... USING`,
//! `ALTER ... SET DEFAULT`, a domain `DEFAULT`, a policy, an index
//! expression and predicate, a trigger's `WHEN`, a function argument's
//! `DEFAULT` and `RETURN`, a `CALL` argument and a partition bound, with
//! `SELECT` as the baseline. `{q}` is `n` nested parentheses around `1`,
//! `{p}` is `n` chained `1 + (`, `{j}` is `n` nested `JSON_SCALAR(` and
//! `{a}` is `n` nested `JSON_ARRAY(` (report jfzdqp: a SQL/JSON
//! constructor is the heaviest level, in `CHECK`, `DEFAULT`, `UNIQUE ...
//! WITH` and an index's opclass options).
//!
//! Each case runs in a child process (this test binary, running only
//! [`ddl_stack_child`]), which parses on a thread of the stack size named
//! and drops the tree there: it must give `Ok` or `RecursionLimit`, never
//! a crash (a stack overflow aborts the process) and never another error.
//!
//! [`ddl_shapes_fail_closed_on_a_256_kib_stack`] is the contract: every
//! shape at `max_depth` and `max_depth + 1` on 256 KiB.
//! [`ddl_shapes_fit_the_canary_stack`] is the margin: the same cases on a
//! smaller stack ([`CANARY_STACK`]), so a frame that grows on these paths
//! (a large value returned by value, a big local in a match arm) fails
//! here before it can overflow 256 KiB. [`measure_ddl_shape_stacks`]
//! (ignored) prints the smallest stack each shape needs.
//!
//! Measured (aarch64 macOS, 16 KiB pages, rustc 1.100, 2026-12-26, at the M4a review
//! fix), the smallest 4 KiB step that every shape fits at 256 and 257
//! levels: debug 196 KiB (the `SELECT` baseline 164 KiB; before the fix
//! the `ALTER TABLE ... ADD` shapes needed 244 KiB, and with one reader,
//! `table_col_constraint_elem`, returning its `Constraint` by value again
//! they need 212 KiB), release 52 KiB (`SELECT` too). A thread's stack
//! is a whole number of pages there, so a 196 KiB request is 208 KiB.
//! Re-measured at the report jfzdqp fix (same machine, rustc 1.100,
//! 2026-12-29): debug 196 KiB, the `SELECT` baselines 180 KiB. Before
//! it the SQL/JSON shapes needed 228 KiB (`UNIQUE ... WITH` 244 KiB,
//! `SELECT` 212 KiB), over the canary.

use pg_parser_oracle::{classify, Outcome};

/// The stack of the contract: what the depth tests of crates/pg-parser
/// use (parser/mod.rs).
const SMALL_STACK: usize = 256 * 1024;

/// The canary's stack: 32 KiB under [`SMALL_STACK`] in a debug build, and
/// 28 KiB over what every shape needs where it was measured (module doc).
/// The headroom is for CI's other target and toolchain (x86_64 Linux,
/// rustc 1.99), whose frames were not measured. So a regression the size
/// of the one the M4a review found (244 KiB) fails here; one reader
/// growing its frame alone (212 KiB) does not, which 256 KiB still
/// catches once the margin is gone. To tighten it, measure with
/// [`measure_ddl_shape_stacks`] on every target first. In an optimized
/// build frames are smaller, so it is smaller too.
const CANARY_STACK: usize = if cfg!(debug_assertions) {
    224 * 1024
} else {
    96 * 1024
};

/// The variable that makes [`ddl_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_DDL_STACK_CASE";

/// The shapes: a name and the SQL, with `{q}` or `{p}` for the deep
/// expression.
const SHAPES: &[(&str, &str)] = &[
    ("alter_add_default_p", "ALTER TABLE t ADD a int DEFAULT {p}"),
    ("alter_add_default_q", "ALTER TABLE t ADD a int DEFAULT {q}"),
    (
        "alter_add_check_p",
        "ALTER TABLE t ADD a int CONSTRAINT c CHECK ({p} > 0)",
    ),
    (
        "alter_seq_add_generated_q",
        "ALTER SEQUENCE s ADD a int CONSTRAINT c GENERATED ALWAYS AS ({q}) STORED",
    ),
    (
        "alter_seq_add_default_q",
        "ALTER SEQUENCE s ADD a int DEFAULT {q}",
    ),
    ("create_default_q", "CREATE TABLE t (a int DEFAULT {q})"),
    (
        "create_check_p",
        "CREATE TABLE t (a int, CONSTRAINT c CHECK ({p}))",
    ),
    (
        "create_generated_q",
        "CREATE TABLE t (a int GENERATED ALWAYS AS ({q}) STORED)",
    ),
    ("domain_default_q", "CREATE DOMAIN d AS int DEFAULT {q}"),
    ("alter_using_q", "ALTER TABLE t ALTER a TYPE int USING {q}"),
    (
        "alter_set_default_q",
        "ALTER TABLE t ALTER a SET DEFAULT {q}",
    ),
    ("policy_q", "CREATE POLICY p ON t USING ({q})"),
    ("index_where_q", "CREATE INDEX ON t (a) WHERE {q}"),
    ("index_expr_q", "CREATE INDEX ON t (({q}))"),
    (
        "trigger_when_q",
        "CREATE TRIGGER tr AFTER INSERT ON t FOR EACH ROW WHEN ({q}) EXECUTE FUNCTION f()",
    ),
    (
        "function_arg_default_q",
        "CREATE FUNCTION f(a int DEFAULT {q}) RETURNS int AS 'x'",
    ),
    ("function_return_q", "CREATE FUNCTION f() RETURN {q}"),
    ("call_q", "CALL f({q})"),
    (
        "partition_bound_q",
        "CREATE TABLE t PARTITION OF u FOR VALUES IN ({q})",
    ),
    ("select_q", "SELECT {q}"),
    // Report jfzdqp: a SQL/JSON constructor level is the heaviest operand,
    // and these DDL paths add reader frames above it.
    ("create_check_json_scalar", "CREATE TABLE t (CHECK ({j}))"),
    ("create_check_json_array", "CREATE TABLE t (CHECK ({a}))"),
    (
        "create_default_json_scalar",
        "CREATE TABLE t (a int DEFAULT {j})",
    ),
    (
        "create_default_json_array",
        "CREATE TABLE t (a int DEFAULT {a})",
    ),
    (
        "unique_with_json_scalar",
        "CREATE TABLE t (UNIQUE (a) WITH (x = t({j})))",
    ),
    (
        "unique_with_json_array",
        "CREATE TABLE t (UNIQUE (a) WITH (x = t({a})))",
    ),
    (
        "index_opclass_json_scalar",
        "CREATE INDEX i ON t (a o(x = t({j})))",
    ),
    (
        "index_opclass_json_array",
        "CREATE INDEX i ON t (a o(x = t({a})))",
    ),
    ("select_json_scalar", "SELECT {j}"),
    ("select_json_array", "SELECT {a}"),
];

/// The SQL of shape `shape` at `n` levels.
fn shape_sql(shape: &str, n: usize) -> String {
    let q = format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let p = format!("{}1{}", "1 + (".repeat(n), ")".repeat(n));
    let j = format!("{}1{}", "JSON_SCALAR(".repeat(n), ")".repeat(n));
    let a = format!("{}1{}", "JSON_ARRAY(".repeat(n), ")".repeat(n));
    shape
        .replace("{q}", &q)
        .replace("{p}", &p)
        .replace("{j}", &j)
        .replace("{a}", &a)
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<shape index> <n> <stack bytes>`), parse that case on a thread of
/// that stack, drop the tree there, and print the outcome. Without it (a
/// normal test run) it does nothing.
#[test]
fn ddl_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let mut parts = case.split(' ').map(|s| s.parse::<usize>().expect("number"));
    let (Some(shape), Some(n), Some(stack)) = (parts.next(), parts.next(), parts.next()) else {
        panic!("case {case:?}");
    };
    let sql = shape_sql(SHAPES[shape].1, n);
    let outcome = std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(_) => "Ok".to_owned(),
            Err(e) => format!("{e:?}"),
        })
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked");
    println!("OUTCOME {outcome}");
}

/// Parse shape `shape` at `n` levels on a `stack`-byte thread in a child
/// process: `Some` of `"Ok"` or the error's `Debug` text, `None` if the
/// child died (a stack overflow aborts it).
fn outcome_in_child(shape: usize, n: usize, stack: usize) -> Option<String> {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "ddl_stack_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STACK_CASE, format!("{shape} {n} {stack}"))
        .output()
        .expect("run the child test");
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let outcome = stdout
        .lines()
        .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
        .unwrap_or_else(|| panic!("shape {shape} x{n}: no outcome in {stdout}"));
    Some(outcome.to_owned())
}

/// Every shape at `max_depth` and `max_depth + 1` on a `stack`-byte
/// thread: `Ok` or `RecursionLimit`, never a crash or another error. The
/// child processes run on up to 8 workers.
fn assert_shapes_fail_closed(stack: usize) {
    let max = pg_parser::ParserOptions::default().max_depth;
    let cases: Vec<(usize, usize)> = (0..SHAPES.len())
        .flat_map(|shape| [(shape, max), (shape, max + 1)])
        .collect();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let outcomes: Vec<(usize, Option<String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(shape, n)) = cases.get(i) else {
                            break out;
                        };
                        out.push((i, outcome_in_child(shape, n, stack)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a shape worker panicked"))
            .collect()
    });
    assert_eq!(outcomes.len(), cases.len(), "every case ran");
    let limit = format!("RecursionLimit {{ limit: {max},");
    let mut failures = Vec::new();
    for (i, outcome) in &outcomes {
        let (shape, n) = cases[*i];
        let name = SHAPES[shape].0;
        match outcome {
            None => failures.push(format!(
                "{name} x{n} on a {stack}-byte stack: the child died, so the parser \
                 overflowed its stack"
            )),
            Some(o) if o == "Ok" || o.starts_with(&limit) => {}
            Some(o) => failures.push(format!("{name} x{n}: {o} (want Ok or RecursionLimit)")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Each shape at 3 levels is SQL the oracle accepts, and pg-parser gives
/// the same tree: so the deep cases reach the expression, and no early
/// syntax error passes them for free.
#[test]
fn ddl_shapes_are_valid_sql() {
    for (name, shape) in SHAPES {
        let sql = shape_sql(shape, 3);
        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
        assert!(oracle.is_ok(), "{name}: the oracle rejects {sql:?}");
        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
        assert_eq!(classify(&sql, &oracle, &pure), Outcome::Equal, "{name}");
    }
}

/// The contract: every shape at `max_depth` and `max_depth + 1` on a 256
/// KiB thread is `Ok` or `RecursionLimit`.
#[test]
fn ddl_shapes_fail_closed_on_a_256_kib_stack() {
    assert_shapes_fail_closed(SMALL_STACK);
}

/// The margin: the same on [`CANARY_STACK`] (module doc).
#[test]
fn ddl_shapes_fit_the_canary_stack() {
    assert_shapes_fail_closed(CANARY_STACK);
}

/// Prints, for each shape, the smallest stack (a 4 KiB step) that its
/// `max_depth` and `max_depth + 1` cases both fit: the numbers of the
/// module doc. Ignored: run with `--ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn measure_ddl_shape_stacks() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let step = 4 * 1024;
    let fits = |shape: usize, stack: usize| {
        [max, max + 1].iter().all(|&n| {
            outcome_in_child(shape, n, stack)
                .is_some_and(|o| o == "Ok" || o.starts_with("RecursionLimit"))
        })
    };
    let mut worst = 0;
    for (shape, (name, _)) in SHAPES.iter().enumerate() {
        // The smallest multiple of `step` in (lo, hi] that fits.
        let (mut lo, mut hi) = (0, 1024 * 1024 / step);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if fits(shape, mid * step) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        worst = worst.max(hi * step);
        println!("{name}: {} KiB", hi * step / 1024);
    }
    println!("every shape: {} KiB", worst / 1024);
}
