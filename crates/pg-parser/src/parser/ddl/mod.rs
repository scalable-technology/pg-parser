//! The router and shared readers for schema, security, utility, table,
//! routine and foreign data statements. Every family follows the same
//! fail-closed contract.
//!
//! **Files.** The router is here. Each family has a file whose entry the
//! router calls, and submodules beside it (`<family>_*.rs`):
//!
//! | Family | Files | Statements |
//! | --- | --- | --- |
//! | utility | `utility.rs`, `utility_txn.rs`, `utility_misc.rs`, `utility_cursor.rs`, `utility_maint.rs`, `utility_comment.rs`, `utility_copy.rs` | `SET`/`RESET`/`SHOW`, `DISCARD`, `ALTER SYSTEM`, transactions, `LISTEN`/`NOTIFY`, `LOAD`, `CHECKPOINT`, `DO`, `CALL`, cursors, `EXPLAIN`, prepared statements, maintenance, `COMMENT`, `COPY` |
//! | security | `security.rs`, `security_grant.rs` | roles, users and groups, policies, `ALTER DATABASE`, `REASSIGN`/`DROP OWNED`, `GRANT`/`REVOKE`, `ALTER DEFAULT PRIVILEGES`, `SECURITY LABEL`. Routes user mappings to `foreign.rs`. |
//! | foreign | `foreign.rs` | foreign data wrappers, servers, user mappings and `IMPORT FOREIGN SCHEMA`. The schema object family handles `DROP SERVER` and `DROP FOREIGN DATA WRAPPER`. |
//! | schema_obj | `schema_obj.rs`, `schema_obj_schema.rs`, `schema_obj_type.rs`, `schema_obj_index.rs`, `schema_obj_drop.rs`, `schema_obj_publication.rs`, `schema_obj_statistics.rs`, `tablespace.rs` | schemas and their embedded statements, sequences, types, domains, `CREATE INDEX`, extensions, publications, extended statistics, tablespaces, databases, large objects, other catalog objects and generic `DROP` |
//! | table | `table.rs`, `table_column.rs`, `table_alter.rs`, `view.rs` | tables, views, materialized views, `CREATE TABLE AS`, columns and constraints including `EXCLUDE`, partitions, `ALTER [FOREIGN] TABLE`, `ALTER INDEX`, `ALTER [MATERIALIZED] VIEW`, and `ALTER ... ALL IN TABLESPACE` via `tablespace.rs` |
//! | routine | `routine.rs`, `routine_function.rs`, `routine_trigger.rs`, `routine_event.rs`, `routine_aggregate.rs`, `routine_operator.rs`, `routine_rule.rs` | functions and procedures, including SQL `RETURN` and `BEGIN ATOMIC` bodies, triggers, event triggers, aggregates, operators and their classes and families, casts, transforms, languages and rules |
//!
//! Shared helpers: `common.rs` (tokens, names, `RangeVar`, `RoleSpec`,
//! constants, node and statement builders, `DefElem` lists, the full
//! `Typename`, `ConstraintAttributeSpec`, the `RENAME`/`OWNER`/`SET
//! SCHEMA` forms, expressions in DDL and the `DEFAULT b_expr` reader),
//! `signature.rs` (`func_name`, function arguments, `ObjectWithArgs`),
//! `set.rs` (the generic `SET` and `RESET` core), `seqopt.rs` (sequence
//! options, for sequences and identity columns). Unit tests: `tests.rs`
//! (the shared helpers), `routine_tests.rs`, `security_tests.rs`,
//! `table_tests.rs`; each family's oracle tests are
//! crates/pg-parser-oracle/tests/ddl_*.rs.
//!
//! **Routing** ([`Parser::parse_ddl_stmt`]): by the statement's first
//! keyword, and for `CREATE`, `ALTER` and `DROP` by the object keyword.
//! The router only peeks. Each family's entry function starts with the
//! cursor at the statement's first token, so it reads its own keywords
//! (with [`Parser::read_create_head`] for `CREATE`). An unrouted keyword
//! returns [`crate::Error::Unsupported`] at the first token.
//!
//! **The fail-closed contract.** A statement parser returns `Ok` only with
//! the cursor at the `;` that ends the statement or at the end of input.
//! The router checks this again: `Ok` with any other token next is
//! Unsupported at that token, never `Ok`. A statement parser returns
//! [`Error::Syntax`] only where the oracle (`pg-parser-oracle dump-ast`)
//! shows that PostgreSQL rejects the input, and Unsupported wherever
//! PostgreSQL may accept something not built yet. A syntax error where
//! PostgreSQL accepts is a mismatch; `Ok` where it rejects is a fail-open,
//! the worst result. When a statement is built whole, nothing can follow
//! it, so [`Parser::finish_stmt`] makes any other token a syntax error.
//!
//! **Expressions in DDL.** [`Parser::parse_expr`] reads an `a_expr`;
//! [`Parser::parse_b_expr`] a `b_expr` (a column or domain `DEFAULT`,
//! through [`Parser::parse_default_b_expr`]). Both stop at
//! the first token that cannot go on with the expression, and leave it at
//! the cursor. One rule needs care: in a `SELECT` target, `AND`, `OR`,
//! `IS` and the other `BARE_LABEL` keywords that can continue an
//! expression are the target's label when `;`, `,`, the end, or a clause
//! keyword follows them (parser/operators.rs, `label_follows`), so
//! `parse_expr` stops before them there. In DDL nothing takes a label
//! after an expression, so such a keyword left at the cursor is the
//! oracle's syntax error: [`Parser::expr_follow_error`] says so.
//!
//! **Stack.** An expression in a statement nests to `max_depth` on top of
//! the frames of every statement reader that leads to it, and a debug
//! build gives each reader one frame slot per temporary of every match
//! arm (a `Node` is 584 bytes). So a reader on the way to an expression
//! keeps its frame small: it returns a large node boxed (`Box<Constraint>`,
//! `Box<ColumnDef>`, `Box<CreateStmt>`, the `Box<Node>` of
//! [`Parser::parse_paren_a_expr`]), builds it in place (`Box::default()`,
//! not a by-value local per arm), maps a reader's result instead of
//! holding it (`.map(column_def_node)`), and gives the arms that build
//! nodes and hold no expression their own `#[inline(never)]` function.
//! What runs after the expression, such as [`Parser::finished`], is no
//! frame under it. crates/pg-parser-oracle/tests/ddl_stack.rs checks the
//! statements that hold an expression at `max_depth` on a 256 KiB debug
//! thread, and on a smaller canary stack, so a frame that grows fails
//! there first.

