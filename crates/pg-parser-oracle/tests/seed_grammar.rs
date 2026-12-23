//! M2a-8 seed grammar against the oracle: `SELECT` of small decimal integers
//! and bare names, with aliases, over one or many statements.
//!
//! `check --mode parse` parses each statement of a corpus file on its own, so
//! it never sees `stmt_location` / `stmt_len` of a second statement. These
//! tests parse whole multi-statement inputs, and assert that each negative is
//! rejected as `Error::Syntax`, not only as Unsupported.

use std::fs;
use std::path::{Path, PathBuf};

use pg_parser_oracle::diff_parse;

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// Both parsers accept `sql` with exactly equal trees, and pg-parser's tree
/// has `stmts` statements (so an empty tree cannot pass by accident).
fn assert_equal_tree(sql: &str, stmts: usize) {
    let d = diff_parse(sql);
    assert!(
        d.oracle_ok && d.pure_ok && d.matched,
        "{sql:?}: oracle_ok={} pure_ok={} matched={}: {:?}",
        d.oracle_ok,
        d.pure_ok,
        d.matched,
        d.detail
    );
    let tree = pg_parser::parse(sql).expect("pg_parser accepted above");
    assert_eq!(tree.stmts.len(), stmts, "{sql:?}");
}

/// The whole seed corpus file parsed as ONE input: every statement's
/// `stmt_location` and `stmt_len` is compared, not only each statement alone.
#[test]
fn seed_corpus_as_one_input_is_equal() {
    let path = corpus("sql/m2/seed.sql");
    let sql = fs::read_to_string(&path).expect("read seed.sql");
    let oracle = pg_query::parse(&sql).expect("oracle accepts seed.sql");
    assert!(oracle.protobuf.stmts.len() >= 30, "seed.sql is dense");
    assert_equal_tree(&sql, oracle.protobuf.stmts.len());
}

/// stmt_location and stmt_len across statements, empty statements, comments
/// and whitespace, as PostgreSQL's `stmtmulti` rule sets them.
#[test]
fn multi_statement_locations_match_the_oracle() {
    for (sql, stmts) in [
        ("  SELECT 1, a AS b; /* c */ select x y ;SELECT", 3),
        ("SELECT 1;;SELECT 2", 2),
        (";SELECT 1", 1),
        (" ; ; SELECT 1 ; ; SELECT 2 ;", 2),
        ("SELECT 1 ; -- c", 1),
        ("SELECT 1 -- c", 1),
        ("SELECT;SELECT;SELECT", 3),
        ("SELECT a;\n\n-- next\n  SELECT b  ;  \n", 2),
        (
            "/* a */ SELECT 1 /* b */ ; /* c */ ; /* d */ SELECT 2 /* e */",
            2,
        ),
        ("SELECT 1;SELECT 2;SELECT 3;", 3),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// The negatives under corpus/negative/m2/: PostgreSQL rejects each one, and
/// pg-parser rejects each with a syntax error (not Unsupported, which a
/// missing grammar would also give).
#[test]
fn seed_negatives_are_syntax_errors_in_both() {
    let dir = corpus("negative/m2");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("read negative/m2")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    assert!(files.len() >= 10, "found {} negatives", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        let oracle = pg_query::parse(&sql);
        assert!(
            matches!(oracle, Err(pg_query::Error::Parse(_))),
            "{}: oracle must reject: {oracle:?}",
            path.display()
        );
        let pure = pg_parser::parse(&sql);
        assert!(
            matches!(pure, Err(pg_parser::Error::Syntax { .. })),
            "{}: pg_parser must be Syntax: {pure:?}",
            path.display()
        );
    }
}
