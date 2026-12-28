//! PostgreSQL 17.4 parity for ALTER DOMAIN and ALTER TYPE.

mod common;

use common::stack::{self, Depth};
use pg_parser::{Error, ParserOptions};
use pg_parser_oracle::compare_trees;
use pg_query::protobuf::Token;
use std::collections::BTreeSet;

const VALID: &[&str] = &[
    "ALTER DOMAIN s.d SET DEFAULT NULL",
    "ALTER DOMAIN d SET DEFAULT CASE WHEN 1 BETWEEN 0 AND 2 THEN ARRAY[1, 2] END",
    "ALTER DOMAIN d SET DEFAULT 'é' COLLATE s.\"C\"",
    "ALTER DOMAIN d DROP DEFAULT",
    "ALTER DOMAIN d SET NOT NULL",
    "ALTER DOMAIN d DROP NOT NULL",
    "ALTER DOMAIN d ADD CHECK (VALUE > 0)",
    "ALTER DOMAIN s.d ADD CONSTRAINT \"é\" CHECK ((value).x < value[1].y) NO INHERIT NOT VALID",
    "ALTER DOMAIN d ADD CHECK (value IS NOT NULL) NOT DEFERRABLE INITIALLY IMMEDIATE NOT VALID NOT VALID",
    "ALTER DOMAIN d ADD NOT NULL",
    "ALTER DOMAIN d ADD CONSTRAINT c NOT NULL NO INHERIT",
    "ALTER DOMAIN d DROP CONSTRAINT if",
    "ALTER DOMAIN d DROP CONSTRAINT c RESTRICT",
    "ALTER DOMAIN d DROP CONSTRAINT IF EXISTS c CASCADE",
    "ALTER DOMAIN d VALIDATE CONSTRAINT c",
    "ALTER DOMAIN a.b.c.d RENAME CONSTRAINT c TO d",
    "ALTER DOMAIN d RENAME TO e",
    "ALTER DOMAIN d SET SCHEMA s",
    "ALTER DOMAIN d OWNER TO CURRENT_USER",
    "ALTER TYPE a ADD ATTRIBUTE x int",
    "ALTER TYPE s.\"é\" ADD ATTRIBUTE a varchar(3) COLLATE s.\"C\" CASCADE",
    "ALTER TYPE a DROP ATTRIBUTE if",
    "ALTER TYPE a DROP ATTRIBUTE IF EXISTS x RESTRICT",
    "ALTER TYPE a ALTER ATTRIBUTE x TYPE int[]",
    "ALTER TYPE db.s.t ALTER ATTRIBUTE x SET DATA TYPE text COLLATE \"C\" CASCADE",
    "ALTER TYPE a ADD ATTRIBUTE x int RESTRICT, DROP ATTRIBUTE y CASCADE, ALTER ATTRIBUTE z TYPE text",
    "ALTER TYPE a SET (receive = NONE, send = s.f, typmod_in = f, typmod_out = f, analyze = 'f', subscript = f, storage = extended)",
    "ALTER TYPE a.b.c.d SET (receive, send = \"none\", analyze = 'none', storage = plain)",
    "ALTER TYPE a SET (a = NULL, b = -1, c = OPERATOR(s.+), d = s.t%TYPE)",
    "ALTER TYPE a ADD VALUE IF NOT EXISTS 'x' BEFORE 'y'",
    "ALTER TYPE a RENAME VALUE 'x' TO 'y'",
    "ALTER TYPE a RENAME ATTRIBUTE x TO y CASCADE",
    "ALTER TYPE a RENAME TO b",
    "ALTER TYPE a SET SCHEMA s",
    "ALTER TYPE a OWNER TO CURRENT_ROLE",
];

