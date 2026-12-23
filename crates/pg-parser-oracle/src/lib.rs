//! Differential verification harness comparing pure-Rust [`pg_parser`]
//! against PostgreSQL 17 [`pg_query`] (`libpg_query`) as the ground-truth oracle.

pub mod slt;

/// Outcome of comparing the two crates' `split_with_scanner` results exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDiff {
    pub oracle_count: usize,
    pub pure_count: usize,
    pub matched: bool,
    pub detail: Option<String>,
}

/// Outcome of comparing `pg_parser::parse` against `pg_query::parse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDiff {
    pub oracle_ok: bool,
    pub pure_ok: bool,
    pub matched: bool,
    pub detail: Option<String>,
}

/// Compare scanner splitting by exact statement text and accept/reject parity.
pub fn diff_split(sql: &str) -> SplitDiff {
    let oracle = pg_query::split_with_scanner(sql);
    let pure = pg_parser::split_with_scanner(sql);
    match (oracle, pure) {
        (Ok(o), Ok(p)) => {
            let matched = o == p;
            let detail = if matched {
                None
            } else {
                Some(format!("oracle={o:?} vs pg_parser={p:?}"))
            };
            SplitDiff {
                oracle_count: o.len(),
                pure_count: p.len(),
                matched,
                detail,
            }
        }
        (Err(_), Err(_)) => SplitDiff {
            oracle_count: 0,
            pure_count: 0,
            matched: true,
            detail: None,
        },
        (o, p) => SplitDiff {
            oracle_count: o.as_ref().map(|v| v.len()).unwrap_or(0),
            pure_count: p.as_ref().map(|v| v.len()).unwrap_or(0),
            matched: false,
            detail: Some(format!("status mismatch: oracle={o:?} vs pg_parser={p:?}")),
        },
    }
}

/// Compare acceptance, version and every token field against `pg_query::scan`.
pub fn diff_scan(sql: &str) -> Result<(), String> {
    let oracle = pg_query::scan(sql);
    let pure = pg_parser::scan(sql);
    match (oracle, pure) {
        (Err(_), Err(_)) => Ok(()),
        (Err(oe), Ok(pt)) => Err(format!(
            "oracle rejected (`{oe}`) but pg_parser accepted {} token(s)",
            pt.tokens.len()
        )),
        (Ok(ot), Err(pe)) => Err(format!(
            "oracle accepted {} token(s) but pg_parser failed: {pe}",
            ot.tokens.len()
        )),
        (Ok(oracle), Ok(pure)) => compare_scan_results(sql, &oracle, &pure),
    }
}

fn compare_scan_results(
    sql: &str,
    oracle: &pg_query::protobuf::ScanResult,
    pure: &pg_parser::protobuf::ScanResult,
) -> Result<(), String> {
    if oracle.version != pure.version {
        return Err(format!(
            "scan version mismatch: oracle={} vs pg_parser={}",
            oracle.version, pure.version
        ));
    }
    for idx in 0..oracle.tokens.len().max(pure.tokens.len()) {
        let ot = oracle.tokens.get(idx);
        let pt = pure.tokens.get(idx);
        if let (Some(ot), Some(pt)) = (ot, pt) {
            if (ot.start, ot.end, ot.token, ot.keyword_kind)
                == (pt.start, pt.end, pt.token, pt.keyword_kind)
            {
                continue;
            }
        }
        return Err(format!(
            "token #{idx} mismatch: oracle={ot:?} ({}) SQL {:?} vs pg_parser={pt:?} ({}) SQL {:?}",
            ot.map(|t| t.token().as_str_name()).unwrap_or("<missing>"),
            ot.and_then(|t| scan_slice(sql, t.start, t.end)),
            pt.map(|t| t.token().as_str_name()).unwrap_or("<missing>"),
            pt.and_then(|t| scan_slice(sql, t.start, t.end)),
        ));
    }
    Ok(())
}

fn scan_slice(sql: &str, start: i32, end: i32) -> Option<&str> {
    sql.get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
}

