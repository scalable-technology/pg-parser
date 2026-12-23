//! The generated converters in `pg_parser_oracle::convert` lose nothing.
//!
//! For every statement in `corpus/` that pg_query parses, converting its tree
//! to pg-parser's types and back must give the same tree. A round trip cannot
//! see two same-typed fields swapped in both directions, so a hand-built test
//! also checks that `lexpr` stays `lexpr`. The compiler proves the rest: the
//! generated code names every field on both sides.

use pg_parser::protobuf as ours;
use pg_parser_oracle::convert::{from_oracle, to_oracle};
use pg_query::protobuf as oracle;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Run on a thread with this stack: the converters recurse once per tree level.
const STACK: usize = 64 * 1024 * 1024;

fn corpus_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("read corpus entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            corpus_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "sql") {
            out.push(path);
        }
    }
}

/// Every tree pg_query gives for the corpus: each whole file it accepts, and
/// each statement of each file.
fn oracle_trees() -> Vec<(String, oracle::ParseResult)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let mut files = Vec::new();
    corpus_files(&root, &mut files);
    assert!(!files.is_empty(), "no .sql files under {}", root.display());
    let mut trees = Vec::new();
    for file in files {
        let sql = fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        if let Ok(parsed) = pg_query::parse(&sql) {
            trees.push((file.display().to_string(), parsed.protobuf));
        }
        let Ok(statements) = pg_query::split_with_scanner(&sql) else {
            continue;
        };
        for (index, statement) in statements.into_iter().enumerate() {
            if let Ok(parsed) = pg_query::parse(statement) {
                trees.push((format!("{}#{index}", file.display()), parsed.protobuf));
            }
        }
    }
    trees
}

#[test]
fn every_corpus_tree_round_trips() {
    let checked = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
            let trees = oracle_trees();
            for (name, tree) in &trees {
                let native: ours::ParseResult = from_oracle(tree);
                assert!(to_oracle(&native) == *tree, "{name} did not round-trip");
            }
            // A statement tree must hold a node, or the check saw nothing.
            assert!(trees
                .iter()
                .any(|(_, t)| t.stmts.iter().any(|s| s.stmt.is_some())));
            trees.len()
        })
        .expect("spawn test thread")
        .join()
        .expect("test thread panicked");
    eprintln!("round-tripped {checked} corpus trees");
    assert!(checked > 0);
}

fn integer(ival: i32) -> ours::Node {
    ours::Node {
        node: Some(ours::node::Node::AConst(ours::AConst {
            isnull: false,
            location: ival,
            val: Some(ours::a_const::Val::Ival(ours::Integer { ival })),
        })),
    }
}

fn oracle_integer(node: &Option<Box<oracle::Node>>) -> i32 {
    match node.as_deref().and_then(|n| n.node.as_ref()) {
        Some(oracle::node::Node::AConst(c)) => match &c.val {
            Some(oracle::a_const::Val::Ival(i)) => i.ival,
            other => panic!("not an integer constant: {other:?}"),
        },
        other => panic!("not an AConst: {other:?}"),
    }
}

#[test]
fn a_expr_operands_keep_their_sides() {
    let expr = ours::AExpr {
        kind: ours::AExprKind::AexprOp as i32,
        name: vec![ours::Node {
            node: Some(ours::node::Node::String(ours::String { sval: "-".into() })),
        }],
        lexpr: Some(Box::new(integer(1))),
        rexpr: Some(Box::new(integer(2))),
        location: 7,
    };
    let converted: oracle::AExpr = to_oracle(&expr);
    assert_eq!(oracle_integer(&converted.lexpr), 1);
    assert_eq!(oracle_integer(&converted.rexpr), 2);
    assert_eq!(converted.kind, oracle::AExprKind::AexprOp as i32);
    assert_eq!(converted.location, 7);
    let back: ours::AExpr = from_oracle(&converted);
    assert_eq!(back, expr);
}
