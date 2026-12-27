//! Exact PG17 DECLARE CURSOR trees, syntax rejections, and small-stack probes.

mod common;

use common::stack::{self, Depth};
use pg_parser::protobuf::{node, DeclareCursorStmt};
use pg_parser::{Error, ParserOptions};
use pg_parser_oracle::diff_parse;

// parsenodes.h, confirmed independently with dump-ast for each option.
const FAST_PLAN: i32 = 0x0100;
const HOLD: i32 = 0x0020;
const OPTIONS: &[(&str, i32)] = &[
    ("BINARY", 0x0001),
    ("SCROLL", 0x0002),
    ("NO SCROLL", 0x0004),
    ("INSENSITIVE", 0x0008),
    ("ASENSITIVE", 0x0010),
];

fn assert_equal(sql: &str, stmts: usize) -> pg_parser::ParseResult {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql:?}: {diff:?}"
    );
    let tree = pg_parser::parse(sql).expect("accepted above");
    assert_eq!(tree.protobuf.stmts.len(), stmts, "{sql:?}");
    tree
}

fn assert_rejected(sql: &str) {
    let oracle = pg_query::parse(sql);
    assert!(
        matches!(oracle, Err(pg_query::Error::Parse(_))),
        "{sql:?}: {oracle:?}"
    );
    let pure = pg_parser::parse(sql);
    assert!(
        matches!(pure, Err(Error::Syntax { .. })),
        "{sql:?}: {pure:?}"
    );
}

fn cursor(tree: &pg_parser::ParseResult) -> &DeclareCursorStmt {
    let stmt = tree.protobuf.stmts[0].stmt.as_ref().expect("statement");
    let stmt = match stmt.node.as_ref().expect("statement node") {
        node::Node::ExplainStmt(explain) => explain.query.as_ref().expect("EXPLAIN query"),
        _ => stmt,
    };
    let Some(node::Node::DeclareCursorStmt(cursor)) = &stmt.node else {
        panic!("expected DeclareCursorStmt: {stmt:?}");
    };
    assert!(matches!(
        cursor.query.as_ref().and_then(|query| query.node.as_ref()),
        Some(node::Node::SelectStmt(_))
    ));
    cursor
}

#[test]
fn declare_cursor_options_match_the_oracle() {
    let mut combinations = Vec::new();
    // Every subset, including all conflicting options together.
    for mask in 0..1 << OPTIONS.len() {
        let mut words = Vec::new();
        let mut bits = FAST_PLAN;
        for (i, (word, bit)) in OPTIONS.iter().enumerate() {
            if mask & (1 << i) != 0 {
                words.push(*word);
                bits |= bit;
            }
        }
        combinations.push((words.join(" "), bits));
    }
    // Every ordered pair and triple, including repeated options and both
    // orders of SCROLL/NO SCROLL and ASENSITIVE/INSENSITIVE.
    for len in 2..=3 {
        for mut code in 0..OPTIONS.len().pow(len) {
            let mut words = Vec::new();
            let mut bits = FAST_PLAN;
            for _ in 0..len {
                let (word, bit) = OPTIONS[code % OPTIONS.len()];
                words.push(word);
                bits |= bit;
                code /= OPTIONS.len();
            }
            combinations.push((words.join(" "), bits));
        }
    }
    assert_eq!(combinations.len(), 182);
    for (options, bits) in combinations {
        for (hold, hold_bit) in [("", 0), ("WITH HOLD", HOLD), ("WITHOUT HOLD", 0)] {
            for explain in ["", "EXPLAIN (ANALYZE, VERBOSE, FORMAT JSON) "] {
                let sql =
                    format!("{explain}DECLARE my_cursor {options} CURSOR {hold} FOR SELECT 1");
                let tree = assert_equal(&sql, 1);
                let cursor = cursor(&tree);
                assert_eq!(cursor.portalname, "my_cursor", "{sql}");
                assert_eq!(cursor.options, bits | hold_bit, "{sql}");
            }
        }
    }
}

