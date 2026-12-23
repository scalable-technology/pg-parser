//! PostgreSQL 17 SQL Abstract Syntax Tree (AST).
//!
//! Milestone 2 expands this AST to cover the complete PG17 grammar (SELECT, DML,
//! CTEs, LATERAL, MERGE, DDL, RLS, GRANT/REVOKE, expressions, types, casts).

use crate::error::Span;

/// Top-level parse result containing all statements parsed from a SQL string.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParseResult {
    pub version: u32,
    pub stmts: Vec<RawStmt>,
}

/// One top-level parsed statement with its original source [`Span`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RawStmt {
    pub stmt: Statement,
    pub span: Span,
}

/// Top-level PostgreSQL statement node (scaffold — expanded in Milestone 2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Statement {
    Select(SelectStmt),
}

/// `SELECT` statement node (minimal seed — expanded in Milestone 2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SelectStmt {
    pub target_list: Vec<SelectTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SelectTarget {
    pub expr: Expr,
    pub alias: Option<String>,
}

/// SQL expression node (minimal seed — expanded in Milestone 2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Expr {
    Literal(Literal),
    ColumnRef(Vec<String>),
    Param(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Literal {
    Null,
    Bool(bool),
    Integer(String),
    Float(String),
    String(String),
}
