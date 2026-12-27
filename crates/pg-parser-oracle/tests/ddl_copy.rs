//! Exact PG17 COPY grammar, including options whose validation happens at execution.

mod common;

use common::stack::{self, Depth};
use pg_parser::{Error, ParserOptions};
use pg_parser_oracle::diff_parse;

fn equal(sql: &str) {
    let diff = diff_parse(sql);
    assert!(
        diff.oracle_ok && diff.pure_ok && diff.matched,
        "{sql}: {diff:?}"
    );
}

fn rejected(sql: &str) {
    let oracle = pg_query::parse(sql);
    assert!(
        matches!(oracle, Err(pg_query::Error::Parse(_))),
        "{sql}: {oracle:?}"
    );
    let pure = pg_parser::parse(sql);
    assert!(matches!(pure, Err(Error::Syntax { .. })), "{sql}: {pure:?}");
}

#[test]
fn copy_relations_directions_files_and_where() {
    for relation in [
        "t",
        "public.t",
        "db.public.t",
        "\"T\" (a, \"B\")",
        "t (\"binary\", header)",
    ] {
        for direction in ["FROM", "TO"] {
            for file in [
                "STDIN",
                "STDOUT",
                "'/tmp/data'",
                "E'data\\tfile'",
                "$$data$$",
                "U&'d\\0061ta'",
            ] {
                equal(&format!("COPY {relation} {direction} {file}"));
            }
            equal(&format!("COPY {relation} {direction} PROGRAM 'cat'"));
        }
    }
    for sql in [
        "COPY t FROM STDIN WHERE a > 0 AND b IS NOT NULL",
        "COPY t(a) FROM STDOUT WITH (FORMAT csv) WHERE EXISTS (SELECT 1)",
        "COPY t FROM '' WHERE a IN (SELECT b FROM s)",
        "COPY t FROM PROGRAM '' WHERE true",
        "COPY t FROM STDIN WHERE 1; COPY t TO STDOUT;",
        "/* π */ COPY \"表\" (U&\"\\0061\") FROM U&'f\\0069le' WHERE a = 'é';",
    ] {
        equal(sql);
    }
}

#[test]
fn copy_preparable_queries() {
    for query in [
        "SELECT 1",
        "SELECT",
        "(SELECT a FROM t WHERE a > 0 ORDER BY a LIMIT 2)",
        "SELECT 1 UNION SELECT 2",
        "VALUES (1), (2)",
        "TABLE public.t",
        "INSERT INTO t VALUES (1) RETURNING *",
        "INSERT INTO t SELECT 1 RETURNING a",
        "UPDATE t SET a = 1 WHERE b = 2 RETURNING a",
        "DELETE FROM t WHERE a = 1 RETURNING *",
        "MERGE INTO t USING s ON t.a = s.a WHEN MATCHED THEN DELETE RETURNING *",
        "MERGE INTO t USING s ON t.a = s.a WHEN MATCHED THEN DELETE",
        "WITH w AS (SELECT 1) SELECT * FROM w",
        "WITH w AS (SELECT 1) INSERT INTO t SELECT * FROM w RETURNING *",
        "WITH w AS (SELECT 1) UPDATE t SET a = 1 RETURNING *",
        "WITH w AS (SELECT 1) DELETE FROM t RETURNING *",
    ] {
        for destination in ["STDOUT", "PROGRAM 'cat'"] {
            equal(&format!(
                "COPY ({query}) TO {destination} WITH (FORMAT csv, HEADER MATCH)"
            ));
        }
    }
}

