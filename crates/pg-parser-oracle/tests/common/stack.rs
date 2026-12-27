//! The 256 KiB stack checker for nesting shapes (M3a-0b), for every M3
//! slice that builds a nesting form.
//!
//! A slice that builds a nesting shape (a FROM subquery, a JOIN chain, a
//! UNION chain, a CTE in a CTE, a window in a window) lists it as a
//! [`Shape`] in a [`Frame`] and calls [`check_frame`] from a test, with a
//! `#[test] fn stack_child() { stack::child_main() }` in the same test
//! binary. Every single shape and every pair of shapes (alternated, a
//! shape with itself as the single) is parsed at three repeat counts, each
//! in a child process (this test binary, running only `stack_child`, which
//! parses on a [`SMALL_STACK`] thread and drops the tree there):
//!
//! - **at max_depth**: the most repeats whose [`Shape::levels`] sum to at
//!   most `max_depth`. `Ok` or `RecursionLimit`; the checker does not
//!   predict which.
//! - **past max_depth**: one repeat more, so the levels sum past
//!   `max_depth`. `RecursionLimit`, or `Ok` only if the child measured the
//!   tree's height ([`tree_height`]) and it is at most `max_depth`. An `Ok`
//!   with a taller tree, or with no height, fails (report akuq8j item 2:
//!   M2e's `stack_mixes.rs` took any `Ok` here).
//! - **10^5 repeats**: `RecursionLimit`, for every single shape and every
//!   pair, unless the mix is declared flat ([`Shape::flat`] on every shape
//!   of it, or the mix named in `flat_mixes`). M2e's `stack_mixes.rs`
//!   asserted this for single shapes only (akuq8j item 2).
//!
//! Any other outcome (a crash, a panic, another error) fails. A shape that
//! wraps its slot in extra parentheses says so in its `levels` (report
//! akuq8j item 1: `position((...))` costs two levels, so 128 repeats reach
//! `max_depth`, not 256).
//!
//! The rule that decides a case is [`judge`]; its unit test feeds it a fake
//! `Ok` past `max_depth`.

use std::io::Write as _;

/// The stack of the child's parse thread.
pub const SMALL_STACK: usize = 256 * 1024;

/// The variable that makes [`child_main`] read one case from its stdin.
pub const STACK_CHILD: &str = "PG_PARSER_STACK_CHILD";

/// The repeat count of the third depth.
pub const HUGE: usize = 100_000;

/// One level of nesting: the text before and after the inner part.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub name: &'static str,
    pub open: &'static str,
    pub close: &'static str,
    /// The `max_depth` levels one repeat costs: each `enter()` it makes,
    /// extra parentheses around its slot included. At least 1.
    pub levels: usize,
    /// Whether 10^5 repeats are one flat node (a left-deep `AND`), so `Ok`.
    pub flat: bool,
}

/// Where the shapes nest: the statement around them (`{}` the nesting)
/// and the innermost text.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub outer: &'static str,
    pub base: &'static str,
}

/// `n` repeats of `shapes`, cycled from the outside in, around the frame's
/// base, in its outer statement. `nest_sql(f, &[neg, call], 3)` with the
/// frame `SELECT {}` around `a` is `SELECT - f(- a)`.
pub fn nest_sql(frame: &Frame, shapes: &[Shape], n: usize) -> String {
    assert!(!shapes.is_empty(), "no shape");
    let k = shapes.len();
    let mut inner = String::new();
    for i in 0..n {
        inner.push_str(shapes[i % k].open);
    }
    inner.push_str(frame.base);
    for i in (0..n).rev() {
        inner.push_str(shapes[i % k].close);
    }
    let (before, after) = frame
        .outer
        .split_once("{}")
        .unwrap_or_else(|| panic!("frame {:?} has no {{}}", frame.outer));
    format!("{before}{inner}{after}")
}

/// The three repeat counts of a mix: at `max_depth`, past it, and
/// [`HUGE`]. See the module doc.
pub fn repeats(shapes: &[Shape], max_depth: usize) -> [usize; 3] {
    let mut levels = 0;
    let mut n = 0;
    loop {
        let next = shapes[n % shapes.len()].levels;
        assert!(next >= 1, "{}: levels must be at least 1", shapes[0].name);
        if levels + next > max_depth {
            break;
        }
        levels += next;
        n += 1;
    }
    [n, n + 1, HUGE]
}

/// Every single shape and every pair, by index into the shape list.
pub fn mixes(count: usize) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    for i in 0..count {
        out.push(vec![i]);
    }
    for i in 0..count {
        for j in i + 1..count {
            out.push(vec![i, j]);
        }
    }
    out
}

/// The name of a mix: its shapes' names, joined by `,`.
pub fn mix_name(shapes: &[Shape]) -> String {
    shapes.iter().map(|s| s.name).collect::<Vec<_>>().join(",")
}

/// Which of the three repeat counts a case is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    AtMax,
    PastMax,
    Huge,
}

pub const DEPTHS: [Depth; 3] = [Depth::AtMax, Depth::PastMax, Depth::Huge];

/// Whether a child's outcome is allowed. See the module doc. `outcome` is
/// [`child_outcome`]'s text: `Ok height=<n>` or an error's `Debug`.
pub fn judge(depth: Depth, flat: bool, outcome: &str, max_depth: usize) -> Result<(), String> {
    let limit = outcome.starts_with(&format!("RecursionLimit {{ limit: {max_depth},"));
    let height = outcome
        .strip_prefix("Ok height=")
        .map(|h| h.parse::<usize>().map_err(|e| format!("{outcome}: {e}")))
        .transpose()?;
    if !limit && height.is_none() {
        return Err(format!(
            "{outcome} (want Ok with its height, or RecursionLimit)"
        ));
    }
    match (depth, height) {
        (Depth::PastMax, Some(h)) if h > max_depth => Err(format!(
            "Ok past max_depth with a tree {h} high (more than {max_depth})"
        )),
        (Depth::Huge, Some(_)) if !flat => Err(format!(
            "{outcome} at {HUGE} repeats (want RecursionLimit: the mix is not declared flat)"
        )),
        _ => Ok(()),
    }
}

