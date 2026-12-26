//! Security statements (M4a-2): `CREATE`/`ALTER`/`DROP` of `ROLE`, `USER`
//! and `GROUP`; `GRANT` and `REVOKE` (privileges and role membership,
//! parser/ddl/security_grant.rs); `CREATE`/`ALTER`/`DROP POLICY`; `ALTER
//! DEFAULT PRIVILEGES`; `REASSIGN OWNED`; `DROP OWNED`; `ALTER DATABASE`.
//!
//! Every tree here is the oracle's (`pg-parser-oracle dump-ast`), field by
//! field, `location`s included. This is the security perimeter of a caller
//! such as everydb: a policy, a grant or a role option that pg-parser reads
//! differently from PostgreSQL is a privilege escalation, so every form
//! that is not built is Unsupported, never `Ok` and never Syntax.
//!
//! Built whole: `CreateRoleStmt` (`CREATE ROLE`, `USER`, `GROUP`),
//! `AlterRoleStmt` (`ALTER ROLE`/`USER` options, `ALTER GROUP ... ADD|DROP
//! USER`), `AlterRoleSetStmt`, `DropRoleStmt`, the `RenameStmt` of a role,
//! a policy and a database, `CreatePolicyStmt`, `AlterPolicyStmt`, `DROP
//! POLICY` (`DropStmt`), `ReassignOwnedStmt`, `DropOwnedStmt`,
//! `AlterDatabaseSetStmt`, and `ALTER DATABASE`'s `SET TABLESPACE`,
//! `OWNER TO`, `REFRESH COLLATION VERSION` and `[WITH] createdb_opt_list`. `GrantStmt`, `GrantRoleStmt` and `AlterDefaultPrivilegesStmt`
//! are in parser/ddl/security_grant.rs.
//!
//! Unsupported: `SECURITY LABEL`; `CREATE`/`ALTER`/`DROP USER MAPPING`
//! (`USER MAPPING FOR` or `USER MAPPING IF`; `CREATE USER mapping` is a
//! role); the special
//! `SET` forms of `SetResetClause` (parser/ddl/utility.rs); a policy
//! expression that holds what the expression parser does not build yet
//! (a subquery with `FROM`).

#[path = "security_grant.rs"]
mod grant;

use super::super::{offset_i32, Parser};
use super::common::{
    def_elem_node, is_op, keyword_id, list_node, make_def_elem, role_spec_node, string_node,
};
use super::set::follows_var_name_at;
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AlterDatabaseRefreshCollStmt, AlterDatabaseSetStmt, AlterDatabaseStmt, AlterOwnerStmt,
    AlterPolicyStmt, AlterRoleSetStmt, AlterRoleStmt, Boolean, CreatePolicyStmt, CreateRoleStmt,
    DropBehavior, DropOwnedStmt, DropRoleStmt, DropStmt, Integer, Node, ObjectType, ParamRef,
    ReassignOwnedStmt, RenameStmt, RoleSpec, RoleSpecType, RoleStmtType, Token as PgToken,
};

/// `makeBoolean(value)`: a `Boolean` node.
pub(in crate::parser) fn boolean_node(boolval: bool) -> Node {
    Node {
        node: Some(node::Node::Boolean(Boolean { boolval })),
    }
}

/// `makeInteger(ival)`: an `Integer` node.
fn integer_node(ival: i32) -> Node {
    Node {
        node: Some(node::Node::Integer(Integer { ival })),
    }
}

/// Whether `token` is gram.y's `IDENT`: a plain, quoted or `U&"..."`
/// identifier, never a keyword (`superuser` is an IDENT; `INHERIT` and
/// `PASSWORD` are keywords).
pub(in crate::parser) fn is_ident(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent
    )
}

/// The `DefElem` name and `Boolean` value of a role option written as an
/// `IDENT` (`AlterOptRoleElem: IDENT`, gram.y 1250), by its value: the
/// action compares the downcased or unquoted name (`"superuser"` is the
/// option; `"SUPERUSER"` is not). `None` for any other name, which the
/// action rejects ("unrecognized role option").
fn ident_role_option(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "superuser" => ("superuser", true),
        "nosuperuser" => ("superuser", false),
        "createrole" => ("createrole", true),
        "nocreaterole" => ("createrole", false),
        "replication" => ("isreplication", true),
        "noreplication" => ("isreplication", false),
        "createdb" => ("createdb", true),
        "nocreatedb" => ("createdb", false),
        "login" => ("canlogin", true),
        "nologin" => ("canlogin", false),
        "bypassrls" => ("bypassrls", true),
        "nobypassrls" => ("bypassrls", false),
        "noinherit" => ("inherit", false),
        _ => return None,
    })
}

