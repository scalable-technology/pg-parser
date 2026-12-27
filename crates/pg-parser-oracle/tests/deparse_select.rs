//! SELECT trees come from PG17, so this covers deparsing independently of parser coverage.
use pg_parser::protobuf::{self as p, node::Node as N};
use pg_parser_oracle::{compare_deparse_trees, convert::from_oracle};

fn deparse_roundtrip(sql: &str) {
    let original = pg_query::parse(sql).unwrap_or_else(|e| panic!("fixture {sql:?}: {e}"));
    let tree: p::ParseResult = from_oracle(&original.protobuf);
    let rendered = pg_parser::deparse(&tree).unwrap_or_else(|e| panic!("{sql:?}: {e}"));
    let reparsed =
        pg_query::parse(&rendered).unwrap_or_else(|e| panic!("{sql:?} rendered {rendered:?}: {e}"));
    compare_deparse_trees(&reparsed.protobuf, &original.protobuf)
        .unwrap_or_else(|error| panic!("{sql} rendered as {rendered}: {error}"));
}

#[test]
fn select_clauses_roundtrip() {
    for sql in [
        "SELECT",
        "SELECT ALL a, b AS c FROM t WHERE a > 1 AND b IS NOT NULL",
        "SELECT DISTINCT a FROM t",
        "SELECT DISTINCT ON (a, b) a, b FROM t ORDER BY a, b DESC NULLS LAST",
        "SELECT a INTO new_table FROM t",
        "SELECT a INTO TEMP TABLE new_table FROM t",
        "SELECT a INTO UNLOGGED new_table FROM t",
        "TABLE ONLY public.t",
        "SELECT a, count(*) FROM t GROUP BY DISTINCT a HAVING count(*) > 1",
        "SELECT a FROM t GROUP BY GROUPING SETS ((), a, (a,b), ROLLUP (a,b), CUBE (a,b))",
        "SELECT a FROM t ORDER BY a USING OPERATOR(pg_catalog.<) NULLS FIRST LIMIT ALL OFFSET 2",
        "SELECT a FROM t ORDER BY a OFFSET 2 ROWS FETCH NEXT 3 ROWS WITH TIES",
        "SELECT a FROM t FETCH FIRST ROW ONLY",
        "SELECT a FROM t LIMIT (1 + 2) OFFSET (2 + 3)",
        "VALUES (1, 2), (3, 4) ORDER BY 1 DESC LIMIT 1",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn set_operations_keep_branch_grouping() {
    for sql in [
        "SELECT 1 UNION SELECT 2 INTERSECT SELECT 3",
        "(SELECT 1 UNION SELECT 2) INTERSECT SELECT 3",
        "SELECT 1 EXCEPT (SELECT 2 EXCEPT SELECT 3)",
        "(SELECT 1 ORDER BY 1 LIMIT 1) UNION ALL (SELECT 2 ORDER BY 1 LIMIT 1) ORDER BY 1 LIMIT 3",
        "VALUES (1) UNION ALL VALUES (2)",
        "WITH q AS (SELECT 1) SELECT * FROM q UNION SELECT 2",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn ctes_roundtrip() {
    for sql in [
        "WITH q(a) AS MATERIALIZED (SELECT 1), r AS NOT MATERIALIZED (SELECT a FROM q) SELECT * FROM r",
        "WITH RECURSIVE q(a) AS (VALUES (1) UNION ALL SELECT a + 1 FROM q WHERE a < 3) SEARCH DEPTH FIRST BY a SET seq CYCLE a SET cyclic USING path SELECT * FROM q",
        "WITH RECURSIVE q(a) AS (VALUES (1)) SEARCH BREADTH FIRST BY a SET seq CYCLE a SET cyclic TO 'yes' DEFAULT 'no' USING path SELECT * FROM q",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn ranges_joins_and_sampling_roundtrip() {
    for sql in [
        "SELECT * FROM ONLY public.t AS x(a,b)",
        "SELECT * FROM a CROSS JOIN b LEFT JOIN c ON b.id = c.id",
        "SELECT * FROM a NATURAL FULL JOIN b",
        "SELECT * FROM (a JOIN b USING (id) AS common) AS j",
        "SELECT * FROM a JOIN (b RIGHT JOIN c USING (id)) ON a.id = b.id",
        "SELECT * FROM LATERAL (SELECT a FROM t) AS q(x)",
        "SELECT * FROM LATERAL generate_series(1,3) WITH ORDINALITY AS x(a,n)",
        "SELECT * FROM f() AS x(a int, b text)",
        "SELECT * FROM ROWS FROM (f() AS (a int), g()) WITH ORDINALITY AS x",
        "SELECT * FROM t AS x TABLESAMPLE public.bernoulli(10) REPEATABLE (42)",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn windows_and_frames_roundtrip() {
    for sql in [
        "SELECT sum(a) OVER w FROM t WINDOW w AS (PARTITION BY b ORDER BY a)",
        "SELECT sum(a) OVER (w ROWS BETWEEN 2 PRECEDING AND CURRENT ROW) FROM t WINDOW w AS (ORDER BY a)",
        "SELECT sum(a) OVER (ORDER BY a RANGE UNBOUNDED PRECEDING) FROM t",
        "SELECT sum(a) OVER (ORDER BY a ROWS BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING EXCLUDE CURRENT ROW) FROM t",
        "SELECT sum(a) OVER (ORDER BY a GROUPS BETWEEN 1 PRECEDING AND 2 FOLLOWING EXCLUDE GROUP) FROM t",
        "SELECT sum(a) OVER (ORDER BY a ROWS BETWEEN 1 FOLLOWING AND 2 FOLLOWING EXCLUDE TIES) FROM t",
        "SELECT sum(a) OVER (ORDER BY a ROWS BETWEEN 2 PRECEDING AND 1 PRECEDING EXCLUDE NO OTHERS) FROM t",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn locking_options_roundtrip() {
    for sql in [
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t FOR NO KEY UPDATE NOWAIT",
        "SELECT * FROM t FOR SHARE SKIP LOCKED",
        "SELECT * FROM t FOR KEY SHARE OF t NOWAIT",
        "SELECT * FROM t, u FOR UPDATE OF t FOR SHARE OF u SKIP LOCKED",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn xml_and_json_tables_roundtrip() {
    for sql in [
        "SELECT * FROM XMLTABLE('/r/x' PASSING '<r/>' COLUMNS n FOR ORDINALITY, a int PATH '@a' DEFAULT 0 NOT NULL) AS x",
        "SELECT * FROM LATERAL XMLTABLE(XMLNAMESPACES('urn:x' AS x, DEFAULT 'urn:d'), '/r' PASSING '<r/>' COLUMNS a text) AS x",
        "SELECT * FROM JSON_TABLE('{}', '$' COLUMNS (n FOR ORDINALITY, a int PATH '$.a' DEFAULT 0 ON EMPTY ERROR ON ERROR)) AS j",
        "SELECT * FROM LATERAL JSON_TABLE('{}', '$' AS root PASSING 1 AS v COLUMNS (a bool EXISTS PATH '$.a', b json FORMAT JSON PATH '$.b' WITH CONDITIONAL WRAPPER KEEP QUOTES, NESTED PATH '$.c[*]' AS child COLUMNS (x int)) EMPTY ON ERROR) AS j",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn raw_syntax_is_preserved_before_postgres_analysis() {
    for sql in [
        "VALUES (1), (1, 2)",
        "SELECT 1 UNION SELECT 2 FOR UPDATE",
        "VALUES (1) FOR UPDATE",
        "SELECT 1 FROM public.t FOR UPDATE OF public.t",
        "SELECT sum(a) OVER w FROM t WINDOW w AS ()",
        "SELECT a FROM t OFFSET 1",
        "SELECT 1 UNION SELECT 2 ORDER BY 1 FETCH FIRST 1 ROWS WITH TIES",
        "SELECT * FROM f() AS x(a int COLLATE \"C\")",
        "SELECT * FROM JSON_TABLE('{}', '$' COLUMNS (a json PATH '$.a' WITHOUT WRAPPER OMIT QUOTES)) j",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn invalid_select_flags_fail_closed() {
    let original = pg_query::parse("SELECT 1").expect("fixture");
    for mutation in 0..6 {
        let mut tree: p::ParseResult = from_oracle(&original.protobuf);
        let Some(N::SelectStmt(select)) = tree.stmts[0]
            .stmt
            .as_deref_mut()
            .and_then(|n| n.node.as_mut())
        else {
            panic!("select fixture");
        };
        match mutation {
            0 => select.op = 999,
            1 => select.limit_option = 999,
            2 => select.all = true,
            3 => select.group_distinct = true,
            4 => select.op = p::SetOperation::SetopUnion as i32,
            _ => select.limit_option = p::LimitOption::WithTies as i32,
        }
        assert!(
            pg_parser::deparse(&tree).is_err(),
            "invalid mutation {mutation} accepted"
        );
    }
}

#[test]
fn nested_dml_ctes_roundtrip() {
    for sql in [
        "WITH q AS (INSERT INTO t(a) VALUES (1) RETURNING a) SELECT * FROM q",
        "WITH q AS (UPDATE t SET a = 2 WHERE a = 1 RETURNING a) SELECT * FROM q",
        "WITH q AS (DELETE FROM t WHERE a = 1 RETURNING a) SELECT * FROM q",
        "WITH q AS (MERGE INTO t USING u ON t.id = u.id WHEN MATCHED THEN DELETE RETURNING t.id) SELECT * FROM q",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn malformed_select_helper_flags_fail_closed() {
    let sample = pg_query::parse("SELECT 1").expect("fixture");
    let converted: p::ParseResult = from_oracle(&sample.protobuf);
    let value = match converted.stmts[0]
        .stmt
        .as_deref()
        .and_then(|n| n.node.as_ref())
    {
        Some(N::SelectStmt(s)) => s.target_list[0].clone(),
        _ => panic!("SELECT fixture"),
    };
    let cases = vec![
        N::WindowDef(Box::new(p::WindowDef {
            frame_options: 0x40000,
            ..Default::default()
        })),
        N::WindowDef(Box::new(p::WindowDef {
            frame_options: 1 | 2 | 4 | 0x20 | 0x400,
            ..Default::default()
        })),
        N::WindowDef(Box::new(p::WindowDef {
            frame_options: 1 | 4 | 0x80 | 0x400,
            ..Default::default()
        })),
        N::SortBy(Box::new(p::SortBy {
            node: Some(Box::new(value)),
            sortby_dir: 999,
            sortby_nulls: 1,
            ..Default::default()
        })),
        N::LockingClause(p::LockingClause {
            strength: 999,
            wait_policy: 1,
            ..Default::default()
        }),
        N::LockingClause(p::LockingClause {
            strength: 5,
            wait_policy: 999,
            ..Default::default()
        }),
        N::GroupingSet(p::GroupingSet {
            kind: 999,
            ..Default::default()
        }),
        N::Alias(p::Alias::default()),
    ];
    for node in cases {
        assert!(
            p::Node { node: Some(node) }.deparse().is_err(),
            "invalid helper flags accepted"
        );
    }
}

#[test]
fn wrong_select_child_kinds_fail_closed() {
    let original = pg_query::parse("SELECT 1").expect("fixture");
    for field in 0..6 {
        let mut tree: p::ParseResult = from_oracle(&original.protobuf);
        let Some(N::SelectStmt(select)) = tree.stmts[0]
            .stmt
            .as_deref_mut()
            .and_then(|n| n.node.as_mut())
        else {
            panic!("select fixture");
        };
        let wrong = select.target_list[0].clone();
        match field {
            0 => select.from_clause.push(wrong),
            1 => select.sort_clause.push(wrong),
            2 => select.locking_clause.push(wrong),
            3 => select.where_clause = Some(Box::new(wrong)),
            4 => select.having_clause = Some(Box::new(wrong)),
            _ => {
                select.with_clause = Some(p::WithClause {
                    ctes: vec![wrong],
                    ..Default::default()
                })
            }
        }
        assert!(
            pg_parser::deparse(&tree).is_err(),
            "wrong SELECT child kind {field} accepted"
        );
    }
}

#[test]
fn from_accepts_sql_syntax_functions() {
    for sql in [
        "SELECT * FROM SUBSTRING('hello' FROM 2 FOR 3)",
        "SELECT * FROM TRIM(BOTH 'x' FROM 'xax')",
        "SELECT * FROM OVERLAY('abc' PLACING 'x' FROM 2)",
        "SELECT * FROM EXTRACT(year FROM timestamp '2020-01-01')",
        "SELECT * FROM NORMALIZE('a', NFC)",
        "SELECT * FROM POSITION('a' IN 'ba')",
        "SELECT * FROM COLLATION FOR ('a')",
        "SELECT * FROM SYSTEM_USER",
        "SELECT * FROM XMLEXISTS('//a' PASSING '<a/>')",
        "SELECT * FROM ROWS FROM (SUBSTRING('hello' FROM 2 FOR 3))",
    ] {
        deparse_roundtrip(sql);
    }
}

#[test]
fn json_table_keeps_path_names_at_new_offsets() {
    for sql in [
        "SELECT*FROM JSON_TABLE('{}','$'AS root COLUMNS(x int, NESTED '$' AS child COLUMNS(y int)))j",
        "  SELECT * FROM JSON_TABLE('{}', '$'    AS root COLUMNS (NESTED PATH '$' AS     child COLUMNS (x int))) AS j",
        "SELECT 1::int, * FROM JSON_TABLE('{}', '$' AS root COLUMNS (x int)) j",
        "SELECT -a, * FROM JSON_TABLE('{}', '$' AS root COLUMNS (x int)) j",
        "WITH w AS (UPDATE t SET (a, b) = (SELECT x, y FROM JSON_TABLE('{}', '$' AS root COLUMNS (x int, y int)) j)) SELECT * FROM w",
    ] { deparse_roundtrip(sql); }
}

#[test]
fn json_table_subtree_drops_large_path_offset_without_padding() {
    use pg_query::{protobuf as oracle, NodeEnum};

    let original = pg_query::parse(
        "CREATE VIEW v AS SELECT * FROM JSON_TABLE('{}', '$' AS root COLUMNS (x int)) j",
    )
    .expect("view fixture");
    let mut tree = original.protobuf;
    let statement = tree.stmts.first_mut().expect("view statement");
    let Some(NodeEnum::ViewStmt(view)) = statement
        .stmt
        .as_deref_mut()
        .and_then(|node| node.node.as_mut())
    else {
        panic!("view node");
    };
    let mut query = view.query.take().expect("view query");
    let Some(NodeEnum::SelectStmt(select)) = query.node.as_mut() else {
        panic!("select node");
    };
    let Some(NodeEnum::JsonTable(table)) = select
        .from_clause
        .first_mut()
        .and_then(|node| node.node.as_mut())
    else {
        panic!("JSON_TABLE node");
    };
    table.pathspec.as_mut().expect("named path").name_location = 2_000_000;
    let expected = oracle::ParseResult {
        version: tree.version,
        stmts: vec![oracle::RawStmt {
            stmt: Some(query),
            ..Default::default()
        }],
    };

    let native: p::ParseResult = from_oracle(&expected);
    let rendered = native.deparse().expect("render extracted SELECT");
    assert!(rendered.len() < 128, "the subtree must not be padded");
    assert!(rendered.contains("'$' AS root"), "{rendered}");
    let reparsed = pg_query::parse(&rendered).expect("reparse extracted SELECT");
    compare_deparse_trees(&reparsed.protobuf, &expected).expect("only source positions differ");

    let renamed = pg_query::parse(&rendered.replace("AS root", "AS other"))
        .expect("changing the path name retains valid SQL");
    let error =
        compare_deparse_trees(&renamed.protobuf, &expected).expect_err("the path name is semantic");
    assert!(error.contains(".pathspec.name"), "{error}");
}
