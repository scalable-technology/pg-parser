//! W3-b, operators, casts, transforms and languages against the oracle:
//! `CREATE`/`ALTER`/`DROP OPERATOR`, `OPERATOR CLASS` and `OPERATOR
//! FAMILY`, `CREATE`/`DROP CAST`, `CREATE`/`DROP TRANSFORM`, `CREATE
//! LANGUAGE`, and `COMMENT ON OPERATOR` and `COMMENT ON AGGREGATE`
//! (crates/pg-parser/src/parser/ddl/routine_operator.rs and
//! utility_comment.rs).
//!
//! Operators and casts decide what an expression means once PostgreSQL
//! runs it, so a caller that checks the tree must see exactly the
//! oracle's. Besides the forms below this runs a mutation sweep over every
//! positive statement (truncation, deletion, duplication, adjacent swap,
//! insertion and replacement of a token): a mutant may be Unsupported or a
//! depth result; never a mismatch, a fail-open or an oracle error. Each
//! nesting path (a type modifier in a cast, an operator's definition, a
//! long `ColId '.'` operator name) runs at `max_depth` on a 256 KiB debug
//! stack in a child process.

use std::collections::BTreeMap;

use pg_parser_oracle::{classify, Outcome};

/// Statements the oracle accepts; pg-parser must give the same tree.
/// Among them are the PG17.4 regress statements of these objects
/// (alter_operator.sql, create_operator.sql, create_cast.sql,
/// drop_if_exists.sql, equivclass.sql, hash_func.sql, ...).
const POSITIVE: &[&str] = &[
    // ---- CREATE OPERATOR (DefineStmt, OBJECT_OPERATOR) ----
    "CREATE OPERATOR === (LEFTARG = boolean, RIGHTARG = boolean, PROCEDURE = alter_op_test_fn, \
     COMMUTATOR = ===, NEGATOR = !==, RESTRICT = customcontsel, JOIN = contjoinsel, HASHES, MERGES)",
    "CREATE OPERATOR public.=== (leftarg = int, rightarg = int, procedure = f, \
     commutator = OPERATOR(public.===))",
    "CREATE OPERATOR a.b.+ (function = f)",
    "CREATE OPERATOR - (rightarg = int, function = f)",
    "CREATE OPERATOR <= (x = 1, y = -1.5, z = 'str', w = select, v = none, u = int[], t = + 2)",
    "CREATE OPERATOR != (procedure = f)",
    "CREATE OPERATOR <> (procedure = f)",
    "CREATE OPERATOR * (procedure = f)",
    "CREATE OPERATOR / (procedure = f)",
    "CREATE OPERATOR % (procedure = f)",
    "CREATE OPERATOR ^ (procedure = f)",
    "CREATE OPERATOR < (procedure = f)",
    "CREATE OPERATOR > (procedure = f)",
    "CREATE OPERATOR >= (procedure = f)",
    "CREATE OPERATOR = (procedure = inline_eq, leftarg = foodomain, rightarg = foodomain)",
    "CREATE OPERATOR |@| (PROCEDURE = unnest, RIGHTARG = ANYARRAY)",
    "create operator pg_temp.@@ (leftarg = int4, rightarg = int4, procedure = int4mi)",
    "CREATE OPERATOR \"Sch\".~~ (procedure = f)",
    "CREATE OPERATOR class.+ (procedure = f)",
    "CREATE OPERATOR family.* (procedure = f)",
    "CREATE OPERATOR coalesce.+ (procedure = f)",
    "CREATE OPERATOR @#@ (leftarg = int8, rightarg = int8, procedure = int8xor)",
    "CREATE OPERATOR !+! (PROCEDURE = int4pl, LEFTARG = priv_testdomain1, RIGHTARG = priv_testdomain1)",
    "CREATE OPERATOR <<< (procedure = leak, leftarg = integer, rightarg = integer, restrict = scalarltsel)",
    "CREATE OPERATOR + (leftarg = numeric(10, 2), rightarg = varchar(3)[], procedure = s.f)",
    "CREATE OPERATOR + (procedure = f); CREATE OPERATOR - (procedure = g)",
    // ---- ALTER OPERATOR ----
    "ALTER OPERATOR === (boolean, boolean) SET (RESTRICT = NONE)",
    "ALTER OPERATOR === (boolean, boolean) SET (RESTRICT = NONE, JOIN = NONE)",
    "ALTER OPERATOR === (boolean, boolean) SET (RESTRICT = customcontsel, JOIN = contjoinsel)",
    "ALTER OPERATOR & (bit, bit) SET (\"Restrict\" = _int_contsel, \"Join\" = _int_contjoinsel)",
    "ALTER OPERATOR === (boolean, real) SET (MERGES = false)",
    "ALTER OPERATOR === (boolean, real) SET (MERGES)",
    "ALTER OPERATOR === (boolean, real) SET (HASHES, MERGES)",
    "ALTER OPERATOR === (boolean, real) SET (COMMUTATOR = ====)",
    "ALTER OPERATOR === (boolean, real) SET (NEGATOR = !====)",
    "ALTER OPERATOR @=(real, boolean) SET (COMMUTATOR = ===)",
    "ALTER OPERATOR + (int, int) SET (commutator = OPERATOR(s.+), x = 1, y = 'a', z = int[], \
     w = select, v = -2.5)",
    "ALTER OPERATOR - (NONE, int) OWNER TO CURRENT_USER",
    "ALTER OPERATOR ! (int, NONE) OWNER TO r",
    "ALTER OPERATOR s.+ (int, int) SET SCHEMA t",
    "ALTER OPERATOR class.+ (int, int) SET SCHEMA t",
    "ALTER OPERATOR + (s.t, double precision) OWNER TO SESSION_USER",
    // ---- DROP OPERATOR ----
    "DROP OPERATOR === (boolean, boolean)",
    "DROP OPERATOR !==(bigint, bigint)",
    "DROP OPERATOR IF EXISTS + (int, int), - (NONE, int), s.! (int, NONE) CASCADE",
    "DROP OPERATOR IF EXISTS no_such_schema.+ (int, int)",
    "DROP OPERATOR IF EXISTS # (NONE, no_such_schema.no_such_type)",
    "DROP OPERATOR if.+ (int, int) RESTRICT",
    "DROP OPERATOR ~~ (text[], varchar(10))",
    "DROP OPERATOR family.+ (int, int)",
    // ---- CREATE OPERATOR CLASS ----
    "CREATE OPERATOR CLASS int4_custom_ops FOR TYPE int4 USING btree AS OPERATOR 1 < (int4, int4), \
     OPERATOR 2 <= (int4, int4), OPERATOR 3 = (int4, int4), OPERATOR 4 >= (int4, int4), \
     OPERATOR 5 > (int4, int4), FUNCTION 1 btint4cmp(int4, int4)",
    "create operator class myint_ops default for type myint using hash as operator 1 = (myint, myint), \
     function 1 myinthash(myint)",
    "create operator class part_test_int4_ops2 for type int4 using hash as operator 1 ===, \
     function 2 part_hashint4_noop(int4, int8)",
    "CREATE OPERATOR CLASS s.c DEFAULT FOR TYPE int USING gist FAMILY s.f AS \
     OPERATOR 1 <-> (point, point) FOR ORDER BY float_ops, OPERATOR 2 && FOR SEARCH, \
     OPERATOR 3 ~ RECHECK, OPERATOR 4 s.@@ FOR ORDER BY a.b RECHECK, STORAGE box",
    "CREATE OPERATOR CLASS c FOR TYPE int[] USING gin AS FUNCTION 1 f, FUNCTION 2 (int, int) g(internal), \
     FUNCTION 3 (int) s.h(int, internal), STORAGE varchar(3)",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 class.<",
    "CREATE OPERATOR CLASS class FOR TYPE int USING btree AS STORAGE int",
    // ---- CREATE / ALTER / DROP OPERATOR FAMILY and CLASS ----
    "CREATE OPERATOR FAMILY f USING btree",
    "CREATE OPERATOR FAMILY s.f USING hash",
    "alter operator family integer_ops using btree add operator 3 = (int8alias1, int8alias1)",
    "alter operator family integer_ops using btree add function 1 int8alias1cmp (int8, int8alias1)",
    "ALTER OPERATOR FAMILY f USING btree ADD OPERATOR 1 < (int, int), \
     FUNCTION 1 (int, int) btint4cmp(int, int), STORAGE int",
    "ALTER OPERATOR FAMILY s.f USING btree DROP OPERATOR 1 (int, int), FUNCTION 1 (int, int)",
    "ALTER OPERATOR FAMILY f USING btree DROP FUNCTION 1 (int)",
    "ALTER OPERATOR FAMILY f USING btree DROP OPERATOR 1 (int, int, int)",
    "ALTER OPERATOR FAMILY f USING btree RENAME TO g",
    "ALTER OPERATOR FAMILY s.f USING btree OWNER TO r",
    "ALTER OPERATOR FAMILY f USING btree SET SCHEMA s",
    "ALTER OPERATOR CLASS a.b USING btree RENAME TO c",
    "ALTER OPERATOR CLASS c USING btree OWNER TO CURRENT_ROLE",
    "ALTER OPERATOR CLASS c USING btree SET SCHEMA s",
    "DROP OPERATOR CLASS test_operator_class USING btree",
    "DROP OPERATOR CLASS IF EXISTS no_such_schema.widget_ops USING btree CASCADE",
    "DROP OPERATOR FAMILY test_operator_family USING no_such_am RESTRICT",
    "DROP OPERATOR FAMILY IF EXISTS no_such_schema.float_ops USING btree",
    // ---- CAST ----
    "CREATE CAST (text AS casttesttype) WITHOUT FUNCTION",
    "CREATE CAST (text AS casttesttype) WITHOUT FUNCTION AS IMPLICIT",
    "CREATE CAST (int4 AS casttesttype) WITH INOUT",
    "CREATE CAST (int4 AS casttesttype) WITH FUNCTION int4_casttesttype(int4) AS IMPLICIT",
    "create cast (integer as date) with function sql_to_date(integer) as assignment",
    "CREATE CAST (int AS text) WITH FUNCTION f",
    "CREATE CAST (varchar(10)[] AS s.t) WITH INOUT AS ASSIGNMENT",
    "CREATE CAST (double precision AS timestamp(3) with time zone) WITHOUT FUNCTION",
    "CREATE CAST (priv_testdomain1 AS priv_testdomain3a) WITH FUNCTION castfunc(int)",
    "DROP CAST (text AS text)",
    "DROP CAST IF EXISTS (no_such_schema.foo AS INTEGER) CASCADE",
    "DROP CAST (int[] AS bit varying(3)) RESTRICT",
    // ---- TRANSFORM ----
    "CREATE TRANSFORM FOR int LANGUAGE SQL (FROM SQL WITH FUNCTION prsd_lextype(internal), \
     TO SQL WITH FUNCTION int4recv(internal))",
    "CREATE OR REPLACE TRANSFORM FOR hstore LANGUAGE plpython3u (TO SQL WITH FUNCTION f(internal), \
     FROM SQL WITH FUNCTION g(internal))",
    "CREATE TRANSFORM FOR int LANGUAGE l (FROM SQL WITH FUNCTION f(internal))",
    "CREATE TRANSFORM FOR s.t[] LANGUAGE \"L\" (TO SQL WITH FUNCTION s.f)",
    "DROP TRANSFORM FOR int LANGUAGE l",
    "DROP TRANSFORM IF EXISTS FOR s.t LANGUAGE \"L\" CASCADE",
    // ---- LANGUAGE ----
    "CREATE LANGUAGE plpgsql",
    "CREATE OR REPLACE LANGUAGE l",
    "CREATE TRUSTED LANGUAGE l",
    "CREATE OR REPLACE TRUSTED PROCEDURAL LANGUAGE l",
    "CREATE TRUSTED PROCEDURAL LANGUAGE l HANDLER h",
    "CREATE OR REPLACE TRUSTED LANGUAGE l HANDLER s.h INLINE s.i VALIDATOR s.v",
    "CREATE PROCEDURAL LANGUAGE l HANDLER h NO VALIDATOR",
    "CREATE LANGUAGE l HANDLER a.b.c INLINE i",
    "CREATE LANGUAGE l HANDLER h VALIDATOR v",
    "CREATE LANGUAGE \"L\" HANDLER \"H\".select",
    // ---- COMMENT ON ----
    "COMMENT ON OPERATOR + (int, int) IS 'plus'",
    "COMMENT ON OPERATOR - (NONE, int) IS NULL",
    "COMMENT ON OPERATOR class.+ (int, int) IS 'x'",
    "COMMENT ON OPERATOR s.=== (boolean, real) IS 'x'",
    "COMMENT ON OPERATOR CLASS s.c USING btree IS 'x'",
    "COMMENT ON OPERATOR FAMILY f USING hash IS 'x'",
    "COMMENT ON CAST (int AS text) IS 'x'",
    "COMMENT ON TRANSFORM FOR int LANGUAGE l IS 'x'",
    "COMMENT ON LANGUAGE l IS 'x'",
    "COMMENT ON AGGREGATE newavg_wrong (int4) IS 'an agg comment'",
    "COMMENT ON AGGREGATE newavg (int4) IS NULL",
    "COMMENT ON AGGREGATE nosuchagg (*) IS 'should fail'",
    "COMMENT ON AGGREGATE newcnt (\"any\") IS 'an agg(any) comment'",
    "COMMENT ON AGGREGATE s.a (ORDER BY int) IS 'x'",
    "COMMENT ON AGGREGATE a (int, text ORDER BY float8, int) IS 'x'",
    "COMMENT ON AGGREGATE a (VARIADIC \"any\" ORDER BY VARIADIC \"any\") IS 'x'",
    "COMMENT ON AGGREGATE a (int, VARIADIC int[] ORDER BY VARIADIC x int[]) IS 'x'",
    "COMMENT ON AGGREGATE a (x int, IN y text, VARIADIC z int[]) IS NULL",
    "COMMENT ON AGGREGATE a (ORDER BY VARIADIC int[]) IS 'x'",
    "COMMENT ON AGGREGATE a (int ORDER BY VARIADIC int[]) IS 'x'",
    "COMMENT ON AGGREGATE a.b.c (a.b%type) IS 'x'",
    "COMMENT ON AGGREGATE a (double precision) IS 'x'",
];

