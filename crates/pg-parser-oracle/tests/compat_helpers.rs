//! The pg_query 6.1.1 helper API deliberately visits different parts of the same AST.
use pg_parser::{fingerprint, normalize, parse, ParseResult};

const EXTRACTION: &[&str] = &[
    "SELECT s.f(a), s.f(b) FROM public.t AS x JOIN u ON g(x.id) = u.id",
    "WITH f AS (SELECT * FROM f), x AS (SELECT * FROM s.f) SELECT * FROM f, x",
    "SELECT * FROM f; WITH f AS (SELECT * FROM q) SELECT * FROM f; SELECT * FROM f",
    "WITH src AS (SELECT h(a) FROM base) INSERT INTO dst SELECT a FROM src",
    "INSERT INTO dst VALUES (hidden()) ON CONFLICT (id) DO UPDATE SET a = f(1) RETURNING hidden()",
    "UPDATE dst SET a = f(src.a) FROM src WHERE g(dst.id) = src.id RETURNING hidden()",
    "DELETE FROM dst USING src WHERE f(dst.id) = src.id RETURNING hidden()",
    "MERGE INTO dst USING src ON f(dst.id) = src.id WHEN MATCHED THEN UPDATE SET a = 2",
    "CREATE TABLE s.t (a int REFERENCES hidden(id)); ALTER TABLE s.t ADD b int",
    "CREATE VIEW v AS SELECT f(a) FROM t; CREATE TABLE u AS SELECT * FROM v",
    "CREATE INDEX idx ON t (f(a)) WHERE g(a); TRUNCATE s.t, u",
    "VACUUM t, u; GRANT SELECT ON t TO reader; LOCK TABLE u",
    "DROP TABLE s.t, u; DROP TRIGGER tr ON s.t; DROP RULE r ON u",
    "CREATE FUNCTION s.f() RETURNS int LANGUAGE SQL AS 'SELECT 1'; DROP FUNCTION s.f(), g()",
    "ALTER FUNCTION s.f() RENAME TO g; CALL s.f(outer_fn(inner_fn(1)))",
    "SELECT CASE f() WHEN g() THEN h() END, ARRAY[hidden()] FROM (SELECT * FROM t) x LIMIT hidden()",
    "EXPLAIN SELECT f(a) FROM t; COPY (SELECT * FROM t) TO STDOUT",
    "SELECT DISTINCT ON (hidden()) f(a ORDER BY hidden()) FILTER (WHERE hidden()) FROM t",
];

