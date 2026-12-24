//! The input size bound, proven against the oracle (reports hs8bwf, yivpqx).
//!
//! PostgreSQL's scanner copies the whole input into one `palloc(len + 2)`
//! buffer (`scanner_init` in `third_party/postgresql/scan.l`). `palloc`
//! refuses any request over `MaxAllocSize` (`0x3fffffff`, 1 GiB - 1), so the
//! oracle rejects input far below `i32::MAX`. `pg_parser` must reject exactly
//! the same lengths, in `scan()`, `parse()`, `split_with_scanner()` and
//! `parse_plpgsql()`. `pg_parser` has no `split_with_parser()` yet, so the
//! probe records only the oracle's verdict for it.
//!
//! The probe allocates several GiB, so it is `#[ignore]`d. Run it alone, on a
//! machine with a few GiB free:
//!
//! ```text
//! cargo test -p pg-parser-oracle --test large_input -- --ignored --test-threads=1 --nocapture
//! ```

/// PostgreSQL's `MaxAllocSize`: the largest single `palloc` request.
const MAX_ALLOC_SIZE: usize = 0x3fff_ffff;

/// The longest input the oracle accepts: `palloc(len + 2)` must not exceed
/// `MaxAllocSize`. Proven by [`oracle_size_bound_matches_pg_parser`].
const LONGEST_ACCEPTED: usize = MAX_ALLOC_SIZE - 2;

const PREFIX: &str = "SELECT 1";

/// A valid PL/pgSQL function; the probe pads it with spaces.
const PLPGSQL_PREFIX: &str = "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN END $$";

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

/// Overwrite the start of an all-spaces padded buffer with `prefix`, in
/// place, so the probe never allocates a second GiB-sized buffer.
fn with_prefix(buffer: String, prefix: &str) -> String {
    let mut bytes = buffer.into_bytes();
    assert!(bytes.len() >= prefix.len());
    assert!(bytes[PREFIX.len()..].iter().all(|&b| b == b' '));
    bytes[..PREFIX.len()].fill(b' ');
    bytes[..prefix.len()].copy_from_slice(prefix.as_bytes());
    // ASCII in, ASCII out: this cannot fail.
    String::from_utf8(bytes).expect("ASCII buffer")
}

/// A rejection for length only: a Syntax error, never Unsupported or PlPgSql,
/// so the parity harness bins it as Equal.
fn is_size_syntax_error(line: &str) -> bool {
    line.starts_with("Err(syntax error") && line.contains("exceeds PostgreSQL's limit")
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
    let oracle_split = pg_query::split_with_scanner(&sql).unwrap();
    assert_eq!(oracle_split, [sql.as_str()]);
    assert_eq!(pg_parser::split_with_scanner(&sql).unwrap(), oracle_split);
    assert_eq!(pg_query::split_with_parser(&sql).unwrap(), [sql.as_str()]);
}

/// The padded function is valid PL/pgSQL to the oracle at a small size, so
/// the large probe's rejections can only come from the length. pg_parser's
/// PL/pgSQL parser is Unsupported until Milestone 3.
#[test]
fn small_padded_plpgsql_is_accepted_by_the_oracle() {
    let sql = with_prefix(padded_select(4096), PLPGSQL_PREFIX);
    assert_eq!(sql.len(), 4096);
    assert!(sql.starts_with(PLPGSQL_PREFIX));
    assert!(sql[PLPGSQL_PREFIX.len()..].bytes().all(|b| b == b' '));
    assert!(pg_query::parse_plpgsql(&sql).is_ok());
    assert!(matches!(
        pg_parser::parse_plpgsql(&sql),
        Err(pg_parser::Error::Unsupported { .. })
    ));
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
        probe_split(sql, &mut failures);
    }

    // PL/pgSQL at the bound: rewrite the buffer's prefix in place.
    let buffer = with_prefix(buffer, PLPGSQL_PREFIX);
    for len in [LONGEST_ACCEPTED, LONGEST_ACCEPTED + 1] {
        probe_plpgsql(&buffer[..len], &mut failures);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// `split_with_scanner` must cut what the oracle cuts, and reject what it
/// rejects with a Syntax error. The oracle's `split_with_parser` is recorded
/// and must agree with the same bound.
fn probe_split(sql: &str, failures: &mut Vec<String>) {
    let len = sql.len();
    let expect_ok = len <= LONGEST_ACCEPTED;
    let oracle_scanner = pg_query::split_with_scanner(sql);
    let oracle_scanner_line = verdict(&oracle_scanner);
    let pure_scanner = pg_parser::split_with_scanner(sql);
    let pure_scanner_line = verdict(&pure_scanner);
    if let (Ok(oracle), Ok(pure)) = (&oracle_scanner, &pure_scanner) {
        if oracle != pure {
            failures.push(format!(
                "len={len:#x}: split_with_scanner cuts differ: oracle {} statements, \
                 pg_parser {}",
                oracle.len(),
                pure.len()
            ));
        }
    }
    drop(pure_scanner);
    drop(oracle_scanner);
    let oracle_parser = pg_query::split_with_parser(sql);
    let oracle_parser_line = verdict(&oracle_parser);
    drop(oracle_parser);
    eprintln!(
        "len={len:#x} ({len}): oracle split_with_scanner={oracle_scanner_line} \
         split_with_parser={oracle_parser_line} | \
         pg_parser split_with_scanner={pure_scanner_line}"
    );
    for (what, line) in [
        ("oracle split_with_scanner", &oracle_scanner_line),
        ("oracle split_with_parser", &oracle_parser_line),
        ("pg_parser split_with_scanner", &pure_scanner_line),
    ] {
        if (line == "Ok") != expect_ok {
            failures.push(format!(
                "len={len:#x}: {what}={line}, expected ok={expect_ok}"
            ));
        }
    }
    if !expect_ok && !is_size_syntax_error(&pure_scanner_line) {
        failures.push(format!(
            "len={len:#x}: pg_parser split_with_scanner={pure_scanner_line}, want the size Syntax error"
        ));
    }
}

/// The oracle accepts the padded function up to the bound and rejects it
/// past. pg_parser must reject past the bound with the size Syntax error, and
/// must not use that error at the bound (its PL/pgSQL parser answers
/// Unsupported there until Milestone 3).
fn probe_plpgsql(sql: &str, failures: &mut Vec<String>) {
    let len = sql.len();
    let expect_ok = len <= LONGEST_ACCEPTED;
    let oracle = pg_query::parse_plpgsql(sql);
    let oracle_line = verdict(&oracle);
    drop(oracle);
    let pure = pg_parser::parse_plpgsql(sql);
    let pure_line = verdict(&pure);
    drop(pure);
    eprintln!(
        "len={len:#x} ({len}): oracle parse_plpgsql={oracle_line} | \
         pg_parser parse_plpgsql={pure_line}"
    );
    if (oracle_line == "Ok") != expect_ok {
        failures.push(format!(
            "len={len:#x}: oracle parse_plpgsql={oracle_line}, expected ok={expect_ok}"
        ));
    }
    if is_size_syntax_error(&pure_line) == expect_ok {
        failures.push(format!(
            "len={len:#x}: pg_parser parse_plpgsql={pure_line}, size error expected={}",
            !expect_ok
        ));
    }
}
