//! Raw grammar slots must reject a node that belongs to another SQL context.
use pg_parser::{error::Error, protobuf as p, NodeEnum as N};
use pg_parser_oracle::{compare_deparse_trees, convert::from_oracle};

fn tree(sql: &str) -> p::ParseResult {
    from_oracle(&pg_query::parse(sql).expect("valid PG17 fixture").protobuf)
}
fn raw(sql: &str) -> p::Node {
    *tree(sql).stmts.remove(0).stmt.expect("statement")
}
fn select(tree: &mut p::ParseResult) -> &mut p::SelectStmt {
    let Some(N::SelectStmt(s)) = tree.stmts[0].stmt.as_mut().unwrap().node.as_mut() else {
        panic!("SELECT fixture")
    };
    s
}
fn expression(sql: &str, mutate: impl FnOnce(&mut N)) {
    let mut t = tree(sql);
    let s = select(&mut t);
    let Some(N::ResTarget(target)) = s.target_list[0].node.as_mut() else {
        panic!("target")
    };
    let expr = target.val.as_mut().unwrap();
    mutate(expr.node.as_mut().unwrap());
    assert!(
        matches!(expr.deparse(), Err(Error::Unsupported { .. })),
        "expression: {expr:?}"
    );
    assert!(
        matches!(pg_parser::deparse(&t), Err(Error::Unsupported { .. })),
        "SELECT: {t:?}"
    );
}
fn statement(sql: &str, mutate: impl FnOnce(&mut p::SelectStmt)) {
    let mut t = tree(sql);
    mutate(select(&mut t));
    assert!(
        matches!(pg_parser::deparse(&t), Err(Error::Unsupported { .. })),
        "{t:?}"
    );
}
fn constant() -> p::Node {
    p::Node {
        node: Some(N::AConst(p::AConst {
            val: Some(p::a_const::Val::Ival(p::Integer { ival: 1 })),
            ..Default::default()
        })),
    }
}

