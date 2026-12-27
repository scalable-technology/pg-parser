//! Exact tree and syntax parity for the M3c core and M3d grammar.

mod common;

use common::stack::{self, Frame, Shape};
use pg_parser_oracle::{classify, Outcome};

fn parity(sql: &str, accepted: bool) {
    let oracle = pg_query::parse(sql).map(|r| r.protobuf);
    let pure = pg_parser::parse(sql).map(|r| r.protobuf);
    assert_eq!(oracle.is_ok(), accepted, "{sql}: {oracle:?}");
    assert_eq!(
        classify(sql, &oracle, &pure),
        Outcome::Equal,
        "{sql}: {:?}",
        pure.as_ref().err()
    );
}

macro_rules! positive {
    ($lane:literal, $file:literal) => {
        parity(
            include_str!(concat!("../../../corpus/sql/", $lane, "/", $file, ".sql")),
            true,
        );
    };
}

macro_rules! negative {
    ($lane:literal, $($file:literal),+ $(,)?) => {
        $(parity(include_str!(concat!("../../../corpus/negative/", $lane, "/", $file, ".sql")), false);)+
    };
}

#[test]
fn setops() {
    positive!("m3c", "setops");
    negative!(
        "m3c",
        "duplicate-with",
        "unparenthesized-branch",
        "branch-with"
    );
    parity("SELECT json_array((SELECT 1) UNION SELECT 2)", true);
    parity("SELECT ((SELECT 1) EXCEPT SELECT 2)::int", true);
    parity("SELECT ARRAY(((SELECT 1) UNION SELECT 2) ORDER BY 1)", true);
    parity("SELECT json_array((SELECT 1), (SELECT 2))", true);
    parity("SELECT * FROM ((SELECT 1) s CROSS JOIN t) q", true);
    parity("SELECT * FROM (((SELECT 1) UNION SELECT 2)) s", true);
    parity("SELECT 1 UNION DISTINCT ALL SELECT 2", false);
    parity("SELECT 1 UNION (SELECT 2) SELECT 3", false);
    parity("SELECT json_array(SELECT LIMIT (1) FROM t)", false);
    parity(
        "SELECT json_array(SELECT LIMIT (1) WHERE true FORMAT JSON)",
        false,
    );
}

#[test]
fn limit_lock() {
    positive!("m3c", "limit_lock");
    negative!(
        "m3c",
        "duplicate-order",
        "double-limit",
        "double-offset",
        "split-limit",
        "ties-without-order",
        "ties-skip-locked",
        "locking-readonly-mix",
        "offset-expression-with-rows",
        "fetch-without-parentheses",
    );
    for sql in [
        "SELECT 1 OFFSET 1::int",
        "SELECT 1 OFFSET (1::int) ROWS",
        "SELECT 1 OFFSET CAST(1 AS int) ROWS",
        "SELECT 1 OFFSET -1.5 ROW",
        "SELECT 1 FETCH FIRST (1 + 2) ROWS ONLY",
        "SELECT 1 FETCH NEXT ROW ROW ONLY",
        "SELECT 1 OFFSET ROW(1) ROWS",
        "SELECT 1 OFFSET a[1] ROWS",
        "SELECT 1 FOR SHARE OF t FOR NO KEY UPDATE OF s.t",
        "(SELECT 1 OFFSET 1) ORDER BY 1",
        "(SELECT 1 ORDER BY 1 FOR UPDATE SKIP LOCKED) FETCH FIRST ROW ONLY",
    ] {
        parity(sql, true);
    }
    for sql in [
        "SELECT 1 FETCH NEXT 1::int ROW ONLY",
        "SELECT 1 OFFSET 1::int ROW",
        "SELECT 1 OFFSET -$1 ROWS",
        "SELECT 1 LIMIT 1, 2",
        "SELECT 1 ORDER BY 1 LIMIT 2 ORDER BY 1",
        "SELECT 1 FOR SHARE FOR READ ONLY",
        "(SELECT 1 OFFSET 1) LIMIT 2",
        "(SELECT 1 LIMIT 1) LIMIT 2",
        "(SELECT 1 ORDER BY 1 FOR UPDATE SKIP LOCKED) FETCH FIRST ROW WITH TIES",
    ] {
        parity(sql, false);
    }
}

