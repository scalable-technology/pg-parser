//! W3-j, the last two table gaps, against the oracle: `EXCLUDE` table
//! constraints (`CREATE TABLE`, `ALTER TABLE ... ADD`) and partition keys
//! that are expressions (`PARTITION BY ... (f(a))`, `((a + 1))`)
//! (crates/pg-parser/src/parser/ddl/table_column.rs and table.rs).
//!
//! - [`PROBES`]: hand-made forms of every clause, valid or not, each
//!   equal (the same tree, or both reject);
//! - a mutation sweep over every probe the oracle accepts: each
//!   truncation at a token boundary, each completed with a few tokens
//!   (a sweep of prefixes alone cannot see a false accept), each
//!   single-token deletion, duplication and adjacent swap, and each token
//!   replaced by, or preceded by, each of [`SUBSTITUTES`]: zero mismatch,
//!   fail-open and oracle-error, and no Unsupported the oracle accepts;
//! - the nesting shapes of these forms ([`SHAPES`]) at `max_depth`, one
//!   past it and 10^5 levels on a 256 KiB debug stack, each in a child
//!   process: `Ok` or `RecursionLimit`, never a crash;
//! - with `PG17_REGRESS_DIR` set, every PostgreSQL 17.4 regress statement
//!   that holds `EXCLUDE` or `PARTITION BY`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use pg_parser_oracle::{check_parse_block, classify, Outcome};

/// The PostgreSQL 17.4 regress SQL files, when `PG17_REGRESS_DIR` names
/// their directory (they are not in this repository). Every statement of
/// them that holds `EXCLUDE` or `PARTITION BY` is equal (the same tree, or
/// both reject), but those inside a `CREATE SCHEMA` with schema elements,
/// which are Unsupported for that (another slice; at most
/// [`SCHEMA_ELEMENT_UNITS`]). Measured 2026-12-27: 876 equal, 10 schema
/// element; before this slice 30 were Unsupported for `EXCLUDE` and 19
/// for a partition key expression.
const SCHEMA_ELEMENT_UNITS: usize = 10;

#[test]
fn regress_exclude_and_partition_units_match_the_oracle() {
    let Some(dir) = std::env::var_os("PG17_REGRESS_DIR").map(PathBuf::from) else {
        println!("PG17_REGRESS_DIR is unset: skipped");
        return;
    };
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("read PG17_REGRESS_DIR")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut schema_elements = 0;
    for file in &files {
        // A few regress files are not UTF-8 (the encoding tests).
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let Ok(units) = pg_query::split_with_scanner(&text) else {
            continue;
        };
        for unit in units {
            let upper = unit.to_ascii_uppercase();
            if !(upper.contains("EXCLUDE") || upper.contains("PARTITION BY")) {
                continue;
            }
            for outcome in check_parse_block(unit) {
                let bucket = match &outcome {
                    Outcome::Equal => "equal",
                    Outcome::Unsupported => "unsupported",
                    Outcome::Depth => "depth",
                    Outcome::Mismatch(_) => "mismatch",
                    Outcome::FailOpen(_) => "fail-open",
                    Outcome::OracleError(_) => "oracle-error",
                };
                *counts.entry(bucket).or_default() += 1;
                if outcome == Outcome::Unsupported
                    && matches!(
                        pg_parser::parse(unit),
                        Err(pg_parser::Error::Unsupported { ref feature, .. })
                            if feature.starts_with("schema element")
                    )
                {
                    schema_elements += 1;
                } else if outcome != Outcome::Equal {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    failures.push(format!("{bucket} {name}: {unit:?}: {outcome:?}"));
                }
            }
        }
    }
    println!("regress EXCLUDE / PARTITION BY units: {counts:?}, {schema_elements} schema element");
    for f in failures.iter().take(60) {
        println!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} not equal", failures.len());
    assert!(schema_elements <= SCHEMA_ELEMENT_UNITS, "{schema_elements}");
    assert!(counts.get("equal").copied().unwrap_or_default() >= 876);
}

