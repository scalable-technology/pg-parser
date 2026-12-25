//! Lane M2e-8, parser/sublink.rs: subqueries in expressions (a scalar
//! subquery, EXISTS, `ARRAY (SELECT ...)`, IN and ANY/ALL over a subquery).
//! M3 builds the SELECT inside them.

use super::{special, Lane::Sublink, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special(
        "scalar-subquery",
        Sublink,
        "(SELECT {})",
        Some("(SELECT {})"),
    ),
    special("subquery-subscript", Sublink, "(SELECT {})[1]", None),
    special("exists", Sublink, "EXISTS (SELECT {})", None),
    special("array-subquery", Sublink, "ARRAY(SELECT {})", None),
    special("in-subquery", Sublink, "{} IN (SELECT 1)", None),
    special("not-in-subquery", Sublink, "{} NOT IN (SELECT 1)", None),
    special("any-subquery", Sublink, "{} = ANY (SELECT 1)", None),
    special("all-subquery", Sublink, "{} > ALL (SELECT 1)", None),
];
