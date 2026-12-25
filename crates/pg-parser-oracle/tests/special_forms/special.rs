//! Lane M2e-4 and M2e-5, parser/special.rs: `CASE` (gram.y `case_expr`),
//! COALESCE, NULLIF, GREATEST, LEAST, `COLLATION FOR`, GROUPING,
//! MERGE_ACTION and the SQL value functions.

use super::{special, Lane::Special, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special(
        "case-searched",
        Special,
        "CASE WHEN {} THEN 1 END",
        Some("CASE WHEN {} THEN 1 END"),
    ),
    // M2e-4: with case-searched's condition, every part of a CASE is a
    // slot: the arg, a result and the default (written when the lane took 10
    // rows of at most 3 slots, special_forms.rs).
    special(
        "case-simple",
        Special,
        "CASE {} WHEN 1 THEN {} ELSE {} END",
        Some("CASE {} WHEN 1 THEN 2 ELSE 3 END"),
    ),
    special(
        "coalesce",
        Special,
        "coalesce({}, 1)",
        Some("coalesce({}, 1)"),
    ),
    special("nullif", Special, "nullif({}, 1)", None),
    special("greatest", Special, "greatest({}, 1)", None),
    special("current-date", Special, "current_date", None),
    special("current-time-precision", Special, "current_time(3)", None),
    special("collation-for", Special, "collation for ({})", None),
    special("grouping", Special, "grouping({})", None),
    special("merge-action", Special, "merge_action()", None),
];