/// Hand probes, one statement each: every form of `EXCLUDE` and of a
/// partition key, valid or not. Each is equal (the same tree, or both
/// reject), never Unsupported.
const PROBES: &[&str] = &[
    // EXCLUDE: elements.
    "CREATE TABLE t (EXCLUDE (a WITH =))",
    "CREATE TABLE t (a int, EXCLUDE USING gist (a WITH =, (a+1) COLLATE \"C\" text_ops (x=1) DESC NULLS LAST WITH OPERATOR(pg_catalog.&&)) INCLUDE (b) WITH (fillfactor=70) USING INDEX TABLESPACE ts WHERE (a > 0) DEFERRABLE INITIALLY DEFERRED)",
    "CREATE TABLE t (EXCLUDE (lower(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (s.f(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (left(a, 1) WITH =))",
    "CREATE TABLE t (EXCLUDE (lower(a) desc nulls first WITH =))",
    "CREATE TABLE t (EXCLUDE (a text_ops (x=1) WITH =))",
    "CREATE TABLE t (EXCLUDE (a s.text_ops WITH =))",
    "CREATE TABLE t (EXCLUDE (a nulls WITH =))",
    "CREATE TABLE t (EXCLUDE (a ASC WITH =))",
    "CREATE TABLE t (EXCLUDE (a NULLS FIRST WITH =))",
    "CREATE TABLE t (EXCLUDE (a NULLS WITH =))",
    "CREATE TABLE t (EXCLUDE (a NULLS LAST ASC WITH =))",
    "CREATE TABLE t (EXCLUDE (a with WITH =))",
    "CREATE TABLE t (EXCLUDE (a COLLATE \"C\" WITH =))",
    "CREATE TABLE t (EXCLUDE (a COLLATE WITH =))",
    "CREATE TABLE t (EXCLUDE (current_date WITH =))",
    "CREATE TABLE t (EXCLUDE (current_time(2) WITH =))",
    "CREATE TABLE t (EXCLUDE (cast(a as int) WITH =))",
    "CREATE TABLE t (EXCLUDE (coalesce(a, b) WITH =))",
    "CREATE TABLE t (EXCLUDE (coalesce WITH =))",
    "CREATE TABLE t (EXCLUDE (collation for (a) WITH =))",
    "CREATE TABLE t (EXCLUDE (f(a)::int WITH =))",
    "CREATE TABLE t (EXCLUDE (f(a) filter (where a) WITH =))",
    "CREATE TABLE t (EXCLUDE (f(a) over () WITH =))",
    "CREATE TABLE t (EXCLUDE (f(a) filter WITH =))",
    "CREATE TABLE t (EXCLUDE (int(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (operator(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (row(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (array[a] WITH =))",
    "CREATE TABLE t (EXCLUDE (case when a then 1 end WITH =))",
    "CREATE TABLE t (EXCLUDE (a.b WITH =))",
    "CREATE TABLE t (EXCLUDE (1 WITH =))",
    "CREATE TABLE t (EXCLUDE ('x' WITH =))",
    "CREATE TABLE t (EXCLUDE ((SELECT 1) WITH =))",
    "CREATE TABLE t (EXCLUDE (((SELECT 1)) WITH =))",
    "CREATE TABLE t (EXCLUDE ((a, b) WITH =))",
    "CREATE TABLE t (EXCLUDE ((a) WITH =))",
    "CREATE TABLE t (EXCLUDE ((a::circle) WITH &&))",
    "CREATE TABLE t (EXCLUDE (json_arrayagg(a) WITH =))",
    "CREATE TABLE t (EXCLUDE (xmlelement(name a) WITH =))",
    "CREATE TABLE t (EXCLUDE ())",
    "CREATE TABLE t (EXCLUDE (a))",
    "CREATE TABLE t (EXCLUDE (a WITH))",
    "CREATE TABLE t (EXCLUDE (a WITH =,))",
    "CREATE TABLE t (EXCLUDE (a WITH = b WITH =))",
    "CREATE TABLE t (EXCLUDE (a WITH =, b WITH <>))",
    // EXCLUDE: operators.
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(=)))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(s.=)))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR (pg_catalog.&&)))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(a.b.c.=)))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(OPERATOR(=))))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR()))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(=))",
    "CREATE TABLE t (EXCLUDE (a WITH OPERATOR(= =)))",
    "CREATE TABLE t (EXCLUDE (a WITH operator.=))",
    "CREATE TABLE t (EXCLUDE (a WITH s.=))",
    "CREATE TABLE t (EXCLUDE (a WITH a.b.=))",
    "CREATE TABLE t (EXCLUDE (a WITH \"a\".=))",
    "CREATE TABLE t (EXCLUDE (a WITH abort.=))",
    "CREATE TABLE t (EXCLUDE (a WITH select.=))",
    "CREATE TABLE t (EXCLUDE (a WITH left.=))",
    "CREATE TABLE t (EXCLUDE (a WITH a.=.b))",
    "CREATE TABLE t (EXCLUDE (a WITH ordinality.=))",
    "CREATE TABLE t (EXCLUDE (a WITH time.=))",
    "CREATE TABLE t (EXCLUDE (a WITH a))",
    "CREATE TABLE t (EXCLUDE (a WITH +))",
    "CREATE TABLE t (EXCLUDE (a WITH -))",
    "CREATE TABLE t (EXCLUDE (a WITH <>))",
    "CREATE TABLE t (EXCLUDE (a WITH !=))",
    "CREATE TABLE t (EXCLUDE (a WITH ~~))",
    "CREATE TABLE t (EXCLUDE (a WITH *))",
    "CREATE TABLE t (EXCLUDE (a WITH <=))",
    "CREATE TABLE t (EXCLUDE (a WITH -|-))",
    "CREATE TABLE t (EXCLUDE (a WITH =>))",
    "CREATE TABLE t (EXCLUDE (a WITH AND))",
    "CREATE TABLE t (EXCLUDE (a WITH LIKE))",
    "CREATE TABLE t (EXCLUDE (a WITH ::))",
    // EXCLUDE: the clauses after the list.
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE (a > 1), b int)",
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE a > 1)",
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE (a, b))",
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE ())",
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE)",
    "CREATE TABLE t (EXCLUDE (a WITH =) INCLUDE (b, c))",
    "CREATE TABLE t (EXCLUDE (a WITH =) INCLUDE ())",
    "CREATE TABLE t (EXCLUDE (a WITH =) INCLUDE b)",
    "CREATE TABLE t (EXCLUDE (a WITH =) INCLUDE ((b)))",
    "CREATE TABLE t (EXCLUDE (a WITH =) WITH (fillfactor = 70, x))",
    "CREATE TABLE t (EXCLUDE (a WITH =) WITH ())",
    "CREATE TABLE t (EXCLUDE (a WITH =) USING INDEX TABLESPACE x)",
    "CREATE TABLE t (EXCLUDE (a WITH =) USING INDEX x)",
    "CREATE TABLE t (EXCLUDE (a WITH =) USING INDEX TABLESPACE x INCLUDE (b))",
    "CREATE TABLE t (EXCLUDE (a WITH =) WHERE (a) INCLUDE (b))",
    "CREATE TABLE t (EXCLUDE (a WITH =) WITH (x) INCLUDE (b))",
    "CREATE TABLE t (EXCLUDE (a WITH =) INCLUDE (b) WITH (x) USING INDEX TABLESPACE y WHERE (z) NOT DEFERRABLE)",
    "CREATE TABLE t (EXCLUDE (a WITH =) NOT VALID)",
    "CREATE TABLE t (EXCLUDE (a WITH =) NO INHERIT)",
    "CREATE TABLE t (EXCLUDE (a WITH =) NOT DEFERRABLE INITIALLY IMMEDIATE)",
    "CREATE TABLE t (EXCLUDE (a WITH =) NOT DEFERRABLE INITIALLY DEFERRED)",
    "CREATE TABLE t (EXCLUDE (a WITH =) INITIALLY DEFERRED)",
    "CREATE TABLE t (EXCLUDE (a WITH =) DEFERRABLE)",
    "CREATE TABLE t (EXCLUDE (a WITH =) DEFERRABLE DEFERRABLE)",
    "CREATE TABLE t (EXCLUDE (a WITH =) ENFORCED)",
    // EXCLUDE: the access method, the keyword's other uses, names.
    "CREATE TABLE t (EXCLUDE USING gist (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING INDEX (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING \"gist\" (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING s.gist (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING select (a WITH =))",
    "CREATE TABLE t (EXCLUDE USING gist)",
    "CREATE TABLE t (EXCLUDE)",
    "CREATE TABLE t (EXCLUDE a WITH =)",
    "CREATE TABLE t (exclude int)",
    "CREATE TABLE t (exclude int, EXCLUDE (exclude WITH =))",
    "CREATE TABLE t (CONSTRAINT c EXCLUDE (a WITH =))",
    "CREATE TABLE t (CONSTRAINT exclude EXCLUDE (a WITH =))",
    "CREATE TABLE t (a int EXCLUDE (a WITH =))",
    "CREATE TABLE t (a int CONSTRAINT c EXCLUDE (a WITH =))",
    "CREATE TABLE t OF ty (EXCLUDE (a WITH =))",
    "CREATE TABLE t PARTITION OF p (EXCLUDE (a WITH =)) FOR VALUES IN (1)",
    "CREATE FOREIGN TABLE t (a int, EXCLUDE (a WITH =)) SERVER s",
    "CREATE TABLE t (a int, EXCLUDE (a WITH =)); CREATE TABLE u (EXCLUDE (b WITH <>))",
    "CREATE TABLE t (EXCLUDE (a WITH =) /* c */ WHERE /* d */ (a))",
    // EXCLUDE in ALTER TABLE.
    "ALTER TABLE t ADD EXCLUDE (a WITH =)",
    "ALTER TABLE t ADD EXCLUDE USING gist (a WITH &&)",
    "ALTER TABLE t ADD CONSTRAINT x EXCLUDE (a WITH =)",
    "ALTER TABLE t ADD CONSTRAINT c EXCLUDE (a WITH =) NOT VALID",
    "ALTER TABLE t ADD CONSTRAINT c EXCLUDE (a WITH =) DEFERRABLE INITIALLY DEFERRED",
    "ALTER TABLE t ADD EXCLUDE ((f1 LIKE 'a') WITH =), ADD EXCLUDE (b WITH <>)",
    "ALTER TABLE t ALTER f1 SET DATA TYPE TEXT, ADD EXCLUDE ((f1 LIKE 'a') WITH =)",
    "ALTER TABLE t ADD exclude int",
    "ALTER TABLE t ADD exclude",
    "ALTER TABLE t ADD COLUMN exclude int",
    "ALTER TABLE t ADD EXCLUDE (a WITH =) WHERE (a > 1)",
    "ALTER FOREIGN TABLE t ADD EXCLUDE (a WITH =)",
    // Partition keys.
    "CREATE TABLE t (a int) PARTITION BY RANGE (lower(a) COLLATE \"C\" text_ops, (a+1), a)",
    "CREATE TABLE t (a text) PARTITION BY LIST (lower(a))",
    "CREATE TABLE t (a text) PARTITION BY LIST (s.f(a))",
    "CREATE TABLE t (a text) PARTITION BY RANGE (left(a, 1))",
    "CREATE TABLE t (a text) PARTITION BY HASH (ltrim(c, 'A'))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (const_func())",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a oid_ops, plusone(b), c collate \"default\", d collate \"C\")",
    "CREATE TABLE t (a int) PARTITION BY RANGE ((a+1), substr(b, 1, 5))",
    "CREATE TABLE t (a text) PARTITION BY RANGE (substr(a, 1) collate \"POSIX\", substr(a, 1) collate \"C\")",
    "CREATE TABLE t (a int) PARTITION BY RANGE (current_date)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (current_time(2))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (cast(a as int))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (coalesce(a, b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (coalesce)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (collation for (a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (extract(year from a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (json_objectagg(a : b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (xmlelement(name a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a)::int)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) filter (where a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) over ())",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) within group (order by a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) filter)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) s.ops)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) COLLATE \"C\" s.ops)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) ops (x=1))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) DESC)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(VARIADIC a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a ORDER BY b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(DISTINCT a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(*))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a => 1))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a)(b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a).b)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a)[1])",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a) + 1)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f(a)))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (f()",
    "CREATE TABLE t (a int) PARTITION BY RANGE (int(a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (operator(a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (row(a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (array[a])",
    "CREATE TABLE t (a int) PARTITION BY RANGE (exists (select 1))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (grouping(a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (case when a then 1 end)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a.b)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a.b.c(d))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (1)",
    "CREATE TABLE t (a int) PARTITION BY RANGE ('x')",
    "CREATE TABLE t (a int) PARTITION BY RANGE ($1)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (- a)",
    "CREATE TABLE t (a int) PARTITION BY RANGE ((SELECT 1))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (((SELECT 1)))",
    "CREATE TABLE t (a int) PARTITION BY RANGE ((a, b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE ((a))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (())",
    "CREATE TABLE t (a int) PARTITION BY RANGE ()",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a,)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a COLLATE)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a ops ops)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (a NULLS FIRST)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (lower)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (left)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (current_user)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (user)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (nulls)",
    "CREATE TABLE t (a int) PARTITION BY RANGE (nullif(a, b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (merge_action())",
    "CREATE TABLE t (a int) PARTITION BY range (length(b))",
    "CREATE TABLE t (a int) PARTITION BY RANGE (length(b)) USING heap",
    "CREATE TABLE t (a int) PARTITION BY foo (lower(a))",
    "CREATE TABLE t PARTITION OF p FOR VALUES IN (1) PARTITION BY LIST (lower(a))",
    "CREATE TABLE t (a int, EXCLUDE (a WITH =)) PARTITION BY RANGE (a)",
    "CREATE TABLE t (a int, EXCLUDE (lower(a) WITH =)) PARTITION BY LIST (lower(a))",
];

