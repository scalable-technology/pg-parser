//! Tablespaces (V1-a), built whole:
//! - `CreateTableSpaceStmt` (gram.y 5059);
//! - `AlterTblSpcStmt` (gram.y 9249: `SET` and `RESET` of reloptions), and
//!   the `RENAME TO` (9781) and `OWNER TO` (10425) forms of `ALTER
//!   TABLESPACE`;
//! - `AlterTableMoveAllStmt`: `ALTER TABLE|INDEX|MATERIALIZED VIEW ALL IN
//!   TABLESPACE` (gram.y 2121 to 2280), the cursor at `ALL` from
//!   table_alter.rs.
//!
//! `DROP TABLESPACE` is schema_obj_drop.rs's. Each tree is the oracle's
//! (`pg-parser-oracle dump-ast`). The only expression these statements
//! hold is in a reloption's `def_arg` (a `func_type`'s type modifiers),
//! read by [`Parser::parse_reloptions`].

use super::common::{keyword_id, node_of, AlterForms, AlterTarget};
use crate::error::Result;
use crate::parser::Parser;
use crate::protobuf::{
    node, AlterTableMoveAllStmt, AlterTableSpaceOptionsStmt, CreateTableSpaceStmt, Node,
    ObjectType, Token as PgToken,
};

impl Parser<'_> {
    /// `CreateTableSpaceStmt: CREATE TABLESPACE name OptTableSpaceOwner
    /// LOCATION Sconst opt_reloptions` (gram.y 5059), the cursor at
    /// `TABLESPACE`. `OptTableSpaceOwner: OWNER RoleSpec | EMPTY`.
    pub(in crate::parser::ddl) fn parse_create_tablespace(&mut self) -> Result<Node> {
        self.bump();
        let tablespacename = self.parse_col_id()?;
        let owner = if self.eat_keyword(PgToken::Owner) {
            Some(self.parse_role_spec()?)
        } else {
            None
        };
        self.expect_kw(PgToken::Location)?;
        let (location, _) = self.parse_sconst()?;
        let options = self.parse_opt_reloptions()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateTableSpaceStmt(
            CreateTableSpaceStmt {
                tablespacename,
                owner,
                location,
                options,
            },
        )))
    }

    /// `ALTER TABLESPACE name` (the cursor at `TABLESPACE`) and then `SET
    /// reloptions` or `RESET reloptions` (`AlterTableSpaceOptionsStmt`,
    /// `is_reset` for `RESET`), `RENAME TO name` (a `RenameStmt` with the
    /// `subname`) or `OWNER TO RoleSpec` (an `AlterOwnerStmt` of the
    /// `String` name). These are all of `ALTER TABLESPACE`, so any other
    /// token is a syntax error.
    pub(in crate::parser::ddl) fn parse_alter_tablespace(&mut self) -> Result<Node> {
        self.bump();
        let tablespacename = self.parse_col_id()?;
        let is_reset = match keyword_id(self.peek()) {
            Some(PgToken::Set) => false,
            Some(PgToken::Reset) => true,
            _ => {
                return self.parse_alter_forms(
                    ObjectType::ObjectTablespace,
                    AlterTarget::SubName(tablespacename),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: true,
                    },
                )
            }
        };
        self.bump();
        let options = self.parse_reloptions()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterTableSpaceOptionsStmt(
            AlterTableSpaceOptionsStmt {
                tablespacename,
                options,
                is_reset,
            },
        )))
    }

    /// `ALTER <objtype> ALL IN_P TABLESPACE name [OWNED BY role_list] SET
    /// TABLESPACE name opt_nowait` (gram.y 2121 to 2280), the cursor at
    /// `ALL`: an `AlterTableMoveAllStmt` of `objtype` (`OBJECT_TABLE`,
    /// `OBJECT_INDEX` or `OBJECT_MATVIEW`; the caller rejects the other
    /// objects), `roles` empty without `OWNED BY`. `ALL` is reserved, so
    /// it is never the start of a name.
    pub(in crate::parser::ddl) fn parse_alter_table_move_all(
        &mut self,
        objtype: ObjectType,
    ) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::InP)?;
        self.expect_kw(PgToken::Tablespace)?;
        let orig_tablespacename = self.parse_col_id()?;
        let roles = if self.eat_keyword(PgToken::Owned) {
            self.expect_kw(PgToken::By)?;
            self.parse_role_list()?
        } else {
            Vec::new()
        };
        self.expect_kw(PgToken::Set)?;
        self.expect_kw(PgToken::Tablespace)?;
        let new_tablespacename = self.parse_col_id()?;
        let nowait = self.eat_keyword(PgToken::Nowait);
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterTableMoveAllStmt(
            AlterTableMoveAllStmt {
                orig_tablespacename,
                objtype: objtype.into(),
                roles,
                new_tablespacename,
                nowait,
            },
        )))
    }
}
