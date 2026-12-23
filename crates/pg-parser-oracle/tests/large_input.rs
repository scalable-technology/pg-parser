//! The input size bound, proven against the oracle (reports hs8bwf, yivpqx).
//!
//! PostgreSQL's scanner copies the whole input into one `palloc(len + 2)`
//! buffer (`scanner_init` in `third_party/postgresql/scan.l`). `palloc`
//! refuses any request over `MaxAllocSize` (`0x3fffffff`, 1 GiB - 1), so the
//! oracle rejects input far below `i32::MAX`. `pg_parser` must reject exactly
//! the same lengths, in `scan()` and in `parse()`.
//!
//! The probe allocates several GiB, so it is `#[ignore]`d. Run it alone, on a
//! machine with a few GiB free:
//!
//! ```text
//! cargo test -p pg-parser-oracle --test large_input -- --ignored --test-threads=1
//! ```

/// PostgreSQL's `MaxAllocSize`: the largest single `palloc` request.
const MAX_ALLOC_SIZE: usize = 0x3fff_ffff;

/// The longest input the oracle accepts: `palloc(len + 2)` must not exceed
/// `MaxAllocSize`. Proven by [`oracle_size_bound_matches_pg_parser`].
const LONGEST_ACCEPTED: usize = MAX_ALLOC_SIZE - 2;

const PREFIX: &str = "SELECT 1";

/// `SELECT 1` followed by spaces, `len` bytes in all.
fn padded_select(len: usize) -> String {
    let mut sql = String::with_capacity(len);
    sql.push_str(PREFIX);
    sql.extend(std::iter::repeat_n(' ', len.saturating_sub(PREFIX.len())));
    sql
}

/// One line of the verdict table: `Ok` or the exact error text.
fn verdict<T, E: std::fmt::Display>(result: &Result<T, E>) -> String {
    match result {
        Ok(_) => "Ok".into(),
        Err(e) => format!("Err({e})"),
    }
}

#[test]
fn padded_select_has_the_exact_length() {
    for len in [PREFIX.len(), 9, 100, 4096] {
        let sql = padded_select(len);
        assert_eq!(sql.len(), len);
        assert!(sql.starts_with(PREFIX));
        assert!(sql[PREFIX.len()..].bytes().all(|b| b == b' '));
    }
}

/// The same padding at a small size is valid SQL to both crates, so the large
/// probe's rejections can only come from the length.
#[test]
fn small_padded_select_is_accepted_by_both() {
    let sql = padded_select(4096);
    assert!(pg_query::parse(&sql).is_ok());
    assert!(pg_query::scan(&sql).is_ok());
    assert!(pg_parser::parse(&sql).is_ok());
    assert!(pg_parser::scan(&sql).is_ok());
}

/// Probe exact input lengths around `MaxAllocSize`, then 1.5 GiB and
/// `i32::MAX`, one after another. Every length is a prefix of one buffer, so
/// the peak is that buffer plus the copies pg_query makes of one prefix.
#[test]
#[ignore = "allocates several GiB; run alone with --ignored --test-threads=1"]
fn oracle_size_bound_matches_pg_parser() {
    let sizes = [
        MAX_ALLOC_SIZE - 2,
        MAX_ALLOC_SIZE - 1,
        MAX_ALLOC_SIZE,
        MAX_ALLOC_SIZE + 1,
        0x6000_0000, // 1.5 GiB
        i32::MAX as usize,
    ];
    let buffer = padded_select(i32::MAX as usize);
    let mut failures = Vec::new();
    for len in sizes {
        let sql = &buffer[..len];
        let oracle_parse = pg_query::parse(sql);
        let parse_line = verdict(&oracle_parse);
        drop(oracle_parse);
        let oracle_scan = pg_query::scan(sql);
        let scan_line = verdict(&oracle_scan);
        drop(oracle_scan);
        let pure_parse = pg_parser::parse(sql);
        let pure_parse_line = verdict(&pure_parse);
        drop(pure_parse);
        let pure_scan = pg_parser::scan(sql);
        let pure_scan_line = verdict(&pure_scan);
        drop(pure_scan);
        eprintln!(
            "len={len:#x} ({len}): oracle parse={parse_line} scan={scan_line} | \
             pg_parser parse={pure_parse_line} scan={pure_scan_line}"
        );

        let expect_ok = len <= LONGEST_ACCEPTED;
        for (what, line) in [
            ("oracle parse", &parse_line),
            ("oracle scan", &scan_line),
            ("pg_parser parse", &pure_parse_line),
            ("pg_parser scan", &pure_scan_line),
        ] {
            if (line == "Ok") != expect_ok {
                failures.push(format!(
                    "len={len:#x}: {what}={line}, expected ok={expect_ok}"
                ));
            }
        }
        // A length rejection is a Syntax error, never Unsupported: the oracle
        // rejects the input, so the parity harness must bin it as Equal.
        if !expect_ok {
            for (what, line) in [("parse", &pure_parse_line), ("scan", &pure_scan_line)] {
                if !line.starts_with("Err(syntax error") {
                    failures.push(format!(
                        "len={len:#x}: pg_parser {what}={line}, want Syntax"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