/// Every probe is equal: the same tree, or both reject; no Unsupported.
#[test]
fn hand_probes_are_equal() {
    let mut failures = Vec::new();
    let (mut accepted, mut rejected) = (0, 0);
    for sql in PROBES {
        for outcome in check_parse_block(sql) {
            if outcome != Outcome::Equal {
                failures.push(format!("{sql:?}: {outcome:?}"));
            } else if pg_query::parse(sql).is_ok() {
                accepted += 1;
            } else {
                rejected += 1;
            }
        }
    }
    println!("probes: accepted={accepted} rejected={rejected}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(accepted >= 60 && rejected >= 60, "{accepted} {rejected}");
}

/// The `processCASbits` errors of an `EXCLUDE` name it, as the oracle's
/// do: [`hand_probes_are_equal`] sees only that both reject.
#[test]
fn exclude_attribute_errors_match_the_oracle() {
    for (sql, message) in [
        (
            "CREATE TABLE t (EXCLUDE (a WITH =) NOT VALID)",
            "EXCLUDE constraints cannot be marked NOT VALID",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c EXCLUDE (a WITH =) NO INHERIT",
            "EXCLUDE constraints cannot be marked NO INHERIT",
        ),
    ] {
        let oracle = pg_query::parse(sql).map(|_| ());
        assert!(
            matches!(&oracle, Err(pg_query::Error::Parse(m)) if m.contains(message)),
            "{sql:?}: {oracle:?}"
        );
        let pure = pg_parser::parse(sql).map(|_| ());
        assert!(
            matches!(&pure, Err(pg_parser::Error::Syntax { message: m, .. }) if m == message),
            "{sql:?}: {pure:?}"
        );
    }
}

// ---- the mutation sweep ------------------------------------------------

/// What a truncation is completed with: tokens that end or continue an
/// element, an operator, a list or the statement.
const COMPLETIONS: [&str; 10] = [
    ")",
    "))",
    ",",
    " x",
    " WITH =)",
    " WITH =))",
    ".=)",
    " (x))",
    " 1)",
    " = 1))",
];

/// What a token is replaced with, or inserted before it: the punctuation
/// and the keywords of `EXCLUDE`, `index_elem`, `part_elem` and the
/// clauses around them.
const SUBSTITUTES: [&str; 32] = [
    ",",
    ")",
    "(",
    ".",
    "=",
    "::",
    "x",
    "1",
    "'s'",
    "WITH",
    "OPERATOR",
    "USING",
    "INCLUDE",
    "WHERE",
    "COLLATE",
    "ASC",
    "DESC",
    "NULLS",
    "FIRST",
    "NOT",
    "VALID",
    "DEFERRABLE",
    "INITIALLY",
    "INDEX",
    "TABLESPACE",
    "FILTER",
    "OVER",
    "SELECT",
    "EXCLUDE",
    "PARTITION",
    "BY",
    "CONSTRAINT",
];

/// The byte spans of `sql`'s tokens, from the oracle's scanner (comments
/// included, so a mutation never splits one).
fn token_spans(sql: &str) -> Vec<(usize, usize)> {
    let scan = pg_query::scan(sql).expect("the oracle scans the probe");
    scan.tokens
        .iter()
        .filter_map(|t| Some((usize::try_from(t.start).ok()?, usize::try_from(t.end).ok()?)))
        .collect()
}

/// Every mutant of `sql` (module docs).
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

/// The mutation sweep (module docs) over every probe the oracle accepts.
#[test]
fn mutation_sweep_finds_no_mismatch_or_fail_open() {
    let mut all = BTreeSet::new();
    for sql in PROBES.iter().filter(|sql| pg_query::parse(sql).is_ok()) {
        mutants(sql, &mut all);
    }
    let all: Vec<String> = all.into_iter().collect();
    assert!(all.len() > 100_000, "{} mutants", all.len());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 8));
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
    println!("mutation sweep: {} mutants", all.len());
    for (bucket, n) in &counts {
        println!("  {bucket}: {n}");
    }
    for f in failures.iter().take(40) {
        println!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} failures", failures.len());
    assert!(counts.get("both-accept").copied().unwrap_or_default() > 10_000);
}

