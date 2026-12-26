//! `GRANT` and `REVOKE` (M4a-2): privileges (`GrantStmt`, gram.y 7539),
//! role membership (`GrantRoleStmt`, gram.y 7910), and `ALTER DEFAULT
//! PRIVILEGES` (`AlterDefaultPrivilegesStmt`, gram.y 7993). A submodule of
//! parser/ddl/security.rs.
//!
//! **Privileges or roles.** `GRANT privilege_list ON ...` grants
//! privileges and `GRANT privilege_list TO ...` grants roles: gram.y reads
//! the same `privilege_list` and decides at the token after it. So a role
//! is an `AccessPriv` in `granted_roles` (with its column list, if one is
//! written: the oracle, `GRANT a(x) TO b`), and `GRANT ALL TO b` is a
//! syntax error at `TO` (`ALL` is only `privileges`). `REVOKE` reads the
//! same way with `FROM`, and `REVOKE ColId OPTION FOR` is the role form
//! with that option (`REVOKE GRANT OPTION FOR` is the privilege form:
//! `GRANT` is reserved, so no `ColId`).

use super::super::super::names::{is_col_id, is_col_label, is_type_func_name_keyword};
use super::super::super::{offset_i32, Parser};
use super::super::common::{
    def_elem_node, keyword_id, list_node, make_def_elem, role_spec_node, string_node,
};
use super::boolean_node;
use crate::error::Result;
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, AccessPriv, AlterDefaultPrivilegesStmt, DropBehavior, GrantRoleStmt, GrantStmt,
    GrantTargetType, Node, ObjectType, RoleSpec, Token as PgToken,
};

/// What a `privilege_target` (gram.y 7696) names: `targtype`, `objtype`
/// and `objects`.
struct PrivTarget {
    targtype: GrantTargetType,
    objtype: ObjectType,
    objects: Vec<Node>,
}

/// An `AccessPriv` node.
fn access_priv_node(priv_name: String, cols: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::AccessPriv(AccessPriv { priv_name, cols })),
    }
}

/// A `GrantRoleStmt` node.
fn grant_role_node(stmt: GrantRoleStmt) -> Node {
    Node {
        node: Some(node::Node::GrantRoleStmt(stmt)),
    }
}

/// A `GrantStmt` node.
fn grant_node(stmt: GrantStmt) -> Node {
    Node {
        node: Some(node::Node::GrantStmt(stmt)),
    }
}

impl<'a> Parser<'a> {
    /// `GrantStmt: GRANT privileges ON privilege_target TO grantee_list
    /// opt_grant_grant_option opt_granted_by` (gram.y 7539) or
    /// `GrantRoleStmt: GRANT privilege_list TO role_list [WITH
    /// grant_role_opt_list] opt_granted_by` (gram.y 7910), the cursor at
    /// `GRANT` (module docs: the token after the list decides). Neither
    /// takes a drop behavior (the oracle: `GRANT SELECT ON t TO b CASCADE`
    /// at `CASCADE`).
    pub(in crate::parser) fn parse_grant_stmt(&mut self) -> Result<Node> {
        self.bump();
        let (privileges, all) = self.parse_privileges()?;
        if !all && self.eat_keyword(PgToken::To) {
            let grantee_roles = self.parse_role_list()?;
            let opt = if self.eat_keyword(PgToken::With) {
                self.parse_grant_role_opt_list()?
            } else {
                Vec::new()
            };
            let grantor = self.parse_opt_granted_by()?;
            self.finish_stmt()?;
            return Ok(grant_role_node(GrantRoleStmt {
                granted_roles: privileges,
                grantee_roles,
                is_grant: true,
                opt,
                grantor,
                behavior: DropBehavior::DropRestrict.into(),
            }));
        }
        self.expect_kw(PgToken::On)?;
        let target = self.parse_privilege_target()?;
        self.expect_kw(PgToken::To)?;
        let grantees = self.parse_grantee_list()?;
        let grant_option = self.parse_opt_grant_grant_option()?;
        let grantor = self.parse_opt_granted_by()?;
        self.finish_stmt()?;
        Ok(grant_node(grant_stmt(
            true,
            privileges,
            target,
            grantees,
            grant_option,
            grantor,
            DropBehavior::DropRestrict,
        )))
    }

