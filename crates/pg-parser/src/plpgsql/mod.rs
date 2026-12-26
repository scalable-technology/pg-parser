//! PostgreSQL 17 PL/pgSQL parser and libpg_query-compatible JSON output.

mod envelope;
mod json;
mod parse;
mod scan;
mod sql;

use crate::Result;
use json::{Arena, J};

/// A compiled routine, with the same datum and statement tree as libpg_query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlPgSqlFunction {
    tree: Arena,
    root: J,
}

impl PlPgSqlFunction {
    /// Serialize one routine as a JSON object with a `PLpgSQL_function` key.
    pub fn to_json(&self) -> String {
        let mut json = String::new();
        self.tree.render(&self.root, &mut json);
        json
    }
}

/// Parse each function, procedure, or anonymous block in the SQL input.
///
/// Compound statements may nest up to 256 levels. SQL expressions and
/// statements are retained as source text. The available SQL grammar
/// validates them, with unsupported grammar left as source text.
pub fn parse_plpgsql(sql: &str) -> Result<Vec<PlPgSqlFunction>> {
    crate::input::reject_oversized(sql)?;
    crate::input::reject_nul(sql)?;
    envelope::extract(sql)?
        .into_iter()
        .map(parse::function)
        .collect()
}

/// Parse SQL and render its routines as the libpg_query PL/pgSQL JSON array.
pub fn parse_plpgsql_json(sql: &str) -> Result<String> {
    let functions = parse_plpgsql(sql)?;
    let mut json = String::from("[");
    for (index, function) in functions.iter().enumerate() {
        if index != 0 {
            json.push(',');
        }
        function.tree.render(&function.root, &mut json);
    }
    json.push(']');
    Ok(json)
}
