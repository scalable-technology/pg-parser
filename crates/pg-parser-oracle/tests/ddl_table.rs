//! M4a-4, the table statements, against the oracle: `CREATE TABLE`,
//! `CREATE FOREIGN TABLE`, `ALTER TABLE` / `FOREIGN TABLE` / `INDEX` /
//! `VIEW` / `MATERIALIZED VIEW` and the `RenameStmt`,
//! `AlterObjectSchemaStmt` and `AlterObjectDependsStmt` forms of them
//! (crates/pg-parser/src/parser/ddl/table.rs and its `table_*.rs`).
//!
//! - the corpus files corpus/sql/m4a/table*.sql: every unit equal, each
//!   file also as one input (so `stmt_location` and `stmt_len` count);
//! - the negatives corpus/negative/m4a/table_*.sql: both reject;
//! - the shapes left Unsupported (fail closed): never `Ok`, never Syntax;
//! - a mutation sweep over every corpus statement: each truncation at a
//!   token boundary (and each completed with a few tokens, since a sweep
//!   of prefixes alone cannot see a false accept), each single-token
//!   deletion, duplication, adjacent swap, replacement and insertion;
//!   and a sweep that puts each keyword of this grammar in place of
//!   every token. All classified: zero mismatch, fail-open and
//!   oracle-error.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use pg_parser_oracle::{check_parse_block, classify, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// The corpus files of this slice.
const FILES: [&str; 3] = [
    "sql/m4a/table_create.sql",
    "sql/m4a/table_constraints.sql",
    "sql/m4a/table_alter.sql",
];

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

/// The statements of `rel`, as the oracle splits them.
fn units(rel: &str) -> Vec<String> {
    let sql = fs::read_to_string(corpus(rel)).expect("read corpus file");
    pg_query::split_with_parser(&sql)
        .expect("the oracle splits the corpus file")
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect()
}

/// Each corpus file parsed as ONE input (every `stmt_location` and
/// `stmt_len`), and unit by unit as `check --mode parse` does: every unit
/// equal, none Unsupported.
#[test]
fn table_corpus_is_equal() {
    let mut total = 0;
    for rel in FILES {
        let sql = fs::read_to_string(corpus(rel)).expect("read corpus file");
        let oracle = pg_query::parse(&sql).expect("oracle accepts the corpus file");
        let stmts = oracle.protobuf.stmts.len();
        assert!(stmts >= 38, "{rel}: {stmts} statements");
        assert_equal_tree(&sql, stmts);
        let outcomes = check_parse_block(&sql);
        assert_eq!(outcomes.len(), stmts, "{rel}");
        for (i, outcome) in outcomes.iter().enumerate() {
            assert_eq!(outcome, &Outcome::Equal, "{rel} unit {i}");
        }
        total += stmts;
    }
    assert!(total >= 190, "{total} statements");
}

