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