mod common;
mod foreign;
mod routine;
mod schema_obj;
mod security;
mod seqopt;
mod set;
mod signature;
mod table;
mod tablespace;
mod utility;
mod utility_copy;
mod view;

#[cfg(test)]
mod tests;

use super::Parser;
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{Node, Token as PgToken};

/// The family whose entry function parses a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// `utility.rs`: [`Parser::parse_utility_stmt`].
    Utility,
    /// `security.rs`: [`Parser::parse_security_stmt`].
    Security,
    /// `schema_obj.rs`: [`Parser::parse_schema_obj_stmt`].
    SchemaObj,
    /// `table.rs`: [`Parser::parse_table_stmt`].
    Table,
    /// `routine.rs`: [`Parser::parse_routine_stmt`].
    Routine,
    /// `foreign.rs`: [`Parser::parse_foreign_stmt`].
    Foreign,
}

impl<'a> Parser<'a> {
    /// A schema, utility or related statement at `token` (the cursor),
    /// routed to its family ([`Parser::route`]). On success
    /// the cursor is at the `;` that ends it or at the end of input; the
    /// router checks it (the fail-closed contract, module docs).
    pub(super) fn parse_ddl_stmt(&mut self, token: &'a Token) -> Result<Node> {
        let stmt = match self.route() {
            Some(Family::Utility) if self.at_keyword(PgToken::Copy) => self.parse_copy_stmt(),
            Some(Family::Utility) => self.parse_utility_stmt(),
            Some(Family::Security) => self.parse_security_stmt(),
            Some(Family::SchemaObj) => self.parse_schema_obj_stmt(),
            Some(Family::Table) => self.parse_table_stmt(),
            Some(Family::Routine) => self.parse_routine_stmt(),
            Some(Family::Foreign) => self.parse_foreign_stmt(),
            None if keyword_at(Some(token)).is_none() => Err(self.syntax(Some(token))),
            None => Err(self.unsupported(token, "statement")),
        };
        self.ddl_stmt_end(stmt)
    }

    /// The router's check of what follows a statement (the fail-closed
    /// contract, module docs), in its own frame: the statement's node is
    /// no local of [`Parser::parse_ddl_stmt`], whose frame is under every
    /// deep expression a statement holds (module docs, "Stack").
    fn ddl_stmt_end(&self, stmt: Result<Node>) -> Result<Node> {
        let stmt = stmt?;
        match self.peek() {
            None => Ok(stmt),
            Some(t) if t.kind == TokenKind::Semicolon => Ok(stmt),
            Some(t) => Err(self.unsupported(t, "token after a statement")),
        }
    }

