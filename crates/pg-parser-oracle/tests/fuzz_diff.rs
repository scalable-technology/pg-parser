//! Deterministic differential fuzzing and anti-DoS checks (`fuzz` module).
//!
//! The seed is fixed, so CI runs the same 5,008 cases every time. The other
//! tests walk adversarial families exhaustively: a NUL byte at every position,
//! every truncation of quotes, comments and escapes, every UTF-8 boundary of
//! multi-byte text, 64 KiB operator runs (pure only: the C reference is
//! quadratic there, report 0e9g93), and deep nesting parsed in a child process
//! on a 256 KiB stack, where an overflow fails one case instead of the run.

mod common;

use std::io::Write as _;
use std::time::{Duration, Instant};

use common::stack::{judge, tree_height, Depth, SMALL_STACK};
use pg_parser_oracle::fuzz::{
    aborts_oracle_plpgsql, campaign, check, parse_args, Bucket, Check, Generator, Mode, Options,
    Rng, DEFAULT_SEED,
};

/// Every check that takes arbitrary text. Deparse takes only accepted SELECT
/// and DML.
const TEXT_CHECKS: [Check; 7] = [
    Check::Scan,
    Check::SplitScanner,
    Check::SplitParser,
    Check::Parse,
    Check::Plpgsql,
    Check::Normalize,
    Check::Fingerprint,
];

/// Run `checks` on each input; return every failure, not only the first.
fn failures<'a>(inputs: impl IntoIterator<Item = &'a str>, checks: &[Check]) -> Vec<String> {
    let mut out = Vec::new();
    for sql in inputs {
        for &which in checks {
            if let Err(found) = check(which, sql) {
                out.push(found.to_string());
            }
        }
    }
    out
}

fn assert_clean(cases: usize, failed: &[String]) {
    assert!(
        failed.is_empty(),
        "{} of {cases} checks failed; first:\n{}",
        failed.len(),
        failed.first().map_or("", String::as_str)
    );
}

/// The campaign's coverage ratchet, per check: at least this many inputs both
/// accept and compare `Equal`, and at most this many are `Unsupported`.
/// Losing an accepted comparison to a gap or a mutual rejection fails the
/// run. When pg-parser gains coverage, tighten the
/// numbers to the new table. A corpus or generator change re-baselines them,
/// with the old and new table in the commit message.
const RATCHET: [(Check, u64, u64); 8] = [
    (Check::Scan, 515, 0),
    (Check::SplitScanner, 522, 0),
    (Check::SplitParser, 197, 35),
    (Check::Parse, 186, 22),
    (Check::Plpgsql, 181, 9),
    (Check::Deparse, 178, 0),
    (Check::Normalize, 206, 32),
    (Check::Fingerprint, 200, 34),
];

#[test]
fn five_thousand_differential_mutations() {
    let mut generator = Generator::from_repo_corpus(DEFAULT_SEED).expect("all four seed families");
    assert!(generator.seed_count() > 100, "{}", generator.seed_count());
    let start = Instant::now();
    let (stats, findings) = campaign(&mut generator, Mode::All, |s| s.inputs >= 5_008);
    let table = stats.table(start.elapsed());
    println!("{table}");
    assert!(findings.is_empty(), "{}", findings.report(DEFAULT_SEED));
    for (check, equal, unsupported) in RATCHET {
        let row = &stats.buckets[check as usize];
        let name = check.name();
        assert_eq!(row.iter().sum::<u64>(), 626, "{name}\n{table}");
        assert!(
            row[Bucket::Equal as usize] >= equal,
            "{name}: accepted-both equal fell below {equal}\n{table}"
        );
        assert!(
            row[Bucket::Unsupported as usize] <= unsupported,
            "{name}: unsupported rose above {unsupported}\n{table}"
        );
    }
}

