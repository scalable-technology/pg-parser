//! Opt-in deparser sweeps. Supply a file or directory in each environment
//! variable, then run the corresponding ignored test with `--ignored --nocapture`:
//!
//! - `PG_PARSER_DEPARSE_EVERYDB_SLT`: everydb SQL logic tests.
//! - `PG_PARSER_DEPARSE_EVERYSCHEMA`: schema SQL.
//! - `PG_PARSER_DEPARSE_JSML`: application SQL.
//!
//! The in-repo corpus needs no environment variable.
//!
//! No external paths are assumed. SQL and error details stay in memory: only
//! aggregate counts are printed, including on failure. Private SQL must never
//! be copied into fixtures. SLT records use the existing shared extractor.

use std::{
    fs,
    path::{Path, PathBuf},
};

use pg_parser_oracle::{diff_deparse_tree, slt::extract_slt_with_skipped};

const STACK: usize = 256 * 1024 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
struct Sweep {
    files: usize,
    blocks: usize,
    units: usize,
    accepted: usize,
    statements: usize,
    rejected: usize,
    oracle_errors: usize,
    roundtrips: usize,
    failures: usize,
    skipped_records: usize,
    candidates: CandidateCounts,
}

impl Sweep {
    fn unit(
        &mut self,
        sql: &str,
        check: &mut impl FnMut(&pg_query::protobuf::ParseResult) -> Result<(), String>,
    ) {
        self.units += 1;
        match pg_query::parse(sql) {
            Ok(parsed) => {
                self.accepted += 1;
                self.statements += parsed.protobuf.stmts.len();
                // Deliberately discard all error details. They can contain SQL.
                if self.candidates.check(&parsed.protobuf, check) {
                    self.roundtrips += 1;
                } else {
                    self.failures += 1;
                }
            }
            Err(pg_query::Error::Parse(_)) => self.rejected += 1,
            Err(pg_query::Error::Conversion(_)) if sql.contains('\0') => self.rejected += 1,
            Err(_) => self.oracle_errors += 1,
        }
    }

    fn block(
        &mut self,
        sql: &str,
        check: &mut impl FnMut(&pg_query::protobuf::ParseResult) -> Result<(), String>,
    ) {
        self.blocks += 1;
        match pg_query::split_with_parser(sql) {
            Ok(units) if !units.is_empty() => {
                for unit in units {
                    self.unit(unit, check);
                }
            }
            _ => {
                // Keep the unsplit rejected input. The scanner alone can drop
                // keywordless statements, and cannot prove parser acceptance.
                self.unit(sql, check);
                // Recover valid statements from regression files that contain
                // intentionally invalid SQL, without hiding the rejected block.
                if let Ok(units) = pg_query::split_with_scanner(sql) {
                    if units.len() > 1 {
                        for unit in units {
                            self.unit(unit, check);
                        }
                    }
                }
            }
        }
    }

    fn text(
        &mut self,
        text: &str,
        is_slt: bool,
        check: &mut impl FnMut(&pg_query::protobuf::ParseResult) -> Result<(), String>,
    ) {
        self.files += 1;
        if is_slt {
            let (blocks, skipped) = extract_slt_with_skipped(text);
            self.skipped_records += skipped;
            for block in blocks {
                self.block(&block.sql, check);
            }
        } else {
            self.block(text, check);
        }
    }

    fn assert_clean(&self, name: &str) {
        eprintln!("deparse[{name}]: {self:?}");
        assert!(
            self.files > 0 && self.statements > 0 && self.candidates.selects > 0,
            "empty deparse sweep: {name}"
        );
        assert_eq!(
            self.units,
            self.accepted + self.rejected + self.oracle_errors
        );
        assert_eq!(self.accepted, self.roundtrips + self.failures);
        assert_eq!(
            self.oracle_errors, 0,
            "oracle infrastructure failures: {name}"
        );
        assert_eq!(
            self.candidates.conversion_failures, 0,
            "conversion failures: {name}"
        );
        assert_eq!(
            self.candidates.select_passes, self.candidates.selects,
            "SELECT mismatch: {name}"
        );
        assert_eq!(
            self.candidates.expression_passes, self.candidates.expressions,
            "expression mismatch: {name}"
        );
        assert_eq!(self.failures, 0, "deparse round-trip failures: {name}");
    }
}

