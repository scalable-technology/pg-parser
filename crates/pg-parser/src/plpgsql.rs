//! Pure-Rust PL/pgSQL AST and parser (Milestone 3 scaffold).

use crate::error::{Error, Result};

/// Parsed PL/pgSQL function or `DO` block (expanded in Milestone 3).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlPgSqlFunction {
    pub raw_sql: String,
}

/// Parse a PL/pgSQL `CREATE FUNCTION` or `DO` statement.
///
/// Full implementation arrives in Milestone 3 (differentially verified against
/// `pg_query::parse_plpgsql`).
pub fn parse_plpgsql(sql: &str) -> Result<PlPgSqlFunction> {
    crate::input::reject_nul(sql)?;
    if sql.trim().is_empty() {
        return Err(Error::PlPgSql {
            message: "empty PL/pgSQL input".into(),
            offset: 0,
        });
    }
    Err(Error::Unsupported {
        feature: "PL/pgSQL parser (Milestone 3)".into(),
        offset: 0,
    })
}