    /// `RevokeStmt` (gram.y 7556) or `RevokeRoleStmt` (gram.y 7935), the
    /// cursor at `REVOKE`:
    /// - `GRANT OPTION FOR privileges ON privilege_target FROM grantee_list
    ///   opt_granted_by opt_drop_behavior`: a `GrantStmt` with
    ///   `grant_option`;
    /// - `ColId OPTION FOR privilege_list FROM role_list opt_granted_by
    ///   opt_drop_behavior`: a `GrantRoleStmt` whose one `opt` is a
    ///   `DefElem` of the `ColId`'s value, `Boolean` false, at the `ColId`
    ///   (`ADMIN`, `INHERIT`, `SET`, or any name: the oracle);
    /// - `privileges ON privilege_target FROM grantee_list opt_granted_by
    ///   opt_drop_behavior` (`GrantStmt`), or `privilege_list FROM
    ///   role_list opt_granted_by opt_drop_behavior` (`GrantRoleStmt`).
    ///
    /// A role `REVOKE` takes no `GROUP` before a grantee (the oracle:
    /// `REVOKE a FROM GROUP b` at `GROUP`).
    pub(in crate::parser) fn parse_revoke_stmt(&mut self) -> Result<Node> {
        self.bump();
        if self.eat_keyword(PgToken::Grant) {
            self.expect_kw(PgToken::Option)?;
            self.expect_kw(PgToken::For)?;
            let (privileges, _) = self.parse_privileges()?;
            return self.finish_revoke_privileges(privileges, true);
        }
        if let Some(name) = self
            .peek()
            .filter(|t| is_col_id(&t.kind))
            .filter(|_| keyword_id(self.peek_nth(1)) == Some(PgToken::Option))
        {
            let location = offset_i32(name.span.start)?;
            let defname = self.take_name(name)?;
            self.bump();
            self.expect_kw(PgToken::For)?;
            let granted_roles = self.parse_privilege_list()?;
            self.expect_kw(PgToken::From)?;
            let option = make_def_elem(defname, Some(boolean_node(false)), location);
            return self.finish_revoke_roles(granted_roles, vec![def_elem_node(option)]);
        }
        let (privileges, all) = self.parse_privileges()?;
        if !all && self.eat_keyword(PgToken::From) {
            return self.finish_revoke_roles(privileges, Vec::new());
        }
        self.finish_revoke_privileges(privileges, false)
    }

    /// `ON privilege_target FROM grantee_list opt_granted_by
    /// opt_drop_behavior` of a `RevokeStmt`, to the end.
    fn finish_revoke_privileges(
        &mut self,
        privileges: Vec<Node>,
        grant_option: bool,
    ) -> Result<Node> {
        self.expect_kw(PgToken::On)?;
        let target = self.parse_privilege_target()?;
        self.expect_kw(PgToken::From)?;
        let grantees = self.parse_grantee_list()?;
        let grantor = self.parse_opt_granted_by()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(grant_node(grant_stmt(
            false,
            privileges,
            target,
            grantees,
            grant_option,
            grantor,
            behavior,
        )))
    }

    /// `role_list opt_granted_by opt_drop_behavior` after the `FROM` of a
    /// `RevokeRoleStmt`, to the end.
    fn finish_revoke_roles(&mut self, granted_roles: Vec<Node>, opt: Vec<Node>) -> Result<Node> {
        let grantee_roles = self.parse_role_list()?;
        let grantor = self.parse_opt_granted_by()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(grant_role_node(GrantRoleStmt {
            granted_roles,
            grantee_roles,
            is_grant: false,
            opt,
            grantor,
            behavior: behavior.into(),
        }))
    }