/// The longest chain of nodes in a statement's tree, the statement node
/// (the `RawStmt`'s `stmt`) counted as 1. A node is one value
/// [`pg_parser::push_children`] visits; the walk uses its own stack, so a
/// deep tree never grows the thread's stack.
pub fn tree_height(result: &pg_parser::ParseResult) -> usize {
    use pg_parser::NodeRef;
    let mut deepest = 0;
    let mut work: Vec<(NodeRef<'_>, usize)> = Vec::new();
    for raw in &result.protobuf.stmts {
        let mut children = Vec::new();
        pg_parser::push_children(NodeRef::RawStmt(raw), &mut children);
        work.extend(children.into_iter().map(|c| (c, 1)));
    }
    let mut children = Vec::new();
    while let Some((node, depth)) = work.pop() {
        deepest = deepest.max(depth);
        pg_parser::push_children(node, &mut children);
        work.extend(children.drain(..).map(|c| (c, depth + 1)));
    }
    deepest
}

/// Parse `sql` on a [`SMALL_STACK`] thread, measure an `Ok` tree's height
/// there and drop it there: `Ok height=<n>` or the error's `Debug`.
pub fn child_outcome(sql: String) -> String {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(tree) => format!("Ok height={}", tree_height(&tree)),
            Err(e) => format!("{e:?}"),
        })
        .expect("spawn the small-stack thread")
        .join()
        .expect("the small-stack thread panicked")
}

/// The child side: with [`STACK_CHILD`] set, read the SQL from stdin,
/// parse it with [`child_outcome`] and print `OUTCOME <outcome>`. In a
/// normal test run (the variable unset) it does nothing. The calling test
/// binary wraps it in `#[test] fn stack_child()`.
pub fn child_main() {
    if std::env::var_os(STACK_CHILD).is_none() {
        return;
    }
    let mut sql = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut sql).expect("read the case");
    println!("OUTCOME {}", child_outcome(sql));
}

/// Parse `sql` in a child process (this test binary, running only the test
/// `child_test`, which calls [`child_main`]), so a stack overflow, which
/// aborts the process, fails the caller instead of the whole run.
pub fn outcome_in_child(child_test: &str, sql: &str) -> Result<String, String> {
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", child_test, "--nocapture", "--test-threads=1"])
        .env(STACK_CHILD, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run the child test");
    child
        .stdin
        .take()
        .expect("the child's stdin")
        .write_all(sql.as_bytes())
        .expect("write the case");
    let out = child.wait_with_output().expect("wait for the child");
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return Err(format!(
            "the child died ({}) on a {SMALL_STACK}-byte stack: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    stdout
        .lines()
        .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
        .map(str::to_owned)
        .ok_or_else(|| format!("no outcome in {stdout}"))
}

/// What [`check_frame`] saw: `Ok` and `RecursionLimit` per depth, and every
/// failing case.
#[derive(Debug, Default)]
pub struct Report {
    pub ok: [usize; 3],
    pub limited: [usize; 3],
    pub failures: Vec<String>,
}

/// Run every mix of `shapes` in `frame` at the three depths, each in a
/// child process, on up to 8 worker threads. `flat_mixes` names the mixes
/// ([`mix_name`]) declared flat beyond those whose shapes are all flat.
pub fn check_frame(
    child_test: &str,
    frame: &Frame,
    shapes: &[Shape],
    flat_mixes: &[&str],
) -> Report {
    let max = pg_parser::ParserOptions::default().max_depth;
    let mut cases: Vec<(String, Depth, bool, usize)> = Vec::new();
    for mix in mixes(shapes.len()) {
        let mix: Vec<Shape> = mix.iter().map(|&i| shapes[i]).collect();
        let name = mix_name(&mix);
        let flat = mix.iter().all(|s| s.flat) || flat_mixes.contains(&name.as_str());
        for (depth, n) in DEPTHS.into_iter().zip(repeats(&mix, max)) {
            cases.push((name.clone(), depth, flat, n));
        }
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<(usize, Result<String, String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((name, _, _, n)) = cases.get(i) else {
                            break out;
                        };
                        let mix: Vec<Shape> = name
                            .split(',')
                            .map(|m| {
                                *shapes
                                    .iter()
                                    .find(|s| s.name == m)
                                    .unwrap_or_else(|| panic!("shape {m}"))
                            })
                            .collect();
                        let sql = nest_sql(frame, &mix, *n);
                        out.push((i, outcome_in_child(child_test, &sql)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a stack worker panicked"))
            .collect()
    });
    assert_eq!(results.len(), cases.len(), "every case ran");
    let mut report = Report::default();
    for (i, result) in results {
        let (name, depth, flat, n) = &cases[i];
        let at = DEPTHS.iter().position(|d| d == depth).expect("depth");
        let verdict = result.and_then(|outcome| {
            judge(*depth, *flat, &outcome, max)?;
            Ok(outcome)
        });
        match verdict {
            Ok(outcome) if outcome.starts_with("Ok") => report.ok[at] += 1,
            Ok(_) => report.limited[at] += 1,
            Err(e) => report
                .failures
                .push(format!("{name} x{n} ({depth:?}): {e}")),
        }
    }
    report
}
