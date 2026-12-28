//! Utility statements (M4a): `SET`, `RESET`, `SHOW`, `DISCARD`, the
//! transaction statements (`BEGIN`, `START TRANSACTION`, `COMMIT`, `END`,
//! `ROLLBACK`, `ABORT`, `SAVEPOINT`, `RELEASE`, `PREPARE TRANSACTION`,
//! `COMMIT PREPARED`, `ROLLBACK PREPARED`), `LISTEN`, `NOTIFY`,
//! `UNLISTEN`, `LOAD`, `CHECKPOINT`, `DO`, `CALL`, `TRUNCATE`, `LOCK`,
//! `VACUUM`, `ANALYZE`, `COMMENT ON`, `DEALLOCATE`, `CLOSE`, `FETCH`,
//! `MOVE`, `REINDEX`, `CLUSTER`, `ALTER SYSTEM`, `EXPLAIN`, `PREPARE`,
//! `EXECUTE`, and `DECLARE CURSOR`.
//!
//! Built (M4a-0): `DISCARD` (gram.y 2033), `RESET` (gram.y 1890) and the
//! generic `SET` (gram.y 1617, parser/ddl/set.rs). Built (M4a-1): every
//! special form of `set_rest` ([`Parser::parse_set_special`]), `SET
//! CONSTRAINTS`, `SHOW`, `ALTER SYSTEM` (this file); the transaction
//! statements (utility_txn.rs); `LOCK`, `TRUNCATE`, `VACUUM`, `ANALYZE`,
//! `REINDEX`, `CLUSTER` (utility_maint.rs); `LISTEN`, `UNLISTEN`,
//! `NOTIFY`, `LOAD`, `CHECKPOINT`, `DO`, `CALL`, `DEALLOCATE`, `CLOSE`,
//! `FETCH`, `MOVE` (utility_misc.rs); and `COMMENT ON` (utility_comment.rs)
//! except `AGGREGATE` and `OPERATOR`, which are Unsupported.

#[path = "utility_comment.rs"]
mod comment;
#[path = "utility_cursor.rs"]
mod cursor;
#[path = "utility_maint.rs"]
mod maint;
#[path = "utility_misc.rs"]
mod misc;
#[path = "utility_txn.rs"]
mod txn;

use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::parser::ddl::common::{int_const, is_op, keyword_id, string_node};
use crate::parser::ddl::set::{follows_var_name_at, string_const, variable_set, variable_set_node};
use crate::parser::expr::{class, Class};
use crate::parser::names::is_col_id;
use crate::parser::{is_keyword, offset_i32, Parser};
use crate::protobuf::{
    node, AlterSystemStmt, ConstraintsSetStmt, DiscardMode, DiscardStmt, Node, ParamRef,
    Token as PgToken, TypeCast, TypeName, VariableSetKind, VariableSetStmt, VariableShowStmt,
};

/// `INTERVAL_MASK(HOUR)` and `INTERVAL_MASK(MINUTE)` (PostgreSQL's
/// `datetime.h`: `HOUR` 10, `MINUTE` 11), the only `opt_interval` fields a
/// time zone interval may have (gram.y 1856).
const HOUR: i32 = 1 << 10;
const MINUTE: i32 = 1 << 11;

/// `INTERVAL_FULL_RANGE` (`0x7FFF`), the range typmod of `INTERVAL(p)`.
const INTERVAL_FULL_RANGE: i32 = 0x7FFF;

/// The message of the `zone_value` action's error (gram.y 1858).
const ZONE_INTERVAL: &str = "time zone interval must be HOUR or HOUR TO MINUTE";

/// A `ParamRef` node (libpg_query's patch 01 `makeParamRef`).
fn param_ref(number: i32, location: i32) -> Node {
    Node {
        node: Some(node::Node::ParamRef(ParamRef { number, location })),
    }
}

/// Whether `token` is a `$n` (`PARAM`), and its number.
fn param_number(token: Option<&Token>) -> Option<i32> {
    match token?.kind {
        TokenKind::Param(number) => Some(number),
        _ => None,
    }
}