#[test]
fn declare_cursor_names_match_col_id() {
    for name in [
        "my_cursor",
        "MiXeD",
        "\"MiXeD\"",
        "\"select\"",
        "\"a.b\"",
        "\"a\"\"b\"",
        "U&\"d\\0061t\"",
        "U&\"c!0061\" UESCAPE '!'",
        "日本語",
        &"x".repeat(80),
    ] {
        assert_equal(&format!("DECLARE {name} CURSOR FOR SELECT 1"), 1);
    }
    // Exercise all four keyword categories in the cursor-name slot.
    for (name, category) in common::sweep::kwlist_keywords() {
        let sql = format!("DECLARE {name} CURSOR FOR SELECT 1");
        if matches!(category.as_str(), "UNRESERVED_KEYWORD" | "COL_NAME_KEYWORD") {
            assert_equal(&sql, 1);
        } else {
            assert_rejected(&sql);
        }
    }
}

#[test]
fn declare_cursor_select_forms_and_explain_match() {
    for query in [
        "SELECT 1",
        "SELECT 1 CURSOR",
        "SELECT",
        "WITH w AS (SELECT 1 AS n) SELECT n FROM w",
        "WITH RECURSIVE w(n) AS (VALUES (1) UNION ALL SELECT n + 1 FROM w WHERE n < 3) SELECT * FROM w",
        "WITH w AS (SELECT 1) VALUES (2)",
        "WITH w AS (DELETE FROM t RETURNING *) SELECT * FROM w",
        "VALUES (1), (2)",
        "TABLE public.t",
        "(SELECT 1)",
        "((VALUES (1)))",
        "(WITH w AS (SELECT 1) SELECT * FROM w)",
        "SELECT 1 UNION SELECT 2 INTERSECT SELECT 3 EXCEPT SELECT 4",
        "(SELECT 1 ORDER BY 1 LIMIT 1) UNION ALL VALUES (2) ORDER BY 1 LIMIT 2",
        "SELECT * FROM t ORDER BY id DESC NULLS LAST LIMIT 3 OFFSET 1",
        "SELECT * FROM t LIMIT ALL",
        "SELECT * FROM t FETCH FIRST 2 ROWS ONLY",
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t FOR NO KEY UPDATE OF t NOWAIT",
        "SELECT * FROM t FOR SHARE SKIP LOCKED",
        "SELECT 1 INTO destination",
    ] {
        for explain in ["", "EXPLAIN ", "EXPLAIN ANALYZE VERBOSE ", "EXPLAIN (COSTS OFF) "] {
            let sql = format!("{explain}DECLARE c CURSOR WITH HOLD FOR {query}");
            let tree = assert_equal(&sql, 1);
            assert_eq!(cursor(&tree).options, FAST_PLAN | HOLD, "{sql}");
        }
    }
    assert_equal(
        " /* before */ DECLARE c BINARY /* option */ NO SCROLL CURSOR WITHOUT HOLD FOR SELECT 'é';\n\
         EXPLAIN DECLARE \"C\" CURSOR FOR VALUES (2); CLOSE c;",
        3,
    );
    let sql = format!("DECLARE c {} CURSOR FOR SELECT 1", "BINARY ".repeat(10_000));
    let tree = assert_equal(&sql, 1);
    assert_eq!(cursor(&tree).options, FAST_PLAN | 1);
}

