//! Foreign data statements (Wave 3 W3-e): foreign data wrappers, foreign
//! servers, user mappings and `IMPORT FOREIGN SCHEMA`.
//!
//! Built whole, each tree the oracle's (`pg-parser-oracle dump-ast`):
//! - `CreateFdwStmt` (gram.y 5336) and `AlterFdwStmt` (5371), with
//!   `ALTER FOREIGN DATA WRAPPER ... RENAME TO | OWNER TO`;
//! - `CreateForeignServerStmt` (5468) and `AlterForeignServerStmt` (5519),
//!   with `ALTER SERVER ... RENAME TO | OWNER TO`;
//! - `CreateUserMappingStmt` (5699), `AlterUserMappingStmt` (5762) and
//!   `DropUserMappingStmt` (5735); parser/ddl/security.rs routes them,
//!   since `CREATE|ALTER|DROP USER` is also a role;
//! - `ImportForeignSchemaStmt` (5653).
//!
//! `DROP SERVER` and `DROP FOREIGN DATA WRAPPER` are the generic `DropStmt`
//! (parser/ddl/schema_obj_drop.rs). The `OPTIONS` lists are table's
//! readers ([`Parser::table_create_generic_options`],
//! [`Parser::table_alter_generic_options`]), the same gram.y rules.
//!
//! Nothing here recurses or holds an expression, so no reader charges
//! `max_depth`.

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{
    def_elem_node, keyword_id, list_node, make_def_elem, node_of, AlterForms, AlterTarget,
};
use crate::parser::Parser;
use crate::protobuf::{
    node, AlterFdwStmt, AlterForeignServerStmt, AlterUserMappingStmt, CreateFdwStmt,
    CreateForeignServerStmt, CreateUserMappingStmt, DropUserMappingStmt, ImportForeignSchemaStmt,
    ImportForeignSchemaType, Node, ObjectType, RoleSpec, RoleSpecType, Token as PgToken,
};

/// `RENAME TO` and `OWNER TO`, the only other `ALTER` forms of a server
/// and a foreign data wrapper; any other token after them is a syntax
/// error ([`Parser::parse_alter_forms`]).
const RENAME_OWNER: AlterForms = AlterForms {
    rename: true,
    owner: true,
    set_schema: false,
    only: true,
};

