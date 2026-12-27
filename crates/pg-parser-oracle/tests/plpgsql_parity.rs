//! Independently authored examples, checked against the pinned, patched PG17 oracle.
//! No normalizer, unsupported baseline, or exception bucket is permitted here.

fn function(body: &str) -> String {
    format!("CREATE FUNCTION public.probe(a integer) RETURNS integer LANGUAGE plpgsql AS $body${body}$body$;")
}

fn exact_parity(sql: &str) -> Result<(), String> {
    // This check is deliberately independent of the coordinator's diff helper.
    match (pg_query::parse_plpgsql(sql), pg_parser::parse_plpgsql(sql)) {
        (Ok(expected), Ok(actual)) => {
            let actual = actual
                .iter()
                .map(|routine| serde_json::from_str(&routine.to_json()))
                .collect::<Result<Vec<serde_json::Value>, _>>()
                .map_err(|error| error.to_string())?;
            let actual = serde_json::Value::Array(actual);
            if actual != expected {
                return Err(format!("JSON differs: expected {expected}, got {actual}"));
            }
        }
        (Ok(_), Err(error)) => return Err(format!("pure parser rejected: {error}")),
        (Err(error), Ok(_)) => return Err(format!("FAIL-OPEN: oracle rejected: {error}")),
        (Err(_), Err(pg_parser::Error::Unsupported { .. })) => {
            return Err("negative fixture reached the Unsupported scaffold".into());
        }
        (Err(_), Err(_)) => {}
    }
    match (
        pg_query::parse_plpgsql(sql),
        pg_parser::parse_plpgsql_json(sql),
    ) {
        (Ok(expected), Ok(actual)) => {
            let actual: serde_json::Value =
                serde_json::from_str(&actual).map_err(|error| error.to_string())?;
            if actual != expected {
                return Err(format!(
                    "JSON API differs: expected {expected}, got {actual}"
                ));
            }
        }
        (Ok(_), Err(error)) => return Err(format!("JSON API rejected: {error}")),
        (Err(error), Ok(_)) => return Err(format!("FAIL-OPEN in JSON API: {error}")),
        (Err(_), Err(pg_parser::Error::Unsupported { .. })) => {
            return Err("JSON API negative reached the Unsupported scaffold".into());
        }
        (Err(_), Err(_)) => {}
    }
    pg_parser_oracle::diff_plpgsql(sql)
}