impl<'a> Parser<'a> {
    /// A utility statement at the cursor (its first token): the entry the
    /// router calls (parser/ddl/mod.rs).
    #[inline(never)]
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
            Some(PgToken::Show) => self.parse_variable_show_stmt(),
            Some(PgToken::Alter) => self.parse_alter_system_stmt(),
            Some(PgToken::Explain) => self.parse_explain_stmt(),
            Some(PgToken::Declare) => self.parse_declare_cursor_stmt(),
            Some(PgToken::Execute) => self.parse_execute_stmt(),
            Some(PgToken::Prepare)
                if keyword_id(self.peek_nth(1)) != Some(PgToken::Transaction)
                    || self.peek_nth(2).is_some_and(|t| {
                        t.kind == TokenKind::LParen || is_keyword(t, PgToken::As)
                    }) =>
            {
                self.parse_prepare_stmt()
            }
            Some(
                PgToken::BeginP
                | PgToken::Start
                | PgToken::Commit
                | PgToken::EndP
                | PgToken::Rollback
                | PgToken::AbortP
                | PgToken::Savepoint
                | PgToken::Release
                | PgToken::Prepare,
            ) => self.parse_transaction_stmt(),
            Some(
                PgToken::Truncate
                | PgToken::LockP
                | PgToken::Vacuum
                | PgToken::Analyze
                | PgToken::Analyse
                | PgToken::Reindex
                | PgToken::Cluster,
            ) => self.parse_maintenance_stmt(),
            Some(
                PgToken::Listen
                | PgToken::Unlisten
                | PgToken::Notify
                | PgToken::Load
                | PgToken::Checkpoint
                | PgToken::Do
                | PgToken::Call
                | PgToken::Deallocate
                | PgToken::Close
                | PgToken::Fetch
                | PgToken::Move,
            ) => self.parse_misc_utility_stmt(),
            Some(PgToken::Comment) => self.parse_comment_stmt(),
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
    /// set_rest` (gram.y 1617), `is_local` only for `LOCAL`; and
    /// `ConstraintsSetStmt: SET CONSTRAINTS ...` (gram.y 1992).
    ///
    /// `LOCAL` and `SESSION` are unreserved keywords, so also variable
    /// names: before `TO`, `=`, `.` or `FROM` each is the `var_name`
    /// (the oracle: `SET local TO 1` sets `local`, not locally; `SET LOCAL
    /// LOCAL TO 1` sets `local` locally). `SESSION` before `AUTHORIZATION`,
    /// or before `CHARACTERISTICS AS`, starts a special form of `set_rest`
    /// ([`Parser::at_session_special`]); before `CHARACTERISTICS` and any
    /// other token it is the prefix, so `SET SESSION characteristics TO
    /// 'x'` sets the variable `characteristics` (the oracle).
    /// `CONSTRAINTS` is one too: before those tokens it is the variable
    /// `constraints` (`SET constraints TO 1`), else `SET CONSTRAINTS` (only
    /// right after `SET`: the oracle rejects `SET LOCAL CONSTRAINTS ALL
    /// DEFERRED` at `ALL`).
    fn parse_variable_set_stmt(&mut self) -> Result<Node> {
        self.bump();
        let next_is_name = |p: &Self| follows_var_name_at(p, 1);
        if self.at_keyword(PgToken::Constraints) && !next_is_name(self) {
            return self.parse_constraints_set_stmt();
        }
        let mut is_local = false;
        match keyword_id(self.peek()) {
            Some(PgToken::Local) if !next_is_name(self) => {
                self.bump();
                is_local = true;
            }
            Some(PgToken::Session) if !next_is_name(self) && !self.at_session_special() => {
                self.bump();
            }
            _ => {}
        }
        let mut stmt = self.parse_set_rest(false)?;
        stmt.is_local = is_local;
        self.finish_stmt()?;
        Ok(variable_set_node(stmt))
    }

