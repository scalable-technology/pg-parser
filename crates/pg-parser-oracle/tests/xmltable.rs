//! M3c-4: exact XMLTABLE trees, grammar action errors and bounded recursion.

use pg_parser::protobuf::{node, RangeTableFunc};
use pg_parser::{parse, Error};
use pg_parser_oracle::diff_parse;

fn equal(sql: &str) {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql}: {diff:?}"
    );
}

fn table(sql: &str) -> Box<RangeTableFunc> {
    equal(sql);
    let mut parsed = parse(sql).expect("accepted above");
    let stmt = parsed.protobuf.stmts.remove(0).stmt.expect("statement");
    let Some(node::Node::SelectStmt(mut select)) = stmt.node else {
        panic!("expected SELECT");
    };
    let Some(node::Node::RangeTableFunc(table)) = select.from_clause.remove(0).node else {
        panic!("expected XMLTABLE");
    };
    table
}

#[test]
fn xmltable_alternatives_match_exact_trees() {
    for sql in [
        "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int)",
        "SELECT * FROM XMLTABLE(XMLNAMESPACES('urn:x' AS x, DEFAULT 'urn:d'), '/r' PASSING doc COLUMNS c text)",
        "SELECT * FROM XMLTABLE(XMLNAMESPACES(DEFAULT 'u', 'v' AS select, 'w' AS \"Q\"), (a + b) PASSING (SELECT x) COLUMNS n FOR ORDINALITY, c text PATH 'x' DEFAULT 'd' NOT NULL) AS t(a,b)",
        "SELECT * FROM LATERAL XMLTABLE('/r' PASSING doc COLUMNS n FOR ORDINALITY) t(n)",
        "SELECT * FROM t, LATERAL XMLTABLE('/r' PASSING t.doc COLUMNS n FOR ORDINALITY) AS x",
        "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c text NULL, d int NOT NULL, n FOR ORDINALITY) x JOIN t ON true",
        "SELECT * FROM XMLTABLE('/r' PASSING by COLUMNS c text)",
        "SELECT * FROM XMLTABLE(xmlnamespaces PASSING doc COLUMNS c int)",
        "SELECT * FROM XMLTABLE(operator(k) PASSING operator(doc) COLUMNS c text)",
        "SELECT * FROM XMLTABLE(U&'/r' PASSING U&'doc' COLUMNS U&\"c\" text PATH U&'p') U&\"t\"",
        "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c setof numeric(10,2)[], d character varying(4), e timestamp(3) with time zone, f int ARRAY[2])",
        "SELECT * FROM XMLTABLE(XMLNAMESPACES(('u' || 'v') AS n, DEFAULT -1), '/r' PASSING doc COLUMNS c t((SELECT 1)) PATH (SELECT 'p') DEFAULT (SELECT 1))",
        "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int \"path\" 'p' \"default\" 1)",
        "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS a FOR ORDINALITY, b FOR ORDINALITY)",
        "SELECT * FROM xmltable; SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int);",
    ] {
        equal(sql);
    }
    for before in ["", "BY REF ", "BY VALUE "] {
        for after in ["", " BY REF", " BY VALUE"] {
            equal(&format!(
                "SELECT * FROM XMLTABLE('/r' PASSING {before}doc{after} COLUMNS c int)"
            ));
        }
    }
    for options in [
        "PATH 'p' DEFAULT 1 NOT NULL",
        "PATH 'p' NOT NULL DEFAULT 1",
        "DEFAULT 1 PATH 'p' NOT NULL",
        "DEFAULT 1 NOT NULL PATH 'p'",
        "NOT NULL PATH 'p' DEFAULT 1",
        "NOT NULL DEFAULT 1 PATH 'p'",
        "NULL PATH 'p' DEFAULT 1",
    ] {
        equal(&format!(
            "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int {options})"
        ));
    }
}

