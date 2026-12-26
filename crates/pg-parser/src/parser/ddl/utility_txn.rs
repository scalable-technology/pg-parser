//! The transaction statements (M4a-1): `TransactionStmt` (gram.y 10988)
//! and `TransactionStmtLegacy` (gram.y 11102), and the
//! `transaction_mode_list` (gram.y 11129 to 11161) that `BEGIN`, `START
//! TRANSACTION`, `SET TRANSACTION` and `SET SESSION CHARACTERISTICS` share.
//!
//! The trees are the oracle's (`dump-ast`): a `TransactionStmt` whose
//! `location` is -1, except the savepoint forms (at the savepoint's name)
//! and the two-phase forms (at the `gid` string).

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{def_elem_node, keyword_id, make_def_elem};
use crate::parser::ddl::set::string_const;
use crate::parser::names::is_col_id;
use crate::parser::{is_keyword, offset_i32, Parser};
use crate::protobuf::{
    a_const, node, AConst, Integer, Node, Token as PgToken, TransactionStmt, TransactionStmtKind,
};

/// A `TransactionStmt` node of `kind` with nothing else set and location
/// -1 (`n->location = -1`).
fn transaction(kind: TransactionStmtKind) -> TransactionStmt {
    TransactionStmt {
        kind: kind.into(),
        location: -1,
        ..TransactionStmt::default()
    }
}

/// A `TransactionStmt` node.
fn transaction_node(stmt: TransactionStmt) -> Node {
    Node {
        node: Some(node::Node::TransactionStmt(stmt)),
    }
}

/// `makeIntConst(ival, location)`: an integer `A_Const`.
fn int_const(ival: i32, location: i32) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        })),
    }
}

/// Whether `id` starts a `transaction_mode_item` (gram.y 11129):
/// `ISOLATION`, `READ`, `DEFERRABLE` or `NOT`.
fn starts_mode_item(id: Option<PgToken>) -> bool {
    matches!(
        id,
        Some(PgToken::Isolation | PgToken::Read | PgToken::Deferrable | PgToken::Not)
    )
}

