//! V1-a: the last PG17.4 regress DDL forms (parser/ddl/tablespace.rs and
//! parser/ddl/schema_obj.rs) against the oracle: `CREATE TABLESPACE`,
//! `ALTER TABLESPACE`, `ALTER TABLE|INDEX|MATERIALIZED VIEW ALL IN
//! TABLESPACE`, `ALTER TEXT SEARCH DICTIONARY|CONFIGURATION`, `ALTER
//! COLLATION ... REFRESH VERSION`, `ALTER EXTENSION ... ADD|DROP`, `CREATE
//! DATABASE` and `ALTER LARGE OBJECT ... OWNER TO`.
//!
//! - every [`POSITIVE`] statement parses to the oracle's tree, alone and
//!   all in one input;
//! - every [`NEGATIVE`] statement is rejected by both, by pg-parser as a
//!   syntax error;
//! - a token mutation sweep of the positives and a keyword sweep of their
//!   name slots: no mismatch, no fail-open, no oracle error, and no
//!   Unsupported where the oracle accepts;
//! - the statements that can hold an expression (a type modifier) fail
//!   closed at `max_depth` on a 256 KiB stack, one child process per case.

use pg_parser_oracle::{classify, diff_parse, Outcome};

const POSITIVE: &[&str] = &[
    // CREATE TABLESPACE
    "CREATE TABLESPACE t LOCATION '/x'",
    "CREATE TABLESPACE t OWNER r LOCATION ''",
    "CREATE TABLESPACE t OWNER CURRENT_USER LOCATION '/x' WITH (random_page_cost = 1.0, seq_page_cost = 2, a)",
    "CREATE TABLESPACE \"T\" OWNER public LOCATION E'/a\\\\b' WITH (toast.a = 'b', c = numeric(1, 2))",
    "CREATE TABLESPACE owner OWNER location LOCATION $$x$$",
    "CREATE TABLESPACE t LOCATION U&'\\0061'",
    // ALTER TABLESPACE
    "ALTER TABLESPACE t SET (random_page_cost = 1.0)",
    "ALTER TABLESPACE t SET (a = -1, b = true, c = on, d = 'x', e = int)",
    "ALTER TABLESPACE t RESET (random_page_cost, seq_page_cost)",
    "ALTER TABLESPACE t RESET (a = 1)",
    "ALTER TABLESPACE t RENAME TO u",
    "ALTER TABLESPACE t OWNER TO SESSION_USER",
    "ALTER TABLESPACE set SET (reset = 1)",
    // ALTER ... ALL IN TABLESPACE
    "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE b",
    "ALTER TABLE ALL IN TABLESPACE a OWNED BY r, CURRENT_ROLE, public SET TABLESPACE b NOWAIT",
    "ALTER INDEX ALL IN TABLESPACE a SET TABLESPACE b NOWAIT",
    "ALTER INDEX ALL IN TABLESPACE a OWNED BY r SET TABLESPACE b",
    "ALTER MATERIALIZED VIEW ALL IN TABLESPACE a OWNED BY set SET TABLESPACE b",
    "ALTER MATERIALIZED VIEW ALL IN TABLESPACE nowait SET TABLESPACE nowait NOWAIT",
    // ALTER TEXT SEARCH
    "ALTER TEXT SEARCH DICTIONARY d (StopWords = english, Accept = false)",
    "ALTER TEXT SEARCH DICTIONARY s.d (dictfile = ispell_sample, AffFile = 'x', a)",
    "ALTER TEXT SEARCH DICTIONARY d RENAME TO e",
    "ALTER TEXT SEARCH DICTIONARY d OWNER TO r",
    "ALTER TEXT SEARCH DICTIONARY d SET SCHEMA s",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word, asciiword WITH simple, s.english_stem",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR word WITH simple",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE a.b WITH c",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR w, replace REPLACE a WITH b.c",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR replace REPLACE replace WITH replace",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR w WITH time",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR w WITH ordinality, time",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE a WITH time",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR word, asciiword",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING IF EXISTS FOR word",
    "ALTER TEXT SEARCH CONFIGURATION c RENAME TO d",
    "ALTER TEXT SEARCH CONFIGURATION s.c OWNER TO CURRENT_USER",
    "ALTER TEXT SEARCH CONFIGURATION c SET SCHEMA s",
    "ALTER TEXT SEARCH PARSER p RENAME TO q",
    "ALTER TEXT SEARCH TEMPLATE t SET SCHEMA s",
    // ALTER COLLATION
    "ALTER COLLATION c REFRESH VERSION",
    "ALTER COLLATION s.\"C\" REFRESH VERSION",
    "ALTER COLLATION c RENAME TO d",
    "ALTER COLLATION c OWNER TO r",
    "ALTER COLLATION c SET SCHEMA s",
    // ALTER EXTENSION
    "ALTER EXTENSION e ADD TABLE s.t",
    "ALTER EXTENSION e DROP MATERIALIZED VIEW v",
    "ALTER EXTENSION e ADD FOREIGN TABLE f",
    "ALTER EXTENSION e ADD SEQUENCE s",
    "ALTER EXTENSION e DROP VIEW v",
    "ALTER EXTENSION e ADD TEXT SEARCH CONFIGURATION c",
    "ALTER EXTENSION e DROP STATISTICS s.x",
    "ALTER EXTENSION e ADD SCHEMA s",
    "ALTER EXTENSION e ADD ACCESS METHOD a",
    "ALTER EXTENSION e ADD EVENT TRIGGER t",
    "ALTER EXTENSION e ADD FOREIGN DATA WRAPPER w",
    "ALTER EXTENSION e ADD PROCEDURAL LANGUAGE l",
    "ALTER EXTENSION e DROP LANGUAGE l",
    "ALTER EXTENSION e ADD SERVER s",
    "ALTER EXTENSION e ADD PUBLICATION p",
    "ALTER EXTENSION e ADD DATABASE d",
    "ALTER EXTENSION e ADD ROLE r",
    "ALTER EXTENSION e ADD SUBSCRIPTION s",
    "ALTER EXTENSION e ADD TABLESPACE t",
    "ALTER EXTENSION e ADD EXTENSION x",
    "ALTER EXTENSION e ADD AGGREGATE a(*)",
    "ALTER EXTENSION e ADD AGGREGATE s.a(int ORDER BY text)",
    "ALTER EXTENSION e DROP CAST (int AS text)",
    "ALTER EXTENSION e ADD DOMAIN s.d",
    "ALTER EXTENSION e ADD TYPE int[]",
    "ALTER EXTENSION e ADD TYPE numeric(10, 2)",
    "ALTER EXTENSION e ADD FUNCTION f(int, OUT text)",
    "ALTER EXTENSION e ADD FUNCTION s.f",
    "ALTER EXTENSION e ADD PROCEDURE p()",
    "ALTER EXTENSION e DROP ROUTINE r(a int)",
    "ALTER EXTENSION e ADD OPERATOR + (int, int)",
    "ALTER EXTENSION e ADD OPERATOR - (NONE, int)",
    "ALTER EXTENSION e ADD OPERATOR CLASS c USING btree",
    "ALTER EXTENSION e DROP OPERATOR FAMILY s.f USING hash",
    "ALTER EXTENSION e ADD TRANSFORM FOR int LANGUAGE sql",
    "ALTER EXTENSION add ADD TABLE drop",
    "ALTER EXTENSION e UPDATE TO '2.0'",
    "ALTER EXTENSION e UPDATE",
    "ALTER EXTENSION e SET SCHEMA s",
    // CREATE DATABASE
    "CREATE DATABASE d",
    "CREATE DATABASE d WITH",
    "CREATE DATABASE d WITH OWNER = r TEMPLATE template0 ENCODING 'UTF8' LOCALE_PROVIDER icu ICU_LOCALE 'en' CONNECTION LIMIT = -1 IS_TEMPLATE true ALLOW_CONNECTIONS false",
    "CREATE DATABASE d TABLESPACE DEFAULT LOCATION 'x' OID 1234 STRATEGY = wal_log LC_COLLATE = 'C' COLLATION_VERSION = '1.0' x 1.5",
    "CREATE DATABASE \"D\" owner on template off encoding = +1",
    // ALTER LARGE OBJECT
    "ALTER LARGE OBJECT 1 OWNER TO r",
    "ALTER LARGE OBJECT 4294967295 OWNER TO public",
    "ALTER LARGE OBJECT -1 OWNER TO CURRENT_USER",
    "ALTER LARGE OBJECT +1.5e3 OWNER TO r",
    "ALTER LARGE OBJECT 0x10 OWNER TO \"None\"",
];