#[test]
fn in_list_rejects_raw_select() {
    expression("SELECT 1 IN (1)", |n| {
        let N::AExpr(n) = n else { panic!() };
        let Some(N::List(list)) = n.rexpr.as_mut().unwrap().node.as_mut() else {
            panic!()
        };
        list.items[0] = raw("SELECT 1");
    });
}
#[test]
fn indirection_rejects_raw_select() {
    expression("SELECT (a + b).x", |n| {
        let N::AIndirection(n) = n else { panic!() };
        n.arg = Some(Box::new(raw("SELECT 1")));
    });
}
#[test]
fn aggregate_order_requires_sortby() {
    expression("SELECT f(1 ORDER BY 2)", |n| {
        let N::FuncCall(n) = n else { panic!() };
        n.agg_order[0] = constant();
    });
}
#[test]
fn not_rejects_write_statement() {
    expression("SELECT NOT a", |n| {
        let N::BoolExpr(n) = n else { panic!() };
        n.args[0] = raw("DELETE FROM harmless");
    });
}
#[test]
fn join_requires_from_items() {
    statement("SELECT 1 FROM a CROSS JOIN b", |s| {
        let Some(N::JoinExpr(n)) = s.from_clause[0].node.as_mut() else {
            panic!()
        };
        n.larg = Some(Box::new(raw("DELETE FROM harmless")));
    });
}
#[test]
fn type_modifiers_require_expressions() {
    expression("SELECT a::numeric(4)", |n| {
        let N::TypeCast(n) = n else { panic!() };
        n.type_name.as_mut().unwrap().typmods[0] = raw("SELECT 1");
    });
}
#[test]
fn aggregate_filters_require_expressions() {
    for sql in [
        "SELECT sum(a) FILTER (WHERE b)",
        "SELECT JSON_ARRAYAGG(a) FILTER (WHERE b)",
    ] {
        expression(sql, |n| match n {
            N::FuncCall(n) => n.agg_filter = Some(Box::new(raw("DELETE FROM harmless"))),
            N::JsonArrayAgg(n) => {
                n.constructor.as_mut().unwrap().agg_filter = Some(Box::new(raw("SELECT 1")))
            }
            _ => panic!(),
        });
    }
}
#[test]
fn select_lists_require_their_grammar_kinds() {
    statement("SELECT 1 GROUP BY a", |s| {
        s.group_clause[0] = raw("SELECT 1")
    });
    statement("SELECT 1 ORDER BY a", |s| s.sort_clause[0] = constant());
    statement("VALUES (1)", |s| {
        let Some(N::List(row)) = s.values_lists[0].node.as_mut() else {
            panic!()
        };
        row.items[0] = raw("SELECT 1");
    });
    statement("SELECT 1", |s| s.target_list[0] = constant());
    statement("SELECT 1 GROUP BY GROUPING SETS ((a))", |s| {
        let Some(N::GroupingSet(g)) = s.group_clause[0].node.as_mut() else {
            panic!()
        };
        g.content[0] = raw("DELETE FROM harmless");
    });
}
#[test]
fn window_order_requires_sortby() {
    expression("SELECT sum(a) OVER (ORDER BY b)", |n| {
        let N::FuncCall(n) = n else { panic!() };
        n.over.as_mut().unwrap().order_clause[0] = constant();
    });
}
#[test]
fn dml_returning_and_merge_source_are_contextual() {
    for sql in [
        "WITH q AS (DELETE FROM harmless RETURNING a) SELECT 1",
        "WITH q AS (UPDATE harmless SET a = 1 RETURNING a) SELECT 1",
        "WITH q AS (INSERT INTO harmless VALUES (1) RETURNING a) SELECT 1",
        "WITH q AS (MERGE INTO harmless t USING source s ON true WHEN MATCHED THEN DO NOTHING RETURNING a) SELECT 1",
    ] {
        statement(sql, |s| {
            let Some(N::CommonTableExpr(cte)) = s.with_clause.as_mut().unwrap().ctes[0].node.as_mut() else { panic!() };
            match cte.ctequery.as_mut().unwrap().node.as_mut().unwrap() {
                N::DeleteStmt(n) => n.returning_list[0] = constant(),
                N::UpdateStmt(n) => n.returning_list[0] = constant(),
                N::InsertStmt(n) => n.returning_list[0] = constant(),
                N::MergeStmt(n) => n.source_relation = Some(Box::new(raw("DELETE FROM harmless"))),
                _ => panic!(),
            }
        });
    }
}
#[test]
fn cycle_marks_require_constants() {
    for default in [false, true] {
        statement("WITH RECURSIVE q(a) AS (SELECT 1) CYCLE a SET marked TO 1 DEFAULT 0 USING path SELECT 1", |s| {
            let Some(N::CommonTableExpr(cte)) = s.with_clause.as_mut().unwrap().ctes[0].node.as_mut() else { panic!() };
            let c = cte.cycle_clause.as_mut().unwrap();
            let wrong = raw("SELECT 1");
            if default { c.cycle_mark_default = Some(Box::new(wrong)); }
            else { c.cycle_mark_value = Some(Box::new(wrong)); }
        });
    }
}
#[test]
fn valid_contextual_variants_still_roundtrip() {
    for sql in [
        "SELECT f(x => a), XMLELEMENT(NAME x, XMLATTRIBUTES(a AS b)), JSON_ARRAYAGG(a ORDER BY b) FILTER (WHERE c)",
        "SELECT 1 GROUP BY ROLLUP(a, (b,c)), GROUPING SETS ((), CUBE(d))",
        "WITH q AS (UPDATE harmless SET (a,b) = (SELECT 1,2) WHERE CURRENT OF cur RETURNING a) SELECT * FROM q",
        "WITH RECURSIVE q(a) AS (SELECT 1) CYCLE a SET marked TO 1 DEFAULT 0 USING path SELECT * FROM q",
        "SELECT f(VARIADIC x => a), XMLFOREST(a AS b), JSON_OBJECTAGG(k VALUE v) FILTER (WHERE a)",
    ] {
        let before = pg_query::parse(sql).expect("valid PG17 fixture");
        let native = from_oracle(&before.protobuf);
        let rendered = pg_parser::deparse(&native).expect("supported fixture");
        let after = pg_query::parse(&rendered).expect("valid rendered SQL");
        compare_deparse_trees(&before.protobuf, &after.protobuf).expect("same raw tree");
    }
}

