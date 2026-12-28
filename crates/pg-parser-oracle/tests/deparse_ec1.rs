//! Everydb cutover: identifier spelling, operator operands, and top-level writes.
use pg_parser::{protobuf as p, NodeEnum};
use pg_parser_oracle::{compare_deparse_trees, convert::from_oracle, diff_deparse};

fn native(sql: &str) -> p::ParseResult {
    from_oracle(
        &pg_query::parse(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .protobuf,
    )
}

#[test]
fn all_keyword_classes_match_reference_identifier_quoting() {
    use p::KeywordKind as K;
    let mut classes = [0; 4];
    let mut failures = Vec::new();
    assert_eq!(pg_parser::keywords::KEYWORDS.len(), 491);
    for keyword in pg_parser::keywords::KEYWORDS {
        let class = match keyword.kind {
            K::UnreservedKeyword => 0,
            K::ColNameKeyword => 1,
            K::TypeFuncNameKeyword => 2,
            K::ReservedKeyword => 3,
            _ => panic!("unexpected keyword class"),
        };
        classes[class] += 1;
        let name = keyword.name;
        let sql = format!("SELECT \"{name}\" FROM \"{name}\"");
        let oracle = pg_query::parse(&sql).expect("quoted keyword identifiers");
        let expected = pg_query::deparse(&oracle.protobuf).expect("reference identifier spelling");
        let identifier = if class == 0 {
            name.into()
        } else {
            format!("\"{name}\"")
        };
        assert_eq!(
            expected,
            format!("SELECT {identifier} FROM {identifier}"),
            "{name}"
        );
        let actual = pg_parser::deparse(&from_oracle(&oracle.protobuf)).expect("native spelling");
        if actual != expected {
            failures.push(format!(
                "{name} ({:?}): {actual} != {expected}",
                keyword.kind
            ));
        }
        diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert!(
        classes.iter().all(|count| *count > 0),
        "all four classes exercised"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn unreserved_function_names_do_not_turn_into_grouping_sets() {
    for name in ["cube", "rollup"] {
        let call = format!("\"{name}\"(a)");
        for template in [
            "SELECT a GROUP BY {}",
            "SELECT a GROUP BY {} + 1",
            "SELECT a GROUP BY {} IS NULL",
            "SELECT a GROUP BY {} COLLATE \"C\"",
            "SELECT a GROUP BY GROUPING SETS ({}, ROLLUP (a))",
            "SELECT a GROUP BY ROLLUP ({})",
        ] {
            let sql = template.replace("{}", &call);
            diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
        assert_eq!(
            native(&format!("SELECT {call}"))
                .deparse()
                .expect("ordinary function"),
            format!("SELECT {name}(a)")
        );
        assert_eq!(
            native(&format!("SELECT a GROUP BY {call}"))
                .deparse()
                .expect("grouping expression"),
            format!("SELECT a GROUP BY ({name}(a))")
        );
    }
    diff_deparse("SELECT a GROUP BY CUBE(a), ROLLUP(a), public.cube(a), public.rollup(a)")
        .expect("real grouping sets and qualified calls");
}

#[test]
fn unreserved_window_references_keep_their_grammar_context() {
    for name in ["rows", "range", "groups", "partition"] {
        for template in [
            "SELECT f() OVER (\"{}\")",
            "SELECT f() OVER (\"{}\" ORDER BY a)",
            "SELECT a = f() OVER (\"{}\")",
            "SELECT f() OVER w WINDOW w AS (\"{}\")",
            "SELECT f() OVER {}",
        ] {
            let sql = template.replace("{}", name);
            diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }
}

#[test]
fn everydb_policy_and_trigger_expressions_have_exact_reference_spelling() {
    let sql =
        "CREATE POLICY p ON docs FOR UPDATE USING (owner = 'keep') WITH CHECK (status <> 'locked')";
    let oracle = pg_query::parse(sql).expect("policy repro");
    let tree = from_oracle(&oracle.protobuf);
    let Some(NodeEnum::CreatePolicyStmt(policy)) =
        tree.stmts[0].stmt.as_ref().and_then(|n| n.node.as_ref())
    else {
        panic!("policy node");
    };
    let qual = policy
        .qual
        .as_ref()
        .expect("USING")
        .deparse()
        .expect("USING expression");
    let check = policy
        .with_check
        .as_ref()
        .expect("WITH CHECK")
        .deparse()
        .expect("check expression");
    assert_eq!(qual, "owner = 'keep'");
    assert_eq!(check, "status <> 'locked'");
    // Match the reference's surrounding DDL, including its explicit default role
    // and trailing space. Only the expression fragments come from our renderer.
    let rendered = format!(
        "CREATE POLICY p ON docs FOR UPDATE TO public USING ({qual}) WITH CHECK ({check}) "
    );
    assert_eq!(
        rendered,
        pg_query::deparse(&oracle.protobuf).expect("reference policy")
    );
    compare_deparse_trees(
        &pg_query::parse(&rendered)
            .expect("rendered policy")
            .protobuf,
        &oracle.protobuf,
    )
    .expect("same policy tree");

    let sql = "CREATE TRIGGER tr BEFORE INSERT OR UPDATE ON docs FOR EACH ROW WHEN (NEW.val > 0) EXECUTE FUNCTION f()";
    let oracle = pg_query::parse(sql).expect("trigger repro");
    let tree = from_oracle(&oracle.protobuf);
    let Some(NodeEnum::CreateTrigStmt(trigger)) =
        tree.stmts[0].stmt.as_ref().and_then(|n| n.node.as_ref())
    else {
        panic!("trigger node");
    };
    let when = trigger
        .when_clause
        .as_ref()
        .expect("WHEN")
        .deparse()
        .expect("WHEN expression");
    assert_eq!(when, "new.val > 0");
    let rendered = format!("CREATE TRIGGER tr BEFORE INSERT OR UPDATE ON docs FOR EACH ROW WHEN ({when}) EXECUTE FUNCTION f()");
    assert_eq!(
        rendered,
        pg_query::deparse(&oracle.protobuf).expect("reference trigger")
    );
    compare_deparse_trees(
        &pg_query::parse(&rendered)
            .expect("rendered trigger")
            .protobuf,
        &oracle.protobuf,
    )
    .expect("same trigger tree");
}

#[test]
fn safe_binary_operands_have_no_extra_parentheses() {
    for rhs in [
        "'keep'", "TRUE", "FALSE", "NULL", "0", "42", "1.5", "1e2", "B'101'", "X'ff'", "b",
        "new.val", "$1", "f()", "f(1)",
    ] {
        let sql = format!("SELECT a = {rhs}");
        // Keep the native renderer's existing uppercase Boolean/bit spelling.
        // Exact output proves grouping is absent; the oracle proves semantics.
        assert_eq!(native(&sql).deparse().expect("native atomic RHS"), sql);
        diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    for rhs in [
        "0",
        "1.5",
        "new.val",
        "$1",
        "f()",
        "sum(b) FILTER (WHERE c)",
        "sum(b) OVER ()",
    ] {
        for template in [
            "SELECT a - ({})",
            "SELECT (a @/ ({})) IS FALSE",
            "SELECT (a / ({}))::text",
        ] {
            let sql = template.replace("{}", rhs);
            diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }
}

#[test]
fn compound_and_signed_operands_keep_precedence_and_lexical_safety() {
    for rhs in [
        "-1",
        "-1.5",
        "-0.0",
        "-1e2",
        "-2147483648",
        "-b",
        "OPERATOR(-) b",
        "OPERATOR(*) b",
        "@ b",
        "b + c",
        "b - c",
        "b * c",
        "b / c",
        "b ^ c",
        "b AND c",
        "b OR c",
        "NOT b",
        "b IS NULL",
        "b IS TRUE",
        "b BETWEEN c AND d",
        "b IN (c,d)",
        "b COLLATE c",
        "b AT TIME ZONE c",
        "b = ANY(SELECT c)",
        "POSITION(b IN c)",
        "EXISTS(SELECT b)",
        "(SELECT b)",
    ] {
        for op in ["-", "/", "*", "^", "=", "@-", "@/"] {
            let sql = format!("SELECT a {op} ({rhs})");
            diff_deparse(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }
    for sql in [
        "SELECT a - (-1)",
        "SELECT a - -1",
        "SELECT a / (OPERATOR(*) b)",
        "SELECT a @- -1",
        "SELECT a @/ (OPERATOR(*) b)",
    ] {
        let rendered = native(sql).deparse().expect("signed or prefix RHS");
        assert!(
            !rendered.contains("--") && !rendered.contains("/*"),
            "{rendered}"
        );
        assert!(
            rendered.contains("("),
            "retain protective grouping: {rendered}"
        );
        diff_deparse(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert!(
        pg_query::parse("SELECT a / (*b)").is_err(),
        "bare prefix * is not PG17 syntax"
    );
}

const DML: &[&str] = &[
    "INSERT INTO t VALUES (1), (2) RETURNING *",
    "INSERT INTO t (a) SELECT b FROM src RETURNING a",
    "INSERT INTO t DEFAULT VALUES RETURNING *",
    "INSERT INTO t (a) OVERRIDING SYSTEM VALUE VALUES (1)",
    "INSERT INTO t (a) OVERRIDING USER VALUE SELECT b FROM src",
    "INSERT INTO t VALUES (1) ON CONFLICT DO NOTHING",
    "INSERT INTO t VALUES (1) ON CONFLICT (id) DO NOTHING RETURNING *",
    "INSERT INTO t VALUES (1) ON CONFLICT ON CONSTRAINT pk DO UPDATE SET a = excluded.a WHERE t.a <> excluded.a RETURNING t.*",
    "INSERT INTO t VALUES (1) ON CONFLICT (id) WHERE id > 0 DO UPDATE SET (a,b) = (SELECT x,y FROM src) WHERE t.a > 0",
    "WITH s AS (SELECT 1) INSERT INTO t SELECT * FROM s RETURNING *",
    "UPDATE t SET a = 1, b = DEFAULT RETURNING *",
    "UPDATE ONLY t AS d SET a[1] = 2, b.x = 3 FROM src AS s WHERE d.id = s.id RETURNING d.*",
    "UPDATE t SET (a,b) = (1,2), c = 3",
    "UPDATE t SET (a,b) = ROW(1,2), (c,d) = (SELECT x,y FROM src)",
    "UPDATE t SET a = 1 WHERE CURRENT OF c RETURNING a",
    "WITH s AS (SELECT 1 AS a) UPDATE t SET a = s.a FROM s RETURNING t.a",
    "DELETE FROM t RETURNING *",
    "DELETE FROM ONLY t AS d USING src AS s WHERE d.id = s.id RETURNING d.*",
    "DELETE FROM t WHERE CURRENT OF c RETURNING *",
    "WITH s AS (SELECT 1 AS a) DELETE FROM t USING s WHERE t.a = s.a RETURNING t.*",
    "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET a = s.a WHEN NOT MATCHED THEN INSERT (id,a) VALUES (s.id,s.a) RETURNING t.*",
    "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED AND s.a > 0 THEN DELETE WHEN MATCHED THEN DO NOTHING WHEN NOT MATCHED BY TARGET AND s.a > 0 THEN INSERT DEFAULT VALUES WHEN NOT MATCHED BY SOURCE THEN UPDATE SET a = 0 RETURNING merge_action()",
    "WITH s AS (SELECT 1 AS id) MERGE INTO t USING s ON t.id = s.id WHEN NOT MATCHED THEN INSERT (id) OVERRIDING SYSTEM VALUE VALUES (s.id)",
    "UPDATE lib.t SET x = (SELECT x FROM lib.u) FROM lib.v WHERE t.id = v.id RETURNING (SELECT x FROM lib.w)",
    "DELETE FROM lib.t USING lib.u WHERE t.id = u.id RETURNING (SELECT x FROM lib.v)",
    "INSERT INTO lib.t VALUES (1) ON CONFLICT (id) DO UPDATE SET x = (SELECT x FROM lib.u) WHERE EXISTS (SELECT 1 FROM lib.v)",
];

#[test]
fn top_level_dml_roundtrips_through_every_public_entry() {
    for &sql in DML {
        diff_deparse(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        let oracle = pg_query::parse(sql).expect("DML fixture");
        let tree = from_oracle(&oracle.protobuf);
        let node = tree.stmts[0].stmt.as_ref().expect("statement node");
        for rendered in [
            tree.deparse(),
            node.deparse(),
            node.node.as_ref().expect("node kind").deparse(),
            pg_parser::parse(sql).expect("native DML parse").deparse(),
        ] {
            let rendered = rendered.unwrap_or_else(|e| panic!("{sql}: {e}"));
            let reparsed =
                pg_query::parse(&rendered).unwrap_or_else(|e| panic!("{sql} -> {rendered}: {e}"));
            compare_deparse_trees(&reparsed.protobuf, &oracle.protobuf)
                .unwrap_or_else(|e| panic!("{sql} -> {rendered}: {e}"));
        }
    }
    diff_deparse(&DML.join("; ")).expect("mixed top-level writes separated correctly");
}

#[test]
fn dml_and_expression_deparse_on_a_256_kib_stack() {
    for shape in ["expr", "insert", "update", "delete", "merge", "cte"] {
        let out = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "stack_child", "--nocapture"])
            .env("PG_PARSER_EC1_STACK_SHAPE", shape)
            .output()
            .expect("one child process per shape");
        assert!(
            out.status.success(),
            "{shape}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn stack_child() {
    let Ok(shape) = std::env::var("PG_PARSER_EC1_STACK_SHAPE") else {
        return;
    };
    // Build and destroy the caller-owned trees on the main stack. Only rendering
    // runs on the small stack, so generated Clone/Drop cannot mask its behavior.
    for depth in [256, 1024, 1025] {
        let mut expr = native("SELECT a").stmts.remove(0).stmt.expect("seed");
        if shape == "cte" {
            let template =
                native("WITH w AS (DELETE FROM t RETURNING a) DELETE FROM t RETURNING a");
            for _ in 0..depth {
                let mut wrapper = template.stmts[0].stmt.clone().expect("CTE wrapper");
                let Some(NodeEnum::DeleteStmt(delete)) = wrapper.node.as_mut() else {
                    panic!("delete")
                };
                let cte = &mut delete.with_clause.as_mut().expect("WITH").ctes[0];
                let Some(NodeEnum::CommonTableExpr(cte)) = cte.node.as_mut() else {
                    panic!("CTE")
                };
                cte.ctequery = Some(expr);
                expr = wrapper;
            }
        } else {
            expr = Box::new(p::Node {
                node: Some(NodeEnum::ParamRef(p::ParamRef {
                    number: 1,
                    location: 0,
                })),
            });
            for _ in 0..depth {
                expr = Box::new(p::Node {
                    node: Some(NodeEnum::AExpr(Box::new(p::AExpr {
                        kind: p::AExprKind::AexprOp as i32,
                        name: vec![p::Node {
                            node: Some(NodeEnum::String(p::String { sval: "-".into() })),
                        }],
                        lexpr: Some(Box::new(p::Node {
                            node: Some(NodeEnum::ParamRef(p::ParamRef {
                                number: 1,
                                location: 0,
                            })),
                        })),
                        rexpr: Some(expr),
                        ..Default::default()
                    }))),
                });
            }
            if shape != "expr" {
                let sql = match shape.as_str() {
                    "insert" => "INSERT INTO t VALUES (1) RETURNING a",
                    "update" => "UPDATE t SET a = 1 RETURNING a",
                    "delete" => "DELETE FROM t RETURNING a",
                    "merge" => {
                        "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE RETURNING a"
                    }
                    _ => panic!("unknown shape"),
                };
                let mut wrapper = native(sql).stmts.remove(0).stmt.expect("DML wrapper");
                let targets = match wrapper.node.as_mut().expect("write node") {
                    NodeEnum::InsertStmt(s) => &mut s.returning_list,
                    NodeEnum::UpdateStmt(s) => &mut s.returning_list,
                    NodeEnum::DeleteStmt(s) => &mut s.returning_list,
                    NodeEnum::MergeStmt(s) => &mut s.returning_list,
                    _ => panic!("DML"),
                };
                let Some(NodeEnum::ResTarget(target)) = targets[0].node.as_mut() else {
                    panic!("target")
                };
                target.val = Some(expr);
                expr = wrapper;
            }
        }
        let tree = p::ParseResult {
            stmts: vec![p::RawStmt {
                stmt: Some(expr),
                ..Default::default()
            }],
            ..Default::default()
        };
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    let result = if shape == "expr" {
                        tree.stmts[0].stmt.as_ref().expect("expression").deparse()
                    } else {
                        tree.deparse()
                    };
                    if depth == 256 {
                        assert!(!result.expect("within limit").is_empty());
                    } else if depth > 1024 || shape != "expr" {
                        assert!(
                            matches!(
                                result,
                                Err(pg_parser::Error::RecursionLimit { limit: 1024, .. })
                            ),
                            "{shape} x {depth}: {result:?}"
                        );
                    } else {
                        assert!(!result.expect("inclusive limit").is_empty());
                    }
                })
                .expect("start 256 KiB thread")
                .join()
                .expect("small-stack deparse");
        });
    }
}
