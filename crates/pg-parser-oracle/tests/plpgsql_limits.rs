//! Parse, serialize and drop on a 256 KiB debug thread inside a child process.
//! The C oracle never runs on that small stack. An abort fails only its parent.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const STACK: usize = 256 * 1024;
const CASE: &str = "PG_PARSER_PLPGSQL_LIMIT_CASE";
const SHAPES: &[(&str, &str, &str)] = &[
    ("block", "BEGIN\n", "END;\n"),
    ("if", "IF true THEN\n", "END IF;\n"),
    ("case", "CASE WHEN true THEN\n", "END CASE;\n"),
    ("loop", "LOOP\n", "END LOOP;\n"),
    ("while", "WHILE true LOOP\n", "END LOOP;\n"),
    ("for", "FOR i IN 1..1 LOOP\n", "END LOOP;\n"),
    (
        "exception",
        "BEGIN\n",
        "EXCEPTION WHEN OTHERS THEN NULL; END;\n",
    ),
];

fn nested(shape: &str, depth: usize) -> String {
    assert!(depth > 0);
    let mut sql = String::from("DO $$ BEGIN\n");
    for i in 0..depth - 1 {
        let wrapper = if shape == "mixed" {
            &SHAPES[i % SHAPES.len()]
        } else {
            SHAPES
                .iter()
                .find(|wrapper| wrapper.0 == shape)
                .expect("known wrapper")
        };
        sql.push_str(wrapper.1);
    }
    sql.push_str("NULL;\n");
    for i in (0..depth - 1).rev() {
        let wrapper = if shape == "mixed" {
            &SHAPES[i % SHAPES.len()]
        } else {
            SHAPES
                .iter()
                .find(|wrapper| wrapper.0 == shape)
                .expect("known wrapper")
        };
        sql.push_str(wrapper.2);
    }
    sql.push_str("END; $$;");
    sql
}

fn flat(statements: usize) -> String {
    format!("DO $$ BEGIN\n{}END; $$;", "PERFORM 1;\n".repeat(statements))
}

fn pure_check(sql: &str, reject: bool) {
    let parsed = pg_parser::parse_plpgsql(sql);
    if reject {
        assert!(
            matches!(
                parsed,
                Err(pg_parser::Error::RecursionLimit { limit: 256, .. })
            ),
            "depth 257 must return RecursionLimit(256)"
        );
        assert!(
            matches!(
                pg_parser::parse_plpgsql_json(sql),
                Err(pg_parser::Error::RecursionLimit { limit: 256, .. })
            ),
            "JSON API must reject depth 257 with RecursionLimit(256)"
        );
    } else {
        let functions = parsed.expect("depth <= 256 must succeed");
        assert_eq!(functions.len(), 1, "the envelope must produce one function");
        let json = pg_parser::parse_plpgsql_json(sql).expect("JSON API on the small stack");
        assert!(json.starts_with('[') && json.ends_with(']'));
        // Both the recursive AST and its serialized representation die here.
        drop(json);
        drop(functions);
    }
}

#[test]
fn limit_child() {
    let Ok(case) = std::env::var(CASE) else {
        return;
    };
    let (shape, count) = case.split_once(':').expect("shape:count");
    let count: usize = count.parse().expect("count");
    let sql = if shape == "flat" {
        flat(count)
    } else {
        nested(shape, count)
    };
    let reject = shape != "flat" && count > 256;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || pure_check(&sql, reject))
        .expect("small-stack thread")
        .join()
        .expect("parse, JSON or drop panicked");
    println!("PLPGSQL_LIMIT_OK");
}

fn child_check(case: &str) -> Result<(), String> {
    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "limit_child", "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("limit child");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{case}: child timed out"));
            }
        }
    }
    let output = child.wait_with_output().expect("collect child");
    if !output.status.success() {
        return Err(format!(
            "{case}: child {} on {STACK} bytes: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if !String::from_utf8_lossy(&output.stdout).contains("PLPGSQL_LIMIT_OK") {
        return Err(format!("{case}: child did not run its check"));
    }
    Ok(())
}

#[test]
fn every_plpgsql_shape_accepts_256_and_rejects_257_on_a_small_stack() {
    let mut failures = Vec::new();
    for shape in SHAPES.iter().map(|shape| shape.0).chain(["mixed"]) {
        for depth in [256, 257] {
            if let Err(error) = child_check(&format!("{shape}:{depth}")) {
                failures.push(error);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn five_thousand_statements_parse_serialize_and_drop_on_a_small_stack() {
    child_check("flat:5000").expect("flat lists must not consume recursion depth");
}

fn perform_count(json: &serde_json::Value) -> usize {
    let mut pending = vec![json];
    let mut count = 0;
    while let Some(value) = pending.pop() {
        match value {
            serde_json::Value::Object(fields) => {
                count += usize::from(fields.contains_key("PLpgSQL_stmt_perform"));
                pending.extend(fields.values());
            }
            serde_json::Value::Array(values) => pending.extend(values),
            _ => {}
        }
    }
    count
}

#[test]
fn flat_fixture_contains_all_five_thousand_statements_in_the_oracle() {
    let sql = flat(5000);
    let oracle = pg_query::parse_plpgsql(&sql).expect("oracle accepts the flat fixture");
    assert_eq!(perform_count(&oracle), 5000);
    let pure = pg_parser::parse_plpgsql_json(&sql).expect("pure accepts the flat fixture");
    let pure = serde_json::from_str(&pure).expect("pure JSON");
    assert_eq!(perform_count(&pure), 5000, "no statement may disappear");
    assert_eq!(pure, oracle);
    pg_parser_oracle::diff_plpgsql(&sql).expect("strict flat parity");
}

#[test]
fn nesting_fixtures_reach_the_intended_grammar() {
    // Shallow oracle checks prove every wrapper is grammatical. The oracle's
    // serde_json decoder has its own depth limit, so do not use it to decide
    // whether pure depth-256 parsing is safe.
    for shape in SHAPES.iter().map(|shape| shape.0).chain(["mixed"]) {
        let sql = nested(shape, 3);
        assert!(
            pg_query::parse_plpgsql(&sql).is_ok(),
            "invalid nesting fixture: {shape}"
        );
    }
}
