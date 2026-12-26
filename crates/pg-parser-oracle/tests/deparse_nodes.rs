use pg_parser::nodes::Context;
use pg_parser::NodeRef;

#[test]
fn nodes_visits_expression_children_and_keeps_context() {
    let tree = pg_query::parse(
        "SELECT string_agg($1, $2 ORDER BY $3) FILTER (WHERE $4) OVER (PARTITION BY $5) WHERE $6",
    )
    .expect("oracle accepts the aggregate and its window");
    let protobuf = pg_parser_oracle::convert::from_oracle(&tree.protobuf);
    let root = protobuf
        .stmts
        .first()
        .and_then(|raw| raw.stmt.as_deref())
        .and_then(|node| node.node.as_ref())
        .expect("the SELECT statement");
    let values = |nodes: Vec<(NodeRef<'_>, i32, Context, bool)>| {
        let mut params: Vec<_> = nodes
            .into_iter()
            .filter_map(|(node, depth, context, filter)| match node {
                NodeRef::ParamRef(parameter) => Some((parameter.number, depth, context, filter)),
                _ => None,
            })
            .collect();
        params.sort_by_key(|param| param.0);
        params
    };

    let params = values(root.nodes());
    assert_eq!(params, values(protobuf.nodes()));
    assert_eq!(
        params.iter().map(|entry| entry.0).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert!(params
        .iter()
        .all(|entry| entry.1 >= 2 && entry.2 == Context::Select));
    assert_eq!(params.last(), Some(&(6, 2, Context::Select, true)));
}

#[test]
fn wrapped_parse_result_exposes_the_same_walk() {
    let parsed = pg_parser::parse("SELECT a; SELECT b").expect("simple SELECTs");
    let roots = parsed
        .nodes()
        .into_iter()
        .filter(|(node, depth, _, _)| matches!(node, NodeRef::SelectStmt(_)) && *depth == 1)
        .count();
    assert_eq!(roots, 2);
}
