//! CREATE SCHEMA's OptSchemaEltList, compared without tree normalization.

use pg_parser::protobuf::{node, Node};
use pg_parser_oracle::diff_parse;

const IF_NOT_EXISTS_ERROR: &str = "CREATE SCHEMA IF NOT EXISTS cannot include schema elements";

fn assert_equal(sql: &str, kinds: &[&str]) {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql:?}: {diff:?}"
    );
    let tree = pg_parser::parse(sql).expect("accepted above");
    let Some(node::Node::CreateSchemaStmt(schema)) = tree.protobuf.stmts[0]
        .stmt
        .as_ref()
        .and_then(|stmt| stmt.node.as_ref())
    else {
        panic!("expected CreateSchemaStmt: {sql}");
    };
    let actual: Vec<_> = schema.schema_elts.iter().map(element_kind).collect();
    assert_eq!(actual, kinds, "{sql}");
}

fn element_kind(element: &Node) -> &'static str {
    match element.node.as_ref().expect("schema element node") {
        node::Node::CreateStmt(_) => "table",
        node::Node::ViewStmt(_) => "view",
        node::Node::IndexStmt(_) => "index",
        node::Node::CreateSeqStmt(_) => "sequence",
        node::Node::CreateTrigStmt(_) => "trigger",
        node::Node::GrantStmt(_) => "grant",
        other => panic!("not schema_stmt: {other:?}"),
    }
}

#[test]
fn schema_elements_have_exact_trees() {
    for (sql, kinds) in [
        ("CREATE SCHEMA s_inline CREATE TABLE t (id int)", vec!["table"]),
        ("CREATE SCHEMA AUTHORIZATION r CREATE TABLE t (id int)", vec!["table"]),
        ("CREATE SCHEMA s AUTHORIZATION CURRENT_USER CREATE VIEW v AS SELECT 1", vec!["view"]),
        ("CREATE SCHEMA s CREATE INDEX CONCURRENTLY i ON t (id)", vec!["index"]),
        ("CREATE SCHEMA s CREATE UNIQUE INDEX IF NOT EXISTS i ON t (id) WHERE id > 0", vec!["index"]),
        ("CREATE SCHEMA s CREATE TEMP SEQUENCE q START 2 INCREMENT 3", vec!["sequence"]),
        ("CREATE SCHEMA s CREATE TRIGGER tr AFTER INSERT ON t EXECUTE FUNCTION f()", vec!["trigger"]),
        ("CREATE SCHEMA s CREATE OR REPLACE TRIGGER tr AFTER INSERT ON t EXECUTE PROCEDURE f('x')", vec!["trigger"]),
        ("CREATE SCHEMA s CREATE CONSTRAINT TRIGGER tr AFTER INSERT ON t DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION f()", vec!["trigger"]),
        ("CREATE SCHEMA s GRANT SELECT ON t TO r", vec!["grant"]),
        ("CREATE SCHEMA s GRANT CREATE ON SCHEMA s TO r", vec!["grant"]),
        ("CREATE SCHEMA s CREATE TEMP TABLE IF NOT EXISTS t (id int DEFAULT 1) CREATE UNLOGGED TABLE u (LIKE t) CREATE TABLE p PARTITION OF parent FOR VALUES IN (1)", vec!["table", "table", "table"]),
        ("CREATE SCHEMA s CREATE TABLE typed OF typ (id WITH OPTIONS NOT NULL)", vec!["table"]),
        ("CREATE SCHEMA s CREATE OR REPLACE TEMP VIEW v AS SELECT id FROM t WITH LOCAL CHECK OPTION", vec!["view"]),
        ("CREATE SCHEMA s CREATE RECURSIVE VIEW v(n) AS SELECT 1", vec!["view"]),
        ("CREATE SCHEMA s CREATE SEQUENCE q CREATE SEQUENCE r GRANT USAGE ON SEQUENCE q TO role1 CREATE TABLE t (id int)", vec!["sequence", "sequence", "grant", "table"]),
        ("CREATE SCHEMA s AUTHORIZATION r CREATE TABLE t (id int) CREATE VIEW v AS SELECT id FROM t CREATE INDEX i ON t (id) CREATE SEQUENCE q CREATE TRIGGER tr AFTER INSERT ON t EXECUTE FUNCTION f() GRANT SELECT ON t TO r", vec!["table", "view", "index", "sequence", "trigger", "grant"]),
        ("CREATE SCHEMA s CREATE VIEW v AS SELECT 1 CREATE VIEW w AS SELECT 2 GRANT SELECT ON v TO r CREATE TABLE t (id int)", vec!["view", "view", "grant", "table"]),
        ("CREATE SCHEMA s CREATE INDEX i ON t (id) WHERE id > 0 CREATE VIEW v AS SELECT id FROM t GRANT SELECT ON v TO r", vec!["index", "view", "grant"]),
        ("CREATE SCHEMA s CREATE VIEW v AS SELECT 1 AS create, 2 AS grant CREATE TABLE t (id int)", vec!["view", "table"]),
        ("CREATE SCHEMA s CREATE VIEW v AS SELECT t.create, t.grant FROM t CREATE SEQUENCE q", vec!["view", "sequence"]),
        ("CREATE SCHEMA s CREATE VIEW v AS WITH c AS (SELECT 1) SELECT * FROM c UNION SELECT 2 ORDER BY 1 LIMIT 1 CREATE TABLE t (id int)", vec!["view", "table"]),
        ("CREATE SCHEMA s CREATE VIEW v AS (SELECT 1) WITH CHECK OPTION CREATE SEQUENCE q", vec!["view", "sequence"]),
        ("  CREATE SCHEMA \"S\" /* gap */ CREATE TABLE \"T\" (\"I\" int); SELECT 1;", vec!["table"]),
        ("CREATE SCHEMA IF NOT EXISTS s", vec![]),
        ("CREATE SCHEMA IF NOT EXISTS AUTHORIZATION r", vec![]),
    ] {
        assert_equal(sql, &kinds);
    }
}

