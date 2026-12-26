//! M4a-5, the routine family against the oracle: `CREATE [OR REPLACE]
//! FUNCTION` and `PROCEDURE`, `CREATE [OR REPLACE] [CONSTRAINT] TRIGGER`,
//! `ALTER FUNCTION`/`PROCEDURE`/`ROUTINE`, `ALTER TRIGGER`, and `DROP`
//! of functions, procedures, routines, triggers and rules
//! (crates/pg-parser/src/parser/ddl/routine.rs).
//!
//! Functions (`SECURITY DEFINER`, `SET search_path`) and triggers are part
//! of a caller's security perimeter, so besides the corpus this runs a
//! mutation sweep over every corpus statement: each truncation, deletion,
//! duplication, adjacent swap, insertion and completion of a token, and
//! keyword substitutions at the option positions. A mutant may be
//! Unsupported (a form not built) or a depth result; never a mismatch, a
//! fail-open or an oracle error.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use pg_parser_oracle::{check_parse_block, classify, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// The valid corpus files of this slice.
const FILES: [&str; 4] = [
    "sql/m4a/routine_function.sql",
    "sql/m4a/routine_trigger.sql",
    "sql/m4a/routine_alter_drop.sql",
    "sql/m4a/routine_event.sql",
];

fn read(rel: &str) -> String {
    fs::read_to_string(corpus(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Each corpus file parsed as ONE input (so every `stmt_location` and
/// `stmt_len` is compared) and unit by unit as `check --mode parse` does:
/// every unit equal, none Unsupported, and pg-parser's tree as long as the
/// oracle's (an empty tree cannot pass by accident).
#[test]
fn routine_corpus_is_equal() {
    for rel in FILES {
        let sql = read(rel);
        let oracle = pg_query::parse(&sql).unwrap_or_else(|e| panic!("{rel}: oracle: {e}"));
        let count = oracle.protobuf.stmts.len();
        assert!(count >= 15, "{rel}: {count} statements");
        let d = diff_parse(&sql);
        assert!(
            d.oracle_ok && d.pure_ok && d.matched,
            "{rel}: oracle_ok={} pure_ok={} matched={}: {:?}",
            d.oracle_ok,
            d.pure_ok,
            d.matched,
            d.detail
        );
        let tree = pg_parser::parse(&sql).expect("pg_parser accepted above");
        assert_eq!(tree.protobuf.stmts.len(), count, "{rel}");
        let outcomes = check_parse_block(&sql);
        assert_eq!(outcomes.len(), count, "{rel}");
        for (i, outcome) in outcomes.iter().enumerate() {
            assert_eq!(outcome, &Outcome::Equal, "{rel} unit {i}");
        }
    }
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

/// corpus/negative/m4a/routine_*.sql: one invalid statement each, among
/// them the action-code errors of gram.y (duplicate trigger events,
/// conflicting constraint properties, `OR REPLACE CONSTRAINT TRIGGER`,
/// `OUT` arguments of a `TABLE` function).
#[test]
fn routine_negatives_are_syntax_errors_in_both() {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus("negative/m4a"))
        .expect("read negative/m4a")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "sql")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("routine_"))
        })
        .collect();
    files.sort();
    assert!(files.len() >= 30, "found {}", files.len());
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// Forms PostgreSQL accepts that this slice does not build: Unsupported,
/// never Ok and never a syntax error.
#[test]
fn unbuilt_routine_forms_are_unsupported() {
    for sql in [
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END",
        "CREATE PROCEDURE p() BEGIN ATOMIC END",
        "CREATE FUNCTION f() SET TIME ZONE 'UTC'",
        "ALTER FUNCTION f() SET SCHEMA 'x'",
        "CREATE AGGREGATE a(int) (sfunc = f, stype = int)",
        "CREATE OPERATOR + (procedure = f)",
        "CREATE CAST (int AS text) WITH INOUT",
        "CREATE LANGUAGE l",
        "CREATE TRUSTED LANGUAGE l",
        "CREATE TRANSFORM FOR int LANGUAGE l (FROM SQL WITH FUNCTION f(internal))",
        "CREATE RULE r AS ON INSERT TO t DO NOTHING",
        "ALTER AGGREGATE a(int) RENAME TO b",
        "DROP AGGREGATE a(int)",
        "DROP CAST (int AS text)",
        "DROP TRANSFORM FOR int LANGUAGE l",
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

/// A trigger `WHEN`, an argument `DEFAULT` and a `RETURN` expression nested
/// deeper than `max_depth`: the oracle and pg-parser agree or pg-parser
/// stops at its bound (the `depth` bucket); never a mismatch.
#[test]
fn deep_routine_expressions_are_equal_or_depth() {
    let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    for n in [10, 255, 300, 2000] {
        for sql in [
            format!(
                "CREATE TRIGGER t AFTER INSERT ON a WHEN ({}) EXECUTE FUNCTION f()",
                deep(n)
            ),
            format!("CREATE FUNCTION f(a int DEFAULT {}) AS ''", deep(n)),
            format!("CREATE FUNCTION f() RETURN {}", deep(n)),
            format!("CREATE FUNCTION f() RETURN {}1", "-".repeat(n)),
        ] {
            for outcome in check_parse_block(&sql) {
                assert!(
                    matches!(outcome, Outcome::Equal | Outcome::Depth),
                    "{n}: {sql:.80}: {outcome:?}"
                );
            }
        }
    }
}

// ---- the mutation sweep ------------------------------------------------

/// Keyword groups whose members stand at the same option positions: each
/// member is replaced by every other one (and by a bogus word).
const SUBSTITUTIONS: [&[&str]; 19] = [
    &["DEFINER", "INVOKER", "BOGUS"],
    &[
        "IMMUTABLE",
        "STABLE",
        "VOLATILE",
        "STRICT",
        "LEAKPROOF",
        "WINDOW",
        "BOGUS",
    ],
    &["BEFORE", "AFTER", "INSTEAD OF", "INSTEAD", "BOGUS"],
    &["ROW", "STATEMENT", "TABLE", "BOGUS"],
    &[
        "INSERT",
        "DELETE",
        "UPDATE",
        "UPDATE OF x",
        "TRUNCATE",
        "SELECT",
    ],
    &[
        "FUNCTION",
        "PROCEDURE",
        "ROUTINE",
        "TRIGGER",
        "RULE",
        "AGGREGATE",
        "EVENT TRIGGER",
        "LANGUAGE",
        "PROCEDURAL LANGUAGE",
    ],
    &[
        "ENABLE",
        "DISABLE",
        "ENABLE REPLICA",
        "ENABLE ALWAYS",
        "REPLICA",
        "ALWAYS",
    ],
    &["CASCADE", "RESTRICT", "BOGUS"],
    &[
        "DEFERRABLE",
        "NOT DEFERRABLE",
        "INITIALLY DEFERRED",
        "INITIALLY IMMEDIATE",
        "NOT VALID",
        "NO INHERIT",
    ],
    &["OLD", "NEW", "BOGUS"],
    &["RENAME", "OWNER", "DEPENDS", "NO DEPENDS", "SET SCHEMA"],
    &["RETURNS", "RETURN", "RETURNS TABLE"],
    &["COST", "ROWS", "PARALLEL", "SUPPORT"],
    &["SET", "RESET"],
    &["IN", "OUT", "INOUT", "VARIADIC", "IN OUT"],
    &["LANGUAGE", "AS", "TRANSFORM FOR TYPE"],
    &["EXECUTE", "EXECUTE FUNCTION", "EXECUTE PROCEDURE"],
    &["SECURITY", "EXTERNAL SECURITY", "EXTERNAL"],
    &["EACH", "FOR", "FOR EACH"],
];

/// Tokens appended to every truncation, inserted at every boundary, and
/// put in place of every token.
const COMPLETIONS: [&str; 30] = [
    ",", ")", "(", "x", "1", "1.5", "'s'", "NULL", "AS", "ON", "FOR", "OR", "ROW", ".", "=",
    "DEFAULT", "SET", "RETURN 1", "%TYPE", "AND", "NOT", "$1", "[1]", "*", "-1", "TO", "FROM",
    "EXISTS", "IF", "WHEN (x)",
];

/// The statements of the corpus files, each trimmed, without comments.
fn corpus_statements() -> Vec<String> {
    let mut out = Vec::new();
    for rel in FILES {
        let sql = read(rel);
        for stmt in pg_query::split_with_parser(&sql).expect("oracle splits the corpus") {
            let tokens = token_texts(stmt);
            if !tokens.is_empty() {
                out.push(tokens.join(" "));
            }
        }
    }
    out
}

/// The texts of `sql`'s tokens (comments dropped), by the oracle's scanner.
fn token_texts(sql: &str) -> Vec<String> {
    let scanned = pg_query::scan(sql).expect("oracle scans the corpus");
    scanned
        .tokens
        .iter()
        .filter_map(|t| {
            let text = sql.get(usize::try_from(t.start).ok()?..usize::try_from(t.end).ok()?)?;
            (!text.starts_with("--") && !text.starts_with("/*")).then(|| text.to_owned())
        })
        .collect()
}

/// Every mutant of the statement whose tokens are `toks`.
fn mutants(toks: &[String]) -> Vec<String> {
    let join = |v: &[&str]| v.join(" ");
    let all: Vec<&str> = toks.iter().map(String::as_str).collect();
    let n = all.len();
    let mut out = Vec::new();
    for i in 0..n {
        // (a) truncation after token i (the whole statement at i = n - 1).
        out.push(join(&all[..=i]));
        // (b) deletion of token i.
        let mut v = all.clone();
        v.remove(i);
        out.push(join(&v));
        // (c) duplication of token i.
        let mut v = all.clone();
        v.insert(i, all[i]);
        out.push(join(&v));
        // (d) swap of tokens i and i + 1.
        if i + 1 < n {
            let mut v = all.clone();
            v.swap(i, i + 1);
            out.push(join(&v));
        }
        // (e) completions: appended to the truncation, and inserted after
        // token i with the rest kept, so a prefix-only template is completed.
        for c in COMPLETIONS {
            // Token i replaced by the completion.
            let mut r = all.clone();
            r[i] = c;
            out.push(join(&r));
            let mut v = all[..=i].to_vec();
            v.push(c);
            out.push(join(&v));
            if i + 1 < n {
                v.extend_from_slice(&all[i + 1..]);
                out.push(join(&v));
            }
        }
        // (f) keyword substitutions.
        for group in SUBSTITUTIONS {
            if group.iter().any(|g| g.eq_ignore_ascii_case(all[i])) {
                for g in group {
                    if !g.eq_ignore_ascii_case(all[i]) {
                        let mut v = all.clone();
                        v[i] = g;
                        out.push(join(&v));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn routine_mutation_sweep_has_no_mismatch_or_fail_open() {
    let statements = corpus_statements();
    assert!(statements.len() >= 110, "{} statements", statements.len());
    let mut cases: Vec<String> = statements
        .iter()
        .flat_map(|s| mutants(&token_texts(s)))
        .collect();
    cases.sort();
    cases.dedup();
    let threads = 8;
    let chunk = cases.len().div_ceil(threads);
    let results: Vec<(BTreeMap<&'static str, usize>, Vec<String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(chunk)
            .map(|part| {
                std::thread::Builder::new()
                    .stack_size(64 * 1024 * 1024)
                    .spawn_scoped(s, move || sweep(part))
                    .expect("spawn")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("sweep thread panicked"))
            .collect()
    });
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for (c, f) in results {
        for (k, v) in c {
            *counts.entry(k).or_default() += v;
        }
        failures.extend(f);
    }
    println!("routine mutation sweep: {} cases: {counts:?}", cases.len());
    assert!(
        failures.is_empty(),
        "{} failing mutants:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(counts.get("equal").copied().unwrap_or(0) > cases.len() / 2);
}

fn sweep(cases: &[String]) -> (BTreeMap<&'static str, usize>, Vec<String>) {
    let mut counts = BTreeMap::new();
    let mut failures = Vec::new();
    for sql in cases {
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
        *counts.entry(bucket).or_default() += 1;
        if outcome.is_failure() {
            failures.push(format!("{bucket}: {sql}: {outcome:?}"));
        }
    }
    (counts, failures)
}

/// The sweep's generator itself: a statement of three tokens gives its
/// truncations, deletions, duplications, swaps and completions.
#[test]
fn mutants_cover_each_class() {
    let toks: Vec<String> = ["DROP", "FUNCTION", "f"].map(String::from).to_vec();
    let m = mutants(&toks);
    for want in [
        "DROP",
        "DROP FUNCTION",
        "FUNCTION f",
        "DROP DROP FUNCTION f",
        "FUNCTION DROP f",
        "DROP FUNCTION f )",
        "DROP , FUNCTION f",
        "DROP PROCEDURE f",
    ] {
        assert!(m.iter().any(|x| x == want), "missing {want:?}");
    }
}
