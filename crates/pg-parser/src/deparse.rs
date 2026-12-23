//! Canonical PostgreSQL 17 SQL deparser (Milestone 4 scaffold).

use crate::ast::{Expr, Literal, SelectStmt, Statement};

/// Render a parsed [`Statement`] back into canonical PostgreSQL SQL.
pub fn deparse(stmt: &Statement) -> String {
    match stmt {
        Statement::Select(s) => deparse_select(s),
    }
}

fn deparse_select(select: &SelectStmt) -> String {
    let mut out = String::from("SELECT ");
    for (i, target) in select.target_list.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&deparse_expr(&target.expr));
        if let Some(ref alias) = target.alias {
            out.push_str(" AS ");
            out.push_str(alias);
        }
    }
    out
}

fn deparse_expr(expr: &Expr) -> String {
    match expr {
        Expr::Literal(Literal::Null) => "NULL".into(),
        Expr::Literal(Literal::Bool(true)) => "true".into(),
        Expr::Literal(Literal::Bool(false)) => "false".into(),
        Expr::Literal(Literal::Integer(s)) | Expr::Literal(Literal::Float(s)) => s.clone(),
        Expr::Literal(Literal::String(s)) => format!("'{}'", s.replace('\'', "''")),
        Expr::ColumnRef(parts) => parts.join("."),
        Expr::Param(n) => format!("${n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    #[test]
    fn roundtrips_basic_select() {
        let parsed = parse("SELECT 1 AS a, 'o''reilly', true, $1").unwrap();
        assert_eq!(
            deparse(&parsed.stmts[0].stmt),
            "SELECT 1 AS a, 'o''reilly', true, $1"
        );
    }
}
