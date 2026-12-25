//! The seed grammar against the oracle: `SELECT` of constants, names and
//! `$n` (M2a-8, M2b-13), with aliases, over one or many statements.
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
    assert_eq!(tree.protobuf.stmts.len(), stmts, "{sql:?}");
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

/// M2b-13: the corpus of decoded values parsed as ONE input, so every
/// statement's `stmt_location` and `stmt_len` is compared too.
#[test]
fn values_corpus_as_one_input_is_equal() {
    let path = corpus("sql/m2b/values.sql");
    let sql = fs::read_to_string(&path).expect("read values.sql");
    let oracle = pg_query::parse(&sql).expect("oracle accepts values.sql");
    assert!(oracle.protobuf.stmts.len() >= 25, "values.sql is dense");
    assert_equal_tree(&sql, oracle.protobuf.stmts.len());
}

/// M2d-10: each positive operator file under corpus/sql/m2d/ parsed as ONE
/// input, with its exact statement count, so every statement's
/// `stmt_location` and `stmt_len` is compared too.
#[test]
fn m2d_corpus_files_as_one_input_are_equal() {
    for (file, stmts) in [
        ("arithmetic", 68),
        ("between", 41),
        ("boolean", 33),
        ("collate_at", 37),
        ("comparison", 25),
        ("in_any", 34),
        ("is_forms", 45),
        ("pattern", 36),
        ("precedence", 37),
        ("qual_operator", 26),
        ("nesting_mixes", 812),
    ] {
        let path = corpus(&format!("sql/m2d/{file}.sql"));
        let sql = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {file}.sql: {e}"));
        let oracle =
            pg_query::parse(&sql).unwrap_or_else(|e| panic!("oracle rejects {file}.sql: {e}"));
        assert_eq!(oracle.protobuf.stmts.len(), stmts, "{file}.sql statements");
        assert_equal_tree(&sql, stmts);
    }
}

/// The negatives under corpus/negative/m2/ (M2a), corpus/negative/m2b/
/// (decoded values, M2b-13) and corpus/negative/m2c/ (type names and
/// keyword names, M2c-6, M2c-8): PostgreSQL rejects each one, and pg-parser
/// rejects each with a syntax error (not Unsupported, which a missing
/// grammar would also give).
#[test]
fn seed_negatives_are_syntax_errors_in_both() {
    let mut files: Vec<PathBuf> = Vec::new();
    for (rel, at_least) in [
        ("negative/m2", 10),
        ("negative/m2b", 40),
        ("negative/m2c", 90),
        ("negative/m2d", 109),
    ] {
        let found: Vec<PathBuf> = fs::read_dir(corpus(rel))
            .unwrap_or_else(|e| panic!("read {rel}: {e}"))
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.extension().is_some_and(|x| x == "sql"))
            .collect();
        assert!(found.len() >= at_least, "{rel}: found {}", found.len());
        files.extend(found);
    }
    files.sort();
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

/// `SELECT ` and then `depth` nested parentheses around `1`.
fn nested_parens(depth: usize) -> String {
    format!("SELECT {}1{}", "(".repeat(depth), ")".repeat(depth))
}

/// Parenthesized expressions (M2a-9): parentheses make no Node, the value
/// keeps the inner token's location and the target the outermost '('.
/// Exactly `max_depth` levels are inside the bound and equal the oracle.
#[test]
fn nested_parens_match_the_oracle() {
    let max = pg_parser::ParserOptions::default().max_depth;
    for (sql, stmts) in [
        ("SELECT ((1)) AS x, (a)", 1),
        ("SELECT (1) a", 1),
        ("SELECT (a) b, ( ( 7 ) ) AS c", 1),
        ("SELECT (1); SELECT ((b)) c;", 2),
        ("SELECT ( /* c */ 1 -- d\n )", 1),
        ("SELECT (2147483647), (007)", 1),
    ] {
        assert_equal_tree(sql, stmts);
    }
    for depth in [1, 2, 3, 10, max - 1, max] {
        assert_equal_tree(&nested_parens(depth), 1);
    }
}

/// Past the bound pg-parser fails closed with RecursionLimit, and the
/// classifier puts it in the depth bucket: the oracle accepts 300 levels
/// (a shallow tree, deep brackets) and rejects 10^5 ("memory exhausted").
#[test]
fn parens_past_the_bound_are_the_depth_bucket() {
    let max = pg_parser::ParserOptions::default().max_depth;
    for depth in [max + 1, 300, 100_000] {
        let sql = nested_parens(depth);
        assert_eq!(
            pg_parser::parse(&sql),
            Err(pg_parser::Error::RecursionLimit {
                limit: max,
                offset: 7 + max
            }),
            "depth {depth}"
        );
        assert_eq!(
            pg_parser_oracle::check_parse_block(&sql),
            vec![pg_parser_oracle::Outcome::Depth],
            "depth {depth}"
        );
    }
    assert!(pg_query::parse(&nested_parens(300)).is_ok());
    assert!(matches!(
        pg_query::parse(&nested_parens(100_000)),
        Err(pg_query::Error::Parse(_))
    ));
}