/// The byte offset of the token at the cursor, or of the end of input.
fn here(parser: &Parser<'_>) -> Result<i32> {
    offset_i32(parser.peek().map_or(parser.sql.len(), |t| t.span.start))
}

/// Whether `USER MAPPING` starts `n` tokens past the cursor (at `USER`):
/// `MAPPING` and then `FOR` or `IF`. `USER mapping` before anything else
/// is the role named `mapping` (the oracle: `CREATE USER mapping`, `DROP
/// USER mapping`, `ALTER USER mapping SET x TO 1`).
fn at_user_mapping(parser: &Parser<'_>, n: usize) -> bool {
    keyword_id(parser.peek_nth(n)) == Some(PgToken::User)
        && keyword_id(parser.peek_nth(n + 1)) == Some(PgToken::Mapping)
        && matches!(
            keyword_id(parser.peek_nth(n + 2)),
            Some(PgToken::For | PgToken::IfP)
        )
}

/// A `RenameStmt` of `rename_type`, with the fields gram.y does not set at
/// their zero (`relation_type` is `OBJECT_ACCESS_METHOD`, `behavior`
/// `DROP_RESTRICT`: the oracle).
fn rename_stmt(rename_type: ObjectType, subname: String, newname: String) -> RenameStmt {
    RenameStmt {
        rename_type: rename_type.into(),
        relation_type: ObjectType::ObjectAccessMethod.into(),
        relation: None,
        object: None,
        subname,
        newname,
        behavior: DropBehavior::DropRestrict.into(),
        missing_ok: false,
    }
}

fn rename_node(stmt: RenameStmt) -> Node {
    Node {
        node: Some(node::Node::RenameStmt(Box::new(stmt))),
    }
}

