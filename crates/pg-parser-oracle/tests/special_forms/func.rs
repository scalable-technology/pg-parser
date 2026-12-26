//! Lane M2e-2 and M2e-3, parser/func.rs: function calls (gram.y
//! `func_application`, `func_arg_expr`, `func_expr` with
//! `within_group_clause`, `filter_clause` and `over_clause`) and their
//! `sortby_list` (parser/sort.rs). M2e-3 built every decoration but `OVER`
//! (M3), so `call-filter-over` stays Unsupported at its `OVER`.

use super::{special, Lane::Func, SpecialForm};

pub const FORMS: &[SpecialForm] = &[
    special("call-empty", Func, "f()", None),
    special("call-arg", Func, "f({})", Some("f({})")),
    special("call-qualified", Func, "s.f({}, 1)", Some("s.f({}, 1)")),
    special("call-star", Func, "count(*)", None),
    special("call-named", Func, "f(a => {})", Some("f(a => {})")),
    special(
        "call-named-colon",
        Func,
        "f(x := {}, left => {})",
        Some("f(x := 1, left => {})"),
    ),
    special(
        "call-named-unicode",
        Func,
        "f(U&\"q\" => {})",
        Some("f(U&\"q\" => {})"),
    ),
    special(
        "call-named-uescape",
        Func,
        "f({}, U&\"a!0062\" UESCAPE '!' := {})",
        Some("f(1, U&\"a!0062\" UESCAPE '!' := {})"),
    ),
    special(
        "call-named-positional",
        Func,
        "f(a => {}, {})",
        Some("f(a => 1, {})"),
    ),
    special(
        "call-variadic",
        Func,
        "f(VARIADIC {})",
        Some("f(VARIADIC {})"),
    ),
    special(
        "call-variadic-last",
        Func,
        "f({}, VARIADIC b => {})",
        Some("f(1, VARIADIC b => {})"),
    ),
    special(
        "call-variadic-order",
        Func,
        "f(VARIADIC {} ORDER BY {})",
        Some("f(VARIADIC 1 ORDER BY {})"),
    ),
    special(
        "call-distinct",
        Func,
        "count(DISTINCT {})",
        Some("count(DISTINCT {})"),
    ),
    special(
        "call-order-by",
        Func,
        "string_agg({}, ',' ORDER BY 1)",
        Some("string_agg({}, ',' ORDER BY 1)"),
    ),
    special(
        "call-distinct-order",
        Func,
        "string_agg(DISTINCT {}, ',' ORDER BY {} DESC NULLS LAST)",
        Some("string_agg(DISTINCT a, ',' ORDER BY {} DESC NULLS LAST)"),
    ),
    special(
        "call-order-list",
        Func,
        "f(ALL {} ORDER BY {} ASC, {} NULLS FIRST)",
        Some("f(ALL 1 ORDER BY 1 ASC, {} NULLS FIRST)"),
    ),
    special(
        "call-order-using",
        Func,
        "f({} ORDER BY {} USING <)",
        Some("f(1 ORDER BY {} USING <)"),
    ),
    special(
        "call-order-using-operator",
        Func,
        "f({} ORDER BY {} USING OPERATOR(pg_catalog.<) NULLS LAST)",
        Some("f(1 ORDER BY {} USING OPERATOR(pg_catalog.<) NULLS LAST)"),
    ),
    special(
        "call-filter",
        Func,
        "count(*) FILTER (WHERE {})",
        Some("count(*) FILTER (WHERE {})"),
    ),
    special(
        "call-filter-args",
        Func,
        "f({}, {}) FILTER (WHERE {} > 1)",
        Some("f(1, 2) FILTER (WHERE {} > 1)"),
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
        Some("percentile_cont(0.5) WITHIN GROUP (ORDER BY {})"),
    ),
    special(
        "call-within-filter",
        Func,
        "percentile_cont({}) WITHIN GROUP (ORDER BY {} USING >) FILTER (WHERE {})",
        Some("percentile_cont(0.5) WITHIN GROUP (ORDER BY {} USING >) FILTER (WHERE true)"),
    ),
];
