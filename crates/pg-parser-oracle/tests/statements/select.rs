//! Lane select, parser/select.rs (and parser/sort.rs): the SELECT clauses
//! (M3a-1: DISTINCT ON, WHERE, GROUP BY with grouping sets, HAVING, INTO),
//! VALUES and TABLE (M3a-5), set operations (M3c-1), and ORDER BY, LIMIT,
//! OFFSET, FETCH and row locking in both orders (M3c-2). The rows from
//! `where-alone` on have no FROM, so M3a-1's clauses are swept before
//! M3a-2 builds FROM.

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
    // M3a-1: the clauses without FROM, which M3a-2 builds, so every slot
    // is swept now.
    stmt(
        "where-alone",
        Select,
        "SELECT {} WHERE {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "having-alone",
        Select,
        "SELECT {} HAVING {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "group-alone",
        Select,
        "SELECT {} GROUP BY {}, {}",
        &[Expr, Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "distinct-on-alone",
        Select,
        "SELECT DISTINCT ON ({}) {} WHERE {} HAVING {}",
        &[Expr, Expr, Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "distinct-alone",
        Select,
        "SELECT DISTINCT {} GROUP BY DISTINCT {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "all-alone",
        Select,
        "SELECT ALL {} GROUP BY ALL {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "rollup-cube",
        Select,
        "SELECT 1 GROUP BY ROLLUP ({}, {}), CUBE ({})",
        &[Expr, Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "grouping-sets-nested",
        Select,
        "SELECT 1 GROUP BY GROUPING SETS (({}), (), GROUPING SETS ({}, ROLLUP ({})))",
        &[Expr, Expr, Expr],
        ANYWHERE,
    )
    .nested(nest(
        "grouping-sets",
        "SELECT 1 GROUP BY {}",
        "GROUPING SETS (",
        "a",
        ")",
        1,
    )),
    stmt(
        "into-where",
        Select,
        "SELECT {} INTO {} WHERE {}",
        &[Expr, Name, Expr],
        ANYWHERE,
    ),
    stmt(
        "into-unlogged",
        Select,
        "SELECT {} INTO UNLOGGED {} GROUP BY ()",
        &[Expr, Name],
        ANYWHERE,
    ),
    stmt(
        "label-before-clause",
        Select,
        "SELECT {} and WHERE {}",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "json-array-query",
        Select,
        "SELECT json_array(SELECT {} WHERE {} GROUP BY {} FORMAT JSON)",
        &[Expr, Expr, Expr],
        ANYWHERE,
    ),
];
