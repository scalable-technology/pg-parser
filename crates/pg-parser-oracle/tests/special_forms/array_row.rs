//! Lane M2e-7, parser/array_row.rs: `ARRAY [...]`, `ROW (...)`, the
//! implicit row `(a, b)` and `row OVERLAPS row`.

use super::{special, Lane::ArrayRow, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special("array", ArrayRow, "ARRAY[{}, 1]", Some("ARRAY[{}, 1]")),
    special("array-nested", ArrayRow, "ARRAY[[{}]]", None),
    special("array-empty", ArrayRow, "ARRAY[]", None),
    special("row", ArrayRow, "ROW({}, 1)", Some("ROW({}, 1)")),
    special("row-empty", ArrayRow, "ROW()", None),
    special("row-implicit", ArrayRow, "({}, 1)", Some("({}, 1)")),
    special("overlaps", ArrayRow, "({}, 1) OVERLAPS (2, 3)", None),
    // M2e-7 (when the harness took at most 10 rows a lane; casts, subscripts,
    // comparisons and the other row positions are in
    // corpus/sql/m2e/array_row.sql).
    special(
        "array-of-arrays",
        ArrayRow,
        "ARRAY[[{}, 1], [2]]",
        Some("ARRAY[[1], [{}]]"),
    ),
    special("row-one", ArrayRow, "ROW({})", Some("ROW({})")),
    special(
        "overlaps-explicit",
        ArrayRow,
        "ROW({}, 1) OVERLAPS ROW(2, {})",
        Some("(1, 2) OVERLAPS (1, {})"),
    ),
];