#[test]
fn every_check_compares_real_input() {
    for which in Check::ALL {
        assert_eq!(
            check(which, "SELECT 1 + 2 AS x;").map_err(|f| f.to_string()),
            Ok(Bucket::Equal)
        );
    }
    assert_eq!(
        check(Check::Plpgsql, "DO $$ BEGIN NULL; END $$;").ok(),
        Some(Bucket::Equal)
    );
    // A mutual rejection is counted apart from an accepted comparison.
    for which in TEXT_CHECKS {
        assert_eq!(
            check(which, "SELECT 'x").ok(),
            Some(Bucket::Rejected),
            "{}",
            which.name()
        );
    }
    for which in [Check::SplitParser, Check::Parse, Check::Plpgsql] {
        assert_eq!(
            check(which, "SELECT FROM;").ok(),
            Some(Bucket::Rejected),
            "{}",
            which.name()
        );
    }
    assert_eq!(
        check(Check::SplitParser, "SELECT 1; SELECT 2").ok(),
        Some(Bucket::Equal)
    );
    assert_eq!(
        check(Check::Deparse, "SELECT FROM;").ok(),
        Some(Bucket::NotCandidate)
    );
    assert_eq!(
        check(Check::Deparse, "CREATE TABLE t (a int)").ok(),
        Some(Bucket::NotCandidate)
    );
}

/// Deparse round-trips DML as well as SELECT, each statement kind alone and
/// mixed in one input. A utility statement anywhere takes the input out of
/// scope.
#[test]
fn deparse_round_trips_dml() {
    for sql in [
        "INSERT INTO t (a, b) VALUES (1, 'x'), (2, NULL) RETURNING a",
        "INSERT INTO t SELECT 1 ON CONFLICT (a) DO UPDATE SET b = excluded.b WHERE t.a > 0",
        "UPDATE t SET a = a + 1 FROM u WHERE t.id = u.id RETURNING *",
        "DELETE FROM ONLY t AS x USING u WHERE x.id = u.id RETURNING x.id",
        "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET v = s.v \
         WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, 1)",
        "WITH d AS (DELETE FROM t RETURNING *) INSERT INTO log SELECT * FROM d",
        "SELECT 1; UPDATE t SET a = 2; DELETE FROM t",
    ] {
        assert_eq!(
            check(Check::Deparse, sql).map_err(|f| f.to_string()),
            Ok(Bucket::Equal),
            "{sql}"
        );
    }
    assert_eq!(
        check(Check::Deparse, "DELETE FROM t; CREATE TABLE t (a int)").ok(),
        Some(Bucket::NotCandidate)
    );
}

/// normalize and fingerprint: exact equality on accepted input, a compared
/// rejection on invalid input and on a NUL byte, and a clean campaign of each
/// mode alone that compares real accepted input.
#[test]
fn normalize_and_fingerprint_modes_compare() {
    for which in [Check::Normalize, Check::Fingerprint] {
        let name = which.name();
        for sql in [
            "SELECT * FROM t WHERE a = 1 AND b = 'x' AND c = $1",
            "INSERT INTO t VALUES (1, 'a') RETURNING id",
            "UPDATE t SET a = -1.5 WHERE b IN (1, 2, 3)",
            "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE",
            "SELECT 1; SELECT 'two' /* c */;",
        ] {
            assert_eq!(
                check(which, sql).map_err(|f| f.to_string()),
                Ok(Bucket::Equal),
                "{name}: {sql}"
            );
        }
        for sql in ["SELECT FROM;", "SELECT 'x", "SELECT 1\0"] {
            assert_eq!(
                check(which, sql).ok(),
                Some(Bucket::Rejected),
                "{name}: {sql:?}"
            );
        }
        let mode = Mode::from_name(name).expect("a mode per check");
        assert_eq!(mode.checks(), [which]);
        let mut generator = Generator::from_repo_corpus(DEFAULT_SEED).expect("corpus");
        let (stats, findings) = campaign(&mut generator, mode, |s| s.inputs >= 400);
        assert!(findings.is_empty(), "{}", findings.report(DEFAULT_SEED));
        let row = &stats.buckets[which as usize];
        assert_eq!(row.iter().sum::<u64>(), 400, "{name}");
        assert!(row[Bucket::Equal as usize] >= 100, "{name}: {row:?}");
    }
}