const NEGATIVE: &[&str] = &[
    // CREATE TABLESPACE
    "CREATE TABLESPACE t",
    "CREATE TABLESPACE t LOCATION x",
    "CREATE TABLESPACE t OWNER location 'x'",
    "CREATE TABLESPACE t LOCATION 'x' WITH a",
    "CREATE TABLESPACE t LOCATION 'x' WITH ()",
    "CREATE TABLESPACE t LOCATION 'x' WITH (a = 1) x",
    "CREATE OR REPLACE TABLESPACE t LOCATION 'x'",
    "CREATE TEMP TABLESPACE t LOCATION 'x'",
    "CREATE TABLESPACE IF NOT EXISTS t LOCATION 'x'",
    "CREATE TABLESPACE s.t LOCATION 'x'",
    "CREATE TABLESPACE t OWNER none LOCATION 'x'",
    "CREATE TABLESPACE t OWNER TO r LOCATION 'x'",
    // ALTER TABLESPACE
    "ALTER TABLESPACE t",
    "ALTER TABLESPACE t SET a = 1",
    "ALTER TABLESPACE t RESET ()",
    "ALTER TABLESPACE t SET SCHEMA s",
    "ALTER TABLESPACE t OWNER r",
    "ALTER TABLESPACE t RENAME u",
    "ALTER TABLESPACE IF EXISTS t RENAME TO u",
    "ALTER TABLESPACE t SET (a.b.c = 1)",
    "ALTER TABLESPACE t SET (a = 1) RESET (b)",
    "ALTER TABLESPACE s.t RENAME TO u",
    "ALTER TABLESPACE t DEPENDS ON EXTENSION e",
    // ALTER ... ALL IN TABLESPACE
    "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE b CASCADE",
    "ALTER TABLE ALL IN a SET TABLESPACE b",
    "ALTER TABLE ALL TABLESPACE a SET TABLESPACE b",
    "ALTER TABLE ALL IN TABLESPACE a OWNED r SET TABLESPACE b",
    "ALTER TABLE ALL IN TABLESPACE a OWNED BY SET TABLESPACE b",
    "ALTER TABLE ALL IN TABLESPACE a OWNED BY r",
    "ALTER TABLE ALL IN TABLESPACE a SET b",
    "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE",
    "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE b.c",
    "ALTER TABLE ALL IN TABLESPACE a.b SET TABLESPACE c",
    "ALTER TABLE ALL IN TABLESPACE a OWNED BY none SET TABLESPACE b",
    "ALTER TABLE IF EXISTS ALL IN TABLESPACE a SET TABLESPACE b",
    "ALTER VIEW ALL IN TABLESPACE a SET TABLESPACE b",
    "ALTER FOREIGN TABLE ALL IN TABLESPACE a SET TABLESPACE b",
    "ALTER SEQUENCE ALL IN TABLESPACE a SET TABLESPACE b",
    "ALTER INDEX ALL IN TABLESPACE a SET TABLESPACE b NOWAIT NOWAIT",
    // ALTER TEXT SEARCH
    "ALTER TEXT SEARCH DICTIONARY d",
    "ALTER TEXT SEARCH DICTIONARY d ()",
    "ALTER TEXT SEARCH DICTIONARY d (a) x",
    "ALTER TEXT SEARCH DICTIONARY d ADD MAPPING FOR w WITH x",
    "ALTER TEXT SEARCH PARSER p (a = 1)",
    "ALTER TEXT SEARCH TEMPLATE t (a = 1)",
    "ALTER TEXT SEARCH TEMPLATE t OWNER TO r",
    "ALTER TEXT SEARCH PARSER p OWNER TO r",
    "ALTER TEXT SEARCH CONFIGURATION c (a = 1)",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING word WITH simple",
    "ALTER TEXT SEARCH CONFIGURATION c ADD word WITH simple",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word simple",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word WITH",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR a.b WITH x",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING REPLACE a WITH b",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE a WITH b, c",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE a, b WITH c",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR w REPLACE a",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING WITH x",
    "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR w WITH x",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING IF FOR w",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR a.b",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING w",
    "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR w CASCADE",
    // ALTER COLLATION
    "ALTER COLLATION c",
    "ALTER COLLATION c REFRESH",
    "ALTER COLLATION c REFRESH VERSION 1",
    "ALTER COLLATION c VERSION",
    "ALTER COLLATION IF EXISTS c REFRESH VERSION",
    "ALTER COLLATION c DEPENDS ON EXTENSION e",
    // ALTER EXTENSION
    "ALTER EXTENSION e",
    "ALTER EXTENSION e ADD COLUMN t.a",
    "ALTER EXTENSION e ADD CONSTRAINT c ON t",
    "ALTER EXTENSION e ADD POLICY p ON t",
    "ALTER EXTENSION e ADD RULE r ON t",
    "ALTER EXTENSION e ADD TRIGGER t ON x",
    "ALTER EXTENSION e ADD LARGE OBJECT 1",
    "ALTER EXTENSION e ADD TABLE",
    "ALTER EXTENSION e ADD SCHEMA a.b",
    "ALTER EXTENSION e ADD TABLE t, u",
    "ALTER EXTENSION e ADD SEQUENCE s, VIEW v",
    "ALTER EXTENSION e ADD t",
    "ALTER EXTENSION e DROP TABLE t CASCADE",
    "ALTER EXTENSION e DROP IF EXISTS TABLE t",
    "ALTER EXTENSION e ADD CAST (int)",
    "ALTER EXTENSION e RENAME TO f",
    "ALTER EXTENSION e OWNER TO r",
    "ALTER EXTENSION e ADD OPERATOR CLASS c",
    "ALTER EXTENSION e ADD TRANSFORM FOR int",
    "ALTER EXTENSION e ADD FUNCTION",
    "ALTER EXTENSION e ADD ACCESS t",
    "ALTER EXTENSION s.e ADD TABLE t",
    "ALTER EXTENSION IF EXISTS e ADD TABLE t",
    "ALTER EXTENSION e SET x",
    "ALTER EXTENSION e ADD",
    // CREATE DATABASE
    "CREATE DATABASE",
    "CREATE DATABASE s.d",
    "CREATE DATABASE d collation x",
    "CREATE DATABASE d OWNER",
    "CREATE DATABASE d x null",
    "CREATE DATABASE d x = select",
    "CREATE DATABASE d CONNECTION 1",
    "CREATE DATABASE d x $1",
    "CREATE DATABASE d x - y",
    "CREATE OR REPLACE DATABASE d",
    "CREATE TEMP DATABASE d",
    "CREATE DATABASE IF NOT EXISTS d",
    "CREATE DATABASE d WITH WITH",
    "CREATE DATABASE d (a = 1)",
    // ALTER LARGE OBJECT
    "ALTER LARGE OBJECT x OWNER TO r",
    "ALTER LARGE OBJECT 1 OWNER r",
    "ALTER LARGE OBJECT 1 RENAME TO x",
    "ALTER LARGE OBJECT 1",
    "ALTER LARGE 1 OWNER TO r",
    "ALTER LARGE OBJECT '1' OWNER TO r",
    "ALTER LARGE OBJECT 1 OWNER TO none",
    "ALTER LARGE OBJECT 1 OWNER TO \"none\"",
    "ALTER LARGE OBJECT - OWNER TO r",
    "ALTER LARGE OBJECT 1, 2 OWNER TO r",
    "ALTER LARGE OBJECT 1 OWNER TO r CASCADE",
];

