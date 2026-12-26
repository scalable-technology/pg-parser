//! `check --mode parse` prints one count per bucket, and `--baseline` holds
//! the unsupported count to the committed number exactly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh directory under the cargo target tmpdir, unique to one test.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli_parse_{name}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear scratch dir");
    }
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// A corpus of two files: two statements outside the seed grammar
/// (unsupported: WINDOW is M3c-3; M2d-2 built the `||` they used before,
/// M3a-2 the FROM clause, M3a-3 the join) and a lexer error that both
/// parsers reject (equal).
fn corpus(name: &str) -> PathBuf {
    let dir = scratch_dir(name);
    let sql = dir.join("sql");
    fs::create_dir_all(&sql).expect("create corpus dir");
    fs::write(
        sql.join("two.sql"),
        "SELECT 'a' FROM t WINDOW w AS ();\n-- c\nSELECT 'b' FROM t WINDOW w AS ();\n",
    )
    .expect("write");
    fs::write(sql.join("bad.sql"), "SELECT 'unterminated").expect("write");
    dir
}

fn run(args: &[&str], paths: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pg-parser-oracle"))
        .args(["check", "--mode", "parse"])
        .args(args)
        .args(paths)
        .output()
        .expect("spawn pg-parser-oracle")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const SUMMARY: &str = "oracle[parse]: equal=1 unsupported=2 mismatch=0 fail-open=0 depth=0 oracle-error=0 (3 units, 2 files, 0 skipped records)";

#[test]
fn parse_mode_prints_every_bucket() {
    let dir = corpus("buckets");
    let out = run(&[], &[&dir.join("sql")]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert!(text(&out.stdout).contains(SUMMARY), "{}", text(&out.stdout));
}

#[test]
fn matching_baseline_exits_0() {
    let dir = corpus("baseline_ok");
    let baseline = dir.join("parse-unsupported.txt");
    fs::write(&baseline, "2\n").expect("write baseline");
    let out = run(
        &["--baseline", baseline.to_str().expect("utf8")],
        &[&dir.join("sql")],
    );
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert!(text(&out.stdout).contains(SUMMARY), "{}", text(&out.stdout));
}

/// Exact match both ways: a count above the baseline (a regression) and one
/// below it (progress not recorded) both fail and name the file to update.
#[test]
fn wrong_baseline_exits_1_and_names_the_file() {
    for wrong in ["1", "3"] {
        let dir = corpus(&format!("baseline_{wrong}"));
        let baseline = dir.join("parse-unsupported.txt");
        fs::write(&baseline, wrong).expect("write baseline");
        let out = run(
            &["--baseline", baseline.to_str().expect("utf8")],
            &[&dir.join("sql")],
        );
        let err = text(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(1),
            "baseline {wrong}: stderr: {err}"
        );
        assert!(
            err.contains(&format!(
                "unsupported=2 but baseline={wrong}: update {}",
                baseline.display()
            )),
            "baseline {wrong}: {err}"
        );
    }
}

#[test]
fn unreadable_or_malformed_baseline_exits_1() {
    let dir = corpus("baseline_bad");
    let missing = dir.join("missing.txt");
    let garbage = dir.join("garbage.txt");
    fs::write(&garbage, "two").expect("write baseline");
    for baseline in [&missing, &garbage] {
        let out = run(
            &["--baseline", baseline.to_str().expect("utf8")],
            &[&dir.join("sql")],
        );
        let err = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "stderr: {err}");
        assert!(err.contains(&baseline.display().to_string()), "{err}");
    }
}

/// 300 nested parens: the oracle accepts a shallow tree, pg-parser stops at
/// its depth bound, and the unit lands in `depth`, which does not fail the run.
#[test]
fn deep_parens_are_the_depth_bucket() {
    let dir = scratch_dir("depth");
    let deep = format!("SELECT {}1{};\n", "(".repeat(300), ")".repeat(300));
    fs::write(dir.join("deep.sql"), deep).expect("write");
    let out = run(&[], &[&dir]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains(
            "oracle[parse]: equal=0 unsupported=0 mismatch=0 fail-open=0 depth=1 oracle-error=0 (1 units, 1 files, 0 skipped records)"
        ),
        "{}",
        text(&out.stdout)
    );
}

/// The committed baseline matches the committed corpus (CI runs the same).
#[test]
fn committed_baseline_matches_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let baseline = root.join("corpus/parse-unsupported.txt");
    let out = run(
        &["--baseline", baseline.to_str().expect("utf8")],
        &[&root.join("corpus")],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// A failing bucket fails the run end to end, not only in `classify`. A NUL
/// byte makes pg_query fail without a PostgreSQL verdict, so the unit is
/// oracle-error; until the grammar can reach mismatch or fail-open through
/// the CLI, this is the bucket that proves the exit wiring.
#[test]
fn a_failing_bucket_exits_1_and_names_the_unit() {
    let dir = scratch_dir("failing_bucket");
    let file = dir.join("nul.sql");
    fs::write(&file, b"SELECT 1\0;").expect("write");
    let out = run(&[], &[&dir]);
    assert_eq!(out.status.code(), Some(1), "stdout: {}", text(&out.stdout));
    let all = format!("{}{}", text(&out.stdout), text(&out.stderr));
    assert!(all.contains("oracle-error=1"), "{all}");
    assert!(all.contains("ERR [parse] oracle-error"), "{all}");
    assert!(all.contains("nul.sql"), "{all}");
}