/// Classify each mutant: the bucket counts (`equal` split into both
/// accepting and both rejecting, `unsupported` by feature) and every
/// mismatch, fail-open and oracle-error, and every Unsupported the oracle
/// accepts. An Unsupported the oracle rejects is a fail-closed reject of
/// a form other slices own (a statement not built, an expression rule).
fn sweep(part: &[String]) -> (BTreeMap<String, usize>, Vec<String>) {
    let mut counts = BTreeMap::new();
    let mut failures = Vec::new();
    for sql in part {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        let outcome = classify(sql, &oracle, &pure);
        let bucket = match &outcome {
            Outcome::Equal if oracle.is_ok() => "both-accept",
            Outcome::Equal => "both-reject",
            Outcome::Unsupported => "unsupported",
            Outcome::Depth => "depth",
            Outcome::Mismatch(_) => "mismatch",
            Outcome::FailOpen(_) => "fail-open",
            Outcome::OracleError(_) => "oracle-error",
        };
        *counts.entry(bucket.to_owned()).or_default() += 1;
        if let Err(pg_parser::Error::Unsupported { feature, .. }) = &pure {
            let what = feature.split(" starting with").next().unwrap_or_default();
            *counts.entry(format!("unsupported: {what}")).or_default() += 1;
            if oracle.is_ok() {
                failures.push(format!(
                    "unsupported, the oracle accepts {sql:?}: {feature}"
                ));
            }
        }
        if outcome.is_failure() {
            failures.push(format!("{bucket} {sql:?}: {outcome:?}"));
        }
    }
    (counts, failures)
}

