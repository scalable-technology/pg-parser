//! Internal compiler datums must match the pinned PG17 oracle's namespace rules.

use serde_json::Value;

fn accepts(sql: &str) -> Value {
    let expected = pg_query::parse_plpgsql(sql)
        .unwrap_or_else(|error| panic!("oracle rejected {sql}: {error}"));
    let json = pg_parser::parse_plpgsql_json(sql)
        .unwrap_or_else(|error| panic!("pure parser rejected {sql}: {error}"));
    let actual: Value = serde_json::from_str(&json).expect("valid pure parser JSON");
    assert_eq!(actual, expected, "PL/pgSQL JSON differs for {sql}");
    let functions = pg_parser::parse_plpgsql(sql).expect("pure parser functions");
    let actual = Value::Array(
        functions
            .iter()
            .map(|function| serde_json::from_str(&function.to_json()).expect("valid function JSON"))
            .collect(),
    );
    assert_eq!(actual, expected, "PL/pgSQL function API differs for {sql}");
    expected
}

fn body(sql: &str) -> Value {
    accepts(&format!("DO $body${sql}$body$"))
}

fn rejects(sql: &str) {
    let sql = format!("DO $body${sql}$body$");
    assert!(
        matches!(
            pg_query::parse_plpgsql(&sql),
            Err(pg_query::Error::Parse(_))
        ),
        "oracle must reject {sql}",
    );
    assert!(
        matches!(
            pg_parser::parse_plpgsql_json(&sql),
            Err(pg_parser::Error::PlPgSql { .. })
        ),
        "pure JSON API must reject {sql}",
    );
    assert!(
        matches!(
            pg_parser::parse_plpgsql(&sql),
            Err(pg_parser::Error::PlPgSql { .. })
        ),
        "pure function API must reject {sql}",
    );
}

#[test]
fn simple_case_hidden_datum_can_share_a_user_variable_name() {
    let tree = accepts(
        r#"CREATE FUNCTION case_local_collision() RETURNS text LANGUAGE plpgsql AS $$
DECLARE "__Case__Variable_2__" text := 'user';
BEGIN
  CASE 1 WHEN 1 THEN RETURN "__Case__Variable_2__"; END CASE;
END $$"#,
    );
    let function = &tree[0]["PLpgSQL_function"];
    let datums = function["datums"].as_array().expect("function datums");
    assert_eq!(datums.len(), 3);
    assert_eq!(datums[1]["PLpgSQL_var"]["refname"], "__Case__Variable_2__");
    assert_eq!(datums[2]["PLpgSQL_var"]["refname"], "__Case__Variable_2__");
    let case = &function["action"]["PLpgSQL_stmt_block"]["body"][0]["PLpgSQL_stmt_case"];
    assert_eq!(case["t_varno"], 2);
    assert_eq!(
        case["case_when_list"][0]["PLpgSQL_case_when"]["expr"]["PLpgSQL_expr"]["query"],
        r#""__Case__Variable_2__" IN (1)"#,
    );
}

#[test]
fn simple_case_hidden_binding_shadows_the_user_name_after_end_case() {
    // The pinned PG17 make_case passes add2namespace=true. It binds the
    // compiler datum without the duplicate check used for DECLARE.
    let tree = body(
        r#"DECLARE "__Case__Variable_2__" text;
BEGIN
  "__Case__Variable_2__" := 'before';
  CASE 1 WHEN 1 THEN NULL; END CASE;
  "__Case__Variable_2__" := 'after';
END"#,
    );
    let statements = &tree[0]["PLpgSQL_function"]["action"]["PLpgSQL_stmt_block"]["body"];
    assert_eq!(statements[0]["PLpgSQL_stmt_assign"]["varno"], 1);
    assert_eq!(statements[1]["PLpgSQL_stmt_case"]["t_varno"], 2);
    assert_eq!(statements[2]["PLpgSQL_stmt_assign"]["varno"], 2);
}

#[test]
fn simple_case_hidden_names_follow_block_namespace_lifetime() {
    for sql in [
        r#"BEGIN CASE 1 WHEN 1 THEN NULL; END CASE; "__Case__Variable_1__" := 2; END"#,
        r#"BEGIN CASE 1 WHEN 1 THEN NULL; END CASE;
           DECLARE a ALIAS FOR "__Case__Variable_1__"; BEGIN a := 2; END; END"#,
        r#"BEGIN BEGIN CASE 1 WHEN 1 THEN NULL; END CASE;
           "__Case__Variable_1__" := 2; END; END"#,
    ] {
        body(sql);
    }
    for sql in [
        r#"BEGIN "__Case__Variable_1__" := 2; CASE 1 WHEN 1 THEN NULL; END CASE; END"#,
        r#"BEGIN BEGIN CASE 1 WHEN 1 THEN NULL; END CASE; END;
           "__Case__Variable_1__" := 2; END"#,
        r#"BEGIN CASE WHEN true THEN NULL; END CASE; "__Case__Variable_1__" := 2; END"#,
    ] {
        rejects(sql);
    }
}

