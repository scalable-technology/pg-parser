//! Unit tests of the routine statements (M4a-5). The trees are compared
//! with the oracle itself in crates/pg-parser-oracle/tests/ddl_routine.rs;
//! these pin the values gram.y's action code computes (trigger bits,
//! `TableFuncTypeName`, the `TriggerFuncArg` strings) and the depth bound
//! on a small stack in a debug build.

use crate::error::Error;
use crate::parser::parse;
use crate::protobuf::{node, CreateFunctionStmt, CreateTrigStmt, Node};

fn stmt(sql: &str) -> Node {
    let tree = parse(sql).unwrap_or_else(|e| panic!("{sql:?}: {e}"));
    let [raw] = tree.protobuf.stmts.as_slice() else {
        panic!("{sql:?}: one statement");
    };
    raw.stmt.as_deref().cloned().expect("a statement node")
}

fn trigger(sql: &str) -> CreateTrigStmt {
    match stmt(sql).node {
        Some(node::Node::CreateTrigStmt(t)) => *t,
        other => panic!("{sql:?}: {other:?}"),
    }
}

fn function(sql: &str) -> CreateFunctionStmt {
    match stmt(sql).node {
        Some(node::Node::CreateFunctionStmt(f)) => *f,
        other => panic!("{sql:?}: {other:?}"),
    }
}

fn sval(n: &Node) -> &str {
    match &n.node {
        Some(node::Node::String(s)) => &s.sval,
        other => panic!("not a String: {other:?}"),
    }
}

/// `timing` and `events` as the oracle prints them (trigger.h bits).
#[test]
fn trigger_bits_match_the_oracle() {
    let t = trigger(
        "CREATE TRIGGER t INSTEAD OF DELETE OR UPDATE OF a OR INSERT OR TRUNCATE ON v FOR ROW EXECUTE PROCEDURE f()",
    );
    assert_eq!((t.timing, t.events, t.row), (64, 60, true));
    assert_eq!(t.columns.iter().map(sval).collect::<Vec<_>>(), ["a"]);
    let t = trigger("CREATE TRIGGER t BEFORE UPDATE ON a EXECUTE FUNCTION f()");
    assert_eq!((t.timing, t.events, t.row), (2, 16, false));
    let t = trigger(
        "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON a INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION f()",
    );
    assert_eq!(
        (
            t.timing,
            t.events,
            t.row,
            t.isconstraint,
            t.deferrable,
            t.initdeferred
        ),
        (0, 4, true, true, true, true)
    );
}

/// `TriggerFuncArg`: an `Iconst` in decimal, an `FCONST` as written, a
/// string's value, a keyword's name; an empty first argument before `,`.
#[test]
fn trigger_args_are_strings() {
    let t = trigger(
        "CREATE TRIGGER t AFTER INSERT ON a EXECUTE FUNCTION f(, 0x10, 1_000, 99999999999, 1.5e3, 'x', select, \"Q\")",
    );
    assert_eq!(
        t.args.iter().map(sval).collect::<Vec<_>>(),
        ["16", "1000", "99999999999", "1.5e3", "x", "select", "Q"]
    );
}

/// `TableFuncTypeName`: one column is `SETOF` its type, more are `SETOF
/// pg_catalog.record`, both at the `TABLE` keyword.
#[test]
fn table_function_return_types() {
    let sql = "CREATE FUNCTION f() RETURNS TABLE (a int[]) AS ''";
    let ret = function(sql).return_type.expect("a return type");
    assert!(ret.setof);
    assert_eq!(ret.location, 28);
    assert_eq!(ret.array_bounds.len(), 1);
    let ret = function("CREATE FUNCTION f() RETURNS TABLE (a int, b text) AS ''")
        .return_type
        .expect("a return type");
    assert!(ret.setof);
    assert_eq!(
        ret.names.iter().map(sval).collect::<Vec<_>>(),
        ["pg_catalog", "record"]
    );
    assert_eq!((ret.location, ret.typemod), (28, -1));
}

/// gram.y's action-code errors are syntax errors.
#[test]
fn action_code_errors_are_syntax_errors() {
    for sql in [
        "CREATE TRIGGER t BEFORE INSERT OR INSERT ON a EXECUTE FUNCTION f()",
        "CREATE OR REPLACE CONSTRAINT TRIGGER t AFTER INSERT ON a FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON a NOT DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON a NOT VALID FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE FUNCTION f(out a int) RETURNS TABLE (b int)",
        "CREATE TEMP FUNCTION f() AS ''",
    ] {
        assert!(
            matches!(parse(sql), Err(Error::Syntax { .. })),
            "{sql:?}: {:?}",
            parse(sql)
        );
    }
}

/// The thread stack of the depth tests, as parser/mod.rs's tests use.
const SMALL_STACK: usize = 256 * 1024;

/// After a `RETURN` body, a keyword that starts a function option is a
/// syntax error at the keyword (the oracle, for every operand ending);
/// `NOT` still continues the expression.
#[test]
fn options_after_a_return_body_are_syntax_errors() {
    for (sql, offset) in [
        ("CREATE FUNCTION f() RETURNS int RETURN 1 LANGUAGE sql", 41),
        ("CREATE FUNCTION f() RETURNS int RETURN a STRICT", 41),
        (
            "CREATE FUNCTION f() RETURNS int RETURN NULL::char SET x = 1",
            50,
        ),
        ("CREATE FUNCTION f() RETURNS int RETURN f() AS 'x'", 43),
        ("CREATE FUNCTION f() RETURNS int RETURN 1 RETURN 2", 41),
    ] {
        assert!(
            matches!(parse(sql), Err(Error::Syntax { offset: o, .. }) if o == offset),
            "{sql}: {:?}",
            parse(sql)
        );
    }
    assert!(parse("CREATE FUNCTION f() RETURNS bool RETURN 'a' NOT LIKE 'b'").is_ok());
}

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(f)
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked")
}

/// A trigger `WHEN`, an argument `DEFAULT` and a `RETURN` expression,
/// each nested far past `max_depth`, end at the bound on a 256 KiB stack
/// (a debug build), never in a stack overflow; at a depth under the bound
/// they parse.
#[test]
fn deep_routine_expressions_hit_the_bound_on_a_small_stack() {
    let forms: [fn(&str) -> String; 4] = [
        |e| format!("CREATE TRIGGER t AFTER INSERT ON a WHEN ({e}) EXECUTE FUNCTION f()"),
        |e| format!("CREATE FUNCTION f(a int DEFAULT {e}) AS ''"),
        |e| format!("CREATE FUNCTION f() RETURN {e}"),
        |e| format!("CREATE FUNCTION f() RETURNS int RETURN 1 + {e}"),
    ];
    for form in forms {
        for (depth, deep) in [(100_000, true), (200, false)] {
            let expr = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
            let sql = form(&expr);
            let result = on_small_stack(move || parse(&sql).map(|_| ()));
            if deep {
                assert!(
                    matches!(result, Err(Error::RecursionLimit { limit: 256, .. })),
                    "{depth}: {result:?}"
                );
            } else {
                assert_eq!(result, Ok(()), "{depth}");
            }
        }
        let minus = format!("{}1", "- ".repeat(100_000));
        let sql = form(&minus);
        let result = on_small_stack(move || parse(&sql).map(|_| ()));
        assert!(
            matches!(result, Ok(()) | Err(Error::RecursionLimit { .. })),
            "prefix minus: {result:?}"
        );
    }
}
