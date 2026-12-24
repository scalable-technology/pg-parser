//! Input checks shared by public SQL entry points.

use crate::error::{Error, Result};

/// Match the pg_query Rust wrapper's rejection of interior NUL bytes.
pub(crate) fn reject_nul(sql: &str) -> Result<()> {
    if let Some(offset) = sql.bytes().position(|byte| byte == 0) {
        return Err(Error::Syntax {
            message: "SQL input contains a NUL byte".into(),
            offset,
        });
    }
    Ok(())
}

/// PostgreSQL's `MaxAllocSize`: the largest single `palloc` request.
const MAX_ALLOC_SIZE: usize = 0x3fff_ffff;

/// The longest input PostgreSQL 17 scans. `scanner_init` copies the input
/// into one `palloc(len + 2)` buffer, and `palloc` refuses a request over
/// `MaxAllocSize`. Proven against the oracle by
/// `pg-parser-oracle/tests/large_input.rs`: `pg_query::parse`, `scan`,
/// `split_with_scanner`, `split_with_parser` and `parse_plpgsql` accept
/// `0x3ffffffd` bytes and reject `0x3ffffffe`.
const MAX_INPUT_LEN: usize = MAX_ALLOC_SIZE - 2;

/// Reject input longer than PostgreSQL 17 scans ([`MAX_INPUT_LEN`]).
///
/// `scan()`, `parse()`, `split_with_scanner()` and `parse_plpgsql()` call
/// this before they lex. The bound is below
/// `i32::MAX`, so `scan()` token offsets and every `location`, `stmt_location`
/// and `stmt_len` in the parse tree fit PostgreSQL's `i32`, and no later
/// span-to-`i32` conversion can wrap.
pub(crate) fn reject_oversized(sql: &str) -> Result<()> {
    reject_oversized_len(sql.len())
}

fn reject_oversized_len(len: usize) -> Result<()> {
    if len <= MAX_INPUT_LEN {
        return Ok(());
    }
    // The oracle's text is "invalid memory alloc request size {len + 2}".
    Err(Error::Syntax {
        message: format!(
            "SQL input of {len} bytes exceeds PostgreSQL's limit of {MAX_INPUT_LEN} bytes"
        ),
        offset: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The bound fits PostgreSQL's i32 offsets.
    const _: () = assert!(MAX_INPUT_LEN < i32::MAX as usize);

    /// The bound is exactly `MaxAllocSize - 2` bytes. The length is tested
    /// directly, because a 1 GiB string is too large for a unit test.
    #[test]
    fn input_longer_than_max_input_len_is_rejected() {
        // The oracle's verdicts, as literals: Ok at 0x3ffffffd bytes, an
        // error at 0x3ffffffe.
        assert_eq!(reject_oversized_len(0), Ok(()));
        assert_eq!(reject_oversized_len(0x3fff_fffd), Ok(()));
        for len in [0x3fff_fffe, 0x3fff_ffff, i32::MAX as usize, usize::MAX] {
            assert!(
                matches!(
                    reject_oversized_len(len),
                    Err(Error::Syntax { offset: 0, .. })
                ),
                "{len:#x} must be rejected"
            );
        }
        assert_eq!(reject_oversized("SELECT 1"), Ok(()));
    }
}