/// The oracle refuses a NUL as a conversion error, not a parse verdict; the
/// parse check must read it as the rejection it is and still compare.
#[test]
fn nul_rejection_is_a_compared_verdict() {
    for which in [Check::Parse, Check::SplitParser] {
        assert_eq!(check(which, "SELECT 1\0").ok(), Some(Bucket::Rejected));
    }
    assert!(pg_parser::parse("SELECT 1\0").is_err());
    assert_eq!(
        check(Check::Deparse, "SELECT 1\0").ok(),
        Some(Bucket::NotCandidate)
    );
}

/// A NUL byte at every character boundary of statements that cover each
/// lexical context. pg-parser must reject every one on every entry point,
/// exactly as the reference does.
#[test]
fn nul_bytes_in_every_context() {
    let contexts = [
        "SELECT 'str', E'esc\\n', U&'d\\0061t', B'101', X'1F', 1.5e3 FROM t",
        "SELECT \"quoted id\", U&\"d\\0061t\" -- line comment\nFROM t /* block /* nested */ */",
        "SELECT $tag$ dollar é $tag$, $$ plain $$, $1 + 2 >= 3 :: int",
        "SELECT 1; SELECT 2;",
        "DO $$ BEGIN RAISE NOTICE 'x'; END $$",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
    ];
    let mut cases = Vec::new();
    for sql in contexts {
        for (i, _) in sql.char_indices().chain([(sql.len(), ' ')]) {
            cases.push(format!("{}\0{}", &sql[..i], &sql[i..]));
        }
    }
    for sql in &cases {
        assert!(pg_parser::scan(sql).is_err(), "scan accepted {sql:?}");
        assert!(
            pg_parser::split_with_scanner(sql).is_err(),
            "split accepted {sql:?}"
        );
        assert!(
            pg_parser::split_with_parser(sql).is_err(),
            "split_with_parser accepted {sql:?}"
        );
        assert!(pg_parser::parse(sql).is_err(), "parse accepted {sql:?}");
        assert!(
            pg_parser::parse_plpgsql_json(sql).is_err(),
            "plpgsql accepted {sql:?}"
        );
    }
    let failed = failures(cases.iter().map(String::as_str), &TEXT_CHECKS);
    println!("nul_bytes_in_every_context: {} inputs", cases.len());
    assert_clean(cases.len() * TEXT_CHECKS.len(), &failed);
}

/// Every prefix of statements full of quotes, escapes, comments and dollar
/// quotes: each truncation leaves one of them unterminated or malformed.
#[test]
fn truncated_quotes_comments_and_escapes() {
    let statements = [
        "SELECT E'a\\'b\\x41\\101\\u00e9\\U0001F980', U&'d!0061t' UESCAPE '!', 'it''s'",
        "SELECT U&\"d\\0061t\", \"a\"\"b\", B'1010', X'DEADbeef', 0x1F, 0o17, 0b101, 1_000",
        "SELECT /* a /* b */ c */ 1 -- tail\n, $q$ x $ y $q$, $$ é $$",
        "SELECT 1.5e-3, .5, 5., 1e+, 1::int[], a[1:2], $1, :x",
        "DO $b$ BEGIN RAISE NOTICE 'é %', 1; EXCEPTION WHEN OTHERS THEN NULL; END $b$",
    ];
    let cases: Vec<&str> = statements
        .iter()
        .flat_map(|sql| sql.char_indices().map(|(i, _)| &sql[..i]).chain([*sql]))
        .collect();
    let failed = failures(cases.iter().copied(), &TEXT_CHECKS);
    println!(
        "truncated_quotes_comments_and_escapes: {} inputs",
        cases.len()
    );
    assert_clean(cases.len() * TEXT_CHECKS.len(), &failed);
}

/// Multi-byte UTF-8 in every lexical slot, cut at every character boundary
/// (prefixes and suffixes), so every token edge meets a multi-byte character.
#[test]
fn utf8_boundary_slicing() {
    let statements = [
        "SELECT é中🦀, 'é中🦀', \"é中🦀\", $é$ 🦀 $é$, E'\\u00e9🦀' /* 🦀 */ -- é\n",
        "SELECT a\u{0080}b, U&'\\00e9' UESCAPE '\\', x\u{2028}+ 1, 1🦀",
    ];
    let cases: Vec<&str> = statements
        .iter()
        .flat_map(|sql| {
            sql.char_indices()
                .flat_map(|(i, _)| [&sql[..i], &sql[i..]])
                .chain([*sql])
        })
        .collect();
    let failed = failures(cases.iter().copied(), &TEXT_CHECKS);
    println!("utf8_boundary_slicing: {} inputs", cases.len());
    assert_clean(cases.len() * TEXT_CHECKS.len(), &failed);
}