fn corpus_files(root: &Path) -> Vec<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).expect("could not inspect corpus path");
        if metadata.is_dir() {
            for entry in fs::read_dir(&path).expect("could not read corpus directory") {
                pending.push(entry.expect("could not read corpus entry").path());
            }
        } else if metadata.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext == "sql" || ext == "slt")
        {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn sweep_from_env(variable: &str, name: &'static str) {
    let root = PathBuf::from(std::env::var_os(variable).expect(variable));
    run_sweep(root, name);
}

fn run_sweep(root: PathBuf, name: &str) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(scope, move || {
                let mut sweep = Sweep::default();
                for path in corpus_files(&root) {
                    let text =
                        fs::read_to_string(&path).expect("could not read corpus SQL as UTF-8");
                    let mut check = |tree: &oracle::ParseResult| {
                        let result = diff_deparse_tree(tree);
                        let diagnostics = name == "corpus"
                            && std::env::var_os("PG_PARSER_DEPARSE_DIAGNOSTICS").is_some();
                        if let (true, Err(error)) = (diagnostics, &result) {
                            let pure = convert::from_oracle(tree);
                            let actual = pg_parser::deparse(&pure).unwrap_or_default();
                            let expected = serde_json::to_string(tree).unwrap_or_default();
                            eprintln!(
                                "{}: {error} (depth {:?})\nexpected {}\nrendered {}",
                                path.display(),
                                pg_parser_oracle::node_depth(tree),
                                expected.chars().take(1250).collect::<String>(),
                                actual.chars().take(400).collect::<String>(),
                            );
                        }
                        result
                    };
                    sweep.text(
                        &text,
                        path.extension().is_some_and(|ext| ext == "slt"),
                        &mut check,
                    );
                }
                sweep.assert_clean(name);
            })
            .expect("could not start corpus thread")
            .join()
            .expect("corpus thread failed; SQL details are not logged")
    });
}

#[test]
#[ignore = "set PG_PARSER_DEPARSE_EVERYDB_SLT to an external corpus path"]
fn deparse_everydb_slt() {
    sweep_from_env("PG_PARSER_DEPARSE_EVERYDB_SLT", "everydb-slt");
}

#[test]
#[ignore = "set PG_PARSER_DEPARSE_EVERYSCHEMA to an external corpus path"]
fn deparse_everyschema() {
    sweep_from_env("PG_PARSER_DEPARSE_EVERYSCHEMA", "everyschema");
}

#[test]
#[ignore = "set PG_PARSER_DEPARSE_JSML to an external corpus path"]
fn deparse_jsml() {
    sweep_from_env("PG_PARSER_DEPARSE_JSML", "jsml");
}

#[test]
#[ignore = "run the full in-repo corpus sweep explicitly"]
fn deparse_in_repo() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    run_sweep(root, "corpus");
}

