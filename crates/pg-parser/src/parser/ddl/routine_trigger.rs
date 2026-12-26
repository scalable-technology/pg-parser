//! `CREATE [OR REPLACE] [CONSTRAINT] TRIGGER` (`CreateTrigStmt`, gram.y
//! 5900 to 6143).
//!
//! The trees are the oracle's (`pg-parser-oracle dump-ast`): `timing` is
//! `TRIGGER_TYPE_BEFORE` (2), `TRIGGER_TYPE_AFTER` (0) or
//! `TRIGGER_TYPE_INSTEAD` (64); `events` ORs `TRIGGER_TYPE_INSERT` (4),
//! `DELETE` (8), `UPDATE` (16) and `TRUNCATE` (32) (`CREATE TRIGGER t
//! INSTEAD OF DELETE OR UPDATE OF a OR INSERT OR TRUNCATE ...` is 60);
//! `row` is `FOR [EACH] ROW`; each argument is a `String`.
//!
//! The action code of gram.y rejects more than its rules: a repeated
//! event ("duplicate trigger events specified"), `OR REPLACE` with
//! `CONSTRAINT` ("CREATE OR REPLACE CONSTRAINT TRIGGER is not supported"),
//! and in a constraint trigger's `ConstraintAttributeSpec` `NOT DEFERRABLE`
//! with `INITIALLY DEFERRED`, `DEFERRABLE` with `NOT DEFERRABLE`,
//! `INITIALLY IMMEDIATE` with `INITIALLY DEFERRED`, `NOT VALID` and `NO
//! INHERIT` (`processCASbits`, gram.y 19273). Each is the oracle's error,
//! so a syntax error here; nothing after it can make the statement valid.

use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::parser::ddl::common::{keyword_id, string_node};
use crate::parser::expr::{class, Class};
use crate::parser::names::is_col_label;
use crate::parser::{internal, Parser};
use crate::protobuf::{node, CreateTrigStmt, Node, Token as PgToken, TriggerTransition};
use crate::values::numbers::{self, ConstValue};

/// `TRIGGER_TYPE_BEFORE`, `_INSTEAD` (trigger.h); `_AFTER` is 0.
const TRIGGER_TYPE_BEFORE: i32 = 1 << 1;
const TRIGGER_TYPE_INSTEAD: i32 = 1 << 6;
/// `TRIGGER_TYPE_INSERT`, `_DELETE`, `_UPDATE`, `_TRUNCATE` (trigger.h).
const TRIGGER_TYPE_INSERT: i32 = 1 << 2;
const TRIGGER_TYPE_DELETE: i32 = 1 << 3;
const TRIGGER_TYPE_UPDATE: i32 = 1 << 4;
const TRIGGER_TYPE_TRUNCATE: i32 = 1 << 5;

/// The `CAS_*` bits of a `ConstraintAttributeElem` (gram.y).
const CAS_NOT_DEFERRABLE: u8 = 1 << 0;
const CAS_DEFERRABLE: u8 = 1 << 1;
const CAS_INITIALLY_IMMEDIATE: u8 = 1 << 2;
const CAS_INITIALLY_DEFERRED: u8 = 1 << 3;
const CAS_NOT_VALID: u8 = 1 << 4;
const CAS_NO_INHERIT: u8 = 1 << 5;

/// An action-code error of gram.y at byte `offset`.
fn action_error(message: &str, offset: usize) -> Error {
    Error::Syntax {
        message: message.into(),
        offset,
    }
}