#[test]
fn malformed_declare_cursor_is_a_syntax_error() {
    for sql in [
        "DECLARE",
        "DECLARE c",
        "DECLARE c CURSOR",
        "DECLARE c FOR SELECT 1",
        "DECLARE c CURSOR FOR",
        "DECLARE c NO CURSOR FOR SELECT 1",
        "DECLARE c SENSITIVE CURSOR FOR SELECT 1",
        "DECLARE c DYNAMIC CURSOR FOR SELECT 1",
        "DECLARE c WITH HOLD CURSOR FOR SELECT 1",
        "DECLARE c CURSOR HOLD FOR SELECT 1",
        "DECLARE c CURSOR WITH FOR SELECT 1",
        "DECLARE c CURSOR WITHOUT FOR SELECT 1",
        "DECLARE c CURSOR WITH HOLD WITHOUT HOLD FOR SELECT 1",
        "DECLARE c CURSOR WITHOUT HOLD WITH HOLD FOR SELECT 1",
        "DECLARE c CURSOR WITH HOLD WITH HOLD FOR SELECT 1",
        "DECLARE c CURSOR SCROLL FOR SELECT 1",
        "DECLARE c CURSOR FOR INSERT INTO t VALUES (1)",
        "DECLARE c CURSOR FOR UPDATE t SET a = 1",
        "DECLARE c CURSOR FOR DELETE FROM t",
        "DECLARE c CURSOR FOR MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
        "DECLARE c CURSOR FOR EXPLAIN SELECT 1",
        "DECLARE c CURSOR FOR DECLARE d CURSOR FOR SELECT 1",
        "DECLARE c CURSOR FOR (INSERT INTO t VALUES (1))",
        "DECLARE c CURSOR FOR WITH w AS (SELECT 1) UPDATE t SET a = 1",
        "DECLARE c CURSOR FOR SELECT 1 UNION",
        "DECLARE c CURSOR FOR SELECT * FROM",
        "DECLARE c CURSOR FOR SELECT 1 ORDER BY",
        "DECLARE c CURSOR FOR SELECT 1 LIMIT",
        "DECLARE c CURSOR FOR SELECT 1 FOR",
        "DECLARE c CURSOR FOR SELECT 1 WITH HOLD",
        "DECLARE c CURSOR FOR SELECT 1 CURSOR CURSOR",
        "DECLARE c CURSOR FOR SELECT 1; garbage",
        "DECLARE s.c CURSOR FOR SELECT 1",
        "DECLARE 'c' CURSOR FOR SELECT 1",
        "DECLARE 1 CURSOR FOR SELECT 1",
        "DECLARE $1 CURSOR FOR SELECT 1",
        "DECLARE c(x) CURSOR FOR SELECT 1",
    ] {
        assert_rejected(sql);
        assert_rejected(&format!("EXPLAIN {sql}"));
    }
}

#[test]
fn declare_cursor_stack_child() {
    stack::child_main();
}

#[test]
fn declare_cursor_parses_and_drops_on_256_kib() {
    let max = ParserOptions::default().max_depth;
    for (prefix, suffix) in [
        ("DECLARE c CURSOR FOR SELECT ", ""),
        ("EXPLAIN (ANALYZE) DECLARE c CURSOR FOR SELECT ", ""),
        ("DECLARE c CURSOR FOR ", ""),
        ("EXPLAIN DECLARE c CURSOR FOR ", ""),
        (
            "DECLARE c CURSOR FOR WITH w AS (SELECT ",
            ") SELECT * FROM w",
        ),
    ] {
        let query_slot = prefix.ends_with("FOR ");
        for (n, open) in [
            (16, "("),
            (max - 16, "("),
            (max, "("),
            (max + 1, "("),
            (100_000, "("),
            (max, "1 + ("),
        ] {
            if query_slot && open != "(" {
                continue;
            }
            let base = if query_slot { "SELECT 1" } else { "1" };
            let sql = format!("{prefix}{}{base}{}{suffix}", open.repeat(n), ")".repeat(n));
            if n == 16 {
                assert_equal(&sql, 1);
            }
            let outcome = stack::outcome_in_child("declare_cursor_stack_child", &sql)
                .unwrap_or_else(|error| panic!("{prefix}…{suffix} ({n} × {open}): {error}"));
            if n < max {
                assert!(outcome.starts_with("Ok height="), "{prefix}: {outcome}");
            } else if n == max {
                stack::judge(Depth::AtMax, false, &outcome, max).expect("at max_depth");
            } else {
                assert!(
                    outcome.starts_with(&format!("RecursionLimit {{ limit: {max},")),
                    "{prefix} ({n}): {outcome}"
                );
            }
        }
    }
}