    /// The family of the statement at the cursor, by its leading keywords;
    /// `None` if no family owns it. Peeks only.
    fn route(&self) -> Option<Family> {
        let id = keyword_at(self.peek())?;
        let next = || keyword_at(self.tokens.get(self.pos + 1));
        match id {
            PgToken::Create => {
                let head = self.create_head();
                create_family(head.object, head.next)
            }
            PgToken::Alter => alter_family(next()?, keyword_at(self.tokens.get(self.pos + 2))),
            PgToken::Drop => drop_family(next()?),
            PgToken::Grant | PgToken::Revoke | PgToken::Reassign | PgToken::Security => {
                Some(Family::Security)
            }
            PgToken::ImportP => Some(Family::Foreign),
            PgToken::Refresh => Some(Family::SchemaObj),
            PgToken::Copy
            | PgToken::Set
            | PgToken::Reset
            | PgToken::Show
            | PgToken::Discard
            | PgToken::BeginP
            | PgToken::Start
            | PgToken::Commit
            | PgToken::EndP
            | PgToken::Rollback
            | PgToken::AbortP
            | PgToken::Savepoint
            | PgToken::Release
            | PgToken::Listen
            | PgToken::Notify
            | PgToken::Unlisten
            | PgToken::Load
            | PgToken::Checkpoint
            | PgToken::Do
            | PgToken::Call
            | PgToken::Truncate
            | PgToken::LockP
            | PgToken::Vacuum
            | PgToken::Analyze
            | PgToken::Analyse
            | PgToken::Comment
            | PgToken::Deallocate
            | PgToken::Close
            | PgToken::Fetch
            | PgToken::Move
            | PgToken::Reindex
            | PgToken::Cluster
            | PgToken::Explain
            | PgToken::Declare
            | PgToken::Prepare
            | PgToken::Execute => Some(Family::Utility),
            _ => None,
        }
    }
}

/// The keyword id of `token`, if it is a keyword.
fn keyword_at(token: Option<&Token>) -> Option<PgToken> {
    match token?.kind {
        TokenKind::Keyword { token, .. } => Some(token),
        _ => None,
    }
}

/// `CREATE [OR REPLACE] [OptTemp] <object> <next>`: the family of the
/// object keyword (`next` for the two-keyword objects).
fn create_family(object: Option<PgToken>, next: Option<PgToken>) -> Option<Family> {
    use PgToken as T;
    Some(match object? {
        T::Table | T::View | T::Recursive | T::Materialized | T::Local | T::Global => Family::Table,
        T::Foreign if next == Some(T::Table) => Family::Table,
        T::Foreign | T::Server => Family::Foreign,
        T::Function
        | T::Procedure
        | T::Aggregate
        | T::Operator
        | T::Cast
        | T::Trigger
        | T::Constraint
        | T::Event
        | T::Language
        | T::Trusted
        | T::Procedural
        | T::Transform
        | T::Rule => Family::Routine,
        T::Role | T::User | T::GroupP | T::Policy => Family::Security,
        T::Schema
        | T::Index
        | T::Unique
        | T::Sequence
        | T::TypeP
        | T::DomainP
        | T::Extension
        | T::Collation
        | T::ConversionP
        | T::Default
        | T::TextP
        | T::Statistics
        | T::Access
        | T::Publication
        | T::Subscription
        | T::Tablespace
        | T::Database => Family::SchemaObj,
        _ => return None,
    })
}

/// `ALTER <object> <next>`: the family of the object keyword.
///
/// gram.y parses `ALTER INDEX`, `ALTER VIEW` and `ALTER MATERIALIZED VIEW`
/// as `AlterTableStmt` (`alter_table_cmds`), so they are table's.
/// `ALTER DATABASE` is security's: it owns `AlterDatabaseSetStmt`.
fn alter_family(object: PgToken, next: Option<PgToken>) -> Option<Family> {
    use PgToken as T;
    Some(match object {
        T::Table | T::Index | T::View | T::Materialized => Family::Table,
        T::Foreign if next == Some(T::Table) => Family::Table,
        T::Foreign | T::Server => Family::Foreign,
        T::Role | T::User | T::GroupP | T::Policy | T::Default | T::Database => Family::Security,
        T::Function
        | T::Procedure
        | T::Routine
        | T::Aggregate
        | T::Operator
        | T::Trigger
        | T::Event
        | T::Language
        | T::Procedural
        | T::Rule => Family::Routine,
        T::SystemP => Family::Utility,
        T::Schema
        | T::Sequence
        | T::TypeP
        | T::DomainP
        | T::Extension
        | T::Collation
        | T::ConversionP
        | T::TextP
        | T::Statistics
        | T::Publication
        | T::Subscription
        | T::Tablespace
        | T::LargeP => Family::SchemaObj,
        _ => return None,
    })
}

/// `DROP <object> <next>`: the family of the object keyword. Every
/// `DropStmt` of a table, view, index or other catalog object is
/// schema_obj's; roles, owned objects and policies are security's;
/// routines and their kin are routine's.
fn drop_family(object: PgToken) -> Option<Family> {
    use PgToken as T;
    Some(match object {
        T::Role | T::User | T::GroupP | T::Owned | T::Policy => Family::Security,
        T::Function
        | T::Procedure
        | T::Routine
        | T::Aggregate
        | T::Operator
        | T::Cast
        | T::Transform
        | T::Trigger
        | T::Event
        | T::Language
        | T::Procedural
        | T::Rule => Family::Routine,
        T::Table
        | T::Foreign
        | T::View
        | T::Materialized
        | T::Index
        | T::Sequence
        | T::Schema
        | T::TypeP
        | T::DomainP
        | T::Extension
        | T::Collation
        | T::ConversionP
        | T::TextP
        | T::Statistics
        | T::Access
        | T::Server
        | T::Publication
        | T::Subscription
        | T::Tablespace
        | T::Database => Family::SchemaObj,
        _ => return None,
    })
}
