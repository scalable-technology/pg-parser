//! Types and domains: `CREATE TYPE` (gram.y `DefineStmt` 6271 to 6320:
//! shell, base type `definition`, `AS ENUM`, `AS RANGE`, composite `AS
//! (...)`), `ALTER TYPE` (enum values, composite attributes, base type
//! properties and catalog changes), `CREATE DOMAIN` (11509) with
//! `COLLATE`, `NOT NULL`, `NULL`, `CHECK`, `DEFAULT` and constraint
//! attributes, and `ALTER DOMAIN` (11522).

use super::super::super::names::is_col_id;
use super::super::super::{offset_i32, Parser};
use super::super::common::{
    keyword_id, list_node, node_of, range_var_from_any_name, rename_node, rename_stmt, string_node,
    AlterForms, AlterTarget, CasTakes, ALL_FORMS,
};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, AlterDomainStmt, AlterEnumStmt, AlterTableCmd, AlterTableStmt, AlterTableType,
    AlterTypeStmt, CollateClause, ColumnDef, CompositeTypeStmt, ConstrType, Constraint,
    CreateDomainStmt, CreateEnumStmt, CreateRangeStmt, DefineStmt, DropBehavior, Node, ObjectType,
    RenameStmt, Token as PgToken,
};

// Both objects' remaining ALTER forms are fully covered here.
const CATALOG_FORMS: AlterForms = AlterForms {
    only: true,
    ..ALL_FORMS
};

