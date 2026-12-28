//! Match PostgreSQL 17's rejection of stray colons in SQL expressions.

use pg_parser::Error;
use pg_parser_oracle::{classify, Outcome};

fn assert_stray_colon(sql: &str) {
    let oracle = pg_query::parse(sql).map(|result| result.protobuf);
    let pure = pg_parser::parse(sql).map(|result| result.protobuf);
    assert!(
        matches!(&oracle, Err(pg_query::Error::Parse(message)) if message == "syntax error at or near \":\""),
        "{sql}: {oracle:?}"
    );
    assert!(
        matches!(&pure, Err(Error::Syntax { message, offset })
            if message == "syntax error at or near \":\""
                && sql.as_bytes().get(*offset) == Some(&b':')),
        "{sql}: {pure:?}"
    );
    assert_eq!(classify(sql, &oracle, &pure), Outcome::Equal, "{sql}");
}

#[test]
fn colon_cannot_start_an_expression() {
    for sql in [
        "SELECT :var",
        "SELECT :'var'",
        r#"SELECT :"var""#,
        "SELECT 1, :v",
        "SELECT (:v)",
        "SELECT :v::int",
        "SELECT -:v",
        "SELECT NOT :v",
        "SELECT 1 WHERE x = :v",
        "SELECT 1 FROM t JOIN u ON :v",
        "SELECT 1 GROUP BY :v",
        "SELECT 1 HAVING :v",
        "SELECT 1 ORDER BY :v",
        "SELECT 1 LIMIT :v",
        "SELECT 1 OFFSET :v",
        "SELECT 1 FETCH FIRST :v ROWS ONLY",
        "SELECT DISTINCT ON (:v) 1",
        "SELECT sum(x) OVER (PARTITION BY :v) FROM t",
        "SELECT f(x) FILTER (WHERE :v)",
        "SELECT 1 UNION SELECT :v",
        "SELECT CASE WHEN true THEN :v END",
        "SELECT CAST(:v AS int)",
        "SELECT 1::numeric(:v)",
        "SELECT f(1, :v)",
        "SELECT f(x := :v)",
        "SELECT 1 BETWEEN :v AND 2",
        "SELECT 1 IN (:v)",
        "SELECT ARRAY[:v]",
        "SELECT a[: :v]",
        "SELECT a[1 : :v]",
        "SELECT JSON_OBJECT(:v)",
        "SELECT JSON_OBJECT('a' : :v)",
        "VALUES (:'x')",
        "UPDATE t SET x = :v",
        "DELETE FROM t WHERE :v",
        "INSERT INTO t VALUES (1) RETURNING :v",
        "CREATE TABLE t (x int) PARTITION BY RANGE (:v)",
    ] {
        assert_stray_colon(sql);
    }
}

#[test]
fn colon_cannot_follow_an_expression_without_a_separator_rule() {
    for sql in [
        "SELECT 1 :v",
        "SELECT 1 IS NOT DISTINCT FROM BIGINT :'v'",
        "SELECT (1 :v)",
        "SELECT (1, 2 :v)",
        "SELECT 1 WHERE x :v",
        "SELECT 1 FROM t JOIN u ON x :v",
        "SELECT 1 GROUP BY x :v",
        "SELECT 1 HAVING x :v",
        "SELECT 1 ORDER BY x :v",
        "SELECT 1 LIMIT x :v",
        "SELECT f(x) FILTER (WHERE x :v)",
        "SELECT f(x := 1 :v)",
        "SELECT 1 IN (2 :v)",
        "SELECT CASE WHEN true THEN 1 :v END",
        "SELECT COALESCE(1 :v)",
        "SELECT EXTRACT(DAY FROM 1 :v)",
        "SELECT CAST(1 :v AS int)",
        "SELECT 1::numeric(1 :v)",
        "SELECT ARRAY[1 :v]",
        "SELECT a[1 : 2 :v]",
        "SELECT JSON_ARRAY(1 :v)",
        "VALUES (1 :v)",
        "UPDATE t SET x = 1 :v",
        "DELETE FROM t WHERE 1 :v",
        "INSERT INTO t VALUES (1) RETURNING 1 :v",
    ] {
        assert_stray_colon(sql);
    }
}

#[test]
fn valid_colon_syntax_matches_the_oracle() {
    for sql in [
        "SELECT 1::int",
        "SELECT f(x := 1)",
        "SELECT a[1:2]",
        "SELECT a[:2]",
        "SELECT a[1:]",
        "SELECT a[:]",
        "SELECT a[1 + 1 : 3]",
        "SELECT a[CASE WHEN true THEN 1 END : 2]",
        "SELECT a[(SELECT 1) : 2]",
        "SELECT JSON_OBJECT('a': 1)",
        "SELECT JSON_OBJECT(k + 1 : v)",
        "SELECT JSON_OBJECTAGG(k : v)",
        "SELECT JSON_OBJECT('a': a[:2], 'b': f(x := 1::int))",
        r#"SELECT ':var', "a:b""#,
    ] {
        let oracle = pg_query::parse(sql).map(|result| result.protobuf);
        let pure = pg_parser::parse(sql).map(|result| result.protobuf);
        assert!(oracle.is_ok(), "{sql}: {oracle:?}");
        assert_eq!(classify(sql, &oracle, &pure), Outcome::Equal, "{sql}");
    }
}