/// Compare accept/reject parity (and statement count) between `pg_parser::parse`
/// and `pg_query::parse`. M2a-4 replaces this with an exact tree comparison.
///
/// `pg_parser::parse` rejects every statement as Unsupported until the grammar
/// is rebuilt (M2a-8), so input with a statement that the oracle accepts is a
/// mismatch here; only statement-free input and rejected input match.
pub fn diff_parse(sql: &str) -> ParseDiff {
    let oracle = pg_query::parse(sql);
    let pure = pg_parser::parse(sql);
    match (oracle, pure) {
        (Ok(o), Ok(p)) => {
            let o_len = o.protobuf.stmts.len();
            let p_len = p.stmts.len();
            let matched = o_len == p_len;
            let detail = if matched {
                None
            } else {
                Some(format!(
                    "stmt count mismatch: oracle={o_len} vs pg_parser={p_len}"
                ))
            };
            ParseDiff {
                oracle_ok: true,
                pure_ok: true,
                matched,
                detail,
            }
        }
        (Err(_), Err(_)) => ParseDiff {
            oracle_ok: false,
            pure_ok: false,
            matched: true,
            detail: None,
        },
        (Ok(_), Err(pe)) => ParseDiff {
            oracle_ok: true,
            pure_ok: false,
            matched: false,
            detail: Some(format!("oracle accepted, pg_parser rejected: {pe}")),
        },
        (Err(oe), Ok(_)) => ParseDiff {
            oracle_ok: false,
            pure_ok: true,
            matched: false,
            detail: Some(format!(
                "FAIL-OPEN: oracle rejected ({oe}), pg_parser accepted"
            )),
        },
    }
}

/// Compare PL/pgSQL parsing between `pg_parser::parse_plpgsql` and `pg_query::parse_plpgsql`.
pub fn diff_plpgsql(sql: &str) -> Result<(), String> {
    let oracle = pg_query::parse_plpgsql(sql);
    let pure = pg_parser::parse_plpgsql(sql);
    match (oracle, pure) {
        (Err(_), Err(_)) => Ok(()),
        (Ok(_), Ok(_)) => Ok(()),
        (Ok(_), Err(pe)) => Err(format!(
            "oracle accepted PL/pgSQL, pg_parser rejected: {pe}"
        )),
        (Err(oe), Ok(_)) => Err(format!(
            "FAIL-OPEN: oracle rejected PL/pgSQL ({oe}), pg_parser accepted"
        )),
    }
}

/// Verify the deparse round trip: `pg_query::parse` must accept the SQL that
/// `pg_parser::deparse` renders from `pg_parser::parse(sql)`.
///
/// `pg_parser::deparse` is Unsupported until Milestone 6, so today this fails
/// on every input: with "pg_parser::parse failed" when the input holds a
/// statement, else with "pg_parser::deparse failed".
pub fn diff_deparse(sql: &str) -> Result<(), String> {
    let parsed = pg_parser::parse(sql).map_err(|e| format!("pg_parser::parse failed: {e}"))?;
    let deparsed =
        pg_parser::deparse(&parsed).map_err(|e| format!("pg_parser::deparse failed: {e}"))?;
    pg_query::parse(&deparsed)
        .map_err(|e| format!("deparsed SQL rejected by PG17 oracle (`{deparsed}`): {e}"))?;
    Ok(())
}

/// Dump `libpg_query`'s exact token stream for inspection.
pub fn dump_scan(sql: &str) -> Result<String, String> {
    let res = pg_query::scan(sql).map_err(|e| format!("{e}"))?;
    let mut lines = Vec::with_capacity(res.tokens.len());
    for (i, t) in res.tokens.iter().enumerate() {
        let slice = sql
            .get(t.start as usize..t.end as usize)
            .unwrap_or("<non-utf8>");
        lines.push(format!(
            "{i:3}: {:>4}..{:<4} {:?} ({:?}) => {:?}",
            t.start,
            t.end,
            t.token(),
            t.keyword_kind(),
            slice
        ));
    }
    Ok(lines.join("\n"))
}

/// Dump `libpg_query`'s exact debug AST representation for inspection.
pub fn dump_ast(sql: &str) -> Result<String, String> {
    let res = pg_query::parse(sql).map_err(|e| format!("{e}"))?;
    Ok(format!("{:#?}", res.protobuf))
}

