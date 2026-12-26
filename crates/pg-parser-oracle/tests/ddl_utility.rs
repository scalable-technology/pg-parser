//! The M4a-1 utility statements against the oracle: the corpus under
//! corpus/sql/m4a/utility*.sql (transactions, the special SET forms, SHOW,
//! SET CONSTRAINTS, ALTER SYSTEM, LOCK, TRUNCATE, VACUUM, ANALYZE,
//! REINDEX, CLUSTER, LISTEN, UNLISTEN, NOTIFY, LOAD, CHECKPOINT, DO, CALL,
//! DEALLOCATE, CLOSE, FETCH, MOVE, COMMENT ON), its negatives
//! (corpus/negative/m4a/utility_*.sql), the forms left Unsupported, and a
//! mutation sweep of every corpus statement.

use std::fs;
use std::path::{Path, PathBuf};

use pg_parser_oracle::{check_parse_block, classify, diff_parse, Outcome};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(rel)
}

/// The `.sql` files in `dir` whose names start with `prefix`, sorted.
fn files(dir: &str, prefix: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus(dir))
        .unwrap_or_else(|e| panic!("read {dir}: {e}"))
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix))
        })
        .collect();
    files.sort();
    files
}

/// The valid corpus files of this slice.
fn valid_files() -> Vec<PathBuf> {
    let files = files("sql/m4a", "utility");
    assert_eq!(files.len(), 6, "corpus/sql/m4a/utility*.sql");
    files
}

/// Run `f` on a thread with a 256 MiB stack (the oracle's debug recursion
/// and the tree comparison need more than a test thread's).
fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn_scoped(s, f)
            .expect("spawn big-stack thread")
            .join()
            .expect("big-stack thread panicked")
    })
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

/// Each utility corpus file parsed as ONE input, so every statement's
/// `stmt_location` and `stmt_len` is compared, and unit by unit as `check
/// --mode parse` does: the oracle accepts every unit and every unit is
/// equal (none Unsupported).
#[test]
fn utility_corpus_is_equal() {
    let mut units = 0;
    for path in valid_files() {
        let sql = fs::read_to_string(&path).expect("read corpus file");
        let oracle = pg_query::parse(&sql).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let stmts = oracle.protobuf.stmts.len();
        assert!(stmts >= 40, "{path:?}: {stmts} statements");
        assert_equal_tree(&sql, stmts);
        let outcomes = check_parse_block(&sql);
        assert_eq!(outcomes.len(), stmts, "{path:?}");
        for (i, outcome) in outcomes.iter().enumerate() {
            assert_eq!(outcome, &Outcome::Equal, "{path:?} unit {i}");
        }
        units += stmts;
    }
    assert_eq!(units, 418, "utility corpus statements");
}

/// The negatives under corpus/negative/m4a/utility_*.sql: PostgreSQL
/// rejects each one, and pg-parser rejects each with a syntax error.
#[test]
fn utility_negatives_are_syntax_errors_in_both() {
    let files = files("negative/m4a", "utility_");
    assert_eq!(files.len(), 92, "corpus/negative/m4a/utility_*.sql");
    for path in files {
        let sql = fs::read_to_string(&path).expect("read negative");
        assert_both_reject(&sql);
    }
}