const VALID_BODIES: &[(&str, &str)] = &[
    ("empty", "BEGIN END"),
    ("return", "BEGIN RETURN a + 1; END"),
    ("declarations", "DECLARE x integer := 1; y CONSTANT text NOT NULL DEFAULT 'ok'; BEGIN x = x + 1; RETURN x; END"),
    ("alias", "DECLARE arg ALIAS FOR $1; BEGIN RETURN arg; END"),
    ("types", "DECLARE x public.t.id%TYPE; r public.t%ROWTYPE; BEGIN RETURN a; END"),
    ("record", "DECLARE r record; BEGIN SELECT 1 AS n INTO r; RETURN r.n; END"),
    ("if", "BEGIN IF a > 0 THEN RETURN 1; ELSIF a = 0 THEN RETURN 0; ELSE RETURN -1; END IF; END"),
    ("case", "BEGIN CASE a WHEN 1, 2 THEN RETURN 3; ELSE RETURN 4; END CASE; END"),
    ("searched_case", "BEGIN CASE WHEN a IS NULL THEN RETURN 0; ELSE RETURN a; END CASE; END"),
    ("loop", "DECLARE x integer := 0; BEGIN LOOP x := x + 1; CONTINUE WHEN x < 2; EXIT WHEN x > 2; END LOOP; RETURN x; END"),
    ("while", "BEGIN WHILE a > 0 LOOP a := a - 1; END LOOP; RETURN a; END"),
    ("integer_for", "BEGIN FOR i IN REVERSE 10..1 BY 2 LOOP PERFORM i; END LOOP; RETURN a; END"),
    ("query_for", "DECLARE r record; BEGIN FOR r IN SELECT n FROM generate_series(1, 3) AS n LOOP PERFORM r.n; END LOOP; RETURN a; END"),
    ("dynamic_for", "DECLARE r record; BEGIN FOR r IN EXECUTE 'SELECT $1 AS n' USING a LOOP PERFORM r.n; END LOOP; RETURN a; END"),
    ("foreach", "DECLARE x integer; BEGIN FOREACH x IN ARRAY ARRAY[1,2,3] LOOP a := a + x; END LOOP; RETURN a; END"),
    ("foreach_slice", "DECLARE x integer[]; BEGIN FOREACH x SLICE 1 IN ARRAY ARRAY[[1,2],[3,4]] LOOP PERFORM x; END LOOP; RETURN a; END"),
    ("labels", "<<outer_block>> BEGIN <<inner_loop>> LOOP EXIT inner_loop; END LOOP inner_loop; RETURN a; END outer_block"),
    ("nested_block", "DECLARE x integer := 1; BEGIN DECLARE x integer := 2; BEGIN PERFORM x; END; RETURN x; END"),
    ("exception", "BEGIN RETURN 1 / a; EXCEPTION WHEN division_by_zero OR numeric_value_out_of_range THEN RETURN 0; WHEN OTHERS THEN RAISE; END"),
    ("raise", "BEGIN RAISE NOTICE 'value %, literal %%', a USING HINT = 'try again'; RETURN a; END"),
    ("raise_sqlstate", "BEGIN RAISE SQLSTATE '22012' USING MESSAGE = 'bad arithmetic', DETAIL = 'probe'; END"),
    ("assert", "BEGIN ASSERT a > 0, 'positive required'; RETURN a; END"),
    ("diagnostics", "DECLARE n bigint; BEGIN PERFORM a; GET DIAGNOSTICS n = ROW_COUNT; RETURN n; END"),
    ("stacked_diagnostics", "DECLARE msg text; BEGIN RETURN a; EXCEPTION WHEN OTHERS THEN GET STACKED DIAGNOSTICS msg = MESSAGE_TEXT; RETURN 0; END"),
    ("execute", "DECLARE x integer; BEGIN EXECUTE 'SELECT $1' INTO STRICT x USING a; RETURN x; END"),
    ("select_into", "DECLARE x integer; BEGIN SELECT a INTO STRICT x; RETURN x; END"),
    ("dml", "BEGIN INSERT INTO t VALUES (a); UPDATE t SET n = a WHERE n = 0; DELETE FROM t WHERE n < 0; RETURN a; END"),
    ("cursor", "DECLARE c CURSOR (n integer) FOR SELECT n; x integer; BEGIN OPEN c(a); FETCH NEXT FROM c INTO x; MOVE BACKWARD 1 FROM c; CLOSE c; RETURN x; END"),
    ("refcursor", "DECLARE c refcursor; x integer; BEGIN OPEN c FOR EXECUTE 'SELECT $1' USING a; FETCH c INTO x; CLOSE c; RETURN x; END"),
    ("array_assignment", "DECLARE x integer[] := ARRAY[1,2]; BEGIN x[1] := a; RETURN x[1]; END"),
    ("comments_unicode", "DECLARE \"雪\" integer := 1; BEGIN /* outer /* inner */ done */ -- line\n RETURN \"雪\"; END"),
    ("quoted_delimiters", "BEGIN PERFORM '; END; $$'; PERFORM $q$BEGIN; END;$q$; RETURN a; END"),
    ("compiler_option", "#variable_conflict use_variable\nBEGIN RETURN a; END"),
    ("compiler_directives", "#option dump\n#print_strict_params on\n#variable_conflict use_column\nBEGIN RETURN a; END"),
    ("collation", "DECLARE x text COLLATE \"C\" := 'a'; BEGIN PERFORM x; RETURN a; END"),
    ("record_indirection", "DECLARE r record; BEGIN r.f.g := a; r.* := a; RETURN r.f; END"),
    ("cursor_for", "DECLARE c CURSOR (p integer, q integer) FOR SELECT p, q; BEGIN FOR r IN c(q := 1, p := a) LOOP PERFORM r.p; END LOOP; RETURN a; END"),
    ("merge_into", "DECLARE x integer; BEGIN MERGE INTO t AS dst USING s ON dst.id = s.id WHEN MATCHED THEN UPDATE SET n = s.n WHEN NOT MATCHED THEN INSERT (id, n) VALUES (s.id, s.n) RETURNING dst.n INTO x; RETURN x; END"),
    ("call_and_transactions", "BEGIN CALL p(a); COMMIT AND NO CHAIN; ROLLBACK AND CHAIN; RETURN a; END"),

];