/// Dump `libpg_query`'s exact PL/pgSQL JSON AST for inspection.
pub fn dump_plpgsql(sql: &str) -> Result<String, String> {
    let json = pg_query::parse_plpgsql(sql).map_err(|e| format!("{e}"))?;
    serde_json::to_string_pretty(&json).map_err(|e| format!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The oracle must be the libpg_query that consumers ship (pg_query 6.1.1,
    /// PostgreSQL 17.4), and `PG_VERSION_NUM` must name that same release.
    #[test]
    fn oracle_pg_version_matches_pg_parser() {
        let oracle = pg_query::parse("SELECT 1").expect("oracle parses SELECT 1");
        assert_eq!(oracle.protobuf.version, pg_parser::PG_VERSION_NUM as i32);
    }

    #[test]
    fn oracle_split_matches_seed_cases() {
        let cases: &[(&str, &[&str])] = &[
            ("SELECT 1; SELECT 2;", &["SELECT 1", " SELECT 2"]),
            (
                "SELECT 'a;b'; /* /* ; */ */ SELECT $$c;d$$;",
                &["SELECT 'a;b'", " /* /* ; */ */ SELECT $$c;d$$"],
            ),
            ("-- lead\nSELECT 1; -- trail\n", &["-- lead\nSELECT 1"]),
            (
                "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END; SELECT 3;",
                &[
                    "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1",
                    " SELECT 2",
                    " END",
                    " SELECT 3",
                ],
            ),
            (
                "SELECT 1; SELEC 2; SELECT 3;",
                &["SELECT 1", " SELECT 3"],
            ),
            ("SELECT 1;;  ; SELECT 2", &["SELECT 1", " SELECT 2"]),
            // N'...' scans as the NCHAR keyword plus SCONST, so it counts as a
            // statement; a quoted "N" is an identifier and has no keyword.
            ("N'example'", &["N'example'"]),
            (
                "SELECT 1; n'x'; SELECT 2",
                &["SELECT 1", " n'x'", " SELECT 2"],
            ),
            ("SELECT N'a'; SELECT 1", &["SELECT N'a'", " SELECT 1"]),
            ("\"N\"'x'; SELECT 1", &[" SELECT 1"]),
            ("SELECT 1); SELECT 2; SELECT 3", &[]),
            (
                "SELECT (1; 2); SELECT 3",
                &["SELECT (1; 2)", " SELECT 3"],
            ),
            ("", &[]),
            (" \t\r\n", &[]),
            ("/* SELECT 1; */ -- SELECT 2;\n", &[]),
            ("SELEC 2", &[]),
            ("SELECT 1", &["SELECT 1"]),
            ("SELECT 1 \t\n", &["SELECT 1 \t\n"]),
            ("SELECT 1 -- trail\n", &["SELECT 1 -- trail\n"]),
            ("SELECT 1 /* trail */", &["SELECT 1 /* trail */"]),
            ("SELECT (1; 2", &[]),
            ("SELECT 1; SELECT 2)", &["SELECT 1"]),
            (
                "update; between; left; select",
                &["update", " between", " left", " select"],
            ),
            (
                "/* λ */ SELECT '雪'; SELECT $$é;λ$$",
                &["/* λ */ SELECT '雪'", " SELECT $$é;λ$$"],
            ),
            (
                "SELECT 1 -- comment with ;\n; SELECT $tag$hello;world$tag$::text;",
                &[
                    "SELECT 1 -- comment with ;\n",
                    " SELECT $tag$hello;world$tag$::text",
                ],
            ),
        ];
        for &(sql, expected) in cases {
            let oracle = pg_query::split_with_scanner(sql).expect("oracle accepts probe");
            assert_eq!(oracle, expected, "oracle probe changed on {sql:?}");
            let d = diff_split(sql);
            assert!(d.matched, "split mismatch on `{sql}`: {:?}", d.detail);
            assert_eq!(d.oracle_count, oracle.len());
            assert_eq!(d.pure_count, oracle.len());
        }

        for sql in [
            "SELECT 'unterminated",
            "SELECT 1; SELECT 'unterminated",
            "/* unterminated",
            "SELECT $$unterminated",
            "SELECT 1 -- \0",
            "SELECT $$\0$$",
        ] {
            assert!(pg_query::split_with_scanner(sql).is_err());
            let d = diff_split(sql);
            assert!(d.matched, "split mismatch on {sql:?}: {:?}", d.detail);
        }
    }

    #[test]
    fn public_sql_entry_points_reject_nul() {
        let cases = [
            ("SELECT '\0'", 8),
            ("SELECT 1\0", 8),
            ("-- \0\nSELECT 1", 3),
            ("\0", 0),
            ("SELECT $$\0$$", 9),
            ("SELECT \"a\0\"", 9),
            ("SELECT 'é\0\0'", 10),
        ];
        for (sql, expected_offset) in cases {
            assert!(pg_query::scan(sql).is_err(), "oracle accepted {sql:?}");
            diff_scan(sql).unwrap_or_else(|e| panic!("scan mismatch on {sql:?}: {e}"));
            assert!(pg_query::split_with_scanner(sql).is_err());
            let d = diff_split(sql);
            assert!(d.matched, "split mismatch on {sql:?}: {:?}", d.detail);

            for (name, result) in [
                ("scan", pg_parser::scan(sql).map(|_| ())),
                (
                    "split_with_scanner",
                    pg_parser::split_with_scanner(sql).map(|_| ()),
                ),
                ("parse", pg_parser::parse(sql).map(|_| ())),
                (
                    "parse_with_options",
                    pg_parser::parser::parse_with_options(sql, pg_parser::ParserOptions::default())
                        .map(|_| ()),
                ),
                ("parse_plpgsql", pg_parser::parse_plpgsql(sql).map(|_| ())),
            ] {
                assert!(
                    matches!(result, Err(pg_parser::Error::Syntax { offset, .. }) if offset == expected_offset),
                    "{name} must reject the first NUL at byte {expected_offset} in {sql:?}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn oracle_scan_matches_seed_cases() {
        let cases = [
            "SELECT 1, 'hello', $1",
            "SELECT id, body->>'tag' FROM notes WHERE active = true",
            "SELECT $fn$BEGIN RETURN 1; END;$fn$::text",
        ];
        for sql in cases {
            diff_scan(sql).unwrap_or_else(|e| panic!("scan mismatch on `{sql}`: {e}"));
        }
    }

    #[test]
    fn oracle_scan_matches_comments_and_token_classes() {
        let cases = [
            "-- comment\nSELECT 1",
            "SELECT 1 -- trailing",
            "SELECT 1 -- trailing\n",
            "SELECT 1 --",
            "SELECT 1 --\n",
            "-- c\r\nSELECT 1 -- tail\rSELECT 2 --\n/*x*/",
            "",
            "--",
            "/**/",
            "/* a /* nested */ b */",
            "SELECT/* between */1",
            "SELECT 1 AS one, 'hi', NULL, $1",
            "a <= b AND c >= d AND e <> f AND g != h",
            "x::int4",
            "f(a => 1)",
            "arr[1:2]",
        ];
        for sql in cases {
            diff_scan(sql).unwrap_or_else(|e| panic!("scan mismatch on `{sql}`: {e}"));
        }
    }

    /// Comments are skipped: input with only comments, whitespace and `;`
    /// is the empty tree, the same value pg_query returns for it.
    #[test]
    fn parser_skips_comments() {
        let sql = "/* c */ ; -- d\n; /* a /* nested */ b */";
        let oracle = pg_query::parse(sql).expect("oracle accepts comment-only input");
        assert_eq!(oracle.protobuf.version, 170004);
        assert!(oracle.protobuf.stmts.is_empty());
        assert_eq!(
            pg_parser::parse(sql),
            Ok(pg_parser::ParseResult {
                version: 170004,
                stmts: vec![],
            })
        );
        let d = diff_parse(sql);
        assert!(d.matched && d.oracle_ok && d.pure_ok, "{:?}", d.detail);

        // A statement between comments is not built yet: Unsupported at its
        // first token, never Ok and never a syntax error.
        let result = pg_parser::parse("/* c */ SELECT 1 /* c */ , 2 -- d");
        assert!(
            matches!(result, Err(pg_parser::Error::Unsupported { offset: 8, .. })),
            "{result:?}"
        );
    }

    /// pg_query's tree for input with no statement: version 170004, zero
    /// statements. pg_parser's test `statement_free_input_is_the_empty_tree`
    /// asserts the same value, so both sides are pinned to it.
    #[test]
    fn oracle_parse_of_statement_free_input() {
        for sql in [
            "",
            ";",
            ";;",
            " \t\r\n",
            "-- c\n",
            "-- c",
            "/* c */",
            "/* a /* nested */ b */",
            " ; /* c */ ; -- d\n ; ",
        ] {
            let oracle = pg_query::parse(sql)
                .unwrap_or_else(|e| panic!("oracle rejected {sql:?}: {e}"))
                .protobuf;
            assert_eq!(oracle.version, 170004, "oracle version on {sql:?}");
            assert!(
                oracle.stmts.is_empty(),
                "oracle stmts on {sql:?}: {oracle:?}"
            );
            let pure =
                pg_parser::parse(sql).unwrap_or_else(|e| panic!("pg_parser rejected {sql:?}: {e}"));
            assert_eq!(pure.version, oracle.version, "version on {sql:?}");
            assert_eq!(pure.stmts.len(), oracle.stmts.len(), "stmts on {sql:?}");
            let d = diff_parse(sql);
            assert!(d.matched, "parse mismatch on {sql:?}: {:?}", d.detail);
        }
    }

    #[test]
    fn scan_comparison_checks_every_field() {
        let sql = "SELECT 1";
        let oracle = pg_query::scan(sql).expect("oracle scans SELECT 1");
        let pure: pg_parser::protobuf::ScanResult =
            pg_parser::scan(sql).expect("pure scanner scans SELECT 1");
        compare_scan_results(sql, &oracle, &pure).expect("baseline matches");

        let mut changed = pure.clone();
        changed.version += 1;
        assert!(compare_scan_results(sql, &oracle, &changed)
            .expect_err("version mismatch")
            .contains("version"));
        for field in ["start", "end", "token", "keyword_kind"] {
            let mut changed = pure.clone();
            let token = changed.tokens.first_mut().expect("real SELECT token");
            match field {
                "start" => token.start += 1,
                "end" => token.end -= 1,
                "token" => token.token = pg_parser::protobuf::Token::Ident as i32,
                "keyword_kind" => {
                    token.keyword_kind = pg_parser::protobuf::KeywordKind::NoKeyword as i32
                }
                _ => unreachable!(),
            }
            let detail = compare_scan_results(sql, &oracle, &changed)
                .expect_err("each token field must be compared");
            assert!(detail.contains("token #0"), "{field}: {detail}");
            assert!(detail.contains("SELECT"), "{field}: {detail}");
            assert!(detail.contains("SQL"), "{field}: {detail}");
        }
        let mut changed = pure.clone();
        changed.tokens.pop();
        assert!(compare_scan_results(sql, &oracle, &changed)
            .expect_err("missing token")
            .contains("<missing>"));
        let mut changed = pure.clone();
        changed.tokens.push(pure.tokens[0].clone());
        assert!(compare_scan_results(sql, &oracle, &changed).is_err());
    }

    #[test]
    fn oracle_scan_matches_existing_lexer_classes() {
        for sql in [
            "\"quoted\" E'hi\\n' $$dollar$$ 1.5 2147483648",
            "+ - * / % ^ < > = ? ~ @ # & | ` ! || ->> .. := . : , ; [ ] ( )",
            "SELECT 'unterminated",
            "SELECT /* outer /* inner */",
            "SELECT $tag$never closed",
            "SELECT café, \"日本語\", '😀' /* é */ -- 尾\n",
        ] {
            diff_scan(sql).unwrap_or_else(|e| panic!("scan mismatch on `{sql}`: {e}"));
        }
    }

    /// Until the grammar is rebuilt (M2a-8), a statement the oracle accepts is
    /// rejected as Unsupported, and diff_parse reports that as a mismatch.
    /// deparse is Unsupported until M6, so diff_deparse fails on every input.
    #[test]
    fn oracle_parse_and_deparse_of_seed_select_are_unsupported() {
        let sql = "SELECT 1 AS one, 'hi', true, NULL, $1";
        let oracle = pg_query::parse(sql).expect("oracle accepts the seed SELECT");
        assert_eq!(oracle.protobuf.stmts.len(), 1);
        let pure = pg_parser::parse(sql);
        assert!(
            matches!(pure, Err(pg_parser::Error::Unsupported { offset: 0, .. })),
            "{pure:?}"
        );
        let d = diff_parse(sql);
        assert_eq!((d.oracle_ok, d.pure_ok, d.matched), (true, false, false));

        let e = diff_deparse(sql).expect_err("parse is Unsupported");
        assert!(e.contains("pg_parser::parse failed"), "{e}");
        let e = diff_deparse("").expect_err("deparse is Unsupported");
        assert!(e.contains("pg_parser::deparse failed"), "{e}");
    }
}