#[test]
fn copy_legacy_options() {
    for option in [
        "BINARY",
        "FREEZE",
        "CSV",
        "HEADER",
        "DELIMITER ','",
        "DELIMITER AS ','",
        "NULL ''",
        "NULL AS 'NULL'",
        "QUOTE 'q'",
        "QUOTE AS 'q'",
        "ESCAPE 'e'",
        "ESCAPE AS 'e'",
        "FORCE QUOTE a,b",
        "FORCE QUOTE *",
        "FORCE NOT NULL a,b",
        "FORCE NOT NULL *",
        "FORCE NULL a,b",
        "FORCE NULL *",
        "ENCODING 'UTF8'",
        "CSV HEADER QUOTE AS 'q' ESCAPE 'e' FORCE QUOTE a,b FORCE NOT NULL * FORCE NULL a,b",
        "BINARY BINARY CSV FREEZE FREEZE HEADER HEADER",
    ] {
        equal(&format!(
            "COPY t (a,b) FROM STDIN WITH {option} WHERE a > 0"
        ));
        equal(&format!("COPY (SELECT 1) TO STDOUT {option}"));
    }
    for sql in [
        "COPY BINARY t FROM STDIN",
        "COPY BINARY t TO STDOUT BINARY",
        "COPY t FROM STDIN DELIMITERS ','",
        "COPY t FROM STDIN USING DELIMITERS ',' WITH NULL AS ''",
        "COPY BINARY t(a,b) FROM PROGRAM 'cat' USING DELIMITERS ',' WITH CSV HEADER WHERE a > 0",
        "COPY t FROM STDIN WITH",
        "COPY (SELECT 1) TO STDOUT WITH",
        "COPY BINARY t FROM STDIN DELIMITERS ',' WITH (FORMAT csv, FORMAT binary)",
    ] {
        equal(sql);
    }
}

#[test]
fn copy_parenthesized_options() {
    for option in [
        "FORMAT text", "FORMAT csv", "FORMAT binary", "FREEZE", "FREEZE true", "FREEZE false",
        "DELIMITER ','", "NULL ''", "DEFAULT 'missing'", "HEADER", "HEADER MATCH", "HEADER true",
        "HEADER false", "HEADER on", "HEADER off", "QUOTE 'q'", "ESCAPE 'e'",
        "FORCE_QUOTE (a,b)", "FORCE_QUOTE *", "FORCE_NOT_NULL (a,b)", "FORCE_NOT_NULL *",
        "FORCE_NULL (a,b)", "FORCE_NULL *", "ON_ERROR stop", "ON_ERROR ignore",
        "LOG_VERBOSITY default", "LOG_VERBOSITY verbose", "ENCODING 'UTF8'", "BINARY", "OIDS",
        "OIDS false", "CSV", "FORMAT 'csv', DELIMITER ',', HEADER MATCH, DEFAULT 'x', ON_ERROR ignore, LOG_VERBOSITY verbose",
    ] {
        equal(&format!("COPY t FROM STDIN WITH ({option})"));
        equal(&format!("COPY (SELECT 1) TO STDOUT ({option})"));
    }
    // These are syntax trees, not execution-time COPY option validation.
    for option in [
        "format csv, format binary",
        "header, header false",
        "bogus",
        "bogus 1",
        "bogus -1",
        "bogus +1.5",
        "bogus -2147483648",
        "bogus 0x10",
        "bogus -0.0",
        "bogus 1_000",
        "bogus 1e10",
        "bogus default",
        "bogus *",
        "bogus (true, false, on, off, 'a', \"B\")",
        "select 'x'",
        "where",
        "null 'x'",
        "default 'x'",
        "\"FORMAT\" 'CSV'",
        "header banana",
        "format bogus",
        "on_error nonsense",
        "oids true",
        "delimiter 'long'",
        "force_quote (a,a)",
        "freeze 42",
        "force_null ('a')",
        "bogus U&'\\0061'",
        "U&\"\\0061\" U&\"\\0062\"",
        "bogus ('x', U&'\\0061', U&\"\\0062\")",
    ] {
        equal(&format!("COPY t FROM STDIN ({option})"));
    }
}

