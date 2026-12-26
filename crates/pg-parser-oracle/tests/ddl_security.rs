//! The M4a-2 security statements against the oracle: roles, users and
//! groups, `GRANT`/`REVOKE` of privileges and of roles, row level security
//! policies, `ALTER DEFAULT PRIVILEGES`, `REASSIGN OWNED`, `DROP OWNED` and
//! `ALTER DATABASE`.
//!
//! This is everydb's security perimeter, so beside the corpus it runs a
//! mutation sweep: every valid corpus statement truncated, with a token
//! deleted, doubled or swapped with the next, completed with clause
//! fragments, and with each keyword replaced by its grammar neighbors. No
//! mutant may be a mismatch, a fail-open or an oracle error.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use common::sweep::{failure_detail, on_big_stack, Counts};
use pg_parser_oracle::{check_parse_block, classify, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// The valid security corpus files, sorted.
fn security_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("sql/m4a"))
        .expect("read sql/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("security") && n.ends_with(".sql"))
        })
        .collect();
    files.sort();
    files
}

/// The negative security files, sorted.
fn negative_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("negative/m4a"))
        .expect("read negative/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("security_") && n.ends_with(".sql"))
        })
        .collect();
    files.sort();
    files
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

/// Each valid security corpus file parsed as ONE input (so every
/// `stmt_location` and `stmt_len` is compared) and unit by unit as `check
/// --mode parse` does: every unit equal, none Unsupported.
#[test]
fn security_corpus_is_equal() {
    let files = security_files();
    assert!(files.len() >= 5, "found {}", files.len());
    let mut total = 0;
    for path in files {
        let sql = fs::read_to_string(&path).expect("read corpus file");
        let oracle = pg_query::parse(&sql).expect("oracle accepts the file");
        let stmts = oracle.protobuf.stmts.len();
        assert!(stmts > 0, "{}", path.display());
        assert_equal_tree(&sql, stmts);
        let outcomes = check_parse_block(&sql);
        assert_eq!(outcomes.len(), stmts, "{}", path.display());
        for (i, outcome) in outcomes.iter().enumerate() {
            assert_eq!(outcome, &Outcome::Equal, "{} unit {i}", path.display());
        }
        total += stmts;
    }
    assert!(total >= 180, "security statements: {total}");
}

/// corpus/sql/ddl_rls.sql: its policy and its grant are equal; the
/// statements of other families stay Unsupported, never a failure.
#[test]
fn ddl_rls_security_statements_are_equal() {
    let sql = fs::read_to_string(corpus("sql/ddl_rls.sql")).expect("read ddl_rls.sql");
    let units = pg_query::split_with_parser(&sql).expect("oracle splits ddl_rls.sql");
    let outcomes = check_parse_block(&sql);
    assert_eq!(units.len(), outcomes.len());
    let mut equal = 0;
    for (unit, outcome) in units.iter().zip(&outcomes) {
        let security = unit.contains("POLICY") || unit.trim_start().starts_with("GRANT");
        if security {
            assert_eq!(outcome, &Outcome::Equal, "{unit:?}");
            equal += 1;
        } else {
            assert!(!outcome.is_failure(), "{unit:?}: {outcome:?}");
        }
    }
    assert_eq!(equal, 2);
}