fn assert_equal(sql: &str) {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql:?}: {diff:?}"
    );
}

#[test]
fn catalog_tail_trees_match() {
    for sql in POSITIVE {
        assert_equal(sql);
        let tree = pg_parser::parse(sql).expect("accepted above");
        assert_eq!(tree.protobuf.stmts.len(), 1, "{sql:?}");
    }
    // Compare statement offsets and lengths as well as each statement's tree.
    let all = format!("  {};\n", POSITIVE.join("; /* next */\n"));
    assert_equal(&all);
    let tree = pg_parser::parse(&all).expect("accepted above");
    assert_eq!(tree.protobuf.stmts.len(), POSITIVE.len());
}

#[test]
fn catalog_tail_rejects_invalid_forms() {
    for sql in NEGATIVE {
        assert!(
            matches!(pg_query::parse(sql), Err(pg_query::Error::Parse(_))),
            "the oracle must reject {sql:?}"
        );
        assert!(
            matches!(pg_parser::parse(sql), Err(pg_parser::Error::Syntax { .. })),
            "expected Syntax: {sql:?}: {:?}",
            pg_parser::parse(sql)
        );
    }
}

/// The token texts of `sql`, by pg-parser's scanner (exact parity with
/// the oracle's, `scan` mode).
fn token_texts(sql: &str) -> Vec<&str> {
    let scan = pg_parser::scan(sql).expect("scan fixture");
    scan.tokens
        .iter()
        .map(|t| &sql[t.start as usize..t.end as usize])
        .collect()
}