#[test]
fn for_ordinality_reaches_range_table_func_col() {
    let table = table("SELECT * FROM LATERAL XMLTABLE('/r' PASSING doc COLUMNS n FOR ORDINALITY, c int) AS t(a,b)");
    assert!(table.lateral);
    let alias = table.alias.expect("alias");
    assert_eq!(alias.aliasname, "t");
    assert_eq!(alias.colnames.len(), 2);
    assert_eq!(table.columns.len(), 2);
    let Some(node::Node::RangeTableFuncCol(ordinal)) = &table.columns[0].node else {
        panic!("expected RangeTableFuncCol");
    };
    assert!(
        ordinal.for_ordinality,
        "FOR ORDINALITY must survive parsing"
    );
    assert_eq!(ordinal.colname, "n");
    assert!(ordinal.type_name.is_none());
    let Some(node::Node::RangeTableFuncCol(typed)) = &table.columns[1].node else {
        panic!("expected typed RangeTableFuncCol");
    };
    assert!(!typed.for_ordinality);
    assert!(typed.type_name.is_some());
}

#[test]
fn duplicate_and_unknown_options_match_grammar_action_errors() {
    for (options, message) in [
        ("DEFAULT 1 ^DEFAULT 2", "only one DEFAULT value is allowed"),
        (
            "DEFAULT 1 ^DEFAULT 2 AND b",
            "only one DEFAULT value is allowed",
        ),
        (
            "PATH 'a' ^PATH 'b'",
            "only one PATH value per column is allowed",
        ),
        (
            "NULL ^NOT NULL",
            "conflicting or redundant NULL / NOT NULL declarations for column \"c\"",
        ),
        (
            "NOT NULL ^NULL",
            "conflicting or redundant NULL / NOT NULL declarations for column \"c\"",
        ),
        (
            "NULL ^NULL",
            "conflicting or redundant NULL / NOT NULL declarations for column \"c\"",
        ),
        (
            "NOT NULL ^NOT NULL",
            "conflicting or redundant NULL / NOT NULL declarations for column \"c\"",
        ),
        ("^bogus 1", "unrecognized column option \"bogus\""),
        ("^\"PATH\" 'p'", "unrecognized column option \"PATH\""),
        (
            "\"default\" 1 ^DEFAULT 2",
            "only one DEFAULT value is allowed",
        ),
    ] {
        let marked = format!("SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int {options})");
        let at = marked.find('^').expect("error marker");
        let sql = marked.replacen('^', "", 1);
        let oracle = pg_query::parse(&sql).expect_err("oracle action rejects");
        assert!(oracle.to_string().contains(message), "{sql}: {oracle}");
        assert!(
            matches!(parse(&sql), Err(Error::Syntax { message: m, offset }) if m == message && offset == at),
            "{sql}: {:?}",
            parse(&sql)
        );
    }
}

#[test]
fn option_values_are_read_before_duplicate_actions() {
    let sql = "SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int DEFAULT 1 DEFAULT 2 PATH)";
    let oracle = pg_query::parse(sql).expect_err("missing PATH value");
    assert!(oracle.to_string().contains("syntax error at or near \")\""));
    assert!(matches!(parse(sql), Err(Error::Syntax { offset, .. }) if offset == sql.len() - 1));
}