const OPERATOR_RUNS: [&str; 7] = ["+", "*", "<", "~", "+*", "@-", "<>="];

fn operator_run(unit: &str, bytes: usize) -> String {
    format!("SELECT 1 {} 1", unit.repeat(bytes / unit.len()))
}

/// Operator runs at 1 KiB match the reference on every check. Longer runs go
/// to pg-parser only.
#[test]
fn operator_runs_match_the_oracle() {
    let cases: Vec<String> = OPERATOR_RUNS
        .iter()
        .flat_map(|unit| [1, 2, 3, 63, 64, 1024].map(|n| operator_run(unit, n * unit.len())))
        .collect();
    let failed = failures(cases.iter().map(String::as_str), &TEXT_CHECKS);
    assert_clean(cases.len() * TEXT_CHECKS.len(), &failed);
}

/// The fastest of five runs of `f`.
fn fastest(f: impl Fn()) -> Duration {
    (0..5)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .min()
        .expect("five runs")
}

/// Operator runs of 64 KiB and more scan in linear time. PostgreSQL's
/// operator scan strips a trailing `+`/`-` and rescans, which is quadratic
/// (report 0e9g93), so the runs hold `+` or `-`. 4x the input must cost well
/// under 16x (quadratic) the time. Both sizes are past the allocator's
/// step near 64 KiB, so the ratio measures the scan, not the step. The other
/// entry points lex the same way; each must still finish on 512 KiB.
#[test]
fn long_operator_runs_take_linear_time() {
    for unit in ["+", "+*", "@-"] {
        let small = operator_run(unit, 128 * 1024);
        let large = operator_run(unit, 512 * 1024);
        let small_time = fastest(|| drop(pg_parser::scan(&small)));
        let large_time = fastest(|| drop(pg_parser::scan(&large)));
        println!("scan of operator run {unit:?}: 128 KiB {small_time:?}, 512 KiB {large_time:?}");
        assert!(
            large_time <= small_time * 12 + Duration::from_millis(50),
            "{unit:?}: 128 KiB took {small_time:?}, 512 KiB took {large_time:?}"
        );
        // Verdicts are compared with the oracle at 1 KiB
        // (`operator_runs_match_the_oracle`); here each must only finish.
        let rest = fastest(|| {
            drop(pg_parser::split_with_scanner(&large));
            drop(pg_parser::split_with_parser(&large));
            drop(pg_parser::parse(&large));
            drop(pg_parser::parse_plpgsql_json(&large));
        });
        println!("  split, parse and plpgsql of 512 KiB: {rest:?}");
    }
}

/// The variable that makes [`fuzz_stack_child`] read one case from stdin.
const CHILD: &str = "PG_PARSER_FUZZ_STACK_CHILD";

/// The child side: run every pure entry point on a [`SMALL_STACK`] thread,
/// dropping each result there, and print one outcome line. Does nothing in a
/// normal test run.
#[test]
fn fuzz_stack_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let mut sql = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut sql).expect("read the case");
    let outcome = std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(move || {
            let parse = match pg_parser::parse(&sql) {
                Ok(tree) => format!("Ok height={}", tree_height(&tree)),
                Err(e) => format!("{e:?}"),
            };
            let plpgsql = match pg_parser::parse_plpgsql_json(&sql) {
                Ok(_) => "Ok".to_owned(),
                Err(e) => format!("{e:?}"),
            };
            let _ = pg_parser::scan(&sql);
            let _ = pg_parser::split_with_scanner(&sql);
            let _ = pg_parser::split_with_parser(&sql);
            format!("{parse}\t{plpgsql}")
        })
        .expect("spawn the small-stack thread")
        .join()
        .expect("the small-stack thread panicked");
    println!("OUTCOME {outcome}");
}

