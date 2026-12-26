//! The 256 KiB stack checks of M3a-1's nesting shapes
//! ([`common::stack::check_frame`]): grouping sets inside grouping sets,
//! ROLLUP over calls and parentheses, and a subquery nested through each
//! clause of its SELECT (WHERE, HAVING, GROUP BY, DISTINCT ON, ROLLUP,
//! GROUPING SETS), and (M3a-5) a subquery in a VALUES item through each
//! subquery form. Each mix is parsed and dropped in a child process at
//! `max_depth`, one repeat past it, and 10^5 repeats.
//!
//! Measured (M3a-1, debug build, aarch64 macOS; parser/select.rs
//! `deepest_clause_nesting_on_a_small_stack`, the depth bound lifted): see
//! parser/select.rs's module doc for the bytes a level.

mod common;

use common::stack::{self, Frame, Shape};

/// The child side of the checker ([`stack::child_main`]): does nothing in
/// a normal run.
#[test]
fn stack_child() {
    stack::child_main();
}

const fn shape(
    name: &'static str,
    open: &'static str,
    close: &'static str,
    levels: usize,
) -> Shape {
    Shape {
        name,
        open,
        close,
        levels,
        flat: false,
    }
}

fn check(frame: &Frame, shapes: &[Shape]) {
    let report = stack::check_frame("stack_child", frame, shapes, &[]);
    assert!(report.failures.is_empty(), "{}", report.failures.join("\n"));
    println!("{}: {report:?}", stack::mix_name(shapes));
    let mixes = stack::mixes(shapes.len()).len();
    // Every mix is RecursionLimit at 10^5 repeats: none is flat.
    assert_eq!(report.limited[2], mixes, "{report:?}");
}

/// `GROUPING SETS (GROUPING SETS (...))`: no recursion (the open sets wait
/// on a stack), one nesting level and one node each.
#[test]
fn nested_grouping_sets_on_a_small_stack() {
    let frame = Frame {
        outer: "SELECT a GROUP BY {}",
        base: "a",
    };
    check(&frame, &[shape("grouping-sets", "GROUPING SETS (", ")", 1)]);
}

/// `ROLLUP (ROLLUP (...))` (a set over calls named rollup) and
/// parentheses in a GROUP BY item, singly and alternated.
#[test]
fn rollup_and_parens_in_group_by_on_a_small_stack() {
    let frame = Frame {
        outer: "SELECT a GROUP BY {}",
        base: "a",
    };
    check(
        &frame,
        &[
            shape("rollup", "ROLLUP (", ")", 1),
            shape("paren", "(", ")", 1),
        ],
    );
}

/// A subquery nested through each clause of its SELECT: one level for the
/// subquery's `(`, one more for the `(` of DISTINCT ON, ROLLUP and
/// GROUPING SETS.
#[test]
fn subqueries_through_clauses_on_a_small_stack() {
    let frame = Frame {
        outer: "SELECT {}",
        base: "1",
    };
    check(
        &frame,
        &[
            shape("where", "(SELECT a WHERE ", ")", 1),
            shape("having", "(SELECT a HAVING ", ")", 1),
            shape("group", "(SELECT a GROUP BY ", ")", 1),
            shape("distinct-on", "(SELECT DISTINCT ON (", ") a)", 2),
            shape("rollup-sub", "(SELECT a GROUP BY ROLLUP (", "))", 2),
            shape("sets-sub", "(SELECT a GROUP BY GROUPING SETS (", "))", 2),
        ],
    );
}

/// M3a-5: a subquery in a VALUES item, nested through each subquery
/// form that takes a VALUES list: a scalar subquery, IN, EXISTS, ARRAY
/// and a FROM item. Each opens the row's level and its subquery's (IN
/// over a subquery opens two, parser/operators.rs; a FROM item's
/// subquery one more, inside its scalar subquery).
#[test]
fn values_through_subqueries_on_a_small_stack() {
    let frame = Frame {
        outer: "VALUES ({})",
        base: "1",
    };
    check(
        &frame,
        &[
            shape("values", "(VALUES (", "))", 2),
            shape("in-values", "1 IN (VALUES (", "))", 3),
            shape("exists-values", "EXISTS (VALUES (", "))", 2),
            shape("array-values", "ARRAY(VALUES (", "))", 2),
            shape("from-values", "(SELECT * FROM (VALUES (", ")) s)", 3),
        ],
    );
}
