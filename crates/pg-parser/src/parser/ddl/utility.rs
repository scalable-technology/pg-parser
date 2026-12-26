//! Utility statements (M4a): `SET`, `RESET`, `SHOW`, `DISCARD`, the
//! transaction statements (`BEGIN`, `START TRANSACTION`, `COMMIT`, `END`,
//! `ROLLBACK`, `ABORT`, `SAVEPOINT`, `RELEASE`, `PREPARE TRANSACTION`,
//! `COMMIT PREPARED`, `ROLLBACK PREPARED`), `LISTEN`, `NOTIFY`,
//! `UNLISTEN`, `LOAD`, `CHECKPOINT`, `DO`, `CALL`, `TRUNCATE`, `LOCK`,
//! `VACUUM`, `ANALYZE`, `COMMENT ON`, `DEALLOCATE`, `CLOSE`, `FETCH`,
//! `MOVE`, `REINDEX`, `CLUSTER` and `ALTER SYSTEM`.
//!
//! Built so far (M4a-0): `DISCARD` (gram.y 2033), `RESET` (gram.y 1890)
//! and the generic `SET` (gram.y 1617, parser/ddl/set.rs). The special
//! `SET` forms wait in [`Parser::parse_set_special`]; every other
//! statement here is Unsupported at its first token.

use super::super::names::is_col_id;
use super::super::Parser;
use super::common::keyword_id;
use super::set::variable_set_node;
use crate::error::Result;
use crate::protobuf::{node, DiscardMode, DiscardStmt, Node, Token as PgToken, VariableSetStmt};

impl<'a> Parser<'a> {
    /// A utility statement at the cursor (its first token): the entry the
    /// router calls (parser/ddl/mod.rs).
    pub(in crate::parser) fn parse_utility_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Discard) => self.parse_discard_stmt(),
            Some(PgToken::Reset) => {
                self.bump();
                let stmt = self.parse_reset_rest()?;
                self.finish_stmt()?;
                Ok(variable_set_node(stmt))
            }
            Some(PgToken::Set) => self.parse_variable_set_stmt(),
            _ => Err(self.unsupported(token, "utility statement")),
        }
    }

    /// `DiscardStmt: DISCARD ALL | TEMP | TEMPORARY | PLANS | SEQUENCES`
    /// (gram.y 2033). Any other token after `DISCARD`, and any token after
    /// the whole statement, is a syntax error there (the oracle:
    /// `DISCARD`, `DISCARD foo`, `DISCARD all all`).
    fn parse_discard_stmt(&mut self) -> Result<Node> {
        self.bump();
        let target = match keyword_id(self.peek()) {
            Some(PgToken::All) => DiscardMode::DiscardAll,
            Some(PgToken::Temp | PgToken::Temporary) => DiscardMode::DiscardTemp,
            Some(PgToken::Plans) => DiscardMode::DiscardPlans,
            Some(PgToken::Sequences) => DiscardMode::DiscardSequences,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::DiscardStmt(DiscardStmt {
                target: target.into(),
            })),
        })
    }

    /// `VariableSetStmt: SET set_rest | SET LOCAL set_rest | SET SESSION
    /// set_rest` (gram.y 1617), `is_local` only for `LOCAL`.
    ///
    /// `LOCAL` and `SESSION` are unreserved keywords, so also variable
    /// names: before `TO`, `=`, `.` or `FROM` each is the `var_name`
    /// (the oracle: `SET local TO 1` sets `local`, not locally; `SET LOCAL
    /// LOCAL TO 1` sets `local` locally). `SESSION` before `AUTHORIZATION`
    /// or `CHARACTERISTICS` starts a special form of `set_rest`.
    fn parse_variable_set_stmt(&mut self) -> Result<Node> {
        self.bump();
        let next_is_name = |p: &Self| super::set::follows_var_name_at(p, 1);
        let mut is_local = false;
        match keyword_id(self.peek()) {
            Some(PgToken::Local) if !next_is_name(self) => {
                self.bump();
                is_local = true;
            }
            Some(PgToken::Session)
                if !next_is_name(self)
                    && !matches!(
                        keyword_id(self.peek_nth(1)),
                        Some(PgToken::Authorization | PgToken::Characteristics)
                    ) =>
            {
                self.bump();
            }
            _ => {}
        }
        let mut stmt = self.parse_set_rest(false)?;
        stmt.is_local = is_local;
        self.finish_stmt()?;
        Ok(variable_set_node(stmt))
    }

    /// `set_rest` (gram.y 1641) at the cursor, or `set_rest_more` (gram.y
    /// 1700) when `more_only` (a function's `SET`): the generic forms
    /// ([`Parser::parse_generic_set_rest`]) when a `ColId` then `TO`, `=`,
    /// `.` or `FROM` starts it, else a special form
    /// ([`Parser::parse_set_special`]). A token that is no `ColId` starts
    /// neither (every special form starts with an unreserved or col_name
    /// keyword), so it is a syntax error there (the oracle: `SET 1`,
    /// `SET all`); a `ColId` that starts no special form and no `TO`, `=`,
    /// `.` or `FROM` after it is a syntax error at that next token
    /// (`SET a`, `SET a 1`).
    pub(in crate::parser) fn parse_set_rest(&mut self, more_only: bool) -> Result<VariableSetStmt> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if !is_col_id(&token.kind) {
            return Err(self.syntax(Some(token)));
        }
        if self.at_generic_set() {
            return self.parse_generic_set_rest();
        }
        if is_special_set_start(keyword_id(Some(token))) {
            return self.parse_set_special(more_only);
        }
        Err(self.syntax(self.peek_nth(1)))
    }

    /// The special forms of `set_rest` and `set_rest_more` at the cursor
    /// (gram.y 1641 to 1797, and libpg_query's patch 01 `PARAM` forms):
    /// `TRANSACTION transaction_mode_list`, `SESSION CHARACTERISTICS AS
    /// TRANSACTION ...` (both `set_rest` only, so not when `more_only`),
    /// `TIME ZONE zone_value`, `CATALOG_P Sconst`, `SCHEMA Sconst|PARAM`,
    /// `NAMES opt_encoding`, `ROLE NonReservedWord_or_Sconst|PARAM`,
    /// `SESSION AUTHORIZATION ...`, `XML_P OPTION document_or_content`,
    /// `TRANSACTION SNAPSHOT Sconst`. Not built yet (the utility slice):
    /// Unsupported at the keyword.
    pub(in crate::parser) fn parse_set_special(
        &mut self,
        more_only: bool,
    ) -> Result<VariableSetStmt> {
        let _ = more_only;
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        Err(self.unsupported(token, "special SET form"))
    }
}

/// Whether `id` starts a special form of `set_rest`: `TRANSACTION`,
/// `SESSION`, `TIME`, `CATALOG`, `SCHEMA`, `NAMES`, `ROLE`, `XML`.
fn is_special_set_start(id: Option<PgToken>) -> bool {
    matches!(
        id,
        Some(
            PgToken::Transaction
                | PgToken::Session
                | PgToken::Time
                | PgToken::CatalogP
                | PgToken::Schema
                | PgToken::Names
                | PgToken::Role
                | PgToken::XmlP
        )
    )
}
