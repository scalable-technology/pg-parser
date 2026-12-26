//! M4a-3, the catalog object statements (parser/ddl/schema_obj.rs and its
//! schema_obj_*.rs modules, parser/ddl/seqopt.rs) against the oracle:
//! - corpus/sql/m4a/schema_obj.sql parses to the oracle's trees, as one
//!   input and unit by unit;
//! - every corpus/negative/m4a/schema_obj_*.sql is rejected by both, by
//!   pg-parser as a syntax error;
//! - the valid forms not built yet are Unsupported, never Ok or Syntax;
//! - a mutation sweep of every corpus statement (truncations, deletions,
//!   duplications, swaps, and completed prefixes) has no mismatch, no
//!   fail-open and no oracle error.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use pg_parser::protobuf::Token as PgToken;
use pg_parser_oracle::{check_parse_block, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// The valid corpus of this slice: corpus/sql/m4a/schema_obj*.sql.
fn corpus_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("sql/m4a"))
        .expect("read sql/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("schema_obj") && n.ends_with(".sql"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no schema_obj corpus");
    files
}

/// Both parsers accept `sql` with exactly equal trees, and pg-parser's tree
/// has `stmts` statements.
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

/// The oracle rejects `sql`, and pg-parser rejects it as a syntax error.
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

/// Each corpus file as ONE input (so `stmt_location` and `stmt_len` are
/// compared), and unit by unit: all equal, none Unsupported.
#[test]
fn schema_obj_corpus_is_equal() {
    let mut total = 0;
    for path in corpus_files() {
        let sql = fs::read_to_string(&path).expect("read corpus");
        let oracle = pg_query::parse(&sql).expect("oracle accepts the corpus");
        let n = oracle.protobuf.stmts.len();
        assert!(n > 0, "{}", path.display());
        assert_equal_tree(&sql, n);
        let outcomes = check_parse_block(&sql);
        assert_eq!(outcomes.len(), n, "{}", path.display());
        for (i, outcome) in outcomes.iter().enumerate() {
            assert_eq!(outcome, &Outcome::Equal, "{} unit {i}", path.display());
        }
        total += n;
    }
    assert_eq!(total, 164, "schema_obj corpus statements");
}