/// The edge shapes beside the negative files: the rejections next to the
/// shapes of corpus/sql/m4a/utility_edge.sql (interval fields of a time
/// zone, keyword names, signs, what may follow a `CALL`'s call, the
/// object kinds of `COMMENT ON`).
#[test]
fn utility_edge_negatives_are_syntax_errors_in_both() {
    for sql in [
        "SET TIME ZONE INTERVAL '1' YEAR TO MONTH",
        "SET TIME ZONE INTERVAL '1' SECOND(3)",
        "SET TIME ZONE INTERVAL(3) '1' HOUR",
        "SET TIME ZONE INTERVAL '1' DAY TO SECOND(2)",
        "SET TIME ZONE INTERVAL '1' MINUTE TO SECOND",
        "SET TIME ZONE INTERVAL '1' HOUR TO MINUTE x",
        "SET TIME ZONE INTERVAL '1' HOUR TO",
        "SET TIME ZONE INTERVAL '1' HOUR TO DAY",
        "SET TIME ZONE INTERVAL",
        "SET TIME ZONE INTERVAL (1)",
        "SET TIME ZONE INTERVAL (1) 'x' :: int",
        "SET TIME ZONE 'a' 'b'",
        "SET TIME ZONE default x",
        "SET TIME ZONE +'x'",
        "SET TRANSACTION SNAPSHOT 'x', 'y'",
        "SET NAMES 'a' 'b'",
        "SET NAMES DEFAULT 'x'",
        "SET NAMES $1",
        "SET XML OPTION",
        "SET xml option = 1",
        "SET SESSION AUTHORIZATION TO x",
        "SET SESSION CHARACTERISTICS AS TRANSACTION",
        "SET SESSION CHARACTERISTICS AS TRANSACTION SNAPSHOT 'x'",
        "SET SESSION CHARACTERISTICS",
        "SHOW TIME ZONE x",
        "SHOW ALL x",
        "SHOW all.x",
        "SHOW session authorization x",
        "SHOW transaction isolation level x",
        "SHOW a.select",
        "BEGIN ISOLATION LEVEL READ ONLY",
        "BEGIN NOT",
        "BEGIN TRANSACTION WORK",
        "BEGIN ISOLATION",
        "BEGIN ISOLATION LEVEL REPEATABLE",
        "ROLLBACK WORK PREPARED 'x'",
        "ROLLBACK TO SAVEPOINT a AND CHAIN",
        "SAVEPOINT a b",
        "START TRANSACTION, READ ONLY",
        "ABORT AND NO CHAIN x",
        "COMMIT PREPARED 'a' 'b'",
        "RELEASE SAVEPOINT a b",
        "ROLLBACK TO",
        "LOCK a IN MODE",
        "LOCK a, ONLY (b) *",
        "LOCK a IN ROW MODE",
        "LOCK a IN ACCESS MODE",
        "LOCK a IN SHARE UPDATE MODE",
        "LOCK a NOWAIT NOWAIT",
        "LOCK a IN EXCLUSIVE",
        "TRUNCATE ONLY a *",
        "TRUNCATE a RESTART IDENTITY RESTART IDENTITY",
        "TRUNCATE a CONTINUE",
        "TRUNCATE TABLE",
        "VACUUM FULL ANALYZE VERBOSE",
        "VACUUM (a 'x' y)",
        "VACUUM (a, )",
        "VACUUM (a null)",
        "VACUUM (a default)",
        "VACUUM (a +)",
        "VACUUM a.b.c.d",
        "VACUUM a (b.c)",
        "VACUUM (a) (b)",
        "VACUUM (a) full",
        "ANALYZE a (x,)",
        "ANALYZE VERBOSE VERBOSE",
        "REINDEX INDEX CONCURRENTLY",
        "REINDEX TABLE a b",
        "REINDEX SYSTEM a.b",
        "REINDEX",
        "REINDEX x",
        "REINDEX () TABLE a",
        "CLUSTER a USING i ON x",
        "CLUSTER VERBOSE (verbose)",
        "CLUSTER (verbose) VERBOSE a",
        "CLUSTER a.b ON c",
        "CLUSTER on",
        "CLUSTER a USING i.j",
        "CLUSTER verbose ON a",
        "CLUSTER i ON",
        "NOTIFY a ,",
        "NOTIFY a 'x'",
        "NOTIFY",
        "DO 'x' LANGUAGE",
        "DO 'x' 1",
        "DO LANGUAGE x.y 'z'",
        "CALL left.x(1)",
        "CALL p(1)(2)",
        "CALL p(1) || 'x'",
        "CALL p(1) at time zone 'x'",
        "CALL p(1) collate \"C\"",
        "CALL p(1) over (w)",
        "CALL p(1) within group (order by x)",
        "CALL $1()",
        "CALL p(1)[1]",
        "CALL p(1).x",
        "CALL p(1) 'x'",
        "CALL p(",
        "CALL p(1",
        "CALL coalesce(1)",
        "CALL substring('a', 1)",
        "CALL trim(x)",
        "CALL f(1) AND true",
        "CALL f(1) IS NULL",
        "CALL f(VARIADIC a, b)",
        "CALL f(*, 1)",
        "CALL f.*(1)",
        "CALL f[1](1)",
        "CALL varchar(1)",
        "CALL json_object()",
        "DEALLOCATE all x",
        "CLOSE all x",
        "FETCH FORWARD ALL FROM",
        "FETCH RELATIVE c",
        "FETCH c d",
        "FETCH FROM c d",
        "FETCH 2147483648 c",
        "FETCH -2147483648 c",
        "FETCH BACKWARD ALL",
        "FETCH 1.5 c",
        "FETCH absolute -1",
        "COMMENT ON TABLE a IS 'x' 'y'",
        "COMMENT ON FUNCTION f(int IS 'x'",
        "COMMENT ON EVENT TRIGGER IS 'x'",
        "COMMENT ON EVENT e IS 'x'",
        "COMMENT ON PROCEDURAL LANGUAGE IS 'x'",
        "COMMENT ON TRANSFORM FOR int LANGUAGE 'x' IS 'x'",
        "COMMENT ON OPERATOR CLASS c USING IS 'x'",
        "COMMENT ON TEXT SEARCH x y IS 'x'",
        "COMMENT ON FOREIGN DATA x IS 'x'",
        "COMMENT ON MATERIALIZED x IS 'x'",
        "COMMENT ON SERVER s.x IS 'x'",
        "COMMENT ON TABLE a IS $1",
        "COMMENT ON ROLE current_user IS 'x'",
        "COMMENT ON TABLE select IS 'x'",
        "COMMENT ON FUNCTION int(int) IS 'x'",
        "COMMENT ON CAST (int AS) IS 'x'",
        "ALTER SYSTEM SET a TO 1, DEFAULT",
        "ALTER SYSTEM SET a = ",
        "ALTER SYSTEM RESET",
        "ALTER SYSTEM RESET ALL x",
        "ALTER SYSTEM x",
        "ALTER SYSTEM SET \"time\" zone",
        "ALTER SYSTEM SET a",
        "ALTER SYSTEM SET a FROM",
        "ALTER SYSTEM SET LOCAL a TO 1",
        "ALTER SYSTEM SET a TO DEFAULT x",
        "SET CONSTRAINTS ALL, a DEFERRED",
        "SET CONSTRAINTS a.b.c.d DEFERRED",
        "SET CONSTRAINTS ONLY a DEFERRED",
        "SET CONSTRAINTS a DEFERRED x",
        "SET CONSTRAINTS a, DEFERRED",
        "PREPARE TRANSACTION 'x' 'y'",
        "PREPARE TRANSACTION $1",
        "UNLISTEN a b",
        "UNLISTEN * x",
        "LISTEN a.b",
        "LOAD 'a' 'b'",
    ] {
        assert_both_reject(sql);
    }
}

