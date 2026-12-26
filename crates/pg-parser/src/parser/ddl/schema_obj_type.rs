//! Types and domains: `CREATE TYPE` (gram.y `DefineStmt` 6271 to 6320:
//! shell, base type `definition`, `AS ENUM`, `AS RANGE`, composite `AS
//! (...)`), `ALTER TYPE` (`AlterEnumStmt` 6464, `RENAME ATTRIBUTE`, and
//! `RENAME TO` / `OWNER TO` / `SET SCHEMA`), `CREATE DOMAIN` (11509) with
//! its `COLLATE`, `NOT NULL`, `NULL`, `CHECK`, `DEFAULT` and constraint
//! attributes, and `ALTER DOMAIN ... RENAME TO | OWNER TO | SET SCHEMA`.
//!
//! Not built (Unsupported): a domain's `UNIQUE`, `PRIMARY KEY`,
//! `REFERENCES` and `GENERATED`, `ALTER TYPE ... ADD|DROP|ALTER
//! ATTRIBUTE` and `SET (...)`, and the other `ALTER DOMAIN` forms.

use super::super::super::names::is_col_id;
use super::super::super::{offset_i32, Parser};
use super::super::common::{keyword_id, string_node};
use super::{range_var_from_any_name, stmt_node, AlterTarget, ALL_FORMS};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, AlterEnumStmt, CollateClause, ColumnDef, CompositeTypeStmt, CreateDomainStmt,
    CreateEnumStmt, CreateRangeStmt, DefineStmt, Node, ObjectType, RenameStmt, Token as PgToken,
};