impl<'a> Parser<'a> {
    /// A transaction statement at the cursor (its first keyword: `BEGIN`,
    /// `START`, `COMMIT`, `END`, `ROLLBACK`, `ABORT`, `SAVEPOINT`,
    /// `RELEASE` or `PREPARE`), built whole.
    ///
    /// - `BEGIN opt_transaction transaction_mode_list_or_empty`;
    /// - `START TRANSACTION transaction_mode_list_or_empty`;
    /// - `COMMIT|END|ABORT opt_transaction opt_transaction_chain`;
    /// - `ROLLBACK opt_transaction opt_transaction_chain`, `ROLLBACK
    ///   opt_transaction TO [SAVEPOINT] ColId`, `ROLLBACK PREPARED Sconst`;
    /// - `COMMIT PREPARED Sconst`, `PREPARE TRANSACTION Sconst`;
    /// - `SAVEPOINT ColId`, `RELEASE [SAVEPOINT] ColId`.
    ///
    /// `SAVEPOINT` is an unreserved keyword, so a name too: after `TO` or
    /// `RELEASE` it is the keyword only when a name follows it (the oracle:
    /// `ROLLBACK TO SAVEPOINT` rolls back to `savepoint`). `PREPARED` is
    /// the keyword after `COMMIT` and `ROLLBACK` (no `opt_transaction` is
    /// a name), so a string must follow it (`ROLLBACK PREPARED` is a
    /// syntax error at the end).
    pub(in crate::parser) fn parse_transaction_stmt(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let id = keyword_id(Some(first));
        self.bump();
        let stmt = match id {
            Some(PgToken::BeginP) => {
                self.read_opt_transaction();
                let mut stmt = transaction(TransactionStmtKind::TransStmtBegin);
                stmt.options = self.parse_transaction_mode_list_or_empty()?;
                stmt
            }
            Some(PgToken::Start) => {
                self.expect_kw(PgToken::Transaction)?;
                let mut stmt = transaction(TransactionStmtKind::TransStmtStart);
                stmt.options = self.parse_transaction_mode_list_or_empty()?;
                stmt
            }
            Some(PgToken::Commit) if self.at_keyword(PgToken::Prepared) => {
                self.bump();
                self.gid_stmt(TransactionStmtKind::TransStmtCommitPrepared)?
            }
            Some(PgToken::Rollback) if self.at_keyword(PgToken::Prepared) => {
                self.bump();
                self.gid_stmt(TransactionStmtKind::TransStmtRollbackPrepared)?
            }
            Some(PgToken::Prepare) => {
                self.expect_kw(PgToken::Transaction)?;
                // `PREPARE transaction AS ...` and `PREPARE transaction
                // (int) AS ...` prepare the statement named `transaction`
                // (`PrepareStmt`, the oracle): Wave 2.
                if let Some(t) = self
                    .peek()
                    .filter(|t| is_keyword(t, PgToken::As) || t.kind == TokenKind::LParen)
                {
                    return Err(self.unsupported(t, "PREPARE statement"));
                }
                self.gid_stmt(TransactionStmtKind::TransStmtPrepare)?
            }
            Some(PgToken::Rollback) => {
                self.read_opt_transaction();
                if self.eat_keyword(PgToken::To) {
                    if self.at_keyword(PgToken::Savepoint)
                        && self.peek_nth(1).is_some_and(|t| is_col_id(&t.kind))
                    {
                        self.bump();
                    }
                    self.savepoint_stmt(TransactionStmtKind::TransStmtRollbackTo)?
                } else {
                    self.chain_stmt(TransactionStmtKind::TransStmtRollback)?
                }
            }
            Some(PgToken::AbortP) => {
                self.read_opt_transaction();
                self.chain_stmt(TransactionStmtKind::TransStmtRollback)?
            }
            Some(PgToken::Commit | PgToken::EndP) => {
                self.read_opt_transaction();
                self.chain_stmt(TransactionStmtKind::TransStmtCommit)?
            }
            Some(PgToken::Savepoint) => {
                self.savepoint_stmt(TransactionStmtKind::TransStmtSavepoint)?
            }
            Some(PgToken::Release) => {
                if self.at_keyword(PgToken::Savepoint)
                    && self.peek_nth(1).is_some_and(|t| is_col_id(&t.kind))
                {
                    self.bump();
                }
                self.savepoint_stmt(TransactionStmtKind::TransStmtRelease)?
            }
            _ => return Err(self.unsupported(first, "transaction statement")),
        };
        self.finish_stmt()?;
        Ok(transaction_node(stmt))
    }

    /// `opt_transaction: WORK | TRANSACTION | EMPTY` (gram.y 11124).
    fn read_opt_transaction(&mut self) {
        if !self.eat_keyword(PgToken::Work) {
            self.eat_keyword(PgToken::Transaction);
        }
    }

    /// `opt_transaction_chain: AND CHAIN | AND NO CHAIN | EMPTY` (gram.y
    /// 11163) after `kind`'s keywords: `chain` true only for `AND CHAIN`.
    fn chain_stmt(&mut self, kind: TransactionStmtKind) -> Result<TransactionStmt> {
        let mut stmt = transaction(kind);
        if self.eat_keyword(PgToken::And) {
            if self.eat_keyword(PgToken::No) {
                self.expect_kw(PgToken::Chain)?;
            } else {
                self.expect_kw(PgToken::Chain)?;
                stmt.chain = true;
            }
        }
        Ok(stmt)
    }

    /// The `ColId` of a savepoint form: `savepoint_name`, and the location
    /// at it.
    fn savepoint_stmt(&mut self, kind: TransactionStmtKind) -> Result<TransactionStmt> {
        let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
        let name = self.parse_col_id()?;
        Ok(TransactionStmt {
            savepoint_name: name,
            location,
            ..transaction(kind)
        })
    }