#[test]
fn schema_view_boundaries_preserve_names_and_nested_queries() {
    for query in [
        "SELECT 1 AS as",
        "SELECT t.as.create, t.grant FROM t",
        "SELECT (SELECT 1 AS create) AS grant",
        "SELECT (ARRAY[1, 2])[1] AS create",
        "SELECT row_number() OVER w AS grant FROM t WINDOW w AS (ORDER BY id)",
        "SELECT id, count(*) FROM t WHERE id > 0 GROUP BY id HAVING count(*) > 1",
        "SELECT * FROM t ORDER BY id OFFSET 1 LIMIT 2 FOR UPDATE",
        "VALUES (1), (2)",
        "TABLE t",
        "SELECT 1 AS /* CREATE TABLE */ create",
        r"SELECT U&'\0061' AS grant",
    ] {
        let sql = format!("CREATE SCHEMA s CREATE VIEW v AS {query} CREATE TABLE t (id int)");
        assert_equal(&sql, &["view", "table"]);
    }
    assert_equal(
        r#"CREATE SCHEMA U&"sch\0061ma" CREATE SEQUENCE U&"s\0065q" CREATE VIEW U&"v\0069ew" AS SELECT U&'\0061' AS U&"col\0075mn" CREATE TABLE U&"t\0061ble" (id int)"#,
        &["sequence", "view", "table"],
    );
}

#[test]
fn non_schema_statements_and_incomplete_elements_are_syntax_errors() {
    for element in [
        "CREATE TABLE t AS SELECT 1",
        "CREATE TABLE t (id) AS SELECT 1",
        "CREATE MATERIALIZED VIEW v AS SELECT 1",
        "CREATE FOREIGN TABLE t (id int) SERVER s",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE PROCEDURE p() LANGUAGE sql AS 'SELECT 1'",
        "CREATE EVENT TRIGGER tr ON ddl_command_start EXECUTE FUNCTION f()",
        "CREATE ROLE r",
        "CREATE SCHEMA nested",
        "CREATE EXTENSION e",
        "GRANT role1 TO role2",
        "GRANT role1(id) TO role2",
        "GRANT SELECT TO role2",
        "REVOKE SELECT ON t FROM r",
        "ALTER TABLE t ADD id int",
        "SELECT 1",
        "CREATE OR REPLACE TABLE t (id int)",
        "CREATE TEMP INDEX i ON t (id)",
        "CREATE OR REPLACE SEQUENCE q",
        "CREATE TABLE t (id int",
        "CREATE VIEW v AS SELECT 1 +",
        "CREATE INDEX i ON t (id) WHERE id AND",
        "CREATE SEQUENCE q START",
        "CREATE TRIGGER tr AFTER INSERT ON t EXECUTE FUNCTION",
        "GRANT SELECT ON t TO",
        "CREATE TABLE t (id int) , CREATE TABLE u (id int)",
        "CREATE TABLE t (id int) ALTER TABLE t ADD x int",
    ] {
        for prefix in ["CREATE SCHEMA s ", "CREATE SCHEMA IF NOT EXISTS s "] {
            let sql = format!("{prefix}{element}");
            let oracle = pg_query::parse(&sql);
            assert!(
                matches!(oracle, Err(pg_query::Error::Parse(_))),
                "{sql}: {oracle:?}"
            );
            let pure = pg_parser::parse(&sql);
            assert!(
                matches!(pure, Err(pg_parser::Error::Syntax { .. })),
                "{sql}: {pure:?}"
            );
        }
    }
}