impl Parser<'_> {
    /// An `any_name` at the cursor, its names as values, the location of
    /// its first name and that name's byte offset.
    fn parse_any_name_located(&mut self) -> Result<(Vec<String>, i32, usize)> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        if !is_col_id(&first.kind) {
            return Err(self.syntax(Some(first)));
        }
        let names = self.parse_any_name()?;
        Ok((names, offset_i32(first.span.start)?, first.span.start))
    }

    /// `CREATE TYPE any_name ...` (the cursor at `TYPE`):
    /// - nothing more: a shell type, `DefineStmt` `OBJECT_TYPE` with no
    ///   definition;
    /// - `definition`: `DefineStmt` `OBJECT_TYPE` (`CREATE TYPE a (input =
    ///   f, passedbyvalue)`);
    /// - `AS ENUM '(' [Sconst {, Sconst}] ')'`: `CreateEnumStmt`, `vals`
    ///   the `String`s;
    /// - `AS RANGE definition`: `CreateRangeStmt`;
    /// - `AS '(' [TableFuncElement {, TableFuncElement}] ')'`:
    ///   `CompositeTypeStmt`, its `RangeVar` from the `any_name`
    ///   ([`range_var_from_any_name`]), each element a `ColumnDef` (gram.y
    ///   13946: `ColId Typename [COLLATE any_name]`, `is_local`, at the
    ///   `ColId`; the `CollateClause` at `COLLATE`).
    ///
    /// Any other token after the name or `AS` is a syntax error there.
    pub(in crate::parser) fn parse_create_type(&mut self) -> Result<Node> {
        self.bump();
        let (names, location, offset) = self.parse_any_name_located()?;
        let defnames: Vec<Node> = names.iter().cloned().map(string_node).collect();
        let define = |definition| {
            stmt_node(node::Node::DefineStmt(DefineStmt {
                kind: ObjectType::ObjectType.into(),
                oldstyle: false,
                defnames: defnames.clone(),
                args: Vec::new(),
                definition,
                if_not_exists: false,
                replace: false,
            }))
        };
        if self.at_stmt_end() {
            return Ok(define(Vec::new()));
        }
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            let definition = self.parse_definition()?;
            self.finish_stmt()?;
            return Ok(define(definition));
        }
        self.expect_kw(PgToken::As)?;
        let stmt = match keyword_id(self.peek()) {
            Some(PgToken::EnumP) => {
                self.bump();
                self.expect_token(TokenKind::LParen)?;
                let mut vals = Vec::new();
                if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
                    loop {
                        vals.push(string_node(self.parse_sconst()?.0));
                        if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                            break;
                        }
                        self.bump();
                    }
                }
                self.expect_token(TokenKind::RParen)?;
                node::Node::CreateEnumStmt(CreateEnumStmt {
                    type_name: defnames,
                    vals,
                })
            }
            Some(PgToken::Range) => {
                self.bump();
                let params = self.parse_definition()?;
                node::Node::CreateRangeStmt(CreateRangeStmt {
                    type_name: defnames,
                    params,
                })
            }
            _ => {
                self.expect_token(TokenKind::LParen)?;
                let mut coldeflist = Vec::new();
                if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
                    loop {
                        coldeflist.push(self.parse_table_func_element()?);
                        if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                            break;
                        }
                        self.bump();
                    }
                }
                self.expect_token(TokenKind::RParen)?;
                let typevar = range_var_from_any_name(&names, location, offset)?;
                node::Node::CompositeTypeStmt(CompositeTypeStmt {
                    typevar: Some(typevar),
                    coldeflist,
                })
            }
        };
        self.finish_stmt()?;
        Ok(stmt_node(stmt))
    }

    /// `TableFuncElement: ColId Typename opt_collate_clause` (gram.y
    /// 13946): a `ColumnDef` at the `ColId`, `is_local`.
    fn parse_table_func_element(&mut self) -> Result<Node> {
        let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
        let colname = self.parse_col_id()?;
        let type_name = self.parse_typename()?;
        let coll_clause = match self.peek() {
            Some(t) if keyword_id(Some(t)) == Some(PgToken::Collate) => {
                self.bump();
                let collname = self.parse_any_name_nodes()?;
                Some(Box::new(CollateClause {
                    arg: None,
                    collname,
                    location: offset_i32(t.span.start)?,
                }))
            }
            _ => None,
        };
        Ok(stmt_node(node::Node::ColumnDef(Box::new(ColumnDef {
            colname,
            type_name: Some(type_name),
            is_local: true,
            coll_clause,
            location,
            ..ColumnDef::default()
        }))))
    }

    /// `ALTER TYPE any_name ...` (the cursor past `TYPE`):
    /// - `ADD VALUE [IF NOT EXISTS] Sconst [BEFORE|AFTER Sconst]`:
    ///   `AlterEnumStmt`, `new_val_is_after` unless `BEFORE`;
    /// - `RENAME VALUE Sconst TO Sconst`: `AlterEnumStmt` with `old_val`;
    /// - `DROP VALUE Sconst`: the action's error, at `DROP` ("dropping an
    ///   enum value is not implemented");
    /// - `RENAME ATTRIBUTE name TO name opt_drop_behavior`: `RenameStmt`
    ///   `OBJECT_ATTRIBUTE` of the `RangeVar` (`relation_type`
    ///   `OBJECT_TYPE`);
    /// - `RENAME TO`, `OWNER TO`, `SET SCHEMA`
    ///   ([`Parser::parse_alter_forms`]).
    ///
    /// `ADD|DROP|ALTER ATTRIBUTE` (`alter_type_cmds`) and `SET (...)` are
    /// Unsupported.
    pub(in crate::parser) fn parse_alter_type(&mut self) -> Result<Node> {
        let (names, location, offset) = self.parse_any_name_located()?;
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let type_name = || names.iter().cloned().map(string_node).collect::<Vec<_>>();
        let stmt = match (first, second) {
            (Some(PgToken::AddP), Some(PgToken::ValueP)) => {
                self.pos += 2;
                let skip = self.parse_opt_if_not_exists()?;
                let (new_val, _) = self.parse_sconst()?;
                let (neighbor, after) = match keyword_id(self.peek()) {
                    Some(PgToken::Before) => {
                        self.bump();
                        (self.parse_sconst()?.0, false)
                    }
                    Some(PgToken::After) => {
                        self.bump();
                        (self.parse_sconst()?.0, true)
                    }
                    _ => (String::new(), true),
                };
                node::Node::AlterEnumStmt(AlterEnumStmt {
                    type_name: type_name(),
                    old_val: String::new(),
                    new_val,
                    new_val_neighbor: neighbor,
                    new_val_is_after: after,
                    skip_if_new_val_exists: skip,
                })
            }
            (Some(PgToken::Rename), Some(PgToken::ValueP)) => {
                self.pos += 2;
                let (old_val, _) = self.parse_sconst()?;
                self.expect_kw(PgToken::To)?;
                let (new_val, _) = self.parse_sconst()?;
                node::Node::AlterEnumStmt(AlterEnumStmt {
                    type_name: type_name(),
                    old_val,
                    new_val,
                    new_val_neighbor: String::new(),
                    new_val_is_after: false,
                    skip_if_new_val_exists: false,
                })
            }
            (Some(PgToken::Drop), Some(PgToken::ValueP)) => {
                let at = self.peek().map_or(self.sql.len(), |t| t.span.start);
                self.pos += 2;
                self.parse_sconst()?;
                return Err(Error::Syntax {
                    message: "dropping an enum value is not implemented".into(),
                    offset: at,
                });
            }
            (Some(PgToken::Rename), Some(PgToken::Attribute)) => {
                self.pos += 2;
                let subname = self.parse_col_id()?;
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                let behavior = self.parse_opt_drop_behavior();
                self.finish_stmt()?;
                let relation = range_var_from_any_name(&names, location, offset)?;
                return Ok(stmt_node(node::Node::RenameStmt(Box::new(RenameStmt {
                    rename_type: ObjectType::ObjectAttribute.into(),
                    relation_type: ObjectType::ObjectType.into(),
                    relation: Some(relation),
                    object: None,
                    subname,
                    newname,
                    behavior: behavior.into(),
                    missing_ok: false,
                }))));
            }
            _ => {
                let target = AlterTarget::AnyName(type_name());
                return self.parse_alter_forms(ObjectType::ObjectType, target, ALL_FORMS);
            }
        };
        self.finish_stmt()?;
        Ok(stmt_node(stmt))
    }

    /// `CreateDomainStmt: CREATE DOMAIN any_name opt_as Typename
    /// ColQualList` (gram.y 11509), the cursor at `DOMAIN`.
    /// `SplitColQualList` (gram.y 19232) moves the one `COLLATE` into
    /// `coll_clause` (a second is its error, "multiple COLLATE clauses not
    /// allowed", at that `COLLATE`) and keeps every `Constraint` in order
    /// ([`Parser::parse_domain_constraint`]).
    pub(in crate::parser) fn parse_create_domain(&mut self) -> Result<Node> {
        self.bump();
        let domainname = self.parse_any_name_nodes()?;
        self.eat_keyword(PgToken::As);
        let type_name = self.parse_typename()?;
        let mut coll_clause: Option<Box<CollateClause>> = None;
        let mut constraints = Vec::new();
        while let Some(token) = self.peek().filter(|t| t.kind != TokenKind::Semicolon) {
            if keyword_id(Some(token)) == Some(PgToken::Collate) {
                self.bump();
                let collname = self.parse_any_name_nodes()?;
                if coll_clause.is_some() {
                    return Err(Error::Syntax {
                        message: "multiple COLLATE clauses not allowed".into(),
                        offset: token.span.start,
                    });
                }
                coll_clause = Some(Box::new(CollateClause {
                    arg: None,
                    collname,
                    location: offset_i32(token.span.start)?,
                }));
                continue;
            }
            constraints.push(self.parse_domain_constraint()?);
        }
        Ok(stmt_node(node::Node::CreateDomainStmt(Box::new(
            CreateDomainStmt {
                domainname,
                type_name: Some(type_name),
                coll_clause,
                constraints,
            },
        ))))
    }

    /// One `ColConstraint` (gram.y 3859) that is no `COLLATE`, at the
    /// cursor: `[CONSTRAINT name] ColConstraintElem` (the location the
    /// `CONSTRAINT`'s, else the element's) or a `ConstraintAttr` (gram.y
    /// 4044: `DEFERRABLE`, `NOT DEFERRABLE`, `INITIALLY DEFERRED |
    /// IMMEDIATE`, never after `CONSTRAINT name`). Built elements: `NOT
    /// NULL`, `NULL`, `CHECK '(' a_expr ')' [NO INHERIT]` (`initially_valid`)
    /// and `DEFAULT b_expr`. `UNIQUE`, `PRIMARY KEY`, `REFERENCES` and
    /// `GENERATED` are Unsupported. Any other token starts no constraint,
    /// and nothing else can follow a domain's type: a syntax error there.
    ///
    /// After a `DEFAULT`'s `b_expr` only the end or another constraint may
    /// follow; anything else is Unsupported (it may continue an expression
    /// not built yet).
    fn parse_domain_constraint(&mut self) -> Result<Node> {
        use crate::protobuf::{ConstrType as C, Constraint};
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(first.span.start)?;
        let mut conname = String::new();
        if self.eat_keyword(PgToken::Constraint) {
            conname = self.parse_col_id()?;
        }
        let named = keyword_id(Some(first)) == Some(PgToken::Constraint);
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let next = keyword_id(self.peek_nth(1));
        let mut constraint = Constraint {
            conname,
            location,
            ..Constraint::default()
        };
        let contype = match keyword_id(Some(token)) {
            Some(PgToken::Not) if next == Some(PgToken::NullP) => {
                self.pos += 2;
                C::ConstrNotnull
            }
            Some(PgToken::Not) if next == Some(PgToken::Deferrable) && !named => {
                self.pos += 2;
                C::ConstrAttrNotDeferrable
            }
            Some(PgToken::Not) => return Err(self.syntax(self.peek_nth(1))),
            Some(PgToken::NullP) => {
                self.bump();
                C::ConstrNull
            }
            Some(PgToken::Check) => {
                self.bump();
                constraint.raw_expr = Some(Box::new(self.parse_paren_a_expr()?));
                if self.eat_keyword(PgToken::No) {
                    self.expect_kw(PgToken::Inherit)?;
                    constraint.is_no_inherit = true;
                }
                constraint.initially_valid = true;
                C::ConstrCheck
            }
            Some(PgToken::Default) => {
                self.bump();
                // The shared `b_expr` reader (parser/operators.rs) rejects
                // the end of input and `COLLATE` right after a whole
                // `b_expr`, which gram.y takes here (`DEFAULT 1`, `DEFAULT
                // 'x' COLLATE "C"`): its syntax error is not the oracle's
                // verdict, so Unsupported.
                constraint.raw_expr = Some(match self.parse_b_expr() {
                    Err(Error::Syntax { .. }) => {
                        return Err(self.unsupported(token, "DEFAULT expression"))
                    }
                    expr => expr?,
                });
                if !self.at_stmt_end() && !starts_col_constraint(keyword_id(self.peek())) {
                    return Err(self.unsupported_here("token after a DEFAULT expression"));
                }
                C::ConstrDefault
            }
            Some(PgToken::Deferrable) if !named => {
                self.bump();
                C::ConstrAttrDeferrable
            }
            Some(PgToken::Initially) if !named => {
                let kind = match next {
                    Some(PgToken::Deferred) => C::ConstrAttrDeferred,
                    Some(PgToken::Immediate) => C::ConstrAttrImmediate,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                };
                self.pos += 2;
                kind
            }
            Some(PgToken::Unique | PgToken::Primary | PgToken::References | PgToken::Generated) => {
                return Err(self.unsupported(token, "domain constraint"))
            }
            _ => return Err(self.syntax(Some(token))),
        };
        if !named {
            constraint.location = offset_i32(token.span.start)?;
        }
        constraint.contype = contype.into();
        Ok(stmt_node(node::Node::Constraint(Box::new(constraint))))
    }

    /// `ALTER DOMAIN any_name` (the cursor past `DOMAIN`) and `RENAME TO`,
    /// `OWNER TO` or `SET SCHEMA` ([`Parser::parse_alter_forms`]). The
    /// `AlterDomainStmt` forms (`SET DEFAULT`, `DROP NOT NULL`, `ADD
    /// CONSTRAINT`, ...) and `RENAME CONSTRAINT` are Unsupported.
    pub(in crate::parser) fn parse_alter_domain(&mut self) -> Result<Node> {
        let names = self.parse_any_name_nodes()?;
        self.parse_alter_forms(
            ObjectType::ObjectDomain,
            AlterTarget::AnyName(names),
            ALL_FORMS,
        )
    }
}

/// Whether `id` starts a `ColConstraint` (gram.y 3859).
fn starts_col_constraint(id: Option<PgToken>) -> bool {
    matches!(
        id,
        Some(
            PgToken::Constraint
                | PgToken::Not
                | PgToken::NullP
                | PgToken::Unique
                | PgToken::Primary
                | PgToken::Check
                | PgToken::Default
                | PgToken::Generated
                | PgToken::References
                | PgToken::Collate
                | PgToken::Deferrable
                | PgToken::Initially
        )
    )
}
