//! Differential verification harness comparing pure-Rust [`pg_parser`]
//! against PostgreSQL 17 [`pg_query`] (`libpg_query`) as the ground-truth oracle.

pub mod slt;

/// Outcome of comparing `pg_parser::split` against `pg_query::split_with_parser`.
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

/// Compare statement splitting between `pg-parser` and `libpg_query`.
pub fn diff_split(sql: &str) -> SplitDiff {
    let oracle = pg_query::split_with_parser(sql);
    let pure = pg_parser::split(sql);
    match (oracle, pure) {
        (Ok(o), Ok(p)) => {
            let o_norm: Vec<&str> = o
                .into_iter()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            let p_norm: Vec<&str> = p.iter().map(|sp| sp.slice(sql).trim()).collect();
            let matched = o_norm == p_norm;
            let detail = if matched {
                None
            } else {
                Some(format!("oracle={o_norm:?} vs pg_parser={p_norm:?}"))
            };
            SplitDiff {
                oracle_count: o_norm.len(),
                pure_count: p_norm.len(),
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

/// Compare token counts and byte spans between `pg_parser::scan` and `pg_query::scan`.
pub fn diff_scan(sql: &str) -> Result<(), String> {
    let oracle = pg_query::scan(sql);
    let pure = pg_parser::scan(sql);
    match (oracle, pure) {
        (Err(_), Err(_)) => Ok(()),
        (Err(oe), Ok(pt)) => Err(format!(
            "oracle rejected (`{oe}`) but pg_parser accepted {} token(s)",
            pt.len()
        )),
        (Ok(ot), Err(pe)) => Err(format!(
            "oracle accepted {} token(s) but pg_parser failed: {pe}",
            ot.tokens.len()
        )),
        (Ok(oracle), Ok(pure)) => {
            if oracle.tokens.len() != pure.len() {
                return Err(format!(
                    "token count mismatch: oracle={} vs pg_parser={}",
                    oracle.tokens.len(),
                    pure.len()
                ));
            }
            for (idx, (ot, pt)) in oracle.tokens.iter().zip(pure.iter()).enumerate() {
                if ot.start as usize != pt.span.start || ot.end as usize != pt.span.end {
                    return Err(format!(
                        "token #{idx} span mismatch: oracle={}..{} ({:?}) vs pg_parser={}..{} ({:?})",
                        ot.start, ot.end, ot.token(), pt.span.start, pt.span.end, pt.kind
                    ));
                }
            }
            Ok(())
        }
    }
}

/// Compare accept/reject parity (and statement count) between `pg_parser::parse`
/// and `pg_query::parse`. Milestone 2 extends this to full normalized AST JSON diff.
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

/// Verify deparse round-trip: `pg_query::parse(pg_parser::deparse(pg_parser::parse(sql)))`.
pub fn diff_deparse(sql: &str) -> Result<(), String> {
    let parsed = pg_parser::parse(sql).map_err(|e| format!("pg_parser::parse failed: {e}"))?;
    for (idx, raw) in parsed.stmts.iter().enumerate() {
        let deparsed = pg_parser::deparse(&raw.stmt);
        pg_query::parse(&deparsed).map_err(|e| {
            format!("stmt #{idx} deparsed SQL rejected by PG17 oracle (`{deparsed}`): {e}")
        })?;
    }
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
        let cases = [
            "SELECT 1; SELECT 2;",
            "SELECT 'a;b'; /* /* ; */ */ SELECT $$c;d$$;",
            "SELECT 1 -- comment with ;\n; SELECT $tag$hello;world$tag$::text;",
        ];
        for sql in cases {
            let d = diff_split(sql);
            assert!(d.matched, "split mismatch on `{sql}`: {:?}", d.detail);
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
    fn oracle_parse_and_deparse_match_seed_select() {
        let sql = "SELECT 1 AS one, 'hi', true, NULL, $1";
        let d = diff_parse(sql);
        assert!(d.matched, "parse mismatch: {:?}", d.detail);
        diff_deparse(sql).unwrap();
    }
}
