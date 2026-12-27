//! Wave 3 track W3-d against the oracle: `CREATE [OR REPLACE] AGGREGATE`
//! (new style with `aggr_args`, old style with `BASETYPE`), `ALTER
//! AGGREGATE` and `DROP AGGREGATE` (parser/ddl/routine_aggregate.rs),
//! `CREATE [OR REPLACE] RULE` (parser/ddl/routine_rule.rs), and the
//! `BEGIN ATOMIC ... END` routine body (parser/ddl/routine_function.rs).
//!
//! A rule's actions and a `BEGIN ATOMIC` body hold whole statements, and a
//! body can hold another `CREATE FUNCTION` with a body, so besides exact
//! trees this checks rejections (a syntax error in both, never
//! Unsupported), a mutation sweep with no mismatch or fail-open, and the
//! nested forms at `max_depth` on a 256 KiB debug stack, one child process
//! per case.

use std::collections::BTreeMap;

use pg_parser_oracle::{check_parse_block, classify, diff_parse, Outcome};

/// SQL the oracle accepts: each must give exactly the oracle's tree.
const VALID: &[&str] = &[
    // ---- CREATE AGGREGATE, new style ----
    "CREATE AGGREGATE a(int) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(*) (sfunc = f, stype = int)",
    "CREATE OR REPLACE AGGREGATE a(int) (sfunc = f, stype = int)",
    "CREATE AGGREGATE s.a(int, text) (sfunc = s.f, stype = int[], initcond = '{}')",
    "CREATE AGGREGATE a.b.c(int) (sfunc = f)",
    "CREATE AGGREGATE a(int) (sfunc)",
    "CREATE AGGREGATE a(x int, in y text, variadic z int[]) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(\"any\") (sfunc = f, stype = internal, finalfunc = g, finalfunc_extra)",
    "CREATE AGGREGATE a(int) (sfunc = f, initcond = '0', sortop = >, sspace = -1, msfunc = OPERATOR(pg_catalog.+), finalfunc_modify = read_only, parallel = safe, hypothetical)",
    "CREATE AGGREGATE a(int) (sfunc = f, stype = int, combinefunc = c, serialfunc = s, deserialfunc = d, mstype = int, minitcond = 1.5, msspace = +2)",
    "CREATE AGGREGATE a(int) (sfunc = f, stype = setof int, initcond = $$x$$, finalfunc = none, sortop = <>)",
    "CREATE AGGREGATE a(int) (sfunc = f, stype = a.b%type, select = true)",
    "CREATE AGGREGATE a(numeric(10, 2)) (sfunc = f, stype = numeric(10, 2))",
    "CREATE AGGREGATE a(double precision) (sfunc = f, stype = double precision)",
    // ordered-set and hypothetical-set
    "CREATE AGGREGATE a(ORDER BY int) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(ORDER BY int, text) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(float8 ORDER BY anyelement) (sfunc = f, stype = internal, finalfunc = g)",
    "CREATE AGGREGATE a(int, text ORDER BY int, text) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(VARIADIC \"any\" ORDER BY VARIADIC \"any\") (sfunc = f, stype = internal, hypothetical)",
    "CREATE AGGREGATE a(variadic int order by variadic integer) (sfunc = f)",
    "CREATE AGGREGATE a(variadic int[] order by variadic int[]) (sfunc = f)",
    "CREATE AGGREGATE a(variadic numeric(10,2) order by variadic numeric(10, 2)) (sfunc = f)",
    "CREATE AGGREGATE a(variadic a.b%type order by variadic a.b%type) (sfunc = f)",
    "CREATE AGGREGATE a(x variadic int order by y variadic int) (sfunc = f)",
    "CREATE AGGREGATE a(int, variadic int order by variadic int) (sfunc = f)",
    "CREATE AGGREGATE a(int order by variadic int) (sfunc = f)",
    // ---- CREATE AGGREGATE, old style ----
    "CREATE AGGREGATE a (basetype = int, sfunc = f, stype = int)",
    "CREATE AGGREGATE a (sfunc = f, basetype = int, stype = int, initcond = '0')",
    "CREATE OR REPLACE AGGREGATE s.a (\"Basetype\" = int, sfunc = f, stype = int)",
    "CREATE AGGREGATE a (basetype = 'ANY', sfunc = f, stype = int, finalfunc = -1)",
    // ---- ALTER / DROP AGGREGATE ----
    "ALTER AGGREGATE a(int) RENAME TO b",
    "ALTER AGGREGATE a(*) RENAME TO b",
    "ALTER AGGREGATE s.a(int order by text) OWNER TO CURRENT_USER",
    "ALTER AGGREGATE a(int) OWNER TO r",
    "ALTER AGGREGATE a(variadic int order by variadic int) SET SCHEMA s",
    "ALTER AGGREGATE a(order by int) SET SCHEMA s",
    "DROP AGGREGATE a(int)",
    "DROP AGGREGATE IF EXISTS a(*), b(int) CASCADE",
    "DROP AGGREGATE a(int order by text), s.b(variadic int order by variadic int) RESTRICT",
    "DROP AGGREGATE a(x int, in y text)",
    // ---- CREATE RULE ----
    "CREATE RULE r AS ON INSERT TO t DO NOTHING",
    "CREATE RULE r AS ON INSERT TO t DO ALSO NOTHING",
    "CREATE OR REPLACE RULE r AS ON SELECT TO t DO INSTEAD NOTHING",
    "CREATE RULE r AS ON SELECT TO a.b.c WHERE x > 1 DO INSTEAD SELECT 1",
    "CREATE RULE r AS ON UPDATE TO s.t WHERE new.a <> old.a AND old.b DO ALSO UPDATE u SET a = new.a WHERE u.id = old.id",
    "CREATE RULE r AS ON DELETE TO t DO INSTEAD DELETE FROM u WHERE u.id = old.id",
    "CREATE RULE r AS ON INSERT TO t DO INSERT INTO u VALUES (new.a, new.b)",
    "CREATE RULE r AS ON INSERT TO t DO INSERT INTO x DEFAULT VALUES RETURNING a",
    "CREATE RULE r AS ON INSERT TO t DO NOTIFY a",
    "CREATE RULE r AS ON INSERT TO t DO NOTIFY a, 'x'",
    "CREATE RULE r AS ON INSERT TO t DO TABLE x",
    "CREATE RULE r AS ON INSERT TO t DO VALUES (1), (2)",
    "CREATE RULE r AS ON INSERT TO t DO SELECT 1 INTO x",
    "CREATE RULE r AS ON INSERT TO t DO WITH a AS (SELECT 1) INSERT INTO x SELECT * FROM a",
    "CREATE RULE r AS ON INSERT TO t DO WITH a AS (SELECT 1) SELECT * FROM a",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD (SELECT 1)",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD (SELECT 1) UNION SELECT 2",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD (SELECT 1) ORDER BY 1",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD (SELECT 1) LIMIT 1",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD ((SELECT 1))",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD ((SELECT 1) UNION SELECT 2)",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD ((SELECT 1); SELECT 2)",
    "CREATE RULE r AS ON INSERT TO t DO ()",
    "CREATE RULE r AS ON INSERT TO t DO (;)",
    "CREATE RULE r AS ON INSERT TO t DO ALSO (TABLE x; ; ; )",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2;)",
    "CREATE RULE r AS ON INSERT TO t DO (NOTIFY a; NOTIFY b)",
    "CREATE RULE r AS ON INSERT TO t DO (VALUES (1))",
    "CREATE RULE r AS ON INSERT TO t DO (TABLE x)",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1 INTO x)",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1 FOR UPDATE)",
    "CREATE RULE r AS ON INSERT TO t DO (WITH a AS (SELECT 1) INSERT INTO x SELECT 1)",
    "CREATE RULE r AS ON INSERT TO t DO (DELETE FROM x WHERE CURRENT OF c)",
    "CREATE RULE r AS ON INSERT TO t DO (UPDATE x SET a = 1 RETURNING *)",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD (INSERT INTO u VALUES (new.a); UPDATE v SET n = n + 1; DELETE FROM w; NOTIFY c, 'p'; SELECT (SELECT 1))",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1) ;",
    "CREATE RULE r AS ON INSERT TO t WHERE (SELECT count(*) FROM u) > 0 DO (SELECT ')' ; SELECT \";\" FROM x)",
    // ---- BEGIN ATOMIC ----
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC ; ; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC RETURN 1; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC RETURN 1; RETURN 2; END",
    "CREATE OR REPLACE FUNCTION f(a int) RETURNS int LANGUAGE sql IMMUTABLE BEGIN ATOMIC SELECT a + 1; END",
    "CREATE FUNCTION f() RETURNS TABLE (a int) BEGIN ATOMIC SELECT 1; SELECT 2; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC COMMIT; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC START TRANSACTION; ABORT; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC CREATE TABLE x (a int); END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC EXPLAIN SELECT 1; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC DO 'x'; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC CREATE FUNCTION g() RETURNS int BEGIN ATOMIC SELECT 1; END; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2); END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC WITH a AS (SELECT 1) INSERT INTO t SELECT * FROM a; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 'END;'; SELECT \"end\" FROM t; END",
    "CREATE PROCEDURE p() BEGIN ATOMIC INSERT INTO t VALUES (1); END",
    "CREATE PROCEDURE p(a int) LANGUAGE sql BEGIN ATOMIC UPDATE t SET b = a; DELETE FROM t; END",
    "CREATE OR REPLACE PROCEDURE p() BEGIN ATOMIC END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC END; END",
];