const NORMALIZATION: &[&str] = &[
    "",
    "-- no statements\n;",
    "SELECT NULL, true, false, 42, -42, +42, 1.2e3, B'101', X'fe', 0xFF_F0",
    "SELECT 'é', E'a\\nb', $$body$$, 'abc'\n 'def', U&'d\\0061t', N'x'",
    "SELECT U&'d!0061t' UESCAPE '!', - /* minus */ 42, -(42), - -42",
    "SELECT * FROM t WHERE id IN (1, 2, 3) AND price BETWEEN -2 AND 4",
    "SELECT 1, $8, f(2, $3); SELECT $15, 4",
    "SELECT $0, $2147483646, 1, $2147483648",
    "SELECT CAST('1' AS numeric(4, 2)), 'x'::varchar(3), text 'y', INTERVAL '1' DAY",
    "SELECT 'y'::int[2], INTERVAL(4) '1', INTERVAL '1' DAY TO SECOND(3), $2::int",
    "SELECT 1 OFFSET 2 LIMIT 3; SELECT 4 LIMIT 5 OFFSET 6",
    "SELECT x + 1 AS y, count(*) FROM t GROUP BY x + 1 HAVING count(*) > 2 ORDER BY 1",
    "SELECT x + 1, x + 2 FROM t GROUP BY x + 2, x + 1 ORDER BY x + 3",
    "SELECT x + $3, sum(y) FROM t GROUP BY x + 9, 2",
    "SELECT (SELECT 1 WHERE y = 2), x + 3 FROM t GROUP BY x + 3",
    "SELECT CASE 1 WHEN 2 THEN 3 ELSE 4 END, ARRAY[5, 6], a[7:8]",
    "SELECT sum(x) OVER (PARTITION BY f(1) ORDER BY g(2) ROWS 3 PRECEDING) FROM t",
    "WITH s AS (SELECT 3) SELECT 1 FROM s WHERE a = 2",
    "SELECT DISTINCT ON (f(1)) f(2) FROM t WHERE a = 3 GROUP BY 1 ORDER BY 1",
    "INSERT INTO t VALUES (1, 'x'), (2, 'y') RETURNING a + 3",
    "UPDATE t SET a = 1 FROM (SELECT 3) s WHERE b = 2 RETURNING f(4)",
    "UPDATE t SET (a, b) = (SELECT 1, 2) WHERE c = 3",
    "UPDATE t SET a[1:2] = DEFAULT, (b, c) = (SELECT 1, 2), (d, e) = (3, 4)      FROM (WITH x AS (SELECT 1) TABLE x) s",
    "DELETE FROM t USING (SELECT 2) q WHERE a = 1 RETURNING f(3)",
    "MERGE INTO t USING (SELECT 1 AS id) s ON t.id = 2 WHEN MATCHED THEN UPDATE SET a = 3",
    "SET search_path TO public, 'test'; SET work_mem = '4MB'; SET TIME ZONE 'UTC'",
    "CREATE ROLE some_role LOGIN PASSWORD 'synthetic'; ALTER ROLE some_role PASSWORD NULL",
    "CREATE FUNCTION f(x int DEFAULT 1) RETURNS int LANGUAGE SQL AS $$SELECT 2$$",
    "DO 'BEGIN NULL; END'; EXPLAIN (ANALYZE true) SELECT 1",
    "CREATE TABLE t(a int DEFAULT 1); COPY (SELECT 2) TO STDOUT WITH (DELIMITER '|')",
    "DECLARE c CURSOR FOR SELECT 1; PREPARE p AS SELECT 2; EXECUTE p(3); CALL f(4)",
    "SELECT JSON_OBJECT('a' VALUE 1), JSON_ARRAY(2, 3), JSON_VALUE('4', '$')",
];

const FINGERPRINTS: &[&str] = &[
    "SELECT * FROM contacts WHERE name='Paul'",
    "select * from contacts where name = $9",
    "SELECT DISTINCT a AS alias FROM some_123_table AS t",
    "SELECT a, b, b FROM t, s WHERE id IN (1, 2, 3)",
    "SELECT b, a FROM s, t WHERE id = ANY(ARRAY[7, 8])",
    "SELECT a FROM t UNION ALL SELECT b FROM s ORDER BY 1 FETCH FIRST 4 ROWS ONLY",
    "SELECT $2::int, a::int[2], CAST(1 AS varchar(3)), ROW(a, b) FROM t",
    "SELECT * FROM catalog.schema.table_09x1 WHERE a IS NOT NULL",
    "SELECT f(a, b, b) FILTER (WHERE x > 2) OVER (PARTITION BY c ORDER BY d DESC) FROM t",
    "SELECT * FROM t TABLESAMPLE system (2) REPEATABLE (3)",
    "SELECT * FROM t FOR UPDATE OF t SKIP LOCKED",
    "INSERT INTO t (a, b) VALUES (1, 2), (3, 4) ON CONFLICT (a) DO UPDATE SET b = excluded.b",
    "UPDATE t SET (a, b) = (SELECT a, b FROM s) WHERE t.id = 1 RETURNING t.a",
    "DELETE FROM t USING s WHERE t.id = s.id RETURNING t.*",
    "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE",
    "WITH RECURSIVE p AS (SELECT 1 AS id UNION ALL SELECT id+1 FROM p) SELECT id FROM p",
    "CREATE TEMP TABLE t(a int DEFAULT 1, b text, CHECK (a > 2)) ON COMMIT DROP",
    "CREATE TABLE IF NOT EXISTS s.t (id bigint PRIMARY KEY, p int REFERENCES q(id))",
    "CREATE FOREIGN TABLE s.t (a int) SERVER remote OPTIONS (schema_name 'public')",
    "CREATE TABLE t (a numeric(4, 2)) PARTITION BY RANGE (a)",
    "ALTER TABLE t ADD COLUMN b varchar(10), ALTER COLUMN a SET DEFAULT 42",
    "CREATE INDEX idx ON t USING btree (a DESC NULLS LAST) INCLUDE (b) WHERE a > 1",
    "CREATE FUNCTION s.f(a int) RETURNS int LANGUAGE SQL AS 'SELECT 1'",
    "DROP TABLE IF EXISTS s.t CASCADE; TRUNCATE s.a, s.b RESTART IDENTITY",
    "CREATE POLICY policy_name ON t USING (a > 1); GRANT SELECT ON t TO reader",
    "CREATE VIEW v AS SELECT a FROM t; CREATE MATERIALIZED VIEW w AS SELECT b FROM u",
    "BEGIN ISOLATION LEVEL SERIALIZABLE; SAVEPOINT x; ROLLBACK TO x; COMMIT",
    "COMMENT ON TABLE t IS ''; NOTIFY channel, ''; SET SESSION search_path TO a, b",
    "CREATE TYPE color AS ENUM ('red', 'blue'); ALTER TYPE color ADD VALUE 'green' BEFORE 'blue'",
    "COPY t FROM '/tmp/data' WITH (FORMAT csv, HEADER true)",
    "COPY (SELECT * FROM t WHERE a = 'x') TO PROGRAM '' WITH (FORMAT csv)",
    "COPY t FROM STDIN WITH (NULL '')",
    "CREATE SERVER s TYPE '' VERSION '' FOREIGN DATA WRAPPER wrapper",
    "ALTER SERVER s VERSION ''",
    "ALTER TYPE color ADD VALUE '' AFTER ''; ALTER TYPE color RENAME VALUE '' TO 'blue'",
    "COMMENT ON TABLE t IS NULL; NOTIFY channel; SECURITY LABEL ON TABLE t IS ''",
    "LOAD ''; ALTER SUBSCRIPTION s CONNECTION ''",
    "SELECT merge_action()",
];