/// SET ROLE, SET SESSION AUTHORIZATION and SET search_path (security
/// critical: a caller checks the tree we return): every shape and quoting
/// beside the corpus, several statements in one input, and comments
/// between the tokens.
#[test]
fn role_and_search_path_sets_match_the_oracle() {
    for (sql, stmts) in [
        ("SET ROLE a; SET ROLE \"A\"; SET ROLE 'a'", 3),
        ("SET ROLE E'a\\'b'; SET ROLE $$x$$", 2),
        ("SET ROLE U&\"\\0061\"; SET ROLE \"\"\"q\"", 2),
        ("SET LOCAL ROLE NONE; SET SESSION ROLE none", 2),
        ("SET role /* c */ a", 1),
        ("SET ROLE trim; SET ROLE coalesce; SET ROLE interval", 3),
        (
            "SET SESSION AUTHORIZATION int; RESET SESSION AUTHORIZATION",
            2,
        ),
        (
            "SET SESSION AUTHORIZATION U&'\\0061'; SET SESSION AUTHORIZATION $2",
            2,
        ),
        ("SET LOCAL SESSION AUTHORIZATION 'x'", 1),
        ("SET search_path TO \"$user\", public", 1),
        ("SET SCHEMA 'a'; SET LOCAL SCHEMA $1", 2),
        ("SET LOCAL search_path FROM CURRENT", 1),
        ("SET SESSION search_path TO DEFAULT", 1),
        ("SET role = 'x'; SET session_authorization TO y", 2),
        (
            "SET ROLE aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            1,
        ),
        (
            "SET ROLE \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"",
            1,
        ),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// More rejections in the security-critical SET forms, in several
/// statements and after one that parses.
#[test]
fn role_and_search_path_negatives_are_syntax_errors() {
    for sql in [
        "SET ROLE a; SET ROLE",
        "SET ROLE session_user",
        "SET ROLE current_role",
        "SET ROLE ALL",
        "SET ROLE 1",
        "SET ROLE a.b",
        "SET ROLE a TO b",
        "SET LOCAL ROLE",
        "SET SESSION AUTHORIZATION DEFAULT x",
        "SET SESSION AUTHORIZATION 1",
        "SET SESSION AUTHORIZATION a, b",
        "SET SESSION AUTHORIZATION $1 $2",
        "SET SCHEMA",
        "SET SCHEMA DEFAULT",
        "SET SCHEMA 'a' 'b'",
        "SET search_path TO a,",
        "SET search_path TO DEFAULT, a",
        "SET search_path",
        "SET SESSION SESSION",
        "SET LOCAL LOCAL ROLE a",
        "SET search_path = a.b",
    ] {
        assert_both_reject(sql);
    }
}

/// The statements beside the corpus: several in one input, keyword names,
/// and the forms whose reading depends on the token after a keyword.
#[test]
fn utility_trees_match_the_oracle() {
    for (sql, stmts) in [
        ("BEGIN; SAVEPOINT a; RELEASE a; COMMIT", 4),
        ("START TRANSACTION;ROLLBACK", 2),
        ("SET TIME ZONE 'UTC'; SHOW TIME ZONE; RESET TIME ZONE", 3),
        ("SET TIME ZONE -2147483648", 1),
        ("SET TIME ZONE 0x10", 1),
        ("SET TIME ZONE INTERVAL '1' MINUTE", 1),
        ("SET XML OPTION DOCUMENT; SET xmloption TO content", 2),
        ("LOCK a; TRUNCATE a; VACUUM a; ANALYZE a", 4),
        ("VACUUM (format json) a", 1),
        ("VACUUM (format text) a", 1),
        ("ANALYZE (\"verbose\") a", 1),
        ("FETCH prior; FETCH first; FETCH last; FETCH relative", 4),
        ("FETCH backward; MOVE absolute", 2),
        ("FETCH FORWARD -1 c; FETCH RELATIVE 0 c", 2),
        ("CALL is(1); CALL current_schema(1); CALL collation(1)", 3),
        ("CALL p(a => 1, (SELECT 2), ARRAY[1, 2], 'x'::text)", 1),
        ("CALL f(*); CALL f(DISTINCT a); CALL f(a ORDER BY b)", 3),
        ("CALL \"F\".\"G\"(1)", 1),
        (
            "COMMENT ON TABLE a IS 'x'; COMMENT ON COLUMN a.b IS NULL",
            2,
        ),
        ("COMMENT ON CONSTRAINT c ON domain IS 'x'", 1),
        ("COMMENT ON TYPE interval day IS 'x'", 1),
        ("COMMENT ON TYPE time with time zone IS 'x'", 1),
        ("COMMENT ON LARGE OBJECT -1.5 IS 'x'", 1),
        ("COMMENT ON FUNCTION a.b.c IS 'x'", 1),
        ("COMMENT ON OPERATOR CLASS class USING btree IS 'x'", 1),
        ("DEALLOCATE PREPARE; DEALLOCATE prepare prepare", 2),
        ("UNLISTEN \"*\"", 1),
        ("CLOSE all_cursors", 1),
        ("DO $f$ BEGIN END $f$ LANGUAGE \"plpgsql\"", 1),
        (
            "ALTER SYSTEM SET a TO DEFAULT; ALTER SYSTEM RESET \"all\"",
            2,
        ),
    ] {
        assert_equal_tree(sql, stmts);
    }
}

/// What this slice leaves Unsupported (valid PostgreSQL, so Unsupported is
/// the only correct rejection): COMMENT ON AGGREGATE and OPERATOR, CALL of
/// the function `operator`, and `PREPARE transaction AS ...`.
#[test]
fn unbuilt_utility_forms_are_unsupported() {
    for sql in [
        "COMMENT ON AGGREGATE a(int) IS 'x'",
        "COMMENT ON OPERATOR + (int, int) IS 'x'",
        "COMMENT ON OPERATOR class.+ (int, int) IS 'x'",
        "CALL operator(1)",
        "PREPARE transaction AS SELECT 1",
        "PREPARE transaction (int) AS SELECT 1",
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

/// The bucket counts of a sweep.
#[derive(Debug, Default)]
struct Buckets {
    equal: usize,
    unsupported: usize,
    depth: usize,
    accepted: usize,
    failures: Vec<String>,
}

/// The tokens the sweep's substitutions put in a token's place.
const SUBSTITUTES: [&str; 26] = [
    "ALL",
    "DEFAULT",
    "TO",
    "FROM",
    "ON",
    "IS",
    "NULL",
    "select",
    "local",
    "session",
    "time",
    "only",
    "int",
    "substring",
    "coalesce",
    "verbose",
    "'s'",
    "1",
    "-1",
    "$1",
    "x",
    "(",
    ")",
    ",",
    ".",
    "*",
];

/// The mutants of `stmt` (one statement, no `;`) at its token boundaries
/// (`pg_query::scan`): (a) every truncation, (b) every single-token
/// deletion, (c) every single-token duplication, (d) every adjacent-token
/// swap, (e) completions that append a common token and then junk (a
/// sweep of prefixes alone cannot see a false accept), and (f) every
/// token replaced by each of [`SUBSTITUTES`].
fn mutants(stmt: &str) -> Vec<String> {
    let scan = pg_query::scan(stmt).unwrap_or_else(|e| panic!("{stmt:?}: scan: {e}"));
    let spans: Vec<(usize, usize)> = scan
        .tokens
        .iter()
        .map(|t| {
            (
                usize::try_from(t.start).expect("start"),
                usize::try_from(t.end).expect("end"),
            )
        })
        .collect();
    let mut out = Vec::new();
    for (i, &(start, end)) in spans.iter().enumerate() {
        // (a) the prefix that ends with token i (the whole statement too).
        out.push(stmt[..end].to_owned());
        // (b) token i deleted.
        out.push(format!("{}{}", &stmt[..start], &stmt[end..]));
        // (c) token i duplicated.
        out.push(format!(
            "{} {}{}",
            &stmt[..end],
            &stmt[start..end],
            &stmt[end..]
        ));
        // (d) tokens i and i + 1 swapped.
        if let Some(&(next_start, next_end)) = spans.get(i + 1) {
            out.push(format!(
                "{}{}{}{}{}",
                &stmt[..start],
                &stmt[next_start..next_end],
                &stmt[end..next_start],
                &stmt[start..end],
                &stmt[next_end..]
            ));
        }
        // (f) token i replaced by a token that a utility rule takes
        // somewhere (keywords of every class, each literal class, the
        // punctuation).
        for other in SUBSTITUTES {
            out.push(format!("{}{other}{}", &stmt[..start], &stmt[end..]));
        }
    }
    // (e) completions.
    for tail in [
        " ,", " , x", " )", " x", " 1", " 'x'", " ; x", " AND x", " , 1 )", " (", " .", " .x",
        " IS 'x'", " ON x", " TO x", " = 1",
    ] {
        out.push(format!("{stmt}{tail}"));
    }
    out
}

/// Every mutant of every utility corpus statement: zero `mismatch`, zero
/// `fail-open`, zero `oracle-error` (`Unsupported` and `depth` are
/// allowed). Prints the bucket counts.
#[test]
fn utility_mutation_sweep_has_no_mismatch_or_fail_open() {
    let mut stmts = Vec::new();
    for path in valid_files() {
        let sql = fs::read_to_string(&path).expect("read corpus file");
        let split = pg_query::split_with_parser(&sql).expect("oracle splits the corpus");
        // Without the file's header comment, which the first one holds.
        stmts.extend(split.into_iter().map(|s| {
            s.lines()
                .filter(|l| !l.starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_owned()
        }));
    }
    assert_eq!(stmts.len(), 418);
    let buckets = on_big_stack(|| {
        let mut b = Buckets::default();
        for stmt in &stmts {
            for sql in mutants(stmt) {
                let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                if oracle.is_ok() {
                    b.accepted += 1;
                }
                match classify(&sql, &oracle, &pure) {
                    Outcome::Equal => b.equal += 1,
                    Outcome::Unsupported => {
                        b.unsupported += 1;
                        if std::env::var_os("UTILITY_SWEEP_UNSUPPORTED").is_some() {
                            println!("unsupported: {sql:?}: {pure:?}");
                        }
                    }
                    Outcome::Depth => b.depth += 1,
                    other => b.failures.push(format!("{sql:?}: {other:?}")),
                }
            }
        }
        b
    });
    println!(
        "utility mutation sweep: equal={} unsupported={} depth={} failures={} (oracle accepted {})",
        buckets.equal,
        buckets.unsupported,
        buckets.depth,
        buckets.failures.len(),
        buckets.accepted
    );
    assert!(
        buckets.failures.is_empty(),
        "{} failures:\n{}",
        buckets.failures.len(),
        buckets.failures.join("\n")
    );
    // The sweep is real: thousands of cases, and both verdicts reached.
    assert!(buckets.equal > 10_000, "{buckets:?}");
    assert!(buckets.accepted > 900, "{buckets:?}");
}

/// The `SET` heads whose reading turns on the tokens after them (review
/// F1): each special keyword of `set_rest`, `reset_rest` and `SHOW`, the
/// two-keyword heads, and the second keywords alone (each also a `ColId`,
/// so a `var_name` before `TO`, `=`, `.` or `FROM`), under every prefix,
/// with every generic continuation, in every caller of `set_rest`,
/// `set_rest_more` and `reset_rest`. LALR(1) takes a special form only
/// on its real lookahead (`SET SESSION characteristics TO 'x'` is the
/// generic `SET SESSION set_rest`, `characteristics` the `var_name`), so
/// each case is classified against the oracle: zero mismatch, zero
/// fail-open, zero Unsupported. Prints the bucket counts.
#[test]
fn set_special_heads_take_the_oracle_lookahead() {
    const HEADS: [&str; 25] = [
        "ROLE",
        "SESSION",
        "SESSION AUTHORIZATION",
        "SESSION CHARACTERISTICS",
        "CHARACTERISTICS",
        "AUTHORIZATION",
        "TIME",
        "TIME ZONE",
        "ZONE",
        "TRANSACTION",
        "TRANSACTION SNAPSHOT",
        "TRANSACTION ISOLATION",
        "TRANSACTION ISOLATION LEVEL",
        "SNAPSHOT",
        "ISOLATION",
        "SCHEMA",
        "NAMES",
        "XML",
        "XML OPTION",
        "OPTION",
        "CATALOG",
        "CONSTRAINTS",
        "LOCAL",
        "ALL",
        "a",
    ];
    const PREFIXES: [&str; 3] = ["", "LOCAL ", "SESSION "];
    const CONTINUATIONS: [&str; 7] = [
        " TO 1",
        " = 1",
        " TO DEFAULT",
        " FROM CURRENT",
        ".x = 1",
        ".x",
        "",
    ];
    const CALLERS: [&str; 10] = [
        "SET {}",
        "RESET {}",
        "SHOW {}",
        "CREATE FUNCTION f() RETURNS int SET {} AS 'x'",
        "CREATE FUNCTION f() RETURNS int RESET {} AS 'x'",
        "ALTER FUNCTION f() SET {}",
        "ALTER ROLE a SET {}",
        "ALTER ROLE a IN DATABASE d RESET {}",
        "ALTER DATABASE d SET {}",
        "ALTER DATABASE d RESET {}",
    ];
    let mut cases = Vec::new();
    for caller in CALLERS {
        for prefix in PREFIXES {
            for head in HEADS {
                for continuation in CONTINUATIONS {
                    cases.push(caller.replace("{}", &format!("{prefix}{head}{continuation}")));
                }
            }
        }
    }
    assert_eq!(cases.len(), 10 * 3 * 25 * 7);
    let buckets = on_big_stack(|| {
        let mut b = Buckets::default();
        for sql in &cases {
            let oracle = pg_query::parse(sql).map(|r| r.protobuf);
            let pure = pg_parser::parse(sql).map(|r| r.protobuf);
            if oracle.is_ok() {
                b.accepted += 1;
            }
            match classify(sql, &oracle, &pure) {
                Outcome::Equal => b.equal += 1,
                Outcome::Unsupported => {
                    b.unsupported += 1;
                    b.failures.push(format!("{sql:?}: Unsupported: {pure:?}"));
                }
                Outcome::Depth => b.depth += 1,
                other => b.failures.push(format!("{sql:?}: {other:?}")),
            }
        }
        b
    });
    println!(
        "set special heads: equal={} unsupported={} depth={} failures={} (oracle accepted {})",
        buckets.equal,
        buckets.unsupported,
        buckets.depth,
        buckets.failures.len(),
        buckets.accepted
    );
    assert!(
        buckets.failures.is_empty(),
        "{} failures:\n{}",
        buckets.failures.len(),
        buckets.failures.join("\n")
    );
    // Every case equal, and both verdicts reached.
    assert_eq!(buckets.equal, cases.len(), "{buckets:?}");
    // The oracle (pinned) accepts these many; the rest it rejects.
    assert_eq!(buckets.accepted, 757, "{buckets:?}");
    // The review's five inputs: the oracle accepts each (the generic `SET
    // SESSION set_rest`, `characteristics` the variable, not local).
    for sql in [
        "SET SESSION characteristics TO 'x'",
        "SET SESSION characteristics = 1",
        "SET SESSION characteristics TO DEFAULT",
        "SET SESSION characteristics FROM CURRENT",
        "SET SESSION characteristics.a = 1",
    ] {
        assert_equal_tree(sql, 1);
    }
}