/// The negatives under corpus/negative/m4a/security_*.sql: PostgreSQL
/// rejects each one, and pg-parser rejects each with a syntax error.
#[test]
fn security_negatives_are_syntax_errors_in_both() {
    let files = negative_files();
    assert!(files.len() >= 150, "found {}", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// Trees beside the corpus: several statements in one input, the
/// keyword-or-name forks of `privilege_target` and `REVOKE`, and spellings.
#[test]
fn security_trees_match_the_oracle() {
    for (sql, stmts) in [
        ("GRANT a TO b; REVOKE a FROM b; CREATE ROLE c", 3),
        ("  grant ALL on ALL tables in schema s to a ;drop role a", 2),
        ("GRANT SELECT ON large, object TO a", 1),
        ("GRANT SELECT ON large object 1 TO a", 1),
        ("GRANT SELECT ON function.function TO a", 1),
        ("GRANT EXECUTE ON FUNCTION function TO a", 1),
        ("GRANT USAGE ON SCHEMA schema TO a", 1),
        ("GRANT USAGE ON TYPE int TO a", 1),
        ("GRANT USAGE ON DOMAIN if, exists TO a", 1),
        ("GRANT SELECT ON sequence, t TO a", 1),
        ("GRANT SELECT ON SEQUENCE sequence TO a", 1),
        ("GRANT SET ON PARAMETER parameter TO a", 1),
        ("GRANT SELECT ON parameter.x TO a", 1),
        ("GRANT a TO b WITH with OPTION", 1),
        ("GRANT a TO b WITH nulls TRUE, format FALSE", 1),
        ("REVOKE option OPTION FOR option FROM option", 1),
        ("REVOKE privileges FROM a", 1),
        ("REVOKE alter, alter system FROM a", 1),
        ("CREATE ROLE a WITH CONNECTION LIMIT - 2147483647", 1),
        ("CREATE ROLE a CONNECTION LIMIT 0x10", 1),
        ("CREATE ROLE a SYSID 0", 1),
        ("CREATE ROLE a U&\"\\0073uperuser\"", 1),
        ("ALTER ROLE a SET x TO 1, 'two', -3.5", 1),
        ("ALTER ROLE a SET x.y.z = DEFAULT", 1),
        ("ALTER USER a RESET \"TIME\"", 1),
        ("ALTER ROLE rename SET x TO 1", 1),
        ("ALTER ROLE a WITH rename", 0),
        ("CREATE POLICY p ON t USING (a) ; CREATE POLICY q ON t", 2),
        ("CREATE POLICY p ON t AS U&\"\\0070ermissive\"", 1),
        ("CREATE POLICY p ON t TO \"none\"", 0),
        ("ALTER POLICY p ON t RENAME TO \"Q\"", 1),
        ("DROP POLICY p ON t RESTRICT", 1),
        ("ALTER DATABASE d SET tablespace.x TO 1", 1),
        ("ALTER DATABASE d SET tablespace FROM CURRENT", 1),
        ("ALTER DATABASE owner OWNER TO owner", 1),
        ("GRANT EXECUTE ON FUNCTION left TO a", 1),
        ("GRANT EXECUTE ON PROCEDURE p.q.r(int), left(text) TO a", 1),
        ("GRANT USAGE ON SCHEMA left TO a", 0),
        ("GRANT SELECT ON t TO group", 0),
        ("GRANT SELECT ON t TO a, GROUP", 0),
        ("CREATE POLICY p ON t TO GROUP x", 0),
        ("DROP POLICY p ON t.*", 0),
        ("ALTER ROLE a WITH ORDINALITY", 0),
        ("ALTER DATABASE d SET TABLESPACE = x", 1),
        ("ALTER DATABASE d SET TABLESPACE select", 0),
        ("ALTER DATABASE d RESET TABLESPACE", 1),
    ] {
        if stmts == 0 {
            assert_both_reject(sql);
        } else {
            assert_equal_tree(sql, stmts);
        }
    }
}

/// Valid PostgreSQL that this slice does not build: Unsupported, never Ok
/// and never Syntax.
#[test]
fn unbuilt_security_forms_are_unsupported() {
    for sql in [
        "SECURITY LABEL ON TABLE t IS 'x'",
        "SECURITY LABEL FOR p ON ROLE a IS NULL",
        "CREATE USER MAPPING FOR a SERVER s",
        "CREATE USER MAPPING IF NOT EXISTS FOR current_user SERVER s",
        "ALTER USER MAPPING FOR a SERVER s OPTIONS (SET x 'y')",
        "DROP USER MAPPING FOR a SERVER s",
        "DROP USER MAPPING IF EXISTS FOR a SERVER s",
        "ALTER DATABASE d SET TIME ZONE 'UTC'",
        "ALTER ROLE a SET TIME ZONE 'UTC'",
        "ALTER ROLE a SET ROLE b",
        "ALTER ROLE ALL IN DATABASE d SET SESSION AUTHORIZATION DEFAULT",
        "ALTER USER a SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
        "CREATE POLICY p ON t USING (a IN (SELECT b FROM c))",
        "CREATE POLICY p ON t USING (EXISTS (SELECT 1 FROM u WHERE u.id = t.id))",
        "ALTER POLICY p ON t WITH CHECK (a = (SELECT max(b) FROM c))",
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

/// Deeply nested policy expressions against the oracle: equal while the
/// tree and the brackets are within the bound, else the depth bucket;
/// never a failure. The shapes: parentheses around the qual, a `NOT`
/// chain, and both (each level of either counts toward `max_depth`, so
/// both stay at half the bound). The small-stack bound itself is
/// crates/pg-parser/src/parser/ddl/security_tests.rs.
#[test]
fn deep_policy_expressions_match_or_hit_the_bound() {
    let parens = |d: usize, inner: &str| format!("{}{inner}{}", "(".repeat(d), ")".repeat(d));
    let nots = |d: usize| format!("{}true", "NOT ".repeat(d));
    let mut cases = Vec::new();
    for d in [1usize, 60, 200, 254, 255, 256, 257, 2_000] {
        cases.push((d <= 254, parens(d, "a = 1 AND b")));
    }
    for d in [1usize, 60, 250, 257, 400, 2_000] {
        cases.push((d <= 250, nots(d)));
    }
    for d in [1usize, 60, 120] {
        cases.push((true, parens(d, &nots(d))));
    }
    for (equal, expr) in cases {
        let sql = format!("CREATE POLICY p ON t USING ({expr}) WITH CHECK ({expr})");
        // check_parse_block: its 256 MiB stack holds the debug oracle's
        // recursion over the deepest trees.
        let outcomes = check_parse_block(&sql);
        let head = &sql[..sql.len().min(80)];
        assert_eq!(outcomes.len(), 1, "{head}");
        let outcome = outcomes.into_iter().next().unwrap_or(Outcome::Unsupported);
        assert!(!outcome.is_failure(), "{head}: {outcome:?}");
        if equal {
            assert_eq!(outcome, Outcome::Equal, "{head}");
        }
    }
}

// ---- the mutation sweep ----------------------------------------------------

/// Fragments appended to every prefix of a statement (the guardrail: a
/// sweep of prefixes alone cannot see a false accept).
const COMPLETIONS: &[&str] = &[
    ",",
    ")",
    "(",
    "x",
    "1",
    "'s'",
    ".",
    "*",
    "TO x",
    "TO PUBLIC",
    "TO GROUP x",
    "FROM x",
    "ON t",
    "ON TABLE t",
    "ON t TO x",
    "TO x WITH GRANT OPTION",
    "WITH",
    "WITH GRANT OPTION",
    "WITH ADMIN OPTION",
    "WITH CHECK (true)",
    "USING (true)",
    "USING (a, b)",
    "GRANTED BY x",
    "CASCADE",
    "RESTRICT",
    "OPTION FOR x",
    "IN SCHEMA s",
    "IN DATABASE d SET x TO 1",
    "FOR ROLE x",
    "LOGIN",
    "PASSWORD 'p'",
    "SET x TO 1",
    "RESET ALL",
    "RENAME TO z",
    "OWNER TO z",
    "AS PERMISSIVE",
    "FOR ALL",
    "IF EXISTS",
    "AND x",
    "= 1",
    "NULL",
    "DEFAULT",
];

/// Groups of grammar neighbors: a token whose text (any case) is in a
/// group is replaced by every other member.
const NEIGHBORS: &[&[&str]] = &[
    &[
        "to", "from", "on", "in", "by", "for", "with", "as", "using", "of",
    ],
    &[
        "permissive",
        "restrictive",
        "\"permissive\"",
        "\"PERMISSIVE\"",
        "\"restrictive\"",
        "foo",
        "select",
    ],
    &[
        "select",
        "insert",
        "update",
        "delete",
        "all",
        "truncate",
        "references",
        "trigger",
        "create",
        "connect",
        "temp",
        "temporary",
        "execute",
        "usage",
        "set",
        "maintain",
        "bogus",
        "\"select\"",
        "alter",
        "privileges",
        "where",
        "left",
    ],
    &[
        "public",
        "\"public\"",
        "\"PUBLIC\"",
        "current_user",
        "\"current_user\"",
        "none",
        "\"none\"",
        "\"NONE\"",
        "session_user",
        "current_role",
        "user",
        "group",
        "all",
        "x",
        "select",
    ],
    &[
        "table",
        "sequence",
        "function",
        "procedure",
        "routine",
        "schema",
        "database",
        "type",
        "domain",
        "language",
        "parameter",
        "tablespace",
        "foreign",
        "large",
        "tables",
        "sequences",
        "functions",
        "procedures",
        "routines",
        "types",
        "schemas",
        "all",
        "object",
        "server",
        "data",
        "wrapper",
    ],
    &[
        "role", "user", "group", "policy", "default", "database", "owned", "mapping", "owner",
    ],
    &["grant", "revoke"],
    &["cascade", "restrict"],
    &[
        "option", "true", "false", "admin", "inherit", "set", "grant", "on",
    ],
    &[
        "login",
        "nologin",
        "superuser",
        "nosuperuser",
        "inherit",
        "noinherit",
        "password",
        "encrypted",
        "unencrypted",
        "connection",
        "limit",
        "valid",
        "until",
        "sysid",
        "admin",
        "role",
        "user",
        "replication",
        "bypassrls",
        "createdb",
        "createrole",
        "\"login\"",
        "\"LOGIN\"",
        "foo",
        "in",
    ],
    &[
        "rename", "set", "reset", "owner", "refresh", "add", "drop", "with",
    ],
    &["if", "exists", "not"],
    &["null", "'x'", "1", "-1", "1.5", "x", "$1"],
    &["check", "using"],
    &["(", ")", ",", ".", ";"],
];

/// The statements of the valid security corpus, each without its comment
/// lines and its `;`.
fn sweep_statements() -> Vec<String> {
    let mut stmts = Vec::new();
    for path in security_files() {
        let sql = fs::read_to_string(&path).expect("read corpus file");
        for unit in pg_query::split_with_parser(&sql).expect("oracle splits the corpus") {
            let text: Vec<&str> = unit
                .lines()
                .filter(|l| !l.trim_start().starts_with("--"))
                .collect();
            let text = text.join("\n").trim().trim_end_matches(';').to_owned();
            if !text.is_empty() {
                stmts.push(text);
            }
        }
    }
    stmts
}

/// The byte ranges of `sql`'s tokens (pg_query's scanner; no comments
/// are left in a sweep statement).
fn token_spans(sql: &str) -> Vec<(usize, usize)> {
    let scan = pg_query::scan(sql).expect("oracle scans a corpus statement");
    scan.tokens
        .iter()
        .filter_map(|t| {
            let start = usize::try_from(t.start).ok()?;
            let end = usize::try_from(t.end).ok()?;
            Some((start, end))
        })
        .collect()
}

/// Every mutant of `sql` (module docs), into `out`.
fn mutants(sql: &str, out: &mut BTreeSet<String>) {
    let spans = token_spans(sql);
    let text = |(s, e): (usize, usize)| &sql[s..e];
    for (i, &(start, end)) in spans.iter().enumerate() {
        let prefix = &sql[..end];
        // (a) truncation and (e) completions of each prefix.
        out.insert(prefix.to_owned());
        for c in COMPLETIONS {
            out.insert(format!("{prefix} {c}"));
        }
        // (b) deletion.
        out.insert(format!("{}{}", &sql[..start], &sql[end..]));
        // (c) duplication.
        out.insert(format!("{} {}{}", prefix, text((start, end)), &sql[end..]));
        // (d) swap with the next token.
        if let Some(&(ns, ne)) = spans.get(i + 1) {
            out.insert(format!(
                "{}{}{}{}{}",
                &sql[..start],
                &sql[ns..ne],
                &sql[end..ns],
                &sql[start..end],
                &sql[ne..]
            ));
        }
        // (f) neighbor substitution.
        let word = text((start, end)).to_ascii_lowercase();
        let quoted = text((start, end));
        for group in NEIGHBORS {
            if group.iter().any(|g| *g == word || *g == quoted) {
                for other in group.iter().filter(|g| **g != word && **g != quoted) {
                    out.insert(format!("{}{}{}", &sql[..start], other, &sql[end..]));
                }
            }
        }
    }
    // A clause appended after the whole statement.
    for c in COMPLETIONS {
        out.insert(format!("{sql} {c}"));
    }
}

/// The mutation sweep (module docs): zero mismatch, fail-open and
/// oracle-error over every mutant of every valid security corpus
/// statement. Unsupported and depth are allowed (grammar not built yet;
/// the bound).
#[test]
fn security_mutation_sweep_has_no_failures() {
    let stmts = sweep_statements();
    assert!(stmts.len() >= 180, "statements: {}", stmts.len());
    let mut all = BTreeSet::new();
    for stmt in &stmts {
        mutants(stmt, &mut all);
    }
    let all: Vec<String> = all.into_iter().collect();
    let (counts, failures, reasons) = on_big_stack(|| {
        let mut counts = Counts::default();
        let mut failures = Vec::new();
        let mut reasons: BTreeMap<String, (usize, String)> = BTreeMap::new();
        for sql in &all {
            let oracle = pg_query::parse(sql).map(|r| r.protobuf);
            let pure = pg_parser::parse(sql).map(|r| r.protobuf);
            let outcome = classify(sql, &oracle, &pure);
            counts.add(oracle.is_ok(), &outcome);
            if let Err(pg_parser::Error::Unsupported { feature, .. }) = &pure {
                let key = format!(
                    "{} {}",
                    if oracle.is_ok() {
                        "oracle-ok"
                    } else {
                        "oracle-rejects"
                    },
                    feature.split(" starting with").next().unwrap_or(feature)
                );
                let entry = reasons.entry(key).or_insert((0, sql.clone()));
                entry.0 += 1;
            }
            if outcome.is_failure() {
                if let Some(detail) = failure_detail(&outcome) {
                    failures.push(format!("{sql:?}: {detail}"));
                }
            }
        }
        (counts, failures, reasons)
    });
    println!(
        "security mutation sweep: {} statements, {} mutants: equal={} both-reject={} unsupported={} (oracle-ok {}) mismatch={} fail-open={} depth={} oracle-error={}",
        stmts.len(),
        all.len(),
        counts.equal,
        counts.both_reject,
        counts.unsupported,
        counts.unsupported_oracle_ok,
        counts.mismatch,
        counts.fail_open,
        counts.depth,
        counts.oracle_error
    );
    for (reason, (n, example)) in &reasons {
        println!("  unsupported {n:6} {reason}: e.g. {example:?}");
    }
    for f in failures.iter().take(40) {
        println!("FAIL {f}");
    }
    assert!(
        failures.is_empty(),
        "{} failing mutants (first: {:?})",
        failures.len(),
        failures.first()
    );
    // The sweep must reach both sides: many accepted and many rejected.
    assert!(counts.equal > 1_000, "{counts:?}");
    assert!(counts.both_reject > 10_000, "{counts:?}");
}
