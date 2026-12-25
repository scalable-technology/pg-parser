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
];
