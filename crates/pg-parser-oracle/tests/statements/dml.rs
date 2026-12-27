//! Lane dml, parser/dml.rs: INSERT and RETURNING (M3b-2), ON CONFLICT
//! (M3b-3), UPDATE and DELETE (M3b-4). Security-critical for everydb, so
//! in the sweep from its first slice (Ty's requirement 3): every case is
//! Unsupported until its slice, with fail-open 0.

use super::Lane::Dml;
use super::Slot::{Expr, Name, Relation, Stmt};
use super::{stmt, Statement, CTE_ONLY, INSERT_SOURCE_LAST};

pub const ROWS: &[Statement] = &[
    stmt(
        "insert-values",
        Dml,
        "INSERT INTO t VALUES ({})",
        &[Expr],
        INSERT_SOURCE_LAST,
    ),
    stmt(
        "insert-select",
        Dml,
        "INSERT INTO t SELECT {}",
        &[Expr],
        INSERT_SOURCE_LAST,
    ),
    stmt(
        "insert-default-values-returning",
        Dml,
        "INSERT INTO t DEFAULT VALUES RETURNING *",
        &[],
        CTE_ONLY,
    ),
    stmt(
        "insert-target-source",
        Dml,
        "INSERT INTO {} AS {} ({}) OVERRIDING SYSTEM VALUE {}",
        &[Relation, Name, Name, Stmt],
        INSERT_SOURCE_LAST,
    ),
    stmt(
        "on-conflict-do-update",
        Dml,
        "INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET b = {} WHERE {} RETURNING {}",
        &[Expr, Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "on-conflict-on-constraint",
        Dml,
        "INSERT INTO t VALUES (1) ON CONFLICT ON CONSTRAINT c DO NOTHING",
        &[],
        CTE_ONLY,
    ),
    stmt(
        "on-conflict-index-where",
        Dml,
        "INSERT INTO t VALUES (1) ON CONFLICT (a COLLATE \"C\" text_pattern_ops, ({})) WHERE {} DO NOTHING",
        &[Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "update-from-returning",
        Dml,
        "UPDATE t SET a = {} FROM u WHERE {} RETURNING {}",
        &[Expr, Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "update-multi-current-of",
        Dml,
        "UPDATE t SET (a, b) = (SELECT {}) WHERE CURRENT OF c",
        &[Expr],
        CTE_ONLY,
    ),
    stmt(
        "delete-using-returning",
        Dml,
        "DELETE FROM t USING u WHERE {} RETURNING *",
        &[Expr],
        CTE_ONLY,
    ),
    stmt(
        "delete-relation-returning",
        Dml,
        "DELETE FROM {} WHERE {} RETURNING {}, {} AS x",
        &[Relation, Expr, Expr, Expr],
        CTE_ONLY,
    ),
    // The kw family puts `RETURNING` after it: `DELETE FROM t RETURNING`,
    // which the oracle rejects (the fail-open demo of M3a-0b).
    stmt("delete-plain", Dml, "DELETE FROM t", &[], CTE_ONLY),
];

#[test]
fn m3b_dml_trees_match_at_original_byte_locations() {
    let sql = include_str!("../../../../corpus/sql/m3b/dml.sql");
    let oracle = pg_query::parse(sql).expect("PG17 DML fixture");
    let pure = pg_parser::parse(sql).expect("DML fixture");
    pg_parser_oracle::compare_trees(&pure.protobuf, &oracle.protobuf).expect("exact DML trees");
}

#[test]
fn unbuilt_clauses_inside_m3b_remain_unsupported() {
    for sql in [
        "WITH a AS (SELECT 1 UNION SELECT 2) TABLE a",
        "WITH a AS (SELECT 1 ORDER BY 1) TABLE a",
        "INSERT INTO t SELECT 1 LIMIT 1 RETURNING *",
        "INSERT INTO t (SELECT 1) ORDER BY 1",
        "INSERT INTO t SELECT 1 WINDOW w AS ()",
        "WITH a AS (MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE) TABLE a",
        "WITH a AS (SELECT 1) MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
        "CREATE TABLE t (x int)",
    ] {
        pg_query::parse(sql).expect("PG17 fixture");
        assert!(
            matches!(
                pg_parser::parse(sql),
                Err(pg_parser::Error::Unsupported { .. })
            ),
            "{sql}"
        );
    }
}

#[test]
fn m3b_negative_fixtures_are_rejected_by_both_parsers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/negative/m3b");
    for entry in std::fs::read_dir(root).expect("M3b negative fixtures") {
        let path = entry.expect("fixture entry").path();
        let sql = std::fs::read_to_string(&path).expect("fixture SQL");
        assert!(
            matches!(pg_query::parse(&sql), Err(pg_query::Error::Parse(_))),
            "{path:?}"
        );
        assert!(
            matches!(pg_parser::parse(&sql), Err(pg_parser::Error::Syntax { .. })),
            "{path:?}"
        );
    }
}