#[test]
fn copy_syntax_and_action_errors() {
    for sql in [
        "COPY",
        "COPY t",
        "COPY t FROM",
        "COPY t FROM 'x' junk",
        "COPY t FROM PROGRAM STDIN",
        "COPY t TO PROGRAM STDOUT",
        "COPY (SELECT 1) TO PROGRAM STDIN",
        "COPY t TO STDOUT WHERE true",
        "COPY t TO 'x' WHERE a > 0",
        "COPY (SELECT 1) FROM STDIN",
        "COPY (SELECT 1) TO STDOUT WHERE true",
        "COPY BINARY (SELECT 1) TO STDOUT",
        "COPY (COPY t TO STDOUT) TO STDOUT",
        "COPY (CREATE TABLE t(a int)) TO STDOUT",
        "COPY (EXPLAIN SELECT 1) TO STDOUT",
        "COPY () TO STDOUT",
        "COPY t() FROM STDIN",
        "COPY t(a,) FROM STDIN",
        "COPY t FROM x",
        "COPY t FROM NULL",
        "COPY t FROM $1",
        "COPY t FROM b'1'",
        "COPY t FROM STDIN ()",
        "COPY t FROM STDIN (FORMAT csv,)",
        "COPY t FROM STDIN (,HEADER)",
        "COPY t FROM STDIN (FORMAT = csv)",
        "COPY t FROM STDIN (HEADER MATCH FORMAT csv)",
        "COPY t FROM STDIN (FORCE_QUOTE ())",
        "COPY t FROM STDIN (FORCE_QUOTE (a,))",
        "COPY t FROM STDIN (FORCE_NULL (1))",
        "COPY t FROM STDIN (FORCE_NULL (*))",
        "COPY t FROM STDIN (FORCE_NULL (default))",
        "COPY t FROM STDIN (FORCE_NULL ((a)))",
        "COPY t FROM STDIN (FORMAT null)",
        "COPY t FROM STDIN (FORMAT select)",
        "COPY t FROM STDIN (FORMAT $1)",
        "COPY t FROM STDIN (FORMAT b'1')",
        "COPY t FROM STDIN (FORMAT +)",
        "COPY t FROM STDIN (FORMAT -x)",
        "COPY t FROM STDIN (FORMAT 1+2)",
        "COPY t FROM STDIN (FORMAT a.b)",
        "COPY t FROM STDIN (HEADER) CSV",
        "COPY t FROM STDIN CSV (HEADER)",
        "COPY t FROM STDIN OIDS",
        "COPY t FROM STDIN DEFAULT 'x'",
        "COPY t FROM STDIN FORMAT csv",
        "COPY t FROM STDIN ON_ERROR ignore",
        "COPY t FROM STDIN LOG_VERBOSITY verbose",
        "COPY t FROM STDIN HEADER MATCH",
        "COPY t FROM STDIN HEADER true",
        "COPY t FROM STDIN FREEZE false",
        "COPY t FROM STDIN DELIMITER",
        "COPY t FROM STDIN DELIMITER AS",
        "COPY t FROM STDIN DELIMITER x",
        "COPY t FROM STDIN ENCODING AS 'UTF8'",
        "COPY t FROM STDIN FORCE QUOTE (a)",
        "COPY t FROM STDIN FORCE NOT NULL (a)",
        "COPY t FROM STDIN FORCE NULL",
        "COPY t FROM STDIN DELIMITERS AS ','",
        "COPY t FROM STDIN USING DELIMITER ','",
        "COPY (SELECT 1) TO STDOUT DELIMITERS ','",
        "COPY t FROM STDIN WHERE",
        "COPY t FROM STDIN WHERE a AND",
        "COPY t FROM STDIN WHERE a OR",
        "COPY t FROM STDIN WHERE a IS",
        "COPY t FROM STDIN WHERE 1 2",
        "COPY t FROM STDIN WHERE a AS x",
        "COPY t FROM STDIN WHERE 1; garbage",
    ] {
        rejected(sql);
    }
}