/// `(parse, plpgsql)` outcomes of `sql` from a child process.
fn in_child(sql: &str) -> Result<(String, String), String> {
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "fuzz_stack_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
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
    if !out.status.success() {
        return Err(format!(
            "the child died ({}) on a {SMALL_STACK}-byte stack: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
        .and_then(|line| line.split_once('\t'))
        .map(|(parse, plpgsql)| (parse.to_owned(), plpgsql.to_owned()))
        .ok_or_else(|| format!("no outcome in {stdout}"))
}

/// One nesting level: the text before and after the inner part.
const NESTS: [(&str, &str); 9] = [
    ("(", ")"),
    ("CAST(", " AS int)"),
    ("(SELECT ", ")"),
    ("ARRAY[", "]"),
    ("f(", ")"),
    ("- ", ""),
    ("NOT ", ""),
    ("CASE WHEN true THEN ", " END"),
    ("1 IN (", ")"),
];

/// `n` levels, `pick(i)` choosing level `i`'s shape, around `1`.
fn nest(n: usize, mut pick: impl FnMut(usize) -> usize) -> String {
    let picks: Vec<usize> = (0..n).map(&mut pick).collect();
    let mut sql = String::from("SELECT ");
    for &p in &picks {
        sql.push_str(NESTS[p].0);
    }
    sql.push('1');
    for &p in picks.iter().rev() {
        sql.push_str(NESTS[p].1);
    }
    sql
}

/// Every nesting shape, alone and in seeded random mixes, plus CTE, binary
/// `+` chain and PL/pgSQL block nesting, past `max_depth` (300 levels) and at
/// 10^4 levels, each in its own child on a 256 KiB stack. No child may crash;
/// SQL past `max_depth` must hit `RecursionLimit` or be an `Ok` tree no
/// taller than `max_depth` ([`judge`]); deep PL/pgSQL must be rejected.
#[test]
fn deep_nesting_fails_closed_on_a_small_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let mut sql_cases: Vec<(Depth, String)> = Vec::new();
    let mut rng = Rng::new(DEFAULT_SEED);
    for (depth, n) in [(Depth::PastMax, 300), (Depth::Huge, 10_000)] {
        for shape in 0..NESTS.len() {
            sql_cases.push((depth, nest(n, |_| shape)));
        }
        for _ in 0..4 {
            sql_cases.push((depth, nest(n, |_| rng.index(NESTS.len()))));
        }
        sql_cases.push((depth, format!("SELECT a{}", " + a".repeat(n))));
        sql_cases.push((
            depth,
            format!(
                "{}SELECT 1{}",
                "WITH q AS (".repeat(n),
                ") SELECT * FROM q".repeat(n)
            ),
        ));
    }
    let plpgsql_cases: Vec<String> = [300, 10_000]
        .into_iter()
        .flat_map(|n| {
            [
                format!(
                    "DO $$ BEGIN {}NULL; {}END $$",
                    "BEGIN ".repeat(n),
                    "EXCEPTION WHEN OTHERS THEN NULL; END; ".repeat(n)
                ),
                format!(
                    "DO $$ BEGIN {}NULL; {}END $$",
                    "IF true THEN ".repeat(n),
                    "END IF; ".repeat(n)
                ),
            ]
        })
        .collect();

    let cases: Vec<(Option<Depth>, &str)> = sql_cases
        .iter()
        .map(|(depth, sql)| (Some(*depth), sql.as_str()))
        .chain(plpgsql_cases.iter().map(|sql| (None, sql.as_str())))
        .collect();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(depth, sql)) = cases.get(i) else {
                            break out;
                        };
                        let head: String = sql.chars().take(48).collect();
                        let verdict = in_child(sql).and_then(|(parse, plpgsql)| match depth {
                            Some(depth) => judge(depth, false, &parse, max),
                            None if plpgsql.starts_with("Ok") => {
                                Err(format!("deep PL/pgSQL accepted: {plpgsql}"))
                            }
                            None => Ok(()),
                        });
                        if let Err(e) = verdict {
                            out.push(format!("case {i} ({} bytes) {head:?}...: {e}", sql.len()));
                        }
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a stack worker panicked"))
            .collect()
    });
    println!(
        "deep_nesting_fails_closed_on_a_small_stack: {} children",
        cases.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The reference aborts the process on these (reports lnm1hs and ch02y1: a
/// `DO` with no source string). The guard must see each one, and only these,
/// so the fuzzer never sends them.
#[test]
fn oracle_abort_guard_is_exact() {
    for sql in [
        "CREATE FUNCTION f() RETURNS int",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql RETURN 1",
        "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1; END",
        "CREATE PROCEDURE p() LANGUAGE plpgsql",
        "SELECT 1; CREATE PROCEDURE p()",
        "DO LANGUAGE plpgsql",
        "DO LANGUAGE sql",
        "SELECT 1; DO LANGUAGE plpgsql;",
    ] {
        assert!(aborts_oracle_plpgsql(sql), "{sql}");
        // Reaching the next line proves the oracle was not called.
        assert_eq!(
            check(Check::Plpgsql, sql).ok(),
            Some(Bucket::OracleAbort),
            "{sql}"
        );
    }
    for sql in [
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS 'BEGIN RETURN 1; END'",
        "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql",
        "DO 'BEGIN END'",
        "DO LANGUAGE plpgsql 'BEGIN END'",
        "DO $$ BEGIN NULL; END $$ LANGUAGE plpgsql",
        "DO",
        "CREATE FUNCTION",
        "SELECT 1",
    ] {
        assert!(!aborts_oracle_plpgsql(sql), "{sql}");
    }
}

/// `- - ... - 1` (report jtlkpl): PG17's `doNegate` folds every minus into
/// the constant, so the tree is 3 Nodes deep; pg-parser opens one level per
/// `SIGNS_PER_LEVEL` minus and returns the same tree, past `max_depth`
/// minus and in the mixed `- ... 1 */ - ... 1` run. 4096 minus are 256
/// levels; one more is `Depth`, proven by the minus levels
/// ([`pg_parser_oracle::fuzz::minus_levels`]), which this pins to the
/// parser's own constant.
#[test]
fn unary_minus_runs_fold_like_do_negate() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let per = pg_parser_oracle::fuzz::SIGNS_PER_LEVEL;
    let minus = |n: usize| "- ".repeat(n);
    for sql in [
        format!("SELECT {}1", minus(max + 1)),
        format!("SELECT {}1", minus(300)),
        format!("SELECT {}1.5", minus(301)),
        format!("SELECT 1 {}1", minus(300)),
        format!("SELECT {}1 */ {}1", minus(300), minus(300)),
        format!("SELECT {}1 * {}2 AS x", minus(1000), minus(999)),
        format!("SELECT - /* c */ {}1", minus(300)),
        format!("SELECT {}1", minus(max * per)),
    ] {
        let head: String = sql.chars().take(40).collect();
        assert!(pg_parser::parse(&sql).is_ok(), "{head}");
        for which in TEXT_CHECKS {
            assert_eq!(
                check(which, &sql).map_err(|f| f.to_string()),
                Ok(Bucket::Equal),
                "{} {head}",
                which.name()
            );
        }
    }
    let past = format!("SELECT {}1", minus(max * per + 1));
    assert!(pg_query::parse(&past).is_ok());
    assert_eq!(
        pg_parser::parse(&past).err(),
        Some(pg_parser::Error::RecursionLimit {
            limit: max,
            offset: 7 + 2 * max * per
        })
    );
    assert_eq!(pg_parser_oracle::fuzz::minus_levels(&past), max + 1);
    for which in [Check::Parse, Check::Normalize, Check::Fingerprint] {
        assert_eq!(
            check(which, &past).ok(),
            Some(Bucket::Depth),
            "{}",
            which.name()
        );
    }
}

/// Report afcwg8: 256 brackets use every level, so one operator inside them
/// is RecursionLimit though PG17 accepts the 4-Node tree. Brackets plus tree
/// depth past `max_depth` prove that `Depth`, on every check that reaches
/// parse; with no operator, or with one bracket fewer, it parses `Equal`.
#[test]
fn bracket_bound_around_an_operator_is_depth() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let wrap = |n: usize, inner: &str| format!("SELECT {}{inner}{}", "(".repeat(n), ")".repeat(n));
    // A binary operator opens no level; one over a prefix operator does.
    for inner in ["~1", "-1", "- - 1", "NOT true", "1 */ ~1"] {
        let sql = wrap(max, inner);
        assert!(pg_query::parse(&sql).is_ok(), "{inner}");
        assert!(
            matches!(
                pg_parser::parse(&sql),
                Err(pg_parser::Error::RecursionLimit { .. })
            ),
            "{inner}"
        );
        for which in [
            Check::Parse,
            Check::SplitParser,
            Check::Normalize,
            Check::Fingerprint,
        ] {
            assert_eq!(
                check(which, &sql).map_err(|f| f.to_string()),
                Ok(Bucket::Depth),
                "{} {inner}",
                which.name()
            );
        }
        assert_eq!(
            check(Check::Parse, &wrap(max - 1, inner)).ok(),
            Some(Bucket::Equal)
        );
    }
    for inner in ["1", "1 */ 1"] {
        assert_eq!(
            check(Check::Parse, &wrap(max, inner)).ok(),
            Some(Bucket::Equal)
        );
    }
    // 256 brackets split by a binary `*/`, a prefix `~` innermost.
    let half = max / 2;
    let split = format!(
        "SELECT {}1 */ {}~1{}",
        "(".repeat(half),
        "(".repeat(half),
        ")".repeat(max)
    );
    assert_eq!(check(Check::Parse, &split).ok(), Some(Bucket::Depth));
}

