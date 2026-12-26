//! The expected tree comes from the oracle, independently of the pure parser.
//! Only source positions may change when SQL is rendered and parsed again.

use pg_parser_oracle::{compare_deparse_trees, diff_deparse, diff_deparse_tree};

fn roundtrips(cases: &[&str]) {
    let mut failures = 0;
    let mut first_failure = None;
    for (case, sql) in cases.iter().enumerate() {
        let expected = pg_query::parse(sql).expect("public fixture must parse in PG17");
        assert!(
            !expected.protobuf.stmts.is_empty(),
            "fixture needs a statement"
        );
        // The expected tree always comes directly from the oracle.
        for (entry, result) in [
            ("tree", diff_deparse_tree(&expected.protobuf)),
            ("SQL", diff_deparse(sql)),
        ] {
            if let Err(error) = result {
                failures += 1;
                first_failure.get_or_insert((case, entry, error));
            }
        }
    }
    assert!(
        failures == 0,
        "{failures} public fixture checks failed; first (case, entry, error): {first_failure:?}"
    );
}

#[test]
fn deparse_roundtrip_preserves_expressions_and_statement_order() {
    roundtrips(&[
        "SELECT 1",
        "  /* positions change */ SELECT (1 + 2) * 3 AS total; SELECT 4 - (5 - 6);",
        "SELECT '雪', E'line\\nquote''', NULL, true, $1::int4",
        "SELECT CASE WHEN a > 2 THEN coalesce(b, 3) ELSE 4 END FROM t WHERE x AND (y OR z)",
        "SELECT a::numeric(10,2), ARRAY[1,2], ROW(1,'x'), f(1, b => 2)",
    ]);
}

#[test]
fn deparse_roundtrip_preserves_nested_selects() {
    roundtrips(&[
        "SELECT (SELECT 1), EXISTS (SELECT 2)",
        "WITH c AS (SELECT 1 AS a) SELECT a FROM c",
        "SELECT * FROM (SELECT 1) AS t",
        "SELECT (SELECT a FROM t WHERE a = (SELECT 2))",
    ]);
}

#[test]
fn deparse_roundtrip_accepts_empty_trees() {
    for sql in ["", "-- only a comment\n", "; ;"] {
        let expected = pg_query::parse(sql).expect("empty SQL is valid");
        assert!(expected.protobuf.stmts.is_empty());
        let results = [diff_deparse_tree(&expected.protobuf), diff_deparse(sql)];
        assert!(results.iter().all(Result::is_ok), "{results:?}");
    }
}

#[test]
fn deparse_roundtrip_rejects_invalid_original_sql_before_deparsing() {
    for sql in ["SELECT (", "SELECT 1 +", "SELECT FROM", "SELECT '\0'"] {
        assert!(
            pg_query::parse(sql).is_err(),
            "negative fixture must be rejected"
        );
        let error = diff_deparse(sql).expect_err("original oracle parse must fail");
        assert!(error.starts_with("pg_query::parse failed"), "{error}");
    }
}

#[test]
fn deparse_roundtrip_comparison_rejects_changed_semantic_fields() {
    let expected = pg_query::parse("SELECT 1 AS value").expect("public fixture");
    let same = pg_query::parse(" /* different positions */ SELECT 1 AS value;")
        .expect("public fixture with changed positions");
    compare_deparse_trees(&same.protobuf, &expected.protobuf)
        .expect("only source positions differ");

    for (sql, field) in [("SELECT 2 AS value", "ival"), ("SELECT 1 AS other", "name")] {
        let changed = pg_query::parse(sql).expect("changed SQL is still valid");
        let error = compare_deparse_trees(&changed.protobuf, &expected.protobuf)
            .expect_err("valid SQL with a changed semantic field must fail");
        assert!(error.contains("tree mismatch"), "{error}");
        assert!(
            error.contains(field),
            "comparison must reach {field}: {error}"
        );
    }
}