/// Forms beside the corpus: names that are keywords, several statements
/// in one input, comments, the end of input right after an expression or
/// a `DEFAULT` (no `;`), and every security-relevant `ROW LEVEL SECURITY`
/// subtype in each position of a command list.
#[test]
fn table_trees_match_the_oracle() {
    for (sql, stmts) in [
        ("ALTER TABLE t ADD a int DEFAULT 1", 1),
        ("ALTER TABLE t ADD a text DEFAULT 'x' COLLATE \"C\"", 1),
        (
            "ALTER TABLE t ADD a text DEFAULT 'x' COLLATE \"C\" NOT NULL",
            1,
        ),
        (
            "ALTER TABLE t ADD a text DEFAULT U&'\\0041' COLLATE \"C\"",
            1,
        ),
        ("ALTER TABLE t ADD a int DEFAULT f(U&'\\0041', 'b') + 1", 1),
        ("ALTER TABLE t ALTER a SET DEFAULT 1", 1),
        ("ALTER TABLE t ALTER a TYPE int USING a", 1),
        (
            "CREATE TABLE t (a int DEFAULT 1); ALTER TABLE t ADD b int DEFAULT 2",
            2,
        ),
        ("CREATE TABLE t (a int DEFAULT 1 /* c */ COLLATE \"C\")", 1),
        (
            "CREATE TABLE t (a text DEFAULT ('x' COLLATE \"C\") COLLATE \"D\")",
            1,
        ),
        (
            "CREATE TABLE t (a text DEFAULT lower('x' COLLATE \"C\"))",
            1,
        ),
        (
            "CREATE TABLE t (a int DEFAULT 1 + (2) COLLATE \"C\" NULL)",
            1,
        ),
        ("CREATE TABLE t (a int DEFAULT - 1 COLLATE \"C\")", 1),
        ("CREATE TABLE t (a int DEFAULT 1 -- c\n)", 1),
        (
            "ALTER TABLE t ENABLE ROW LEVEL SECURITY, ADD a int, FORCE ROW LEVEL SECURITY",
            1,
        ),
        (
            "ALTER TABLE t NO FORCE ROW LEVEL SECURITY, NO INHERIT p, DISABLE ROW LEVEL SECURITY",
            1,
        ),
        ("ALTER TABLE t ADD CHECK (a) NO INHERIT, NO INHERIT p", 1),
        ("CREATE TABLE \"select\" (\"from\" int, \"where\" text)", 1),
        (
            "CREATE TABLE t (if int, of int, partition int, inherits int)",
            1,
        ),
        ("CREATE TABLE t (a int) PARTITION BY RANGE (a, b)", 1),
        ("CREATE TABLE t (a int) PARTITION BY LIST ((a::text))", 1),
        ("ALTER TABLE t DROP if exists if", 1),
        ("ALTER TABLE t RENAME if TO exists", 1),
        ("CREATE TABLE t (a int, CONSTRAINT exclude CHECK (true))", 1),
        (
            "CREATE TABLE t (a int DEFAULT 1 OPERATOR(pg_catalog.+) 2)",
            1,
        ),
        ("CREATE TABLE t (a xml DEFAULT 'x' IS DOCUMENT)", 1),
        (
            "CREATE TABLE t (a int DEFAULT 1 IS NOT DISTINCT FROM 2 NOT NULL)",
            1,
        ),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// The negatives under corpus/negative/m4a/table_*.sql: PostgreSQL
/// rejects each one, and pg-parser rejects each with a syntax error.
#[test]
fn table_negatives_are_syntax_errors_in_both() {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("negative/m4a"))
        .expect("read negative/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "sql")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("table_"))
        })
        .collect();
    files.sort();
    assert!(files.len() >= 40, "found {}", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// What the slice leaves Unsupported is valid PostgreSQL: Unsupported is
/// the only correct rejection, never Ok, never Syntax. The sequence
/// options wait on parser/ddl/seqopt.rs (the schema_obj slice): after the
/// merge these must become equal trees (the integrator re-checks them).
#[test]
fn unbuilt_table_shapes_are_unsupported() {
    for sql in [
        // CREATE TABLE ... AS / EXECUTE: Wave 2.
        "CREATE TABLE t AS SELECT 1",
        "CREATE TABLE t (a, b) AS SELECT 1, 2",
        "CREATE TABLE t (a) WITH (fillfactor = 1) AS SELECT 1",
        "CREATE TEMP TABLE t ON COMMIT DROP AS SELECT 1",
        "CREATE TABLE IF NOT EXISTS t USING heap AS SELECT 1",
        "CREATE TABLE t TABLESPACE x AS SELECT 1",
        "CREATE TABLE t AS EXECUTE p",
        // EXCLUDE constraints.
        "CREATE TABLE t (a int, EXCLUDE USING gist (a WITH =))",
        "CREATE TABLE t (EXCLUDE (a WITH =))",
        "ALTER TABLE t ADD EXCLUDE USING gist (a WITH &&)",
        "ALTER TABLE t ADD CONSTRAINT x EXCLUDE (a WITH =)",
        // A function call as a partition key.
        "CREATE TABLE t (a text) PARTITION BY LIST (lower(a))",
        "CREATE TABLE t (a text) PARTITION BY LIST (s.f(a))",
        "CREATE TABLE t (a text) PARTITION BY RANGE (left(a, 1))",
        // ALTER ... ALL IN TABLESPACE.
        "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE b",
        "ALTER INDEX ALL IN TABLESPACE a OWNED BY r SET TABLESPACE b NOWAIT",
        "ALTER MATERIALIZED VIEW ALL IN TABLESPACE a SET TABLESPACE b",
        // Sequence options (parser/ddl/seqopt.rs).
        "CREATE TABLE t (a int GENERATED ALWAYS AS IDENTITY (START WITH 10))",
        "CREATE TABLE t (a int GENERATED BY DEFAULT AS IDENTITY (INCREMENT BY 2 CACHE 5))",
        "ALTER TABLE t ALTER a ADD GENERATED ALWAYS AS IDENTITY (MINVALUE 1)",
        "ALTER TABLE t ALTER a SET INCREMENT BY 2",
        "ALTER TABLE t ALTER a SET GENERATED ALWAYS SET MAXVALUE 100",
        "ALTER TABLE t ALTER a RESTART SET CYCLE",
        "ALTER TABLE t ALTER a SET NO MINVALUE",
    ] {
        let oracle = pg_query::parse(sql);
        assert!(oracle.is_ok(), "{sql:?}: the oracle accepts it: {oracle:?}");
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(pure, Err(pg_parser::Error::Unsupported { .. })),
            "{sql:?}: must be Unsupported: {pure:?}"
        );
    }
}

/// tests/fixtures/ddl_table_probes.sql, one statement a line: hand-made
/// edge cases of every clause, most of them invalid (a missing or doubled
/// keyword, an expression form a `b_expr` lacks, a misplaced clause, an
/// action's error). Each is equal (both reject, or the same tree) or
/// Unsupported, never a mismatch or a fail-open; and nearly all are
/// decided (at most 10 Unsupported).
#[test]
fn hand_probes_are_equal_or_unsupported() {
    let text = include_str!("fixtures/ddl_table_probes.sql");
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 300, "{} probes", lines.len());
    let (mut equal, mut unsupported) = (0, 0);
    for sql in lines {
        let outcomes = check_parse_block(sql);
        for outcome in outcomes {
            match outcome {
                Outcome::Equal => equal += 1,
                Outcome::Unsupported => unsupported += 1,
                other => panic!("{sql:?}: {other:?}"),
            }
        }
    }
    println!("probes: equal={equal} unsupported={unsupported}");
    assert!(unsupported <= 10, "{unsupported} Unsupported probes");
}

