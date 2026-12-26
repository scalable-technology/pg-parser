//! Lane select, parser/select.rs (and parser/sort.rs): the SELECT clauses
//! (M3a-1: DISTINCT ON, WHERE, GROUP BY with grouping sets, HAVING, INTO),
//! VALUES and TABLE (M3a-5), set operations (M3c-1), and ORDER BY, LIMIT,
//! OFFSET, FETCH and row locking in both orders (M3c-2).

use super::Lane::Select;
use super::Slot::{Expr, Name, Relation};
use super::{nest, stmt, Statement, ANYWHERE, NOT_SET_LEFT};

pub const ROWS: &[Statement] = &[
    stmt(
        "select-where",
        Select,
        "SELECT {} FROM t WHERE {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "select-distinct-on-group",
        Select,
        "SELECT DISTINCT ON ({}) {} FROM t GROUP BY {} HAVING {}",
        &[Expr, Expr, Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "select-grouping-sets",
        Select,
        "SELECT 1 FROM t GROUP BY DISTINCT ROLLUP ({}), CUBE ({}), GROUPING SETS (({}), ())",
        &[Expr, Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "select-into",
        Select,
        "SELECT {} INTO {} FROM t",
        &[Expr, Name],
        ANYWHERE,
    ),
    stmt(
        "select-limit-offset",
        Select,
        "SELECT {} FROM t ORDER BY {} LIMIT {} OFFSET {}",
        &[Expr, Expr, Expr, Expr],
        NOT_SET_LEFT,
    ),
    stmt(
        "select-offset-limit",
        Select,
        "SELECT {} FROM t OFFSET {} LIMIT {}",
        &[Expr, Expr, Expr],
        NOT_SET_LEFT,
    ),
    stmt(
        "select-fetch-ties",
        Select,
        "SELECT {} FROM t ORDER BY {} OFFSET {} ROWS FETCH FIRST {} ROWS WITH TIES",
        &[Expr, Expr, Expr, Expr],
        NOT_SET_LEFT,
    ),
    stmt(
        "select-for-update",
        Select,
        "SELECT {} FROM {} FOR UPDATE OF t NOWAIT",
        &[Expr, Relation],
        NOT_SET_LEFT,
    ),
    stmt(
        "select-lock-limit",
        Select,
        "SELECT {} FROM t FOR NO KEY UPDATE SKIP LOCKED LIMIT {}",
        &[Expr, Expr],
        NOT_SET_LEFT,
    ),
    stmt(
        "select-set-ops",
        Select,
        "(SELECT {} FROM t) UNION ALL SELECT {} INTERSECT (SELECT {} ORDER BY 1)",
        &[Expr, Expr, Expr],
        ANYWHERE,
    )
    .nested(nest(
        "union-chain",
        "{}",
        "",
        "SELECT 1",
        " UNION SELECT 1",
        1,
    )),
    stmt(
        "values",
        Select,
        "VALUES ({}, {}), ({}, 1)",
        &[Expr, Expr, Expr],
        ANYWHERE,
    )
    .nested(nest("select-parens", "{}", "(", "SELECT 1", ")", 1)),
    stmt("table", Select, "TABLE {}", &[Relation], ANYWHERE),
];