#[test]
fn extracts_names_with_reference_context_and_visibility() {
    for sql in EXTRACTION {
        let rust = parse(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
        let c = pg_query::parse(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
        for (name, mut actual, mut expected) in [
            ("tables", rust.tables(), c.tables()),
            ("select_tables", rust.select_tables(), c.select_tables()),
            ("dml_tables", rust.dml_tables(), c.dml_tables()),
            ("ddl_tables", rust.ddl_tables(), c.ddl_tables()),
            ("functions", rust.functions(), c.functions()),
            ("call_functions", rust.call_functions(), c.call_functions()),
            ("ddl_functions", rust.ddl_functions(), c.ddl_functions()),
            ("cte_names", rust.cte_names(), c.cte_names),
        ] {
            actual.sort_unstable();
            expected.sort_unstable();
            assert_eq!(actual, expected, "{name}: {sql}");
        }
    }
}

#[test]
fn parse_result_can_be_rebuilt_and_serialized() {
    let ast = parse("SELECT f(x) FROM t").unwrap().protobuf;
    let result = ParseResult::new(ast, String::new());
    let encoded = serde_json::to_string(&result).unwrap();
    let restored: ParseResult = serde_json::from_str(&encoded).unwrap();
    assert_eq!(restored, result);
    assert_eq!(restored.tables(), ["t"]);
    assert_eq!(restored.functions(), ["f"]);
}

#[test]
fn normalizes_like_the_reference() {
    for sql in NORMALIZATION {
        let expected = pg_query::normalize(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
        assert_eq!(normalize(sql).as_deref(), Ok(expected.as_str()), "{sql}");
    }
}

fn assert_fingerprint(sql: &str) {
    let expected = pg_query::fingerprint(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
    let actual = fingerprint(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
    assert_eq!(
        (actual.value, actual.hex),
        (expected.value, expected.hex),
        "{sql}"
    );
}

#[test]
fn fingerprints_like_the_reference() {
    for sql in FINGERPRINTS.iter().chain(NORMALIZATION).chain(EXTRACTION) {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_copy_filename_presence() {
    for sql in [
        "COPY t FROM STDIN WHERE a IS DISTINCT FROM ''",
        "COPY t FROM STDIN WHERE a IS NOT DISTINCT FROM 'x'",
        "COPY t FROM STDIN WITH (FORMAT csv) WHERE a IS DISTINCT FROM ''",
        "COPY (SELECT * FROM t WHERE a IS DISTINCT FROM '') TO STDOUT",
        "COPY t FROM ''",
        "COPY t FROM PROGRAM ''",
        "COPY BINARY s.t (a) FROM /* filename */ E'' WHERE a IS DISTINCT FROM ''",
        "COPY s.from (a) FROM ''",
        "COPY U&\"t!0061\" UESCAPE '!' FROM ''",
        "COPY (SELECT * FROM t) TO PROGRAM $$$$",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_security_label_presence() {
    for sql in [
        "SECURITY LABEL FOR '' ON TABLE t IS 'x'",
        "SECURITY LABEL FOR '' ON TABLE t IS ''",
        "SECURITY LABEL FOR '' ON TABLE t IS NULL",
        "SECURITY LABEL ON TABLE t IS ''",
        "SECURITY LABEL ON TABLE t IS NULL",
        "SECURITY LABEL FOR provider ON TABLE t IS ''",
        "SECURITY LABEL /* provider */ FOR U&'' UESCAPE '!' ON TABLE t IS E''",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_rule_action_payload_presence() {
    for sql in [
        "CREATE RULE r AS ON INSERT TO t DO NOTIFY ch, ''",
        "CREATE RULE r AS ON INSERT TO t DO ALSO (NOTIFY ch, ''; NOTIFY ch)",
        "CREATE RULE r AS ON INSERT TO t DO ALSO (NOTIFY ch; NOTIFY ch, '')",
        "CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY ch)",
        "CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY ch, $$$$)",
        "CREATE OR REPLACE RULE r AS ON UPDATE TO s.do WHERE new.do IS DISTINCT FROM 'DO' \
         DO ALSO (; /* empty ; ) */; SELECT f(';)'); NOTIFY ch, ''; NOTIFY ch;); \
         NOTIFY ch, ''; CREATE RULE r AS ON INSERT TO t DO NOTIFY ch",
        "CREATE RULE r AS ON INSERT TO t DO ALSO (NOTIFY ch, ''; SELECT ');' UNION SELECT ';')",
        "CREATE RULE r AS ON INSERT TO t DO ALSO SELECT ''",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_atomic_body_empty_utility_fields() {
    let empty = "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC NOTIFY ch, ''; END";
    let absent = "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC NOTIFY ch; END";
    for sql in [
        empty,
        absent,
        "CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC NOTIFY ch, ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC COMMENT ON TABLE t IS ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC COPY t FROM ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         SECURITY LABEL FOR '' ON TABLE t IS ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         ALTER TYPE e ADD VALUE '' BEFORE ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         CREATE RULE r AS ON INSERT TO t DO NOTIFY ch, ''; END",
        "CREATE FUNCTION outer_f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         CREATE FUNCTION inner_f() RETURNS void LANGUAGE sql BEGIN ATOMIC NOTIFY ch, ''; END; END",
        "CREATE OR REPLACE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC \
         CREATE OR REPLACE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         CREATE RULE r AS ON INSERT TO t DO ALSO (NOTIFY ch; NOTIFY ch, ''); END; NOTIFY ch; END",
    ] {
        assert_fingerprint(sql);
    }
    assert_ne!(fingerprint(empty).unwrap(), fingerprint(absent).unwrap());
}

#[test]
fn fingerprint_atomic_body_statement_boundaries() {
    for sql in [
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC ; NOTIFY ch, ''; ; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         SELECT CASE WHEN true THEN 1 END; NOTIFY ch, ''; END",
        "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC \
         SELECT begin atomic, 1 AS case, 2 end, t.end, CASE WHEN true THEN \
         CASE WHEN true THEN 1 END END FROM t; NOTIFY ch, ''; END",
        "SELECT 'é'; /* leading ; END */ CREATE PROCEDURE p() BEGIN ATOMIC \
         (SELECT CASE WHEN true THEN 1 END); NOTIFY ch, ''; END; SELECT 2",
        "CREATE PROCEDURE p() BEGIN /* ; END */ ATOMIC \
         CREATE FUNCTION f() RETURNS text RETURN 'BEGIN ATOMIC; END'; \
         CREATE FUNCTION g() RETURNS void BEGIN ATOMIC ; ; END; \
         CREATE RULE r AS ON INSERT TO t DO (; SELECT CASE WHEN true THEN ');' END; \
         NOTIFY ch, $$$$; NOTIFY ch); NOTIFY ch; NOTIFY ch, ''; END; NOTIFY ch",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_inline_schema_elements() {
    for sql in [
        "CREATE SCHEMA s CREATE TABLE t (v text DEFAULT '') CREATE VIEW v AS SELECT ''",
        "CREATE SCHEMA s CREATE SEQUENCE seq CREATE INDEX i ON t (v) WITH (fillfactor = '') \
         CREATE TRIGGER tr BEFORE INSERT ON t EXECUTE FUNCTION f('') GRANT SELECT ON t TO r",
        "CREATE PROCEDURE p() BEGIN ATOMIC CREATE SCHEMA s \
         CREATE TABLE t (v text DEFAULT '') CREATE VIEW v AS SELECT '' AS end; NOTIFY ch, ''; END",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_nested_atomic_bodies_on_a_256_kib_stack() {
    for depth in [24, 85] {
        let sql = format!(
            "{}NOTIFY ch, '';{} END",
            "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC ".repeat(depth),
            " END;".repeat(depth - 1),
        );
        let expected = pg_query::fingerprint(&sql).unwrap();
        if depth == 24 {
            let absent = pg_query::fingerprint(&sql.replace("NOTIFY ch, ''", "NOTIFY ch")).unwrap();
            assert_ne!(expected.value, absent.value);
        }
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let actual = fingerprint(&sql).unwrap();
                assert_eq!((actual.value, actual.hex), (expected.value, expected.hex));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[test]
fn fingerprint_other_empty_utility_fields() {
    for sql in [
        "EXPLAIN (FORMAT '') CREATE TABLE t WITH (fillfactor = '') AS SELECT ''",
        "EXPLAIN (FORMAT '') DECLARE c CURSOR FOR SELECT ''",
        "COMMENT ON TABLE t IS ''",
        "COMMENT ON TABLE t IS NULL",
        "CREATE ROLE r PASSWORD ''",
        "CREATE ROLE r PASSWORD NULL",
        "ALTER ROLE r PASSWORD ''",
        "ALTER ROLE r PASSWORD NULL",
        "ALTER SYSTEM SET search_path TO ''",
        "CREATE SERVER s TYPE '' VERSION '' FOREIGN DATA WRAPPER wrapper",
        "CREATE SERVER s FOREIGN DATA WRAPPER wrapper",
        "CREATE SERVER version VERSION NULL FOREIGN DATA WRAPPER type OPTIONS (option_name '')",
        "ALTER SERVER s VERSION ''",
        "ALTER SERVER s VERSION NULL",
        "CREATE EXTENSION ext VERSION ''",
        "CREATE EXTENSION ext",
        "ALTER EXTENSION ext UPDATE TO ''",
        "ALTER EXTENSION ext UPDATE",
        "ALTER TYPE e ADD VALUE '' BEFORE ''",
        "ALTER TYPE e ADD VALUE '' AFTER ''",
        "ALTER TYPE e ADD VALUE ''",
        "ALTER TYPE e RENAME VALUE '' TO ''",
    ] {
        assert_fingerprint(sql);
    }
}

#[test]
fn fingerprint_rejects_invalid_utility_wrappers_like_the_reference() {
    for sql in [
        "CREATE RULE r AS ON INSERT TO t DO COPY t FROM ''",
        "CREATE RULE r AS ON INSERT TO t DO COMMENT ON TABLE t IS ''",
        "CREATE RULE r AS ON INSERT TO t DO SECURITY LABEL FOR '' ON TABLE t IS ''",
        "EXPLAIN COPY t FROM ''",
    ] {
        assert!(pg_query::fingerprint(sql).is_err(), "{sql}");
        assert!(fingerprint(sql).is_err(), "{sql}");
    }
}

#[test]
fn fingerprint_hashes_short_and_long_inputs() {
    for length in 1..=63 {
        assert_fingerprint(&format!("SELECT \"{}\"", "x".repeat(length)));
    }
    let columns = (0..160)
        .map(|n| format!("column_{n:03}_{}", "x".repeat(n % 61)))
        .collect::<Vec<_>>()
        .join(", ");
    assert_fingerprint(&format!("SELECT {columns} FROM t"));
}

#[test]
fn rejects_invalid_inputs() {
    for sql in [
        "SELECT FROM",
        "SELECT 'unterminated",
        "UPDATE t SET",
        "SELECT $",
        "SELECT (1 + )",
    ] {
        assert!(pg_query::normalize(sql).is_err(), "{sql}");
        assert!(pg_query::fingerprint(sql).is_err(), "{sql}");
        assert!(normalize(sql).is_err(), "{sql}");
        assert!(fingerprint(sql).is_err(), "{sql}");
    }
    assert!(normalize("SELECT 1\0").is_err());
    assert!(fingerprint("SELECT 1\0").is_err());
    // The C oracle asserts when the replacement overflows its signed range.
    assert!(matches!(
        normalize("SELECT $2147483647, 1"),
        Err(pg_parser::Error::Unsupported { offset: 20, .. })
    ));
}

#[test]
fn helpers_fit_on_a_256_kib_stack() {
    let sql = format!("SELECT f(a){} FROM t", " + 1".repeat(245));
    let expected_hash = pg_query::fingerprint(&sql).unwrap().value;
    let expected_sql = pg_query::normalize(&sql).unwrap();
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let tree = parse(&sql).unwrap();
            assert_eq!(tree.tables(), ["t"]);
            assert_eq!(tree.functions(), ["f"]);
            assert_eq!(normalize(&sql).unwrap(), expected_sql);
            assert_eq!(fingerprint(&sql).unwrap().value, expected_hash);

            let beyond_limit = format!("SELECT 1{}", " + 1".repeat(257));
            assert!(matches!(
                normalize(&beyond_limit),
                Err(pg_parser::Error::RecursionLimit { .. })
            ));
            assert!(matches!(
                fingerprint(&beyond_limit),
                Err(pg_parser::Error::RecursionLimit { .. })
            ));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn helpers_match_on_the_sql_corpus() {
    let mut todo = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/sql")];
    let mut paths = Vec::new();
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|ext| ext == "sql") {
                paths.push(path);
            }
        }
    }
    paths.sort();
    let mut matched = 0;
    for path in paths {
        let content = std::fs::read_to_string(&path).unwrap();
        let statements = pg_parser::split_with_scanner(&content)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        for sql in statements {
            if parse(sql).is_err() {
                // Some fixtures cover grammar the Rust parser still rejects.
                continue;
            }
            assert_fingerprint(sql);
            assert_eq!(
                normalize(sql).unwrap(),
                pg_query::normalize(sql).unwrap(),
                "{sql}"
            );
            matched += 1;
        }
    }
    assert!(matched > 0, "no corpus statements were compared");
    eprintln!("Compared normalization and fingerprinting for {matched} corpus statements");
}

#[test]
fn extraction_walks_a_4096_node_tree_on_a_256_kib_stack() {
    use pg_parser::{protobuf, NodeEnum};

    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let mut tree = parse("SELECT f(a) FROM t").unwrap().protobuf;
            let root = &mut tree.stmts[0].stmt;
            let mut child = root.take();
            for _ in 0..4096 {
                child = Some(Box::new(protobuf::Node {
                    node: Some(NodeEnum::AExpr(Box::new(protobuf::AExpr {
                        lexpr: child,
                        ..Default::default()
                    }))),
                }));
            }
            *root = child;
            let mut result = ParseResult::new(tree, String::new());
            assert_eq!(result.tables(), ["t"]);
            assert_eq!(result.functions(), ["f"]);

            // The test's synthetic AST exceeds the parser limit. Unlink it
            // iteratively so dropping the tree does not use the test stack.
            let mut child = result.protobuf.stmts[0].stmt.take();
            while let Some(node) = child {
                child = match node.node {
                    Some(NodeEnum::AExpr(mut expr)) => expr.lexpr.take(),
                    _ => None,
                };
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