/// Statements the oracle rejects: pg-parser must reject them as a syntax
/// error (not Unsupported, which a missing grammar would also give).
const NEGATIVE: &[&str] = &[
    "CREATE OR REPLACE OPERATOR + (procedure = f)",
    "CREATE OR REPLACE OPERATOR CLASS c FOR TYPE int USING btree AS STORAGE int",
    "CREATE OR REPLACE CAST (int AS text) WITH INOUT",
    "CREATE TEMP OPERATOR + (procedure = f)",
    "CREATE OPERATOR +",
    "CREATE OPERATOR + ()",
    "CREATE OPERATOR a.+.b (x)",
    "CREATE OPERATOR => (procedure = f)",
    "CREATE OPERATOR a (procedure = f)",
    "CREATE OPERATOR left.+ (procedure = f)",
    "CREATE OPERATOR a. (procedure = f)",
    "CREATE OPERATOR + (x = $1)",
    "CREATE OPERATOR + (x = )",
    "CREATE OPERATOR + (x, )",
    "CREATE OPERATOR + (procedure = f) x",
    "ALTER OPERATOR + (int) SET (x)",
    "ALTER OPERATOR + (int, int) RENAME TO x",
    "ALTER OPERATOR + SET SCHEMA s",
    "ALTER OPERATOR + (int, int) SET ()",
    "ALTER OPERATOR + (int, int) SET (x = 'a' 'b')",
    "ALTER OPERATOR + (NONE, NONE) OWNER TO r",
    "ALTER OPERATOR + (int, int) SET x",
    "ALTER OPERATOR + (int, int)",
    "ALTER OPERATOR + (int, int) OWNER r",
    "DROP OPERATOR + (int, int, int)",
    "DROP OPERATOR +",
    "DROP OPERATOR + (int)",
    "DROP OPERATOR IF EXISTS.+ (int, int)",
    "DROP OPERATOR + (int, int),",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 (int, int)",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR x <",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 < FOR ORDER x",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 < FOR",
    "CREATE OPERATOR CLASS c FOR int USING btree AS STORAGE int",
    "CREATE OPERATOR CLASS c USING btree",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR -1 <",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1.5 <",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS FUNCTION 1 (int) (int) f",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS FUNCTION 1 int(int)",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 < (int)",
    "CREATE OPERATOR CLASS c FOR TYPE int USING btree FAMILY AS STORAGE int",
    "CREATE OPERATOR FAMILY f",
    "CREATE OPERATOR FAMILY f USING btree AS",
    "ALTER OPERATOR FAMILY f USING btree DROP OPERATOR 1 <",
    "ALTER OPERATOR FAMILY f USING btree DROP STORAGE int",
    "ALTER OPERATOR FAMILY f USING btree ADD",
    "ALTER OPERATOR FAMILY f USING btree",
    "ALTER OPERATOR CLASS c USING btree ADD OPERATOR 1 <",
    "ALTER OPERATOR CLASS c RENAME TO d",
    "ALTER OPERATOR CLASS c USING btree RENAME d",
    "ALTER OPERATOR CLASS c USING btree SET s",
    "DROP OPERATOR CLASS c",
    "DROP OPERATOR FAMILY f USING",
    "DROP OPERATOR CLASS IF c USING btree",
    "CREATE CAST (int AS text)",
    "CREATE CAST (int AS text) WITH FUNCTION",
    "CREATE CAST (int, text) WITHOUT FUNCTION",
    "CREATE CAST (int AS text) WITHOUT FUNCTION AS EXPLICIT",
    "CREATE CAST int AS text WITHOUT FUNCTION",
    "CREATE CAST (int AS text) WITH INOUT AS",
    "DROP CAST (int AS text) WITH FUNCTION",
    "DROP CAST int AS text",
    "DROP CAST (int AS text",
    "CREATE TRANSFORM FOR int LANGUAGE l ()",
    "CREATE TRANSFORM FOR int LANGUAGE l (FROM SQL WITH FUNCTION f, FROM SQL WITH FUNCTION g)",
    "CREATE TRANSFORM FOR int LANGUAGE l (TO SQL WITH FUNCTION f, TO SQL WITH FUNCTION g)",
    "CREATE TRANSFORM FOR int (FROM SQL WITH FUNCTION f)",
    "CREATE TRANSFORM FOR int LANGUAGE l (FROM SQL WITH FUNCTION f,)",
    "CREATE TRANSFORM int LANGUAGE l (FROM SQL WITH FUNCTION f)",
    "DROP TRANSFORM int LANGUAGE l",
    "DROP TRANSFORM FOR int",
    "CREATE LANGUAGE l HANDLER",
    "CREATE LANGUAGE l VALIDATOR v",
    "CREATE LANGUAGE l HANDLER h VALIDATOR v INLINE i",
    "CREATE TRUSTED l",
    "CREATE TEMP LANGUAGE l",
    "CREATE LANGUAGE l HANDLER h(x)",
    "CREATE LANGUAGE l HANDLER h.",
    "CREATE LANGUAGE l HANDLER h NO",
    "CREATE LANGUAGE l x",
    "CREATE PROCEDURAL TRUSTED LANGUAGE l",
    "COMMENT ON AGGREGATE a IS 'x'",
    "COMMENT ON AGGREGATE a () IS 'x'",
    "COMMENT ON AGGREGATE a (OUT int) IS 'x'",
    "COMMENT ON AGGREGATE a (INOUT int) IS 'x'",
    "COMMENT ON AGGREGATE a (int ORDER BY) IS 'x'",
    "COMMENT ON AGGREGATE a (VARIADIC int ORDER BY int) IS 'x'",
    "COMMENT ON AGGREGATE a (VARIADIC int ORDER BY VARIADIC text) IS 'x'",
    "COMMENT ON AGGREGATE a (VARIADIC int ORDER BY VARIADIC int, int) IS 'x'",
    "COMMENT ON AGGREGATE a (VARIADIC int ORDER BY VARIADIC int[]) IS 'x'",
    "COMMENT ON AGGREGATE a (int DEFAULT 1) IS 'x'",
    "COMMENT ON AGGREGATE a (*, int) IS 'x'",
    "COMMENT ON AGGREGATE a (int ORDER BY OUT int) IS 'x'",
    "COMMENT ON AGGREGATE a (ORDER int) IS 'x'",
    "COMMENT ON AGGREGATE int (int) IS 'x'",
    "COMMENT ON OPERATOR + IS 'x'",
    "COMMENT ON OPERATOR + (int) IS 'x'",
    "COMMENT ON OPERATOR + (int, int) 'x'",
];

