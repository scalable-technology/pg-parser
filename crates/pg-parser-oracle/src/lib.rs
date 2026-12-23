//! Differential verification harness comparing pure-Rust [`pg_parser`]
//! against PostgreSQL 17 [`pg_query`] (`libpg_query`) as the ground-truth oracle.

/// Outcome of comparing `pg_parser::split` against `pg_query::split_with_parser`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDiff {
    pub oracle_count: usize,
    pub pure_count: usize,
    pub matched: bool,
    pub detail: Option<String>,
}

/// Compare statement splitting between `pg-parser` and `libpg_query`.
pub fn diff_split(sql: &str) -> SplitDiff {
    let oracle = pg_query::split_with_parser(sql);
    let pure = pg_parser::split(sql);
    match (oracle, pure) {
        (Ok(o), Ok(p)) => {
            let o_norm: Vec<&str> = o.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect();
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

/// Compare token counts/boundaries between `pg_parser::scan` and `pg_query::scan`.
pub fn diff_scan(sql: &str) -> Result<(), String> {
    let oracle = pg_query::scan(sql).map_err(|e| format!("oracle scan failed: {e}"))?;
    let pure = pg_parser::scan(sql).map_err(|e| format!("pg_parser scan failed: {e}"))?;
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
                "token #{idx} span mismatch: oracle={}..{} vs pg_parser={}..{}",
                ot.start, ot.end, pt.span.start, pt.span.end
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
