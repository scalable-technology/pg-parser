//! The oracle must decode deep parse trees.
//!
//! `pg_query::parse` returns its tree as protobuf, which prost decodes with a
//! default recursion limit of 100 nested messages. A left-deep chain such as
//! `SELECT 1 + 1 + ...` nests two messages per operator (`Node` -> `AExpr`),
//! so the default limit fails at about 50 terms with "failed to decode
//! Protobuf message", and the oracle would call PostgreSQL-valid SQL
//! "rejected". The oracle enables prost's `no-recursion-limit` feature; these
//! tests prove that it reaches the prost that pg_query uses.

use pg_query::NodeEnum;

/// Each test parses on its own thread with this stack. The C parser and the
/// recursive prost decoder both use the calling thread's stack.
const STACK: usize = 64 * 1024 * 1024;

fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(f)
        .expect("spawn test thread")
        .join()
        .expect("test thread panicked")
}

fn chained_plus(terms: usize) -> String {
    let mut sql = String::from("SELECT 1");
    for _ in 1..terms {
        sql.push_str(" + 1");
    }
    sql
}

/// Depth of the left-deep `AExpr` chain in the first target of a one-statement
/// `SELECT`. Iterative, so the walk itself never recurses.
fn lexpr_depth(result: &pg_query::ParseResult) -> usize {
    let [raw] = result.protobuf.stmts.as_slice() else {
        panic!(
            "expected one statement, got {}",
            result.protobuf.stmts.len()
        );
    };
    let Some(NodeEnum::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
        panic!("expected SelectStmt");
    };
    let [target] = select.target_list.as_slice() else {
        panic!("expected one target, got {}", select.target_list.len());
    };
    let Some(NodeEnum::ResTarget(res)) = target.node.as_ref() else {
        panic!("expected ResTarget");
    };
    let mut depth = 0;
    let mut node = res.val.as_deref();
    while let Some(NodeEnum::AExpr(expr)) = node.and_then(|n| n.node.as_ref()) {
        depth += 1;
        node = expr.lexpr.as_deref();
    }
    depth
}

fn assert_parses_to_depth(terms: usize) {
    let sql = chained_plus(terms);
    let result = on_big_stack(move || {
        let parsed = pg_query::parse(&sql).map(|r| lexpr_depth(&r));
        parsed.map_err(|e| e.to_string())
    });
    match result {
        Ok(depth) => assert_eq!(depth, terms - 1, "{terms} terms"),
        Err(e) => panic!("{terms} terms: pg_query::parse failed: {e}"),
    }
}

/// 50 terms is just past the default prost limit (40 decodes, 50 does not).
#[test]
fn fifty_chained_plus_terms_decode() {
    assert_parses_to_depth(50);
}

/// 200 terms: four times past the default limit, well below the size that
/// overflows the C parser's stack (about 4000 terms).
#[test]
fn two_hundred_chained_plus_terms_decode() {
    assert_parses_to_depth(200);
}