impl Parser<'_> {
    /// These ALTER productions are complete. Shared readers can leave a
    /// malformed token as Unsupported when their caller may take more
    /// syntax. Report it as Syntax here, at the original token.
    #[cold]
    fn type_domain_syntax(&self, error: Error) -> Error {
        let Error::Unsupported { offset, .. } = error else {
            return error;
        };
        match self.tokens.binary_search_by_key(&offset, |t| t.span.start) {
            Ok(at) => self.syntax(self.tokens.get(at)),
            Err(_) => error,
        }
    }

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
            node_of(node::Node::DefineStmt(DefineStmt {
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
        Ok(node_of(stmt))
    }

    /// `TableFuncElement: ColId Typename opt_collate_clause` (gram.y
    /// 13946): a `ColumnDef` at the `ColId`, `is_local`.
    fn parse_table_func_element(&mut self) -> Result<Node> {
        let location = self.cursor_location()?;
        let colname = self.parse_col_id()?;
        let mut def = self.parse_attribute_type(location)?;
        def.colname = colname;
        def.is_local = true;
        Ok(node_of(node::Node::ColumnDef(def)))
    }

    /// `Typename opt_collate_clause`, shared by ADD and ALTER ATTRIBUTE.
    #[inline(never)]
    fn parse_attribute_type(&mut self, location: i32) -> Result<Box<ColumnDef>> {
        let mut def = Box::<ColumnDef>::default();
        def.location = location;
        def.type_name = Some(self.parse_typename()?);
        let collate_location = self.cursor_location()?;
        if self.eat_keyword(PgToken::Collate) {
            def.coll_clause = Some(Box::new(CollateClause {
                arg: None,
                collname: self.parse_any_name_nodes()?,
                location: collate_location,
            }));
        }
        Ok(def)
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
    /// - `ADD|DROP|ALTER ATTRIBUTE` commands (gram.y 3222);
    /// - `SET (operator_def_list)` (gram.y 10273).
    pub(in crate::parser) fn parse_alter_type(&mut self) -> Result<Node> {
        self.parse_alter_type_form()
            .map_err(|error| self.type_domain_syntax(error))
    }

    #[inline(never)]
    fn parse_alter_type_form(&mut self) -> Result<Node> {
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
                return Ok(rename_node(RenameStmt {
                    relation_type: ObjectType::ObjectType.into(),
                    relation: Some(relation),
                    subname,
                    behavior: behavior.into(),
                    ..rename_stmt(ObjectType::ObjectAttribute, newname)
                }));
            }
            (Some(PgToken::AddP | PgToken::Drop | PgToken::Alter), Some(PgToken::Attribute)) => {
                return self.parse_alter_composite_type(&names, location, offset);
            }
            (Some(PgToken::Set), _)
                if self
                    .peek_nth(1)
                    .is_some_and(|t| t.kind == TokenKind::LParen) =>
            {
                self.bump();
                node::Node::AlterTypeStmt(AlterTypeStmt {
                    type_name: type_name(),
                    options: self.parse_operator_def_list()?,
                })
            }
            _ => {
                let target = AlterTarget::AnyName(type_name());
                return self.parse_alter_forms(ObjectType::ObjectType, target, CATALOG_FORMS);
            }
        };
        self.finish_stmt()?;
        Ok(node_of(stmt))
    }

    #[inline(never)]
    fn parse_alter_composite_type(
        &mut self,
        names: &[String],
        location: i32,
        offset: usize,
    ) -> Result<Node> {
        let mut cmds = vec![self.parse_alter_type_cmd()?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            cmds.push(self.parse_alter_type_cmd()?);
        }
        self.finish_stmt()?;
        let relation = range_var_from_any_name(names, location, offset)?;
        Ok(node_of(node::Node::AlterTableStmt(AlterTableStmt {
            relation: Some(relation),
            cmds,
            objtype: ObjectType::ObjectType.into(),
            missing_ok: false,
        })))
    }

    /// A single `alter_type_cmd` (gram.y 3239).
    #[inline(never)]
    fn parse_alter_type_cmd(&mut self) -> Result<Node> {
        let Some(kind @ (PgToken::AddP | PgToken::Drop | PgToken::Alter)) = keyword_id(self.peek())
        else {
            return Err(self.syntax(self.peek()));
        };
        self.bump();
        self.expect_kw(PgToken::Attribute)?;
        let mut cmd = Box::<AlterTableCmd>::default();
        cmd.subtype = match kind {
            PgToken::AddP => {
                cmd.def = Some(Box::new(self.parse_table_func_element()?));
                AlterTableType::AtAddColumn
            }
            PgToken::Drop => {
                cmd.missing_ok = self.parse_opt_if_exists();
                cmd.name = self.parse_col_id()?;
                AlterTableType::AtDropColumn
            }
            _ => {
                let location = self.cursor_location()?;
                cmd.name = self.parse_col_id()?;
                if self.eat_keyword(PgToken::Set) {
                    self.expect_kw(PgToken::DataP)?;
                }
                self.expect_kw(PgToken::TypeP)?;
                let def = self.parse_attribute_type(location)?;
                cmd.def = Some(Box::new(node_of(node::Node::ColumnDef(def))));
                AlterTableType::AtAlterColumnType
            }
        }
        .into();
        cmd.behavior = self.parse_opt_drop_behavior().into();
        Ok(node_of(node::Node::AlterTableCmd(cmd)))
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
        Ok(node_of(node::Node::CreateDomainStmt(Box::new(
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
    /// and `DEFAULT b_expr` ([`Parser::parse_default_b_expr`], the table
    /// column's reader). `UNIQUE`, `PRIMARY KEY`, `REFERENCES` and
    /// `GENERATED` are Unsupported. Any other token starts no constraint,
    /// and nothing else can follow a domain's type: a syntax error there.
    ///
    /// After a `DEFAULT`'s `b_expr` only the end or another constraint may
    /// follow ([`Parser::default_b_expr_follow`]).
    fn parse_domain_constraint(&mut self) -> Result<Node> {
        use ConstrType as C;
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
                constraint.raw_expr = Some(self.parse_paren_a_expr()?);
                if self.eat_keyword(PgToken::No) {
                    self.expect_kw(PgToken::Inherit)?;
                    constraint.is_no_inherit = true;
                }
                constraint.initially_valid = true;
                C::ConstrCheck
            }
            Some(PgToken::Default) => {
                self.bump();
                constraint.raw_expr = Some(self.parse_default_b_expr()?);
                // Nothing follows a domain's `ColQualList`: no `,` or `)`.
                self.default_b_expr_follow(false)?;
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
        Ok(node_of(node::Node::Constraint(Box::new(constraint))))
    }

    /// The domain forms of `AlterDomainStmt` and `RenameStmt`, plus the
    /// catalog forms shared with types. The cursor is past `DOMAIN`.
    pub(in crate::parser) fn parse_alter_domain(&mut self) -> Result<Node> {
        self.parse_alter_domain_form()
            .map_err(|error| self.type_domain_syntax(error))
    }

    #[inline(never)]
    fn parse_alter_domain_form(&mut self) -> Result<Node> {
        let names = self.parse_any_name_nodes()?;
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let mut stmt = Box::new(AlterDomainStmt {
            type_name: names,
            behavior: DropBehavior::DropRestrict.into(),
            ..AlterDomainStmt::default()
        });
        stmt.subtype = match (first, second) {
            (Some(PgToken::Set), Some(PgToken::Default)) => {
                self.pos += 2;
                stmt.def = Some(self.parse_expr()?);
                "T"
            }
            (Some(PgToken::Drop), Some(PgToken::Default)) => {
                self.pos += 2;
                "T"
            }
            (Some(PgToken::Set | PgToken::Drop), Some(PgToken::Not)) => {
                self.pos += 2;
                self.expect_kw(PgToken::NullP)?;
                if first == Some(PgToken::Set) {
                    "O"
                } else {
                    "N"
                }
            }
            (Some(PgToken::AddP), _) => {
                self.bump();
                stmt.def = Some(self.parse_alter_domain_constraint()?);
                "C"
            }
            (Some(PgToken::Drop), Some(PgToken::Constraint)) => {
                self.pos += 2;
                stmt.missing_ok = self.parse_opt_if_exists();
                stmt.name = self.parse_col_id()?;
                stmt.behavior = self.parse_opt_drop_behavior().into();
                "X"
            }
            (Some(PgToken::Validate), Some(PgToken::Constraint)) => {
                self.pos += 2;
                stmt.name = self.parse_col_id()?;
                "V"
            }
            (Some(PgToken::Rename), Some(PgToken::Constraint)) => {
                self.pos += 2;
                let subname = self.parse_col_id()?;
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                self.finish_stmt()?;
                return Ok(rename_node(RenameStmt {
                    object: Some(Box::new(list_node(stmt.type_name))),
                    subname,
                    ..rename_stmt(ObjectType::ObjectDomconstraint, newname)
                }));
            }
            _ => {
                return self.parse_alter_forms(
                    ObjectType::ObjectDomain,
                    AlterTarget::AnyName(stmt.type_name),
                    CATALOG_FORMS,
                );
            }
        }
        .into();
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterDomainStmt(stmt)))
    }

    /// `DomainConstraint` (gram.y 4268), with an implicit `value` key for
    /// NOT NULL. A named constraint starts at CONSTRAINT in the tree.
    #[inline(never)]
    fn parse_alter_domain_constraint(&mut self) -> Result<Box<Node>> {
        let mut constraint = Box::<Constraint>::default();
        constraint.location = self.cursor_location()?;
        if self.eat_keyword(PgToken::Constraint) {
            constraint.conname = self.parse_col_id()?;
        }
        let is_check = self.eat_keyword(PgToken::Check);
        let contype = if is_check {
            self.expect_token(TokenKind::LParen)?;
            constraint.raw_expr = Some(self.parse_expr()?);
            self.expect_token(TokenKind::RParen)?;
            ConstrType::ConstrCheck
        } else {
            self.expect_kw(PgToken::Not)?;
            self.expect_kw(PgToken::NullP)?;
            constraint.keys.push(string_node("value".into()));
            ConstrType::ConstrNotnull
        };
        constraint.contype = contype.into();
        self.parse_constraint_attribute_spec()?.apply(
            &mut constraint,
            CasTakes {
                what: if is_check { "CHECK" } else { "NOT NULL" },
                deferrable: false,
                not_valid: is_check,
                no_inherit: true,
            },
        )?;
        constraint.initially_valid = !constraint.skip_validation;
        Ok(Box::new(node_of(node::Node::Constraint(constraint))))
    }
}
