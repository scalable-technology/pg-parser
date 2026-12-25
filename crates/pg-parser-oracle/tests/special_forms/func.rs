//! Lane M2e-2 and M2e-3, parser/func.rs: function calls (gram.y
//! `func_application`, `func_arg_expr`, `func_expr` with
//! `within_group_clause`, `filter_clause` and `over_clause`).

use super::{special, Lane::Func, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special("call-empty", Func, "f()", None),
    special("call-arg", Func, "f({})", Some("f({})")),
    special("call-qualified", Func, "s.f({}, 1)", Some("s.f({}, 1)")),
    special("call-star", Func, "count(*)", None),
    special("call-named", Func, "f(a => {})", None),
    special("call-variadic", Func, "f(VARIADIC {})", None),
    special("call-distinct", Func, "count(DISTINCT {})", None),
    special(
        "call-order-by",
        Func,
        "string_agg({}, ',' ORDER BY 1)",
        None,
    ),
    special(
        "call-filter-over",
        Func,
        "f({}) FILTER (WHERE true) OVER ()",
        None,
    ),
    special(
        "call-within-group",
        Func,
        "percentile_cont(0.5) WITHIN GROUP (ORDER BY {})",
        None,
    ),
];