/// Every case classified as `check --mode parse` does. A failure is a
/// mismatch, a fail-open, an oracle error, a depth result (nothing here
/// nests), or an Unsupported where the oracle accepts. An Unsupported
/// where the oracle rejects is fail-closed (a shared reader, such as an
/// expression's, may give it), so it is counted by its feature text,
/// not failed.
fn sweep(name: &str, cases: &std::collections::BTreeSet<String>, min: usize) {
    let mut failures = Vec::new();
    let mut equal = 0;
    let mut rejections = std::collections::BTreeMap::<String, usize>::new();
    for sql in cases {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        match classify(sql, &oracle, &pure) {
            Outcome::Equal => equal += 1,
            Outcome::Unsupported if oracle.is_err() => {
                if let Err(pg_parser::Error::Unsupported { feature, .. }) = &pure {
                    *rejections.entry(feature.clone()).or_default() += 1;
                }
            }
            outcome => failures.push(format!("{sql:?}: {outcome:?}")),
        }
    }
    println!(
        "{name}: cases={} equal={equal} unsupported-rejections={} failures={}",
        cases.len(),
        rejections.values().sum::<usize>(),
        failures.len()
    );
    for (feature, n) in &rejections {
        println!("  {n} rejected as Unsupported: {feature}");
    }
    assert!(cases.len() >= min, "{name}: too few cases: {}", cases.len());
    assert!(
        failures.is_empty(),
        "{name}: {} / {} cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Each prefix (alone and completed with a few tokens: a sweep of
/// prefixes alone cannot see a false accept), each single-token deletion,
/// duplication and adjacent swap of every positive.
#[test]
fn catalog_tail_token_mutations_match() {
    let mut cases = std::collections::BTreeSet::new();
    for sql in POSITIVE {
        let tokens = token_texts(sql);
        for i in 0..=tokens.len() {
            for suffix in [
                "", "x", "1", "-1", "'s'", "(", ")", ",", "x)", "a.b", "NOT", "WITH x", "FOR x",
                "TO r", "(a = 1)",
            ] {
                cases.insert(format!("{} {suffix}", tokens[..i].join(" ")));
            }
        }
        for i in 0..tokens.len() {
            let mut deleted = tokens.clone();
            deleted.remove(i);
            cases.insert(deleted.join(" "));
            let mut doubled = tokens.clone();
            doubled.insert(i, tokens[i]);
            cases.insert(doubled.join(" "));
            if i + 1 < tokens.len() {
                let mut swapped = tokens.clone();
                swapped.swap(i, i + 1);
                cases.insert(swapped.join(" "));
            }
        }
    }
    sweep("token mutations", &cases, 10_000);
}

/// Every keyword (and a Unicode-escaped identifier) in each name, role,
/// option and object-kind slot: slot-restricted keywords (`ColId`,
/// `ColLabel`, `RoleSpec`, `createdb_opt_name`, `NonReservedWord`) and the
/// `WITH_LA` lookahead (`WITH time`).
#[test]
fn catalog_tail_keyword_slots_match() {
    let mut cases = std::collections::BTreeSet::new();
    for k in pg_parser::keywords::KEYWORDS
        .iter()
        .map(|k| k.name)
        .chain(["U&\"\\0061\"", "\"x\""])
    {
        for sql in [
            format!("CREATE TABLESPACE {k} LOCATION 'x'"),
            format!("CREATE TABLESPACE t OWNER {k} LOCATION 'x'"),
            format!("CREATE TABLESPACE t LOCATION 'x' WITH ({k} = 1, {k}.{k})"),
            format!("CREATE TABLESPACE t LOCATION 'x' WITH (a = {k})"),
            format!("ALTER TABLESPACE {k} SET (a = 1)"),
            format!("ALTER TABLESPACE t {k} (a)"),
            format!("ALTER TABLESPACE t OWNER TO {k}"),
            format!("ALTER TABLE ALL IN TABLESPACE {k} OWNED BY {k} SET TABLESPACE {k}"),
            format!("ALTER INDEX ALL IN TABLESPACE a SET TABLESPACE b {k}"),
            format!("ALTER {k} ALL IN TABLESPACE a SET TABLESPACE b"),
            format!("ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR {k} WITH {k}"),
            format!(
                "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR a, {k} REPLACE {k} WITH {k}"
            ),
            format!("ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE {k}.{k} WITH a"),
            format!("ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR {k}"),
            format!("ALTER TEXT SEARCH CONFIGURATION {k} {k} MAPPING FOR a WITH b"),
            format!("ALTER TEXT SEARCH DICTIONARY {k} ({k} = {k})"),
            format!("ALTER TEXT SEARCH {k} a (b = 1)"),
            format!("ALTER COLLATION {k} REFRESH VERSION"),
            format!("ALTER COLLATION c {k} VERSION"),
            format!("ALTER EXTENSION {k} ADD TABLE {k}"),
            format!("ALTER EXTENSION e ADD {k} x"),
            format!("ALTER EXTENSION e DROP {k} {k} x"),
            format!("ALTER EXTENSION e DROP SCHEMA {k}"),
            format!("ALTER EXTENSION e {k} TABLE t"),
            format!("CREATE DATABASE {k} {k} = 1"),
            format!("CREATE DATABASE d WITH {k} {k}"),
            format!("CREATE DATABASE d x = {k}"),
            format!("ALTER LARGE OBJECT 1 OWNER TO {k}"),
            format!("ALTER LARGE OBJECT 1 {k} TO r"),
        ] {
            cases.insert(sql);
        }
    }
    sweep("keyword slots", &cases, 12_000);
}

// ---- depth and stack ---------------------------------------------------

/// The statements that hold an expression: a type modifier, in a
/// reloption's or a definition's `def_arg` (`func_type`) or in an
/// object's `Typename`.
const STACK_SHAPES: &[&str] = &[
    "CREATE TABLESPACE t LOCATION 'x' WITH (a = numeric({expr}))",
    "ALTER TABLESPACE t SET (a = numeric({expr}))",
    "ALTER TEXT SEARCH DICTIONARY d (a = numeric({expr}))",
    "ALTER EXTENSION e ADD TYPE numeric({expr})",
    "ALTER EXTENSION e ADD DOMAIN numeric({expr})",
    "ALTER EXTENSION e DROP CAST (numeric({expr}) AS int)",
    "ALTER EXTENSION e ADD FUNCTION f(numeric({expr}))",
    "ALTER EXTENSION e ADD AGGREGATE a(numeric({expr}))",
    "ALTER EXTENSION e ADD TRANSFORM FOR numeric({expr}) LANGUAGE sql",
];
const STACK_CASE: &str = "PG_PARSER_CATALOG_TAIL_STACK_CASE";
const STACK_EXPRESSIONS: &[(&str, &str)] =
    &[("(", ")"), ("1 + (", ")"), ("f(", ")"), ("(SELECT ", ")")];

fn deep_sql(shape: usize, expression: usize, n: usize) -> String {
    let (open, close) = STACK_EXPRESSIONS[expression];
    let expr = format!("{}1{}", open.repeat(n), close.repeat(n));
    STACK_SHAPES[shape].replace("{expr}", &expr)
}

/// Each shape at 3 levels is SQL the oracle accepts with pg-parser's tree,
/// so the deep cases reach the expression; and a small `max_depth` stops
/// each of them.
#[test]
fn catalog_tail_respects_custom_max_depth() {
    for shape in 0..STACK_SHAPES.len() {
        for expression in 0..STACK_EXPRESSIONS.len() {
            assert_equal(&deep_sql(shape, expression, 3));
            let sql = deep_sql(shape, expression, 20);
            let result = pg_parser::parser::parse_with_options(
                &sql,
                pg_parser::ParserOptions { max_depth: 8 },
            )
            .map(|r| r.protobuf.stmts.len());
            assert!(
                matches!(
                    result,
                    Err(pg_parser::Error::RecursionLimit { limit: 8, .. })
                ),
                "shape {shape}, expression {expression}: {result:?}"
            );
        }
    }
}

/// The child side of [`catalog_tail_fails_closed_on_256_kib_stack`]: with
/// [`STACK_CASE`] set (`<shape> <expression> <n>`), parse that case on a
/// 256 KiB thread and drop the tree there. `Ok` with one statement or
/// `RecursionLimit`; `RecursionLimit` at 1000 levels. Without it (a normal
/// run) it does nothing.
#[test]
fn catalog_tail_stack_child() {
    let Ok(case) = std::env::var(STACK_CASE) else {
        return;
    };
    let parts: Vec<usize> = case
        .split(' ')
        .map(|s| s.parse().expect("case number"))
        .collect();
    let [shape, expression, n] = parts[..] else {
        panic!("shape, expression and depth")
    };
    let sql = deep_sql(shape, expression, n);
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            // Never Debug-format a deep tree: a failed assertion must not
            // overflow inside the diagnostic itself.
            let result = pg_parser::parse(&sql).map(|r| r.protobuf.stmts.len());
            assert!(
                matches!(result, Ok(1) | Err(pg_parser::Error::RecursionLimit { .. })),
                "{result:?}"
            );
            if n >= 1000 {
                assert!(
                    matches!(result, Err(pg_parser::Error::RecursionLimit { .. })),
                    "{result:?}"
                );
            }
        })
        .expect("small-stack thread")
        .join()
        .expect("thread must not panic");
}

/// Every shape and expression at `max_depth`, `max_depth + 1` and 1000
/// levels, each in a child process: a stack overflow aborts the child, so
/// it fails here.
#[test]
fn catalog_tail_fails_closed_on_256_kib_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    for shape in 0..STACK_SHAPES.len() {
        for expression in 0..STACK_EXPRESSIONS.len() {
            for n in [max, max + 1, 1000] {
                let output =
                    std::process::Command::new(std::env::current_exe().expect("test binary"))
                        .args(["--exact", "catalog_tail_stack_child", "--nocapture"])
                        .env(STACK_CASE, format!("{shape} {expression} {n}"))
                        .output()
                        .expect("child process");
                // `--exact` with no match also exits 0: the child must
                // have run its one test.
                assert!(
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "shape {shape} expression {expression} depth {n}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
}