/// The depth rule needs all three terms. Here unbounded pg-parser returns
/// the oracle's exact tree, yet pg-parser stops at `max_depth`: 250
/// brackets and an 8-level minus run are 258 levels, and brackets plus tree
/// alone are not past 256. With the minus levels the sum proves it `Depth`.
#[test]
fn depth_evidence_sums_brackets_tree_and_minus_levels() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let per = pg_parser_oracle::fuzz::SIGNS_PER_LEVEL;
    let sql = format!(
        "SELECT {}{}1{}",
        "(".repeat(250),
        "- ".repeat(8 * per),
        ")".repeat(250)
    );
    let brackets = pg_parser_oracle::bracket_depth(&sql).unwrap();
    let oracle = pg_query::parse(&sql).expect("oracle").protobuf;
    let nodes = pg_parser_oracle::node_depth(&oracle).unwrap();
    assert!(brackets + nodes <= max, "{brackets} + {nodes}");
    assert!(brackets + nodes + pg_parser_oracle::fuzz::minus_levels(&sql) > max);
    assert!(matches!(
        pg_parser::parse(&sql),
        Err(pg_parser::Error::RecursionLimit { .. })
    ));
    let unbounded = pg_parser::ParserOptions { max_depth: 1 << 16 };
    let unbounded = pg_parser::parser::parse_with_options(&sql, unbounded).expect("unbounded");
    pg_parser_oracle::compare_trees(&unbounded.protobuf, &oracle).expect("same tree");
    assert_eq!(check(Check::Parse, &sql).ok(), Some(Bucket::Depth));
}

