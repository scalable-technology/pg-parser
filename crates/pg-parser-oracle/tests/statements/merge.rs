//! Lane merge, parser/merge.rs (M3d-1): MERGE with every WHEN clause and
//! action, RETURNING with merge_action(), and WITH before MERGE.

use super::Lane::Merge;
use super::Slot::{Expr, Name, Relation, Stmt};
use super::{stmt, Statement, CTE_ONLY};

pub const ROWS: &[Statement] = &[
    stmt(
        "merge-returning",
        Merge,
        "MERGE INTO t USING s ON {} WHEN MATCHED THEN UPDATE SET a = {} WHEN NOT MATCHED BY SOURCE THEN DELETE RETURNING merge_action(), *",
        &[Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-insert",
        Merge,
        "MERGE INTO t AS {} USING {} ON true WHEN NOT MATCHED THEN INSERT ({}) VALUES ({})",
        &[Name, Relation, Name, Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-conditions",
        Merge,
        "MERGE INTO t USING s ON true WHEN MATCHED AND {} THEN DO NOTHING WHEN NOT MATCHED BY TARGET AND {} THEN INSERT DEFAULT VALUES",
        &[Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-subquery-source",
        Merge,
        "MERGE INTO t USING ({}) AS s ON {} WHEN MATCHED THEN DELETE",
        &[Stmt, Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-overriding",
        Merge,
        "MERGE INTO t USING s ON true WHEN NOT MATCHED THEN INSERT OVERRIDING USER VALUE VALUES ({}, DEFAULT)",
        &[Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-with",
        Merge,
        "WITH c AS (SELECT {}) MERGE INTO t USING c ON true WHEN MATCHED THEN UPDATE SET (a, b) = ({}, {})",
        &[Expr, Expr, Expr],
        CTE_ONLY,
    ),
    stmt(
        "merge-only",
        Merge,
        "MERGE INTO ONLY t USING s ON true WHEN MATCHED THEN DELETE",
        &[],
        CTE_ONLY,
    ),
];