#[test]
fn if_not_exists_checks_elements_after_their_syntax() {
    for head in [
        "CREATE SCHEMA IF NOT EXISTS s",
        "CREATE SCHEMA IF NOT EXISTS s AUTHORIZATION r",
        "CREATE SCHEMA IF NOT EXISTS AUTHORIZATION CURRENT_USER",
    ] {
        for element in [
            "CREATE TABLE t (id int)",
            "CREATE VIEW v AS SELECT 1 CREATE SEQUENCE q",
            "CREATE SEQUENCE q",
            "CREATE INDEX CONCURRENTLY i ON t (id)",
            "CREATE TRIGGER tr AFTER INSERT ON t EXECUTE FUNCTION f()",
            "GRANT SELECT ON t TO r",
            // gram.y reduces the completed table before rejecting ALTER.
            "CREATE TABLE t (id int) ALTER TABLE t ADD x int",
        ] {
            let sql = format!("{head} {element}");
            let oracle = pg_query::parse(&sql).expect_err("elements forbidden");
            assert!(
                oracle.to_string().contains(IF_NOT_EXISTS_ERROR),
                "{sql}: {oracle}"
            );
            let pure = pg_parser::parse(&sql).expect_err("elements forbidden");
            assert!(
                matches!(pure, pg_parser::Error::Syntax { ref message, offset }
                if message == IF_NOT_EXISTS_ERROR && offset == head.len() + 1),
                "{sql}: {pure}"
            );
        }
        for element in [
            "CREATE TABLE t (id int",
            "CREATE TABLE t (id int) CREATE VIEW v AS SELECT 1 +",
            "CREATE SEQUENCE q GRANT role1 TO role2",
            "CREATE VIEW v AS SELECT 1 + CREATE SEQUENCE q",
            "CREATE INDEX i ON t (id) WHERE id AND",
            "CREATE TRIGGER tr AFTER INSERT OR INSERT ON t EXECUTE FUNCTION f()",
        ] {
            let sql = format!("{head} {element}");
            let oracle = pg_query::parse(&sql).expect_err("inner syntax error");
            assert!(
                !oracle.to_string().contains(IF_NOT_EXISTS_ERROR),
                "{sql}: {oracle}"
            );
            let pure = pg_parser::parse(&sql).expect_err("inner syntax error");
            assert!(
                matches!(pure, pg_parser::Error::Syntax { ref message, .. }
                if message != IF_NOT_EXISTS_ERROR),
                "{sql}: {pure}"
            );
        }
    }
}

const STACK_CASE: &str = "PG_PARSER_CREATE_SCHEMA_STACK_CASE";
const STACK_SHAPES: &[&str] = &[
    "CREATE SCHEMA s CREATE TABLE t (id int DEFAULT {expr}) CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE TABLE t (id int CHECK ({expr}))",
    "CREATE SCHEMA s CREATE VIEW v AS SELECT {expr} CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE INDEX i ON t (({expr})) CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE INDEX i ON t (id) WHERE {expr} CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE TRIGGER tr AFTER INSERT ON t WHEN ({expr}) EXECUTE FUNCTION f() CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE TABLE t (id int DEFAULT {chain}) CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE VIEW v AS SELECT {chain} CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE INDEX i ON t (({chain})) CREATE SEQUENCE q",
    "CREATE SCHEMA s CREATE TRIGGER tr AFTER INSERT ON t WHEN ({chain}) EXECUTE FUNCTION f() CREATE SEQUENCE q",
];

#[test]
fn schema_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let (shape, depth) = case.split_once(' ').expect("shape depth");
    let shape: usize = shape.parse().expect("shape");
    let depth: usize = depth.parse().expect("depth");
    let expr = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
    let chain = format!("{}1{}", "1 + (".repeat(depth), ")".repeat(depth));
    let sql = STACK_SHAPES[shape]
        .replace("{expr}", &expr)
        .replace("{chain}", &chain);
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(_) => assert!(depth <= pg_parser::ParserOptions::default().max_depth),
            Err(pg_parser::Error::RecursionLimit { .. }) => {
                assert!(depth >= pg_parser::ParserOptions::default().max_depth)
            }
            other => panic!("unexpected outcome: {other:?}"),
        })
        .expect("small-stack thread")
        .join()
        .expect("thread must not panic");
}

#[test]
fn schema_elements_fail_closed_on_256_kib_debug_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    for shape in 0..STACK_SHAPES.len() {
        for depth in [4, max, max + 1] {
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args(["--exact", "schema_stack_child", "--nocapture"])
                .env(STACK_CASE, format!("{shape} {depth}"))
                .output()
                .expect("child process");
            assert!(
                output.status.success(),
                "shape {shape}, depth {depth}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
