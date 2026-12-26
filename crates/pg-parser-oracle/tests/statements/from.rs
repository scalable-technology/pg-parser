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
    stmt(
        "from-list-joins",
        From,
        "SELECT * FROM {}, t NATURAL FULL JOIN u CROSS JOIN {} WHERE {}",
        &[Relation, Relation, Expr],
        ANYWHERE,
    ),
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
    ),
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
        "SELECT * FROM t LEFT OUTER JOIN u USING ({}) AS {}",
        &[Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-join-parens",
        From,
        "SELECT * FROM (t JOIN u ON {}) AS {}",
        &[Expr, Name],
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
    stmt(
        "from-unnest-ordinality",
        From,
        "SELECT * FROM unnest({}, {}) WITH ORDINALITY AS {} ({})",
        &[Expr, Expr, Name, Name],
        ANYWHERE,
    ),
    stmt(
        "from-rows-from",
        From,
        "SELECT * FROM ROWS FROM (f({}), g() AS ({} int)) WITH ORDINALITY",
        &[Expr, Name],
        ANYWHERE,
    ),
    stmt(
        "from-values",
        From,
        "SELECT * FROM (VALUES ({}, {})) AS x (y, z)",
        &[Expr, Expr],
        ANYWHERE,
    ),
];