#[test]
fn nested_and_sequential_cases_keep_datum_order_and_when_queries() {
    let tree = body(
        "BEGIN
           CASE 1 WHEN 1 THEN
             CASE 2 WHEN 2, 3 THEN NULL; END CASE;
           WHEN 4 THEN NULL; ELSE NULL; END CASE;
           CASE 5 WHEN 5, 6 THEN NULL; END CASE;
           CASE WHEN true THEN NULL; END CASE;
         END",
    );
    let function = &tree[0]["PLpgSQL_function"];
    let datums = function["datums"].as_array().expect("function datums");
    assert_eq!(datums.len(), 4);
    for (id, datum) in datums.iter().enumerate().skip(1) {
        assert_eq!(
            datum["PLpgSQL_var"]["refname"],
            format!("__Case__Variable_{id}__")
        );
    }
    let statements = &function["action"]["PLpgSQL_stmt_block"]["body"];
    let outer = &statements[0]["PLpgSQL_stmt_case"];
    let inner = &outer["case_when_list"][0]["PLpgSQL_case_when"]["stmts"][0]["PLpgSQL_stmt_case"];
    let sequential = &statements[1]["PLpgSQL_stmt_case"];
    for (case, id, operands) in [(inner, 1, "2, 3"), (outer, 2, "1"), (sequential, 3, "5, 6")] {
        assert_eq!(case["t_varno"], id);
        assert_eq!(
            case["case_when_list"][0]["PLpgSQL_case_when"]["expr"]["PLpgSQL_expr"]["query"],
            format!("\"__Case__Variable_{id}__\" IN ({operands})"),
        );
    }
    assert!(statements[2]["PLpgSQL_stmt_case"].get("t_varno").is_none());
}

#[test]
fn simple_case_collisions_in_nested_blocks_and_cases_match_the_oracle() {
    for sql in [
        r#"DECLARE "__Case__Variable_2__" text;
           BEGIN BEGIN CASE 1 WHEN 1 THEN NULL; END CASE;
           "__Case__Variable_2__" := 2; END; "__Case__Variable_2__" := 'outer'; END"#,
        r#"DECLARE "__Case__Variable_3__" text;
           BEGIN DECLARE "__Case__Variable_3__" text;
           BEGIN CASE 1 WHEN 1 THEN NULL; END CASE; "__Case__Variable_3__" := 2;
           END; "__Case__Variable_3__" := 'outer'; END"#,
        r#"DECLARE "__Case__Variable_2__" text;
           BEGIN CASE 1 WHEN 1 THEN CASE 2 WHEN 2 THEN NULL; END CASE; END CASE;
           CASE 3 WHEN 3 THEN NULL; END CASE; "__Case__Variable_2__" := 2; END"#,
    ] {
        body(sql);
    }
}

#[test]
fn private_for_variables_shadow_outer_names_only_inside_the_loop() {
    for sql in [
        "DECLARE i text; BEGIN FOR i IN 1..2 LOOP i := 3; END LOOP; i := 'outer'; END",
        "BEGIN FOR i IN 1..2 LOOP FOR i IN 1..2 LOOP i := 3; END LOOP; i := 4; END LOOP; END",
        "DECLARE r text; c CURSOR FOR SELECT 1 AS n;
         BEGIN FOR r IN c LOOP r.n := 2; END LOOP; r := 'outer'; END",
        r#"DECLARE "__Case__Variable_2__" text;
           BEGIN FOR "__Case__Variable_2__" IN 1..2 LOOP
           CASE 1 WHEN 1 THEN NULL; END CASE; END LOOP; END"#,
    ] {
        body(sql);
    }
    rejects("BEGIN FOR i IN 1..2 LOOP NULL; END LOOP; i := 3; END");
    rejects("DECLARE c CURSOR FOR SELECT 1; BEGIN FOR r IN c LOOP NULL; END LOOP; r.n := 2; END");
}

#[test]
fn cursor_arguments_and_internal_rows_keep_their_namespace_rules() {
    for sql in [
        "DECLARE n text; c CURSOR (n int) FOR SELECT n;
         BEGIN OPEN c(1); n := 'outer'; END",
        r#"DECLARE "(unnamed row)" int; x int; c CURSOR (n int) FOR SELECT n;
           BEGIN SELECT 1 INTO x; "(unnamed row)" := 2; END"#,
        "DECLARE x int; r record; BEGIN r.x := 1; x := 2; SELECT 3 INTO x; END",
    ] {
        body(sql);
    }
    rejects("DECLARE c CURSOR (n int) FOR SELECT n; BEGIN n := 2; END");
    rejects(r#"DECLARE x int; BEGIN SELECT 1 INTO x; "(unnamed row)" := 2; END"#);
    rejects("DECLARE r record; BEGIN r.x := 1; x := 2; END");
    rejects("DECLARE c CURSOR (n int, n int) FOR SELECT n; BEGIN END");
    rejects("DECLARE x int; x int; BEGIN END");
    rejects("DECLARE c CURSOR FOR SELECT 1; c CURSOR FOR SELECT 2; BEGIN END");
}

#[test]
fn found_and_trigger_records_allow_user_shadowing() {
    for sql in [
        "CREATE FUNCTION f(found int) RETURNS int LANGUAGE plpgsql AS $$
         DECLARE a ALIAS FOR found; b ALIAS FOR $1;
         BEGIN a := true; b := 1; RETURN b; END $$",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$
         DECLARE found text; new text; old text;
         BEGIN found := 'user'; new := 'new'; old := 'old'; RETURN new; END $$",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN new.n := 1; old.n := 2; found := true; RETURN new; END $$",
    ] {
        accepts(sql);
    }
    body("DECLARE found text; BEGIN found := 'user'; END");
}

#[test]
fn exception_magic_variables_shadow_user_names_without_duplicate_errors() {
    body(
        "DECLARE sqlstate text; sqlerrm text;
         BEGIN sqlstate := 'user'; sqlerrm := 'user';
         EXCEPTION WHEN OTHERS THEN
           DECLARE state ALIAS FOR sqlstate; message ALIAS FOR sqlerrm;
           BEGIN PERFORM state, message; END;
         END",
    );
    rejects("BEGIN NULL; EXCEPTION WHEN OTHERS THEN sqlstate := 'bad'; END");
    rejects("BEGIN NULL; EXCEPTION WHEN OTHERS THEN sqlerrm := 'bad'; END");
}