/// These complete statements keep invalid SQL inside an otherwise valid envelope.
const INVALID_BODIES: &[(&str, &str)] = &[
    ("missing_end", "BEGIN RETURN a;"),
    ("missing_semicolon", "BEGIN RETURN a END"),
    ("unknown_variable", "BEGIN missing := 1; RETURN a; END"),
    (
        "bad_initializer",
        "DECLARE x integer := ; BEGIN RETURN a; END",
    ),
    ("bad_if", "BEGIN IF a > 0 RETURN a; END IF; END"),
    ("bad_case", "BEGIN CASE WHEN THEN RETURN 1; END CASE; END"),
    ("bad_loop", "BEGIN LOOP RETURN a; END IF; END"),
    ("bad_perform", "BEGIN PERFORM 1 +; RETURN a; END"),
    ("bad_return", "BEGIN RETURN 1 +; END"),
    ("bad_assignment", "BEGIN a := 1 +; RETURN a; END"),
    (
        "bad_assignment_target",
        "BEGIN a[1] garbage := 1; RETURN a; END",
    ),
    ("bad_select", "BEGIN SELECT FROM; RETURN a; END"),
    (
        "bad_insert",
        "BEGIN INSERT INTO t VALUES (1 +); RETURN a; END",
    ),
    ("bad_update", "BEGIN UPDATE t SET n =; RETURN a; END"),
    ("bad_delete", "BEGIN DELETE FROM t WHERE; RETURN a; END"),
    ("bad_execute_expression", "BEGIN EXECUTE 1 +; RETURN a; END"),
    ("bad_condition", "BEGIN IF 1 + THEN RETURN a; END IF; END"),
    (
        "bad_raise_arity",
        "BEGIN RAISE NOTICE '% %', a; RETURN a; END",
    ),
    (
        "bad_diagnostics",
        "BEGIN GET DIAGNOSTICS a = NOT_A_DIAGNOSTIC; RETURN a; END",
    ),
    ("bad_exit_label", "BEGIN EXIT missing_label; RETURN a; END"),
    ("bad_end_label", "<<one>> BEGIN RETURN a; END two"),
];

