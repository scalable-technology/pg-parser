//! Lane from, parser/from.rs: FROM items (M3a-2: relations, aliases,
//! TABLESAMPLE, subqueries, LATERAL), joins (M3a-3), function tables with
//! WITH ORDINALITY and ROWS FROM (M3a-4), and VALUES in FROM (M3a-5).

use super::Lane::From;
use super::Slot::{Expr, Name, Relation, Stmt};
use super::{nest, stmt, Statement, ANYWHERE};

pub const ROWS: &[Statement] = &[
    stmt(
        "from-relation",
        From,
        "SELECT * FROM {}",
        &[Relation],
        ANYWHERE,
    ),
    // M3a-3: a join binds tighter than the comma; CROSS and NATURAL
    // reduce at once (left-deep); a qualified join's right side that a
    // join keyword follows nests (`JOIN v JOIN w ON .. ON ..`).
    stmt(
        "from-list-joins",
        From,
        "SELECT * FROM {}, t NATURAL FULL JOIN u CROSS JOIN {} JOIN v JOIN w ON {} ON true WHERE {}",
        &[Relation, Relation, Expr, Expr],
        ANYWHERE,
    )
    .nested(nest(
        "join-right",
        "SELECT * FROM {}",
        "t JOIN ",
        "t",
        " ON true",
        1,
    )),
    stmt(
        "from-alias-columns",
        From,
        "SELECT * FROM t AS {} ({})",
        &[Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-tablesample",
        From,
        "SELECT * FROM t TABLESAMPLE bernoulli ({}) REPEATABLE ({})",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "from-subquery",
        From,
        "SELECT * FROM ({}) AS {}",
        &[Stmt, Name],
        ANYWHERE,
    )
    .nested(nest(
        "from-subquery",
        "{}",
        "SELECT * FROM (",
        "SELECT 1",
        ") s",
        1,
    )),
    stmt(
        "from-lateral",
        From,
        "SELECT * FROM t, LATERAL ({}) {}",
        &[Stmt, Name],
        ANYWHERE,
    )
    .nested(nest(
        "from-lateral",
        "{}",
        "SELECT * FROM t, LATERAL (",
        "SELECT 1",
        ") s",
        1,
    )),
    stmt(
        "from-join-on",
        From,
        "SELECT * FROM {} JOIN {} ON {}",
        &[Relation, Relation, Expr],
        ANYWHERE,
    )
    .nested(nest(
        "join-chain",
        "SELECT * FROM {}",
        "",
        "t",
        " JOIN u ON true",
        1,
    )),
    stmt(
        "from-join-using",
        From,
        "SELECT * FROM t LEFT OUTER JOIN u USING ({}) AS {} NATURAL RIGHT JOIN {} INNER JOIN v ON {}",
        &[Name, Name, Relation, Expr],
        ANYWHERE,
    ),
    stmt(
        "from-join-parens",
        From,
        "SELECT * FROM (t JOIN u ON {}) AS {}, (({}) s FULL OUTER JOIN {} USING (c))",
        &[Expr, Name, Stmt, Relation],
        ANYWHERE,
    )
    .nested(nest(
        "join-parens",
        "SELECT * FROM {}",
        "(",
        "t",
        " JOIN u ON true)",
        1,
    )),
    // M3a-4: function tables. Multi-argument UNNEST WITH ORDINALITY on a
    // join's LATERAL right side, ROWS FROM with a column definition list
    // on its second function, and a LATERAL call's alias with column
    // definitions (a COLLATE, a type modifier).
    stmt(
        "from-unnest-ordinality",
        From,
        "SELECT * FROM {} CROSS JOIN LATERAL unnest({}, {}) WITH ORDINALITY AS {} (c, d, n)",
        &[Relation, Expr, Expr, Name],
        ANYWHERE,
    ),
    stmt(
        "from-rows-from",
        From,
        "SELECT * FROM ROWS FROM (unnest({}), f({}) AS ({} int)) WITH ORDINALITY AS {}",
        &[Expr, Expr, Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-values",
        From,
        "SELECT * FROM (VALUES ({}, {})) AS x (y, z)",
        &[Expr, Expr],
        ANYWHERE,
    ),
    // M3a-2: every relation and alias form, and FROM in each M2e
    // subquery position.
    stmt(
        "from-only",
        From,
        "SELECT * FROM ONLY {} x",
        &[Name],
        ANYWHERE,
    ),
    stmt(
        "from-name-alias",
        From,
        "SELECT * FROM {} {}",
        &[Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-qualified",
        From,
        "SELECT * FROM {}.{} AS {}, {} *",
        &[Name, Name, Name, Relation],
        ANYWHERE,
    ),
    // M3a-4 took this row's place (the lane's 24 rows): `ONLY (name) AS
    // alias (columns)` is corpus/sql/m3a/from.sql's.
    stmt(
        "from-func-coldefs",
        From,
        "SELECT * FROM t, LATERAL f({}) AS {} ({} int COLLATE \"C\", z numeric({}))",
        &[Expr, Name, Name, Expr],
        ANYWHERE,
    ),
    stmt(
        "from-tablesample-method",
        From,
        "SELECT * FROM t x TABLESAMPLE {} ({})",
        &[Name, Expr],
        ANYWHERE,
    ),
    stmt(
        "from-subquery-bare",
        From,
        "SELECT * FROM ({})",
        &[Stmt],
        ANYWHERE,
    ),
    stmt(
        "from-lateral-alias-columns",
        From,
        "SELECT * FROM LATERAL ({}) AS {} ({})",
        &[Stmt, Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-in-scalar",
        From,
        "SELECT (SELECT {} FROM {} {})",
        &[Expr, Relation, Name],
        ANYWHERE,
    ),
    stmt(
        "from-in-in",
        From,
        "SELECT {} IN (SELECT b FROM {})",
        &[Expr, Relation],
        ANYWHERE,
    ),
    stmt(
        "from-in-exists-array",
        From,
        "SELECT EXISTS (SELECT 1 FROM {}), ARRAY(SELECT {} FROM t)",
        &[Relation, Expr],
        ANYWHERE,
    ),
    stmt(
        "from-in-json-array",
        From,
        "SELECT json_array(SELECT {} FROM {} RETURNING text)",
        &[Expr, Relation],
        ANYWHERE,
    ),
    stmt(
        "from-empty-target",
        From,
        "SELECT FROM {}, {}",
        &[Relation, Relation],
        ANYWHERE,
    ),
];

/// M3a-2's nesting shapes on a 256 KiB debug stack (Ty's requirement 4):
/// a FROM subquery in a FROM subquery, a LATERAL subquery in one, a FROM
/// subquery in two parentheses, a scalar subquery around a FROM, and a
/// TABLESAMPLE argument, alone and in pairs, at `max_depth`, one past it
/// and 10^5 repeats, each in a child process
/// ([`crate::common::stack::check_frame`]). Measured B/level are in
/// parser/from.rs's `deepest_from_nesting_on_a_small_stack`.
#[test]
fn from_nesting_fits_a_small_stack() {
    use crate::common::stack::{check_frame, Frame, Shape};
    let shape = |name, open, close, levels| Shape {
        name,
        open,
        close,
        levels,
        flat: false,
    };
    let shapes = [
        shape("from-subquery", "SELECT * FROM (", ") s", 1),
        shape("from-lateral", "SELECT * FROM t, LATERAL (", ") s", 1),
        shape("from-double", "SELECT * FROM ((", ")) s", 2),
        shape("scalar", "SELECT (", ")", 1),
        shape(
            "tablesample",
            "SELECT * FROM t TABLESAMPLE system ((",
            "))",
            2,
        ),
        shape(
            "from-where",
            "SELECT * FROM (SELECT 1 FROM t WHERE (",
            ")) s",
            2,
        ),
    ];
    let frame = Frame {
        outer: "{}",
        base: "SELECT 1",
    };
    let report = check_frame("stack_child", &frame, &shapes, &[]);
    assert!(report.failures.is_empty(), "{:#?}", report.failures);
    println!("from nesting: {report:?}");
}

/// M3a-3's join shapes on a 256 KiB debug stack (Ty's requirement 4), in
/// a FROM list, alone and in pairs, each in a child process: a
/// parenthesized join, a left-deep join chain (no nesting level: only
/// its height bounds it, so 10^5 joins are RecursionLimit), a
/// right-nested join (`t JOIN t JOIN t ON true ON true`), a FROM
/// subquery on a join's right side, a subquery in an ON condition, and a
/// FROM subquery in two `(` as a parenthesized join's left side. Measured
/// B/level are in parser/from.rs's `deepest_from_nesting_on_a_small_stack`.
#[test]
fn join_nesting_fits_a_small_stack() {
    use crate::common::stack::{check_frame, Frame, Shape};
    let shape = |name, open, close, levels| Shape {
        name,
        open,
        close,
        levels,
        flat: false,
    };
    let shapes = [
        shape("join-parens", "(", " JOIN u ON true)", 1),
        shape("join-chain", "", " JOIN u ON true", 1),
        shape("join-right", "t JOIN ", " ON true", 1),
        shape("join-subquery", "t JOIN (SELECT * FROM ", ") s ON true", 1),
        shape(
            "join-on-subquery",
            "t JOIN u ON EXISTS (SELECT * FROM ",
            ")",
            1,
        ),
        shape(
            "join-paren-subquery",
            "((SELECT * FROM ",
            ") s JOIN u ON true)",
            2,
        ),
    ];
    let frame = Frame {
        outer: "SELECT * FROM {}",
        base: "t",
    };
    let report = check_frame("stack_child", &frame, &shapes, &[]);
    assert!(report.failures.is_empty(), "{:#?}", report.failures);
    println!("join nesting: {report:?}");
}

/// M3a-4's function table shapes on a 256 KiB debug stack (Ty's
/// requirement 4), alone and in pairs, each in a child process: a function
/// table with a subquery in its argument (`f((SELECT * FROM f((...))))`,
/// two levels: the call's `(` and the subquery's), the same in `ROWS FROM
/// (...)` (three: its `(` too) and after `LATERAL`, and a subquery in a
/// column definition's type modifier (two: the modifier's `(` and the
/// subquery's). Measured B/level are in parser/from.rs's
/// `deepest_from_nesting_on_a_small_stack`.
#[test]
fn function_table_nesting_fits_a_small_stack() {
    use crate::common::stack::{check_frame, Frame, Shape};
    let shape = |name, open, close, levels| Shape {
        name,
        open,
        close,
        levels,
        flat: false,
    };
    let shapes = [
        shape("func", "SELECT * FROM f((", "))", 2),
        shape("rows-from", "SELECT * FROM ROWS FROM (f((", ")))", 3),
        shape("lateral-func", "SELECT * FROM t, LATERAL f((", ")) x", 2),
        shape("coldef-typmod", "SELECT * FROM f() AS (a t((", ")))", 2),
    ];
    let frame = Frame {
        outer: "{}",
        base: "SELECT 1",
    };
    let report = check_frame("stack_child", &frame, &shapes, &[]);
    assert!(report.failures.is_empty(), "{:#?}", report.failures);
    println!("function table nesting: {report:?}");
}
