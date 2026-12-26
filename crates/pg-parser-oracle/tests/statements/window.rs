//! Lane window, parser/window.rs (M3c-3): OVER after a call, a FILTER and
//! the JSON aggregates, the WINDOW clause, and the frames.

use super::Lane::Window;
use super::Slot::{Expr, Name};
use super::{nest, stmt, Statement, ANYWHERE};

pub const ROWS: &[Statement] = &[
    stmt(
        "over-partition-order",
        Window,
        "SELECT f({}) OVER (PARTITION BY {} ORDER BY {})",
        &[Expr, Expr, Expr],
        ANYWHERE,
    )
    .nested(nest(
        "over-in-partition",
        "SELECT {}",
        "f() OVER (PARTITION BY ",
        "a",
        ")",
        1,
    )),
    stmt(
        "window-clause",
        Window,
        "SELECT f() OVER w FROM t WINDOW w AS (PARTITION BY {})",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "frame-rows-between",
        Window,
        "SELECT f() OVER (ORDER BY x ROWS BETWEEN {} PRECEDING AND {} FOLLOWING)",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "frame-range-exclude",
        Window,
        "SELECT f({}) OVER (RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW EXCLUDE TIES)",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "frame-groups",
        Window,
        "SELECT f() OVER (GROUPS {} PRECEDING EXCLUDE CURRENT ROW)",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "window-existing",
        Window,
        "SELECT f() OVER (w ORDER BY {}) FROM t WINDOW w AS (), {} AS (w)",
        &[Expr, Name],
        ANYWHERE,
    ),
    stmt(
        "filter-over",
        Window,
        "SELECT count(*) FILTER (WHERE {}) OVER ()",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "json-agg-over",
        Window,
        "SELECT json_objectagg({} : {}) OVER (), json_arrayagg({}) OVER ()",
        &[Expr, Expr, Expr],
        ANYWHERE,
    ),
];