#[test]
fn public_grammar_examples_have_exact_parity() {
    let mut failures = Vec::new();
    for &(name, body) in VALID_BODIES {
        let sql = function(body);
        if let Err(error) = pg_query::parse_plpgsql(&sql) {
            failures.push(format!("invalid positive fixture {name}: {error}"));
            continue;
        }
        if let Err(error) = exact_parity(&sql) {
            failures.push(format!("{name}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn invalid_embedded_sql_and_plpgsql_fail_closed() {
    let mut failures = Vec::new();
    for &(name, body) in INVALID_BODIES {
        let sql = function(body);
        // Prove that the outer SQL parser gets as far as the PL/pgSQL body.
        assert!(pg_query::parse(&sql).is_ok(), "outer envelope: {name}");
        if pg_query::parse_plpgsql(&sql).is_ok() {
            failures.push(format!("oracle accepted negative fixture {name}"));
            continue;
        }
        if pg_parser::parse_plpgsql(&sql).is_ok() {
            failures.push(format!("FAIL-OPEN: {name}"));
        }
        if let Err(error) = exact_parity(&sql) {
            failures.push(format!("{name}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn envelopes_procedures_triggers_and_set_results_have_parity() {
    let cases = [
        "DO $$ BEGIN NULL; END $$;",
        "DO LANGUAGE plpgsql $body$ BEGIN PERFORM 1; END $body$;",
        "CREATE PROCEDURE p(IN a integer) LANGUAGE plpgsql AS $$ BEGIN COMMIT; ROLLBACK; END $$;",
        "CREATE FUNCTION t() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; RETURN NEW; END $$;",
        "CREATE FUNCTION e() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE '%', TG_EVENT; RETURN; END $$;",
        "CREATE FUNCTION s() RETURNS SETOF integer LANGUAGE plpgsql AS $$ BEGIN RETURN NEXT 1; RETURN QUERY SELECT 2; RETURN QUERY EXECUTE 'SELECT $1' USING 3; RETURN; END $$;",
        "CREATE FUNCTION o(OUT a integer) LANGUAGE plpgsql AS $$ BEGIN a := 1; RETURN; END $$;",
        "CREATE FUNCTION f() RETURNS void AS 'BEGIN NULL; END' LANGUAGE plpgsql;",
        "CREATE FUNCTION f() RETURNS void AS $$ BEGIN NULL; END $$;",
        "CREATE FUNCTION f() RETURNS void LANGUAGE \"PLPGSQL\" AS $$ BEGIN NULL; END $$;",
        "CREATE FUNCTION f() RETURNS void LANGUAGE \"plpgsql\" AS E'BEGIN\\nNULL; END';",
        "SELECT 1; CREATE FUNCTION f() RETURNS void LANGUAGE sql AS $$ SELECT 1 $$; DO $$ BEGIN NULL; END $$; DO $$ BEGIN PERFORM 2; END $$;",
        "-- no functions\nSELECT 1;",
        "",
    ];
    let mut failures = Vec::new();
    for (i, sql) in cases.iter().enumerate() {
        if let Err(error) = pg_query::parse_plpgsql(sql) {
            failures.push(format!("invalid envelope fixture {i}: {error}"));
        } else if let Err(error) = exact_parity(sql) {
            failures.push(format!("envelope {i}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn nul_is_rejected_at_every_position() {
    let sql = function("BEGIN RETURN a; END");
    for at in [0, sql.find("RETURN").expect("RETURN"), sql.len()] {
        let mut input = sql.clone();
        input.insert(at, '\0');
        assert!(pg_query::parse_plpgsql(&input).is_err());
        assert!(pg_parser::parse_plpgsql(&input).is_err());
        assert!(pg_parser::parse_plpgsql_json(&input).is_err());
    }
}

fn regression_parity(cases: &[(&str, bool)]) {
    let mut failures = Vec::new();
    for &(sql, accepted) in cases {
        assert_eq!(
            pg_query::parse_plpgsql(sql).is_ok(),
            accepted,
            "oracle fixture: {sql}"
        );
        if let Err(error) = exact_parity(sql) {
            failures.push(format!("{sql}\n{error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn regression_czm8wu_declaration_commas_fail_closed() {
    regression_parity(&[
        ("DO $$ DECLARE x int, y int; BEGIN END $$", false),
        ("DO $$ DECLARE x int,; BEGIN END $$", false),
        ("DO $$ DECLARE x ,; BEGIN END $$", false),
        (
            "CREATE FUNCTION f() RETURNS int AS $$ DECLARE x ,:=6; BEGIN END $$",
            false,
        ),
        ("DO $$ DECLARE x numeric(6,2); BEGIN END $$", true),
        ("DO $$ DECLARE x \"a,b\"; BEGIN END $$", true),
        (
            "DO $$ DECLARE c CURSOR (x numeric(6,2), y int) FOR SELECT x, y; BEGIN END $$",
            true,
        ),
        ("DO $$ DECLARE x int :=; BEGIN END $$", false),
        ("DO $$ DECLARE x int[1,2]; BEGIN END $$", false),
    ]);
}

#[test]
fn regression_r8smv4_repeated_exception_names() {
    regression_parity(&[
        ("DO $$ BEGIN NULL; EXCEPTION WHEN modifying_sql_data_not_permitted THEN NULL; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN prohibited_sql_statement_attempted THEN NULL; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN reading_sql_data_not_permitted THEN NULL; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN null_value_not_allowed THEN NULL; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN reading_sql_data_not_permitted OR division_by_zero OR modifying_sql_data_not_permitted OR prohibited_sql_statement_attempted THEN NULL; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN SQLSTATE '38004' THEN NULL; END $$;", true),
        ("DO $$ BEGIN RAISE reading_sql_data_not_permitted; END $$;", true),
        ("DO $$ BEGIN NULL; EXCEPTION WHEN unknown_condition THEN NULL; END $$;", false),
    ]);
}

#[test]
fn regression_o9pvlr_parameter_type_identifier_quoting() {
    regression_parity(&[
        ("CREATE FUNCTION f(a int$x$) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", true),
        ("CREATE FUNCTION f(a$x$) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", true),
        ("CREATE FUNCTION f(a s$x$.t$x$) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", true),
        ("CREATE FUNCTION f(a \"ab\"\"cd\", b \"Upper\", c \"雪\", d \"select\", e _t09, f varchar) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", true),
        ("CREATE FUNCTION f(a \"\") RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", false),
    ]);
}

#[test]
fn regression_lrhpny_sql_envelopes() {
    regression_parity(&[
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a; NOTIFY b);", true),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql SET role = x;", true),
        ("CREATE FUNCTION f(x int) RETURNS int LANGUAGE sql AS $$ SELECT x $$ RETURN x;", true),
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a; NOTIFY b); DO $$ BEGIN NULL; END $$;", true),
        ("CREATE OR REPLACE RULE r AS ON UPDATE TO s.t WHERE old.x > 0 DO ALSO (; SELECT 1; INSERT INTO t VALUES (1); UPDATE t SET x = 1; DELETE FROM t; NOTIFY a, 'semi;colon';);", true),
        ("CREATE RULE r AS ON DELETE TO t DO NOTHING;", true),
        ("CREATE RULE r AS ON SELECT TO t DO ();", true),
        ("CREATE RULE r AS ON INSERT TO t WHERE old.do = 1 DO NOTHING;", true),
        ("CREATE RULE r AS ON INSERT TO t DO (SELECT 1) ORDER BY 1;", true),
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a;);", true),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql SET role TO x;", true),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql SET time = x SET session FROM CURRENT;", true),
        ("CREATE FUNCTION f(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x; END $$ RETURN x + 1;", true),
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (NOTIFY a; SELECT 1 +);", false),
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (DO $$ BEGIN END $$);", false),
        ("CREATE RULE r AS ON NOTIFY TO t DO NOTHING;", false),
        ("CREATE RULE r AS ON INSERT TO t DO NOTHING garbage;", false),
        ("CREATE RULE r AS ON INSERT TO t WHERE * DO NOTHING;", false),
        ("CREATE RULE r AS ON INSERT TO t WHERE true AS alias DO NOTHING;", false),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql SET role =;", false),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql RETURN;", false),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql RETURN 1 +;", false),
        ("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql RETURN 1 LANGUAGE sql;", false),
        ("CREATE FUNCTION f() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$ RETURN *;", false),
    ]);
}

#[test]
fn regression_lrhpny_nested_semicolon_outside_rule() {
    regression_parity(&[
        ("CREATE FUNCTION f(a int;) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", false),
        ("CREATE FUNCTION f(a int DEFAULT 1;) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", false),
        ("CREATE FUNCTION f() RETURNS TABLE(a int;) LANGUAGE plpgsql AS $$ BEGIN RETURN; END $$;", false),
        ("CREATE FUNCTION f(a int;, b int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", false),
        ("CREATE FUNCTION f(a int /* c */ ;) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", false),
        ("CREATE FUNCTION f(a int;) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$;", false),
        ("CREATE PROCEDURE p(a int;) LANGUAGE plpgsql AS $$ BEGIN END $$;", false),
        ("CREATE FUNCTION f(a numeric(6;)) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", false),
        ("CREATE FUNCTION f() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$ RETURN (1;);", false),
        ("CREATE RULE r AS ON INSERT TO t WHERE (true;) DO NOTHING;", false),
        ("CREATE RULE r AS ON INSERT TO t DO INSTEAD (SELECT (1;));", false),
        ("SELECT (1;); DO $$ BEGIN END $$;", false),
        ("CREATE FUNCTION f(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;", true),
    ]);
}

#[test]
fn regression_phgksm_pinned_compiler_acceptance() {
    regression_parity(&[
        ("DO $$ DECLARE x int; BEGIN x :=; END $$", true),
        ("DO $$ DECLARE x int; BEGIN x = /* trailing comment */; END $$", true),
        ("DO $$ DECLARE x int(6; BEGIN END $$", true),
        ("DO $$ DECLARE x int(; BEGIN END $$", true),
        ("DO $$ DECLARE x int(6,; BEGIN END $$", true),
        ("DO $$ DECLARE x int( := 6; BEGIN END $$", true),
        ("DO $$ DECLARE x int[]; BEGIN x[1] :=; END $$", true),
        ("CREATE FUNCTION f(a int, a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$", true),
        ("CREATE FUNCTION f(a int, a text) RETURNS int LANGUAGE plpgsql AS $$ BEGIN a :=; RETURN a; END $$", true),
        ("CREATE FUNCTION f(a int, a int) RETURNS int LANGUAGE plpgsql AS $$ DECLARE x ALIAS FOR a; y ALIAS FOR $1; BEGIN x :=; y :=; RETURN a; END $$", true),
        ("DO $$ DECLARE x CONSTANT int := 1; BEGIN x :=; END $$", false),
        ("DO $$ DECLARE x int; BEGIN missing :=; END $$", false),
        ("DO $$ DECLARE x int; BEGIN x := 1 +; END $$", false),
        ("DO $$ DECLARE x int :=; BEGIN END $$", false),
        ("DO $$ DECLARE x int); BEGIN END $$", false),
        ("DO $$ DECLARE x int; x int; BEGIN END $$", false),
    ]);
}
