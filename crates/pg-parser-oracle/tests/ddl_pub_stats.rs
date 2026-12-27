//! W3-c: PG17 publication and extended-statistics grammar, including the
//! publication-list preprocessing actions and expression stack bounds.

use pg_parser_oracle::{diff_parse, Outcome};

const POSITIVE: &[&str] = &[
    "CREATE PUBLICATION p",
    "CREATE PUBLICATION p WITH (publish = 'insert, update', publish_via_partition_root = true)",
    "CREATE PUBLICATION p FOR ALL TABLES WITH (publish = 'truncate')",
    "CREATE PUBLICATION p FOR TABLE t",
    "CREATE PUBLICATION p FOR TABLE t (a, b) WHERE (a > 0 AND b IS NOT NULL), u, s.v (c)",
    "CREATE PUBLICATION p FOR TABLE ONLY (s.t), u *, ONLY v WHERE (true)",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, x, CURRENT_SCHEMA, y",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA CURRENT_SCHEMA, s, CURRENT_SCHEMA",
    "CREATE PUBLICATION p FOR TABLE t, tables, tables.in, ONLY (u) (a), v * (b)",
    "CREATE PUBLICATION p FOR TABLE t, TABLES IN SCHEMA s, x, TABLE ONLY u (a) WHERE (a IN (1, 2))",
    "CREATE PUBLICATION \"P\" FOR TABLE \"S\".\"T\" (\"A\") WHERE (\"A\" = U&'\\0061') WITH (x = 1, y, z = false)",
    "ALTER PUBLICATION p ADD TABLE t, u (a) WHERE (a > 1), TABLES IN SCHEMA CURRENT_SCHEMA, s",
    "ALTER PUBLICATION p SET TABLE ONLY t, u *, TABLES IN SCHEMA s",
    "ALTER PUBLICATION p DROP TABLE t (a) WHERE (a > 0), u",
    "ALTER PUBLICATION p SET (publish = 'delete', publish_generated_columns = stored)",
    "ALTER PUBLICATION p RENAME TO q",
    "ALTER PUBLICATION p OWNER TO CURRENT_USER",
    "DROP PUBLICATION p, q CASCADE",
    "DROP PUBLICATION IF EXISTS p RESTRICT",
    "CREATE STATISTICS s ON a, b FROM t",
    "CREATE STATISTICS ON a FROM t",
    "CREATE STATISTICS (ndistinct, dependencies, mcv) ON a, b FROM t",
    "CREATE STATISTICS IF NOT EXISTS s.x (ndistinct, anything) ON a, (b + 1), lower(c) FROM ONLY s.t",
    "CREATE STATISTICS s ON (a::int), (a[1]), (CASE WHEN a > 0 THEN b ELSE c END) FROM t AS x",
    "CREATE STATISTICS s ON coalesce(a, b), extract(year FROM c), current_date, current_time(2), CAST(a AS int) FROM t",
    "CREATE STATISTICS s ON json_arrayagg(a), json_object('a': b), collation for (a) FROM t",
    "CREATE STATISTICS s ON f(DISTINCT a ORDER BY b), g(*) FROM a LEFT JOIN b USING (x), c",
    "CREATE STATISTICS s ON (a + 1) FROM (SELECT a FROM t) x JOIN u ON x.a = u.a",
    "CREATE STATISTICS s ON a FROM f(1) WITH ORDINALITY AS x(a, n)",
    "CREATE STATISTICS s ON a FROM t TABLESAMPLE system(1) REPEATABLE(2)",
    "CREATE STATISTICS s ON a FROM LATERAL (SELECT 1) x",
    "CREATE STATISTICS s ON a FROM ROWS FROM (f(1) AS (a int), g()) AS x",
    "CREATE STATISTICS s ON a FROM XMLTABLE('/a' PASSING doc COLUMNS a int PATH '@id') x",
    "CREATE STATISTICS s ON a FROM JSON_TABLE(doc, '$' COLUMNS (a int PATH '$.a')) x",
    "CREATE STATISTICS if ON nulls, between, ((SELECT 1)) FROM t",
    "ALTER STATISTICS s SET STATISTICS 100",
    "ALTER STATISTICS IF EXISTS s.x SET STATISTICS -1",
    "ALTER STATISTICS s SET STATISTICS +0x10",
    "ALTER STATISTICS s SET STATISTICS DEFAULT",
    "ALTER STATISTICS s SET STATISTICS -2147483647",
    "ALTER STATISTICS s RENAME TO x",
    "ALTER STATISTICS s.x OWNER TO SESSION_USER",
    "ALTER STATISTICS s.x SET SCHEMA y",
];

