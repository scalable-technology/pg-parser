//! Unit tests of the table statements (M4a-4) that need no oracle: the
//! depth bound on a small stack. crates/pg-parser-oracle/tests/
//! ddl_table.rs compares every built statement with the oracle.

use crate::error::Error;
use crate::parse;

/// A 256 KiB stack, as the parser's own small-stack tests use.
const SMALL_STACK: usize = 256 * 1024;

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(f)
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked")
}

/// `prefix`, `depth` nested `(`, the `inner` expression, as many `)`,
/// then `suffix`.
fn nested(prefix: &str, depth: usize, inner: &str, suffix: &str) -> String {
    let mut sql = String::from(prefix);
    sql.push_str(&"(".repeat(depth));
    sql.push_str(inner);
    sql.push_str(&")".repeat(depth));
    sql.push_str(suffix);
    sql
}

/// Every expression slot of the table statements, nested at the bound,
/// just past it and far past it, returns `Ok` or `RecursionLimit` on a
/// 256 KiB stack in a debug build, never a stack overflow (which aborts
/// the test process). The lists around them (columns, constraints,
/// commands) are loops, so only the expression parser recurses.
#[test]
fn deep_expressions_in_table_statements_are_bounded_on_a_small_stack() {
    let slots: [(&str, &str); 11] = [
        ("CREATE TABLE t (a int CHECK (", "))"),
        ("CREATE TABLE t (a int DEFAULT ", ")"),
        ("CREATE TABLE t (a int GENERATED ALWAYS AS (", ") STORED)"),
        ("CREATE TABLE t (CHECK (", ") NOT VALID)"),
        ("CREATE TABLE p PARTITION OF q FOR VALUES IN (", ")"),
        ("CREATE TABLE t (a int) PARTITION BY RANGE ((", "))"),
        ("ALTER TABLE t ALTER a SET DEFAULT ", ""),
        ("ALTER TABLE t ALTER a TYPE int USING ", ""),
        ("ALTER TABLE t ADD CHECK (", ")"),
        // The DEFAULT that ends at the end of input or at COLLATE is read
        // twice (table_column.rs, `table_default_b_expr`): both bounded.
        ("ALTER TABLE t ADD a int DEFAULT ", ""),
        ("CREATE TABLE t (a text DEFAULT ", " COLLATE \"C\")"),
    ];
    for (prefix, suffix) in slots {
        for depth in [200, 256, 257, 10_000] {
            for inner in ["1", "a + 1"] {
                let sql = nested(prefix, depth, inner, suffix);
                let result = on_small_stack(move || parse(&sql).map(|_| ()));
                assert!(
                    matches!(result, Ok(()) | Err(Error::RecursionLimit { .. })),
                    "{prefix}..{suffix} at depth {depth}: {result:?}"
                );
                // Well inside the bound the statement is built whole, so
                // the slot really reached the expression parser.
                if depth == 200 {
                    assert_eq!(result, Ok(()), "{prefix}..{suffix} at depth 200");
                }
            }
        }
    }
}

/// A long flat list of columns, constraints and commands parses without
/// any recursion: the depth bound never fires on a wide statement.
#[test]
fn wide_table_statements_are_not_a_recursion_limit() {
    let mut create = String::from("CREATE TABLE t (");
    for i in 0..2_000 {
        if i > 0 {
            create.push_str(", ");
        }
        create.push_str(&format!("c{i} int NOT NULL DEFAULT {i} CHECK (c{i} > 0)"));
    }
    create.push(')');
    let mut alter = String::from("ALTER TABLE t ");
    for i in 0..2_000 {
        if i > 0 {
            alter.push_str(", ");
        }
        alter.push_str(&format!("ADD COLUMN c{i} int, ENABLE ROW LEVEL SECURITY"));
    }
    for sql in [create, alter] {
        let result = on_small_stack(move || parse(&sql).map(|r| r.protobuf.stmts.len()));
        assert_eq!(result, Ok(1));
    }
}