/// SQL the oracle rejects: pg-parser must reject it as a syntax error.
const INVALID: &[&str] = &[
    // ---- CREATE AGGREGATE ----
    "CREATE TEMP AGGREGATE a(int) (sfunc = f)",
    "CREATE AGGREGATE a",
    "CREATE AGGREGATE a(int)",
    "CREATE AGGREGATE a(int) ()",
    "CREATE AGGREGATE a() (sfunc = f)",
    "CREATE AGGREGATE a(out int) (sfunc = f)",
    "CREATE AGGREGATE a(inout int) (sfunc = f)",
    "CREATE AGGREGATE a(in int order by inout int) (sfunc = f)",
    "CREATE AGGREGATE a(int order by out int) (sfunc = f)",
    "CREATE AGGREGATE a(int default 1) (sfunc = f)",
    "CREATE AGGREGATE a(int = 1) (sfunc = f)",
    "CREATE AGGREGATE a(int order by) (sfunc = f)",
    "CREATE AGGREGATE a(order by) (sfunc = f)",
    "CREATE AGGREGATE a(order int) (sfunc = f)",
    "CREATE AGGREGATE a(* order by int) (sfunc = f)",
    "CREATE AGGREGATE a(int order by int order by int) (sfunc = f)",
    "CREATE AGGREGATE a(int, ) (sfunc = f)",
    "CREATE AGGREGATE int(int) (sfunc = f)",
    "CREATE AGGREGATE a(int) (sfunc = f,)",
    "CREATE AGGREGATE a(int) (sfunc = )",
    "CREATE AGGREGATE a(int) (sfunc = $1)",
    "CREATE AGGREGATE a(int) (sfunc = f) x",
    "CREATE AGGREGATE a(int) (sfunc = f) (stype = int)",
    "CREATE AGGREGATE a(variadic int order by int) (sfunc = f)",
    "CREATE AGGREGATE a(variadic int order by variadic text) (sfunc = f)",
    "CREATE AGGREGATE a(variadic numeric(10,2) order by variadic numeric(10, 3)) (sfunc = f)",
    "CREATE AGGREGATE a(variadic int order by variadic int, int) (sfunc = f)",
    "CREATE AGGREGATE a(variadic int[3] order by variadic int[4]) (sfunc = f)",
    "CREATE AGGREGATE a(variadic setof int order by variadic int) (sfunc = f)",
    "CREATE AGGREGATE a(variadic a.b%type order by variadic a.c%type) (sfunc = f)",
    "CREATE AGGREGATE a (sfunc)",
    "CREATE AGGREGATE a (basetype = int, parallel = safe)",
    "CREATE AGGREGATE a (parallel = safe, basetype = int)",
    "CREATE AGGREGATE a (basetype = int, sfunc)",
    "CREATE AGGREGATE a (basetype = int,)",
    "CREATE AGGREGATE a (basetype = int) (sfunc = f)",
    // ---- ALTER / DROP AGGREGATE ----
    "ALTER AGGREGATE a RENAME TO b",
    "ALTER AGGREGATE a() RENAME TO b",
    "ALTER AGGREGATE a(int) RENAME b",
    "ALTER AGGREGATE a(int) DEPENDS ON EXTENSION e",
    "ALTER AGGREGATE a(int order by int) SET SCHEMA 's'",
    "ALTER AGGREGATE a(int) SET search_path = x",
    "ALTER AGGREGATE a(int) STRICT",
    "ALTER AGGREGATE a(out int) OWNER TO r",
    "ALTER AGGREGATE a(int) OWNER TO r CASCADE",
    "DROP AGGREGATE a",
    "DROP AGGREGATE a()",
    "DROP AGGREGATE a(int),",
    "DROP AGGREGATE IF a(int)",
    "DROP AGGREGATE a(variadic int order by int)",
    "DROP AGGREGATE a(int) CASCADE RESTRICT",
    // ---- CREATE RULE ----
    "CREATE TEMP RULE r AS ON SELECT TO t DO NOTHING",
    "CREATE RULE select AS ON SELECT TO t DO NOTHING",
    "CREATE RULE r ON SELECT TO t DO NOTHING",
    "CREATE RULE r AS ON TRUNCATE TO t DO NOTHING",
    "CREATE RULE r AS ON SELECT t DO NOTHING",
    "CREATE RULE r AS ON SELECT TO t NOTHING",
    "CREATE RULE r AS ON SELECT TO t DO",
    "CREATE RULE r AS ON SELECT TO t DO INSTEAD",
    "CREATE RULE r AS ON SELECT TO t DO INSTEAD ALSO NOTHING",
    "CREATE RULE r AS ON SELECT TO t DO NOTHING NOTHING",
    "CREATE RULE r AS ON SELECT TO t WHERE DO NOTHING",
    "CREATE RULE r AS ON SELECT TO t WHERE a AND DO NOTHING",
    "CREATE RULE r AS ON SELECT TO t WHERE a b DO NOTHING",
    "CREATE RULE r AS ON INSERT TO t DO (NOTHING)",
    "CREATE RULE r AS ON INSERT TO t DO (",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1;",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1) )",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2) UNION SELECT 3",
    "CREATE RULE r AS ON INSERT TO t DO (INSERT INTO x VALUES (1)) UNION SELECT 3",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT (1;2))",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT a[1;2])",
    "CREATE RULE r AS ON INSERT TO t DO SELECT 1; SELECT 2)",
    "CREATE RULE r AS ON INSERT TO t DO NOTIFY a 'x'",
    "CREATE RULE r AS ON INSERT TO t DO MERGE INTO x USING y ON true WHEN MATCHED THEN DELETE",
    "CREATE RULE r AS ON INSERT TO t DO WITH a AS (SELECT 1) MERGE INTO x USING y ON true WHEN MATCHED THEN DELETE",
    "CREATE RULE r AS ON INSERT TO t DO (MERGE INTO x USING y ON true WHEN MATCHED THEN DELETE)",
    "CREATE RULE r AS ON INSERT TO t DO (WITH a AS (SELECT 1) MERGE INTO x USING y ON true WHEN MATCHED THEN DELETE)",
    "CREATE RULE r AS ON INSERT TO t DO CREATE TABLE x (a int)",
    "CREATE RULE r AS ON INSERT TO t DO (CREATE TABLE x (a int))",
    "CREATE RULE r AS ON INSERT TO t DO LISTEN a",
    "CREATE RULE r AS ON INSERT TO t DO (LISTEN a)",
    "CREATE RULE r AS ON INSERT TO t DO SELECT 1 x y",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1 x y)",
    "CREATE RULE r AS ON INSERT TO t DO ((SELECT 1)",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1) (",
    "CREATE RULE r AS ON INSERT TO t DO (,)",
    // ---- BEGIN ATOMIC ----
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1 END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1;",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC",
    "CREATE FUNCTION f() RETURNS int BEGIN SELECT 1; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC BEGIN; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC BEGIN TRANSACTION; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1; END LANGUAGE sql",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC RETURN; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC RETURN 1 END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC RETURN 1 2; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1; END END",
    "CREATE FUNCTION f() RETURNS int RETURN 1 BEGIN ATOMIC END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC END RETURN 1",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC END BEGIN ATOMIC END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1 x y; END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC CREATE FUNCTION g() RETURNS int BEGIN ATOMIC SELECT 1; END END",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC CREATE FUNCTION g() RETURNS int BEGIN ATOMIC SELECT 1; END;",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT 1;; END x",
    "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC (SELECT 1; END",
    "CREATE PROCEDURE p() BEGIN ATOMIC RETURN 1 + ; END",
];

