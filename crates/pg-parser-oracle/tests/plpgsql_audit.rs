//! Regressions from the independent audit of the M5 parser.

use pg_parser_oracle::diff_plpgsql;

fn routine(body: &str) -> String {
    format!("CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ {body} $$;")
}

fn rejects(cases: &[(&str, &str)]) {
    let mut failures = Vec::new();
    for (name, sql) in cases {
        assert!(
            pg_query::parse(sql).is_ok(),
            "invalid SQL envelope for {name}"
        );
        assert!(
            matches!(pg_query::parse_plpgsql(sql), Err(pg_query::Error::Parse(_))),
            "oracle must reject the body for {name}"
        );
        if let Err(error) = diff_plpgsql(sql) {
            failures.push(format!("{name}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn rejects_bodies(cases: &[(&str, &str)]) {
    let routines: Vec<_> = cases
        .iter()
        .map(|(name, body)| (*name, routine(body)))
        .collect();
    let sql: Vec<_> = routines
        .iter()
        .map(|(name, sql)| (*name, sql.as_str()))
        .collect();
    rejects(&sql);
}

fn accepts(sql: &str) {
    assert!(
        pg_query::parse_plpgsql(sql).is_ok(),
        "oracle rejected {sql}"
    );
    diff_plpgsql(sql).unwrap_or_else(|error| panic!("{sql}: {error}"));
}

#[test]
fn empty_statements_are_syntax_errors() {
    rejects_bodies(&[
        ("double semicolon", "BEGIN NULL;; END"),
        ("empty IF statement", "BEGIN IF true THEN ; END IF; END"),
        ("empty LOOP statement", "BEGIN LOOP ; END LOOP; END"),
        (
            "empty ELSE statement",
            "BEGIN IF true THEN NULL; ELSE ; END IF; END",
        ),
        (
            "empty handler statement",
            "BEGIN NULL; EXCEPTION WHEN OTHERS THEN ; END",
        ),
    ]);
    accepts(&routine(
        "BEGIN IF true THEN ELSE END IF; LOOP END LOOP; END",
    ));
}

#[test]
fn constants_cannot_be_query_for_destinations() {
    rejects_bodies(&[
        ("static query", "DECLARE c CONSTANT int := 1; BEGIN FOR c IN SELECT 1 LOOP NULL; END LOOP; END"),
        ("dynamic query", "DECLARE c CONSTANT int := 1; BEGIN FOR c IN EXECUTE 'SELECT 1' LOOP NULL; END LOOP; END"),
        ("scalar list", "DECLARE c CONSTANT int := 1; d int; BEGIN FOR c, d IN SELECT 1, 2 LOOP NULL; END LOOP; END"),
    ]);
    accepts(&routine(
        "DECLARE c CONSTANT int := 1; BEGIN FOR c IN 1..2 LOOP NULL; END LOOP; END",
    ));
}

#[test]
fn statements_reject_invalid_starts_and_plpgsql_tokens() {
    rejects_bodies(&[
        ("bare identifier", "BEGIN foobar; END"),
        (
            "arbitrary words",
            "BEGIN COMPLETELY BOGUS GIBBERISH 123; END",
        ),
        (
            "repeated exception section",
            "BEGIN NULL; EXCEPTION WHEN OTHERS THEN NULL; EXCEPTION WHEN OTHERS THEN NULL; END",
        ),
        ("directive in body", "BEGIN #option dump\nRETURN; END"),
    ]);
    rejects(&[(
        "parenthesized assignment target",
        "CREATE FUNCTION f(a int) RETURNS void LANGUAGE plpgsql AS $$ BEGIN (a) := 1; END $$;",
    )]);
    rejects_bodies(&[
        ("parenthesized select", "BEGIN ((SELECT 1)); END"),
        ("parenthesized values", "BEGIN (VALUES (2)); END"),
        ("parenthesized table", "BEGIN (TABLE t); END"),
        (
            "parenthesized with",
            "BEGIN (WITH t AS (SELECT 1) SELECT * FROM t); END",
        ),
        ("bare table stmt", "BEGIN TABLE t; END"),
    ]);
    accepts(&routine(
        "BEGIN SELECT 1; VALUES (2); WITH t AS (SELECT 1) SELECT * FROM t; END",
    ));
    // Query contexts (FOR, RETURN QUERY, OPEN, DECLARE CURSOR) permit
    // parenthesized queries and TABLE, unlike standalone stmt_execsql.
    accepts(&routine(
        "DECLARE r record; BEGIN FOR r IN (SELECT 1 FROM t) LOOP NULL; END LOOP; END",
    ));
    accepts(&routine(
        "DECLARE r record; BEGIN FOR r IN TABLE t LOOP NULL; END LOOP; END",
    ));
    accepts(
        "CREATE FUNCTION f() RETURNS SETOF int LANGUAGE plpgsql AS $$ BEGIN RETURN QUERY (SELECT 1 FROM t); END $$;",
    );
    accepts(
        "CREATE FUNCTION f() RETURNS SETOF int LANGUAGE plpgsql AS $$ BEGIN RETURN QUERY TABLE t; END $$;",
    );
    accepts(&routine(
        "DECLARE c refcursor; BEGIN OPEN c FOR (SELECT 1 FROM t); END",
    ));
    accepts(&routine(
        "DECLARE c refcursor; BEGIN OPEN c FOR TABLE t; END",
    ));
    accepts(&routine(
        "DECLARE c CURSOR FOR (SELECT 1 FROM t); BEGIN NULL; END",
    ));
    accepts(&routine("DECLARE c CURSOR FOR TABLE t; BEGIN NULL; END"));
}

#[test]
fn embedded_queries_reject_incomplete_clauses_and_operands() {
    rejects_bodies(&[
        ("ORDER BY", "BEGIN PERFORM 1 FROM t ORDER BY; END"),
        ("GROUP BY", "BEGIN PERFORM 1 FROM t GROUP BY; END"),
        ("LIMIT", "BEGIN PERFORM 1 FROM t LIMIT; END"),
        ("OFFSET", "BEGIN PERFORM 1 FROM t OFFSET; END"),
        ("JOIN", "BEGIN PERFORM 1 FROM t JOIN; END"),
        ("USING", "BEGIN PERFORM 1 FROM t JOIN u USING; END"),
        ("ON", "BEGIN PERFORM 1 FROM t JOIN u ON; END"),
        ("HAVING", "BEGIN PERFORM 1 FROM t HAVING; END"),
        (
            "comparison with wildcard",
            "BEGIN PERFORM 1 FROM t WHERE c = *; END",
        ),
        (
            "comparison with AND",
            "BEGIN PERFORM 1 FROM t WHERE c = AND d; END",
        ),
    ]);
    accepts(&routine("BEGIN PERFORM count(*) FROM t GROUP BY t.c HAVING count(*) > 0 ORDER BY t.c LIMIT 1 OFFSET 0; END"));
    accepts(&routine(
        "BEGIN PERFORM t.* FROM t; PERFORM 1 FROM t ORDER BY t.c USING OPERATOR(pg_catalog.<); END",
    ));
    accepts(&routine(
        "BEGIN PERFORM t.limit AS using FROM t; PERFORM c FROM t WHERE c = by; END",
    ));
}

#[test]
fn embedded_sql_uses_the_sql_parser_verdict() {
    rejects_bodies(&[
        (
            "trailing INSERT token",
            "BEGIN INSERT INTO t VALUES (1) GARBAGE; END",
        ),
        (
            "trailing CREATE TABLE token",
            "BEGIN CREATE TABLE t (a int) GARBAGE; END",
        ),
        (
            "extra FROM token",
            "BEGIN SELECT 1 FROM t GARBAGE EXTRA; END",
        ),
        (
            "extra token in IF query",
            "BEGIN IF x FROM t GARBAGE EXTRA THEN NULL; END IF; END",
        ),
    ]);
    // GARBAGE alone is a valid bare relation alias.
    accepts(&routine("BEGIN SELECT 1 FROM t GARBAGE; END"));
    accepts(&routine("BEGIN IF x FROM t GARBAGE THEN NULL; END IF; END"));
    accepts(&routine(
        "BEGIN CREATE VIEW v AS SELECT 1; CREATE TABLE t AS SELECT 1; EXPLAIN SELECT 1; END",
    ));
    accepts("CREATE TABLE t (a int); DO $$ BEGIN NULL; END $$");
}

#[test]
fn unbuilt_embedded_sql_propagates_unsupported() {
    let sql = routine("BEGIN CREATE RULE r AS ON INSERT TO t DO NOTHING; END");
    assert!(pg_query::parse_plpgsql(&sql).is_ok());
    assert!(matches!(
        pg_parser::parse_plpgsql(&sql),
        Err(pg_parser::Error::Unsupported { .. })
    ));
}

#[test]
fn raise_and_sqlstate_require_sconst() {
    rejects_bodies(&[
        ("Unicode RAISE format", "BEGIN RAISE NOTICE U&'hello'; END"),
        (
            "Unicode RAISE SQLSTATE",
            "BEGIN RAISE SQLSTATE U&'22012'; END",
        ),
        (
            "Unicode exception SQLSTATE",
            "BEGIN NULL; EXCEPTION WHEN SQLSTATE U&'22012' THEN NULL; END",
        ),
    ]);
    accepts(&routine("BEGIN RAISE NOTICE E'hello'; RAISE NOTICE $q$hello$q$; RAISE SQLSTATE '22012'; EXCEPTION WHEN SQLSTATE '22012' THEN NULL; END"));
    accepts(&routine(
        "BEGIN RAISE NOTICE USING MESSAGE = U&'hello'; END",
    ));
}

#[test]
fn routine_time_zone_accepts_interval() {
    for value in [
        "INTERVAL '+02:00'",
        "INTERVAL '02:30' HOUR TO MINUTE",
        "INTERVAL (2) '+02:00'",
    ] {
        accepts(&format!(
            "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN NULL; END $$ SET TIME ZONE {value};"
        ));
    }
}

#[test]
fn plpgsql_expr_forbids_into_setops_and_locking_before_limit() {
    // PG17 gram.y PLpgSQL_Expr forbids INTO, set operations, and FOR <lock>
    // preceding LIMIT/OFFSET/FETCH across every expression slot.
    rejects_bodies(&[
        (
            "assign INTO",
            "DECLARE x int; BEGIN x := 1 INTO TEMP TABLE pwned; END",
        ),
        (
            "assign INTO after FROM",
            "DECLARE x int; BEGIN x := 1 FROM t INTO pwned; END",
        ),
        (
            "IF UNION",
            "BEGIN IF 1 UNION SELECT 2 THEN NULL; END IF; END",
        ),
        (
            "assign paren UNION",
            "DECLARE x int; BEGIN x := (SELECT 1) UNION SELECT 2; END",
        ),
        ("RETURN INTERSECT", "BEGIN RETURN 1 INTERSECT SELECT 1; END"),
        (
            "WHILE EXCEPT",
            "BEGIN WHILE 1 EXCEPT SELECT 2 LOOP NULL; END LOOP; END",
        ),
        (
            "FOR UPDATE LIMIT",
            "DECLARE x int; BEGIN x := 1 FROM t FOR UPDATE LIMIT 1; END",
        ),
        (
            "FOR NO KEY UPDATE LIMIT",
            "DECLARE x int; BEGIN x := 1 FROM t FOR NO KEY UPDATE LIMIT 1; END",
        ),
        (
            "FOR SHARE OFFSET",
            "DECLARE x int; BEGIN x := 1 FROM t FOR SHARE OFFSET 1; END",
        ),
        (
            "FOR UPDATE FETCH",
            "DECLARE x int; BEGIN x := 1 FROM t FOR UPDATE FETCH FIRST 1 ROW ONLY; END",
        ),
        (
            "FOR READ ONLY LIMIT",
            "DECLARE x int; BEGIN x := 1 FROM t FOR READ ONLY LIMIT 1; END",
        ),
    ]);
    // Valid PLpgSQL_Expr forms that MUST remain accepted.
    accepts(&routine(
        "DECLARE x int; BEGIN x := DISTINCT 1 FROM t ORDER BY 1 LIMIT 1 FOR UPDATE; END",
    ));
    accepts(&routine(
        "DECLARE x int; BEGIN x := 1 FROM t OFFSET 0 FETCH FIRST 1 ROW ONLY FOR SHARE; END",
    ));
    accepts(&routine(
        "DECLARE x int; BEGIN x := (SELECT 1 UNION SELECT 2); END",
    ));
}
