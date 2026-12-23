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