const NEGATIVE: &[&str] = &[
    "CREATE PUBLICATION",
    "CREATE OR REPLACE PUBLICATION p",
    "CREATE TEMP PUBLICATION p",
    "CREATE PUBLICATION IF NOT EXISTS p",
    "CREATE PUBLICATION s.p",
    "CREATE PUBLICATION p FOR ALL TABLES, TABLE t",
    "CREATE PUBLICATION p FOR t",
    "CREATE PUBLICATION p FOR CURRENT_SCHEMA",
    "CREATE PUBLICATION p FOR TABLE CURRENT_SCHEMA",
    "CREATE PUBLICATION p FOR TABLE t, CURRENT_SCHEMA",
    "CREATE PUBLICATION p FOR TABLE t ()",
    "CREATE PUBLICATION p FOR TABLE t (a.b)",
    "CREATE PUBLICATION p FOR TABLE t WHERE a > 0",
    "CREATE PUBLICATION p FOR TABLE t WHERE ()",
    "CREATE PUBLICATION p FOR TABLE t WHERE (a AND)",
    "CREATE PUBLICATION p FOR TABLE t WHERE (a, b)",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, x.y",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, ONLY x",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, x *",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, x (a)",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA s, x WHERE (true)",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA CURRENT_SCHEMA()",
    "CREATE PUBLICATION p FOR TABLE t WITH ()",
    "ALTER PUBLICATION p ADD ALL TABLES",
    "ALTER PUBLICATION p ADD t",
    "ALTER PUBLICATION p SET TABLES IN SCHEMA s, x (a)",
    "ALTER PUBLICATION p DROP TABLE t WITH (x = true)",
    "ALTER PUBLICATION IF EXISTS p RENAME TO q",
    "ALTER PUBLICATION p SET SCHEMA s",
    "DROP PUBLICATION s.p",
    "CREATE STATISTICS IF NOT EXISTS ON a FROM t",
    "CREATE STATISTICS s () ON a FROM t",
    "CREATE STATISTICS s ON FROM t",
    "CREATE STATISTICS s ON a.b FROM t",
    "CREATE STATISTICS s ON a + b FROM t",
    "CREATE STATISTICS s ON 1 FROM t",
    "CREATE STATISTICS s ON (a, b) FROM t",
    "CREATE STATISTICS s ON f(a)::int FROM t",
    "CREATE STATISTICS s ON f(a) FILTER (WHERE true) FROM t",
    "CREATE STATISTICS s ON f(a) OVER () FROM t",
    "CREATE STATISTICS s ON a COLLATE \"C\" FROM t",
    "CREATE STATISTICS s ON a FROM",
    "CREATE STATISTICS s ON a FROM t WHERE true",
    "CREATE STATISTICS s ON a FROM t ORDER BY a",
    "ALTER STATISTICS s SET STATISTICS 2147483648",
    "ALTER STATISTICS s SET STATISTICS -2147483648",
    "ALTER STATISTICS s SET STATISTICS 1.0",
    "ALTER STATISTICS s SET STATISTICS NULL",
    "ALTER STATISTICS IF EXISTS s RENAME TO x",
    "ALTER STATISTICS IF EXISTS s OWNER TO r",
    "ALTER STATISTICS IF EXISTS s SET SCHEMA x",
];

fn assert_equal(sql: &str) {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql:?}: {diff:?}"
    );
}

#[test]
fn publication_and_statistics_trees_match() {
    for sql in POSITIVE {
        assert_equal(sql);
    }
    // Compare statement offsets and lengths as well as each statement's tree.
    assert_equal(&format!("  {};\n", POSITIVE.join("; /* next */\n")));
}

#[test]
fn publication_and_statistics_reject_invalid_forms() {
    for sql in NEGATIVE {
        assert!(pg_query::parse(sql).is_err(), "oracle accepted {sql:?}");
        assert!(
            matches!(pg_parser::parse(sql), Err(pg_parser::Error::Syntax { .. })),
            "expected Syntax: {sql:?}: {:?}",
            pg_parser::parse(sql)
        );
    }
}

