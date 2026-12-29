//! Pure Rust PostgreSQL 17.4 SQL and PL/pgSQL parsing, scanning, and deparsing.
//!
//! This crate forbids unsafe code and has zero C dependencies. Its reference is
//! `pg_query` 6.1.1, which wraps `libpg_query` 17-6.1.0. The SQL parser matches
//! the reference trees for 100% of oracle-accepted statements in PostgreSQL
//! 17.4's regression suite.
//!
//! # Crate-root API
//!
//! - [`parse`] returns a [`ParseResult`] with the [`protobuf::ParseResult`] tree
//!   in its `protobuf` field, following `pg_query::parse`.
//! - [`scan`] returns PostgreSQL tokens, including comments.
//!   [`split_with_parser`] checks SQL syntax when splitting a script.
//!   [`split_with_scanner`] splits without validating the grammar.
//! - [`normalize`] replaces constants with SQL parameters. [`fingerprint`]
//!   returns a `pg_query`-compatible query fingerprint.
//! - [`ParseResult`] provides on-demand tree inspection with
//!   [`tables`](ParseResult::tables), [`select_tables`](ParseResult::select_tables),
//!   [`dml_tables`](ParseResult::dml_tables), [`ddl_tables`](ParseResult::ddl_tables),
//!   [`cte_names`](ParseResult::cte_names), [`functions`](ParseResult::functions),
//!   [`call_functions`](ParseResult::call_functions),
//!   [`ddl_functions`](ParseResult::ddl_functions), and [`nodes`](ParseResult::nodes).
//!
//! # Cargo features
//!
//! All three features are enabled by default.
//!
//! - `serde` enables serialization and deserialization of SQL tree and token types.
//! - `deparse` enables the SQL rendering module, the crate-root `deparse`
//!   function, and the `deparse` methods on parse results and nodes. It
//!   renders `SELECT` and DML statements, expressions, and type names.
//! - `plpgsql` enables the routine parser module, `parse_plpgsql`,
//!   `parse_plpgsql_json`, and `PlPgSqlFunction`. The JSON API returns the
//!   libpg_query format as text.
//!
//! SQL parsing, scanning, splitting, tree inspection, and compatibility
//! helpers are available with `default-features = false`.
//!
//! # Quick start
//!
//! ```
//! use pg_parser::{normalize, parse, split_with_parser};
//!
//! let sql = "SELECT lower(title) FROM public.notes WHERE id = 42";
//! let parsed = parse(sql)?;
//! assert_eq!(parsed.tables(), ["public.notes"]);
//! assert_eq!(parsed.functions(), ["lower"]);
//! assert_eq!(
//!     normalize(sql)?,
//!     "SELECT lower(title) FROM public.notes WHERE id = $1",
//! );
//!
//! #[cfg(feature = "deparse")]
//! {
//!     let rendered = parsed.deparse()?;
//!     assert_eq!(parse(&rendered)?.tables(), parsed.tables());
//! }
//! assert_eq!(split_with_parser("SELECT 1; SELECT 'a;b';")?.len(), 2);
//! # Ok::<(), pg_parser::Error>(())
//! ```
//!
//! # Public modules
//!
//! Start with the crate-root functions for the supported high-level interface.
//! Use the public modules to configure parsing or work with the underlying
//! token, tree, and routine types.
//!
//! - [`lexer`] exposes the low-level [`Token`] and [`TokenKind`] types used by the
//!   parser. The public scanner returns [`protobuf::ScanResult`].
//! - [`parser`] exposes [`parser::parse_with_options`], including the
//!   [`ParserOptions::max_depth`] setting.
//! - [`protobuf`] contains the raw Rust tree and token types generated from
//!   `pg_query.proto`. [`nodes`] provides tree traversal.
//!
//! # Errors and server settings
//!
//! Unsupported syntax fails closed with [`Error::Unsupported`]. Treat that
//! error as a rejection. It does not establish whether PostgreSQL accepts the
//! input. Deparsing DDL and utility statements returns the same error.
//! Support for rendering those statements is planned for v0.2.0.
//!
//! Token values (the text of a string, a name, a number) assume the server
//! settings libpg_query runs with, its defaults, and the server encoding
//! UTF8. `standard_conforming_strings = on`: a backslash in `'...'` is an
//! ordinary character, and only `E'...'` reads backslash escapes.
//! `backslash_quote = safe_encoding`: `\'` in `E'...'` is a quote, since
//! UTF8 is a safe encoding. `escape_string_warning = on`: it only adds a
//! warning when `standard_conforming_strings` is off, so it changes no value
//! and no error here. A server with other settings can read the same SQL
//! differently, so check them before you trust a value.

#![forbid(unsafe_code)]

mod compat;
#[cfg(feature = "deparse")]
pub mod deparse;
pub mod error;
mod input;
pub mod keywords;
/// SQL scanning and the parser's low-level token types.
pub mod lexer;
mod lookahead;
pub mod nodes;
/// SQL parsing and configuration. See the [crate overview](crate) for release coverage.
pub mod parser;
#[cfg(feature = "plpgsql")]
pub mod plpgsql;
pub mod protobuf;
pub mod splitter;
mod values;

pub use compat::{fingerprint, normalize, Fingerprint};
#[cfg(feature = "deparse")]
pub use deparse::deparse;
pub use error::{Error, Result, Span};
pub use keywords::lookup_keyword;
pub use lexer::{scan, Token, TokenKind};
pub use nodes::{push_children, NodeEnum, NodeMut, NodeRef};
pub use parser::{parse, ParseResult, ParserOptions};
#[cfg(feature = "plpgsql")]
pub use plpgsql::{parse_plpgsql, parse_plpgsql_json, PlPgSqlFunction};
pub use protobuf::RawStmt;
pub use splitter::{split_with_parser, split_with_scanner};

/// PostgreSQL version targeted by this parser (`170004` = PostgreSQL 17.4).
pub const PG_VERSION_NUM: u32 = 170004;