    /// The `Sconst` of a two-phase form: `gid`, and the location at it.
    fn gid_stmt(&mut self, kind: TransactionStmtKind) -> Result<TransactionStmt> {
        let (gid, location) = self.parse_sconst()?;
        Ok(TransactionStmt {
            gid,
            location,
            ..transaction(kind)
        })
    }

    /// `transaction_mode_list_or_empty` (gram.y 11157): nothing when the
    /// cursor starts no `transaction_mode_item`, else the list.
    pub(in crate::parser) fn parse_transaction_mode_list_or_empty(&mut self) -> Result<Vec<Node>> {
        if starts_mode_item(keyword_id(self.peek())) {
            self.parse_transaction_mode_list()
        } else {
            Ok(Vec::new())
        }
    }

    /// `transaction_mode_list` (gram.y 11148): one or more
    /// `transaction_mode_item`s, each after a `,` or right after the one
    /// before it (the oracle: `BEGIN READ ONLY DEFERRABLE` and `BEGIN READ
    /// ONLY, DEFERRABLE`). A `,` must be followed by an item (`BEGIN READ
    /// ONLY,` is a syntax error at the end).
    pub(in crate::parser) fn parse_transaction_mode_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![self.parse_transaction_mode_item()?];
        loop {
            if self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                self.bump();
                list.push(self.parse_transaction_mode_item()?);
            } else if starts_mode_item(keyword_id(self.peek())) {
                list.push(self.parse_transaction_mode_item()?);
            } else {
                return Ok(list);
            }
        }
    }

    /// `transaction_mode_item` (gram.y 11129), a `DefElem` at its first
    /// keyword:
    /// - `ISOLATION LEVEL iso_level`: `transaction_isolation`, the
    ///   `iso_level` (gram.y 1814: `read uncommitted`, `read committed`,
    ///   `repeatable read`, `serializable`) a string `A_Const` at its first
    ///   keyword;
    /// - `READ ONLY` / `READ WRITE`: `transaction_read_only`, 1 / 0;
    /// - `DEFERRABLE` / `NOT DEFERRABLE`: `transaction_deferrable`, 1 / 0;
    ///   each value an integer `A_Const` at the item's first keyword.
    fn parse_transaction_mode_item(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let at = offset_i32(first.span.start)?;
        let (name, arg) = match keyword_id(Some(first)) {
            Some(PgToken::Isolation) => {
                self.bump();
                self.expect_kw(PgToken::Level)?;
                let level_at = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
                let level = self.parse_iso_level()?;
                (
                    "transaction_isolation",
                    string_const(level.into(), level_at),
                )
            }
            Some(PgToken::Read) => {
                self.bump();
                let read_only = match keyword_id(self.peek()) {
                    Some(PgToken::Only) => 1,
                    Some(PgToken::Write) => 0,
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                ("transaction_read_only", int_const(read_only, at))
            }
            Some(PgToken::Deferrable) => {
                self.bump();
                ("transaction_deferrable", int_const(1, at))
            }
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::Deferrable)?;
                ("transaction_deferrable", int_const(0, at))
            }
            _ => return Err(self.syntax(Some(first))),
        };
        Ok(def_elem_node(make_def_elem(name.into(), Some(arg), at)))
    }

    /// `iso_level` (gram.y 1814): its text.
    fn parse_iso_level(&mut self) -> Result<&'static str> {
        let level = match keyword_id(self.peek()) {
            Some(PgToken::Read) => {
                self.bump();
                match keyword_id(self.peek()) {
                    Some(PgToken::Uncommitted) => "read uncommitted",
                    Some(PgToken::Committed) => "read committed",
                    _ => return Err(self.syntax(self.peek())),
                }
            }
            Some(PgToken::Repeatable) => {
                self.bump();
                if !self.at_keyword(PgToken::Read) {
                    return Err(self.syntax(self.peek()));
                }
                "repeatable read"
            }
            Some(PgToken::Serializable) => "serializable",
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok(level)
    }
}
