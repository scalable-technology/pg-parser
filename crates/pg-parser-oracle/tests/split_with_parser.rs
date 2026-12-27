//! Differential parity tests for `pg_parser::split_with_parser` against
//! `pg_query::split_with_parser` (PostgreSQL 17.4 / libpg_query 6.1.1).

#[test]
fn split_with_parser_matches_oracle_exact_slices() {
    for sql in [
        "",
        "   -- comment only\n",
        ";;;",
        "SELECT 1",
        "SELECT 1;",
        "SELECT 1; SELECT 2;",
        "  /* head */ SELECT 1; /* mid */ SELECT 2 /* tail */ ",
        "; SELECT 1; ; INSERT INTO t VALUES ('a;b'); UPDATE t SET x = $q$;$q$; DELETE FROM t;",
        "CREATE TABLE t (a int); CREATE POLICY p ON t USING (a > 0); GRANT SELECT ON t TO r;",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END; $$; SELECT 1",
        "WITH a AS (SELECT 1) SELECT * FROM a; SELECT 'é;ü';",
    ] {
        let oracle = pg_query::split_with_parser(sql)
            .unwrap_or_else(|e| panic!("oracle rejected {sql:?}: {e}"));
        let pure = pg_parser::split_with_parser(sql)
            .unwrap_or_else(|e| panic!("pg_parser rejected {sql:?}: {e}"));
        assert_eq!(pure, oracle, "slice mismatch for {sql:?}");
    }
}

#[test]
fn split_with_parser_rejects_invalid_and_hostile_inputs() {
    for sql in [
        "SELECT 1; SELECT FROM;",
        "SELEC 2;",
        "SELECT 'unterminated",
        "SELECT 1\0; SELECT 2",
        "SELECT (1; SELECT 2)",
    ] {
        assert!(
            pg_query::split_with_parser(sql).is_err(),
            "oracle must reject {sql:?}"
        );
        assert!(
            pg_parser::split_with_parser(sql).is_err(),
            "pg_parser must reject {sql:?}"
        );
    }
}