#[test]
fn window() {
    positive!("m3c", "window");
    negative!(
        "m3c",
        "frame-invalid-start",
        "frame-invalid-end",
        "frame-invalid-current",
        "frame-between-operator",
        "unquoted-window-reference",
        "window-duplicate",
    );
    let bounds = [
        "UNBOUNDED PRECEDING",
        "1 PRECEDING",
        "CURRENT ROW",
        "1 FOLLOWING",
        "UNBOUNDED FOLLOWING",
    ];
    for mode in ["RANGE", "ROWS", "GROUPS"] {
        for (start, start_sql) in bounds.iter().enumerate() {
            parity(&format!("SELECT f() OVER ({mode} {start_sql})"), start < 3);
            for (end, end_sql) in bounds.iter().enumerate() {
                let accepted = start < 4 && end > 0 && (start < 2 || end >= start);
                parity(
                    &format!("SELECT f() OVER ({mode} BETWEEN {start_sql} AND {end_sql})"),
                    accepted,
                );
            }
        }
    }
    for sql in [
        "SELECT f() OVER (PARTITION BY a ORDER BY b EXCLUDE GROUP)",
        "SELECT f() OVER (ORDER BY a PARTITION BY b)",
        "SELECT f() OVER (ROWS 1 PRECEDING EXCLUDE NO GROUP)",
        "SELECT f() OVER w OVER ()",
        "SELECT json_arrayagg(a) OVER w FILTER (WHERE true)",
    ] {
        parity(sql, false);
    }
}

#[test]
fn merge() {
    positive!("m3d", "merge");
    negative!(
        "m3d",
        "missing-into",
        "no-when",
        "wrong-action",
        "wrong-match-action",
        "wrong-target-action",
        "default-with-columns",
        "default-with-overriding",
        "multiple-value-rows",
        "multiple-sources",
    );
    for sql in [
        "MERGE INTO t * x USING f(1) AS y ON true WHEN NOT MATCHED BY SOURCE THEN DELETE",
        "MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET (a,b) = (SELECT 1, 2)",
        "MERGE INTO t USING s ON true WHEN NOT MATCHED BY TARGET THEN INSERT (a) OVERRIDING USER VALUE VALUES (DEFAULT)",
        "WITH a AS (WITH s AS (SELECT 1) MERGE INTO t USING s ON true WHEN MATCHED THEN DO NOTHING RETURNING merge_action()) SELECT * FROM a",
    ] {
        parity(sql, true);
    }
}

#[test]
fn stack_child() {
    stack::child_main();
}