    /// `privileges` (gram.y 7601) at the cursor, and whether it was an
    /// `ALL` form: `ALL [PRIVILEGES]` is no `AccessPriv` (an empty list),
    /// `ALL [PRIVILEGES] '(' columnList ')'` one with no name and those
    /// columns; anything else is a `privilege_list`.
    fn parse_privileges(&mut self) -> Result<(Vec<Node>, bool)> {
        if !self.eat_keyword(PgToken::All) {
            return Ok((self.parse_privilege_list()?, false));
        }
        self.eat_keyword(PgToken::Privileges);
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            let cols = self.parse_column_list_in_parens()?;
            return Ok((vec![access_priv_node(String::new(), cols)], true));
        }
        Ok((Vec::new(), true))
    }

    /// `privilege_list: privilege | privilege_list ',' privilege` (gram.y
    /// 7625): `AccessPriv` nodes. `privilege` (gram.y 7629): `SELECT`,
    /// `REFERENCES` or `CREATE` (reserved keywords, by their names), `ALTER
    /// SYSTEM` (`alter system`, no columns), or a `ColId` (its value:
    /// `insert`, `maintain`, `"Select"` is `Select`); each but `ALTER
    /// SYSTEM` with an optional column list. `ALTER` with anything else
    /// after it is the `ColId` `alter`.
    fn parse_privilege_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![self.parse_privilege()?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(self.parse_privilege()?);
        }
        Ok(list)
    }

    fn parse_privilege(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let priv_name = match keyword_id(Some(token)) {
            Some(PgToken::Select | PgToken::References | PgToken::Create) => {
                self.take_name(token)?
            }
            Some(PgToken::Alter) if keyword_id(self.peek_nth(1)) == Some(PgToken::SystemP) => {
                self.pos += 2;
                return Ok(access_priv_node("alter system".into(), Vec::new()));
            }
            _ if is_col_id(&token.kind) => self.take_name(token)?,
            _ => return Err(self.syntax(Some(token))),
        };
        let cols = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.parse_column_list_in_parens()?
        } else {
            Vec::new()
        };
        Ok(access_priv_node(priv_name, cols))
    }

    /// `'(' columnList ')'` (gram.y 4126, `columnElem: ColId`): `String`
    /// nodes.
    fn parse_column_list_in_parens(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let cols = self.parse_name_list()?;
        self.expect_token(TokenKind::RParen)?;
        Ok(cols)
    }

    /// `privilege_target` (gram.y 7696) at the cursor.
    ///
    /// `TABLE`, `FOREIGN` and `ALL` are reserved, so each starts its form.
    /// `SEQUENCE`, `FUNCTION`, `PROCEDURE`, `ROUTINE`, `DATABASE`, `DOMAIN`,
    /// `LANGUAGE`, `LARGE`, `PARAMETER`, `SCHEMA`, `TABLESPACE` and `TYPE`
    /// are unreserved, so also a `ColId` that starts a `qualified_name`:
    /// LALR(1) reads the keyword as the object type exactly when the token
    /// after it can start that form's list (a `ColId`; for the routines a
    /// `ColId` or a `type_func_name_keyword`, `function_with_argtypes`;
    /// `OBJECT` after `LARGE`), and as the table name otherwise (the
    /// oracle: `GRANT SELECT ON schema TO a`, `ON sequence.x`, `ON large
    /// TO a` are tables; `ON table TO a` and `ON all TO a` are syntax
    /// errors at `TO`).
    ///
    /// The lists: `qualified_name_list` (`RangeVar`s), `name_list`
    /// (`String`s), `any_name_list` (a `List` per name, `DOMAIN` and
    /// `TYPE`), `function_with_argtypes_list` (`ObjectWithArgs`),
    /// `NumericOnly_list` (`LARGE OBJECT`: `Integer`s and `Float`s),
    /// `parameter_name_list` (`String`s of `ColId`s joined by `.`).
    fn parse_privilege_target(&mut self) -> Result<PrivTarget> {
        use ObjectType as O;
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let next = self.peek_nth(1);
        let name_next = next.is_some_and(|t| is_col_id(&t.kind));
        let routine_next = name_next || next.is_some_and(|t| is_type_func_name_keyword(&t.kind));
        let object = |objtype: ObjectType, objects: Vec<Node>| PrivTarget {
            targtype: GrantTargetType::AclTargetObject,
            objtype,
            objects,
        };
        let id = keyword_id(Some(token));
        match id {
            Some(PgToken::Table) => {
                self.bump();
                Ok(object(O::ObjectTable, self.parse_qualified_name_list()?))
            }
            Some(PgToken::Foreign) => {
                self.bump();
                match keyword_id(self.peek()) {
                    Some(PgToken::DataP) => {
                        self.bump();
                        self.expect_kw(PgToken::Wrapper)?;
                        Ok(object(O::ObjectFdw, self.parse_name_list()?))
                    }
                    Some(PgToken::Server) => {
                        self.bump();
                        Ok(object(O::ObjectForeignServer, self.parse_name_list()?))
                    }
                    _ => Err(self.syntax(self.peek())),
                }
            }
            Some(PgToken::All) => {
                self.bump();
                let objtype = match keyword_id(self.peek()) {
                    Some(PgToken::Tables) => O::ObjectTable,
                    Some(PgToken::Sequences) => O::ObjectSequence,
                    Some(PgToken::Functions) => O::ObjectFunction,
                    Some(PgToken::Procedures) => O::ObjectProcedure,
                    Some(PgToken::Routines) => O::ObjectRoutine,
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                self.expect_kw(PgToken::InP)?;
                self.expect_kw(PgToken::Schema)?;
                Ok(PrivTarget {
                    targtype: GrantTargetType::AclTargetAllInSchema,
                    objtype,
                    objects: self.parse_name_list()?,
                })
            }
            Some(PgToken::Function | PgToken::Procedure | PgToken::Routine) if routine_next => {
                let objtype = match id {
                    Some(PgToken::Function) => O::ObjectFunction,
                    Some(PgToken::Procedure) => O::ObjectProcedure,
                    _ => O::ObjectRoutine,
                };
                self.bump();
                Ok(object(objtype, self.parse_function_with_argtypes_list()?))
            }
            Some(PgToken::LargeP) if keyword_id(next) == Some(PgToken::ObjectP) => {
                self.pos += 2;
                Ok(object(
                    O::ObjectLargeobject,
                    self.parse_numeric_only_list()?,
                ))
            }
            Some(PgToken::Parameter) if name_next => {
                self.bump();
                let mut names = vec![string_node(self.parse_var_name()?)];
                while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                    self.bump();
                    names.push(string_node(self.parse_var_name()?));
                }
                Ok(object(O::ObjectParameterAcl, names))
            }
            Some(PgToken::DomainP | PgToken::TypeP) if name_next => {
                let objtype = if id == Some(PgToken::DomainP) {
                    O::ObjectDomain
                } else {
                    O::ObjectType
                };
                self.bump();
                Ok(object(objtype, self.parse_any_name_list()?))
            }
            Some(
                PgToken::Sequence
                | PgToken::Database
                | PgToken::Language
                | PgToken::Schema
                | PgToken::Tablespace,
            ) if name_next => {
                self.bump();
                Ok(match id {
                    Some(PgToken::Sequence) => {
                        object(O::ObjectSequence, self.parse_qualified_name_list()?)
                    }
                    Some(PgToken::Database) => object(O::ObjectDatabase, self.parse_name_list()?),
                    Some(PgToken::Language) => object(O::ObjectLanguage, self.parse_name_list()?),
                    Some(PgToken::Schema) => object(O::ObjectSchema, self.parse_name_list()?),
                    _ => object(O::ObjectTablespace, self.parse_name_list()?),
                })
            }
            _ => Ok(object(O::ObjectTable, self.parse_qualified_name_list()?)),
        }
    }

    /// `grantee_list` (gram.y 7888), `grantee: RoleSpec | GROUP_P
    /// RoleSpec`: `RoleSpec` nodes (`GROUP` adds nothing).
    fn parse_grantee_list(&mut self) -> Result<Vec<Node>> {
        let mut list = Vec::new();
        loop {
            self.eat_keyword(PgToken::GroupP);
            list.push(role_spec_node(self.parse_role_spec()?));
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                return Ok(list);
            }
            self.bump();
        }
    }

    /// `opt_grant_grant_option: WITH GRANT OPTION | EMPTY` (gram.y 7899).
    /// `WITH` with anything else after it is a syntax error there.
    fn parse_opt_grant_grant_option(&mut self) -> Result<bool> {
        if !self.eat_keyword(PgToken::With) {
            return Ok(false);
        }
        self.expect_kw(PgToken::Grant)?;
        self.expect_kw(PgToken::Option)?;
        Ok(true)
    }

    /// `opt_granted_by: GRANTED BY RoleSpec | EMPTY` (gram.y 7983).
    fn parse_opt_granted_by(&mut self) -> Result<Option<RoleSpec>> {
        if !self.eat_keyword(PgToken::Granted) {
            return Ok(None);
        }
        self.expect_kw(PgToken::By)?;
        Ok(Some(self.parse_role_spec()?))
    }

    /// `grant_role_opt_list` (gram.y 7965), after the `WITH`:
    /// `grant_role_opt: ColLabel grant_role_opt_value`, a `DefElem` of the
    /// label's value at the label, its arg a `Boolean`: `OPTION` and `TRUE`
    /// true, `FALSE` false. Any keyword is a label (the oracle: `WITH
    /// select TRUE`, `WITH GRANT OPTION`); an `_LA` token is none, so
    /// `WITH time OPTION` (`WITH_LA`) never reaches here: the caller's
    /// `WITH` test fails and `finish_stmt` rejects it.
    fn parse_grant_role_opt_list(&mut self) -> Result<Vec<Node>> {
        let mut list = Vec::new();
        loop {
            let Some(label) = self.peek().filter(|t| is_col_label(&t.kind)) else {
                return Err(self.syntax(self.peek()));
            };
            let location = offset_i32(label.span.start)?;
            let defname = self.take_name(label)?;
            let value = match keyword_id(self.peek()) {
                Some(PgToken::Option | PgToken::TrueP) => true,
                Some(PgToken::FalseP) => false,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            list.push(def_elem_node(make_def_elem(
                defname,
                Some(boolean_node(value)),
                location,
            )));
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                return Ok(list);
            }
            self.bump();
        }
    }

    /// `AlterDefaultPrivilegesStmt: ALTER DEFAULT PRIVILEGES
    /// DefACLOptionList DefACLAction` (gram.y 7993), the cursor at
    /// `DEFAULT`.
    ///
    /// `DefACLOption` (gram.y 8008), any number in any order: `IN SCHEMA
    /// name_list` (`schemas`, a `List` of `String`s) and `FOR ROLE|USER
    /// role_list` (`roles`, a `List` of `RoleSpec`s), each a `DefElem` at
    /// its first keyword. `DefACLAction` (gram.y 8028) is a `GrantStmt`
    /// of `ACL_TARGET_DEFAULTS` with no objects and no grantor: `GRANT
    /// privileges ON defacl_privilege_target TO grantee_list
    /// opt_grant_grant_option` or `REVOKE [GRANT OPTION FOR] privileges ON
    /// defacl_privilege_target FROM grantee_list opt_drop_behavior`. No
    /// role form and no `GRANTED BY` (the oracle: `GRANT a TO b` at `TO`,
    /// `GRANTED` is a syntax error there).
    pub(in crate::parser) fn parse_alter_default_privileges(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Privileges)?;
        let mut options = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            let (name, arg) = match keyword_id(Some(token)) {
                Some(PgToken::InP) => {
                    self.bump();
                    self.expect_kw(PgToken::Schema)?;
                    ("schemas", self.parse_name_list()?)
                }
                Some(PgToken::For) => {
                    self.bump();
                    match keyword_id(self.peek()) {
                        Some(PgToken::Role | PgToken::User) => self.bump(),
                        _ => return Err(self.syntax(self.peek())),
                    }
                    ("roles", self.parse_role_list()?)
                }
                _ => break,
            };
            options.push(def_elem_node(make_def_elem(
                name.into(),
                Some(list_node(arg)),
                location,
            )));
        }
        let is_grant = match keyword_id(self.peek()) {
            Some(PgToken::Grant) => true,
            Some(PgToken::Revoke) => false,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        let mut grant_option = false;
        if !is_grant && self.eat_keyword(PgToken::Grant) {
            self.expect_kw(PgToken::Option)?;
            self.expect_kw(PgToken::For)?;
            grant_option = true;
        }
        let (privileges, _) = self.parse_privileges()?;
        self.expect_kw(PgToken::On)?;
        let objtype = self.parse_defacl_privilege_target()?;
        self.expect_kw(if is_grant { PgToken::To } else { PgToken::From })?;
        let grantees = self.parse_grantee_list()?;
        let behavior = if is_grant {
            grant_option = self.parse_opt_grant_grant_option()?;
            DropBehavior::DropRestrict
        } else {
            self.parse_opt_drop_behavior()
        };
        self.finish_stmt()?;
        let target = PrivTarget {
            targtype: GrantTargetType::AclTargetDefaults,
            objtype,
            objects: Vec::new(),
        };
        let action = grant_stmt(
            is_grant,
            privileges,
            target,
            grantees,
            grant_option,
            None,
            behavior,
        );
        Ok(Node {
            node: Some(node::Node::AlterDefaultPrivilegesStmt(
                AlterDefaultPrivilegesStmt {
                    options,
                    action: Some(action),
                },
            )),
        })
    }

    /// `defacl_privilege_target` (gram.y 8075): `TABLES`, `FUNCTIONS` and
    /// `ROUTINES` (both `OBJECT_FUNCTION`), `SEQUENCES`, `TYPES`,
    /// `SCHEMAS`. PostgreSQL 17 has no `LARGE OBJECTS` here (the oracle's
    /// syntax error at `LARGE`).
    fn parse_defacl_privilege_target(&mut self) -> Result<ObjectType> {
        let objtype = match keyword_id(self.peek()) {
            Some(PgToken::Tables) => ObjectType::ObjectTable,
            Some(PgToken::Functions | PgToken::Routines) => ObjectType::ObjectFunction,
            Some(PgToken::Sequences) => ObjectType::ObjectSequence,
            Some(PgToken::TypesP) => ObjectType::ObjectType,
            Some(PgToken::Schemas) => ObjectType::ObjectSchema,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok(objtype)
    }
}

/// A `GrantStmt` from its parts.
fn grant_stmt(
    is_grant: bool,
    privileges: Vec<Node>,
    target: PrivTarget,
    grantees: Vec<Node>,
    grant_option: bool,
    grantor: Option<RoleSpec>,
    behavior: DropBehavior,
) -> GrantStmt {
    GrantStmt {
        is_grant,
        targtype: target.targtype.into(),
        objtype: target.objtype.into(),
        objects: target.objects,
        privileges,
        grantees,
        grant_option,
        grantor,
        behavior: behavior.into(),
    }
}
