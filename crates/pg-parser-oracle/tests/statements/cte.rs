//! Lane cte, parser/cte.rs: WITH, WITH_LA and WITH RECURSIVE with column
//! lists, MATERIALIZED, SEARCH and CYCLE (M3b-1), at a statement's start
//! and inside parentheses; and the data-modifying CTEs (M3b-5, with
//! parser/dml.rs; a MERGE body with parser/merge.rs, M3d-1). `time` and
//! `ordinality` before AS are scan.l's `WITH_LA` lookahead.

use super::Lane::Cte;
use super::Slot::{Expr, Name, Relation, Stmt};
use super::{nest, stmt, Statement, ANYWHERE, CTE_ONLY, INSERT_SOURCE_LAST, NOT_SET_RIGHT};

pub const ROWS: &[Statement] = &[
    stmt(
        "cte-basic",
        Cte,
        "WITH {} AS ({}) SELECT * FROM {}",
        &[Name, Stmt, Relation],
        NOT_SET_RIGHT,
    )
    .nested(nest(
        "with-in-with",
        "{}",
        "WITH a AS (",
        "SELECT 1",
        ") SELECT 1",
        1,
    )),
    stmt(
        "cte-recursive-materialized",
        Cte,
        "WITH RECURSIVE {} ({}) AS MATERIALIZED (SELECT {}), d AS NOT MATERIALIZED (SELECT 1) SELECT * FROM x",
        &[Name, Name, Expr],
        NOT_SET_RIGHT,
    ),
    stmt(
        "cte-search",
        Cte,
        "WITH RECURSIVE r AS (SELECT 1) SEARCH DEPTH FIRST BY {} SET {} SELECT 1",
        &[Name, Name],
        NOT_SET_RIGHT,
    ),
    stmt(
        "cte-cycle",
        Cte,
        "WITH RECURSIVE r AS (SELECT 1) CYCLE {} SET {} TO true DEFAULT false USING {} SELECT 1",
        &[Name, Name, Name],
        NOT_SET_RIGHT,
    ),
    stmt(
        "with-la-time",
        Cte,
        "WITH time AS (SELECT {}) SELECT * FROM time",
        &[Expr],
        NOT_SET_RIGHT,
    ),
    stmt(
        "with-la-ordinality",
        Cte,
        "WITH ordinality AS (SELECT {}) SELECT 1",
        &[Expr],
        NOT_SET_RIGHT,
    ),
    stmt(
        "with-la-parens",
        Cte,
        "(WITH time AS (SELECT {}) SELECT * FROM time)",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "with-la-subqueries",
        Cte,
        "SELECT (WITH time AS (SELECT 1) SELECT {}) FROM (WITH ordinality AS (SELECT 1) SELECT {}) s",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "cte-delete-returning",
        Cte,
        "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
        &[],
        NOT_SET_RIGHT,
    ),
    stmt(
        "cte-update-then-insert",
        Cte,
        "WITH u AS (UPDATE t SET a = 1 RETURNING a) INSERT INTO v SELECT a FROM u",
        &[],
        INSERT_SOURCE_LAST,
    ),
    stmt(
        "cte-merge-returning",
        Cte,
        "WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE RETURNING *) SELECT 1",
        &[],
        NOT_SET_RIGHT,
    ),
    stmt(
        "cte-insert-then-update",
        Cte,
        "WITH i AS (INSERT INTO t VALUES ({}) RETURNING {}) UPDATE v SET a = {} FROM i",
        &[Expr, Expr, Expr],
        CTE_ONLY,
    )
    .nested(nest(
        "dml-cte-in-dml-cte",
        "{}",
        "WITH d AS (",
        "DELETE FROM t RETURNING *",
        ") DELETE FROM t RETURNING *",
        1,
    )),
];

#[test]
fn m3b_cte_trees_match_at_original_byte_locations() {
    let sql = include_str!("../../../../corpus/sql/m3b/cte.sql");
    let oracle = pg_query::parse(sql).expect("PG17 CTE fixture");
    let pure = pg_parser::parse(sql).expect("CTE fixture");
    pg_parser_oracle::compare_trees(&pure.protobuf, &oracle.protobuf).expect("exact CTE trees");
}
