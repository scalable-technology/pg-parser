//! The M4a-0 DDL foundation against the oracle: the statement router, and
//! the shared helpers proven end to end through the statements it builds
//! whole, `DISCARD`, `RESET` and the generic `SET` (`var_name`,
//! `var_list`, `var_value`, `NumericOnly`, `Sconst`, patch 01's `PARAM`).
//! The helpers that no built statement reaches yet (`RangeVar`,
//! `RoleSpec`, `DefElem` lists, function signatures) are unit-tested on
//! oracle dumps in crates/pg-parser/src/parser/ddl/tests.rs.

use std::fs;
use std::path::{Path, PathBuf};

use pg_parser_oracle::{check_parse_block, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// Both parsers accept `sql` with exactly equal trees, and pg-parser's tree
/// has `stmts` statements (so an empty tree cannot pass by accident).
fn assert_equal_tree(sql: &str, stmts: usize) {
    let d = diff_parse(sql);
    assert!(
        d.oracle_ok && d.pure_ok && d.matched,
        "{sql:?}: oracle_ok={} pure_ok={} matched={}: {:?}",
        d.oracle_ok,
        d.pure_ok,
        d.matched,
        d.detail
    );
    let tree = pg_parser::parse(sql).expect("pg_parser accepted above");
    assert_eq!(tree.protobuf.stmts.len(), stmts, "{sql:?}");
}

/// The oracle rejects `sql`, and pg-parser rejects it as a syntax error
/// (not Unsupported, which a missing grammar would also give).
fn assert_both_reject(sql: &str) {
    let oracle = pg_query::parse(sql);
    assert!(
        matches!(oracle, Err(pg_query::Error::Parse(_))),
        "{sql:?}: oracle must reject: {oracle:?}"
    );
    let pure = pg_parser::parse(sql);
    assert!(
        matches!(pure, Err(pg_parser::Error::Syntax { .. })),
        "{sql:?}: pg_parser must be Syntax: {pure:?}"
    );
}

/// corpus/sql/m4a/foundation.sql parsed as ONE input, so every statement's
/// `stmt_location` and `stmt_len` is compared, and unit by unit as
/// `check --mode parse` does: every unit equal, none Unsupported.
#[test]
fn foundation_corpus_is_equal() {
    let path = corpus("sql/m4a/foundation.sql");
    let sql = fs::read_to_string(&path).expect("read foundation.sql");
    let oracle = pg_query::parse(&sql).expect("oracle accepts foundation.sql");
    assert_eq!(oracle.protobuf.stmts.len(), 65, "foundation.sql statements");
    assert_equal_tree(&sql, 65);
    let outcomes = check_parse_block(&sql);
    assert_eq!(outcomes.len(), 65);
    for (i, outcome) in outcomes.iter().enumerate() {
        assert_eq!(outcome, &Outcome::Equal, "unit {i}");
    }
}

/// SET, RESET and DISCARD forms beside the corpus: the keyword-named
/// variables LALR(1) reads as a `var_name` before `TO`, `=`, `.` or
/// `FROM`, every `var_value` class, and several statements in one input.
#[test]
fn set_reset_discard_trees_match_the_oracle() {
    for (sql, stmts) in [
        ("SET a TO 1; RESET a; DISCARD ALL", 3),
        ("SET a TO 'x';SET b TO 1", 2),
        ("  set LOCAL x.y = on ; reset ALL", 2),
        (
            "SET a TO 1, 'two', three, -4.5, $5, true, false, on, off",
            1,
        ),
        (
            "SET a TO int, interval, json, trim, coalesce, authorization",
            1,
        ),
        ("SET a TO \"none\", none, \"PUBLIC\", public, \"\"\"q\"", 1),
        ("SET a TO E'\\n', U&'\\0041'", 1),
        ("SET LOCAL role = 1", 1),
        ("SET SESSION time FROM CURRENT", 1),
        ("SET time.zone TO 1", 1),
        ("SET a TO 0x7FFFFFFF, 0x80000000, -0x80000000", 1),
        ("SET a TO 1e-5, -1E+5, +.5", 1),
        ("RESET transaction_isolation", 1),
        ("RESET \"TIME\"", 1),
        ("DISCARD SEQUENCES; DISCARD TEMP;", 2),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// The negatives under corpus/negative/m4a/: PostgreSQL rejects each one,
/// and pg-parser rejects each with a syntax error.
#[test]
fn foundation_negatives_are_syntax_errors_in_both() {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("negative/m4a"))
        .expect("read negative/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    assert!(files.len() >= 40, "found {}", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// More rejections inside the built statements, in several statements
/// and after one that parses (the error must not depend on position).
#[test]
fn set_reset_discard_negatives_are_syntax_errors() {
    for sql in [
        "SET a TO 1; SET b TO",
        "DISCARD ALL; DISCARD",
        "SET a TO 1 1; SET b TO 1",
        "RESET a b",
        "SET a TO -",
        "SET a TO +",
        "SET a TO -'x'",
        "SET a TO -$1",
        "SET a TO 1 AND",
        "SET \"\" TO 1",
        "SET a TO U&'\\0000'",
        "SET a = DEFAULT 1",
        "SET a TO DEFAULT DEFAULT",
        "SET a FROM CURRENT_USER",
        "RESET TIME ZONE x",
        "RESET SESSION AUTHORIZATION x",
        "RESET ALL ALL",
        "DISCARD TEMP;;DISCARD x",
    ] {
        assert_both_reject(sql);
    }
}

/// Every family the router knows is Unsupported at its statement's first
/// token until its slice is built, and so is everything the router does
/// not route (Wave 2). Each input is valid PostgreSQL, so Unsupported is
/// the only correct rejection; never Ok, never Syntax.
#[test]
fn unbuilt_statements_are_unsupported_at_the_first_token() {
    for sql in [
        // utility
        "SHOW a",
        "BEGIN",
        "COMMIT",
        "TRUNCATE a",
        "COMMENT ON TABLE a IS 'x'",
        "LISTEN a",
        "CALL f()",
        "ALTER SYSTEM SET a = 1",
        "PREPARE TRANSACTION 'x'",
        // security
        "GRANT SELECT ON a TO b",
        "REVOKE a FROM b",
        "CREATE ROLE a",
        "ALTER ROLE a SET b TO 1",
        "DROP ROLE a",
        "CREATE POLICY p ON t USING (true)",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO a",
        "SECURITY LABEL ON TABLE a IS 'x'",
        "REASSIGN OWNED BY a TO b",
        "DROP OWNED BY a",
        "CREATE USER MAPPING FOR a SERVER s",
        // schema_obj
        "CREATE SCHEMA a",
        "CREATE UNIQUE INDEX i ON t (a)",
        "CREATE TEMP SEQUENCE s",
        "CREATE TYPE t AS ENUM ('a')",
        "DROP TABLE a",
        "DROP VIEW v",
        "ALTER VIEW v RENAME TO w",
        "CREATE FOREIGN DATA WRAPPER w",
        "IMPORT FOREIGN SCHEMA s FROM SERVER v INTO t",
        "REFRESH MATERIALIZED VIEW v",
        // table
        "CREATE TABLE t (a int)",
        "CREATE TEMP TABLE t (a int)",
        "CREATE GLOBAL TEMPORARY TABLE t (a int)",
        "CREATE UNLOGGED TABLE t (a int)",
        "CREATE FOREIGN TABLE t (a int) SERVER s",
        "ALTER TABLE t ADD COLUMN a int",
        // routine
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE OR REPLACE PROCEDURE p() LANGUAGE sql AS ''",
        "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON a FOR EACH ROW EXECUTE FUNCTION f()",
        "DROP FUNCTION f(int)",
        "ALTER FUNCTION f() OWNER TO a",
        "CREATE CAST (int AS text) WITH INOUT",
        // Wave 2: not routed
        "CREATE VIEW v AS SELECT 1",
        "CREATE OR REPLACE VIEW v AS SELECT 1",
        "CREATE MATERIALIZED VIEW v AS SELECT 1",
        "CREATE TEMP VIEW v AS SELECT 1",
        "EXPLAIN SELECT 1",
        "COPY t FROM STDIN",
        "PREPARE p AS SELECT 1",
        "EXECUTE p",
        "VALUES (1)",
        "WITH a AS (SELECT 1) SELECT 1",
        "INSERT INTO t VALUES (1)",
        "UPDATE t SET a = 1",
        "DELETE FROM t",
        "(SELECT 1)",
    ] {
        let oracle = pg_query::parse(sql);
        assert!(oracle.is_ok(), "{sql:?}: the oracle accepts it: {oracle:?}");
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(pure, Err(pg_parser::Error::Unsupported { offset: 0, .. })),
            "{sql:?}: must be Unsupported at byte 0: {pure:?}"
        );
    }
}

/// The special SET forms are the utility slice's: Unsupported at their
/// first keyword (after `SET [LOCAL|SESSION]`), never Ok or Syntax.
#[test]
fn special_set_forms_are_unsupported() {
    for (sql, offset) in [
        ("SET TIME ZONE 'UTC'", 4),
        ("SET LOCAL TIME ZONE DEFAULT", 10),
        ("SET SCHEMA 'a'", 4),
        ("SET NAMES 'utf8'", 4),
        ("SET ROLE a", 4),
        ("SET SESSION AUTHORIZATION a", 4),
        ("SET SESSION SESSION AUTHORIZATION DEFAULT", 12),
        ("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY", 4),
        ("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE", 4),
        ("SET XML OPTION DOCUMENT", 4),
        ("SET TRANSACTION SNAPSHOT 'x'", 4),
        ("SET LOCAL ROLE $1", 10),
    ] {
        assert!(pg_query::parse(sql).is_ok(), "{sql:?}");
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(&pure, Err(pg_parser::Error::Unsupported { offset: o, .. }) if *o == offset),
            "{sql:?}: must be Unsupported at byte {offset}: {pure:?}"
        );
    }
}