/// The byte spans of `sql`'s tokens, from the oracle's scanner (comments
/// included, so a mutation never splits one).
fn token_spans(sql: &str) -> Vec<(usize, usize)> {
    let scan = pg_query::scan(sql).expect("the oracle scans the corpus statement");
    scan.tokens
        .iter()
        .filter_map(|t| {
            let start = usize::try_from(t.start).ok()?;
            let end = usize::try_from(t.end).ok()?;
            Some((start, end))
        })
        .collect()
}

/// What a truncation is completed with: tokens that end or continue a
/// list, an expression or a name.
const COMPLETIONS: [&str; 10] = [
    ")", ",", " x", " 1", " int)", "))", " x)", " (x)", " NULL", " DEFAULT",
];

/// What a token is replaced with, or inserted before it: list and
/// expression punctuation, and keywords that start or end the clauses of
/// these statements.
const SUBSTITUTES: [&str; 14] = [
    ",", ")", "(", "x", "1", "NOT", "NULL", "DEFAULT", "ON", "IF", "SET", "ONLY", "COLLATE", "AND",
];

/// Every mutant of `sql` (module docs): truncations, each completed,
/// single-token deletions, duplications and adjacent swaps, and each token
/// replaced by, or preceded by, each of [`SUBSTITUTES`].
fn mutants(sql: &str, out: &mut BTreeSet<String>) {
    let spans = token_spans(sql);
    let text = |a: usize, b: usize| sql.get(a..b).unwrap_or("");
    for (i, &(start, end)) in spans.iter().enumerate() {
        let prefix = text(0, end);
        out.insert(prefix.to_owned());
        for c in COMPLETIONS {
            out.insert(format!("{prefix}{c}"));
        }
        out.insert(format!("{}{}", text(0, start), text(end, sql.len())));
        out.insert(format!("{} {}", text(0, end), text(start, sql.len())));
        for sub in SUBSTITUTES {
            out.insert(format!("{} {sub} {}", text(0, start), text(end, sql.len())));
            out.insert(format!(
                "{} {sub} {}",
                text(0, start),
                text(start, sql.len())
            ));
        }
        if let Some(&(next_start, next_end)) = spans.get(i + 1) {
            out.insert(format!(
                "{}{}{}{}{}",
                text(0, start),
                text(next_start, next_end),
                text(end, next_start),
                text(start, end),
                text(next_end, sql.len())
            ));
        }
    }
}

/// The statements of the corpus files the sweeps mutate (up to 400
/// bytes, to keep the sweeps fast).
fn sweep_sources() -> Vec<String> {
    FILES
        .iter()
        .flat_map(|rel| units(rel))
        .filter(|unit| unit.len() <= 400)
        .collect()
}

/// The mutation sweep (module docs) over every statement of the corpus
/// files.
#[test]
fn mutation_sweep_finds_no_mismatch_or_fail_open() {
    let mut all = BTreeSet::new();
    for unit in sweep_sources() {
        mutants(&unit, &mut all);
    }
    run_sweep("mutation sweep", all, 100_000);
}