// ---- depth on a small stack --------------------------------------------

/// The stack of the contract: what the depth tests of crates/pg-parser
/// and tests/ddl_stack.rs use.
const SMALL_STACK: usize = 256 * 1024;

/// The canary's stack, as tests/ddl_stack.rs's: 32 KiB under
/// [`SMALL_STACK`] in a debug build. Measured (aarch64 macOS, debug,
/// 2026-12-27): every shape here fits 200 KiB and not 184 KiB, the band
/// of the other DDL shapes (196 KiB), so a frame that grows on these paths
/// fails here before it can overflow 256 KiB. The `JSON_SCALAR` and
/// `JSON_ARRAY` shapes (about 845 bytes a level, the heaviest operand)
/// need a 209 KiB request, 224 KiB in 16 KiB pages (2026-12-28): they fit
/// here because `EXCLUDE` and `PARTITION BY` charge levels for their
/// readers' frames (parser/ddl/table_column.rs, `EXCLUDE_LEVELS`).
const CANARY_STACK: usize = if cfg!(debug_assertions) {
    224 * 1024
} else {
    96 * 1024
};

/// The variable that makes [`gaps_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_GAPS_STACK_CASE";

/// The nesting shapes of these forms: a name and the SQL, with `{q}` for
/// `n` nested parentheses around `1`, `{p}` for `n` chained `1 + (`, `{f}`
/// for `n` nested calls `f(`, `{s}` for `n` nested `JSON_SCALAR(`, `{a}`
/// for `n` nested `JSON_ARRAY(`, `{x}` for `n` nested `XMLSERIALIZE(`,
/// and `{o}` for an operator with `n` schema names (`a.a.=`, each an
/// `enter()` of `any_operator`). The `exclude_opclass_*` shapes put the
/// nesting in a type modifier of an operator class option: the deepest
/// reader stack on these paths (Codex review of W3-j, 2026-12-28: it
/// overflowed 256 KiB at 252 to 255 levels, under `max_depth`).
const SHAPES: &[(&str, &str)] = &[
    ("exclude_paren_q", "CREATE TABLE t (EXCLUDE (({q}) WITH =))"),
    (
        "exclude_paren_p",
        "CREATE TABLE t (a int, EXCLUDE (({p}) WITH =))",
    ),
    ("exclude_call_q", "CREATE TABLE t (EXCLUDE (f({q}) WITH =))"),
    ("exclude_call_f", "CREATE TABLE t (EXCLUDE ({f} WITH =))"),
    (
        "exclude_cast_q",
        "CREATE TABLE t (EXCLUDE (cast({q} AS int) WITH =))",
    ),
    (
        "exclude_where_p",
        "CREATE TABLE t (EXCLUDE USING gist (a WITH &&) WHERE ({p}))",
    ),
    (
        "exclude_operator_o",
        "CREATE TABLE t (EXCLUDE (a WITH {o}))",
    ),
    (
        "exclude_decorated_o",
        "CREATE TABLE t (EXCLUDE (a WITH OPERATOR({o})))",
    ),
    (
        "exclude_opclass_json_scalar",
        "CREATE TABLE t (EXCLUDE (a o(x=t({s})) WITH =))",
    ),
    (
        "exclude_opclass_json_array",
        "CREATE TABLE t (EXCLUDE (a o(x=t({a})) WITH =))",
    ),
    (
        "exclude_opclass_xmlserialize",
        "CREATE TABLE t (EXCLUDE (a o(x=t({x})) WITH =))",
    ),
    (
        "exclude_call_json_scalar",
        "CREATE TABLE t (EXCLUDE ({s} WITH =))",
    ),
    (
        "alter_exclude_opclass_json_array",
        "ALTER TABLE t ADD EXCLUDE (a o(x=t({a})) WITH =)",
    ),
    (
        "alter_exclude_paren_q",
        "ALTER TABLE t ADD EXCLUDE (({q}) WITH =)",
    ),
    (
        "alter_exclude_where_q",
        "ALTER TABLE t ADD CONSTRAINT c EXCLUDE (a WITH =) WHERE ({q})",
    ),
    (
        "partition_paren_q",
        "CREATE TABLE t (a int) PARTITION BY RANGE (({q}))",
    ),
    (
        "partition_paren_p",
        "CREATE TABLE t (a int) PARTITION BY LIST (({p}))",
    ),
    (
        "partition_call_q",
        "CREATE TABLE t (a int) PARTITION BY RANGE (f({q}))",
    ),
    (
        "partition_call_f",
        "CREATE TABLE t (a int) PARTITION BY HASH ({f})",
    ),
    (
        "partition_coalesce_p",
        "CREATE TABLE t (a int) PARTITION BY RANGE (coalesce({p}, a) COLLATE \"C\")",
    ),
    (
        "partition_of_q",
        "CREATE TABLE t PARTITION OF u FOR VALUES IN (1) PARTITION BY RANGE (s.f({q}))",
    ),
    (
        "partition_json_scalar",
        "CREATE TABLE t (a int) PARTITION BY RANGE ({s})",
    ),
    (
        "partition_json_array",
        "CREATE TABLE t (a int) PARTITION BY RANGE (({a}))",
    ),
    (
        "partition_xmlserialize",
        "CREATE TABLE t (a int) PARTITION BY RANGE ({x})",
    ),
];