#[test]
fn malformed_xmltable_and_restricted_expressions_fail_closed() {
    for body in [
        "",
        "'/r'",
        "'/r' PASSING doc",
        "'/r' PASSING doc COLUMNS",
        "'/r' PASSING doc COLUMNS ()",
        "'/r' PASSING doc COLUMNS c",
        "'/r' PASSING doc COLUMNS c FOR",
        "'/r' PASSING doc COLUMNS c FOR ORDINALITY PATH 'p'",
        "'/r' PASSING doc COLUMNS c int,",
        "'/r' PASSING doc COLUMNS c int PATH",
        "'/r' PASSING doc COLUMNS c int DEFAULT",
        "'/r' PASSING doc COLUMNS c int NOT",
        "'/r' PASSING BY doc COLUMNS c int",
        "'/r' PASSING doc BY COLUMNS c int",
        "'/r' PASSING doc BY REF BY VALUE COLUMNS c int",
        "'/r' PASSING doc, other COLUMNS c int",
        "'/r' + x PASSING doc COLUMNS c int",
        "'/r'::text PASSING doc COLUMNS c int",
        "'/r' PASSING doc::xml COLUMNS c int",
        "-1 PASSING doc COLUMNS c int",
        "NOT x PASSING doc COLUMNS c int",
        "'/r' PASSING -doc COLUMNS c int",
        "'/r' PASSING DEFAULT COLUMNS c int",
        "XMLNAMESPACES(), '/r' PASSING doc COLUMNS c int",
        "XMLNAMESPACES('u'), '/r' PASSING doc COLUMNS c int",
        "XMLNAMESPACES(DEFAULT), '/r' PASSING doc COLUMNS c int",
        "XMLNAMESPACES('u' AS n) '/r' PASSING doc COLUMNS c int",
        "XMLNAMESPACES(a AND b AS n), '/r' PASSING doc COLUMNS c int",
        "'/r' PASSING doc COLUMNS c int DEFAULT a AND b",
        "'/r' PASSING doc COLUMNS c int PATH a COLLATE b",
    ] {
        let sql = format!("SELECT * FROM XMLTABLE({body})");
        assert!(
            matches!(pg_query::parse(&sql), Err(pg_query::Error::Parse(_))),
            "oracle must reject {sql}"
        );
        assert!(
            matches!(parse(&sql), Err(Error::Syntax { .. })),
            "{sql}: {:?}",
            parse(&sql)
        );
    }
}

fn nested(shape: &str, n: usize) -> String {
    let (open, close) = match shape {
        "row" => ("(SELECT * FROM XMLTABLE(", " PASSING doc COLUMNS c int))"),
        "document" => ("(SELECT * FROM XMLTABLE('/r' PASSING ", " COLUMNS c int))"),
        "namespace" => (
            "(SELECT * FROM XMLTABLE(XMLNAMESPACES(DEFAULT ",
            "), '/r' PASSING doc COLUMNS c int))",
        ),
        "path" => (
            "(SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int PATH ",
            "))",
        ),
        "default" => (
            "(SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c int DEFAULT ",
            "))",
        ),
        "type" => (
            "(SELECT * FROM XMLTABLE('/r' PASSING doc COLUMNS c t(",
            ")))",
        ),
        _ => panic!("unknown shape"),
    };
    format!("SELECT {}1{}", open.repeat(n), close.repeat(n))
}

#[test]
fn stack_probe_child() {
    let Ok(case) = std::env::var("PG_PARSER_XMLTABLE_STACK") else {
        return;
    };
    let (shape, n) = case.split_once(' ').expect("shape and count");
    let sql = nested(shape, n.parse().expect("count"));
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || match parse(&sql) {
            Ok(tree) => {
                drop(tree);
                println!("OUTCOME Ok");
            }
            Err(Error::RecursionLimit { limit: 256, .. }) => println!("OUTCOME RecursionLimit"),
            other => panic!("unexpected result: {other:?}"),
        })
        .expect("spawn")
        .join()
        .expect("small stack thread");
}

#[test]
fn nested_xmltable_subqueries_are_bounded_on_256k_stack() {
    for shape in ["row", "document", "namespace", "path", "default", "type"] {
        equal(&nested(shape, 2));
        let first_limited = (1..=256)
            .find(|&n| matches!(parse(&nested(shape, n)), Err(Error::RecursionLimit { .. })))
            .expect("a finite nesting bound");
        assert!(first_limited > 2, "{shape}: shallow input must parse");
        for n in [1, first_limited - 1, first_limited, 256, 100_000] {
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args(["--exact", "stack_probe_child", "--nocapture"])
                .env("PG_PARSER_XMLTABLE_STACK", format!("{shape} {n}"))
                .output()
                .expect("child process");
            assert!(
                output.status.success(),
                "{shape} x{n}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            let expected = if n < first_limited {
                "OUTCOME Ok"
            } else {
                "OUTCOME RecursionLimit"
            };
            assert!(stdout.contains(expected), "{shape} x{n}: {stdout}");
        }
    }
}
