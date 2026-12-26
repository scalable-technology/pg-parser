//! Unit tests of the security statements (M4a-2) that need no oracle: the
//! recursion bound inside a policy expression, and the action errors whose
//! messages the oracle prints. The trees themselves are compared with the
//! oracle in crates/pg-parser-oracle/tests/ddl_security.rs.

use crate::error::Error;
use crate::parser::{parse, ParserOptions};

/// The thread stack the depth tests run on (parser/mod.rs: 256 nested
/// parentheses need under 128 KiB in a debug build).
const SMALL_STACK: usize = 256 * 1024;

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(f)
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked")
}

/// A `CREATE POLICY` whose `USING` holds `depth` nested parentheses around
/// a comparison chain, and a `WITH CHECK` of `depth` unary minus signs.
fn deep_policy(depth: usize) -> String {
    format!(
        "CREATE POLICY p ON t USING ({open}a = 1 AND b = {minus}1{close}) WITH CHECK ({open}NOT {nots}true{close})",
        open = "(".repeat(depth),
        close = ")".repeat(depth),
        minus = "- ".repeat(depth),
        nots = "NOT ".repeat(depth),
    )
}

/// Deeply nested policy expressions are `Ok` or `RecursionLimit` on a
/// 256 KiB thread, never a stack overflow: the bound is enforced inside
/// `USING (...)` and `WITH CHECK (...)` too. 5000 levels is twenty times
/// the bound; a far larger input only adds lexing time, which slowed the
/// suite's timing tests running beside it.
#[test]
fn deep_policy_expressions_are_bounded_on_a_small_stack() {
    for depth in [1usize, 100, 200, 254, 255, 256, 257, 1_000, 5_000] {
        let sql = deep_policy(depth);
        let result = on_small_stack(move || parse(&sql).map(|_| ()));
        assert!(
            matches!(result, Ok(()) | Err(Error::RecursionLimit { .. })),
            "depth {depth}: {result:?}"
        );
    }
    let shallow = on_small_stack(|| parse(&deep_policy(10)).map(|_| ()));
    assert_eq!(shallow, Ok(()));
    let deep = on_small_stack(|| parse(&deep_policy(5_000)).map(|_| ()));
    assert!(
        matches!(deep, Err(Error::RecursionLimit { limit: 256, .. })),
        "{deep:?}"
    );
}

/// The same bound with a smaller `max_depth`: a policy's parentheses count.
#[test]
fn policy_parentheses_count_toward_max_depth() {
    let opts = ParserOptions { max_depth: 8 };
    let ok = crate::parser::parse_with_options("CREATE POLICY p ON t USING ((((((a))))))", opts);
    assert!(ok.is_ok(), "{ok:?}");
    let deep =
        crate::parser::parse_with_options("CREATE POLICY p ON t USING ((((((((((a))))))))))", opts);
    assert!(
        matches!(deep, Err(Error::RecursionLimit { limit: 8, .. })),
        "{deep:?}"
    );
}

/// The errors gram.y's actions raise, with PostgreSQL's messages, at the
/// token the action names (the oracle's messages).
#[test]
fn action_errors_carry_postgres_messages() {
    for (sql, message, offset) in [
        ("CREATE ROLE a foo", "unrecognized role option \"foo\"", 14),
        (
            "CREATE ROLE a \"SUPERUSER\"",
            "unrecognized role option \"SUPERUSER\"",
            14,
        ),
        (
            "ALTER ROLE a WITH LOGIN bar",
            "unrecognized role option \"bar\"",
            24,
        ),
        (
            "CREATE ROLE a UNENCRYPTED PASSWORD 'x'",
            "UNENCRYPTED PASSWORD is no longer supported",
            14,
        ),
        (
            "CREATE POLICY p ON t AS foo",
            "unrecognized row security option \"foo\"",
            24,
        ),
        (
            "CREATE POLICY p ON t AS \"PERMISSIVE\"",
            "unrecognized row security option \"PERMISSIVE\"",
            24,
        ),
        (
            "GRANT SELECT ON t TO none",
            "role name \"none\" is reserved",
            21,
        ),
        ("CREATE ROLE public", "role name \"public\" is reserved", 12),
        (
            "ALTER ROLE current_user RENAME TO b",
            "CURRENT_USER cannot be used as a role name here",
            11,
        ),
    ] {
        let result = parse(sql);
        assert!(
            matches!(&result, Err(Error::Syntax { message: m, offset: o }) if m == message && *o == offset),
            "{sql:?}: {result:?}"
        );
    }
}
