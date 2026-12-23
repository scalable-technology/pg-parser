//! The `check` runner's N/N count is the evidence every parity claim rests on,
//! so a path that names nothing must fail loudly instead of printing `0/0`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run_check(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pg-parser-oracle"))
        .args(["check", "--mode", "scan"])
        .arg(path)
        .output()
        .expect("spawn pg-parser-oracle")
}

/// A fresh directory under the cargo target tmpdir, unique to one test.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli_paths_{name}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear scratch dir");
    }
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn nonexistent_path_fails_and_names_the_path() {
    let missing = scratch_dir("missing").join("no_such_corpus");
    assert!(!missing.exists());

    let out = run_check(&missing);
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "stderr: {err}");
    assert!(
        err.contains(&missing.display().to_string()),
        "stderr must name the path: {err}"
    );
}

#[test]
fn empty_dir_fails_and_names_the_path() {
    let empty = scratch_dir("empty");

    let out = run_check(&empty);
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "stderr: {err}");
    assert!(
        err.contains(&empty.display().to_string()),
        "stderr must name the path: {err}"
    );
}

#[test]
fn dir_without_sql_files_fails_and_names_the_path() {
    let dir = scratch_dir("no_sql");
    fs::write(dir.join("README.txt"), "not sql").expect("write non-sql file");

    let out = run_check(&dir);
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "stderr: {err}");
    assert!(
        err.contains(&dir.display().to_string()),
        "stderr must name the path: {err}"
    );
}

#[test]
fn one_bad_path_among_good_ones_still_fails() {
    let dir = scratch_dir("mixed");
    let good = dir.join("one.sql");
    fs::write(&good, "SELECT 1;").expect("write sql file");
    let missing = dir.join("typo.sql");

    let out = Command::new(env!("CARGO_BIN_EXE_pg-parser-oracle"))
        .args(["check", "--mode", "scan"])
        .arg(&good)
        .arg(&missing)
        .output()
        .expect("spawn pg-parser-oracle");
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "stderr: {err}");
    assert!(
        err.contains(&missing.display().to_string()),
        "stderr must name the path: {err}"
    );
}

#[test]
fn real_file_passes_with_a_nonzero_count() {
    let dir = scratch_dir("real");
    let file = dir.join("one.sql");
    fs::write(&file, "SELECT 1;").expect("write sql file");

    let out = run_check(&file);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(
        stdout.contains("oracle[scan]: 1/1 blocks passed (1 files"),
        "stdout: {stdout}"
    );
}

#[test]
fn slt_file_with_no_records_fails() {
    let dir = scratch_dir("empty_slt");
    let file = dir.join("empty.slt");
    fs::write(&file, "# only a comment\n").expect("write slt file");

    let out = run_check(&file);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("0/0 blocks"), "stdout: {stdout}");
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
}