/// The keywords and tokens of these statements' grammar, each put in
/// place of every token of every corpus statement: a wrong keyword where
/// another is expected is where a hand-written parser accepts too much.
const KEYWORDS: [&str; 82] = [
    "ADD",
    "ALL",
    "ALTER",
    "ALWAYS",
    "AS",
    "ATTACH",
    "BY",
    "CASCADE",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "COMPRESSION",
    "CONCURRENTLY",
    "CONSTRAINT",
    "CREATE",
    "DATA",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DELETE",
    "DEPENDS",
    "DETACH",
    "DISABLE",
    "DROP",
    "ENABLE",
    "EXCLUDE",
    "EXISTS",
    "EXPRESSION",
    "FINALIZE",
    "FOR",
    "FORCE",
    "FOREIGN",
    "FROM",
    "FULL",
    "GENERATED",
    "IDENTITY",
    "IF",
    "IMMEDIATE",
    "IN",
    "INCLUDE",
    "INCLUDING",
    "INDEX",
    "INHERIT",
    "INHERITS",
    "INITIALLY",
    "KEY",
    "LEVEL",
    "LIKE",
    "MATCH",
    "NO",
    "NOT",
    "NULL",
    "OF",
    "ON",
    "ONLY",
    "OPTIONS",
    "OWNER",
    "PARTITION",
    "PRIMARY",
    "REFERENCES",
    "RENAME",
    "REPLICA",
    "RESET",
    "RESTART",
    "ROW",
    "SCHEMA",
    "SECURITY",
    "SET",
    "STORAGE",
    "STORED",
    "TABLE",
    "TEMP",
    "TO",
    "TYPE",
    "UNIQUE",
    "USING",
    "VALID",
    "VALUES",
    "WITH",
    "WITHOUT",
    "'s'",
];

/// Each token of each corpus statement replaced by each of [`KEYWORDS`].
#[test]
fn keyword_substitution_sweep_finds_no_mismatch_or_fail_open() {
    let mut all = BTreeSet::new();
    for unit in sweep_sources() {
        let spans = token_spans(&unit);
        for &(start, end) in &spans {
            let (before, after) = (
                unit.get(..start).unwrap_or(""),
                unit.get(end..).unwrap_or(""),
            );
            for k in KEYWORDS {
                all.insert(format!("{before}{k}{after}"));
            }
        }
    }
    run_sweep("keyword substitution sweep", all, 200_000);
}

/// Classify every mutant of `all` on worker threads with big stacks (the
/// comparison recurses), print the bucket counts, and fail on any
/// mismatch, fail-open or oracle-error. At least `min` mutants.
fn run_sweep(name: &str, all: BTreeSet<String>, min: usize) {
    let all: Vec<String> = all.into_iter().collect();
    assert!(all.len() > min, "{} mutants", all.len());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(4);
    let chunk = all.len().div_ceil(workers);
    let results: Vec<(BTreeMap<String, usize>, Vec<String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = all
            .chunks(chunk)
            .map(|part| {
                std::thread::Builder::new()
                    .stack_size(256 * 1024 * 1024)
                    .spawn_scoped(scope, move || sweep(part))
                    .expect("spawn sweep worker")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("sweep worker panicked"))
            .collect()
    });
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for (c, f) in results {
        for (k, v) in c {
            *counts.entry(k).or_default() += v;
        }
        failures.extend(f);
    }
    println!("{name}: {} mutants", all.len());
    for (bucket, n) in &counts {
        println!("  {bucket}: {n}");
    }
    for f in failures.iter().take(40) {
        println!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} failures", failures.len());
    assert!(counts.get("equal").copied().unwrap_or_default() > min / 2);
}

/// Classify each mutant; the bucket counts and the failures.
fn sweep(part: &[String]) -> (BTreeMap<String, usize>, Vec<String>) {
    let mut counts = BTreeMap::new();
    let mut failures = Vec::new();
    for sql in part {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        let outcome = classify(sql, &oracle, &pure);
        let bucket = match &outcome {
            Outcome::Equal => "equal",
            Outcome::Unsupported => "unsupported",
            Outcome::Depth => "depth",
            Outcome::Mismatch(_) => "mismatch",
            Outcome::FailOpen(_) => "fail-open",
            Outcome::OracleError(_) => "oracle-error",
        };
        *counts.entry(bucket.to_owned()).or_default() += 1;
        if outcome.is_failure() {
            failures.push(format!("{bucket} {sql:?}: {outcome:?}"));
        }
        if let Err(pg_parser::Error::Unsupported { feature, .. }) = &pure {
            let what = feature.split(" starting with").next().unwrap_or_default();
            *counts.entry(format!("  unsupported: {what}")).or_default() += 1;
        }
    }
    (counts, failures)
}
