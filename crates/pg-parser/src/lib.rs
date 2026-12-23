//! Pure-Rust PostgreSQL 17 SQL & PL/pgSQL parser, lexer, splitter, and deparser.
//!
//! `pg-parser` contains **zero C code** and **`#![forbid(unsafe_code)]`**, targeting
//! exact PostgreSQL 17 grammar and lexer compatibility (differentially verified
//! against `libpg_query` via the workspace's dev-only `pg-parser-oracle` crate).

#![forbid(unsafe_code)]

pub mod ast;
pub mod deparse;
pub mod error;
mod input;
pub mod keywords;
pub mod lexer;
pub mod parser;
pub mod plpgsql;
pub mod protobuf;
pub mod splitter;

pub use ast::{ParseResult, RawStmt, Statement};
pub use deparse::deparse;
pub use error::{Error, Result, Span};
pub use keywords::lookup_keyword;
pub use lexer::{scan, Token, TokenKind};
pub use parser::{parse, ParserOptions};
pub use plpgsql::{parse_plpgsql, PlPgSqlFunction};
pub use splitter::split_with_scanner;

/// PostgreSQL major version targeted by this parser (`170004` = PostgreSQL 17.4).
pub const PG_VERSION_NUM: u32 = 170004;
