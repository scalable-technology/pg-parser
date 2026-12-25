//! Lane M2e-6, parser/sqlfunc.rs: the SQL-syntax functions EXTRACT,
//! NORMALIZE, OVERLAY, POSITION, SUBSTRING, TREAT and TRIM.

use super::{special, Lane::SqlFunc, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special("extract", SqlFunc, "extract(year from {})", None),
    special(
        "substring-from-for",
        SqlFunc,
        "substring({} from 1 for 2)",
        Some("substring({} from 1 for 2)"),
    ),
    special(
        "substring-similar",
        SqlFunc,
        "substring({} similar 'x' escape '#')",
        None,
    ),
    special("trim-both", SqlFunc, "trim(both 'x' from {})", None),
    special("position", SqlFunc, "position({} in 'a')", None),
    special("overlay", SqlFunc, "overlay({} placing 'x' from 1)", None),
    special("normalize", SqlFunc, "normalize({}, nfc)", None),
    special("treat", SqlFunc, "treat({} as int)", None),
];