impl<'a> Parser<'a> {
    /// A foreign data statement at the cursor (its first token): the entry
    /// the router calls (parser/ddl/mod.rs) for `IMPORT`, `CREATE|ALTER
    /// SERVER` and `CREATE|ALTER FOREIGN` but `FOREIGN TABLE`.
    pub(in crate::parser) fn parse_foreign_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(token)) {
            Some(PgToken::ImportP) => self.parse_import_foreign_schema(),
            Some(PgToken::Create) => self.parse_foreign_create(),
            Some(PgToken::Alter) => self.parse_foreign_alter(),
            _ => Err(self.unsupported(token, "foreign data statement")),
        }
    }

    /// `CREATE SERVER` or `CREATE FOREIGN DATA WRAPPER`. Neither takes `OR
    /// REPLACE` or `OptTemp`: the oracle's syntax error at the object
    /// keyword (`CREATE OR REPLACE SERVER`, `CREATE TEMP FOREIGN`).
    fn parse_foreign_create(&mut self) -> Result<Node> {
        let head = self.read_create_head();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        if head.or_replace || head.persistence.is_some() {
            return Err(self.syntax(Some(object)));
        }
        self.bump();
        if head.object == Some(PgToken::Server) {
            return self.parse_create_server();
        }
        self.expect_data_wrapper()?;
        let fdwname = self.parse_col_id()?;
        let func_options = self.parse_fdw_options()?;
        let options = self.table_create_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateFdwStmt(CreateFdwStmt {
            fdwname,
            func_options,
            options,
        })))
    }

    /// `DATA_P WRAPPER` after `FOREIGN` (no other object follows
    /// `CREATE|ALTER FOREIGN` here: `FOREIGN TABLE` is table's).
    fn expect_data_wrapper(&mut self) -> Result<()> {
        self.expect_kw(PgToken::DataP)?;
        self.expect_kw(PgToken::Wrapper)?;
        Ok(())
    }

    /// `opt_fdw_options` (gram.y 5359): `fdw_option`s until a token that
    /// starts none. `fdw_option` (5347): `HANDLER handler_name` and
    /// `VALIDATOR handler_name` (a `DefElem` of a `List` of `String`s),
    /// `NO HANDLER` and `NO VALIDATOR` (no arg); each at its first token.
    /// `handler_name` (5027) is `name | name attrs`, an `any_name`.
    fn parse_fdw_options(&mut self) -> Result<Vec<Node>> {
        let mut options = Vec::new();
        loop {
            let location = self.cursor_location()?;
            let (name, arg) = match keyword_id(self.peek()) {
                Some(kind @ (PgToken::Handler | PgToken::Validator)) => {
                    self.bump();
                    (kind, Some(list_node(self.parse_any_name_nodes()?)))
                }
                Some(PgToken::No) => {
                    self.bump();
                    match keyword_id(self.peek()) {
                        Some(kind @ (PgToken::Handler | PgToken::Validator)) => {
                            self.bump();
                            (kind, None)
                        }
                        _ => return Err(self.syntax(self.peek())),
                    }
                }
                _ => return Ok(options),
            };
            let name = if name == PgToken::Handler {
                "handler"
            } else {
                "validator"
            };
            options.push(def_elem_node(make_def_elem(name.into(), arg, location)));
        }
    }

    /// `CreateForeignServerStmt` (gram.y 5468), the cursor past `SERVER`:
    /// `[IF NOT EXISTS] name opt_type opt_foreign_server_version FOREIGN
    /// DATA WRAPPER name create_generic_options`. `opt_type` is `TYPE_P
    /// Sconst`; `servertype` and `version` are "" when absent (and for
    /// `VERSION NULL`).
    fn parse_create_server(&mut self) -> Result<Node> {
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let servername = self.parse_col_id()?;
        let servertype = if self.eat_keyword(PgToken::TypeP) {
            self.parse_sconst()?.0
        } else {
            String::new()
        };
        let version = self.parse_opt_server_version()?.unwrap_or_default();
        self.expect_kw(PgToken::Foreign)?;
        self.expect_data_wrapper()?;
        let fdwname = self.parse_col_id()?;
        let options = self.table_create_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateForeignServerStmt(
            CreateForeignServerStmt {
                servername,
                servertype,
                version,
                fdwname,
                if_not_exists,
                options,
            },
        )))
    }

    /// `foreign_server_version: VERSION_P Sconst | VERSION_P NULL_P`
    /// (gram.y 5502) if `VERSION` is at the cursor: `Some` of the version
    /// ("" for `NULL`), else `None`.
    fn parse_opt_server_version(&mut self) -> Result<Option<String>> {
        if !self.eat_keyword(PgToken::VersionP) {
            return Ok(None);
        }
        if self.eat_keyword(PgToken::NullP) {
            return Ok(Some(String::new()));
        }
        Ok(Some(self.parse_sconst()?.0))
    }

    /// `ALTER SERVER name ...` or `ALTER FOREIGN DATA WRAPPER name ...`,
    /// the cursor at `ALTER`.
    fn parse_foreign_alter(&mut self) -> Result<Node> {
        self.bump();
        if self.eat_keyword(PgToken::Server) {
            let servername = self.parse_col_id()?;
            if self.at_rename_or_owner() {
                let target = AlterTarget::Name(servername);
                return self.parse_alter_forms(
                    ObjectType::ObjectForeignServer,
                    target,
                    RENAME_OWNER,
                );
            }
            return self.parse_alter_server(servername);
        }
        self.expect_kw(PgToken::Foreign)?;
        self.expect_data_wrapper()?;
        let fdwname = self.parse_col_id()?;
        if self.at_rename_or_owner() {
            let target = AlterTarget::Name(fdwname);
            return self.parse_alter_forms(ObjectType::ObjectFdw, target, RENAME_OWNER);
        }
        // `name opt_fdw_options alter_generic_options | name fdw_options`
        // (gram.y 5371): options, `OPTIONS`, or both.
        let func_options = self.parse_fdw_options()?;
        let options = if self.eat_keyword(PgToken::Options) {
            self.table_alter_generic_options()?
        } else if func_options.is_empty() {
            return Err(self.syntax(self.peek()));
        } else {
            Vec::new()
        };
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterFdwStmt(AlterFdwStmt {
            fdwname,
            func_options,
            options,
        })))
    }

    /// Whether `RENAME` or `OWNER` is at the cursor.
    fn at_rename_or_owner(&self) -> bool {
        matches!(
            keyword_id(self.peek()),
            Some(PgToken::Rename | PgToken::Owner)
        )
    }

    /// `AlterForeignServerStmt` (gram.y 5519) after the name:
    /// `foreign_server_version [alter_generic_options]` (`has_version`)
    /// or `alter_generic_options`.
    fn parse_alter_server(&mut self, servername: String) -> Result<Node> {
        let version = self.parse_opt_server_version()?;
        let options = if self.eat_keyword(PgToken::Options) {
            self.table_alter_generic_options()?
        } else if version.is_none() {
            return Err(self.syntax(self.peek()));
        } else {
            Vec::new()
        };
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterForeignServerStmt(
            AlterForeignServerStmt {
                servername,
                has_version: version.is_some(),
                version: version.unwrap_or_default(),
                options,
            },
        )))
    }

    // ---- user mappings -----------------------------------------------

    /// `CreateUserMappingStmt` (gram.y 5699), the cursor at `USER` (the
    /// router checked `USER MAPPING FOR|IF`): `[IF NOT EXISTS] FOR
    /// auth_ident SERVER name create_generic_options`.
    pub(in crate::parser) fn parse_create_user_mapping(&mut self) -> Result<Node> {
        self.pos += 2;
        let if_not_exists = self.at_keyword(PgToken::IfP);
        if if_not_exists {
            self.bump();
            self.expect_kw(PgToken::Not)?;
            self.expect_kw(PgToken::Exists)?;
        }
        let (user, servername) = self.parse_user_mapping_target()?;
        let options = self.table_create_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateUserMappingStmt(
            CreateUserMappingStmt {
                user: Some(user),
                servername,
                if_not_exists,
                options,
            },
        )))
    }

    /// `AlterUserMappingStmt` (gram.y 5762), the cursor at `USER`: `FOR
    /// auth_ident SERVER name alter_generic_options`. It takes no `IF
    /// EXISTS`: the oracle's syntax error at `IF`.
    pub(in crate::parser) fn parse_alter_user_mapping(&mut self) -> Result<Node> {
        self.pos += 2;
        let (user, servername) = self.parse_user_mapping_target()?;
        self.expect_kw(PgToken::Options)?;
        let options = self.table_alter_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterUserMappingStmt(
            AlterUserMappingStmt {
                user: Some(user),
                servername,
                options,
            },
        )))
    }

    /// `DropUserMappingStmt` (gram.y 5735), the cursor at `USER`: `[IF
    /// EXISTS] FOR auth_ident SERVER name` (`missing_ok`).
    pub(in crate::parser) fn parse_drop_user_mapping(&mut self) -> Result<Node> {
        self.pos += 2;
        let missing_ok = self.at_keyword(PgToken::IfP);
        if missing_ok {
            self.bump();
            self.expect_kw(PgToken::Exists)?;
        }
        let (user, servername) = self.parse_user_mapping_target()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::DropUserMappingStmt(
            DropUserMappingStmt {
                user: Some(user),
                servername,
                missing_ok,
            },
        )))
    }

    /// `FOR auth_ident SERVER name`. `auth_ident` (gram.y 5722) is a
    /// `RoleSpec`, or `USER` (a reserved keyword, so no `RoleSpec`):
    /// `ROLESPEC_CURRENT_USER` at it.
    fn parse_user_mapping_target(&mut self) -> Result<(RoleSpec, String)> {
        self.expect_kw(PgToken::For)?;
        let user = if self.at_keyword(PgToken::User) {
            let location = self.cursor_location()?;
            self.bump();
            RoleSpec {
                roletype: RoleSpecType::RolespecCurrentUser.into(),
                rolename: String::new(),
                location,
            }
        } else {
            self.parse_role_spec()?
        };
        self.expect_kw(PgToken::Server)?;
        Ok((user, self.parse_col_id()?))
    }

    // ---- IMPORT FOREIGN SCHEMA ---------------------------------------

    /// `ImportForeignSchemaStmt` (gram.y 5653) at `IMPORT`: `IMPORT_P
    /// FOREIGN SCHEMA name import_qualification FROM SERVER name INTO name
    /// create_generic_options`. `import_qualification` (5674) is `LIMIT
    /// TO|EXCEPT '(' relation_expr_list ')'` or empty
    /// (`FDW_IMPORT_SCHEMA_ALL`).
    fn parse_import_foreign_schema(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Foreign)?;
        self.expect_kw(PgToken::Schema)?;
        let remote_schema = self.parse_col_id()?;
        let list_type = match keyword_id(self.peek()) {
            Some(PgToken::Limit) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                ImportForeignSchemaType::FdwImportSchemaLimitTo
            }
            Some(PgToken::Except) => {
                self.bump();
                ImportForeignSchemaType::FdwImportSchemaExcept
            }
            _ => ImportForeignSchemaType::FdwImportSchemaAll,
        };
        let table_list = if list_type == ImportForeignSchemaType::FdwImportSchemaAll {
            Vec::new()
        } else {
            self.expect_token(TokenKind::LParen)?;
            let list = self.parse_relation_expr_list()?;
            self.expect_token(TokenKind::RParen)?;
            list
        };
        self.expect_kw(PgToken::From)?;
        self.expect_kw(PgToken::Server)?;
        let server_name = self.parse_col_id()?;
        self.expect_kw(PgToken::Into)?;
        let local_schema = self.parse_col_id()?;
        let options = self.table_create_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::ImportForeignSchemaStmt(
            ImportForeignSchemaStmt {
                server_name,
                remote_schema,
                local_schema,
                list_type: list_type.into(),
                table_list,
                options,
            },
        )))
    }
}
