//! Lane M2e-8, parser/sublink.rs: subqueries in expressions (a scalar
//! subquery, EXISTS, `ARRAY (SELECT ...)`, IN and ANY/ALL over a subquery)
//! over the seed SELECT (a target list). M3 builds the rest of the SELECT
//! inside them; the rows from `subquery-where` on hold M3a-1's clauses.

use super::{special, Lane::Sublink, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special(
        "scalar-subquery",
        Sublink,
        "(SELECT {})",
        Some("(SELECT {})"),
    ),
    special("subquery-subscript", Sublink, "(SELECT {})[1]", None),
    special(
        "exists",
        Sublink,
        "EXISTS (SELECT {})",
        Some("EXISTS (SELECT {})"),
    ),
    special(
        "array-subquery",
        Sublink,
        "ARRAY(SELECT {})",
        Some("ARRAY(SELECT {})"),
    ),
    special(
        "in-subquery",
        Sublink,
        "{} IN (SELECT 1)",
        Some("1 IN (SELECT {})"),
    ),
    special("not-in-subquery", Sublink, "{} NOT IN (SELECT 1)", None),
    special("any-subquery", Sublink, "{} = ANY (SELECT 1)", None),
    special("all-subquery", Sublink, "{} > ALL (SELECT 1)", None),
    // M2e-8 (16 rows: the gate's self-test, gate_fails_on_every_failure_bucket,
    // takes 16 a lane): `((SELECT ...))` is one SubLink at its outer `(`; an IN or ANY whose subquery is in more
    // parentheses; the subquery's own target in each slot; a target list
    // of two with a label.
    special(
        "subquery-parens",
        Sublink,
        "((SELECT {}))",
        Some("((SELECT {}))"),
    ),
    special("exists-parens", Sublink, "EXISTS ((SELECT {}))", None),
    special("in-subquery-target", Sublink, "{} IN (SELECT {})", None),
    special(
        "any-subquery-parens",
        Sublink,
        "{} = ANY ((SELECT {}))",
        Some("1 = ANY ((SELECT {}))"),
    ),
    special(
        "like-any-subquery",
        Sublink,
        "{} LIKE ANY (SELECT 'x')",
        None,
    ),
    special(
        "subquery-two-targets",
        Sublink,
        "(SELECT {}, {} AS x)",
        None,
    ),
    special("subquery-empty", Sublink, "(SELECT)", None),
    special("subquery-star", Sublink, "(SELECT *)", None),
    // M3a-1: a subquery with the clauses parser/select.rs builds, as an
    // operand of every operator form, the BETWEEN lower bound included.
    special(
        "subquery-where",
        Sublink,
        "(SELECT {} WHERE {})",
        Some("(SELECT a WHERE {})"),
    ),
    special(
        "exists-group-having",
        Sublink,
        "EXISTS (SELECT {} GROUP BY {} HAVING {})",
        None,
    ),
    special(
        "subquery-distinct-on",
        Sublink,
        "(SELECT DISTINCT ON ({}) {})",
        None,
    ),
    special(
        "in-subquery-grouping-sets",
        Sublink,
        "{} IN (SELECT 1 GROUP BY GROUPING SETS (({}), ROLLUP ({})))",
        None,
    ),
    special("subquery-into", Sublink, "(SELECT {} INTO x)", None),
];