#[test]
fn raw_children_are_expressions_in_all_expression_families() {
    for sql in [
        "SELECT f(a)",
        "SELECT f(x => a)",
        "SELECT a + b",
        "SELECT a = ANY(b)",
        "SELECT NULLIF(a,b)",
        "SELECT a BETWEEN b AND c",
        "SELECT COALESCE(a)",
        "SELECT GREATEST(a)",
        "SELECT GROUPING(a)",
        "SELECT ROW(a)",
        "SELECT ARRAY[a]",
        "SELECT XMLCONCAT(a)",
        "SELECT XMLELEMENT(NAME x, XMLATTRIBUTES(a AS b))",
        "SELECT CASE a WHEN b THEN c ELSE d END",
        "SELECT JSON_SCALAR(a)",
        "SELECT JSON_VALUE(a, '$' DEFAULT b ON EMPTY)",
    ] {
        expression(sql, |n| {
            let wrong = || Some(Box::new(raw("SELECT 1")));
            match n {
                N::FuncCall(n) => {
                    if let Some(N::NamedArgExpr(arg)) = n.args[0].node.as_mut() {
                        arg.arg = wrong();
                    } else {
                        n.args[0] = raw("SELECT 1");
                    }
                }
                N::AExpr(n) => {
                    if n.kind == p::AExprKind::AexprBetween as i32 {
                        let Some(N::List(list)) = n.rexpr.as_mut().unwrap().node.as_mut() else {
                            panic!()
                        };
                        list.items[0] = raw("SELECT 1");
                    } else {
                        n.rexpr = wrong();
                    }
                }
                N::CoalesceExpr(n) => n.args[0] = raw("SELECT 1"),
                N::MinMaxExpr(n) => n.args[0] = raw("SELECT 1"),
                N::GroupingFunc(n) => n.args[0] = raw("SELECT 1"),
                N::RowExpr(n) => n.args[0] = raw("SELECT 1"),
                N::AArrayExpr(n) => n.elements[0] = raw("SELECT 1"),
                N::XmlExpr(n) => {
                    if !n.named_args.is_empty() {
                        let Some(N::ResTarget(t)) = n.named_args[0].node.as_mut() else {
                            panic!()
                        };
                        t.val = wrong();
                    } else {
                        n.args[0] = raw("SELECT 1");
                    }
                }
                N::CaseExpr(n) => n.arg = wrong(),
                N::JsonScalarExpr(n) => n.expr = wrong(),
                N::JsonFuncExpr(n) => n.on_empty.as_mut().unwrap().expr = wrong(),
                _ => panic!("fixture kind"),
            }
        });
    }
}

#[test]
fn cycle_marks_reject_nonconstant_expressions_and_invalid_constants() {
    for value in [
        raw("SELECT 1"),
        p::Node {
            node: Some(N::ParamRef(p::ParamRef {
                number: 1,
                location: 0,
            })),
        },
        p::Node {
            node: Some(N::AConst(p::AConst {
                isnull: true,
                val: Some(p::a_const::Val::Ival(p::Integer { ival: 1 })),
                ..Default::default()
            })),
        },
    ] {
        statement(
            "WITH RECURSIVE q(a) AS (SELECT 1) CYCLE a SET m USING p SELECT 1",
            |s| {
                let Some(N::CommonTableExpr(cte)) =
                    s.with_clause.as_mut().unwrap().ctes[0].node.as_mut()
                else {
                    panic!()
                };
                cte.cycle_clause.as_mut().unwrap().cycle_mark_value = Some(Box::new(value));
            },
        );
    }
}

#[test]
fn merge_returning_requires_targets() {
    statement("WITH q AS (MERGE INTO harmless t USING source s ON true WHEN MATCHED THEN DO NOTHING RETURNING a) SELECT 1", |s| {
        let Some(N::CommonTableExpr(cte)) = s.with_clause.as_mut().unwrap().ctes[0].node.as_mut() else { panic!() };
        let Some(N::MergeStmt(m)) = cte.ctequery.as_mut().unwrap().node.as_mut() else { panic!() };
        m.returning_list[0] = constant();
    });
}

#[test]
fn from_function_slots_reject_other_expression_grammars() {
    for sql in [
        "SELECT 1",
        "SELECT a AT LOCAL",
        "SELECT ts AT TIME ZONE 'UTC'",
        "SELECT a IS DOCUMENT",
        "SELECT sum(a) FILTER (WHERE b)",
        "SELECT JSON_ARRAYAGG(a) OVER ()",
    ] {
        let mut source = tree(sql);
        let Some(N::ResTarget(target)) = select(&mut source).target_list.remove(0).node else {
            panic!()
        };
        statement("SELECT 1 FROM f()", |s| {
            let Some(N::RangeFunction(f)) = s.from_clause[0].node.as_mut() else {
                panic!()
            };
            let Some(N::List(pair)) = f.functions[0].node.as_mut() else {
                panic!()
            };
            pair.items[0] = *target.val.unwrap();
        });
    }
}