/// Each [`VALID`] statement alone, and all of them as one input (so every
/// `stmt_location` and `stmt_len` is compared): exactly the oracle's tree.
#[test]
fn valid_forms_give_the_oracle_tree() {
    let mut failures = Vec::new();
    for sql in VALID {
        let d = diff_parse(sql);
        if !(d.oracle_ok && d.pure_ok && d.matched) {
            failures.push(format!(
                "{sql}: oracle_ok={} pure_ok={} matched={}: {:?}",
                d.oracle_ok, d.pure_ok, d.matched, d.detail
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}:\n{}",
        failures.len(),
        VALID.len(),
        failures.join("\n")
    );
    let block = VALID.join(";\n");
    let d = diff_parse(&block);
    assert!(
        d.oracle_ok && d.pure_ok && d.matched,
        "block: {:?}",
        d.detail
    );
    let oracle = pg_query::parse(&block).expect("the oracle accepts the block");
    let pure = pg_parser::parse(&block).expect("pg_parser accepts the block");
    assert_eq!(
        pure.protobuf.stmts.len(),
        oracle.protobuf.stmts.len(),
        "the block's statement count"
    );
    assert!(oracle.protobuf.stmts.len() >= VALID.len());
}

/// Each [`INVALID`] statement: the oracle rejects it (a PostgreSQL
/// verdict), and pg-parser gives a syntax error, not Unsupported.
#[test]
fn invalid_forms_are_syntax_errors_in_both() {
    let mut failures = Vec::new();
    for sql in INVALID {
        let oracle = pg_query::parse(sql);
        if !matches!(oracle, Err(pg_query::Error::Parse(_))) {
            failures.push(format!("{sql}: oracle must reject: {oracle:?}"));
            continue;
        }
        let pure = pg_parser::parse(sql);
        if !matches!(pure, Err(pg_parser::Error::Syntax { .. })) {
            failures.push(format!("{sql}: pg_parser must be Syntax: {pure:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {}:\n{}",
        failures.len(),
        INVALID.len(),
        failures.join("\n")
    );
}

// ---- the mutation sweep ------------------------------------------------

/// Tokens appended to every truncation, inserted at every boundary, and
/// put in place of every token.
const COMPLETIONS: [&str; 32] = [
    ",",
    ")",
    "(",
    ";",
    "x",
    "1",
    "'s'",
    "NULL",
    "AS",
    "ON",
    "TO",
    "DO",
    "END",
    "BEGIN",
    "ATOMIC",
    "ORDER BY",
    "VARIADIC",
    "OUT",
    "*",
    "=",
    "INSTEAD",
    "ALSO",
    "NOTHING",
    "SELECT 1",
    "RETURN 1",
    "NOTIFY n",
    "WHERE x",
    "UNION SELECT 1",
    ".",
    "AND",
    "BASETYPE = int",
    "%TYPE",
];

/// The texts of `sql`'s tokens (comments dropped), by the oracle's scanner.
fn token_texts(sql: &str) -> Vec<String> {
    let scanned = pg_query::scan(sql).expect("oracle scans the statement");
    scanned
        .tokens
        .iter()
        .filter_map(|t| {
            let text = sql.get(usize::try_from(t.start).ok()?..usize::try_from(t.end).ok()?)?;
            (!text.starts_with("--") && !text.starts_with("/*")).then(|| text.to_owned())
        })
        .collect()
}

/// Every mutant of the statement whose tokens are `toks`: each truncation,
/// deletion, duplication and adjacent swap of a token, and each completion
/// in place of a token, after a truncation, and inserted with the rest
/// kept (so a prefix is completed, never only cut).
fn mutants(toks: &[String]) -> Vec<String> {
    let join = |v: &[&str]| v.join(" ");
    let all: Vec<&str> = toks.iter().map(String::as_str).collect();
    let n = all.len();
    let mut out = Vec::new();
    for i in 0..n {
        out.push(join(&all[..=i]));
        let mut v = all.clone();
        v.remove(i);
        out.push(join(&v));
        let mut v = all.clone();
        v.insert(i, all[i]);
        out.push(join(&v));
        if i + 1 < n {
            let mut v = all.clone();
            v.swap(i, i + 1);
            out.push(join(&v));
        }
        for c in COMPLETIONS {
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
    }
    out
}

/// What a sweep found: the count of each bucket, the failures, and the
/// count of each Unsupported feature (what pg-parser did not build).
type SweepResult = (
    BTreeMap<&'static str, usize>,
    Vec<String>,
    BTreeMap<String, usize>,
);

fn sweep(cases: &[String]) -> SweepResult {
    let mut counts = BTreeMap::new();
    let mut failures = Vec::new();
    let mut unbuilt = BTreeMap::new();
    for sql in cases {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        if let Err(pg_parser::Error::Unsupported { feature, .. }) = &pure {
            *unbuilt.entry(feature.clone()).or_default() += 1;
        }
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
    (counts, failures, unbuilt)
}

/// Every mutant of every [`VALID`] and [`INVALID`] statement: no
/// mismatch, no fail-open, no oracle error. A mutant may be Unsupported
/// (fail-closed); each feature is printed with its count.
#[test]
fn mutation_sweep_has_no_mismatch_or_fail_open() {
    let mut cases: Vec<String> = VALID
        .iter()
        .chain(INVALID)
        .flat_map(|s| mutants(&token_texts(s)))
        .collect();
    cases.sort();
    cases.dedup();
    let threads = 8;
    let chunk = cases.len().div_ceil(threads);
    let results: Vec<SweepResult> = std::thread::scope(|s| {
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
    let mut unbuilt: BTreeMap<String, usize> = BTreeMap::new();
    for (c, f, u) in results {
        for (k, v) in c {
            *counts.entry(k).or_default() += v;
        }
        failures.extend(f);
        for (k, v) in u {
            *unbuilt.entry(k).or_default() += v;
        }
    }
    println!("W3-d mutation sweep: {} cases: {counts:?}", cases.len());
    for (feature, n) in &unbuilt {
        println!("  unsupported {n}: {feature}");
    }
    failures.truncate(200);
    assert!(
        failures.is_empty(),
        "failing mutants (first {}):\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Most Unsupported mutants leave this track's grammar: a `;` or a
    // token put before the object keyword makes a statement the router
    // does not build (printed above).
    let equal = counts.get("equal").copied().unwrap_or(0);
    assert!(
        equal * 100 > cases.len() * 85,
        "{equal} of {} equal",
        cases.len()
    );
}

// ---- depth -------------------------------------------------------------

/// Nested bodies and deep expressions in rules and bodies, compared with
/// the oracle where it gives a verdict: equal, or pg-parser at its bound.
#[test]
fn nested_forms_are_equal_or_depth() {
    // Each nested body adds three `Node`s to the tree and opens three
    // levels, so pg-parser stops exactly where the oracle's tree passes
    // `max_depth`: 86 bodies are equal, 87 are the depth bucket.
    for (n, want) in [
        (1, Outcome::Equal),
        (2, Outcome::Equal),
        (5, Outcome::Equal),
        (10, Outcome::Equal),
        (50, Outcome::Equal),
        (86, Outcome::Equal),
        (87, Outcome::Depth),
        (120, Outcome::Depth),
    ] {
        for sql in [
            nested_atomic(n, "SELECT 1"),
            nested_atomic(n, "RETURN 1"),
            nested_atomic(n, "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; NOTIFY n)"),
        ] {
            for outcome in check_parse_block(&sql) {
                assert_eq!(outcome, want, "{n}: {sql:.120}");
            }
        }
    }
    let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    for n in [10, 255, 300, 2000] {
        for sql in [
            format!(
                "CREATE RULE r AS ON INSERT TO t WHERE {} DO NOTHING",
                deep(n)
            ),
            format!(
                "CREATE RULE r AS ON INSERT TO t DO (SELECT {}; SELECT 1)",
                deep(n)
            ),
            format!("CREATE RULE r AS ON INSERT TO t DO INSTEAD {}", deep(n)),
            format!("CREATE FUNCTION f() BEGIN ATOMIC RETURN {}; END", deep(n)),
            format!("CREATE FUNCTION f() BEGIN ATOMIC SELECT {}; END", deep(n)),
            format!(
                "CREATE AGGREGATE a(int) (sfunc = f, initcond = {})",
                deep(n)
            ),
            format!("CREATE AGGREGATE a(numeric({})) (sfunc = f)", deep(n)),
        ] {
            for outcome in check_parse_block(&sql) {
                assert!(
                    matches!(outcome, Outcome::Equal | Outcome::Depth),
                    "{n}: {sql:.100}: {outcome:?}"
                );
            }
        }
    }
}

/// `n` `CREATE FUNCTION ... BEGIN ATOMIC` bodies nested in one another,
/// the innermost holding `inner;`.
fn nested_atomic(n: usize, inner: &str) -> String {
    let open = "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC ";
    let mut sql = String::new();
    for _ in 0..n {
        sql.push_str(open);
    }
    sql.push_str(inner);
    sql.push(';');
    for i in 0..n {
        sql.push_str(" END");
        if i + 1 < n {
            sql.push(';');
        }
    }
    sql
}

// ---- the 256 KiB stack probe ----------------------------------------------

/// The stack of the contract: what the depth tests of crates/pg-parser
/// and ddl_stack.rs use.
const SMALL_STACK: usize = 256 * 1024;

/// The variable that makes [`agg_rule_atomic_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_W3D_STACK_CASE";

/// The shapes: a name and the SQL at `n` levels. `{q}` is `n` nested
/// parentheses around `1`; `{a}` is `n` nested `BEGIN ATOMIC` bodies.
const SHAPES: &[(&str, &str)] = &[
    ("atomic_nested", "{a}SELECT 1"),
    ("atomic_nested_return", "{a}RETURN 1"),
    (
        "atomic_nested_rule",
        "{a}CREATE RULE r AS ON INSERT TO t DO (SELECT 1; NOTIFY n)",
    ),
    (
        "atomic_return_q",
        "CREATE FUNCTION f() BEGIN ATOMIC RETURN {q}; END",
    ),
    (
        "atomic_select_q",
        "CREATE FUNCTION f() BEGIN ATOMIC SELECT {q}; END",
    ),
    (
        "atomic_two_q",
        "CREATE FUNCTION f() BEGIN ATOMIC CREATE FUNCTION g() BEGIN ATOMIC SELECT {q}; END; END",
    ),
    (
        "rule_where_q",
        "CREATE RULE r AS ON INSERT TO t WHERE {q} DO NOTHING",
    ),
    (
        "rule_action_q",
        "CREATE RULE r AS ON INSERT TO t DO INSTEAD SELECT {q}",
    ),
    (
        "rule_multi_q",
        "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; UPDATE u SET a = {q})",
    ),
    (
        "rule_paren_select_q",
        "CREATE RULE r AS ON INSERT TO t DO ((SELECT {q}) UNION SELECT 1)",
    ),
    (
        "rule_in_atomic_q",
        "CREATE FUNCTION f() BEGIN ATOMIC CREATE RULE r AS ON INSERT TO t DO (SELECT {q}); END",
    ),
    (
        "aggregate_stype_q",
        "CREATE AGGREGATE a(int) (sfunc = f, stype = numeric({q}))",
    ),
    (
        "aggregate_typmod_q",
        "CREATE AGGREGATE a(numeric({q})) (sfunc = f)",
    ),
];

/// The SQL of shape `shape` at `n` levels.
fn shape_sql(shape: &str, n: usize) -> String {
    let q = format!("{}1{}", "(".repeat(n), ")".repeat(n));
    if let Some(inner) = shape.strip_prefix("{a}") {
        return nested_atomic(n, inner);
    }
    shape.replace("{q}", &q)
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<shape index> <n> <stack bytes>`), parse that case on a thread of
/// that stack, drop the tree there, and print the outcome. Without it (a
/// normal test run) it does nothing.
#[test]
fn agg_rule_atomic_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let mut parts = case.split(' ').map(|s| s.parse::<usize>().expect("number"));
    let (Some(shape), Some(n), Some(stack)) = (parts.next(), parts.next(), parts.next()) else {
        panic!("case {case:?}");
    };
    let sql = shape_sql(SHAPES[shape].1, n);
    let outcome = std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || match pg_parser::parse(&sql) {
            Ok(_) => "Ok".to_owned(),
            Err(e) => format!("{e:?}"),
        })
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked");
    println!("OUTCOME {outcome}");
}

/// Parse shape `shape` at `n` levels on a `stack`-byte thread in a child
/// process: `Some` of `"Ok"` or the error's `Debug` text, `None` if the
/// child died (a stack overflow aborts it).
fn outcome_in_child(shape: usize, n: usize, stack: usize) -> Option<String> {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "agg_rule_atomic_stack_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STACK_CASE, format!("{shape} {n} {stack}"))
        .output()
        .expect("run the child test");
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let outcome = stdout
        .lines()
        .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
        .unwrap_or_else(|| panic!("shape {shape} x{n}: no outcome in {stdout}"));
    Some(outcome.to_owned())
}

/// Each shape at 3 levels is SQL the oracle accepts, with the same tree:
/// so the deep cases reach the nesting, and no early syntax error passes
/// them for free.
#[test]
fn stack_shapes_are_valid_sql() {
    for (name, shape) in SHAPES {
        let sql = shape_sql(shape, 3);
        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
        assert!(oracle.is_ok(), "{name}: the oracle rejects {sql:?}");
        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
        assert_eq!(classify(&sql, &oracle, &pure), Outcome::Equal, "{name}");
    }
}

/// The contract: every shape at `max_depth`, `max_depth + 1` and 4 times
/// `max_depth` on a 256 KiB thread is `Ok` or `RecursionLimit`, never a
/// crash or another error; and each nested-body shape reaches the bound.
#[test]
fn stack_shapes_fail_closed_on_a_256_kib_stack() {
    assert_shapes_fail_closed(SMALL_STACK);
}

/// The margin: the same on ddl_stack.rs's debug canary stack (224 KiB),
/// so a frame that grows on these paths fails here before it can
/// overflow 256 KiB. Measured (aarch64 macOS, rustc 1.100, 2026-12-27),
/// the smallest 16 KiB-page stack each shape fits at 256 and 257 levels:
/// 161 KiB for the nested bodies (86 bodies at the bound), 177 to 193
/// KiB for the rest, as the `SELECT` baseline of ddl_stack.rs.
#[test]
fn stack_shapes_fit_the_canary_stack() {
    let canary = if cfg!(debug_assertions) {
        224 * 1024
    } else {
        96 * 1024
    };
    assert_shapes_fail_closed(canary);
}

/// Every shape at `max_depth`, `max_depth + 1` and 4 times `max_depth` on
/// a `stack`-byte thread, in child processes on up to 8 workers.
fn assert_shapes_fail_closed(stack: usize) {
    let max = pg_parser::ParserOptions::default().max_depth;
    let cases: Vec<(usize, usize)> = (0..SHAPES.len())
        .flat_map(|shape| [(shape, max), (shape, max + 1), (shape, 4 * max)])
        .collect();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let outcomes: Vec<(usize, Option<String>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(shape, n)) = cases.get(i) else {
                            break out;
                        };
                        out.push((i, outcome_in_child(shape, n, stack)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a shape worker panicked"))
            .collect()
    });
    assert_eq!(outcomes.len(), cases.len(), "every case ran");
    let limit = format!("RecursionLimit {{ limit: {max},");
    let mut failures = Vec::new();
    for (i, outcome) in &outcomes {
        let (shape, n) = cases[*i];
        let name = SHAPES[shape].0;
        match outcome {
            None => failures.push(format!(
                "{name} x{n}: the child died, so the parser overflowed its stack"
            )),
            Some(o) if o.starts_with(&limit) => {}
            Some(o) if o == "Ok" && !(name.starts_with("atomic_nested") && n > max) => {}
            Some(o) => failures.push(format!("{name} x{n}: {o} (want Ok or RecursionLimit)")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