#[test]
fn copy_keyword_slots_match_the_oracle() {
    let words = common::sweep::kwlist_keywords();
    assert_eq!(words.len(), common::sweep::KEYWORD_COUNT);
    for (word, _) in words {
        for sql in [
            format!("COPY t FROM STDIN ({word})"),
            format!("COPY t FROM STDIN ({word} 'x')"),
            format!("COPY t FROM STDIN (x {word})"),
            format!("COPY t FROM STDIN (x ({word}))"),
            format!("COPY t FROM STDIN FORCE QUOTE {word}"),
            format!("COPY t({word}) FROM STDIN"),
        ] {
            let case = common::sweep::run_case(&sql);
            assert_eq!(
                case.outcome,
                pg_parser_oracle::Outcome::Equal,
                "{sql}: {:?}",
                case.pure
            );
        }
    }
}

/// Run with PG_PARSER_COPY_REGRESS_DIR naming the output of
/// `scripts/fetch-pg17-regress.sh strip` for the REL_17_4 regression SQL.
#[test]
#[ignore = "requires the external, psql-stripped REL_17_4 regression SQL"]
fn copy_pg17_regression_units() {
    let dir = std::env::var_os("PG_PARSER_COPY_REGRESS_DIR").expect("regression SQL directory");
    let mut accepted = 0;
    let mut rejected = 0;
    let mut failures = Vec::new();
    for file in ["copy.sql", "copy2.sql", "copydml.sql", "copyselect.sql"] {
        let sql = std::fs::read_to_string(std::path::Path::new(&dir).join(file))
            .expect("read stripped regression SQL");
        for unit in pg_query::split_with_scanner(&sql).expect("split regression SQL") {
            let scan = pg_query::scan(unit).expect("scan regression unit");
            use pg_query::protobuf::Token;
            let first = scan
                .tokens
                .iter()
                .find(|t| t.token != Token::SqlComment as i32 && t.token != Token::CComment as i32);
            if first.map(|t| t.token) != Some(Token::Copy as i32) {
                continue;
            }
            let diff = diff_parse(unit);
            if diff.oracle_ok {
                accepted += 1;
            } else {
                rejected += 1;
            }
            if !diff.matched {
                failures.push(format!("{file}: {unit}: {diff:?}"));
            }
        }
    }
    println!(
        "PG17.4 COPY: accepted={accepted} rejected={rejected} failures={}",
        failures.len()
    );
    assert!(accepted >= 100, "the actual COPY statements must run");
    assert!(rejected > 0, "the grammar action errors must run");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn copy_stack_child() {
    stack::child_main();
}

#[test]
fn copy_nested_queries_and_where_fit_256_kib() {
    let max = ParserOptions::default().max_depth;
    for (prefix, suffix) in [
        ("COPY (SELECT ", ") TO STDOUT"),
        ("COPY ((SELECT ", ")) TO STDOUT"),
        ("COPY (WITH w AS (SELECT ", ") SELECT * FROM w) TO STDOUT"),
        ("COPY t FROM STDIN WHERE ", ""),
        ("COPY t FROM STDIN WITH (HEADER) WHERE ", ""),
        ("COPY (UPDATE t SET a = ", " RETURNING a) TO STDOUT"),
    ] {
        for open in ["(", "1 + (", "(SELECT "] {
            equal(&format!(
                "{prefix}{}1{}{suffix}",
                open.repeat(3),
                ")".repeat(3)
            ));
            for depth in [16, max - 16, max, max + 1, 100_000] {
                let sql = format!(
                    "{prefix}{}1{}{suffix}",
                    open.repeat(depth),
                    ")".repeat(depth)
                );
                let outcome = stack::outcome_in_child("copy_stack_child", &sql)
                    .unwrap_or_else(|e| panic!("{prefix}…{suffix} ({depth} × {open}): {e}"));
                if depth == 16 {
                    assert!(outcome.starts_with("Ok height="), "{sql}: {outcome}");
                } else {
                    let at = if depth > max {
                        Depth::Huge
                    } else {
                        Depth::AtMax
                    };
                    stack::judge(at, false, &outcome, max)
                        .unwrap_or_else(|e| panic!("{prefix}…{suffix} ({depth} × {open}): {e}"));
                }
            }
        }
    }
}
