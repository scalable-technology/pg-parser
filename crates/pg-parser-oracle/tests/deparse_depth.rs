use pg_parser::protobuf::{node, AConst, BoolExpr, BoolExprType, Node, SelectStmt, SetOperation};
use pg_parser::{Error, NodeEnum};

fn expression(depth: usize) -> NodeEnum {
    let mut expr = node::Node::AConst(AConst {
        isnull: true,
        ..AConst::default()
    });
    for _ in 0..depth {
        expr = NodeEnum::BoolExpr(Box::new(BoolExpr {
            boolop: BoolExprType::NotExpr as i32,
            args: vec![Node { node: Some(expr) }],
            ..BoolExpr::default()
        }));
    }
    expr
}

fn select(depth: usize) -> NodeEnum {
    let empty = || SelectStmt {
        op: SetOperation::SetopNone as i32,
        limit_option: 1,
        ..SelectStmt::default()
    };
    let mut query = empty();
    for _ in 0..depth {
        query = SelectStmt {
            op: SetOperation::SetopUnion as i32,
            larg: Some(Box::new(query)),
            rarg: Some(Box::new(empty())),
            ..empty()
        };
    }
    NodeEnum::SelectStmt(Box::new(query))
}

#[test]
fn expression_and_select_depth_on_a_256_kib_thread() {
    let limit = 1024;
    for make_tree in [expression, select] as [fn(usize) -> NodeEnum; 2] {
        // Build and drop the caller-owned AST outside the small-stack thread.
        let depth_256 = make_tree(256);
        let within_limit = make_tree(limit);
        let beyond_limit = make_tree(limit + 1);
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    assert!(!depth_256.deparse().expect("render 256 AST edges").is_empty());
                    let sql = within_limit.deparse().expect("the depth limit is inclusive");
                    assert!(!sql.is_empty());
                    assert!(
                        matches!(beyond_limit.deparse(), Err(Error::RecursionLimit { limit: n, .. }) if n == limit)
                    );
                })
                .expect("start 256 KiB probe")
                .join()
                .expect("complete 256 KiB probe");
        });
    }
}