/// Unlike the corpus baseline, require Syntax for each oracle rejection.
fn parity(sql: &str) -> Result<bool, String> {
    let pure = pg_parser::parse(sql);
    match pg_query::parse(sql) {
        Ok(oracle) => {
            let pure = pure.map_err(|e| format!("oracle accepted, pg-parser returned {e:?}"))?;
            compare_trees(&pure.protobuf, &oracle.protobuf).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Err(pg_query::Error::Parse(_)) if matches!(pure, Err(Error::Syntax { .. })) => Ok(false),
        Err(oracle) => Err(format!(
            "oracle returned {oracle:?}, pg-parser returned {pure:?}"
        )),
    }
}

fn assert_parity(sql: &str, accepted: bool) {
    let result = parity(sql).unwrap_or_else(|e| panic!("{sql:?}: {e}"));
    assert_eq!(result, accepted, "{sql:?}");
}

#[test]
fn type_and_domain_trees_match() {
    for sql in VALID {
        assert_parity(sql, true);
    }
    // Nonzero statement offsets, byte locations after UTF-8 and comments.
    assert_parity(&format!("; /* é */ {};", VALID.join(";\n")), true);
    println!(
        "{} positive forms and one multi-statement input",
        VALID.len()
    );
}

#[test]
fn type_and_domain_reject_invalid_forms() {
    let cases = [
        "ALTER DOMAIN IF EXISTS d SET NOT NULL",
        "ALTER DOMAIN d SET DEFAULT",
        "ALTER DOMAIN d SET DEFAULT 1 NOT NULL",
        "ALTER DOMAIN d SET NOT NULL CASCADE",
        "ALTER DOMAIN d DROP DEFAULT, SET NOT NULL",
        "ALTER DOMAIN d ADD CHECK (value bogus)",
        "ALTER DOMAIN d ADD CHECK (value > 0) DEFERRABLE",
        "ALTER DOMAIN d ADD CHECK (value > 0) INITIALLY DEFERRED",
        "ALTER DOMAIN d ADD CHECK (value > 0) NOT DEFERRABLE INITIALLY DEFERRED",
        "ALTER DOMAIN d ADD CHECK (value > 0) INITIALLY IMMEDIATE INITIALLY DEFERRED",
        "ALTER DOMAIN d ADD NOT NULL NOT VALID",
        "ALTER DOMAIN d ADD NOT NULL value",
        "ALTER DOMAIN d ADD NULL",
        "ALTER DOMAIN d ADD UNIQUE (value)",
        "ALTER DOMAIN d ADD PRIMARY KEY (value)",
        "ALTER DOMAIN d ADD CONSTRAINT c FOREIGN KEY (value) REFERENCES t",
        "ALTER DOMAIN d DROP CONSTRAINT IF EXISTS",
        "ALTER DOMAIN d VALIDATE CONSTRAINT c CASCADE",
        "ALTER DOMAIN d RENAME CONSTRAINT c TO d RESTRICT",
        "ALTER TYPE a ADD COLUMN x int",
        "ALTER TYPE a ADD ATTRIBUTE IF NOT EXISTS x int",
        "ALTER TYPE a ADD ATTRIBUTE x int DEFAULT 0",
        "ALTER TYPE a ADD ATTRIBUTE x int NOT NULL",
        "ALTER TYPE a ADD ATTRIBUTE x int COLLATE",
        "ALTER TYPE a DROP ATTRIBUTE x CASCADE RESTRICT",
        "ALTER TYPE a DROP ATTRIBUTE IF NOT EXISTS x",
        "ALTER TYPE a ALTER ATTRIBUTE x SET TYPE int",
        "ALTER TYPE a ALTER ATTRIBUTE x DATA TYPE int",
        "ALTER TYPE a ALTER ATTRIBUTE x TYPE int USING x",
        "ALTER TYPE a ALTER ATTRIBUTE x TYPE int,",
        "ALTER TYPE a ADD ATTRIBUTE x int, RENAME ATTRIBUTE x TO y",
        "ALTER TYPE a ADD ATTRIBUTE x int, ADD VALUE 'y'",
        "ALTER TYPE a.b.c.d DROP ATTRIBUTE x",
        "ALTER TYPE a DROP VALUE 'x'",
        "ALTER TYPE a SET ()",
        "ALTER TYPE a SET (receive =)",
        "ALTER TYPE a SET (receive = NONE.foo)",
        "ALTER TYPE a SET (storage = extended,)",
    ];
    for sql in cases {
        assert_parity(sql, false);
    }
    println!("{} syntax and grammar action errors", cases.len());
}

fn sql_tokens(sql: &str) -> Vec<pg_query::protobuf::ScanToken> {
    pg_query::scan(sql)
        .expect("scan SQL")
        .tokens
        .into_iter()
        .filter(|t| !matches!(t.token(), Token::SqlComment | Token::CComment))
        .collect()
}

#[test]
fn type_and_domain_token_mutations_match() {
    let mut cases = BTreeSet::new();
    for sql in VALID {
        let tokens = sql_tokens(sql);
        let words: Vec<_> = tokens
            .iter()
            .map(|t| &sql[t.start as usize..t.end as usize])
            .collect();
        // Keep the ALTER DOMAIN/TYPE head so every case reaches this family.
        for i in 2..words.len() {
            let prefix = words[..i].join(" ");
            for suffix in ["", " x", " 1", " 'x'", " )", " ,", " IF", " NOT"] {
                cases.insert(format!("{prefix}{suffix}"));
            }
            let mut changed = words.clone();
            changed.remove(i);
            cases.insert(changed.join(" "));
            changed.insert(i, words[i]);
            changed.insert(i, words[i]);
            cases.insert(changed.join(" "));
            if i + 1 < words.len() {
                let mut swapped = words.clone();
                swapped.swap(i, i + 1);
                cases.insert(swapped.join(" "));
            }
        }
    }
    let mut failures = Vec::new();
    let mut accepted = 0;
    let mut rejected = 0;
    for sql in &cases {
        match parity(sql) {
            Ok(true) => accepted += 1,
            Ok(false) => rejected += 1,
            Err(e) => failures.push(format!("{sql:?}: {e}")),
        }
    }
    println!(
        "{} mutations: {accepted} equal ASTs, {rejected} syntax rejections, {} differences",
        cases.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const NESTED: &[(&str, &str)] = &[
    ("ALTER DOMAIN d SET DEFAULT ", ""),
    ("ALTER DOMAIN d ADD CHECK (", ")"),
    ("ALTER TYPE t ADD ATTRIBUTE a custom(", ")"),
    ("ALTER TYPE t ALTER ATTRIBUTE a TYPE custom(", ")"),
    ("ALTER TYPE t SET (send = custom(", "))"),
];

#[test]
fn type_and_domain_stack_child() {
    stack::child_main();
}

#[test]
fn type_and_domain_depth_and_256_kib_stack() {
    let max = ParserOptions::default().max_depth;
    for (prefix, suffix) in NESTED {
        for open in ["1 + (", "(SELECT "] {
            assert_parity(&format!("{prefix}{open}1){suffix}"), true);
            for (n, depth) in [
                (16, Depth::AtMax),
                (max, Depth::AtMax),
                (max + 1, Depth::PastMax),
                (stack::HUGE, Depth::Huge),
            ] {
                let sql = format!("{prefix}{}1{}{suffix}", open.repeat(n), ")".repeat(n));
                let outcome = stack::outcome_in_child("type_and_domain_stack_child", &sql)
                    .unwrap_or_else(|e| panic!("{prefix}…{suffix}, {n} × {open}: {e}"));
                if n == 16 {
                    assert!(outcome.starts_with("Ok height="), "{sql}: {outcome}");
                } else {
                    stack::judge(depth, false, &outcome, max)
                        .unwrap_or_else(|e| panic!("{prefix}…{suffix}, {n} × {open}: {e}"));
                }
            }
        }
        let sql = format!("{prefix}{}1{}{suffix}", "(".repeat(20), ")".repeat(20));
        assert!(
            matches!(
                pg_parser::parser::parse_with_options(&sql, ParserOptions { max_depth: 8 }),
                Err(Error::RecursionLimit { limit: 8, .. })
            ),
            "{sql}"
        );
    }
    println!("{} paths, {} child checks", NESTED.len(), NESTED.len() * 8);
}

/// Run with PG_PARSER_TYPE_DOMAIN_REGRESS_DIR set to the stripped REL_17_4 suite.
#[test]
#[ignore = "requires the external, psql-stripped REL_17_4 regression SQL"]
fn type_and_domain_pg17_regression_units() {
    let dir = std::env::var_os("PG_PARSER_TYPE_DOMAIN_REGRESS_DIR").expect("regression directory");
    let mut domains = [0, 0];
    let mut types = [0, 0];
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(dir).expect("read regression directory") {
        let path = entry.expect("regression file").path();
        if path.extension().is_none_or(|ext| ext != "sql") {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read regression SQL");
        if !bytes.split(|&b| b == b'\n').any(|line| {
            let mut words = line
                .split(u8::is_ascii_whitespace)
                .filter(|w| !w.is_empty());
            words
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(b"alter"))
                && words.next().is_some_and(|w| {
                    w.eq_ignore_ascii_case(b"domain") || w.eq_ignore_ascii_case(b"type")
                })
        }) {
            continue;
        }
        let sql =
            std::str::from_utf8(&bytes).expect("UTF-8 regression file with ALTER TYPE or DOMAIN");
        for unit in pg_query::split_with_scanner(sql).expect("split regression SQL") {
            let tokens = sql_tokens(unit);
            let counts = match tokens.as_slice() {
                [first, second, ..] if first.token() == Token::Alter => match second.token() {
                    Token::DomainP => &mut domains,
                    Token::TypeP => &mut types,
                    _ => continue,
                },
                _ => continue,
            };
            match parity(unit) {
                Ok(accepted) => counts[usize::from(!accepted)] += 1,
                Err(e) => failures.push(format!("{}: {unit:?}: {e}", path.display())),
            }
        }
    }
    println!("PG17.4 accepted/rejected: ALTER DOMAIN {domains:?}, ALTER TYPE {types:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(domains.iter().sum::<usize>(), 49, "{domains:?}");
    assert_eq!(types.iter().sum::<usize>(), 96, "{types:?}");
}
