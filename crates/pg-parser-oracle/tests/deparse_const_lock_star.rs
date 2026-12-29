//! Three raw PG17 forms that once failed closed: AexprConst typed literals in
//! CYCLE marks, WITH TIES under outer SKIP LOCKED, and `.*` write targets.
//! pg_query::deparse itself is never the expected result: it renders CYCLE
//! casts and WITH TIES + SKIP LOCKED as SQL that PG17 rejects.
use pg_parser::protobuf::{self as p, node::Node as N};
use pg_parser_oracle::{convert::from_oracle, diff_deparse};

fn roundtrip(sql: &str) {
    diff_deparse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
}

fn rendered(sql: &str) -> String {
    let tree: p::ParseResult = from_oracle(&pg_query::parse(sql).expect("fixture").protobuf);
    pg_parser::deparse(&tree).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn tree(sql: &str) -> p::ParseResult {
    from_oracle(&pg_query::parse(sql).expect("fixture").protobuf)
}

fn stmt(tree: &mut p::ParseResult) -> &mut N {
    tree.stmts[0]
        .stmt
        .as_deref_mut()
        .and_then(|n| n.node.as_mut())
        .expect("statement")
}

fn node(n: N) -> p::Node {
    p::Node { node: Some(n) }
}

#[test]
fn cycle_typed_literals_roundtrip() {
    for sql in [
        // PG17.4 regress with.sql: the last SELECT/DML deparse gap.
        "WITH RECURSIVE r(f, t) AS (SELECT 1, 2) CYCLE f, t SET is_cycle TO point '(1,1)' DEFAULT point '(0,0)' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO date '2026-01-01' DEFAULT date '2025-01-01' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO int '1' DEFAULT numeric(10,2) '1.5' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO smallint '1' DEFAULT bigint '2' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO bool 't' DEFAULT dec '1' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO float(10) '1' DEFAULT double precision '2' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO decimal(5) '1' DEFAULT float '2' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO json 'x' DEFAULT boolean 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO bit '1' DEFAULT bit(3) '101' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO bit varying(3) '101' DEFAULT character varying(3) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO character 'x' DEFAULT nchar varying 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO \"char\" 'x' DEFAULT char(1) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO national character varying(3) 'x' DEFAULT 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO time(2) 'x' DEFAULT timestamp without time zone 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO timestamp(3) with time zone 'x' DEFAULT time with time zone 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO interval '1 day' DEFAULT interval '2' day USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO interval(2) '1' DEFAULT interval '1' year to month USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO interval '1' second(2) DEFAULT interval '1' minute USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO interval '1' day to second(3) DEFAULT interval(0) 'y' USING path SELECT * FROM r",
        // func_name modifiers no INTERVAL spelling produces.
        "WITH r AS (SELECT 1) CYCLE a SET mark TO pg_catalog.interval(999) 'x' DEFAULT pg_catalog.interval(32767) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO pg_catalog.interval(8, -1) 'x' DEFAULT pg_catalog.interval(8, 2) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO public.foo 'x' DEFAULT foo(1) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO public.foo(1, 'a') 'x' DEFAULT a.b.c 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO foo(1+2, 'a' || 'b') 'x' DEFAULT foo($1 - 1) 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO foo(1+2, (SELECT 1)) 'x' DEFAULT \"a b\".c 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO \"select\" 'x' DEFAULT double 'y' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO varying 'x' DEFAULT date E'a\\\\b' USING path SELECT * FROM r",
        // Untyped AexprConst forms still render as before.
        "WITH r AS (SELECT 1) CYCLE a SET mark TO B'101' DEFAULT X'1F' USING path SELECT * FROM r",
        "WITH r AS (SELECT 1) CYCLE a SET mark TO NULL DEFAULT 99999999999999999999 USING path SELECT * FROM r",
    ] {
        roundtrip(sql);
    }
}

#[test]
fn cycle_typed_literals_use_the_prefix_spelling() {
    for (sql, expected) in [
        (
            "WITH r AS (SELECT 1) CYCLE a SET m TO date 'x' DEFAULT int '1' USING p SELECT 1",
            "WITH r AS (SELECT 1) CYCLE a SET m TO date 'x' DEFAULT INT '1' USING p SELECT 1",
        ),
        (
            "WITH r AS (SELECT 1) CYCLE a SET m TO interval '1' day to second(3) DEFAULT interval(2) '1' USING p SELECT 1",
            "WITH r AS (SELECT 1) CYCLE a SET m TO INTERVAL '1' DAY TO SECOND(3) DEFAULT INTERVAL(2) '1' USING p SELECT 1",
        ),
    ] {
        assert_eq!(rendered(sql), expected);
    }
}

fn cycle_fixture() -> p::ParseResult {
    tree("WITH r AS (SELECT 1) CYCLE a SET mark TO date 'x' DEFAULT 'y' USING path SELECT * FROM r")
}

fn cycle_value(tree: &mut p::ParseResult) -> &mut p::Node {
    let N::SelectStmt(select) = stmt(tree) else {
        panic!("select fixture");
    };
    let with = select.with_clause.as_mut().expect("WITH");
    let Some(N::CommonTableExpr(cte)) = with.ctes[0].node.as_mut() else {
        panic!("CTE fixture");
    };
    let cycle = cte.cycle_clause.as_mut().expect("CYCLE");
    cycle.cycle_mark_value.as_deref_mut().expect("mark")
}

#[test]
fn invalid_cycle_typed_literals_fail_closed() {
    let column = node(N::ColumnRef(p::ColumnRef {
        fields: vec![node(N::String(p::String { sval: "c".into() }))],
        ..Default::default()
    }));
    for mutation in 0..13 {
        let mut tree = cycle_fixture();
        let value = cycle_value(&mut tree);
        let Some(N::TypeCast(cast)) = value.node.as_mut() else {
            panic!("typed literal fixture");
        };
        let ty = cast.type_name.as_mut().expect("type");
        match mutation {
            0 => cast.arg = None,
            1 => cast.type_name = None,
            2 => {
                cast.arg = Some(Box::new(node(N::AConst(p::AConst {
                    val: Some(p::a_const::Val::Ival(p::Integer { ival: 1 })),
                    ..Default::default()
                }))))
            }
            3 => {
                cast.arg = Some(Box::new(node(N::AConst(p::AConst {
                    isnull: true,
                    ..Default::default()
                }))))
            }
            4 => cast.arg = Some(Box::new(column.clone())),
            5 => ty.setof = true,
            6 => ty.pct_type = true,
            7 => ty.array_bounds = vec![node(N::Integer(p::Integer { ival: -1 }))],
            8 => ty.typemod = 4,
            9 => ty.type_oid = 1082,
            10 => {
                ty.typmods = vec![node(N::NamedArgExpr(Box::new(p::NamedArgExpr {
                    arg: Some(Box::new(column.clone())),
                    name: "n".into(),
                    argnumber: -1,
                    ..Default::default()
                })))]
            }
            11 => {
                // Bare `*` is invalid in opt_type_modifiers (PG17 rejects `foo(*) 'x'`).
                ty.typmods = vec![node(N::ColumnRef(p::ColumnRef {
                    fields: vec![node(N::AStar(p::AStar {}))],
                    location: 0,
                }))]
            }
            _ => {
                // A cast of a cast is no AexprConst.
                let inner = value.clone();
                *value = node(N::TypeCast(Box::new(p::TypeCast {
                    arg: Some(Box::new(inner)),
                    type_name: Some(p::TypeName {
                        names: vec![node(N::String(p::String {
                            sval: "date".into(),
                        }))],
                        typemod: -1,
                        ..Default::default()
                    }),
                    location: 0,
                })));
            }
        }
        assert!(
            pg_parser::deparse(&tree).is_err(),
            "invalid CYCLE mutation {mutation} accepted"
        );
    }
    // Analyzed INTERVAL typmods must not reach the INTERVAL spelling either.
    let mut tree = tree(
        "WITH r AS (SELECT 1) CYCLE a SET mark TO interval '1' day DEFAULT 'y' USING path SELECT * FROM r",
    );
    let Some(N::TypeCast(cast)) = cycle_value(&mut tree).node.as_mut() else {
        panic!("interval fixture");
    };
    cast.type_name.as_mut().expect("type").typemod = 0;
    assert!(
        pg_parser::deparse(&tree).is_err(),
        "analyzed INTERVAL accepted"
    );
    // An expression is no CYCLE constant.
    let mut tree = cycle_fixture();
    *cycle_value(&mut tree) = column;
    assert!(
        pg_parser::deparse(&tree).is_err(),
        "CYCLE expression accepted"
    );
}

#[test]
fn with_ties_under_outer_skip_locked_roundtrips() {
    for sql in [
        "(SELECT 1 ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED",
        "(SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES FOR SHARE) FOR UPDATE SKIP LOCKED",
        "((SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR SHARE NOWAIT) FOR UPDATE SKIP LOCKED",
        "(SELECT 1 FROM t ORDER BY 1 OFFSET 2 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED FOR SHARE NOWAIT",
        "(SELECT 1 FROM t, u ORDER BY 1 FETCH FIRST 2 ROWS WITH TIES) FOR NO KEY UPDATE OF t SKIP LOCKED FOR KEY SHARE OF u",
        "(WITH c AS (SELECT 1) SELECT * FROM c ORDER BY 1 FETCH FIRST 2 ROWS WITH TIES) FOR UPDATE OF c SKIP LOCKED",
        "WITH c AS (SELECT 1) (SELECT * FROM c ORDER BY 1 FETCH FIRST 2 ROWS WITH TIES) FOR UPDATE SKIP LOCKED",
        "(SELECT 1 UNION SELECT 2 ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR KEY SHARE SKIP LOCKED",
        "(VALUES (1) ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED",
        "(SELECT 1 INTO x FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED",
        "SELECT * FROM t WHERE a IN ((SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED)",
        "WITH c AS ((SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED) SELECT * FROM c",
        "((SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED) UNION SELECT 2",
        "INSERT INTO x (SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED",
        "SELECT * FROM (SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) s FOR UPDATE SKIP LOCKED",
        "(SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE NOWAIT",
        "(SELECT 1 FROM t FOR UPDATE SKIP LOCKED) FOR SHARE",
    ] {
        roundtrip(sql);
    }
    // These stay rejected by PG17, so no tree for them exists.
    for sql in [
        "SELECT 1 ORDER BY 1 FETCH FIRST ROW WITH TIES FOR UPDATE SKIP LOCKED",
        "(SELECT 1 FROM t FOR UPDATE SKIP LOCKED) ORDER BY 1 FETCH FIRST ROW WITH TIES",
        "(SELECT 1 FROM t ORDER BY 1 FOR UPDATE SKIP LOCKED) FETCH FIRST ROW WITH TIES",
    ] {
        assert!(pg_query::parse(sql).is_err(), "{sql}");
    }
}

#[test]
fn with_ties_parenthesizes_only_for_skip_locked() {
    assert_eq!(
        rendered("(SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES FOR SHARE) FOR UPDATE SKIP LOCKED"),
        "(SELECT 1 FROM t ORDER BY 1 FETCH FIRST (1) ROWS WITH TIES) FOR SHARE FOR UPDATE SKIP LOCKED"
    );
    assert_eq!(
        rendered("SELECT 1 FROM t ORDER BY 1 FETCH FIRST ROW WITH TIES FOR UPDATE NOWAIT"),
        "SELECT 1 FROM t ORDER BY 1 FETCH FIRST (1) ROWS WITH TIES FOR UPDATE NOWAIT"
    );
    assert_eq!(
        rendered("SELECT 1 FROM t ORDER BY 1 LIMIT 1 FOR UPDATE SKIP LOCKED"),
        "SELECT 1 FROM t ORDER BY 1 LIMIT (1) FOR UPDATE SKIP LOCKED"
    );
}

#[test]
fn with_ties_locking_still_checks_its_children() {
    let original = tree("(SELECT 1 ORDER BY 1 FETCH FIRST ROW WITH TIES) FOR UPDATE SKIP LOCKED");
    for mutation in 0..3 {
        let mut tree = original.clone();
        let N::SelectStmt(select) = stmt(&mut tree) else {
            panic!("select fixture");
        };
        match mutation {
            0 => select.sort_clause.clear(),
            1 => select.limit_count = None,
            _ => {
                let wrong = select.target_list[0].clone();
                select.locking_clause.push(wrong);
            }
        }
        assert!(
            pg_parser::deparse(&tree).is_err(),
            "invalid WITH TIES mutation {mutation} accepted"
        );
    }
}

#[test]
fn star_write_targets_roundtrip() {
    for sql in [
        "UPDATE t SET b.* = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET b.* = 1",
        "UPDATE t SET b[1].* = 1",
        "UPDATE t SET b[1:2].c.* = 1",
        "UPDATE t SET b.c.* = 1",
        "UPDATE t SET (b.*, c) = (1, 2)",
        "UPDATE t SET (b.*, c.*) = ROW(1, 2)",
        "UPDATE t SET (b.*, c) = (SELECT 1, 2)",
        "INSERT INTO t (b.*) VALUES (1)",
        "INSERT INTO t (b[1].*, c) VALUES (1, 2)",
        "MERGE INTO t USING u ON true WHEN MATCHED THEN UPDATE SET b.* = 1",
        "MERGE INTO t USING u ON true WHEN NOT MATCHED THEN INSERT (b.*) VALUES (1)",
        "WITH w AS (UPDATE t SET b.* = 1 RETURNING *) SELECT * FROM w",
        "UPDATE t SET b.\"*\" = 1",
    ] {
        roundtrip(sql);
    }
    assert_eq!(
        rendered("UPDATE t SET b[1].* = 1"),
        "UPDATE t SET b[1].* = 1"
    );
    // check_indirection rejects `.*` anywhere but last.
    for sql in [
        "UPDATE t SET b.*.c = 1",
        "UPDATE t SET b.*[1] = 1",
        "UPDATE t SET b.*.* = 1",
        "UPDATE t SET * = 1",
    ] {
        assert!(pg_query::parse(sql).is_err(), "{sql}");
    }
}

#[test]
fn misplaced_star_write_targets_fail_closed() {
    let star = || node(N::AStar(p::AStar {}));
    let field = || node(N::String(p::String { sval: "c".into() }));
    let index = || {
        node(N::AIndices(Box::new(p::AIndices {
            uidx: Some(Box::new(node(N::AConst(p::AConst {
                val: Some(p::a_const::Val::Ival(p::Integer { ival: 1 })),
                ..Default::default()
            })))),
            ..Default::default()
        })))
    };
    let bad = [
        vec![star(), field()],
        vec![star(), index()],
        vec![star(), star()],
        vec![field(), star(), field()],
    ];
    for sql in [
        "UPDATE t SET b = 1",
        "INSERT INTO t (b) VALUES (1)",
        "INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET b = 1",
    ] {
        for (case, indirection) in bad.iter().enumerate() {
            let mut tree = tree(sql);
            let target = match stmt(&mut tree) {
                N::UpdateStmt(update) => &mut update.target_list[0],
                N::InsertStmt(insert) => match insert.on_conflict_clause.as_mut() {
                    Some(conflict) => &mut conflict.target_list[0],
                    None => &mut insert.cols[0],
                },
                _ => panic!("DML fixture"),
            };
            let Some(N::ResTarget(target)) = target.node.as_mut() else {
                panic!("target fixture");
            };
            target.indirection = indirection.clone();
            assert!(
                pg_parser::deparse(&tree).is_err(),
                "{sql}: misplaced star case {case} accepted"
            );
        }
    }
    // A star with no column name is no write target.
    let mut tree = tree("UPDATE t SET b.* = 1");
    let N::UpdateStmt(update) = stmt(&mut tree) else {
        panic!("update fixture");
    };
    let Some(N::ResTarget(target)) = update.target_list[0].node.as_mut() else {
        panic!("target fixture");
    };
    target.name.clear();
    assert!(
        pg_parser::deparse(&tree).is_err(),
        "nameless star target accepted"
    );
}