#[test]
fn positive_forms_are_equal() {
    let mut failures = Vec::new();
    for sql in POSITIVE {
        let oracle = pg_query::parse(sql).map(|r| r.protobuf);
        if let Err(e) = &oracle {
            failures.push(format!("{sql:?}: the oracle rejects it: {e}"));
            continue;
        }
        let pure = pg_parser::parse(sql).map(|r| r.protobuf);
        let outcome = classify(sql, &oracle, &pure);
        if outcome != Outcome::Equal {
            failures.push(format!(
                "{sql:?}: {outcome:?} (pg-parser: {:?})",
                pure.err()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} positives:\n{}",
        failures.len(),
        POSITIVE.len(),
        failures.join("\n")
    );
}

#[test]
fn negative_forms_are_syntax_errors_in_both() {
    let mut failures = Vec::new();
    for sql in NEGATIVE {
        let oracle = pg_query::parse(sql);
        if !matches!(oracle, Err(pg_query::Error::Parse(_))) {
            failures.push(format!(
                "{sql:?}: the oracle must reject: {:?}",
                oracle.err()
            ));
            continue;
        }
        let pure = pg_parser::parse(sql);
        if !matches!(pure, Err(pg_parser::Error::Syntax { .. })) {
            failures.push(format!("{sql:?}: pg-parser must be Syntax: {pure:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} negatives:\n{}",
        failures.len(),
        NEGATIVE.len(),
        failures.join("\n")
    );
}

/// An ordered-set aggregate whose `VARIADIC` direct and aggregated
/// arguments carry type modifiers: `makeOrderedSetArgs` compares the two
/// `TypeName`s with `equal()`, which ignores locations but not the
/// modifier expressions. Constant/column/param modifiers are compared
/// exactly; non-constant modifier expressions stay Unsupported rather
/// than guess.
#[test]
fn variadic_ordered_set_with_typmods_is_unsupported() {
    let equal_sql =
        "COMMENT ON AGGREGATE a (VARIADIC numeric(3) ORDER BY VARIADIC numeric(3)) IS 'x'";
    let oracle = pg_query::parse(equal_sql).map(|r| r.protobuf);
    let pure = pg_parser::parse(equal_sql).map(|r| r.protobuf);
    assert_eq!(classify(equal_sql, &oracle, &pure), Outcome::Equal);

    for reject_sql in [
        "COMMENT ON AGGREGATE a (VARIADIC numeric(3) ORDER BY VARIADIC numeric(4)) IS 'x'",
        "COMMENT ON AGGREGATE a (VARIADIC numeric(3) ORDER BY VARIADIC numeric) IS 'x'",
    ] {
        assert!(pg_query::parse(reject_sql).is_err(), "{reject_sql:?}");
        assert!(
            matches!(
                pg_parser::parse(reject_sql),
                Err(pg_parser::Error::Syntax { .. })
            ),
            "{reject_sql:?}"
        );
    }

    let expr_sql =
        "COMMENT ON AGGREGATE a (VARIADIC numeric(1 + 1) ORDER BY VARIADIC numeric(1 + 1)) IS 'x'";
    assert!(
        matches!(
            pg_parser::parse(expr_sql),
            Err(pg_parser::Error::Unsupported { .. })
        ),
        "{expr_sql:?}"
    );
}

// ---- the mutation sweep ------------------------------------------------

/// Tokens put in place of every token, appended to every truncation, and
/// inserted at every boundary.
const COMPLETIONS: [&str; 34] = [
    ",",
    ")",
    "(",
    "x",
    "1",
    "1.5",
    "'s'",
    "NULL",
    "NONE",
    "AS",
    "FOR",
    "ORDER BY x",
    ".",
    "=",
    "+",
    "OPERATOR(s.+)",
    "USING x",
    "SEARCH",
    "RECHECK",
    "FUNCTION",
    "OPERATOR",
    "STORAGE",
    "IMPLICIT",
    "ASSIGNMENT",
    "INOUT",
    "VARIADIC",
    "OUT",
    "*",
    "IF EXISTS",
    "CASCADE",
    "TO",
    "FROM SQL WITH FUNCTION f",
    "HANDLER h",
    "VALIDATOR v",
];

/// The texts of `sql`'s tokens, by the oracle's scanner.
fn token_texts(sql: &str) -> Vec<String> {
    let scanned = pg_query::scan(sql).expect("oracle scans the statement");
    scanned
        .tokens
        .iter()
        .filter_map(|t| {
            let text = sql.get(usize::try_from(t.start).ok()?..usize::try_from(t.end).ok()?)?;
            Some(text.to_owned())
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

#[test]
fn mutation_sweep_has_no_mismatch_or_fail_open() {
    let mut cases: Vec<String> = POSITIVE
        .iter()
        .flat_map(|s| mutants(&token_texts(s)))
        .collect();
    cases.sort();
    cases.dedup();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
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
    println!(
        "operator/cast mutation sweep: {} cases: {counts:?}",
        cases.len()
    );
    assert!(
        failures.is_empty(),
        "{} failing mutants:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(counts.get("equal").copied().unwrap_or(0) > cases.len() * 9 / 10);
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

// ---- the 256 KiB stack probe -------------------------------------------

/// The stack of the contract (parser/mod.rs's depth tests). Measured
/// (aarch64 macOS, debug, 2026-12-27): every shape also fits 224 KiB, the
/// canary of tests/ddl_stack.rs; `comment_aggregate_q` needs more than
/// 200 KiB, the others fit it.
const SMALL_STACK: usize = 256 * 1024;

/// The variable that makes [`operator_stack_child`] parse one case.
const STACK_CASE: &str = "PG_PARSER_OPERATOR_STACK_CASE";

/// Where these statements nest: `{q}` is `n` parentheses around `1` in a
/// type modifier, `{d}` is `n` `ColId '.'` before an operator (`any_operator`
/// is right recursive in gram.y, so each opens a level).
const SHAPES: &[(&str, &str)] = &[
    (
        "cast_typmod_q",
        "CREATE CAST (numeric({q}) AS int) WITHOUT FUNCTION",
    ),
    ("drop_cast_typmod_q", "DROP CAST (int AS numeric({q}))"),
    (
        "comment_cast_typmod_q",
        "COMMENT ON CAST (numeric({q}) AS int) IS 'x'",
    ),
    (
        "operator_definition_q",
        "CREATE OPERATOR + (leftarg = numeric({q}), procedure = f)",
    ),
    ("operator_argtypes_q", "DROP OPERATOR + (numeric({q}), int)"),
    (
        "alter_operator_set_q",
        "ALTER OPERATOR + (int, int) SET (restrict = numeric({q}))",
    ),
    (
        "opclass_storage_q",
        "CREATE OPERATOR CLASS c FOR TYPE numeric({q}) USING btree AS STORAGE numeric({q})",
    ),
    (
        "transform_typmod_q",
        "CREATE TRANSFORM FOR numeric({q}) LANGUAGE l (TO SQL WITH FUNCTION f)",
    ),
    (
        "comment_aggregate_q",
        "COMMENT ON AGGREGATE a (numeric({q}) ORDER BY int) IS 'x'",
    ),
    (
        "create_operator_dotted_d",
        "CREATE OPERATOR {d}+ (procedure = f)",
    ),
    ("drop_operator_dotted_d", "DROP OPERATOR {d}+ (int, int)"),
    (
        "comment_operator_dotted_d",
        "COMMENT ON OPERATOR {d}+ (int, int) IS 'x'",
    ),
    (
        "opclass_item_dotted_d",
        "CREATE OPERATOR CLASS c FOR TYPE int USING btree AS OPERATOR 1 {d}<",
    ),
];

/// The SQL of shape `shape` at `n` levels.
fn shape_sql(shape: &str, n: usize) -> String {
    let q = format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let d = "a.".repeat(n);
    shape.replace("{q}", &q).replace("{d}", &d)
}

/// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set
/// (`<shape index> <n> <stack bytes>`), parse that case on a thread of
/// that stack, drop the tree there, and print the outcome. Without it (a
/// normal test run) it does nothing.
#[test]
fn operator_stack_child() {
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
            "operator_stack_child",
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
/// the same tree: so the deep cases reach the nesting, and no early syntax
/// error passes them for free.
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

/// The contract: every shape at `max_depth`, `max_depth + 1` and 10^5
/// levels on a 256 KiB thread is `Ok` or `RecursionLimit` (10^5 only
/// `RecursionLimit`), never a crash or another error. The child processes
/// run on up to 8 workers.
#[test]
fn stack_shapes_fail_closed_on_a_256_kib_stack() {
    let max = pg_parser::ParserOptions::default().max_depth;
    let huge = 100_000;
    let cases: Vec<(usize, usize)> = (0..SHAPES.len())
        .flat_map(|shape| [(shape, max), (shape, max + 1), (shape, huge)])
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
                        out.push((i, outcome_in_child(shape, n, SMALL_STACK)));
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
            Some(o) if o == "Ok" && n != huge => {}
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
