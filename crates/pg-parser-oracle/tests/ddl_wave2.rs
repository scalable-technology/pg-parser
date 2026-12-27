//! Exact PG17 AST parity and small-stack coverage for query-bearing DDL.

mod common;

use common::stack::{self, Depth};
use pg_parser::{Error, ParserOptions};
use pg_parser_oracle::diff_parse;

#[test]
fn wave2_positive_fixtures_match() {
    for sql in [
        include_str!("../../../corpus/sql/m4w2/views.sql"),
        include_str!("../../../corpus/sql/m4w2/table_as.sql"),
        include_str!("../../../corpus/sql/m4w2/utility.sql"),
    ] {
        let diff = diff_parse(sql);
        assert!(diff.oracle_ok && diff.pure_ok && diff.matched, "{diff:?}");
    }
}

#[test]
fn wave2_negative_fixtures_are_syntax_errors() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/negative/m4w2");
    let mut count = 0;
    for entry in std::fs::read_dir(dir).expect("negative fixtures") {
        let entry = entry.expect("fixture entry");
        let sql = std::fs::read_to_string(entry.path()).expect("fixture text");
        let oracle = pg_query::parse(&sql);
        assert!(
            matches!(oracle, Err(pg_query::Error::Parse(_))),
            "{sql}: {oracle:?}"
        );
        let pure = pg_parser::parse(&sql);
        assert!(matches!(pure, Err(Error::Syntax { .. })), "{sql}: {pure:?}");
        count += 1;
    }
    assert!(count >= 30);
}

const SHAPES: &[(&str, &str)] = &[
    ("CREATE VIEW v AS SELECT ", ""),
    ("CREATE VIEW v AS (SELECT ", ")"),
    ("CREATE RECURSIVE VIEW v(n) AS SELECT ", ""),
    ("CREATE MATERIALIZED VIEW v AS SELECT ", " WITH NO DATA"),
    ("CREATE TABLE t AS SELECT ", " WITH DATA"),
    ("CREATE TABLE t(a) AS (SELECT ", ")"),
    ("CREATE TABLE t AS EXECUTE p(", ") WITH NO DATA"),
    ("EXPLAIN SELECT ", ""),
    ("EXPLAIN (ANALYZE) SELECT ", ""),
    ("EXPLAIN (ANALYZE) CREATE TABLE t AS (SELECT ", ")"),
    ("EXPLAIN ANALYZE CREATE MATERIALIZED VIEW v AS SELECT ", ""),
    ("EXPLAIN (ANALYZE) EXECUTE p(", ")"),
    ("EXPLAIN (ANALYZE) INSERT INTO t VALUES (", ")"),
    ("EXPLAIN (ANALYZE) WITH w AS (SELECT ", ") SELECT * FROM w"),
    ("PREPARE p AS SELECT ", ""),
    ("PREPARE p AS UPDATE t SET a = ", ""),
    (
        "PREPARE p AS MERGE INTO t USING s ON t.a = ",
        " WHEN MATCHED THEN DELETE",
    ),
    ("EXECUTE p(", ")"),
];

#[test]
fn wave2_stack_child() {
    stack::child_main();
}

#[test]
fn wave2_statements_parse_and_drop_on_256_kib() {
    let max = ParserOptions::default().max_depth;
    assert_eq!(max, 256);
    for (prefix, suffix) in SHAPES {
        for (depth, open) in [
            (16, "1 + ("),
            (max - 16, "("),
            (max, "("),
            (max, "1 + ("),
            (max + 1, "("),
        ] {
            let sql = format!(
                "{prefix}{}1{}{suffix}",
                open.repeat(depth),
                ")".repeat(depth)
            );
            let outcome = stack::outcome_in_child("wave2_stack_child", &sql)
                .unwrap_or_else(|error| panic!("{prefix}…{suffix} ({depth} × {open}): {error}"));
            if depth < max {
                assert!(outcome.starts_with("Ok height="), "{sql}: {outcome}");
            } else if depth == max {
                stack::judge(Depth::AtMax, false, &outcome, max)
                    .unwrap_or_else(|error| panic!("{sql}: {error}"));
            } else {
                assert!(
                    outcome.starts_with(&format!("RecursionLimit {{ limit: {max},")),
                    "{sql}: {outcome}"
                );
            }
        }
    }
}