/// The SQL of `shape` at `n` levels.
fn shape_sql(shape: &str, n: usize) -> String {
    let q = format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let p = format!("{}1{}", "1 + (".repeat(n), ")".repeat(n));
    let f = format!("{}1{}", "f(".repeat(n), ")".repeat(n));
    let s = format!("{}1{}", "JSON_SCALAR(".repeat(n), ")".repeat(n));
    let a = format!("{}1{}", "JSON_ARRAY(".repeat(n), ")".repeat(n));
    let x = format!(
        "{}1{}",
        "XMLSERIALIZE(CONTENT ".repeat(n),
        " AS text)".repeat(n)
    );
    let o = format!("{}=", "a.".repeat(n));
    shape
        .replace("{q}", &q)
        .replace("{p}", &p)
        .replace("{f}", &f)
        .replace("{s}", &s)
        .replace("{a}", &a)
        .replace("{x}", &x)
        .replace("{o}", &o)
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<shape index> <n> <stack bytes>`), parse that case on a thread of
/// that stack, drop the tree there, and print the outcome. Without it (a normal test
/// run) it does nothing.
#[test]
fn gaps_stack_child() {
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
            "gaps_stack_child",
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

/// Each shape at 3 levels is SQL the oracle accepts, and pg-parser gives
/// the same tree: so the deep cases reach the nesting, and no early
/// syntax error passes them for free.
#[test]
fn gaps_shapes_are_valid_sql() {
    for (name, shape) in SHAPES {
        let sql = shape_sql(shape, 3);
        let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
        assert!(oracle.is_ok(), "{name}: the oracle rejects {sql:?}");
        let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
        assert_eq!(classify(&sql, &oracle, &pure), Outcome::Equal, "{name}");
    }
}

/// The contract: every shape on a 256 KiB thread.
#[test]
fn gaps_shapes_fail_closed_on_a_256_kib_stack() {
    assert_shapes_fail_closed(SMALL_STACK);
}

/// The margin: the same on [`CANARY_STACK`].
#[test]
fn gaps_shapes_fit_the_canary_stack() {
    assert_shapes_fail_closed(CANARY_STACK);
}

/// Every shape at `max_depth - 6` to `max_depth + 1` is `Ok` or
/// `RecursionLimit` on a `stack`-byte thread, and at 10^5 levels
/// `RecursionLimit`: never a crash or another error. The levels just
/// under `max_depth` are the deepest stack that parses, so they are where
/// a frame too large for its level overflows. The child processes run on
/// up to 8 workers.
fn assert_shapes_fail_closed(stack: usize) {
    let max = pg_parser::ParserOptions::default().max_depth;
    let cases: Vec<(usize, usize)> = (0..SHAPES.len())
        .flat_map(|shape| {
            (max - 6..=max + 1)
                .chain([100_000])
                .map(move |n| (shape, n))
        })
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
    let mut limited = 0;
    for (i, outcome) in &outcomes {
        let (shape, n) = cases[*i];
        let name = SHAPES[shape].0;
        match outcome {
            None => failures.push(format!(
                "{name} x{n} on a {stack}-byte stack: the child died, so the parser \
                 overflowed its stack"
            )),
            Some(o) if o.starts_with(&limit) => limited += 1,
            Some(o) if o == "Ok" && n <= max + 1 => {}
            Some(o) => failures.push(format!("{name} x{n}: {o}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(limited >= SHAPES.len(), "{limited} RecursionLimit");
}