/// corpus/negative/m4a/schema_obj_*.sql: one invalid statement each.
#[test]
fn schema_obj_negatives_are_syntax_errors_in_both() {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("negative/m4a"))
        .expect("read negative/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("schema_obj_") && n.ends_with(".sql"))
        })
        .collect();
    files.sort();
    assert!(files.len() >= 67, "found {}", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// Several statements in one input, and forms beside the corpus.
#[test]
fn schema_obj_trees_match_the_oracle() {
    for (sql, stmts) in [
        ("CREATE SCHEMA a; DROP SCHEMA a; CREATE SEQUENCE s", 3),
        ("  create index i on t (a) ;  drop index i ;", 2),
        ("CREATE SEQUENCE s START 1;ALTER SEQUENCE s RESTART", 2),
        ("DROP TYPE a, b; DROP DOMAIN c CASCADE;", 2),
        (
            "CREATE INDEX ON t (f(a ORDER BY b), g(DISTINCT a), h(*))",
            1,
        ),
        (
            "CREATE INDEX ON t (extract(year from a), substring(a, 1))",
            1,
        ),
        ("CREATE INDEX ON t ((a::int), (a[1]), (- a))", 1),
        (
            "CREATE INDEX ON t (a) WHERE a IN (1, 2) OR b BETWEEN 1 AND 2",
            1,
        ),
        ("CREATE TYPE a AS ENUM (U&'\\0041', $$b$$)", 1),
        ("ALTER TYPE a ADD VALUE $$x$$ BEFORE E'y'", 1),
        (
            "CREATE SEQUENCE s MINVALUE -2147483648 MAXVALUE 2147483647",
            1,
        ),
        // `ALTER SEQUENCE ... alter_table_cmds`: an `AlterTableStmt` of
        // `OBJECT_SEQUENCE`, from the table slice's command reader.
        (
            "ALTER SEQUENCE s OWNER TO r; ALTER SEQUENCE t SET LOGGED",
            2,
        ),
        ("ALTER SEQUENCE IF EXISTS s NO FORCE ROW LEVEL SECURITY", 1),
        (
            "ALTER SEQUENCE s DROP COLUMN a CASCADE, VALIDATE CONSTRAINT c",
            1,
        ),
        (
            "ALTER SEQUENCE s DISABLE TRIGGER ALL, ENABLE REPLICA RULE r",
            1,
        ),
        (
            "ALTER SEQUENCE s ALTER a TYPE int USING a + 1, SET WITHOUT CLUSTER",
            1,
        ),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// Valid PostgreSQL that this slice does not build: Unsupported (never Ok,
/// never Syntax), at the byte named.
#[test]
fn unbuilt_schema_obj_forms_are_unsupported() {
    for (sql, offset) in [
        ("CREATE SCHEMA a CREATE TABLE t (a int)", 16),
        ("CREATE SCHEMA a GRANT SELECT ON t TO r", 16),
        ("CREATE DOMAIN d int UNIQUE", 20),
        // The shared b_expr reader rejects these ends (reported): Unsupported.
        ("CREATE DOMAIN d int DEFAULT 1", 20),
        ("CREATE DOMAIN d int DEFAULT 'x' COLLATE \"C\"", 20),
        ("CREATE DOMAIN d AS int CONSTRAINT c PRIMARY KEY", 36),
        ("CREATE DOMAIN d int NOT NULL REFERENCES t", 29),
        ("ALTER TYPE a ADD ATTRIBUTE x int", 13),
        ("ALTER TYPE a SET (receive = none)", 13),
        ("ALTER DOMAIN d SET NOT NULL", 15),
        ("ALTER EXTENSION a ADD TABLE t", 18),
        ("ALTER STATISTICS IF EXISTS s SET STATISTICS 1", 17),
        ("ALTER COLLATION c REFRESH VERSION", 18),
        ("ALTER SERVER s OPTIONS (a 'b')", 15),
        ("CREATE FOREIGN DATA WRAPPER w", 0),
        ("CREATE TABLESPACE t LOCATION 'x'", 0),
        ("IMPORT FOREIGN SCHEMA s FROM SERVER v INTO t", 0),
        ("ALTER TYPE a ALTER ATTRIBUTE x TYPE int", 13),
    ] {
        assert!(
            pg_query::parse(sql).is_ok(),
            "{sql:?}: the oracle accepts it"
        );
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(&pure, Err(pg_parser::Error::Unsupported { offset: o, .. }) if *o == offset),
            "{sql:?}: must be Unsupported at byte {offset}: {pure:?}"
        );
    }
}

// ---- the mutation sweep ----------------------------------------------------

/// The text of each token of `stmt` (comments dropped), by pg-parser's
/// scanner (exact parity with the oracle's, `scan` mode).
fn token_texts(stmt: &str) -> Vec<&str> {
    let scanned = pg_parser::scan(stmt).expect("a corpus statement scans");
    scanned
        .tokens
        .iter()
        .filter(|t| !matches!(t.token(), PgToken::SqlComment | PgToken::CComment))
        .map(|t| &stmt[t.start as usize..t.end as usize])
        .collect()
}

/// What may follow a prefix: a sweep of prefixes alone cannot see a false
/// accept, so each prefix is also completed with these.
const COMPLETIONS: [&str; 10] = [",", ")", "(", "x", "1", "'s'", "a.b", ";", "x)", "NOT"];

/// Every mutation of the statement with tokens `toks`.
fn mutations(toks: &[&str], out: &mut BTreeSet<String>) {
    let join = |parts: &[&str]| parts.join(" ");
    for end in 1..=toks.len() {
        let prefix = join(&toks[..end]);
        for completion in COMPLETIONS {
            out.insert(format!("{prefix} {completion}"));
        }
        out.insert(prefix);
    }
    for i in 0..toks.len() {
        let mut deleted = toks.to_vec();
        deleted.remove(i);
        out.insert(join(&deleted));
        let mut doubled = toks.to_vec();
        doubled.insert(i, toks[i]);
        out.insert(join(&doubled));
        if i + 1 < toks.len() {
            let mut swapped = toks.to_vec();
            swapped.swap(i, i + 1);
            out.insert(join(&swapped));
        }
    }
}

#[derive(Default, Debug)]
struct Buckets {
    equal: usize,
    unsupported: usize,
    depth: usize,
    mismatch: Vec<String>,
    fail_open: Vec<String>,
    oracle_error: Vec<String>,
}

/// Every mutation of every corpus statement, classified as `check --mode
/// parse` does: zero mismatch, zero fail-open, zero oracle error
/// (Unsupported and depth are allowed). Prints the bucket counts.
#[test]
fn schema_obj_mutation_sweep_has_no_mismatch_or_fail_open() {
    let mut cases = BTreeSet::new();
    for path in corpus_files() {
        let sql = fs::read_to_string(&path).expect("read corpus");
        for stmt in pg_query::split_with_parser(&sql).expect("the corpus splits") {
            let toks = token_texts(stmt);
            mutations(&toks, &mut cases);
        }
    }
    let mut b = Buckets::default();
    for case in &cases {
        for outcome in check_parse_block(case) {
            match outcome {
                Outcome::Equal => b.equal += 1,
                Outcome::Unsupported => b.unsupported += 1,
                Outcome::Depth => b.depth += 1,
                Outcome::Mismatch(d) => b.mismatch.push(format!("{case:?}: {d}")),
                Outcome::FailOpen(d) => b.fail_open.push(format!("{case:?}: {d}")),
                Outcome::OracleError(d) => b.oracle_error.push(format!("{case:?}: {d}")),
            }
        }
    }
    println!(
        "schema_obj sweep: cases={} equal={} unsupported={} depth={} mismatch={} fail-open={} oracle-error={}",
        cases.len(),
        b.equal,
        b.unsupported,
        b.depth,
        b.mismatch.len(),
        b.fail_open.len(),
        b.oracle_error.len()
    );
    for line in b
        .mismatch
        .iter()
        .chain(&b.fail_open)
        .chain(&b.oracle_error)
        .take(40)
    {
        println!("  {line}");
    }
    assert!(
        cases.len() > 10_000,
        "the sweep is too small: {}",
        cases.len()
    );
    assert!(b.mismatch.is_empty(), "{} mismatches", b.mismatch.len());
    assert!(b.fail_open.is_empty(), "{} fail-opens", b.fail_open.len());
    assert!(
        b.oracle_error.is_empty(),
        "{} oracle errors",
        b.oracle_error.len()
    );
}
