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

/// Reject input whose byte offsets cannot fit PostgreSQL's `i32` locations.
///
/// `scan()` token offsets and every `location`, `stmt_location` and `stmt_len`
/// in the parse tree are `i32`, so both entry points call this before they
/// lex, and no later span-to-`i32` conversion can wrap.
pub(crate) fn reject_oversized(sql: &str) -> Result<()> {
    reject_oversized_len(sql.len())
}

fn reject_oversized_len(len: usize) -> Result<()> {
    i32::try_from(len).map(|_| ()).map_err(|_| Error::Syntax {
        message: "SQL input exceeds PostgreSQL's i32 offset range".into(),
        offset: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bound is exactly i32::MAX bytes; the length is tested directly,
    /// because a 2 GiB string is too large for a unit test.
    #[test]
    fn input_longer_than_i32_max_is_rejected() {
        let max = i32::MAX as usize;
        assert_eq!(reject_oversized_len(0), Ok(()));
        assert_eq!(reject_oversized_len(max), Ok(()));
        assert!(matches!(
            reject_oversized_len(max + 1),
            Err(Error::Syntax { offset: 0, .. })
        ));
        assert!(matches!(
            reject_oversized_len(usize::MAX),
            Err(Error::Syntax { offset: 0, .. })
        ));
        assert_eq!(reject_oversized("SELECT 1"), Ok(()));
    }
}
