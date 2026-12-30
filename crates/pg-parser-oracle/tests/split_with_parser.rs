//! Differential parity tests for `pg_parser::split_with_parser` against
//! `pg_query::split_with_parser` (PostgreSQL 17.4 / libpg_query 6.1.1).

#[test]
fn split_with_parser_matches_oracle_exact_slices() {
    for sql in [
        "",
        "   -- comment only\n",
        ";;;",
        "SELECT 1",
        "SELECT 1;",
        "SELECT 1; SELECT 2;",
        "  /* head */ SELECT 1; /* mid */ SELECT 2 /* tail */ ",
        "; SELECT 1; ; INSERT INTO t VALUES ('a;b'); UPDATE t SET x = $q$;$q$; DELETE FROM t;",
        "CREATE TABLE t (a int); CREATE POLICY p ON t USING (a > 0); GRANT SELECT ON t TO r;",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END; $$; SELECT 1",
        "WITH a AS (SELECT 1) SELECT * FROM a; SELECT 'é;ü';",
    ] {
        let oracle = pg_query::split_with_parser(sql)
            .unwrap_or_else(|e| panic!("oracle rejected {sql:?}: {e}"));
        let pure = pg_parser::split_with_parser(sql)
            .unwrap_or_else(|e| panic!("pg_parser rejected {sql:?}: {e}"));
        assert_eq!(pure, oracle, "slice mismatch for {sql:?}");
    }
}

#[test]
fn split_with_parser_rejects_invalid_and_hostile_inputs() {
    for sql in [
        "SELECT 1; SELECT FROM;",
        "SELEC 2;",
        "SELECT 'unterminated",
        "SELECT 1\0; SELECT 2",
        "SELECT (1; SELECT 2)",
    ] {
        assert!(
            pg_query::split_with_parser(sql).is_err(),
            "oracle must reject {sql:?}"
        );
        assert!(
            pg_parser::split_with_parser(sql).is_err(),
            "pg_parser must reject {sql:?}"
        );
    }
}

/// The slices `split_with_parser` cuts from `parse`'s `RawStmt` list.
fn slices_of_parse(sql: &str) -> Result<Vec<&str>, pg_parser::Error> {
    let tree = pg_parser::parse(sql)?.protobuf;
    Ok(tree
        .stmts
        .iter()
        .map(|raw| {
            let start = usize::try_from(raw.stmt_location).expect("stmt_location");
            let end = match raw.stmt_len {
                0 => sql.len(),
                len => start + usize::try_from(len).expect("stmt_len"),
            };
            &sql[start..end]
        })
        .collect())
}

fn sql_files(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read corpus dir") {
        let path = entry.expect("corpus entry").path();
        if path.is_dir() {
            sql_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "sql") {
            files.push(path);
        }
    }
}

/// `split_with_parser` parses one statement at a time and drops each tree as
/// soon as it is built. Its slices, and its error, must be exactly those of
/// the whole `RawStmt` list that `parse` returns. Where it accepts, the
/// oracle must accept with the same slices. The repository corpus is mostly
/// `corpus/negative`, so most inputs compare errors.
#[test]
fn split_with_parser_streams_exactly_what_parse_returns() {
    let deep = format!(
        "SELECT 1; SELECT {}1{}; SELECT 2",
        "(".repeat(300),
        ")".repeat(300)
    );
    let mut inputs: Vec<String> = [
        "SELECT 1;;SELECT 2",
        " SELECT 1 ; ; ",
        "; ;",
        "SELECT 1 -- tail",
        "SELECT 1; /* only a comment */",
        "SELECT 1; SELECT (",
        "SELECT 1; SELECT 2; SELECT 'x",
        "SELECT U&'d\\0061t\\+000061' UESCAPE '!' /* c */; SELECT U&\"x\" -- c\n ; SELECT 3",
        "SELECT U&'x' /* c */ UESCAPE '!'",
        "SELECT U&'x' UESCAPE /* c */ '!'",
        "SELECT 1 NOT /* c */ IN (1); SELECT 2",
        "/* a */ SELECT /* b */ 1 /* c */ ; /* d */ SELECT 2 /* e */",
    ]
    .iter()
    .map(|sql| (*sql).to_owned())
    .collect();
    inputs.push(deep);
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let mut files = Vec::new();
    sql_files(&corpus, &mut files);
    files.sort();
    assert!(files.len() > 1000, "corpus has {} files", files.len());
    inputs.extend(
        files
            .iter()
            .filter_map(|path| std::fs::read_to_string(path).ok()),
    );
    let (mut accepted, mut rejected) = (0, 0);
    for sql in &inputs {
        let streamed = pg_parser::split_with_parser(sql);
        assert_eq!(streamed, slices_of_parse(sql), "split vs parse for {sql:?}");
        if let Ok(pure) = streamed {
            accepted += 1;
            let oracle = pg_query::split_with_parser(sql)
                .unwrap_or_else(|e| panic!("oracle rejected accepted {sql:?}: {e}"));
            assert_eq!(pure, oracle, "slice mismatch for {sql:?}");
        } else {
            rejected += 1;
        }
    }
    assert!(
        accepted > 80 && rejected > 1000,
        "{accepted} accepted, {rejected} rejected"
    );
}
