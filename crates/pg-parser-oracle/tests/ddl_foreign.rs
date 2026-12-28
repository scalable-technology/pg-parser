//! Wave 3 track W3-e against the oracle: foreign data wrappers, foreign
//! servers, user mappings and `IMPORT FOREIGN SCHEMA`
//! (parser/ddl/foreign.rs), and `SECURITY LABEL` (parser/ddl/security.rs).
//!
//! A user mapping holds credentials and a security label is an access
//! control input, so besides exact trees this checks rejections (a syntax
//! error in both, never Unsupported), a mutation sweep with no mismatch or
//! fail-open, wide lists, and the `SECURITY LABEL` objects that hold an
//! expression (a type modifier) at `max_depth` on a 256 KiB debug stack,
//! one child process per case.

use std::collections::BTreeMap;

use pg_parser_oracle::{classify, diff_parse, Outcome};

/// SQL the oracle accepts: each must give exactly the oracle's tree.
const VALID: &[&str] = &[
    // ---- CREATE FOREIGN DATA WRAPPER ----
    "CREATE FOREIGN DATA WRAPPER w",
    "CREATE FOREIGN DATA WRAPPER w HANDLER h",
    "CREATE FOREIGN DATA WRAPPER w HANDLER a.b.c NO VALIDATOR OPTIONS (x 'y')",
    "CREATE FOREIGN DATA WRAPPER w VALIDATOR v HANDLER h NO HANDLER",
    "CREATE FOREIGN DATA WRAPPER w HANDLER h HANDLER h2",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (a 'b', c 'd', select 'e', \"Q\" $$f$$)",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (set 'x', drop 'z', add 'q')",
    "CREATE FOREIGN DATA WRAPPER \"W x\" NO HANDLER NO VALIDATOR",
    "CREATE FOREIGN DATA WRAPPER handler HANDLER validator",
    "CREATE FOREIGN DATA WRAPPER w HANDLER h.select",
    // ---- ALTER FOREIGN DATA WRAPPER ----
    "ALTER FOREIGN DATA WRAPPER w NO HANDLER",
    "ALTER FOREIGN DATA WRAPPER w VALIDATOR v",
    "ALTER FOREIGN DATA WRAPPER w HANDLER h OPTIONS (x 'y')",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (SET x 'y', DROP z, ADD q 'r')",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (set 'x', drop 'z', add 'q', a 'b')",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (DROP select, SET from 'x')",
    "ALTER FOREIGN DATA WRAPPER w RENAME TO x",
    "ALTER FOREIGN DATA WRAPPER w OWNER TO r",
    "ALTER FOREIGN DATA WRAPPER w OWNER TO current_user",
    "ALTER FOREIGN DATA WRAPPER w OWNER TO public",
    // ---- CREATE SERVER ----
    "CREATE SERVER s FOREIGN DATA WRAPPER w",
    "CREATE SERVER IF NOT EXISTS s FOREIGN DATA WRAPPER w",
    "CREATE SERVER s TYPE 't' FOREIGN DATA WRAPPER w",
    "CREATE SERVER s VERSION '1.0' FOREIGN DATA WRAPPER w",
    "CREATE SERVER s VERSION NULL FOREIGN DATA WRAPPER w",
    "CREATE SERVER s TYPE 't' VERSION '2' FOREIGN DATA WRAPPER w OPTIONS (host 'h', port '5432')",
    "CREATE SERVER IF NOT EXISTS s TYPE 't' VERSION NULL FOREIGN DATA WRAPPER w OPTIONS (a 'b')",
    "CREATE SERVER if FOREIGN DATA WRAPPER w",
    "CREATE SERVER type FOREIGN DATA WRAPPER version",
    "CREATE SERVER \"S\" TYPE E'\\x41' FOREIGN DATA WRAPPER w",
    // ---- ALTER SERVER ----
    "ALTER SERVER s VERSION '1'",
    "ALTER SERVER s VERSION NULL",
    "ALTER SERVER s VERSION '1' OPTIONS (ADD a 'b')",
    "ALTER SERVER s OPTIONS (a 'b')",
    "ALTER SERVER s OPTIONS (SET host 'h', DROP port)",
    "ALTER SERVER s RENAME TO t",
    "ALTER SERVER s OWNER TO session_user",
    "ALTER SERVER version VERSION 'version'",
    // ---- CREATE USER MAPPING ----
    "CREATE USER MAPPING FOR a SERVER s",
    "CREATE USER MAPPING FOR user SERVER s",
    "CREATE USER MAPPING FOR USER SERVER s OPTIONS (user 'u', password 'p')",
    "CREATE USER MAPPING FOR current_user SERVER s",
    "CREATE USER MAPPING FOR current_role SERVER s",
    "CREATE USER MAPPING FOR session_user SERVER s",
    "CREATE USER MAPPING FOR public SERVER s",
    "CREATE USER MAPPING FOR PUBLIC SERVER s",
    "CREATE USER MAPPING FOR \"public\" SERVER s",
    "CREATE USER MAPPING FOR \"PUBLIC\" SERVER s",
    "CREATE USER MAPPING FOR \"current_user\" SERVER s",
    "CREATE USER MAPPING FOR \"NONE\" SERVER s",
    "CREATE USER MAPPING FOR mapping SERVER mapping",
    "CREATE USER MAPPING FOR int SERVER s",
    "CREATE USER MAPPING IF NOT EXISTS FOR a SERVER s",
    "CREATE USER MAPPING IF NOT EXISTS FOR public SERVER s OPTIONS (a 'b')",
    // ---- ALTER USER MAPPING ----
    "ALTER USER MAPPING FOR a SERVER s OPTIONS (SET x 'y')",
    "ALTER USER MAPPING FOR user SERVER s OPTIONS (DROP p, ADD q 'r', z 'w')",
    "ALTER USER MAPPING FOR public SERVER s OPTIONS (password 'x')",
    "ALTER USER MAPPING FOR current_role SERVER s OPTIONS (SET user 'u')",
    // ---- DROP USER MAPPING ----
    "DROP USER MAPPING FOR a SERVER s",
    "DROP USER MAPPING FOR user SERVER s",
    "DROP USER MAPPING IF EXISTS FOR a SERVER s",
    "DROP USER MAPPING IF EXISTS FOR public SERVER s",
    "DROP USER MAPPING FOR session_user SERVER s",
    // `USER mapping` before anything else is the role `mapping`.
    "CREATE USER mapping",
    "CREATE USER mapping WITH LOGIN",
    "ALTER USER mapping SET x TO 1",
    "DROP USER mapping",
    "DROP USER IF EXISTS mapping",
    // ---- DROP SERVER, DROP FOREIGN DATA WRAPPER (DropStmt) ----
    "DROP SERVER s",
    "DROP SERVER IF EXISTS s, t CASCADE",
    "DROP FOREIGN DATA WRAPPER w",
    "DROP FOREIGN DATA WRAPPER IF EXISTS w, x RESTRICT",
    // ---- IMPORT FOREIGN SCHEMA ----
    "IMPORT FOREIGN SCHEMA s FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s LIMIT TO (t) FROM SERVER v INTO l",
    "IMPORT FOREIGN SCHEMA s LIMIT TO (t, ONLY u, v *, w.x, ONLY (y)) FROM SERVER v INTO l OPTIONS (a 'b')",
    "IMPORT FOREIGN SCHEMA s EXCEPT (t, u) FROM SERVER v INTO l",
    "IMPORT FOREIGN SCHEMA \"S\" EXCEPT (c.s.t) FROM SERVER v INTO l OPTIONS (import_default 'true')",
    "IMPORT FOREIGN SCHEMA schema FROM SERVER server INTO into_",
    // ---- SECURITY LABEL ----
    "SECURITY LABEL ON TABLE t IS 'x'",
    "SECURITY LABEL ON TABLE s.t IS NULL",
    "SECURITY LABEL FOR p ON ROLE a IS NULL",
    "SECURITY LABEL FOR 'p' ON COLUMN t.a IS 'x'",
    "SECURITY LABEL FOR int ON TABLE t IS 'x'",
    "SECURITY LABEL FOR authorization ON TABLE t IS 'x'",
    "SECURITY LABEL FOR \"P\" ON TABLE t IS 'x'",
    "SECURITY LABEL FOR U&'p' ON TABLE t IS U&'\\0041'",
    "SECURITY LABEL ON TABLE t IS E'\\x41'",
    "SECURITY LABEL ON TABLE t IS $$x$$",
    "SECURITY LABEL ON SEQUENCE a.b IS 'x'",
    "SECURITY LABEL ON VIEW v IS 'x'",
    "SECURITY LABEL ON MATERIALIZED VIEW a.b IS 'x'",
    "SECURITY LABEL ON INDEX i IS 'x'",
    "SECURITY LABEL ON FOREIGN TABLE f IS 'x'",
    "SECURITY LABEL ON COLLATION c IS 'x'",
    "SECURITY LABEL ON CONVERSION c IS 'x'",
    "SECURITY LABEL ON STATISTICS s IS 'x'",
    "SECURITY LABEL ON TEXT SEARCH PARSER a IS 'x'",
    "SECURITY LABEL ON TEXT SEARCH DICTIONARY a IS 'x'",
    "SECURITY LABEL ON TEXT SEARCH TEMPLATE a IS 'x'",
    "SECURITY LABEL ON TEXT SEARCH CONFIGURATION a.b IS 'x'",
    "SECURITY LABEL ON COLUMN a.b.c IS 'x'",
    "SECURITY LABEL ON ACCESS METHOD a IS 'x'",
    "SECURITY LABEL ON EVENT TRIGGER a IS 'x'",
    "SECURITY LABEL ON EXTENSION a IS 'x'",
    "SECURITY LABEL ON FOREIGN DATA WRAPPER a IS 'x'",
    "SECURITY LABEL ON LANGUAGE a IS 'x'",
    "SECURITY LABEL ON PROCEDURAL LANGUAGE a IS 'x'",
    "SECURITY LABEL ON PUBLICATION a IS 'x'",
    "SECURITY LABEL ON SCHEMA s IS 'x'",
    "SECURITY LABEL ON SERVER a IS 'x'",
    "SECURITY LABEL ON DATABASE d IS 'x'",
    "SECURITY LABEL ON ROLE public IS 'x'",
    "SECURITY LABEL ON SUBSCRIPTION a IS 'x'",
    "SECURITY LABEL ON TABLESPACE a IS 'x'",
    "SECURITY LABEL ON TYPE int[] IS 'x'",
    "SECURITY LABEL ON TYPE s.t IS 'x'",
    "SECURITY LABEL ON TYPE numeric(10, 2) IS 'x'",
    "SECURITY LABEL ON TYPE SETOF int IS 'x'",
    "SECURITY LABEL ON DOMAIN d IS 'x'",
    "SECURITY LABEL ON AGGREGATE a(*) IS 'x'",
    "SECURITY LABEL ON AGGREGATE a(int, text) IS 'x'",
    "SECURITY LABEL ON AGGREGATE a(int ORDER BY text) IS 'x'",
    "SECURITY LABEL ON FUNCTION f IS 'x'",
    "SECURITY LABEL ON FUNCTION f() IS 'x'",
    "SECURITY LABEL ON FUNCTION s.f(int, OUT text, VARIADIC int[]) IS 'x'",
    "SECURITY LABEL ON PROCEDURE p(a int) IS 'x'",
    "SECURITY LABEL ON ROUTINE r(int) IS 'x'",
    "SECURITY LABEL ON LARGE OBJECT 123 IS 'x'",
    "SECURITY LABEL ON LARGE OBJECT -1.5 IS 'x'",
    "SECURITY LABEL ON LARGE OBJECT 99999999999 IS 'x'",
];

/// SQL the oracle rejects: pg-parser must give a syntax error.
const INVALID: &[&str] = &[
    // ---- foreign data wrappers ----
    "CREATE FOREIGN DATA WRAPPER",
    "CREATE FOREIGN DATA WRAPPER w NO",
    "CREATE FOREIGN DATA WRAPPER w NO x",
    "CREATE FOREIGN DATA WRAPPER w HANDLER",
    "CREATE FOREIGN DATA WRAPPER w HANDLER 'h'",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS ()",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (a 'b',)",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (a b)",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (a 1)",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (SET a 'b')",
    "CREATE FOREIGN DATA WRAPPER w OPTIONS (a 'b') HANDLER h",
    "CREATE FOREIGN DATA WRAPPER w.x",
    "CREATE FOREIGN DATA WRAPPER select",
    "CREATE FOREIGN DATA x",
    "CREATE FOREIGN x",
    "CREATE OR REPLACE FOREIGN DATA WRAPPER w",
    "CREATE TEMP FOREIGN DATA WRAPPER w",
    "ALTER FOREIGN DATA WRAPPER w",
    "ALTER FOREIGN DATA WRAPPER w RENAME x",
    "ALTER FOREIGN DATA WRAPPER w OWNER r",
    "ALTER FOREIGN DATA WRAPPER w SET SCHEMA s",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS ()",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (DROP)",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (DROP a 'b')",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (SET a)",
    "ALTER FOREIGN DATA WRAPPER w HANDLER h RENAME TO x",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (a 'b') HANDLER h",
    "ALTER FOREIGN DATA WRAPPER w RENAME TO x y",
    "ALTER FOREIGN x",
    // ---- servers ----
    "CREATE SERVER s",
    "CREATE SERVER s.t FOREIGN DATA WRAPPER w",
    "CREATE SERVER s TYPE x FOREIGN DATA WRAPPER w",
    "CREATE SERVER s VERSION '1' TYPE 't' FOREIGN DATA WRAPPER w",
    "CREATE SERVER s VERSION FOREIGN DATA WRAPPER w",
    "CREATE SERVER s FOREIGN DATA WRAPPER w HANDLER h",
    "CREATE SERVER s FOREIGN DATA WRAPPER w OPTIONS (SET a 'b')",
    "CREATE SERVER IF NOT s FOREIGN DATA WRAPPER w",
    "CREATE SERVER IF EXISTS s FOREIGN DATA WRAPPER w",
    "CREATE OR REPLACE SERVER s FOREIGN DATA WRAPPER w",
    "CREATE TEMP SERVER s FOREIGN DATA WRAPPER w",
    "ALTER SERVER s",
    "ALTER SERVER s TYPE 'x'",
    "ALTER SERVER s VERSION",
    "ALTER SERVER s VERSION 1",
    "ALTER SERVER s OPTIONS (a 'b') VERSION '1'",
    "ALTER SERVER s SET SCHEMA x",
    "ALTER SERVER s RENAME x",
    "ALTER SERVER s.t VERSION '1'",
    // ---- user mappings ----
    "CREATE USER MAPPING FOR a",
    "CREATE USER MAPPING FOR a SERVER",
    "CREATE USER MAPPING FOR SERVER s",
    "CREATE USER MAPPING FOR none SERVER s",
    "CREATE USER MAPPING FOR NONE SERVER s",
    "CREATE USER MAPPING FOR select SERVER s",
    "CREATE USER MAPPING FOR current_catalog SERVER s",
    "CREATE USER MAPPING FOR a, b SERVER s",
    "CREATE USER MAPPING FOR a SERVER s.t",
    "CREATE USER MAPPING IF EXISTS FOR a SERVER s",
    "CREATE USER MAPPING IF NOT FOR a SERVER s",
    "CREATE USER MAPPING FOR a SERVER s OPTIONS (DROP a)",
    "CREATE OR REPLACE USER MAPPING FOR a SERVER s",
    "ALTER USER MAPPING FOR a SERVER s",
    "ALTER USER MAPPING IF EXISTS FOR a SERVER s OPTIONS (a 'b')",
    "ALTER USER MAPPING FOR a SERVER s OPTIONS ()",
    "ALTER USER MAPPING FOR none SERVER s OPTIONS (a 'b')",
    "DROP USER MAPPING FOR a",
    "DROP USER MAPPING IF NOT EXISTS FOR user SERVER s",
    "DROP USER MAPPING IF FOR a SERVER s",
    "DROP USER MAPPING FOR a SERVER s CASCADE",
    "DROP USER MAPPING FOR a SERVER s OPTIONS (a 'b')",
    "DROP USER MAPPING FOR a, b SERVER s",
    // ---- IMPORT FOREIGN SCHEMA ----
    "IMPORT FOREIGN SCHEMA s FROM SERVER v",
    "IMPORT FOREIGN SCHEMA s FROM SERVER v INTO",
    "IMPORT FOREIGN SCHEMA s INTO t",
    "IMPORT FOREIGN SCHEMA s LIMIT (t) FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s LIMIT TO () FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s LIMIT TO t FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s EXCEPT FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s LIMIT TO (ONLY a *) FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s.x FROM SERVER v INTO t",
    "IMPORT FOREIGN SCHEMA s FROM SERVER v INTO t.x",
    "IMPORT FOREIGN SCHEMA s FROM SERVER v INTO t OPTIONS (SET a 'b')",
    "IMPORT FOREIGN TABLE s FROM SERVER v INTO t",
    "IMPORT SCHEMA s FROM SERVER v INTO t",
    "IMPORT x",
    // ---- SECURITY LABEL ----
    "SECURITY x",
    "SECURITY LABEL",
    "SECURITY LABEL TABLE t IS 'x'",
    "SECURITY LABEL FOR ON TABLE t IS 'x'",
    "SECURITY LABEL FOR select ON TABLE t IS 'x'",
    "SECURITY LABEL FOR p.q ON TABLE t IS 'x'",
    "SECURITY LABEL ON TABLE t",
    "SECURITY LABEL ON TABLE t IS",
    "SECURITY LABEL ON TABLE t IS x",
    "SECURITY LABEL ON TABLE t IS 1",
    "SECURITY LABEL ON TABLE t IS 'x' 'y'",
    "SECURITY LABEL ON TABLE t IS 'x' x",
    "SECURITY LABEL ON SCHEMA s.t IS 'x'",
    "SECURITY LABEL ON ROLE r.s IS 'x'",
    "SECURITY LABEL ON MATERIALIZED t IS 'x'",
    "SECURITY LABEL ON TEXT SEARCH x a IS 'x'",
    "SECURITY LABEL ON FOREIGN DATA a IS 'x'",
    "SECURITY LABEL ON ACCESS a IS 'x'",
    "SECURITY LABEL ON LARGE OBJECT x IS 'x'",
    "SECURITY LABEL ON LARGE x IS 'x'",
    "SECURITY LABEL ON FUNCTION f( IS 'x'",
    "SECURITY LABEL ON POLICY p ON t IS 'x'",
    "SECURITY LABEL ON TRIGGER p ON t IS 'x'",
    "SECURITY LABEL ON RULE p ON t IS 'x'",
    "SECURITY LABEL ON CONSTRAINT p ON t IS 'x'",
    "SECURITY LABEL ON CAST (int AS text) IS 'x'",
    "SECURITY LABEL ON OPERATOR + (int, int) IS 'x'",
    "SECURITY LABEL ON OPERATOR CLASS c USING btree IS 'x'",
    "SECURITY LABEL ON OPERATOR FAMILY c USING btree IS 'x'",
    "SECURITY LABEL ON TRANSFORM FOR int LANGUAGE l IS 'x'",
    "SECURITY LABEL ON x IS 'x'",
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
    let pure = pg_parser::parse(&block).expect("pg_parser accepts the block");
    assert_eq!(
        pure.protobuf.stmts.len(),
        VALID.len(),
        "the block's statements"
    );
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

/// The user that a mapping names, read back from pg-parser's tree: the
/// `auth_ident` forms that are the same role in PostgreSQL give the same
/// `RoleSpec` type, and a quoted name is a plain role (the tree is the
/// oracle's, checked above; this pins what a caller reads from it).
#[test]
fn user_mapping_role_types_are_the_oracles() {
    use pg_parser::protobuf::{node::Node as N, RoleSpecType as R};
    for (sql, want, name) in [
        (
            "CREATE USER MAPPING FOR user SERVER s",
            R::RolespecCurrentUser,
            "",
        ),
        (
            "CREATE USER MAPPING FOR current_user SERVER s",
            R::RolespecCurrentUser,
            "",
        ),
        (
            "CREATE USER MAPPING FOR public SERVER s",
            R::RolespecPublic,
            "",
        ),
        (
            "CREATE USER MAPPING FOR \"public\" SERVER s",
            R::RolespecPublic,
            "",
        ),
        (
            "CREATE USER MAPPING FOR \"PUBLIC\" SERVER s",
            R::RolespecCstring,
            "PUBLIC",
        ),
        (
            "CREATE USER MAPPING FOR \"current_user\" SERVER s",
            R::RolespecCstring,
            "current_user",
        ),
    ] {
        let tree = pg_parser::parse(sql).expect("pg_parser accepts it");
        let stmt = tree.protobuf.stmts[0]
            .stmt
            .as_ref()
            .and_then(|s| s.node.as_ref());
        let Some(N::CreateUserMappingStmt(m)) = stmt else {
            panic!("{sql:?}: {stmt:?}");
        };
        let user = m.user.as_ref().expect("a user");
        assert_eq!(user.roletype, i32::from(want), "{sql:?}");
        assert_eq!(user.rolename, name, "{sql:?}");
        assert_eq!(m.servername, "s", "{sql:?}");
        let d = diff_parse(sql);
        assert!(
            d.oracle_ok && d.pure_ok && d.matched,
            "{sql:?}: {:?}",
            d.detail
        );
    }
}

// ---- wide lists --------------------------------------------------------

/// Long `OPTIONS`, `fdw_options` and `LIMIT TO` lists: read in a loop, so
/// a wide statement is exactly the oracle's tree and costs no stack.
#[test]
fn wide_lists_match_the_oracle() {
    let n = 2_000;
    let opts = |prefix: &str| {
        (0..n)
            .map(|i| format!("{prefix}o{i} 'v{i}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let tables = (0..n)
        .map(|i| format!("t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let handlers = "HANDLER h NO VALIDATOR ".repeat(n);
    for sql in [
        format!(
            "CREATE SERVER s FOREIGN DATA WRAPPER w OPTIONS ({})",
            opts("")
        ),
        format!(
            "ALTER USER MAPPING FOR a SERVER s OPTIONS ({})",
            opts("SET ")
        ),
        format!("CREATE FOREIGN DATA WRAPPER w {handlers}"),
        format!("IMPORT FOREIGN SCHEMA s LIMIT TO ({tables}) FROM SERVER v INTO l"),
    ] {
        let d = diff_parse(&sql);
        assert!(
            d.oracle_ok && d.pure_ok && d.matched,
            "{}...: {:?}",
            &sql[..60],
            d.detail
        );
    }
}

// ---- the mutation sweep ------------------------------------------------

/// Tokens appended to every truncation, inserted at every boundary, and
/// put in place of every token. Beside the grammar's own words, one
/// keyword of each class tries every name slot: `select` (reserved),
/// `authorization` (type_func_name), `int` (col_name), `mapping` and
/// `version` (unreserved), and the role words `none`, `public`, `user`.
const COMPLETIONS: [&str; 44] = [
    ",",
    ")",
    "(",
    ";",
    ".",
    "*",
    "x",
    "1",
    "-1",
    "'s'",
    "NULL",
    "ON",
    "TO",
    "IS",
    "FOR",
    "SERVER",
    "OPTIONS",
    "OPTIONS (a 'b')",
    "HANDLER h",
    "NO",
    "VALIDATOR",
    "VERSION",
    "TYPE",
    "IF NOT EXISTS",
    "IF EXISTS",
    "FOREIGN DATA WRAPPER w",
    "FROM",
    "INTO",
    "LIMIT TO",
    "EXCEPT",
    "ONLY",
    "SET",
    "ADD",
    "DROP",
    "RENAME TO",
    "OWNER TO",
    "select",
    "authorization",
    "int",
    "mapping",
    "version",
    "none",
    "public",
    "user",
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
    println!("W3-e mutation sweep: {} cases: {counts:?}", cases.len());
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
    // About 10% of mutants are Unsupported, all outside this track's
    // grammar (printed above): a first token that starts no statement,
    // `CREATE` or `ALTER` of an object another slice owns, and tokens in a
    // type modifier or an argument default.
    let equal = counts.get("equal").copied().unwrap_or(0);
    assert!(
        equal * 100 > cases.len() * 88,
        "{equal} of {} equal",
        cases.len()
    );
}

// ---- the 256 KiB stack probe ----------------------------------------------

/// The stack of the contract: what the depth tests of crates/pg-parser
/// and ddl_stack.rs use.
const SMALL_STACK: usize = 256 * 1024;

/// The variable that makes [`foreign_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_W3E_STACK_CASE";

/// The shapes: a name and the SQL with `{q}`, `n` nested parentheses
/// around `1`. Only `SECURITY LABEL` reaches an expression, through a type
/// modifier; nothing in parser/ddl/foreign.rs recurses.
const SHAPES: &[(&str, &str)] = &[
    ("label_type", "SECURITY LABEL ON TYPE numeric({q}) IS 'x'"),
    (
        "label_domain",
        "SECURITY LABEL FOR p ON DOMAIN numeric({q}) IS 'x'",
    ),
    (
        "label_function",
        "SECURITY LABEL ON FUNCTION f(numeric({q})) IS 'x'",
    ),
    (
        "label_procedure",
        "SECURITY LABEL ON PROCEDURE p(int, numeric({q})) IS 'x'",
    ),
    (
        "label_aggregate",
        "SECURITY LABEL ON AGGREGATE a(numeric({q})) IS 'x'",
    ),
    (
        "label_aggregate_order",
        "SECURITY LABEL ON AGGREGATE a(int ORDER BY numeric({q})) IS 'x'",
    ),
];

/// The SQL of shape `shape` at `n` levels.
fn shape_sql(shape: &str, n: usize) -> String {
    shape.replace("{q}", &format!("{}1{}", "(".repeat(n), ")".repeat(n)))
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<shape index> <n> <stack bytes>`), parse that case on a thread of
/// that stack, drop the tree there, and print the outcome. Without it (a
/// normal test run) it does nothing.
#[test]
fn foreign_stack_child() {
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
            "foreign_stack_child",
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
/// crash or another error; past `max_depth` it is `RecursionLimit`.
#[test]
fn stack_shapes_fail_closed_on_a_256_kib_stack() {
    assert_shapes_fail_closed(SMALL_STACK);
}

/// The margin: the same on ddl_stack.rs's debug canary stack (224 KiB),
/// so a frame that grows on these paths fails here before it can
/// overflow 256 KiB.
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
            Some(o) if o == "Ok" && n <= max => {}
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