/// A RecursionLimit on a shallow tree with few brackets is a `Mismatch`,
/// tested directly through both `classify` and `fuzz::depth_evidence` (and
/// confirming that flat sibling minus signs never sum past `max_depth`).
#[test]
fn premature_depth_limit_is_a_mismatch() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let flat_siblings = format!(
        "SELECT {}",
        std::iter::repeat_n("-1", max + 1)
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(pg_parser_oracle::fuzz::minus_levels(&flat_siblings), 1);
    for sql in [
        "SELECT 1 + 1",
        "SELECT (((~1)))",
        "SELECT - - - 1",
        flat_siblings.as_str(),
    ] {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let bounded = pg_parser::ParserOptions { max_depth: 0 };
        let pure = pg_parser::parser::parse_with_options(sql, bounded).map(|r| r.protobuf);
        assert!(
            matches!(pure, Err(pg_parser::Error::RecursionLimit { limit: 0, .. })),
            "{sql}: {pure:?}"
        );
        let outcome = pg_parser_oracle::classify(sql, &oracle, &pure);
        assert!(
            matches!(&outcome, pg_parser_oracle::Outcome::Mismatch(_)),
            "{sql}: {outcome:?}"
        );
        let err = pg_parser_oracle::fuzz::depth_evidence(
            sql,
            &oracle,
            "simulated premature depth limit".to_owned(),
        )
        .expect_err("depth_evidence must reject shallow trees as Mismatch");
        assert_eq!(err.bucket, Bucket::Mismatch, "{sql}: {err:?}");
    }
}