#[test]
fn m3cd_256_kib_stack() {
    let frame = Frame {
        outer: "SELECT {}",
        base: "1",
    };
    let shapes = [
        Shape {
            name: "union-right",
            open: "(SELECT 0 UNION (SELECT ",
            close: "))",
            levels: 15,
            flat: false,
        },
        Shape {
            name: "union-left",
            open: "(SELECT ",
            close: " UNION SELECT 2)",
            levels: 2,
            flat: false,
        },
        Shape {
            name: "over-partition",
            open: "f() OVER (PARTITION BY ",
            close: ")",
            levels: 16,
            flat: false,
        },
        Shape {
            name: "over-frame",
            open: "json_arrayagg(1) OVER (ROWS ",
            close: " PRECEDING)",
            levels: 16,
            flat: false,
        },
        Shape {
            name: "limit",
            open: "(SELECT 1 LIMIT ",
            close: ")",
            levels: 14,
            flat: false,
        },
        Shape {
            name: "merge-cte",
            open: "(WITH m AS (MERGE INTO t USING s ON ",
            close: " WHEN MATCHED THEN DELETE RETURNING *) SELECT * FROM m)",
            levels: 30,
            flat: false,
        },
        Shape {
            name: "merge-using",
            open: "(WITH m AS (MERGE INTO t USING (SELECT ",
            close: ") AS s ON true WHEN MATCHED THEN DELETE RETURNING *) SELECT * FROM m)",
            levels: 30,
            flat: false,
        },
        Shape {
            name: "merge-when-and",
            open: "(WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED AND ",
            close: " THEN DELETE RETURNING *) SELECT * FROM m)",
            levels: 40,
            flat: false,
        },
        Shape {
            name: "merge-update-rhs",
            open: "(WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET a = ",
            close: " RETURNING *) SELECT * FROM m)",
            levels: 40,
            flat: false,
        },
        Shape {
            name: "merge-update-indirection",
            open: "(WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET a[",
            close: "] = 1 RETURNING *) SELECT * FROM m)",
            levels: 48,
            flat: false,
        },
        Shape {
            name: "merge-update-multi",
            open:
                "(WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET (a, b) = (",
            close: ") RETURNING *) SELECT * FROM m)",
            levels: 41,
            flat: false,
        },
        Shape {
            name: "merge-insert-indirection",
            open: "(WITH m AS (MERGE INTO t USING s ON true WHEN NOT MATCHED THEN INSERT (a[",
            close: "]) VALUES (1) RETURNING *) SELECT * FROM m)",
            levels: 58,
            flat: false,
        },
        Shape {
            name: "merge-insert-values",
            open: "(WITH m AS (MERGE INTO t USING s ON true WHEN NOT MATCHED THEN INSERT VALUES (",
            close: ") RETURNING *) SELECT * FROM m)",
            levels: 51,
            flat: false,
        },
    ];
    let report = stack::check_frame("stack_child", &frame, &shapes, &[]);
    assert!(report.failures.is_empty(), "{}", report.failures.join("\n"));

    // All 8 bare-CTE / top-level MERGE audit repros must fail closed with
    // RecursionLimit (never SIGABRT) at depth 20 and depth 200 on 256 KiB.
    for (name, open, inner, close) in [
        (
            "bare-merge-insert-indirection",
            "WITH m AS (MERGE INTO t USING s ON true WHEN NOT MATCHED THEN INSERT (a[(",
            "SELECT 1",
            ")]) VALUES (1) RETURNING *) SELECT 1",
        ),
        (
            "bare-merge-update-indirection",
            "WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET a[(",
            "SELECT 1",
            ")] = 1 RETURNING *) SELECT 1",
        ),
        (
            "bare-merge-update-multi",
            "WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET (a, b) = ((",
            "SELECT 1",
            ")) RETURNING *) SELECT 1",
        ),
        (
            "bare-merge-update-rhs",
            "WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED THEN UPDATE SET a = (",
            "SELECT 1",
            ") RETURNING *) SELECT 1",
        ),
        (
            "bare-merge-insert-values",
            "WITH m AS (MERGE INTO t USING s ON true WHEN NOT MATCHED THEN INSERT VALUES ((",
            "SELECT 1",
            ")) RETURNING *) SELECT 1",
        ),
        (
            "bare-merge-when-and",
            "WITH m AS (MERGE INTO t USING s ON true WHEN MATCHED AND (",
            "SELECT 1",
            ") THEN DELETE RETURNING *) SELECT 1",
        ),
        (
            "top-merge-using-cte",
            "MERGE INTO t USING (WITH m AS (",
            "SELECT 1",
            ") SELECT * FROM m) AS s ON true WHEN MATCHED THEN DELETE",
        ),
        (
            "bare-merge-using",
            "WITH m AS (MERGE INTO t USING (",
            "SELECT 1",
            ") AS s ON true WHEN MATCHED THEN DELETE RETURNING *) SELECT 1",
        ),
    ] {
        for depth in [20usize, 200] {
            let sql = format!("{}{inner}{}", open.repeat(depth), close.repeat(depth));
            let outcome = stack::outcome_in_child("stack_child", &sql).unwrap_or_else(|e| {
                panic!("{name} at depth {depth} overflowed 256 KiB debug stack: {e}")
            });
            assert!(
                outcome.starts_with("RecursionLimit"),
                "{name} at depth {depth}: expected RecursionLimit, got {outcome}"
            );
        }
    }
}

#[test]
fn m3cd_audit_syntax_errors() {
    for sql in [
        "SELECT f() OVER (rows ORDER BY a)",
        "SELECT f() OVER (ROWS all PRECEDING)",
        "SELECT 1 OFFSET ALL",
        "SELECT 1 OFFSET ALL ROWS",
        "SELECT 1 FETCH FIRST ALL ROW ONLY",
        "SELECT 1 LIMIT 1, ALL",
    ] {
        assert!(
            matches!(pg_query::parse(sql), Err(pg_query::Error::Parse(_))),
            "oracle must reject {sql}"
        );
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(pure, Err(pg_parser::Error::Syntax { .. })),
            "pg_parser must return Syntax for {sql}, got {pure:?}"
        );
    }
}

#[test]
fn set_chain_256_kib_stack() {
    let near_limit = format!("SELECT 1{}", " UNION SELECT 1".repeat(250));
    let huge = format!("SELECT 1{}", " UNION SELECT 1".repeat(100_000));
    let parse = |sql: &str| stack::outcome_in_child("stack_child", sql).expect("child survives");
    assert_eq!(parse(&near_limit), "Ok height=254");
    assert!(parse(&huge).starts_with("RecursionLimit"));
}