#[test]
fn publication_and_statistics_token_mutations_match() {
    let mut cases = std::collections::BTreeSet::new();
    for sql in POSITIVE {
        let scan = pg_parser::scan(sql).expect("scan fixture");
        let tokens: Vec<_> = scan
            .tokens
            .iter()
            .map(|t| &sql[t.start as usize..t.end as usize])
            .collect();
        for i in 0..tokens.len() {
            for suffix in [
                "", "x", "1", "(", ")", ",", "x)", "NOT", "TABLE t", "FROM t",
            ] {
                cases.insert(format!("{} {suffix}", tokens[..i].join(" ")));
            }
            let mut deleted = tokens.clone();
            deleted.remove(i);
            cases.insert(deleted.join(" "));
            let mut doubled = tokens.clone();
            doubled.insert(i, tokens[i]);
            cases.insert(doubled.join(" "));
        }
    }
    // Slot-restricted keywords, decoded identifiers and lookahead tokens.
    for name in pg_parser::keywords::KEYWORDS
        .iter()
        .map(|k| k.name)
        .chain(["U&\"\\0061\""])
    {
        for sql in [
            format!("CREATE PUBLICATION p FOR TABLE {name}"),
            format!("CREATE PUBLICATION p FOR TABLE t, {name}"),
            format!("CREATE PUBLICATION p FOR TABLES IN SCHEMA s, {name}"),
            format!("CREATE STATISTICS s ON {name} FROM t"),
            format!("CREATE STATISTICS s ({name}) ON a FROM t"),
            format!("CREATE STATISTICS s ON {name}(a) FROM t"),
        ] {
            cases.insert(sql);
        }
    }
    let mut failures = Vec::new();
    let mut checked = 0;
    let mut unsupported_rejections = 0;
    for sql in &cases {
        let mut words = sql.split_whitespace();
        if !matches!(words.next(), Some("CREATE" | "ALTER" | "DROP"))
            || !matches!(words.next(), Some("PUBLICATION" | "STATISTICS"))
        {
            continue;
        }
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        checked += 1;
        let outcome = pg_parser_oracle::classify(sql, &oracle, &pure);
        // Shared expression readers can return Unsupported on malformed
        // operands. They must still reject every reference rejection; an
        // Unsupported result for reference-accepted SQL is a test failure.
        if oracle.is_err() && matches!(pure, Err(pg_parser::Error::Unsupported { .. })) {
            unsupported_rejections += 1;
        } else if outcome != Outcome::Equal {
            failures.push(format!("{sql:?}: {outcome:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    println!("{checked} publication/statistics mutations: no mismatch or fail-open; {unsupported_rejections} invalid inputs rejected as Unsupported");
}

const STACK_SHAPES: &[&str] = &[
    "CREATE PUBLICATION p FOR TABLE t WHERE ({expr})",
    "ALTER PUBLICATION p ADD TABLE t, u WHERE ({expr})",
    "CREATE STATISTICS s ON ({expr}) FROM t",
    "CREATE STATISTICS s ON f({expr}) FROM t",
    "CREATE STATISTICS s ON a FROM t JOIN u ON {expr}",
];
const STACK_CASE: &str = "PG_PARSER_PUB_STATS_STACK_CASE";
const STACK_EXPRESSIONS: &[(&str, &str)] =
    &[("(", ")"), ("1 + (", ")"), ("f(", ")"), ("(SELECT ", ")")];

fn deep_sql(shape: usize, expression: usize, n: usize) -> String {
    let (open, close) = STACK_EXPRESSIONS[expression];
    let expr = format!("{}1{}", open.repeat(n), close.repeat(n));
    STACK_SHAPES[shape].replace("{expr}", &expr)
}

#[test]
fn publication_and_statistics_respect_custom_max_depth() {
    for shape in 0..STACK_SHAPES.len() {
        for expression in 0..STACK_EXPRESSIONS.len() {
            let sql = deep_sql(shape, expression, 20);
            let result = pg_parser::parser::parse_with_options(
                &sql,
                pg_parser::ParserOptions { max_depth: 8 },
            )
            .map(|r| r.protobuf.stmts.len());
            assert!(
                matches!(
                    result,
                    Err(pg_parser::Error::RecursionLimit { limit: 8, .. })
                ),
                "shape {shape}, expression {expression}: {result:?}"
            );
        }
    }
}

#[test]
fn publication_and_statistics_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let parts: Vec<usize> = case
        .split(' ')
        .map(|s| s.parse().expect("case number"))
        .collect();
    let [shape, expression, n] = parts[..] else {
        panic!("shape, expression and depth")
    };
    let sql = deep_sql(shape, expression, n);
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            // Drop the tree on this stack too. Never Debug-format a deep tree:
            // a failed assertion must not overflow inside the diagnostic itself.
            let result = pg_parser::parse(&sql).map(|r| r.protobuf.stmts.len());
            assert!(
                matches!(result, Ok(1) | Err(pg_parser::Error::RecursionLimit { .. })),
                "{result:?}"
            );
            if n >= 1000 {
                assert!(
                    matches!(result, Err(pg_parser::Error::RecursionLimit { .. })),
                    "{result:?}"
                );
            }
        })
        .expect("small-stack thread")
        .join()
        .expect("thread must not panic");
}

#[test]
fn publication_and_statistics_fail_closed_on_256_kib_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    for shape in 0..STACK_SHAPES.len() {
        for expression in 0..STACK_EXPRESSIONS.len() {
            assert_equal(&deep_sql(shape, expression, 3));
            for n in [max, max + 1, 1000] {
                let output =
                    std::process::Command::new(std::env::current_exe().expect("test binary"))
                        .args([
                            "--exact",
                            "publication_and_statistics_stack_child",
                            "--nocapture",
                        ])
                        .env(STACK_CASE, format!("{shape} {expression} {n}"))
                        .output()
                        .expect("child process");
                assert!(
                    output.status.success(),
                    "shape {shape} expression {expression} depth {n}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
}