    /// Whether the `SESSION` at the cursor starts a special form of
    /// `set_rest` rather than `SET SESSION set_rest`'s prefix: LALR(1)
    /// shifts `SESSION` either way, and after `SET SESSION` reads
    /// `AUTHORIZATION` (a reserved `type_func_name_keyword`, never a
    /// `var_name`) as `SESSION AUTHORIZATION`, but `CHARACTERISTICS` (an
    /// unreserved keyword, a `var_name`) as `SESSION CHARACTERISTICS AS
    /// TRANSACTION` only with `AS` after it; before `TO`, `=`, `.` or
    /// `FROM` it is the variable (the oracle: `SET SESSION characteristics
    /// TO 'x'`, `SET SESSION characteristics.a = 1`).
    fn at_session_special(&self) -> bool {
        match keyword_id(self.peek_nth(1)) {
            Some(PgToken::Authorization) => true,
            Some(PgToken::Characteristics) => keyword_id(self.peek_nth(2)) == Some(PgToken::As),
            _ => false,
        }
    }

    /// `ConstraintsSetStmt: SET CONSTRAINTS constraints_set_list
    /// constraints_set_mode` (gram.y 1992), the cursor at `CONSTRAINTS`:
    /// `constraints_set_list` is `ALL` (no constraints) or a
    /// `qualified_name_list` (`RangeVar`s); `constraints_set_mode` is
    /// `DEFERRED` (`deferred` true) or `IMMEDIATE`.
    fn parse_constraints_set_stmt(&mut self) -> Result<Node> {
        self.bump();
        let constraints = if self.eat_keyword(PgToken::All) {
            Vec::new()
        } else {
            self.parse_qualified_name_list()?
        };
        let deferred = match keyword_id(self.peek()) {
            Some(PgToken::Deferred) => true,
            Some(PgToken::Immediate) => false,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::ConstraintsSetStmt(ConstraintsSetStmt {
                constraints,
                deferred,
            })),
        })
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
    /// (gram.y 1641 to 1797, and libpg_query's patch 01 `PARAM` forms),
    /// each a `VariableSetStmt`, not local (`is_local` is the caller's):
    /// - `TRANSACTION transaction_mode_list`: `VAR_SET_MULTI`
    ///   `TRANSACTION`, the modes' `DefElem`s (utility_txn.rs);
    /// - `SESSION CHARACTERISTICS AS TRANSACTION transaction_mode_list`:
    ///   `VAR_SET_MULTI` `SESSION CHARACTERISTICS`. These two are
    ///   `set_rest` only: when `more_only`, the oracle rejects the token
    ///   after `TRANSACTION` or `SESSION` (`CREATE FUNCTION ... SET
    ///   TRANSACTION READ ONLY` at `READ`);
    /// - `TRANSACTION SNAPSHOT Sconst`: `VAR_SET_MULTI` `TRANSACTION
    ///   SNAPSHOT`, the string;
    /// - `TIME ZONE zone_value`: `timezone` ([`Parser::parse_zone_value`]);
    /// - `CATALOG_P Sconst`: the action's error at the string ("current
    ///   database cannot be changed");
    /// - `SCHEMA Sconst | SCHEMA PARAM`: `search_path`;
    /// - `NAMES opt_encoding`: `client_encoding`, a `Sconst`, or
    ///   `VAR_SET_DEFAULT` for `DEFAULT` or nothing;
    /// - `ROLE NonReservedWord_or_Sconst | ROLE PARAM`: `role`;
    /// - `SESSION AUTHORIZATION NonReservedWord_or_Sconst | PARAM |
    ///   DEFAULT`: `session_authorization` (`VAR_SET_DEFAULT` for
    ///   `DEFAULT`);
    /// - `XML_P OPTION document_or_content`: `xmloption`, `DOCUMENT` or
    ///   `CONTENT`.
    ///
    /// Each value is a string `A_Const` (`makeStringConst`) or a
    /// `ParamRef` at its own token. A role name is not a `RoleSpec` here:
    /// `none`, `public`, `int` and `authorization` are names (the oracle),
    /// a reserved keyword (`current_user`, `DEFAULT` after `ROLE`) is a
    /// syntax error.
    pub(in crate::parser) fn parse_set_special(
        &mut self,
        more_only: bool,
    ) -> Result<VariableSetStmt> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let second = keyword_id(self.peek_nth(1));
        let set_value = |name: &str, value: Node| {
            variable_set(VariableSetKind::VarSetValue, name.into(), vec![value])
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Transaction) if second == Some(PgToken::Snapshot) => {
                self.pos += 2;
                let (snapshot, at) = self.parse_sconst()?;
                Ok(variable_set(
                    VariableSetKind::VarSetMulti,
                    "TRANSACTION SNAPSHOT".into(),
                    vec![string_const(snapshot, at)],
                ))
            }
            Some(PgToken::Transaction) if !more_only => {
                self.bump();
                let modes = self.parse_transaction_mode_list()?;
                Ok(variable_set(
                    VariableSetKind::VarSetMulti,
                    "TRANSACTION".into(),
                    modes,
                ))
            }
            Some(PgToken::Session) if second == Some(PgToken::Characteristics) && !more_only => {
                self.pos += 2;
                self.expect_kw(PgToken::As)?;
                self.expect_kw(PgToken::Transaction)?;
                let modes = self.parse_transaction_mode_list()?;
                Ok(variable_set(
                    VariableSetKind::VarSetMulti,
                    "SESSION CHARACTERISTICS".into(),
                    modes,
                ))
            }
            Some(PgToken::Session) if second == Some(PgToken::Authorization) => {
                self.pos += 2;
                if self.eat_keyword(PgToken::Default) {
                    return Ok(variable_set(
                        VariableSetKind::VarSetDefault,
                        "session_authorization".into(),
                        Vec::new(),
                    ));
                }
                let value = self.parse_name_or_sconst_or_param()?;
                Ok(set_value("session_authorization", value))
            }
            Some(PgToken::Time) if second == Some(PgToken::Zone) => {
                self.pos += 2;
                Ok(match self.parse_zone_value()? {
                    Some(value) => set_value("timezone", value),
                    None => variable_set(
                        VariableSetKind::VarSetDefault,
                        "timezone".into(),
                        Vec::new(),
                    ),
                })
            }
            Some(PgToken::CatalogP) => {
                self.bump();
                let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
                self.parse_sconst()?;
                Err(Error::Syntax {
                    message: "current database cannot be changed".into(),
                    offset,
                })
            }
            Some(PgToken::Schema) => {
                self.bump();
                let value = self.parse_sconst_or_param()?;
                Ok(set_value("search_path", value))
            }
            Some(PgToken::Names) => {
                self.bump();
                if let Some(t) = self.peek().filter(|t| class(t) == Class::String) {
                    let at = offset_i32(t.span.start)?;
                    let (encoding, _) = self.parse_sconst()?;
                    return Ok(set_value("client_encoding", string_const(encoding, at)));
                }
                self.eat_keyword(PgToken::Default);
                Ok(variable_set(
                    VariableSetKind::VarSetDefault,
                    "client_encoding".into(),
                    Vec::new(),
                ))
            }
            Some(PgToken::Role) => {
                self.bump();
                let value = self.parse_name_or_sconst_or_param()?;
                Ok(set_value("role", value))
            }
            Some(PgToken::XmlP) if second == Some(PgToken::Option) => {
                self.pos += 2;
                let at = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
                let option = match keyword_id(self.peek()) {
                    Some(PgToken::DocumentP) => "DOCUMENT",
                    Some(PgToken::ContentP) => "CONTENT",
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                Ok(set_value("xmloption", string_const(option.into(), at)))
            }
            // `TRANSACTION`, `SESSION`, `TIME` or `XML` with no second
            // keyword of a special form after it (and not a `var_name`
            // before `TO`, `=`, `.` or `FROM`): the oracle rejects the
            // token after it.
            _ => Err(self.syntax(self.peek_nth(1))),
        }
    }

    /// `NonReservedWord_or_Sconst` (gram.y 1885) or patch 01's `PARAM` at
    /// the cursor: a string `A_Const` of its value, or a `ParamRef`, at
    /// the token (`SET ROLE`, `SET SESSION AUTHORIZATION`).
    fn parse_name_or_sconst_or_param(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let at = offset_i32(token.span.start)?;
        if let Some(number) = param_number(Some(token)) {
            self.bump();
            return Ok(param_ref(number, at));
        }
        let value = self.parse_non_reserved_word_or_sconst()?;
        Ok(string_const(value, at))
    }

    /// `Sconst` or patch 01's `PARAM` at the cursor (`SET SCHEMA`).
    fn parse_sconst_or_param(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let at = offset_i32(token.span.start)?;
        if let Some(number) = param_number(Some(token)) {
            self.bump();
            return Ok(param_ref(number, at));
        }
        let (value, _) = self.parse_sconst()?;
        Ok(string_const(value, at))
    }

    /// `zone_value` (gram.y 1840, with patch 01's `PARAM`) at the cursor;
    /// `None` for `DEFAULT` and `LOCAL` (the caller's `VAR_SET_DEFAULT`):
    /// - `Sconst`, `IDENT`: a string `A_Const` of its value. Only an
    ///   `IDENT`: no keyword is a zone name (`SET TIME ZONE int` is a
    ///   syntax error), but a quoted name is (`"UTC"`);
    /// - `PARAM`: a `ParamRef`;
    /// - `NumericOnly`: an `A_Const` with `ival` or `fval` at its first
    ///   token;
    /// - `ConstInterval Sconst opt_interval` and `ConstInterval '(' Iconst
    ///   ')' Sconst`: [`Parser::parse_zone_interval`].
    fn parse_zone_value(&mut self) -> Result<Option<Node>> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let at = offset_i32(token.span.start)?;
        if let Some(number) = param_number(Some(token)) {
            self.bump();
            return Ok(Some(param_ref(number, at)));
        }
        match class(token) {
            Class::String => return Ok(Some(string_const(self.parse_sconst()?.0, at))),
            Class::Name => return Ok(Some(string_const(self.take_name(token)?, at))),
            _ => {}
        }
        if self.at_numeric_only()
            || is_op(self.sql, Some(token), "+")
            || is_op(self.sql, Some(token), "-")
        {
            let (value, location) = self.parse_numeric_only()?;
            return Ok(Some(value.into_a_const(location)));
        }
        match keyword_id(Some(token)) {
            Some(PgToken::Default | PgToken::Local) => {
                self.bump();
                Ok(None)
            }
            Some(PgToken::Interval) => {
                self.bump();
                self.parse_zone_interval(at).map(Some)
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// A `zone_value` after `INTERVAL` (at `type_at`): `makeStringConstCast`,
    /// a `TypeCast` at -1 of the string `A_Const` (at the string) to
    /// `pg_catalog.interval` (at `INTERVAL`) with the typmods:
    /// - `'(' Iconst ')' Sconst`: `INTERVAL_FULL_RANGE` (location -1) and
    ///   the precision at its `Iconst`;
    /// - `Sconst opt_interval`: the `opt_interval` fields' mask at its
    ///   first field ([`Parser::parse_zone_interval_fields`]), or none.
    ///
    /// A `PARAM` after `INTERVAL` is no `zone_value` (only `AexprConst`
    /// takes `INTERVAL $1`): a syntax error at it.
    fn parse_zone_interval(&mut self, type_at: i32) -> Result<Node> {
        let typmods = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.bump();
            let (precision, precision_at) = self.parse_iconst_value()?;
            self.expect_token(TokenKind::RParen)?;
            vec![
                int_const(INTERVAL_FULL_RANGE, -1),
                int_const(precision, precision_at),
            ]
        } else {
            Vec::new()
        };
        let (value, value_at) = self.parse_sconst()?;
        let typmods = if typmods.is_empty() {
            self.parse_zone_interval_fields()?
        } else {
            typmods
        };
        let type_name = TypeName {
            names: vec![
                string_node("pg_catalog".into()),
                string_node("interval".into()),
            ],
            typmods,
            typemod: -1,
            location: type_at,
            ..TypeName::default()
        };
        Ok(Node {
            node: Some(node::Node::TypeCast(Box::new(TypeCast {
                arg: Some(Box::new(string_const(value, value_at))),
                type_name: Some(type_name),
                location: -1,
            }))),
        })
    }

    /// `opt_interval` (gram.y 14476) after a time zone's interval string,
    /// with the `zone_value` action's check (gram.y 1856): the typmod is
    /// the mask of the fields at the first one, and only `HOUR`, `MINUTE`
    /// and `HOUR TO MINUTE` pass it. Any other well-formed `opt_interval`
    /// (`DAY`, `SECOND(3)`, `HOUR TO SECOND`) is the action's error at its
    /// first field; a malformed range is a syntax error at the token after
    /// `TO` (`HOUR TO DAY` at `DAY`, `HOUR TO` at the end). No field: no
    /// typmods. (parser/typename.rs has `parse_opt_interval`, private to
    /// that module.)
    fn parse_zone_interval_fields(&mut self) -> Result<Vec<Node>> {
        let Some(first) = self.peek() else {
            return Ok(Vec::new());
        };
        let field = keyword_id(Some(first));
        if !matches!(
            field,
            Some(
                PgToken::YearP
                    | PgToken::MonthP
                    | PgToken::DayP
                    | PgToken::HourP
                    | PgToken::MinuteP
                    | PgToken::SecondP
            )
        ) {
            return Ok(Vec::new());
        }
        let at = offset_i32(first.span.start)?;
        self.bump();
        let mut mask = match field {
            Some(PgToken::HourP) => Some(HOUR),
            Some(PgToken::MinuteP) => Some(MINUTE),
            _ => None,
        };
        let ranges: &[PgToken] = match field {
            Some(PgToken::YearP) => &[PgToken::MonthP],
            Some(PgToken::DayP) => &[PgToken::HourP, PgToken::MinuteP, PgToken::SecondP],
            Some(PgToken::HourP) => &[PgToken::MinuteP, PgToken::SecondP],
            Some(PgToken::MinuteP) => &[PgToken::SecondP],
            _ => &[],
        };
        if !ranges.is_empty() && self.at_keyword(PgToken::To) {
            self.bump();
            let to = keyword_id(self.peek()).filter(|id| ranges.contains(id));
            if to.is_none() {
                return Err(self.syntax(self.peek()));
            }
            self.bump();
            mask = (field == Some(PgToken::HourP) && to == Some(PgToken::MinuteP))
                .then_some(HOUR | MINUTE);
        }
        match mask {
            Some(mask) => Ok(vec![int_const(mask, at)]),
            None => Err(Error::Syntax {
                message: ZONE_INTERVAL.into(),
                offset: first.span.start,
            }),
        }
    }

    /// `VariableShowStmt` (gram.y 1953): `SHOW var_name`, `SHOW TIME ZONE`
    /// (`timezone`), `SHOW TRANSACTION ISOLATION LEVEL`
    /// (`transaction_isolation`), `SHOW SESSION AUTHORIZATION`
    /// (`session_authorization`) or `SHOW ALL` (`all`). The keyword pairs
    /// win only with their second keyword after them: `SHOW time`, `SHOW
    /// transaction` and `SHOW session` are `var_name`s; `SHOW transaction
    /// isolation` needs `LEVEL` (the oracle).
    fn parse_variable_show_stmt(&mut self) -> Result<Node> {
        self.bump();
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let name = match (first, second) {
            (Some(PgToken::Time), Some(PgToken::Zone)) => {
                self.pos += 2;
                "timezone".to_owned()
            }
            (Some(PgToken::Transaction), Some(PgToken::Isolation)) => {
                self.pos += 2;
                self.expect_kw(PgToken::Level)?;
                "transaction_isolation".to_owned()
            }
            (Some(PgToken::Session), Some(PgToken::Authorization)) => {
                self.pos += 2;
                "session_authorization".to_owned()
            }
            (Some(PgToken::All), _) => {
                self.bump();
                "all".to_owned()
            }
            _ => self.parse_var_name()?,
        };
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::VariableShowStmt(VariableShowStmt { name })),
        })
    }

    /// `AlterSystemStmt` (gram.y 11485): `ALTER SYSTEM_P SET generic_set`
    /// or `ALTER SYSTEM_P RESET generic_reset`, the cursor at `ALTER`.
    /// Only the generic forms: `generic_set` (gram.y 1663) is `var_name
    /// TO|'=' var_list|DEFAULT`, so no `FROM CURRENT` and no special form
    /// (the oracle: `ALTER SYSTEM SET a FROM CURRENT` at `FROM`, `ALTER
    /// SYSTEM SET TIME ZONE 'x'` at `ZONE`); `generic_reset` (gram.y 1922)
    /// is `var_name` (`VAR_RESET`) or `ALL` (`VAR_RESET_ALL`), so `RESET
    /// TIME ZONE` is a syntax error at `ZONE`.
    fn parse_alter_system_stmt(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::SystemP)?;
        let setstmt = match keyword_id(self.peek()) {
            Some(PgToken::Set) => {
                self.bump();
                let name = self.parse_var_name()?;
                match self.peek() {
                    Some(t) if is_keyword(t, PgToken::To) || is_op(self.sql, Some(t), "=") => {
                        self.bump();
                    }
                    t => return Err(self.syntax(t)),
                }
                if self.eat_keyword(PgToken::Default) {
                    variable_set(VariableSetKind::VarSetDefault, name, Vec::new())
                } else {
                    let args = self.parse_var_list()?;
                    variable_set(VariableSetKind::VarSetValue, name, args)
                }
            }
            Some(PgToken::Reset) => {
                self.bump();
                if self.eat_keyword(PgToken::All) {
                    variable_set(VariableSetKind::VarResetAll, String::new(), Vec::new())
                } else {
                    let name = self.parse_var_name()?;
                    variable_set(VariableSetKind::VarReset, name, Vec::new())
                }
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::AlterSystemStmt(AlterSystemStmt {
                setstmt: Some(setstmt),
            })),
        })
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

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::parse;

    /// The thread stack of the depth tests (parser/mod.rs): 256 KiB.
    const SMALL_STACK: usize = 256 * 1024;

    fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(f)
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked")
    }

    /// The deepest nesting a utility statement can reach is an expression
    /// or a type modifier: a `CALL` argument, a `COMMENT ON TYPE`, `CAST`
    /// or `TRANSFORM` type's modifier, a `COMMENT ON FUNCTION` argument
    /// type's modifier. Each fails closed on a 256 KiB thread in a debug
    /// build: Ok well inside `max_depth`, Ok or RecursionLimit at it,
    /// RecursionLimit far past it, never a stack overflow.
    #[test]
    fn deep_nesting_in_utility_statements_fails_closed_on_a_small_stack() {
        let nest = |depth: usize| format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        for depth in [100, 255, 256, 257, 100_000] {
            let cases = [
                format!("CALL p({})", nest(depth)),
                format!("CALL p(a => {}, 2)", nest(depth)),
                format!("COMMENT ON TYPE t({}) IS 'x'", nest(depth)),
                format!("COMMENT ON CAST (t({}) AS int) IS 'x'", nest(depth)),
                format!("COMMENT ON FUNCTION f(t({})) IS 'x'", nest(depth)),
                format!(
                    "COMMENT ON TRANSFORM FOR t({}) LANGUAGE l IS 'x'",
                    nest(depth)
                ),
            ];
            for sql in cases {
                let result = on_small_stack(move || parse(&sql).map(|_| ()));
                match (depth, &result) {
                    (100, Ok(())) => {}
                    (255..=257, Ok(()) | Err(Error::RecursionLimit { limit: 256, .. })) => {}
                    (100_000, Err(Error::RecursionLimit { limit: 256, .. })) => {}
                    _ => panic!("depth {depth}: {result:?}"),
                }
            }
        }
    }

    /// `parse_set_rest(more_only)` as a function's `SET` calls it
    /// (`set_rest_more`): `TRANSACTION SNAPSHOT` and the other special
    /// forms are taken, a `TRANSACTION` mode list and `SESSION
    /// CHARACTERISTICS` are syntax errors at the token after the first
    /// keyword (the oracle: `CREATE FUNCTION f() RETURNS int LANGUAGE sql
    /// SET TRANSACTION READ ONLY AS 'x'` at `READ`, `SET SESSION
    /// CHARACTERISTICS ...` at `CHARACTERISTICS`; `SET TRANSACTION SNAPSHOT
    /// 'a'` is the oracle's `TRANSACTION SNAPSHOT`). Without `more_only`
    /// (`ALTER ROLE r SET ...`) both forms are taken.
    #[test]
    fn set_rest_more_rejects_the_set_rest_only_forms() {
        use crate::parser::{base_tokens, Parser};
        use crate::protobuf::VariableSetKind;
        let run = |sql: &str, more_only: bool| {
            let base = base_tokens(sql).expect("the test SQL lexes");
            let mut parser = Parser {
                sql,
                tokens: &base.tokens,
                unicode: &base.unicode,
                pos: 2,
                depth: 0,
                max_depth: 256,
                height: 0,
                subquery: None,
                c_expr_at: None,
                json_query: None,
                insert_source: None,
                query_with_suffix: None,
                assignment_copies: 0,
                last_operand: (usize::MAX, usize::MAX),
                last_cast: usize::MAX,
                windowless: None,
            };
            parser
                .parse_set_rest(more_only)
                .map(|stmt| (stmt.kind(), stmt.name, parser.peek().is_none()))
        };
        let multi = |name: &str| Ok((VariableSetKind::VarSetMulti, name.to_owned(), true));
        assert_eq!(
            run("x SET TRANSACTION SNAPSHOT 'a'", true),
            multi("TRANSACTION SNAPSHOT")
        );
        assert_eq!(
            run("x SET TIME ZONE 'UTC'", true),
            Ok((VariableSetKind::VarSetValue, "timezone".to_owned(), true))
        );
        for (sql, offset) in [
            ("x SET TRANSACTION READ ONLY", 18),
            ("x SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY", 14),
        ] {
            assert!(
                matches!(run(sql, true), Err(Error::Syntax { offset: o, .. }) if o == offset),
                "{sql:?}: {:?}",
                run(sql, true)
            );
        }
        assert_eq!(
            run("x SET TRANSACTION READ ONLY", false),
            multi("TRANSACTION")
        );
        assert_eq!(
            run(
                "x SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY",
                false
            ),
            multi("SESSION CHARACTERISTICS")
        );
    }

    /// The lists in utility statements are loops, not recursion: 10,000
    /// elements parse on a small stack (a recursion that deep would need
    /// more than its 26 bytes a level). Kept small: a debug parse of
    /// 100,000 slowed the timing tests that run beside it.
    #[test]
    fn long_utility_lists_parse_on_a_small_stack() {
        let n = 10_000;
        let cases = [
            format!("TRUNCATE {}a", "a, ".repeat(n)),
            format!("LOCK {}a", "a, ".repeat(n)),
            format!("VACUUM {}a", "a (x, y), ".repeat(n)),
            format!("BEGIN {}READ ONLY", "READ ONLY, DEFERRABLE ".repeat(n)),
            format!("VACUUM ({}verbose) a", "verbose, ".repeat(n)),
            format!("DO {}'x'", "'x' LANGUAGE l ".repeat(n)),
            format!("SET CONSTRAINTS {}a DEFERRED", "a, ".repeat(n)),
        ];
        for sql in cases {
            let head: String = sql.chars().take(20).collect();
            let result = on_small_stack(move || parse(&sql).map(|r| r.protobuf.stmts.len()));
            assert_eq!(result, Ok(1), "{head}");
        }
    }
}
