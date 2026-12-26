//! The maintenance statements (M4a-1): `LOCK` (gram.y 12309), `TRUNCATE`
//! (gram.y 7025), `VACUUM` and `ANALYZE` (gram.y 11800, 11832), `REINDEX`
//! (gram.y 9189) and `CLUSTER` (gram.y 11729), and the PG17
//! `utility_option_list` (gram.y 11855) that the last four share.
//!
//! The trees are the oracle's (`dump-ast`). Each legacy flag (`VACUUM
//! FULL`, `ANALYZE VERBOSE`, `REINDEX ... CONCURRENTLY`, `CLUSTER
//! VERBOSE`) is a `DefElem` with no argument at its keyword, appended after
//! the parenthesized options.

use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::parser::ddl::common::{def_elem_node, is_op, keyword_id, make_def_elem, string_node};
use crate::parser::expr::{class, Class};
use crate::parser::names::{is_col_id, is_non_reserved_word};
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, ClusterStmt, LockStmt, Node, ReindexObjectType, ReindexStmt, Token as PgToken,
    TruncateStmt, VacuumRelation, VacuumStmt,
};

/// The `LOCKMODE` values of PostgreSQL's `lockdefs.h`, which `lock_type`
/// (gram.y 12324) gives `LockStmt.mode`.
const ACCESS_SHARE: i32 = 1;
const ROW_SHARE: i32 = 2;
const ROW_EXCLUSIVE: i32 = 3;
const SHARE_UPDATE_EXCLUSIVE: i32 = 4;
const SHARE: i32 = 5;
const SHARE_ROW_EXCLUSIVE: i32 = 6;
const EXCLUSIVE: i32 = 7;
const ACCESS_EXCLUSIVE: i32 = 8;

/// A legacy flag's `DefElem`: `name`, no argument, at `token`.
fn flag(name: &str, token: &Token) -> Result<Node> {
    Ok(def_elem_node(make_def_elem(
        name.into(),
        None,
        offset_i32(token.span.start)?,
    )))
}

