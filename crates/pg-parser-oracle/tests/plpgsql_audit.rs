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
    let sql = routine("BEGIN CREATE DOMAIN d int UNIQUE; END");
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

/// Report f524g7: a dotted name resolves as `plpgsql_ns_lookup` (pl_funcs.c)
/// resolves it, block by block from the innermost. A scalar takes no field,
/// so it is passed over for `r.x`: an integer `FOR r` loop's new `r` leaves
/// `r.x` the field of an outer record `r`. In each block an unqualified name
/// comes before the block's label, so `b.r` in a block labelled `b` is that
/// block's `r`, not the field `r` of an outer record `b`. `a.b.c` is one
/// name, as PL/pgSQL's scanner reads it, in every target.
#[test]
fn dotted_names_resolve_block_by_block() {
    for body in [
        // An integer FOR loop's scalar `r` passes `r.x` to the outer record.
        "DECLARE r record; BEGIN FOR r IN 1..10 LOOP r.x := 1; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..3 BY 1 LOOP r.x := 1; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..3 LOOP r.x.y := 1; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..10 LOOP SELECT 1 INTO r.x; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..10 LOOP GET DIAGNOSTICS r.x = ROW_COUNT; END LOOP; END",
        "DECLARE r record; c refcursor; BEGIN FOR r IN 1..3 LOOP FETCH c INTO r.x; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..3 LOOP EXECUTE 'x' INTO r.x; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..3 LOOP FOR r IN SELECT 1 AS x LOOP r.x := 1; END LOOP; END LOOP; END",
        "DECLARE c CURSOR FOR SELECT 1 AS x; BEGIN FOR r IN c LOOP FOR r IN 1..2 LOOP r.x := 1; END LOOP; END LOOP; END",
        // ... and the field datum exists, read in an expression.
        "DECLARE r record; BEGIN FOR r IN 1..3 LOOP RETURN r.x; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..10 LOOP RETURN r.x.y; END LOOP; END",
        "DECLARE r record; BEGIN FOR r IN 1..3 LOOP RAISE NOTICE '%', r.x; END LOOP; END",
        "DECLARE r record; x int; BEGIN FOR r IN 1..3 LOOP x := r.x; END LOOP; END",
        "DECLARE r record; x int; BEGIN FOR r IN 1..3 LOOP CALL p(r.x); END LOOP; END",
        // The loop variable itself, and the outer record after the loop.
        "DECLARE r record; BEGIN FOR r IN 1..10 LOOP r := 1; END LOOP; r.x := 1; END",
        "<<b>> DECLARE r record; BEGIN FOR r IN 1..3 LOOP b.r.x := 1; END LOOP; END",
        "<<b>> DECLARE r int; BEGIN <<l>> FOR r IN 1..3 LOOP l.r := 1; b.r := 2; END LOOP; END",
        "DECLARE c CURSOR FOR SELECT 1 AS x; r record; BEGIN FOR r IN c LOOP r.x := 1; END LOOP; r.y := 2; END",
        "DECLARE r record; BEGIN FOR r IN SELECT 1 AS x LOOP PERFORM r.x; END LOOP; END",
        "DECLARE rec record; BEGIN FOR rec IN SELECT rec.x LOOP PERFORM rec.x; END LOOP; END",
        // A block's label after its own names, before outer blocks.
        "DECLARE b record; BEGIN <<b>> DECLARE r int; BEGIN b.r := 1; END; END",
        "DECLARE b record; BEGIN <<b>> DECLARE r int; BEGIN PERFORM b.r; RETURN b.r; END; END",
        "DECLARE b record; BEGIN <<b>> DECLARE r record; BEGIN b.r.x := 1; RETURN b.r.x; END; END",
        "DECLARE b record; BEGIN <<b>> DECLARE r int; BEGIN b.r.x := 1; END; END",
        "<<b>> DECLARE r record; BEGIN DECLARE b int; BEGIN b.r.x := 1; RETURN b.r; END; END",
        // Three names are one word in every target.
        "DECLARE r record; BEGIN SELECT 1 INTO r.x.y; END",
        "DECLARE r record; a int; BEGIN SELECT 1, 2 INTO a, r.x.y; END",
        "DECLARE \"a.b\" record; c int; BEGIN SELECT 1, 2 INTO c, \"a.b\".x.y; END",
        "DECLARE r record; BEGIN GET DIAGNOSTICS r.x.y = ROW_COUNT; END",
        // ALIAS FOR looks its names up the same way.
        "DECLARE r record; a ALIAS FOR r.x; BEGIN a.y := 1; RETURN a.z; END",
        "<<b>> DECLARE r int; a ALIAS FOR b.r; BEGIN a := 1; END",
        "<<b>> DECLARE r record; a ALIAS FOR b.r.x; BEGIN a.y := 1; END",
    ] {
        accepts(&routine(body));
    }
    rejects_bodies(&[
        (
            "scalar has no field",
            "DECLARE r int; s record; BEGIN FOR r IN SELECT 1 LOOP r.x := 2; END LOOP; END",
        ),
        (
            "field of a scalar after a cursor loop",
            "DECLARE c CURSOR FOR SELECT 1 AS x; r int; BEGIN FOR r IN c LOOP NULL; END LOOP; r.x := 1; END",
        ),
        (
            "alias of a scalar's field",
            "DECLARE r int; a ALIAS FOR r.x; BEGIN a := 1; END",
        ),
        (
            "alias of a label-qualified scalar's field",
            "<<b>> DECLARE r int; a ALIAS FOR b.r.x; BEGIN a := 1; END",
        ),
        (
            "FOR over rows needs a record",
            "BEGIN FOR r IN SELECT 1 AS x LOOP PERFORM r.x; END LOOP; END",
        ),
    ]);
}

