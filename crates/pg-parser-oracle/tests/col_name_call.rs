//! A col_name keyword before `(`, against the oracle (report to83i4).
//!
//! `func_name: type_function_name | ColId indirection` (gram.y 17178)
//! holds no col_name keyword alone, so `json_table(` is no call. A
//! col_name keyword takes `(` only in its own forms (`COALESCE(`,
//! `ROW(`, `JSON_OBJECT(`, `numeric(10, 2) 'x'`, ...), and no rule puts
//! `(` after a `columnref`. The oracle rejects the rest at the `(`, in
//! every expression context: `SELECT json_table('[]', '$')` (the PG 17.4
//! regress sweep's last Unsupported unit), `SELECT 1 + none(1)`,
//! `UPDATE t SET a = setof(1)`. pg-parser said Unsupported there.
//!
//! [`every_col_name_keyword_before_a_paren`] writes every col_name
//! keyword of `pg_parser::keywords::KEYWORDS` into every template of
//! [`TEMPLATES`]: each case must be the oracle's (`Equal`), never
//! Unsupported, a mismatch or a fail-open. The templates hold the
//! keyword's forms and the qualified calls (`a.none(1)`) too, so a rule
//! that rejects too much shows as a mismatch.
//! [`formless_keywords_are_syntax_errors_at_the_paren`] pins the error:
//! for each keyword with no form before `(`, both parsers reject the
//! statement at that `(`.

use pg_parser::keywords::KEYWORDS;
use pg_parser::protobuf::KeywordKind;
use pg_parser_oracle::{classify, Outcome};

/// The statements, with `K` for the keyword.
const TEMPLATES: &[&str] = &[
    "SELECT K('[]', '$')",
    "SELECT K(1)",
    "SELECT K (1)",
    "SELECT K()",
    "SELECT K(1) AS x",
    "SELECT K(1) FROM t",
    "SELECT a, K(1) FROM t",
    "SELECT (SELECT K(1))",
    "SELECT 1 + K(1)",
    "SELECT -K(1)",
    "SELECT NOT K(1)",
    "SELECT f(K(1))",
    "SELECT ARRAY[K(1)]",
    "SELECT ROW(K(1))",
    "SELECT a IN (K(1))",
    "SELECT a BETWEEN K(1) AND 2",
    "SELECT CASE WHEN K(1) THEN 1 END",
    "SELECT json_object('a': K(1))",
    "SELECT K(1) OVER ()",
    "SELECT x FROM t WHERE K(1)",
    "SELECT 1 FROM t JOIN u ON K(1)",
    "SELECT a FROM t GROUP BY K(1)",
    "SELECT a FROM t ORDER BY K(1)",
    "SELECT a FROM t LIMIT K(1)",
    "VALUES (K(1))",
    "INSERT INTO t VALUES (K(1))",
    "UPDATE t SET a = K(1)",
    "DELETE FROM t WHERE K(1)",
    "CREATE INDEX ON t (K(1))",
    "CREATE TABLE t (a int DEFAULT K(1))",
    "CREATE FUNCTION f() RETURNS int RETURN K(1)",
    "CALL K(1)",
    "SELECT * FROM K(1)",
    "SELECT a::K(1)",
    // Controls: a qualified name is a `func_name`, and a keyword with
    // no `(` after it is a column.
    "SELECT a.K(1)",
    "SELECT K.a(1)",
    "SELECT b.K(1)::int",
    "SELECT K",
    "SELECT K, 1",
    "SELECT K FROM t",
    "SELECT K AS x",
    "SELECT K::int",
    "SELECT K[1]",
    "SELECT K.*",
    "SELECT K IS NULL",
];

/// The col_name keywords that start no `c_expr` form and no typed
/// literal, so an expression reads each as a column, and gram.y has no
/// rule that takes `(` after one: a type word that needs another
/// (`NATIONAL CHARACTER`, `DOUBLE PRECISION`), a function-argument mode
/// (`INOUT`, `OUT`, `SETOF`), an operator word (`BETWEEN`), `NONE`,
/// `VALUES` (a `select_with_parens` only after its own `(`:
/// `(VALUES (1))`), and the words of forms that are no `c_expr`
/// (`JSON_TABLE` and `XMLTABLE` are in `FROM` only, `XMLATTRIBUTES` in
/// `XMLELEMENT`, `XMLNAMESPACES` in `XMLTABLE`). Before report to83i4
/// pg-parser said Unsupported at the `(` after each of them.
const FORMLESS: &[&str] = &[
    "between",
    "inout",
    "json_table",
    "national",
    "none",
    "out",
    "precision",
    "setof",
    "values",
    "xmlattributes",
    "xmlnamespaces",
    "xmltable",
];

fn col_name_keywords() -> Vec<&'static str> {
    KEYWORDS
        .iter()
        .filter(|k| k.kind == KeywordKind::ColNameKeyword)
        .map(|k| k.name)
        .collect()
}

#[test]
fn every_col_name_keyword_before_a_paren() {
    let keywords = col_name_keywords();
    // kwlist.h (PG 17) has 63 col_name keywords.
    assert_eq!(keywords.len(), 63, "{keywords:?}");
    let mut failures = Vec::new();
    for kw in &keywords {
        for spelling in [kw.to_string(), kw.to_uppercase()] {
            for template in TEMPLATES {
                let sql = template.replace('K', &spelling);
                let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
                let pure = pg_parser::parse(&sql).map(|r| r.protobuf);
                let outcome = classify(&sql, &oracle, &pure);
                if outcome != Outcome::Equal {
                    failures.push(format!("{sql}: {outcome:?} (pg-parser: {pure:?})"));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn formless_keywords_are_syntax_errors_at_the_paren() {
    let keywords = col_name_keywords();
    for kw in FORMLESS {
        assert!(keywords.contains(kw), "{kw} is no col_name keyword");
        for template in [
            "SELECT K('[]', '$')",
            "SELECT 1 + K(1)",
            "UPDATE t SET a = K (1)",
        ] {
            let sql = template.replace('K', kw);
            let paren = sql.find(kw).expect("the keyword") + kw.len();
            let paren = paren + sql[paren..].find('(').expect("a paren");
            let oracle = pg_query::parse(&sql).map(|r| r.protobuf);
            assert!(
                matches!(&oracle, Err(pg_query::Error::Parse(m))
                    if m == "syntax error at or near \"(\""),
                "{sql}: the oracle gave {oracle:?}"
            );
            let pure = pg_parser::parse(&sql);
            assert!(
                matches!(&pure, Err(pg_parser::Error::Syntax { message, offset })
                    if message == "syntax error at or near \"(\"" && *offset == paren),
                "{sql}: pg-parser gave {pure:?}"
            );
        }
    }
}