impl<'a> Parser<'a> {
    /// `CreateTrigStmt` (gram.y 5900) with the cursor at `TRIGGER` or
    /// `CONSTRAINT` (`first` is `CREATE`, `replace` `opt_or_replace`):
    ///
    /// `TRIGGER name TriggerActionTime TriggerEvents ON qualified_name
    /// TriggerReferencing TriggerForSpec TriggerWhen EXECUTE
    /// FUNCTION_or_PROCEDURE func_name '(' TriggerFuncArgs ')'`, or
    /// `CONSTRAINT TRIGGER name AFTER TriggerEvents ON qualified_name
    /// OptConstrFromTable ConstraintAttributeSpec FOR EACH ROW TriggerWhen
    /// EXECUTE ...` (`isconstraint`, `row`, `AFTER` only; no
    /// `REFERENCING`). The oracle: `CREATE CONSTRAINT TRIGGER t BEFORE`
    /// at `BEFORE`, `... FOR ROW` at `ROW`, `... FOR EACH STATEMENT` at
    /// `STATEMENT`; `CREATE TRIGGER t ... DEFERRABLE` and `... FROM u` at
    /// that keyword; `WHEN` before `FOR` at the `FOR`.
    pub(super) fn parse_create_trigger(&mut self, first: &Token, replace: bool) -> Result<Node> {
        let isconstraint = self.eat_keyword(PgToken::Constraint);
        self.expect_kw(PgToken::Trigger)?;
        if isconstraint && replace {
            return Err(action_error(
                "CREATE OR REPLACE CONSTRAINT TRIGGER is not supported",
                first.span.start,
            ));
        }
        let trigname = self.parse_col_id()?;
        let timing = if isconstraint {
            self.expect_kw(PgToken::After)?;
            0
        } else {
            self.parse_trigger_action_time()?
        };
        let (events, columns) = self.parse_trigger_events()?;
        self.expect_kw(PgToken::On)?;
        let relation = self.parse_qualified_name()?;
        let mut stmt = CreateTrigStmt {
            replace,
            isconstraint,
            trigname,
            relation: Some(relation),
            timing,
            events,
            columns,
            ..CreateTrigStmt::default()
        };
        if isconstraint {
            if self.eat_keyword(PgToken::From) {
                stmt.constrrel = Some(self.parse_qualified_name()?);
            }
            (stmt.deferrable, stmt.initdeferred) = self.parse_constraint_attribute_spec()?;
            self.expect_kw(PgToken::For)?;
            self.expect_kw(PgToken::Each)?;
            self.expect_kw(PgToken::Row)?;
            stmt.row = true;
        } else {
            if self.eat_keyword(PgToken::Referencing) {
                stmt.transition_rels = self.parse_trigger_transitions()?;
            }
            stmt.row = self.parse_trigger_for_spec()?;
        }
        if self.eat_keyword(PgToken::When) {
            stmt.when_clause = Some(Box::new(self.parse_paren_a_expr()?));
        }
        self.expect_kw(PgToken::Execute)?;
        match keyword_id(self.peek()) {
            Some(PgToken::Function | PgToken::Procedure) => self.bump(),
            _ => return Err(self.syntax(self.peek())),
        }
        stmt.funcname = self.parse_func_name()?;
        self.expect_token(TokenKind::LParen)?;
        stmt.args = self.parse_trigger_func_args()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CreateTrigStmt(Box::new(stmt))),
        })
    }

    /// `TriggerActionTime: BEFORE | AFTER | INSTEAD OF` (gram.y 5955).
    fn parse_trigger_action_time(&mut self) -> Result<i32> {
        let timing = match keyword_id(self.peek()) {
            Some(PgToken::Before) => TRIGGER_TYPE_BEFORE,
            Some(PgToken::After) => 0,
            Some(PgToken::Instead) => {
                self.bump();
                self.expect_kw(PgToken::Of)?;
                return Ok(TRIGGER_TYPE_INSTEAD);
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok(timing)
    }

    /// `TriggerEvents: TriggerOneEvent | TriggerEvents OR TriggerOneEvent`
    /// (gram.y 5961), `TriggerOneEvent: INSERT | DELETE_P | UPDATE | UPDATE
    /// OF columnList | TRUNCATE` (gram.y 5985): the event bits ORed, and
    /// the `UPDATE OF` columns as `String` nodes. An event already given
    /// is the action's error (the oracle: `INSERT OR INSERT`, `UPDATE OF a
    /// OR UPDATE OF b`).
    fn parse_trigger_events(&mut self) -> Result<(i32, Vec<Node>)> {
        let mut events = 0;
        let mut columns = Vec::new();
        loop {
            let Some(t) = self.peek() else {
                return Err(self.syntax(None));
            };
            let event = match keyword_id(Some(t)) {
                Some(PgToken::Insert) => TRIGGER_TYPE_INSERT,
                Some(PgToken::DeleteP) => TRIGGER_TYPE_DELETE,
                Some(PgToken::Update) => TRIGGER_TYPE_UPDATE,
                Some(PgToken::Truncate) => TRIGGER_TYPE_TRUNCATE,
                _ => return Err(self.syntax(Some(t))),
            };
            self.bump();
            if event == TRIGGER_TYPE_UPDATE && self.eat_keyword(PgToken::Of) {
                columns.extend(self.parse_name_list()?);
            }
            if events & event != 0 {
                return Err(action_error(
                    "duplicate trigger events specified",
                    t.span.start,
                ));
            }
            events |= event;
            if !self.eat_keyword(PgToken::Or) {
                return Ok((events, columns));
            }
        }
    }

    /// `TriggerTransitions` (gram.y 6003) after `REFERENCING`: one or more
    /// `TriggerTransition: TransitionOldOrNew TransitionRowOrTable opt_as
    /// TransitionRelName` (gram.y 6008), `NEW|OLD`, `TABLE|ROW`, then a
    /// `ColId`, as `TriggerTransition` nodes. The oracle: `REFERENCING
    /// FOR` at `FOR`, `REFERENCING NEW n` at `n`.
    fn parse_trigger_transitions(&mut self) -> Result<Vec<Node>> {
        let mut transitions = Vec::new();
        loop {
            let is_new = match keyword_id(self.peek()) {
                Some(PgToken::New) => true,
                Some(PgToken::Old) => false,
                _ if transitions.is_empty() => return Err(self.syntax(self.peek())),
                _ => return Ok(transitions),
            };
            self.bump();
            let is_table = match keyword_id(self.peek()) {
                Some(PgToken::Table) => true,
                Some(PgToken::Row) => false,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            self.eat_keyword(PgToken::As);
            let name = self.parse_col_id()?;
            transitions.push(Node {
                node: Some(node::Node::TriggerTransition(TriggerTransition {
                    name,
                    is_new,
                    is_table,
                })),
            });
        }
    }

    /// `TriggerForSpec: FOR TriggerForOptEach TriggerForType | EMPTY`
    /// (gram.y 6042): `FOR [EACH] ROW` is true, `FOR [EACH] STATEMENT` and
    /// nothing false.
    fn parse_trigger_for_spec(&mut self) -> Result<bool> {
        if !self.eat_keyword(PgToken::For) {
            return Ok(false);
        }
        self.eat_keyword(PgToken::Each);
        let row = match keyword_id(self.peek()) {
            Some(PgToken::Row) => true,
            Some(PgToken::Statement) => false,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok(row)
    }

    /// `ConstraintAttributeSpec` (gram.y 6098) of a constraint trigger:
    /// `ConstraintAttributeElem`s (gram.y 6127: `NOT DEFERRABLE`,
    /// `DEFERRABLE`, `INITIALLY IMMEDIATE`, `INITIALLY DEFERRED`, `NOT
    /// VALID`, `NO INHERIT`) until a token that starts none, then
    /// `processCASbits(..., "TRIGGER", &deferrable, &initdeferred, NULL,
    /// NULL)`: `(deferrable, initdeferred)`. Repeating an element is
    /// valid (`DEFERRABLE DEFERRABLE`); the conflicts and the two
    /// elements a trigger cannot take are the action's errors (module
    /// docs).
    fn parse_constraint_attribute_spec(&mut self) -> Result<(bool, bool)> {
        let mut bits = 0u8;
        while let Some(t) = self.peek() {
            let second = keyword_id(self.peek_nth(1));
            let bit = match (keyword_id(Some(t)), second) {
                (Some(PgToken::Deferrable), _) => CAS_DEFERRABLE,
                (Some(PgToken::Not), Some(PgToken::Deferrable)) => CAS_NOT_DEFERRABLE,
                (Some(PgToken::Not), Some(PgToken::Valid)) => CAS_NOT_VALID,
                (Some(PgToken::Initially), Some(PgToken::Immediate)) => CAS_INITIALLY_IMMEDIATE,
                (Some(PgToken::Initially), Some(PgToken::Deferred)) => CAS_INITIALLY_DEFERRED,
                (Some(PgToken::No), Some(PgToken::Inherit)) => CAS_NO_INHERIT,
                (Some(PgToken::Not | PgToken::Initially | PgToken::No), _) => {
                    return Err(self.syntax(self.peek_nth(1)))
                }
                _ => break,
            };
            self.pos += if bit == CAS_DEFERRABLE { 1 } else { 2 };
            let spec = bits | bit;
            let both = |a: u8, b: u8| spec & (a | b) == a | b;
            if both(CAS_NOT_DEFERRABLE, CAS_INITIALLY_DEFERRED) {
                return Err(action_error(
                    "constraint declared INITIALLY DEFERRED must be DEFERRABLE",
                    t.span.start,
                ));
            }
            if both(CAS_NOT_DEFERRABLE, CAS_DEFERRABLE)
                || both(CAS_INITIALLY_IMMEDIATE, CAS_INITIALLY_DEFERRED)
            {
                return Err(action_error(
                    "conflicting constraint properties",
                    t.span.start,
                ));
            }
            bits = spec;
        }
        let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
        if bits & CAS_NOT_VALID != 0 {
            return Err(action_error(
                "TRIGGER constraints cannot be marked NOT VALID",
                offset,
            ));
        }
        if bits & CAS_NO_INHERIT != 0 {
            return Err(action_error(
                "TRIGGER constraints cannot be marked NO INHERIT",
                offset,
            ));
        }
        Ok((
            bits & (CAS_DEFERRABLE | CAS_INITIALLY_DEFERRED) != 0,
            bits & CAS_INITIALLY_DEFERRED != 0,
        ))
    }

    /// `TriggerFuncArgs` (gram.y 6077) after the `(`, and the `)`: nothing,
    /// or `TriggerFuncArg`s (gram.y 6083) joined by `,`, each a `String`:
    /// - `Iconst`: its value in decimal (`psprintf("%d")`: `0x10` is `16`,
    ///   `1_000` is `1000`);
    /// - `FCONST`: its text (`1.5`, `1e400`, and an integer too large for
    ///   `i32`, `99999999999`);
    /// - `Sconst`: its value; `ColLabel`: its name (`select`, `true`,
    ///   `null`, `"Q"`).
    ///
    /// The list is left recursive with an `EMPTY` start, so its first
    /// element may be missing when a `,` follows: `f(, 1)` is the one
    /// argument `1` (`lappend(NIL, ...)`; the oracle, found by the
    /// mutation sweep), while `f(,)` and `f(, , 1)` are syntax errors.
    ///
    /// Anything else is a syntax error at it (the oracle: `f(-1)` at `-`,
    /// `f($1)`, `f(b'1')`, `f(a,)` at `)`, `f(a b)` at `b`).
    fn parse_trigger_func_args(&mut self) -> Result<Vec<Node>> {
        let mut args = Vec::new();
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                return Ok(args);
            }
            Some(t) if t.kind == TokenKind::Comma => self.bump(),
            _ => {}
        }
        loop {
            let Some(t) = self.peek() else {
                return Err(self.syntax(None));
            };
            let sval = match t.kind {
                TokenKind::IntegerLiteral | TokenKind::FloatLiteral => {
                    self.bump();
                    match numbers::number(t.text(self.sql)) {
                        ConstValue::Integer(ival) => ival.to_string(),
                        ConstValue::Float(fval) => fval,
                        ConstValue::BitString(_) => {
                            return Err(internal(t.span.start, "a number token decoded as bits"))
                        }
                    }
                }
                _ if class(t) == Class::String => self.parse_sconst()?.0,
                _ if is_col_label(&t.kind) => self.take_name(t)?,
                _ => return Err(self.syntax(Some(t))),
            };
            args.push(string_node(sval));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(args);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }
}
