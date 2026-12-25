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
    // M2e-5: every argument of each form is a slot, and each form with
    // arguments nests; each SQL value function has its row (the bare
    // `localtimestamp` shares its code with the other three time
    // functions, and its `(p)` form has a row).
    special("nullif", Special, "nullif({}, {})", Some("nullif({}, 1)")),
    special(
        "greatest",
        Special,
        "greatest({}, {})",
        Some("greatest(1, {})"),
    ),
    special("least", Special, "least({}, {}, {})", Some("least({})")),
    special(
        "grouping",
        Special,
        "grouping({}, {})",
        Some("grouping({})"),
    ),
    special(
        "collation-for",
        Special,
        "collation for ({})",
        Some("collation for ({})"),
    ),
    special("merge-action", Special, "merge_action()", None),
    special("current-date", Special, "current_date", None),
    special("current-time", Special, "current_time", None),
    special("current-time-precision", Special, "current_time(3)", None),
    special("current-timestamp", Special, "current_timestamp", None),
    special(
        "current-timestamp-precision",
        Special,
        "current_timestamp(0)",
        None,
    ),
    special("localtime", Special, "localtime", None),
    special("localtime-precision", Special, "localtime(6)", None),
    special(
        "localtimestamp-precision",
        Special,
        "localtimestamp(2147483647)",
        None,
    ),
    special("current-role", Special, "current_role", None),
    special("current-user", Special, "current_user", None),
    special("session-user", Special, "session_user", None),
    special("system-user", Special, "system_user", None),
    special("user", Special, "user", None),
    special("current-catalog", Special, "current_catalog", None),
    special("current-schema", Special, "current_schema", None),
];
