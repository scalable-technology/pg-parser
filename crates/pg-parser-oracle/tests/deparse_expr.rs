//! Expression round trips compare PG17 raw trees, excluding source positions only.
use pg_parser::{error::Error, protobuf as p};
use pg_parser_oracle::{compare_deparse_trees, convert::from_oracle};

fn deparse_roundtrip(sql: &str) {
    let before = pg_query::parse(sql).unwrap_or_else(|e| panic!("fixture {sql}: {e}"));
    let native: p::ParseResult = from_oracle(&before.protobuf);
    let rendered = pg_parser::deparse(&native).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let after =
        pg_query::parse(&rendered).unwrap_or_else(|e| panic!("{sql} rendered as {rendered}: {e}"));
    compare_deparse_trees(&after.protobuf, &before.protobuf)
        .unwrap_or_else(|error| panic!("{sql} rendered as {rendered}: {error}"));
}

#[test]
fn operators_casts_and_predicates() {
    for sql in [
        "SELECT (a AT TIME ZONE b) * c, a * (b AT TIME ZONE c), (a AT LOCAL) + b",
        "SELECT (a IS DOCUMENT) = b, (a = ANY(SELECT b)) = c, a * (b = ALL(SELECT c))",
        "SELECT (a,b) OVERLAPS (c,d), ((a,b) OVERLAPS (c,d)) = e",
        "SELECT a * (b + c), a - (b - c), (a ^ b) ^ c, a ^ (b ^ c)",
        "SELECT -1, -1.5, -(a + b), -(-a), +a, a + -2, a / (b * c)",
        "SELECT OPERATOR(-) 1, OPERATOR(=) a, OPERATOR(*) a, a OPERATOR(a.b.c.d.+) b",
        "SELECT a OPERATOR(s.===) b, OPERATOR(s.!!) a, a != b, a @> b, a || b",
        "SELECT a::int4, (a + b)::numeric(10,2), CAST(a AS text), a COLLATE \"C\"",
        "SELECT a[1], a[:2], a[2:], a[:], a[1][2], (a + b)[1], (f()).x, $1[2].x",
        "SELECT a AND (b OR c), NOT (a AND b), (a OR b) AND c",
        "SELECT a IS NORMALIZED, a IS NFC NORMALIZED, a IS NOT NFKD NORMALIZED, DEFAULT",
        "SELECT a IS NULL, a IS NOT NULL, a IS TRUE, a IS NOT FALSE, a IS UNKNOWN, a IS NOT TRUE, a IS FALSE, a IS NOT UNKNOWN",
        "SELECT a IS DISTINCT FROM b, a IS NOT DISTINCT FROM b, NULLIF(a,b)",
        "SELECT a BETWEEN b AND c, a NOT BETWEEN SYMMETRIC b AND c, a BETWEEN SYMMETRIC b AND c, a NOT BETWEEN b AND c",
        "SELECT a IN (b,c), a NOT IN (b,c), a = ANY(b), a <> ALL(b)",
        "SELECT a #>> b, a @? b, a @@ b, a LIKE ANY(b), a ILIKE ALL(SELECT b), a NOT ILIKE b, a SIMILAR TO b, a NOT SIMILAR TO b",
        "SELECT a LIKE b, a NOT LIKE b ESCAPE c, a ILIKE b ESCAPE c, a SIMILAR TO b ESCAPE c",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn functions_rows_arrays_and_sublinks() {
    for sql in [
        r#"SELECT TREAT(a AS int), "odd schema"."odd function"(a), f(a := b), a."odd column", a.*"#,
        "SELECT MERGE_ACTION(), SUBSTRING(a FOR b), TRIM(a,b,c), TRIM(TRAILING a FROM b,c), EXTRACT('odd field' FROM a)",
        "SELECT f(), f(a,b), f(x => a), f(VARIADIC a), count(*), sum(DISTINCT a)",
        "SELECT sum(a ORDER BY b DESC) FILTER (WHERE c), percentile_cont(a) WITHIN GROUP (ORDER BY b)",
        "SELECT sum(a) OVER (), sum(a) OVER w",
        "SELECT CASE a WHEN b THEN c ELSE d END, CASE WHEN a THEN b END",
        "SELECT COALESCE(a,b), GREATEST(a,b), LEAST(a,b), GROUPING(a,b)",
        "SELECT ROW(), ROW(a), ROW(a,b), (a,b), ARRAY[], ARRAY[a,b], ARRAY[[a,b],[c,d]]",
        "SELECT CURRENT_DATE, CURRENT_TIME(2), CURRENT_TIMESTAMP, LOCALTIME, LOCALTIMESTAMP(3), CURRENT_ROLE, CURRENT_USER, USER, SESSION_USER, CURRENT_CATALOG, CURRENT_SCHEMA, SYSTEM_USER",
        "SELECT EXTRACT(year FROM a), NORMALIZE(a), NORMALIZE(a,NFD), OVERLAY(a PLACING b FROM c FOR d)",
        "SELECT POSITION(a IN b), SUBSTRING(a FROM b FOR c), TRIM(LEADING b FROM a), COLLATION FOR(a), XMLEXISTS(a PASSING b)",
        "SELECT (SELECT a), EXISTS(SELECT b), ARRAY(SELECT c), a IN (SELECT b), a NOT IN (SELECT b), a >= ALL(SELECT b), (a,b) = (SELECT c,d)",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn xml_and_json() {
    for sql in [
        "SELECT XMLCONCAT(a,b), XMLELEMENT(NAME foo), XMLELEMENT(NAME foo, XMLATTRIBUTES(a AS bar), b), XMLFOREST(a AS x,b)",
        "SELECT XMLPARSE(DOCUMENT a PRESERVE WHITESPACE), XMLPARSE(CONTENT a STRIP WHITESPACE), XMLPI(NAME foo,a)",
        "SELECT XMLROOT(a, VERSION '1.0', STANDALONE YES), XMLROOT(a, VERSION NO VALUE, STANDALONE NO VALUE), XMLROOT(a, VERSION NO VALUE), XMLSERIALIZE(CONTENT a AS text INDENT), a IS DOCUMENT",
        "SELECT JSON_OBJECT('a': a NULL ON NULL WITH UNIQUE KEYS RETURNING jsonb), JSON_OBJECT()",
        "SELECT JSON_ARRAY(a,b NULL ON NULL RETURNING json), JSON_ARRAY(), JSON_ARRAY(SELECT a)",
        "SELECT JSON(a WITH UNIQUE KEYS), JSON_SCALAR(a), JSON_SERIALIZE(a RETURNING text)",
        "SELECT a IS JSON, a IS JSON OBJECT WITH UNIQUE KEYS, a IS NOT JSON ARRAY",
        "SELECT JSON_OBJECTAGG(k VALUE v ABSENT ON NULL WITH UNIQUE KEYS RETURNING jsonb) FILTER (WHERE a)",
        "SELECT JSON_ARRAYAGG(a ORDER BY b NULL ON NULL RETURNING json) OVER ()",
        "SELECT JSON_EXISTS(a, '$.x' PASSING b AS v FALSE ON ERROR)",
        "SELECT JSON_VALUE(a, '$.x' RETURNING int DEFAULT 2 ON EMPTY ERROR ON ERROR)",
        "SELECT JSON_QUERY(a, '$.x' WITH CONDITIONAL WRAPPER OMIT QUOTES EMPTY ARRAY ON EMPTY NULL ON ERROR)",
        "SELECT JSON_ARRAY(a FORMAT JSON ENCODING UTF8 RETURNING bytea FORMAT JSON ENCODING UTF8)",
        "SELECT JSON_ARRAY(SELECT a FORMAT JSON RETURNING json)",
        "SELECT JSON_QUERY(a FORMAT JSON, b PASSING c FORMAT JSON AS d RETURNING json FORMAT JSON WITHOUT WRAPPER KEEP QUOTES UNKNOWN ON EMPTY EMPTY OBJECT ON ERROR)",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn malformed_and_analyzed_forms_are_unsupported() {
    use p::node::Node;
    for node in [
        Node::AExpr(Box::new(p::AExpr {
            kind: i32::MAX,
            ..Default::default()
        })),
        Node::AExpr(Box::new(p::AExpr {
            kind: p::AExprKind::AexprOp as i32,
            ..Default::default()
        })),
        Node::BoolExpr(Box::new(p::BoolExpr {
            boolop: i32::MAX,
            ..Default::default()
        })),
        Node::AIndices(Box::default()),
        Node::SubLink(Box::new(p::SubLink {
            sub_link_type: p::SubLinkType::CteSublink as i32,
            ..Default::default()
        })),
        Node::FuncCall(Box::new(p::FuncCall {
            funcname: vec![p::Node {
                node: Some(Node::String(p::String { sval: "f".into() })),
            }],
            funcformat: p::CoercionForm::CoerceExplicitCall as i32,
            agg_distinct: true,
            ..Default::default()
        })),
        Node::JsonValueExpr(Box::new(p::JsonValueExpr {
            raw_expr: Some(Box::new(p::Node {
                node: Some(Node::ParamRef(p::ParamRef {
                    number: 1,
                    location: 0,
                })),
            })),
            format: None,
            ..Default::default()
        })),
        Node::JsonIsPredicate(Box::new(p::JsonIsPredicate {
            expr: Some(Box::new(p::Node {
                node: Some(Node::ParamRef(p::ParamRef {
                    number: 1,
                    location: 0,
                })),
            })),
            format: Some(p::JsonFormat {
                format_type: p::JsonFormatType::JsFormatJson as i32,
                encoding: p::JsonEncoding::JsEncDefault as i32,
                location: 0,
            }),
            item_type: p::JsonValueType::JsTypeAny as i32,
            ..Default::default()
        })),
        Node::FuncExpr(Box::default()),
        Node::JsonExpr(Box::default()),
        Node::JsonReturning(p::JsonReturning::default()),
        Node::JsonAggConstructor(Box::default()),
    ] {
        assert!(matches!(
            p::Node { node: Some(node) }.deparse(),
            Err(Error::Unsupported { .. })
        ));
    }
}

#[test]
fn expression_precedence_in_surrounding_syntax() {
    for expr in [
        "a + b",
        "a - b",
        "-a",
        "OPERATOR(-) 1",
        "a OPERATOR(s.+) b",
        "a AND b",
        "a OR b",
        "NOT a",
        "a IS NULL",
        "a IS FALSE",
        "a::int",
        "a COLLATE c",
        "a AT TIME ZONE b",
        "a AT LOCAL",
        "a IS DOCUMENT",
        "a IS NORMALIZED",
        "DEFAULT",
        "a IS JSON OBJECT",
        "a IN (SELECT b)",
        "a = ANY(SELECT b)",
        "EXISTS(SELECT a)",
        "(SELECT a)",
        "ARRAY(SELECT a)",
        "(a,b) OVERLAPS (c,d)",
        "ARRAY[a,b]",
        "CASE WHEN a THEN b ELSE c END",
        "COALESCE(a,b)",
        "JSON_VALUE(a, '$.x')",
        "a BETWEEN b AND c",
        "a LIKE b ESCAPE c",
    ] {
        for template in [
            "SELECT ({}) + z",
            "SELECT z * ({})",
            "SELECT NOT ({})",
            "SELECT ({}) IS NULL",
            "SELECT ({})::text",
            "SELECT ({})[1]",
        ] {
            deparse_roundtrip(&template.replace("{}", expr));
        }
    }
}

#[test]
fn unsafe_operator_names_fail_closed() {
    use p::node::Node;
    for op in [
        "",
        "--",
        "/*",
        "a",
        "=>",
        "!=",
        "::",
        ";SELECT 1",
        "+-",
        "\0",
        "é",
    ] {
        let expr = p::Node {
            node: Some(Node::AExpr(Box::new(p::AExpr {
                kind: p::AExprKind::AexprOp as i32,
                name: vec![p::Node {
                    node: Some(Node::String(p::String { sval: op.into() })),
                }],
                rexpr: Some(Box::new(p::Node {
                    node: Some(Node::ParamRef(p::ParamRef {
                        number: 1,
                        location: 0,
                    })),
                })),
                ..Default::default()
            }))),
        };
        assert!(
            matches!(expr.deparse(), Err(Error::Unsupported { .. })),
            "operator {op:?}"
        );
    }
}

#[test]
fn context_only_nodes_need_their_parent() {
    use p::node::Node;
    let param = || {
        Box::new(p::Node {
            node: Some(Node::ParamRef(p::ParamRef {
                number: 1,
                location: 0,
            })),
        })
    };
    for node in [
        Node::NamedArgExpr(Box::new(p::NamedArgExpr {
            name: "x".into(),
            arg: Some(param()),
            argnumber: -1,
            ..Default::default()
        })),
        Node::CaseWhen(Box::new(p::CaseWhen {
            expr: Some(param()),
            result: Some(param()),
            ..Default::default()
        })),
        Node::JsonValueExpr(Box::new(p::JsonValueExpr {
            raw_expr: Some(param()),
            format: Some(p::JsonFormat {
                format_type: p::JsonFormatType::JsFormatDefault as i32,
                encoding: p::JsonEncoding::JsEncDefault as i32,
                location: 0,
            }),
            ..Default::default()
        })),
        Node::JsonFormat(p::JsonFormat {
            format_type: p::JsonFormatType::JsFormatJson as i32,
            encoding: p::JsonEncoding::JsEncDefault as i32,
            location: 0,
        }),
        Node::JsonBehavior(Box::new(p::JsonBehavior {
            btype: p::JsonBehaviorType::JsonBehaviorNull as i32,
            ..Default::default()
        })),
    ] {
        assert!(matches!(
            p::Node { node: Some(node) }.deparse(),
            Err(Error::Unsupported { .. })
        ));
    }
}

#[test]
fn nested_expression_renders_on_a_small_stack() {
    use p::node::Node;
    let mut expr = p::Node {
        node: Some(Node::ParamRef(p::ParamRef {
            number: 1,
            location: 0,
        })),
    };
    for _ in 0..96 {
        expr = p::Node {
            node: Some(Node::TypeCast(Box::new(p::TypeCast {
                arg: Some(Box::new(expr)),
                type_name: Some(p::TypeName {
                    names: vec![p::Node {
                        node: Some(Node::String(p::String {
                            sval: "text".into(),
                        })),
                    }],
                    typemod: -1,
                    ..Default::default()
                }),
                location: 0,
            }))),
        };
    }
    let (tree, sql) = std::thread::Builder::new()
        .name("expression-renderer-small-stack".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let sql = expr.deparse().expect("render nested casts");
            // Drop the tree on the test thread, so this checks rendering alone.
            (expr, sql)
        })
        .expect("start small stack")
        .join()
        .expect("render without stack overflow");
    assert_eq!(sql.matches("CAST(").count(), 96);
    // Generated AST destruction is recursive. Remove this test's chain iteratively.
    let mut tree = tree;
    while let Some(Node::TypeCast(mut cast)) = tree.node.take() {
        tree = *cast.arg.take().expect("cast child");
    }
}
