//! Lane M2e-6, parser/sqlfunc.rs: the SQL-syntax functions EXTRACT,
//! NORMALIZE, OVERLAY, POSITION, SUBSTRING, TREAT and TRIM.

use super::{special, Lane::SqlFunc, SpecialForm};

// M2e-6: a row for each gram.y alternative (each `extract_arg` kind, each
// `substr_list` and `trim_list` alternative, the plain calls), every
// expression a slot but where a constant keeps a row apart. POSITION's
// operands are `b_expr`s, where the operand family's DEFAULT, `NOT`, IS
// forms and the other `a_expr`-only operands are rejected.
pub const FORMS: &[SpecialForm] = &[
    special(
        "extract",
        SqlFunc,
        "extract(year from {})",
        Some("extract(year from {})"),
    ),
    special("extract-ident", SqlFunc, "extract(epoch from {})", None),
    special("extract-sconst", SqlFunc, "extract('dow' from {})", None),
    special("extract-param", SqlFunc, "extract($1 from {})", None),
    special(
        "substring-from-for",
        SqlFunc,
        "substring({} from 1 for 2)",
        Some("substring({} from 1 for 2)"),
    ),
    special(
        "substring-for-from",
        SqlFunc,
        "substring({} for {} from {})",
        None,
    ),
    special(
        "substring-from",
        SqlFunc,
        "substring({} from {})",
        Some("substring({} from 1)"),
    ),
    special("substring-for", SqlFunc, "substring({} for {})", None),
    special(
        "substring-similar",
        SqlFunc,
        "substring({} similar {} escape {})",
        Some("substring({} similar 'x' escape '#')"),
    ),
    special(
        "substring-call",
        SqlFunc,
        "substring({}, {})",
        Some("substring({}, 1)"),
    ),
    special(
        "trim-both",
        SqlFunc,
        "trim(both 'x' from {})",
        Some("trim(both {} from x)"),
    ),
    special(
        "trim-leading",
        SqlFunc,
        "trim(leading {} from {}, {})",
        None,
    ),
    special("trim-trailing-list", SqlFunc, "trim(trailing {}, {})", None),
    special("trim-from", SqlFunc, "trim(from {}, {})", None),
    special("trim-list", SqlFunc, "trim({}, {})", Some("trim({})")),
    special(
        "position",
        SqlFunc,
        "position({} in 'a')",
        Some("position({} in 'a')"),
    ),
    special(
        "position-in",
        SqlFunc,
        "position('a' in {})",
        Some("position('a' in {})"),
    ),
    special(
        "overlay",
        SqlFunc,
        "overlay({} placing 'x' from 1)",
        Some("overlay({} placing 'x' from 1)"),
    ),
    special(
        "overlay-for",
        SqlFunc,
        "overlay({} placing {} from {} for {})",
        None,
    ),
    special("overlay-call", SqlFunc, "overlay({}, {})", None),
    special(
        "normalize",
        SqlFunc,
        "normalize({}, nfc)",
        Some("normalize({}, nfc)"),
    ),
    special("normalize-bare", SqlFunc, "normalize({})", None),
    special(
        "treat",
        SqlFunc,
        "treat({} as int)",
        Some("treat({} as int)"),
    ),
    special(
        "treat-typmods",
        SqlFunc,
        "treat({} as numeric({}, 2))",
        None,
    ),
];