#[test]
fn slt_sweep_keeps_sql_and_rejections_but_not_expected_results() {
    let text = "control sortmode rowsort\nquery I\nSELECT 1;\n----\n999\n\n\
                statement error\nSELECT (\n\nstatement ok\nSELECT 2;\n";
    let mut sweep = Sweep::default();
    let mut checked = Vec::new();
    sweep.text(text, true, &mut |tree| {
        checked.push(tree.clone());
        if checked.len() == 1 {
            Err("details that the sweep must never log".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(
        checked.len(),
        2,
        "both accepted SQL records must reach the checker"
    );
    assert_eq!(checked[0], pg_query::parse("SELECT 1").unwrap().protobuf);
    assert_eq!(checked[1], pg_query::parse("SELECT 2").unwrap().protobuf);
    assert_eq!(
        sweep,
        Sweep {
            files: 1,
            blocks: 3,
            units: 3,
            accepted: 2,
            statements: 2,
            rejected: 1,
            oracle_errors: 0,
            roundtrips: 1,
            failures: 1,
            skipped_records: 1,
            candidates: CandidateCounts {
                selects: 2,
                select_passes: 1,
                expressions: 2,
                expression_passes: 1,
                errors: BTreeMap::from([("other error".to_owned(), 1)]),
                ..CandidateCounts::default()
            },
        }
    );
}

#[test]
fn regression_sweep_recovers_valid_units_without_losing_rejected_input() {
    let mut sweep = Sweep::default();
    let mut checked = 0;
    sweep.text("SELECT 1; SELECT FROM; SELECT 2;", false, &mut |tree| {
        assert_eq!(tree.stmts.len(), 1);
        checked += 1;
        Ok(())
    });
    assert_eq!(checked, 2);
    assert_eq!(
        (sweep.blocks, sweep.units, sweep.accepted, sweep.rejected),
        (1, 4, 2, 2)
    );
    assert_eq!(
        (sweep.roundtrips, sweep.failures, sweep.oracle_errors),
        (2, 0, 0)
    );
}

#[test]
fn sweep_compares_selects_under_other_statements_and_their_expressions() {
    let mut sweep = Sweep::default();
    sweep.text(
        "CREATE VIEW v AS SELECT (SELECT 1) AS value; \
         INSERT INTO t (a) SELECT 2 RETURNING a + 1;",
        false,
        &mut diff_deparse_tree,
    );
    assert_eq!(sweep.failures, 0);
    assert_eq!(sweep.candidates.selects, 3);
    assert_eq!(sweep.candidates.select_passes, 3);
    assert_eq!(sweep.candidates.expressions, 6);
    assert_eq!(sweep.candidates.expression_passes, 6);
}

use std::collections::BTreeMap;

use pg_parser::{push_children, NodeRef};
use pg_parser_oracle::{compare_trees, convert};
use pg_query::protobuf as oracle;

#[derive(Clone, Copy, Debug)]
enum Scope {
    Select,
    Expression,
}

/// Compare only complete SELECTs and expressions that PG17 permits in an
/// expression position. Clause fragments are verified with their parent;
/// for example, a named argument is not SQL on its own.
fn candidate(node: NodeRef<'_>) -> Option<Scope> {
    match node {
        NodeRef::SelectStmt(_) => Some(Scope::Select),
        NodeRef::AConst(_)
        | NodeRef::AArrayExpr(_)
        | NodeRef::AExpr(_)
        | NodeRef::AIndirection(_)
        | NodeRef::BoolExpr(_)
        | NodeRef::BooleanTest(_)
        | NodeRef::CaseExpr(_)
        | NodeRef::CoalesceExpr(_)
        | NodeRef::ColumnRef(_)
        | NodeRef::FuncCall(_)
        | NodeRef::GroupingFunc(_)
        | NodeRef::JsonArrayAgg(_)
        | NodeRef::JsonArrayConstructor(_)
        | NodeRef::JsonArrayQueryConstructor(_)
        | NodeRef::JsonFuncExpr(_)
        | NodeRef::JsonIsPredicate(_)
        | NodeRef::JsonObjectAgg(_)
        | NodeRef::JsonObjectConstructor(_)
        | NodeRef::JsonParseExpr(_)
        | NodeRef::JsonScalarExpr(_)
        | NodeRef::JsonSerializeExpr(_)
        | NodeRef::MergeSupportFunc(_)
        | NodeRef::MinMaxExpr(_)
        | NodeRef::NullTest(_)
        | NodeRef::ParamRef(_)
        | NodeRef::RowExpr(_)
        | NodeRef::SetToDefault(_)
        | NodeRef::SqlvalueFunction(_)
        | NodeRef::SubLink(_)
        | NodeRef::TypeCast(_)
        | NodeRef::XmlExpr(_)
        | NodeRef::XmlSerialize(_) => Some(Scope::Expression),
        NodeRef::CollateClause(collation) if collation.arg.is_some() => Some(Scope::Expression),
        _ => None,
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct CandidateCounts {
    selects: usize,
    select_passes: usize,
    expressions: usize,
    expression_passes: usize,
    conversion_failures: usize,
    errors: BTreeMap<String, usize>,
}

impl CandidateCounts {
    fn check(
        &mut self,
        source: &oracle::ParseResult,
        check: &mut impl FnMut(&oracle::ParseResult) -> Result<(), String>,
    ) -> bool {
        let tree = convert::from_oracle(source);
        // Verify both converters and both serde shapes against the untouched
        // oracle tree before extracting candidates with the exhaustive walker.
        if compare_trees(&tree, source).is_err() {
            self.conversion_failures += 1;
            return false;
        }
        let mut children = Vec::new();
        let mut pending: Vec<_> = tree.stmts.iter().map(|raw| (raw.to_ref(), None)).collect();
        let mut all_passed = true;
        while let Some((node, mut covered)) = pending.pop() {
            if let Some(scope) = candidate(node) {
                // Exact equality on the entire ancestor proves that each
                // included descendant matches too.
                let passed = *covered.get_or_insert_with(|| {
                    let unit = oracle_unit(node, scope, source.version);
                    match check(&unit) {
                        Ok(()) => true,
                        Err(error) => {
                            let category = reviewable_error(node, &error);
                            *self.errors.entry(category).or_default() += 1;
                            false
                        }
                    }
                });
                all_passed &= passed;
                match scope {
                    Scope::Select => {
                        self.selects += 1;
                        self.select_passes += usize::from(passed);
                    }
                    Scope::Expression => {
                        self.expressions += 1;
                        self.expression_passes += usize::from(passed);
                    }
                }
            }
            push_children(node, &mut children);
            pending.extend(children.drain(..).map(|child| (child, covered)));
        }
        all_passed
    }
}

fn oracle_unit(node: NodeRef<'_>, scope: Scope, version: i32) -> oracle::ParseResult {
    use oracle::{node, Node, RawStmt, ResTarget, SelectStmt};
    let node = convert::to_oracle(&node.to_enum());
    let node = match scope {
        Scope::Select => node,
        Scope::Expression => node::Node::SelectStmt(Box::new(SelectStmt {
            target_list: vec![Node {
                node: Some(node::Node::ResTarget(Box::new(ResTarget {
                    val: Some(Box::new(Node { node: Some(node) })),
                    ..ResTarget::default()
                }))),
            }],
            op: oracle::SetOperation::SetopNone as i32,
            limit_option: oracle::LimitOption::Default as i32,
            ..SelectStmt::default()
        })),
    };
    oracle::ParseResult {
        version,
        stmts: vec![RawStmt {
            stmt: Some(Box::new(Node { node: Some(node) })),
            ..RawStmt::default()
        }],
    }
}

fn reviewable_error(node: NodeRef<'_>, error: &str) -> String {
    if let Some(diff) = error.strip_prefix("deparse tree mismatch at ") {
        let path = diff.split_once(": ").map_or(diff, |(path, _)| path);
        return format!("AST mismatch at {path}");
    }
    if let Some(feature) =
        error.strip_prefix("pg_parser::deparse failed: unsupported PostgreSQL syntax at byte 0: ")
    {
        // Feature messages are generated by the deparser from static labels.
        if feature == "missing expression" {
            if let NodeRef::AExpr(expr) = node {
                return format!(
                    "Unsupported AExpr: kind {}, left {}, right {}",
                    expr.kind,
                    expr.lexpr.is_some(),
                    expr.rexpr.is_some(),
                );
            }
            if let Ok(serde_json::Value::Object(shape)) = serde_json::to_value(node.to_enum()) {
                if let Some(variant) = shape.keys().next() {
                    return format!("Unsupported {variant}: {feature}");
                }
            }
        }
        return format!("Unsupported: {feature}");
    }
    if error.starts_with("pg_parser::deparse failed: parser recursion depth limit") {
        return "depth limit".to_owned();
    }
    if error.starts_with("deparsed SQL rejected by PG17 oracle") {
        return "oracle rejected rendered SQL".to_owned();
    }
    "other error".to_owned()
}
