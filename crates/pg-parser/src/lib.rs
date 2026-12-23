//! Pure-Rust PostgreSQL 17 SQL & PL/pgSQL parser, lexer, splitter, and deparser.
//!
//! `pg-parser` contains **zero C code** and **`#![forbid(unsafe_code)]`**, targeting
//! exact PostgreSQL 17 grammar and lexer compatibility (differentially verified
//! against `libpg_query` via the workspace's dev-only `pg-parser-oracle` crate).
//!
//! [`parse`] returns [`ParseResult`], whose `protobuf` field is the
//! [`protobuf::ParseResult`] tree: the same types and values as
//! `pg_query::parse(sql)?.protobuf`. The SQL grammar is being rebuilt one slice
//! at a time; a statement outside what is built so far is rejected with
//! [`Error::Unsupported`]; see [`parse`] and [`parser`].

#![forbid(unsafe_code)]

pub mod deparse;
pub mod error;
mod input;
pub mod keywords;
pub mod lexer;
#[cfg_attr(not(test), allow(dead_code))] // wired into parse() by M2b-13
mod lookahead;
pub mod parser;
pub mod plpgsql;
pub mod protobuf;
pub mod splitter;
#[cfg_attr(not(test), allow(dead_code))] // Unused until the parser wires it in (M2b-13).
mod values;

pub use deparse::deparse;
pub use error::{Error, Result, Span};
pub use keywords::lookup_keyword;
pub use lexer::{scan, Token, TokenKind};
pub use parser::{parse, ParseResult, ParserOptions};
pub use plpgsql::{parse_plpgsql, PlPgSqlFunction};
pub use protobuf::RawStmt;
pub use splitter::split_with_scanner;

/// PostgreSQL major version targeted by this parser (`170004` = PostgreSQL 17.4).
pub const PG_VERSION_NUM: u32 = 170004;