fn inline(body: &str) -> String {
    format!("DO $$ {body} $$;")
}

/// Report 3at9he: libpg_query compiles a DO body with PostgreSQL's own
/// `plpgsql_compile_inline` (pl_comp.c), and a function with its own copy
/// in pg_query_parse_plpgsql.c. Their `add_dummy_return` differ: pl_comp.c
/// puts the RETURN in a new outer block when the root block has a label as
/// well as when it has an EXCEPTION section; the copy does only for the
/// EXCEPTION section. The outermost label is `inline_code_block` for DO and
/// the function's first name otherwise; it labels the namespace that holds
/// the parameters and `found`, not the root block's declarations.
#[test]
fn root_block_labels_follow_each_compiler() {
    for body in [
        "<<b>> DECLARE x int; BEGIN b.x := 1; END",
        "<<b>> BEGIN NULL; END",
        "<<b>> BEGIN END",
        "<<b>> BEGIN RETURN; END",
        "<<b>> BEGIN NULL; END b",
        "<<b>> DECLARE x int; BEGIN NULL; END b;",
        "<<b>> BEGIN NULL; EXCEPTION WHEN OTHERS THEN NULL; END",
        "<<b>> BEGIN RETURN; EXCEPTION WHEN OTHERS THEN RETURN; END",
        "<<b>> DECLARE x int; BEGIN NULL; EXCEPTION WHEN OTHERS THEN b.x := 1; END",
        "#variable_conflict use_column\n<<b>> BEGIN NULL; END",
        // Fields and subscripts under a label-qualified name.
        "<<b>> DECLARE r record; BEGIN b.r.x := 1; END",
        "<<b>> DECLARE arr int[]; BEGIN b.arr[1] := 1; END",
        "<<b>> DECLARE r record; BEGIN b.r.arr[1] := 1; END",
        "<<x>> DECLARE x int; BEGIN x.x := 1; END",
        // Nested and shadowing labels.
        "<<o1>> DECLARE x int; BEGIN <<i1>> DECLARE x int; BEGIN o1.x := 1; i1.x := 2; END; END",
        "<<b>> DECLARE x int; BEGIN <<b>> DECLARE x int; BEGIN b.x := 1; END; END",
        "<<b>> BEGIN <<c>> BEGIN EXIT b; END; END",
        // Every kind of target and reference.
        "<<b>> DECLARE x int; BEGIN SELECT 1 INTO b.x; END",
        "<<b>> DECLARE x int; y int; BEGIN SELECT 1, 2 INTO b.x, b.y; END",
        "<<b>> DECLARE r record; BEGIN SELECT 1 AS a INTO b.r; END",
        "<<b>> DECLARE x int; BEGIN EXECUTE 'SELECT 1' INTO b.x; END",
        "<<b>> DECLARE x int; BEGIN FOR b.x IN SELECT 1 LOOP END LOOP; END",
        "<<b>> DECLARE x int; BEGIN FOR i IN 1..2 LOOP b.x := i; END LOOP; END",
        "<<b>> DECLARE x int; BEGIN GET DIAGNOSTICS b.x = ROW_COUNT; END",
        "<<b>> DECLARE cur refcursor; BEGIN OPEN b.cur FOR SELECT 1; CLOSE b.cur; END",
        "<<b>> DECLARE cur refcursor; x int; BEGIN FETCH b.cur INTO b.x; END",
        "<<b>> BEGIN LOOP EXIT b; END LOOP; END",
        "<<b>> BEGIN EXIT b; END",
        "<<b>> DECLARE x int; BEGIN RAISE NOTICE '%', b.x; END",
        "<<b>> DECLARE x int; BEGIN PERFORM b.x + 1; END",
        "<<b>> DECLARE x int; BEGIN IF b.x > 0 THEN NULL; END IF; END",
    ] {
        accepts(&inline(body));
        accepts(&routine(body));
    }
    for sql in [
        "DO LANGUAGE plpgsql $$ <<b>> BEGIN NULL; END $$;",
        // The outermost label names the parameters and `found`.
        "DO $$ BEGIN inline_code_block.found := true; END $$;",
        "DO $$ <<b>> BEGIN inline_code_block.found := true; END $$;",
        "DO $$ DECLARE found int; BEGIN inline_code_block.found := 1; END $$;",
        "DO $$ <<inline_code_block>> DECLARE x int; BEGIN inline_code_block.x := 1; END $$;",
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN f.found := true; END $$;",
        "CREATE FUNCTION f(a int) RETURNS void LANGUAGE plpgsql AS $$ BEGIN f.a := 1; END $$;",
        "CREATE FUNCTION f(a int) RETURNS void LANGUAGE plpgsql AS $$ <<b>> DECLARE a int; BEGIN f.a := 1; b.a := 2; END $$;",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ <<b>> BEGIN RETURN 1; END $$;",
        "CREATE FUNCTION f() RETURNS SETOF int LANGUAGE plpgsql AS $$ <<b>> BEGIN RETURN NEXT 1; END $$;",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$ <<b>> BEGIN trg.new.x := 1; RETURN NEW; END $$;",
    ] {
        accepts(sql);
    }
    rejects(&[
        ("label without the name", "DO $$ <<b>> DECLARE x int; BEGIN b.missing := 1; END $$;"),
        ("unknown label", "DO $$ <<b>> DECLARE x int; BEGIN unknown_label.x := 1; END $$;"),
        ("label-qualified constant", "DO $$ <<b>> DECLARE c CONSTANT int := 1; BEGIN b.c := 2; END $$;"),
        ("DO label does not hold the root block's names", "DO $$ DECLARE x int; BEGIN inline_code_block.x := 1; END $$;"),
        ("DO label does not hold a root record", "DO $$ DECLARE r record; BEGIN inline_code_block.r.x := 1; END $$;"),
        ("DO has no function-name label", "DO $$ BEGIN f.found := true; END $$;"),
        ("function label does not hold the root block's names", "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ DECLARE x int; BEGIN f.x := 1; END $$;"),
        ("schema is the function label", "CREATE FUNCTION s.f() RETURNS void LANGUAGE plpgsql AS $$ DECLARE x int; BEGIN s.x := 1; END $$;"),
        ("procedure label does not hold the root block's names", "CREATE PROCEDURE p() LANGUAGE plpgsql AS $$ <<b>> DECLARE x int; BEGIN p.x := 1; END $$;"),
        ("root label does not hold parameters", "CREATE FUNCTION f(OUT o int) LANGUAGE plpgsql AS $$ <<b>> BEGIN b.o := 1; END $$;"),
        ("function has no inline_code_block label", "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN inline_code_block.found := true; END $$;"),
    ]);
}