impl<'a> Parser<'a> {
    /// A security statement at the cursor (its first token): the entry the
    /// router calls (parser/ddl/mod.rs) for `GRANT`, `REVOKE`, `REASSIGN`,
    /// `SECURITY`, `CREATE ROLE|USER|GROUP|POLICY`, `ALTER
    /// ROLE|USER|GROUP|POLICY|DEFAULT|DATABASE` and `DROP
    /// ROLE|USER|GROUP|OWNED|POLICY`.
    pub(in crate::parser) fn parse_security_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Grant) => self.parse_grant_stmt(),
            Some(PgToken::Revoke) => self.parse_revoke_stmt(),
            Some(PgToken::Reassign) => self.parse_reassign_owned_stmt(),
            Some(PgToken::Create) => self.parse_security_create(token),
            Some(PgToken::Alter) => self.parse_security_alter(token),
            Some(PgToken::Drop) => self.parse_security_drop(token),
            // SECURITY LABEL (gram.y 7235).
            _ => Err(self.unsupported(token, "security statement")),
        }
    }

    /// `CREATE ROLE|USER|GROUP|POLICY` at `CREATE` (`first`). None of them
    /// takes `OR REPLACE` or `OptTemp`: the oracle's syntax error at the
    /// object keyword (`CREATE OR REPLACE POLICY`, `CREATE TEMP ROLE`).
    fn parse_security_create(&mut self, first: &Token) -> Result<Node> {
        let head = self.read_create_head();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        if head.or_replace || head.persistence.is_some() {
            return Err(self.syntax(Some(object)));
        }
        match keyword_id(Some(object)) {
            Some(PgToken::User) if at_user_mapping(self, 0) => {
                Err(self.unsupported(first, "CREATE USER MAPPING"))
            }
            Some(PgToken::Role) => self.parse_create_role(RoleStmtType::RolestmtRole),
            Some(PgToken::User) => self.parse_create_role(RoleStmtType::RolestmtUser),
            Some(PgToken::GroupP) => self.parse_create_role(RoleStmtType::RolestmtGroup),
            Some(PgToken::Policy) => self.parse_create_policy(),
            _ => Err(self.unsupported(first, "security statement")),
        }
    }

    /// `ALTER ROLE|USER|GROUP|POLICY|DEFAULT|DATABASE` at `ALTER` (`first`).
    fn parse_security_alter(&mut self, first: &Token) -> Result<Node> {
        if at_user_mapping(self, 1) {
            return Err(self.unsupported(first, "ALTER USER MAPPING"));
        }
        self.bump();
        match keyword_id(self.peek()) {
            Some(PgToken::Role | PgToken::User) => self.parse_alter_role(),
            Some(PgToken::GroupP) => self.parse_alter_group(),
            Some(PgToken::Policy) => self.parse_alter_policy(),
            Some(PgToken::Default) => self.parse_alter_default_privileges(),
            Some(PgToken::Database) => self.parse_alter_database(),
            _ => Err(self.unsupported(first, "security statement")),
        }
    }

    /// `DROP ROLE|USER|GROUP|OWNED|POLICY` at `DROP` (`first`).
    fn parse_security_drop(&mut self, first: &Token) -> Result<Node> {
        if at_user_mapping(self, 1) {
            return Err(self.unsupported(first, "DROP USER MAPPING"));
        }
        self.bump();
        match keyword_id(self.peek()) {
            Some(PgToken::Role | PgToken::User | PgToken::GroupP) => self.parse_drop_role(),
            Some(PgToken::Owned) => self.parse_drop_owned(),
            Some(PgToken::Policy) => self.parse_drop_policy(),
            _ => Err(self.unsupported(first, "security statement")),
        }
    }

    // ---- roles -----------------------------------------------------------

    /// `CreateRoleStmt` (gram.y 1174), `CreateUserStmt` (1331) and
    /// `CreateGroupStmt` (1483), the cursor at `ROLE`, `USER` or `GROUP`:
    /// `RoleId opt_with OptRoleList`, one `CreateRoleStmt` of `stmt_type`.
    /// The oracle: `CREATE ROLE public` and `CREATE ROLE current_user` are
    /// `RoleId`'s errors; `CREATE ROLE a WITH` has no options.
    fn parse_create_role(&mut self, stmt_type: RoleStmtType) -> Result<Node> {
        self.bump();
        let role = self.parse_role_id()?;
        self.parse_opt_with();
        let options = self.parse_role_options(true)?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CreateRoleStmt(CreateRoleStmt {
                stmt_type: stmt_type.into(),
                role,
                options,
            })),
        })
    }

    /// `OptRoleList` (`create`, gram.y 1197) or `AlterOptRoleList` (1202) at
    /// the cursor: one `DefElem` per option, each at its first token, until
    /// a token that starts none (the caller's `finish_stmt` rejects it).
    ///
    /// `AlterOptRoleElem` (gram.y 1207): `PASSWORD Sconst|PARAM` and
    /// `ENCRYPTED PASSWORD Sconst|PARAM` (`password`, a `String` or a
    /// `ParamRef`: [`Parser::parse_password`]), `PASSWORD NULL`
    /// (`password`, no arg), `UNENCRYPTED PASSWORD Sconst` (the action's
    /// error "UNENCRYPTED PASSWORD is no longer supported"), `INHERIT`
    /// (`inherit` true), `CONNECTION LIMIT SignedIconst` (`connectionlimit`,
    /// an `Integer`), `VALID UNTIL Sconst` (`validUntil`), `USER role_list`
    /// (`rolemembers`), and an `IDENT` ([`ident_role_option`]).
    /// `CreateOptRoleElem` (gram.y 1299) adds `SYSID Iconst` (`sysid`),
    /// `ADMIN role_list` (`adminmembers`), `ROLE role_list`
    /// (`rolemembers`), `IN ROLE role_list` and `IN GROUP role_list`
    /// (`addroleto`); `ALTER ROLE a SYSID 1` is the oracle's syntax error at
    /// `SYSID`. A list arg is a `List` of `RoleSpec`s.
    fn parse_role_options(&mut self, create: bool) -> Result<Vec<Node>> {
        let mut options = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            let def = |name: &str, arg: Option<Node>| make_def_elem(name.into(), arg, location);
            let elem = if is_ident(token) {
                let name = self.name_value(token)?;
                let Some((defname, value)) = ident_role_option(&name) else {
                    return Err(Error::Syntax {
                        message: format!("unrecognized role option \"{name}\""),
                        offset: token.span.start,
                    });
                };
                self.bump();
                def(defname, Some(boolean_node(value)))
            } else {
                match keyword_id(Some(token)) {
                    Some(PgToken::Password) => {
                        self.bump();
                        if self.eat_keyword(PgToken::NullP) {
                            def("password", None)
                        } else {
                            def("password", Some(self.parse_password()?))
                        }
                    }
                    Some(PgToken::Encrypted) => {
                        self.bump();
                        self.expect_kw(PgToken::Password)?;
                        def("password", Some(self.parse_password()?))
                    }
                    Some(PgToken::Unencrypted) => {
                        self.bump();
                        self.expect_kw(PgToken::Password)?;
                        self.parse_sconst()?;
                        return Err(Error::Syntax {
                            message: "UNENCRYPTED PASSWORD is no longer supported".into(),
                            offset: token.span.start,
                        });
                    }
                    Some(PgToken::Inherit) => {
                        self.bump();
                        def("inherit", Some(boolean_node(true)))
                    }
                    Some(PgToken::Connection) => {
                        self.bump();
                        self.expect_kw(PgToken::Limit)?;
                        let (limit, _) = self.parse_signed_iconst()?;
                        def("connectionlimit", Some(integer_node(limit)))
                    }
                    Some(PgToken::Valid) => {
                        self.bump();
                        self.expect_kw(PgToken::Until)?;
                        def("validUntil", Some(string_node(self.parse_sconst()?.0)))
                    }
                    Some(PgToken::User) => {
                        self.bump();
                        def("rolemembers", Some(list_node(self.parse_role_list()?)))
                    }
                    Some(PgToken::Sysid) if create => {
                        self.bump();
                        let (sysid, _) = self.parse_iconst_value()?;
                        def("sysid", Some(integer_node(sysid)))
                    }
                    Some(PgToken::Admin) if create => {
                        self.bump();
                        def("adminmembers", Some(list_node(self.parse_role_list()?)))
                    }
                    Some(PgToken::Role) if create => {
                        self.bump();
                        def("rolemembers", Some(list_node(self.parse_role_list()?)))
                    }
                    Some(PgToken::InP) if create => {
                        self.bump();
                        match keyword_id(self.peek()) {
                            Some(PgToken::Role | PgToken::GroupP) => self.bump(),
                            _ => return Err(self.syntax(self.peek())),
                        }
                        def("addroleto", Some(list_node(self.parse_role_list()?)))
                    }
                    _ => break,
                }
            };
            options.push(def_elem_node(elem));
        }
        Ok(options)
    }

    /// The value of `[ENCRYPTED] PASSWORD` at the cursor: `Sconst`, a
    /// `String`; or `PARAM` (libpg_query's patch 01: `PASSWORD PARAM`,
    /// `ENCRYPTED PASSWORD PARAM`), a `ParamRef` at it (the oracle: `CREATE
    /// USER a PASSWORD $1`). `UNENCRYPTED PASSWORD` takes no `PARAM`.
    fn parse_password(&mut self) -> Result<Node> {
        match self.peek() {
            Some(t) => match t.kind {
                TokenKind::Param(number) => {
                    self.bump();
                    Ok(Node {
                        node: Some(node::Node::ParamRef(ParamRef {
                            number,
                            location: offset_i32(t.span.start)?,
                        })),
                    })
                }
                _ => Ok(string_node(self.parse_sconst()?.0)),
            },
            None => Err(self.syntax(None)),
        }
    }

    /// `ALTER ROLE|USER`, the cursor at `ROLE` or `USER`:
    /// - `RoleId RENAME TO RoleId` (gram.y 9761, 9771): a `RenameStmt` of
    ///   `OBJECT_ROLE` (`ALTER ROLE current_user RENAME TO b` is `RoleId`'s
    ///   error);
    /// - `RoleSpec|ALL opt_in_database SetResetClause` (`AlterRoleSetStmt`,
    ///   gram.y 1376; `ALL` has no `role`);
    /// - `RoleSpec opt_with AlterOptRoleList` (`AlterRoleStmt`, gram.y
    ///   1350, `action` +1; `ALTER ROLE a` has no options).
    ///
    /// The `RoleSpec` is one token, so `RENAME` right after it picks the
    /// first form, and `SET`, `RESET` or `IN DATABASE` the second.
    fn parse_alter_role(&mut self) -> Result<Node> {
        self.bump();
        if self.eat_keyword(PgToken::All) {
            return self.finish_alter_role_set(None);
        }
        if keyword_id(self.peek_nth(1)) == Some(PgToken::Rename) {
            return self.finish_rename_role();
        }
        let role = self.parse_role_spec()?;
        let set = match keyword_id(self.peek()) {
            Some(PgToken::Set | PgToken::Reset) => true,
            Some(PgToken::InP) => keyword_id(self.peek_nth(1)) == Some(PgToken::Database),
            _ => false,
        };
        if set {
            return self.finish_alter_role_set(Some(role));
        }
        self.parse_opt_with();
        let options = self.parse_role_options(false)?;
        self.finish_stmt()?;
        Ok(alter_role_node(role, options, 1))
    }

    /// `opt_in_database SetResetClause` (gram.y 1371, 1941) after the role
    /// of `ALTER ROLE|USER`, to the end: an `AlterRoleSetStmt`.
    fn finish_alter_role_set(&mut self, role: Option<RoleSpec>) -> Result<Node> {
        let database = if self.eat_keyword(PgToken::InP) {
            self.expect_kw(PgToken::Database)?;
            self.parse_col_id()?
        } else {
            String::new()
        };
        let setstmt = self.parse_set_reset_clause()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::AlterRoleSetStmt(AlterRoleSetStmt {
                role,
                database,
                setstmt: Some(setstmt),
            })),
        })
    }

    /// `RoleId RENAME TO RoleId` at the first `RoleId`, to the end: a
    /// `RenameStmt` of `OBJECT_ROLE` (gram.y 9358, 9761, 9771).
    fn finish_rename_role(&mut self) -> Result<Node> {
        let subname = self.parse_role_id()?;
        self.expect_kw(PgToken::Rename)?;
        self.expect_kw(PgToken::To)?;
        let newname = self.parse_role_id()?;
        self.finish_stmt()?;
        Ok(rename_node(rename_stmt(
            ObjectType::ObjectRole,
            subname,
            newname,
        )))
    }

    /// `ALTER GROUP`, the cursor at `GROUP`: `RoleId RENAME TO RoleId`
    /// (gram.y 9358), or `AlterGroupStmt: RoleSpec add_drop USER role_list`
    /// (gram.y 1502), an `AlterRoleStmt` whose one option is `rolemembers`
    /// at the `role_list`, `action` +1 for `ADD` and -1 for `DROP`. The
    /// oracle: `ALTER GROUP a` and `ALTER GROUP a SET x TO 1` are syntax
    /// errors (no `SetResetClause` and no options here).
    fn parse_alter_group(&mut self) -> Result<Node> {
        self.bump();
        if keyword_id(self.peek_nth(1)) == Some(PgToken::Rename) {
            return self.finish_rename_role();
        }
        let role = self.parse_role_spec()?;
        let action = match keyword_id(self.peek()) {
            Some(PgToken::AddP) => 1,
            Some(PgToken::Drop) => -1,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        self.expect_kw(PgToken::User)?;
        let location = here(self)?;
        let members = self.parse_role_list()?;
        self.finish_stmt()?;
        let option = make_def_elem("rolemembers".into(), Some(list_node(members)), location);
        Ok(alter_role_node(role, vec![def_elem_node(option)], action))
    }

    /// `DropRoleStmt` (gram.y 1425), the cursor at `ROLE`, `USER` or
    /// `GROUP`: `[IF EXISTS] role_list`, no drop behavior (the oracle:
    /// `DROP USER a CASCADE` is a syntax error at `CASCADE`; `DROP ROLE if,
    /// exists` drops `if` and `exists`).
    fn parse_drop_role(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let roles = self.parse_role_list()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::DropRoleStmt(DropRoleStmt { roles, missing_ok })),
        })
    }

    // ---- owned objects ---------------------------------------------------

    /// `DropOwnedStmt: DROP OWNED BY role_list opt_drop_behavior` (gram.y
    /// 6784), the cursor at `OWNED`.
    fn parse_drop_owned(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::By)?;
        let roles = self.parse_role_list()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::DropOwnedStmt(DropOwnedStmt {
                roles,
                behavior: behavior.into(),
            })),
        })
    }

    /// `ReassignOwnedStmt: REASSIGN OWNED BY role_list TO RoleSpec` (gram.y
    /// 6795), the cursor at `REASSIGN`. One new role only (the oracle:
    /// `TO c, d` is a syntax error at `,`).
    fn parse_reassign_owned_stmt(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Owned)?;
        self.expect_kw(PgToken::By)?;
        let roles = self.parse_role_list()?;
        self.expect_kw(PgToken::To)?;
        let newrole = self.parse_role_spec()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::ReassignOwnedStmt(ReassignOwnedStmt {
                roles,
                newrole: Some(newrole),
            })),
        })
    }

    // ---- policies --------------------------------------------------------

    /// `CreatePolicyStmt` (gram.y 5786), the cursor at `POLICY`: `name ON
    /// qualified_name RowSecurityDefaultPermissive RowSecurityDefaultForCmd
    /// RowSecurityDefaultToRole RowSecurityOptionalExpr
    /// RowSecurityOptionalWithCheck`, in that order only (the oracle: `FOR
    /// SELECT AS PERMISSIVE` at `AS`, `USING (true) TO a` at `TO`, `WITH
    /// CHECK (true) USING (true)` at `USING`).
    ///
    /// - `AS IDENT` (gram.y 5839): `permissive` or `restrictive` by the
    ///   IDENT's value (`"permissive"` too), else the action's error
    ///   "unrecognized row security option"; a keyword after `AS` is a
    ///   syntax error (`AS select`). No `AS` is permissive.
    /// - `FOR ALL|SELECT|INSERT|UPDATE|DELETE` (gram.y 5857, 5862): the
    ///   `cmd_name`, `all` with no `FOR`.
    /// - `TO role_list`; with no `TO`, one `PUBLIC` `RoleSpec` at -1.
    fn parse_create_policy(&mut self) -> Result<Node> {
        self.bump();
        let policy_name = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let table = self.parse_qualified_name()?;
        let mut permissive = true;
        if self.eat_keyword(PgToken::As) {
            match self.peek() {
                Some(t) if is_ident(t) => {
                    let value = self.name_value(t)?;
                    permissive = match value.as_str() {
                        "permissive" => true,
                        "restrictive" => false,
                        _ => {
                            return Err(Error::Syntax {
                                message: format!("unrecognized row security option \"{value}\""),
                                offset: t.span.start,
                            })
                        }
                    };
                    self.bump();
                }
                t => return Err(self.syntax(t)),
            }
        }
        let mut cmd_name = "all";
        if self.eat_keyword(PgToken::For) {
            cmd_name = match keyword_id(self.peek()) {
                Some(PgToken::All) => "all",
                Some(PgToken::Select) => "select",
                Some(PgToken::Insert) => "insert",
                Some(PgToken::Update) => "update",
                Some(PgToken::DeleteP) => "delete",
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
        }
        let roles = if self.eat_keyword(PgToken::To) {
            self.parse_role_list()?
        } else {
            vec![role_spec_node(RoleSpec {
                roletype: RoleSpecType::RolespecPublic.into(),
                rolename: String::new(),
                location: -1,
            })]
        };
        let (qual, with_check) = self.parse_policy_exprs()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CreatePolicyStmt(Box::new(CreatePolicyStmt {
                policy_name,
                table: Some(table),
                cmd_name: cmd_name.into(),
                permissive,
                roles,
                qual,
                with_check,
            }))),
        })
    }

    /// `RowSecurityOptionalExpr RowSecurityOptionalWithCheck` (gram.y 5819,
    /// 5824): `[USING '(' a_expr ')'] [WITH CHECK '(' a_expr ')']`. `WITH`
    /// must have `CHECK` after it. Each expression is
    /// [`Parser::parse_policy_expr`]'s.
    fn parse_policy_exprs(&mut self) -> Result<PolicyExprs> {
        let qual = if self.eat_keyword(PgToken::Using) {
            Some(self.parse_policy_expr()?)
        } else {
            None
        };
        let with_check = if self.eat_keyword(PgToken::With) {
            self.expect_kw(PgToken::Check)?;
            Some(self.parse_policy_expr()?)
        } else {
            None
        };
        Ok((qual, with_check))
    }

    /// `'(' a_expr ')'` of a policy (gram.y 5820, 5825): as
    /// [`Parser::parse_paren_a_expr`], which bounds its own nesting
    /// ([`Parser::parse_expr`]), and a `,` right after the expression is a
    /// syntax error: no `a_expr` goes on with a `,` outside brackets of its
    /// own, and the rule takes none (the oracle: `USING (a, b)`; the shared
    /// helper is Unsupported there).
    fn parse_policy_expr(&mut self) -> Result<Box<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let expr = self.parse_expr()?;
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(expr)
            }
            Some(t) if t.kind == TokenKind::Comma => Err(self.syntax(Some(t))),
            t => Err(self.expr_follow_error(t)),
        }
    }

    /// `ALTER POLICY`, the cursor at `POLICY`:
    /// - `[IF EXISTS] name ON qualified_name RENAME TO name` (gram.y 9398,
    ///   9409): a `RenameStmt` of `OBJECT_POLICY` with the table as its
    ///   `relation`;
    /// - `AlterPolicyStmt: name ON qualified_name RowSecurityOptionalToRole
    ///   RowSecurityOptionalExpr RowSecurityOptionalWithCheck` (gram.y
    ///   5804): no `roles` without `TO`. No `IF EXISTS` and no `AS` or
    ///   `FOR` here (the oracle: `ALTER POLICY IF EXISTS p ON t TO a` at
    ///   `TO`, `ALTER POLICY p ON t FOR ALL` at `FOR`).
    fn parse_alter_policy(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let policy_name = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let table = self.parse_qualified_name()?;
        if self.eat_keyword(PgToken::Rename) {
            self.expect_kw(PgToken::To)?;
            let newname = self.parse_col_id()?;
            self.finish_stmt()?;
            let mut stmt = rename_stmt(ObjectType::ObjectPolicy, policy_name, newname);
            stmt.relation = Some(table);
            stmt.missing_ok = missing_ok;
            return Ok(rename_node(stmt));
        }
        if missing_ok {
            return Err(self.syntax(self.peek()));
        }
        let roles = if self.eat_keyword(PgToken::To) {
            self.parse_role_list()?
        } else {
            Vec::new()
        };
        let (qual, with_check) = self.parse_policy_exprs()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::AlterPolicyStmt(Box::new(AlterPolicyStmt {
                policy_name,
                table: Some(table),
                roles,
                qual,
                with_check,
            }))),
        })
    }

    /// `DROP POLICY [IF EXISTS] name ON any_name opt_drop_behavior` (gram.y
    /// 6855, `object_type_name_on_any_name`), the cursor at `POLICY`: a
    /// `DropStmt` of `OBJECT_POLICY` whose one object is a `List` of the
    /// table's names and then the policy's (`lappend($5, makeString($3))`).
    /// `any_name` takes any number of names (the oracle: `DROP POLICY p ON
    /// a.b.c.d`), and one policy only (`DROP POLICY p, q ON t` at `,`).
    fn parse_drop_policy(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let name = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let mut object = self.parse_any_name_nodes()?;
        object.push(string_node(name));
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::DropStmt(DropStmt {
                objects: vec![list_node(object)],
                remove_type: ObjectType::ObjectPolicy.into(),
                behavior: behavior.into(),
                missing_ok,
                concurrent: false,
            })),
        })
    }

    // ---- ALTER DATABASE --------------------------------------------------

    /// `ALTER DATABASE name ...`, the cursor at `DATABASE`:
    /// - `SET TABLESPACE name` (gram.y 11365): an `AlterDatabaseStmt` with
    ///   one `tablespace` `DefElem` at the name. `TABLESPACE` before `TO`,
    ///   `=`, `.` or `FROM` is a `var_name` instead (`SET tablespace TO x`);
    /// - `SetResetClause` (`AlterDatabaseSetStmt`, gram.y 11383);
    /// - `RENAME TO name` (gram.y 9308): a `RenameStmt` of `OBJECT_DATABASE`;
    /// - `OWNER TO RoleSpec` (gram.y 10317): an `AlterOwnerStmt` whose
    ///   object is the `String` name; `OWNER` with anything else after it
    ///   is a `createdb_opt_name`;
    /// - `REFRESH COLLATION VERSION` (gram.y 11374);
    /// - `[WITH] createdb_opt_list` (gram.y 11349; `ALTER DATABASE d` and
    ///   `ALTER DATABASE d WITH` have no options):
    ///   [`Parser::parse_createdb_opt_list`].
    fn parse_alter_database(&mut self) -> Result<Node> {
        self.bump();
        let dbname = self.parse_col_id()?;
        let next = keyword_id(self.peek_nth(1));
        match keyword_id(self.peek()) {
            Some(PgToken::Set)
                if next == Some(PgToken::Tablespace) && !follows_var_name_at(self, 2) =>
            {
                self.pos += 2;
                let location = here(self)?;
                let tablespace = self.parse_col_id()?;
                self.finish_stmt()?;
                let option =
                    make_def_elem("tablespace".into(), Some(string_node(tablespace)), location);
                Ok(alter_database_node(dbname, vec![def_elem_node(option)]))
            }
            Some(PgToken::Set | PgToken::Reset) => {
                let setstmt = self.parse_set_reset_clause()?;
                self.finish_stmt()?;
                Ok(Node {
                    node: Some(node::Node::AlterDatabaseSetStmt(AlterDatabaseSetStmt {
                        dbname,
                        setstmt: Some(setstmt),
                    })),
                })
            }
            Some(PgToken::Rename) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                self.finish_stmt()?;
                Ok(rename_node(rename_stmt(
                    ObjectType::ObjectDatabase,
                    dbname,
                    newname,
                )))
            }
            Some(PgToken::Owner) if next == Some(PgToken::To) => {
                self.pos += 2;
                let newowner = self.parse_role_spec()?;
                self.finish_stmt()?;
                Ok(Node {
                    node: Some(node::Node::AlterOwnerStmt(Box::new(AlterOwnerStmt {
                        object_type: ObjectType::ObjectDatabase.into(),
                        relation: None,
                        object: Some(Box::new(string_node(dbname))),
                        newowner: Some(newowner),
                    }))),
                })
            }
            Some(PgToken::Refresh) => {
                self.bump();
                self.expect_kw(PgToken::Collation)?;
                self.expect_kw(PgToken::VersionP)?;
                self.finish_stmt()?;
                Ok(Node {
                    node: Some(node::Node::AlterDatabaseRefreshCollStmt(
                        AlterDatabaseRefreshCollStmt { dbname },
                    )),
                })
            }
            _ => {
                self.parse_opt_with();
                let options = self.parse_createdb_opt_list()?;
                self.finish_stmt()?;
                Ok(alter_database_node(dbname, options))
            }
        }
    }

    /// `createdb_opt_list` (gram.y 11286), possibly empty: one `DefElem`
    /// per `createdb_opt_item` (gram.y 11297), at its name, until a token
    /// that starts no `createdb_opt_name` (gram.y 11321): an `IDENT` (its
    /// value), `CONNECTION LIMIT` (`connection_limit`), `ENCODING`,
    /// `LOCATION`, `OWNER`, `TABLESPACE` or `TEMPLATE` (their names). Other
    /// keywords are no option name (the oracle: `ALTER DATABASE d
    /// collation x` at `collation`).
    ///
    /// Each name has `opt_equal` (`=` or nothing) and then a value:
    /// `NumericOnly` (an `Integer` or `Float`), `DEFAULT` (no arg), or
    /// `opt_boolean_or_string` (gram.y 1820), a `String`: `TRUE`, `FALSE`
    /// and `ON` by name, a `NonReservedWord` (`off`, `int`) or an
    /// `Sconst`. Anything else is a syntax error there (`x null`, `x
    /// select`, `x $1`, `x - y` at `y`).
    ///
    /// `CREATE DATABASE` (parser/ddl/schema_obj.rs) uses the same list.
    fn parse_createdb_opt_list(&mut self) -> Result<Vec<Node>> {
        let mut options = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            let name = match keyword_id(Some(token)) {
                _ if is_ident(token) => self.take_name(token)?,
                Some(PgToken::Connection) => {
                    self.bump();
                    self.expect_kw(PgToken::Limit)?;
                    "connection_limit".to_owned()
                }
                Some(
                    PgToken::Encoding
                    | PgToken::Location
                    | PgToken::Owner
                    | PgToken::Tablespace
                    | PgToken::Template,
                ) => self.take_name(token)?,
                _ => break,
            };
            if is_op(self.sql, self.peek(), "=") {
                self.bump();
            }
            let arg = self.parse_createdb_opt_value()?;
            options.push(def_elem_node(make_def_elem(name, arg, location)));
        }
        Ok(options)
    }

    /// The value of a `createdb_opt_item` (gram.y 11297) at the cursor
    /// ([`Parser::parse_createdb_opt_list`]).
    fn parse_createdb_opt_value(&mut self) -> Result<Option<Node>> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if self.at_numeric_only()
            || is_op(self.sql, Some(token), "+")
            || is_op(self.sql, Some(token), "-")
        {
            return Ok(Some(self.parse_numeric_only()?.0.into_node()));
        }
        let word = match keyword_id(Some(token)) {
            Some(PgToken::Default) => {
                self.bump();
                return Ok(None);
            }
            Some(PgToken::TrueP) => "true".to_owned(),
            Some(PgToken::FalseP) => "false".to_owned(),
            Some(PgToken::On) => "on".to_owned(),
            _ => return Ok(Some(string_node(self.parse_non_reserved_word_or_sconst()?))),
        };
        self.bump();
        Ok(Some(string_node(word)))
    }
}

/// A policy's `qual` (`USING`) and `with_check` (`WITH CHECK`).
type PolicyExprs = (Option<Box<Node>>, Option<Box<Node>>);

/// An `AlterRoleStmt` node.
fn alter_role_node(role: RoleSpec, options: Vec<Node>, action: i32) -> Node {
    Node {
        node: Some(node::Node::AlterRoleStmt(AlterRoleStmt {
            role: Some(role),
            options,
            action,
        })),
    }
}

/// An `AlterDatabaseStmt` node.
fn alter_database_node(dbname: String, options: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::AlterDatabaseStmt(AlterDatabaseStmt {
            dbname,
            options,
        })),
    }
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