/// A depth limit on invalid input, which brackets alone cannot prove deep
/// (each `(SELECT` costs two levels), is `Depth` only because pg-parser,
/// unbounded, rejects it too.
#[test]
fn depth_on_rejected_input_needs_an_unbounded_rejection() {
    let truncated = format!("SELECT {}1", "(SELECT ".repeat(200));
    assert!(pg_parser_oracle::bracket_depth(&truncated).unwrap() < 256);
    assert_eq!(check(Check::Parse, &truncated).ok(), Some(Bucket::Depth));
}

/// The minus runs and the afcwg8 shapes on a 256 KiB stack, each in its
/// own child: a run waits on the heap, so 4096 minus parse to a 2-Node
/// statement and 10^5 stop at the bound, never overflow.
#[test]
fn minus_runs_and_bracket_bound_fit_a_small_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let per = pg_parser_oracle::fuzz::SIGNS_PER_LEVEL;
    let minus = |n: usize| format!("SELECT {}1", "- ".repeat(n));
    let wrap = |n: usize, inner: &str| format!("SELECT {}{inner}{}", "(".repeat(n), ")".repeat(n));
    let mixed = format!(
        "SELECT {}{}1{}",
        "(".repeat(max - 1),
        "- ".repeat(per),
        ")".repeat(max - 1)
    );
    for (sql, ok) in [
        (minus(max * per), true),
        (mixed, true),
        (wrap(max - 1, "~1"), true),
        (minus(max * per + 1), false),
        (minus(100_000), false),
        (wrap(max, "~1"), false),
        (wrap(10_000, "- - 1"), false),
    ] {
        let head: String = sql.chars().take(40).collect();
        let (parse, _) = in_child(&sql).unwrap_or_else(|e| panic!("{head}: {e}"));
        if ok {
            assert!(parse.starts_with("Ok"), "{head}: {parse}");
        } else {
            assert!(
                parse.starts_with(&format!("RecursionLimit {{ limit: {max},")),
                "{head}: {parse}"
            );
        }
    }
}

#[test]
fn cli_options() {
    let args = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        parse_args(&args("--seconds 3 --mode split --seed 7")),
        Ok(Options {
            seconds: 3,
            seed: 7,
            mode: Mode::Split
        })
    );
    assert_eq!(
        parse_args(&args("--seconds 1")).map(|o| o.seed),
        Ok(DEFAULT_SEED)
    );
    assert_eq!(
        parse_args(&args("--seconds 1")).map(|o| o.mode),
        Ok(Mode::All)
    );
    for (name, mode) in [
        ("normalize", Mode::Normalize),
        ("fingerprint", Mode::Fingerprint),
    ] {
        let parsed = parse_args(&args(&format!("--seconds 1 --mode {name}")));
        assert_eq!(parsed.map(|o| o.mode), Ok(mode));
    }
    for which in [Check::Normalize, Check::Fingerprint, Check::Deparse] {
        assert!(Mode::All.checks().contains(&which), "{}", which.name());
    }
    for bad in [
        "",
        "--seconds 0",
        "--seconds",
        "--seconds 1 --seconds 2",
        "--seconds 1 --mode bogus",
        "--seconds 1 --seed -1",
        "--seconds 1 --bogus 1",
    ] {
        assert!(parse_args(&args(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn cli_fuzz_runs_and_rejects_bad_options() {
    let bin = env!("CARGO_BIN_EXE_pg-parser-oracle");
    let out = std::process::Command::new(bin)
        .args(["fuzz", "--seconds", "1", "--mode", "split", "--seed", "1"])
        .output()
        .expect("run the CLI");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.starts_with("fuzz total="), "{stdout}");
    assert!(stdout.contains("split-parser total="), "{stdout}");
    let bad = std::process::Command::new(bin)
        .args(["fuzz", "--seconds", "0"])
        .output()
        .expect("run the CLI");
    assert_eq!(bad.status.code(), Some(2));
}