impl<'a> Parser<'a> {
    /// A maintenance statement at the cursor (its first keyword), built
    /// whole.
    pub(in crate::parser) fn parse_maintenance_stmt(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let stmt = match keyword_id(Some(first)) {
            Some(PgToken::LockP) => self.parse_lock_stmt()?,
            Some(PgToken::Truncate) => self.parse_truncate_stmt()?,
            Some(PgToken::Vacuum) => self.parse_vacuum_stmt(true)?,
            Some(PgToken::Analyze | PgToken::Analyse) => self.parse_vacuum_stmt(false)?,
            Some(PgToken::Reindex) => self.parse_reindex_stmt()?,
            Some(PgToken::Cluster) => self.parse_cluster_stmt()?,
            _ => return Err(self.unsupported(first, "maintenance statement")),
        };
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// `LockStmt: LOCK_P opt_table relation_expr_list opt_lock opt_nowait`
    /// (gram.y 12309): `mode` the `lock_type`'s `LOCKMODE`, or
    /// `AccessExclusiveLock` (8) with no `IN ... MODE`. `TABLE` is reserved,
    /// so after `LOCK` it is always `opt_table`.
    fn parse_lock_stmt(&mut self) -> Result<Node> {
        self.bump();
        self.eat_keyword(PgToken::Table);
        let relations = self.parse_relation_expr_list()?;
        let mode = if self.eat_keyword(PgToken::InP) {
            let mode = self.parse_lock_type()?;
            self.expect_kw(PgToken::Mode)?;
            mode
        } else {
            ACCESS_EXCLUSIVE
        };
        let nowait = self.eat_keyword(PgToken::Nowait);
        Ok(Node {
            node: Some(node::Node::LockStmt(LockStmt {
                relations,
                mode,
                nowait,
            })),
        })
    }

    /// `lock_type` (gram.y 12324): `ACCESS SHARE|EXCLUSIVE`, `ROW
    /// SHARE|EXCLUSIVE`, `SHARE [UPDATE EXCLUSIVE | ROW EXCLUSIVE]`,
    /// `EXCLUSIVE`. After `SHARE`, `UPDATE` and `ROW` go on with the type,
    /// which then needs `EXCLUSIVE` (the oracle: `IN SHARE ROW MODE` at
    /// `MODE`).
    fn parse_lock_type(&mut self) -> Result<i32> {
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let (mode, len) = match (first, second) {
            (Some(PgToken::Access), Some(PgToken::Share)) => (ACCESS_SHARE, 2),
            (Some(PgToken::Access), Some(PgToken::Exclusive)) => (ACCESS_EXCLUSIVE, 2),
            (Some(PgToken::Row), Some(PgToken::Share)) => (ROW_SHARE, 2),
            (Some(PgToken::Row), Some(PgToken::Exclusive)) => (ROW_EXCLUSIVE, 2),
            (Some(PgToken::Share), Some(PgToken::Update)) => {
                self.pos += 2;
                self.expect_kw(PgToken::Exclusive)?;
                return Ok(SHARE_UPDATE_EXCLUSIVE);
            }
            (Some(PgToken::Share), Some(PgToken::Row)) => {
                self.pos += 2;
                self.expect_kw(PgToken::Exclusive)?;
                return Ok(SHARE_ROW_EXCLUSIVE);
            }
            (Some(PgToken::Share), _) => (SHARE, 1),
            (Some(PgToken::Exclusive), _) => (EXCLUSIVE, 1),
            (Some(PgToken::Access | PgToken::Row), _) => return Err(self.syntax(self.peek_nth(1))),
            _ => return Err(self.syntax(self.peek())),
        };
        self.pos += len;
        Ok(mode)
    }

    /// `TruncateStmt: TRUNCATE opt_table relation_expr_list
    /// opt_restart_seqs opt_drop_behavior` (gram.y 7025): `restart_seqs`
    /// only for `RESTART IDENTITY`. `RESTART` and `CONTINUE` are unreserved
    /// keywords, so names too (`TRUNCATE restart`); after the list they
    /// are the clause, which then needs `IDENTITY`.
    fn parse_truncate_stmt(&mut self) -> Result<Node> {
        self.bump();
        self.eat_keyword(PgToken::Table);
        let relations = self.parse_relation_expr_list()?;
        let restart_seqs = match keyword_id(self.peek()) {
            Some(PgToken::Restart) => {
                self.bump();
                self.expect_kw(PgToken::IdentityP)?;
                true
            }
            Some(PgToken::ContinueP) => {
                self.bump();
                self.expect_kw(PgToken::IdentityP)?;
                false
            }
            _ => false,
        };
        let behavior = self.parse_opt_drop_behavior();
        Ok(Node {
            node: Some(node::Node::TruncateStmt(TruncateStmt {
                relations,
                restart_seqs,
                behavior: behavior.into(),
            })),
        })
    }

    /// `VacuumStmt` (gram.y 11800) when `vacuum`, else `AnalyzeStmt`
    /// (gram.y 11832), both a `VacuumStmt` with `is_vacuumcmd`:
    /// - `VACUUM '(' utility_option_list ')' opt_vacuum_relation_list`,
    ///   `analyze_keyword '(' ... ')' ...`: the options as given;
    /// - `VACUUM opt_full opt_freeze opt_verbose opt_analyze
    ///   opt_vacuum_relation_list`: a flag `DefElem` per keyword, in that
    ///   fixed order (`VACUUM FREEZE FULL` is a syntax error at `FULL`:
    ///   `FULL`, `FREEZE` and `VERBOSE` are type_func_name keywords and
    ///   `ANALYZE` is reserved, so none is a relation's name);
    /// - `analyze_keyword opt_verbose opt_vacuum_relation_list`.
    ///
    /// `vacuum_relation` (gram.y 11913) is `qualified_name opt_name_list`,
    /// a `VacuumRelation` with oid 0 and the columns as `String`s.
    fn parse_vacuum_stmt(&mut self, vacuum: bool) -> Result<Node> {
        self.bump();
        let mut options = Vec::new();
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            options = self.parse_paren_utility_options()?;
        } else {
            let mut flags: Vec<(PgToken, &str)> = vec![(PgToken::Verbose, "verbose")];
            if vacuum {
                flags = vec![
                    (PgToken::Full, "full"),
                    (PgToken::Freeze, "freeze"),
                    (PgToken::Verbose, "verbose"),
                    (PgToken::Analyze, "analyze"),
                ];
            }
            for (id, name) in flags {
                let Some(t) = self.peek() else { break };
                let analyze =
                    id == PgToken::Analyze && keyword_id(Some(t)) == Some(PgToken::Analyse);
                if keyword_id(Some(t)) == Some(id) || analyze {
                    options.push(flag(name, t)?);
                    self.bump();
                }
            }
        }
        let mut rels = Vec::new();
        if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            loop {
                let relation = self.parse_qualified_name()?;
                let va_cols = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
                    self.bump();
                    let cols = self.parse_name_list()?;
                    self.expect_token(TokenKind::RParen)?;
                    cols
                } else {
                    Vec::new()
                };
                rels.push(Node {
                    node: Some(node::Node::VacuumRelation(VacuumRelation {
                        relation: Some(relation),
                        oid: 0,
                        va_cols,
                    })),
                });
                if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                    break;
                }
                self.bump();
            }
        }
        Ok(Node {
            node: Some(node::Node::VacuumStmt(VacuumStmt {
                options,
                rels,
                is_vacuumcmd: vacuum,
            })),
        })
    }

    /// `'(' utility_option_list ')'` (gram.y 11855) at the cursor, each
    /// `utility_option_elem: utility_option_name utility_option_arg` a
    /// `DefElem` at its name:
    /// - `utility_option_name`: a `NonReservedWord` (its value: `verbose`,
    ///   `"Q"`), `ANALYZE` or `ANALYSE` (`analyze`), or `FORMAT_LA`
    ///   (`format`, before `JSON`);
    /// - `utility_option_arg`: `opt_boolean_or_string` (a `String` node:
    ///   `true`, `false`, `on`, a `NonReservedWord`, a `Sconst`),
    ///   `NumericOnly` (an `Integer` or `Float` node), or nothing.
    ///
    /// After each element only `,` or `)` may follow (the oracle: `(a b
    /// c)` at `c`, `()` at `)`).
    pub(in crate::parser) fn parse_paren_utility_options(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let Some(token) = self.peek() else {
                return Err(self.syntax(None));
            };
            let location = offset_i32(token.span.start)?;
            let name = match keyword_id(Some(token)) {
                Some(PgToken::Analyze | PgToken::Analyse) => {
                    self.bump();
                    "analyze".to_owned()
                }
                Some(PgToken::FormatLa) => {
                    self.bump();
                    "format".to_owned()
                }
                _ if is_non_reserved_word(&token.kind) => self.take_name(token)?,
                _ => return Err(self.syntax(Some(token))),
            };
            let arg = self.parse_utility_option_arg()?;
            list.push(def_elem_node(make_def_elem(name, arg, location)));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `utility_option_arg` (gram.y 11884) at the cursor, or `None` when
    /// none starts there.
    fn parse_utility_option_arg(&mut self) -> Result<Option<Node>> {
        let Some(token) = self.peek() else {
            return Ok(None);
        };
        if self.at_numeric_only()
            || is_op(self.sql, Some(token), "+")
            || is_op(self.sql, Some(token), "-")
        {
            return Ok(Some(self.parse_numeric_only()?.0.into_node()));
        }
        if class(token) == Class::String {
            return Ok(Some(string_node(self.parse_sconst()?.0)));
        }
        let word = match keyword_id(Some(token)) {
            Some(PgToken::TrueP) => "true".to_owned(),
            Some(PgToken::FalseP) => "false".to_owned(),
            Some(PgToken::On) => "on".to_owned(),
            _ if is_non_reserved_word(&token.kind) => self.name_value(token)?,
            _ => return Ok(None),
        };
        self.bump();
        Ok(Some(string_node(word)))
    }

    /// `ReindexStmt` (gram.y 9189): `REINDEX opt_reindex_option_list`
    /// then `INDEX|TABLE opt_concurrently qualified_name` (`relation`),
    /// `SCHEMA opt_concurrently name` (`name`), or `SYSTEM|DATABASE
    /// opt_concurrently opt_single_name`. `CONCURRENTLY` is a `DefElem`
    /// after the options. `CONCURRENTLY` is a type_func_name keyword, so
    /// never a name.
    fn parse_reindex_stmt(&mut self) -> Result<Node> {
        self.bump();
        let mut params = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.parse_paren_utility_options()?
        } else {
            Vec::new()
        };
        let kind = match keyword_id(self.peek()) {
            Some(PgToken::Index) => ReindexObjectType::ReindexObjectIndex,
            Some(PgToken::Table) => ReindexObjectType::ReindexObjectTable,
            Some(PgToken::Schema) => ReindexObjectType::ReindexObjectSchema,
            Some(PgToken::SystemP) => ReindexObjectType::ReindexObjectSystem,
            Some(PgToken::Database) => ReindexObjectType::ReindexObjectDatabase,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        if let Some(t) = self
            .peek()
            .filter(|t| keyword_id(Some(t)) == Some(PgToken::Concurrently))
        {
            params.push(flag("concurrently", t)?);
            self.bump();
        }
        let mut stmt = ReindexStmt {
            kind: kind.into(),
            params,
            ..ReindexStmt::default()
        };
        match kind {
            ReindexObjectType::ReindexObjectIndex | ReindexObjectType::ReindexObjectTable => {
                stmt.relation = Some(self.parse_qualified_name()?);
            }
            ReindexObjectType::ReindexObjectSchema => stmt.name = self.parse_col_id()?,
            _ => {
                if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
                    stmt.name = self.parse_col_id()?;
                }
            }
        }
        Ok(Node {
            node: Some(node::Node::ReindexStmt(stmt)),
        })
    }

    /// `ClusterStmt` (gram.y 11729):
    /// - `CLUSTER '(' utility_option_list ')' [qualified_name
    ///   cluster_index_specification]`;
    /// - `CLUSTER opt_verbose [qualified_name cluster_index_specification]`;
    /// - `CLUSTER opt_verbose name ON qualified_name` (pre-8.3): the
    ///   `name` is the index.
    ///
    /// `cluster_index_specification` is `USING name` or nothing. A `ColId`
    /// with `ON` right after it is the old form's index name (no
    /// qualified_name takes an `ON` after it).
    fn parse_cluster_stmt(&mut self) -> Result<Node> {
        self.bump();
        let paren = self.peek().is_some_and(|t| t.kind == TokenKind::LParen);
        let mut params = Vec::new();
        if paren {
            params = self.parse_paren_utility_options()?;
        } else if let Some(t) = self
            .peek()
            .filter(|t| keyword_id(Some(t)) == Some(PgToken::Verbose))
        {
            params.push(flag("verbose", t)?);
            self.bump();
        }
        let mut stmt = ClusterStmt {
            params,
            ..ClusterStmt::default()
        };
        if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            let old_form = !paren
                && self
                    .peek_nth(1)
                    .is_some_and(|t| keyword_id(Some(t)) == Some(PgToken::On));
            if old_form {
                stmt.indexname = self.parse_col_id()?;
                self.bump();
                stmt.relation = Some(self.parse_qualified_name()?);
            } else {
                stmt.relation = Some(self.parse_qualified_name()?);
                if self.eat_keyword(PgToken::Using) {
                    stmt.indexname = self.parse_col_id()?;
                }
            }
        }
        Ok(Node {
            node: Some(node::Node::ClusterStmt(stmt)),
        })
    }
}
