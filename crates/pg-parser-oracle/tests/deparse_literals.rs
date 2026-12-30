use pg_parser_oracle::diff_deparse;

#[test]
fn roundtrip_literals_and_names() {
    let sql = r#"SELECT -2147483647, -2147483648, -1_000.5_0, 0xFF_FF_FF_FF,
        E'line\nnext\tbackslash\\quote''', B'101', X'0F', TRUE, FALSE, NULL,
        "select"."never""quoted", "é" AS "mixedCase"
        FROM "select""#;
    diff_deparse(sql).expect("literal spelling and identifier values round trip");
}

#[test]
fn roundtrip_builtin_and_custom_type_names() {
    let sql = r#"SELECT NULL::integer, NULL::double precision, NULL::varchar(8),
        NULL::character, NULL::numeric(12, -3), NULL::bit varying(5),
        NULL::time(2) with time zone, NULL::timestamp(4) without time zone,
        NULL::interval, NULL::interval(3), NULL::interval year to month,
        NULL::interval day to second(4), NULL::pg_catalog.interval(1, 2),
        NULL::"type"."MyType"[], NULL::SETOF pg_catalog.int4[2][]"#;
    diff_deparse(sql).expect("type names, modifiers, and bounds round trip");
}

#[test]
fn invalid_scalar_spelling_and_unsupported_statements_return_errors() {
    use pg_parser::protobuf::{a_const, AConst, Float};
    use pg_parser::{Error, NodeEnum};

    let malformed = NodeEnum::AConst(AConst {
        val: Some(a_const::Val::Fval(Float { fval: "1 2".into() })),
        ..AConst::default()
    });
    assert!(matches!(
        malformed.deparse(),
        Err(Error::Unsupported { .. })
    ));

    // A later statement that no deparser renders fails the whole list. A
    // bare Integer is never a statement, so later DDL slices keep this true.
    let oracle = pg_query::parse("SELECT 1; SELECT 2").expect("both are valid SQL");
    let mut tree = pg_parser_oracle::convert::from_oracle(&oracle.protobuf);
    tree.stmts[1].stmt = Some(Box::new(pg_parser::protobuf::Node {
        node: Some(NodeEnum::Integer(pg_parser::protobuf::Integer { ival: 1 })),
    }));
    assert!(matches!(tree.deparse(), Err(Error::Unsupported { .. })));
}
