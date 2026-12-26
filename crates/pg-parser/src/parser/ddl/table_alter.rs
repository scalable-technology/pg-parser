//! `ALTER TABLE`, `ALTER FOREIGN TABLE`, `ALTER INDEX`, `ALTER VIEW` and
//! `ALTER MATERIALIZED VIEW` (M4a-4): `AlterTableStmt` (gram.y 2081) with
//! its `alter_table_cmd`s (gram.y 2371), `partition_cmd` (2311) and
//! `index_partition_cmd` (2353); and the statements gram.y starts the same
//! way, `RenameStmt` (9480 to 9728), `AlterObjectSchemaStmt` (10065 to
//! 10215) and `AlterObjectDependsStmt` (9922, 9932). Each tree is the
//! oracle's (`pg-parser-oracle dump-ast`); an `AlterTableCmd` keeps
//! `behavior` `DROP_RESTRICT` and `recurse` false unless the rule sets
//! them.
//!
//! `ENABLE`, `DISABLE`, `FORCE` and `NO FORCE ROW LEVEL SECURITY` are part
//! of everydb's security perimeter: each is its own `subtype`, matched by
//! its exact keyword sequence.

use super::super::super::names::is_col_id;
use super::super::super::{is_keyword, offset_i32, Parser};
use super::super::common::{
    def_elem_node, keyword_id, list_node, make_def_elem, range_var_node, string_node, NumericValue,
};
use super::table_column::{column_def_node, constraint, constraint_node, CasTakes};
use super::{integer_node, node_of, type_name_from_names};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, AlterObjectDependsStmt, AlterObjectSchemaStmt, AlterTableCmd, AlterTableStmt,
    AlterTableType as At, CollateClause, ColumnDef, ConstrType, DropBehavior, Node, ObjectType,
    PartitionCmd, RangeVar, RenameStmt, ReplicaIdentityStmt, String as PgString, Token as PgToken,
};

/// An `AlterTableCmd` of `subtype`, every other field empty (`makeNode`:
/// `behavior` `DROP_RESTRICT`).
fn cmd(subtype: At) -> AlterTableCmd {
    AlterTableCmd {
        subtype: subtype.into(),
        behavior: DropBehavior::DropRestrict.into(),
        ..AlterTableCmd::default()
    }
}

/// An `AlterTableCmd` of `subtype` on `name`.
fn named(subtype: At, name: String) -> AlterTableCmd {
    AlterTableCmd {
        name,
        ..cmd(subtype)
    }
}

/// An `AlterTableCmd` of `subtype` with `def`.
fn with_def(subtype: At, def: Node) -> AlterTableCmd {
    AlterTableCmd {
        def: Some(Box::new(def)),
        ..cmd(subtype)
    }
}

/// Whether `id` starts a `SeqOptElem` (gram.y 4891): what may follow
/// `SET` in `alter_identity_column_option`.
fn starts_seq_opt_elem(id: Option<PgToken>) -> bool {
    matches!(
        id,
        Some(
            PgToken::As
                | PgToken::Cache
                | PgToken::Cycle
                | PgToken::No
                | PgToken::Increment
                | PgToken::Logged
                | PgToken::Maxvalue
                | PgToken::Minvalue
                | PgToken::Owned
                | PgToken::Sequence
                | PgToken::Start
                | PgToken::Restart
                | PgToken::Unlogged
        )
    )
}

impl Parser<'_> {
    /// `ALTER {TABLE | FOREIGN TABLE | INDEX | VIEW | MATERIALIZED VIEW}
    /// [IF EXISTS] name ...` at the cursor (`ALTER`). `TABLE` and
    /// `FOREIGN TABLE` take a `relation_expr` (`ONLY`, `*`), the others a
    /// `qualified_name`. `ALTER ... ALL IN TABLESPACE`
    /// (`AlterTableMoveAllStmt`) is Unsupported. Then, by the next token:
    /// `RENAME` ([`Parser::parse_rename_tail`]), `SET SCHEMA`
    /// (`AlterObjectSchemaStmt`), `[NO] DEPENDS` (`AlterObjectDependsStmt`,
    /// `INDEX` and `MATERIALIZED VIEW` with no `IF EXISTS`), `ATTACH` or
    /// `DETACH` (one `partition_cmd` for `TABLE`, one
    /// `index_partition_cmd` for `INDEX` with no `IF EXISTS`), else
    /// `alter_table_cmds`.
    pub(in crate::parser) fn table_alter_table_family(&mut self) -> Result<Node> {
        self.bump();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        let objtype = match keyword_id(Some(object)) {
            Some(PgToken::Table) => ObjectType::ObjectTable,
            Some(PgToken::Index) => ObjectType::ObjectIndex,
            Some(PgToken::View) => ObjectType::ObjectView,
            Some(PgToken::Materialized) => {
                self.bump();
                if !self.at_keyword(PgToken::View) {
                    return Err(self.syntax(self.peek()));
                }
                ObjectType::ObjectMatview
            }
            Some(PgToken::Foreign) => {
                self.bump();
                if !self.at_keyword(PgToken::Table) {
                    return Err(self.syntax(self.peek()));
                }
                ObjectType::ObjectForeignTable
            }
            _ => return Err(self.unsupported(object, "ALTER statement")),
        };
        self.bump();
        if let Some(all) = self.peek().filter(|t| is_keyword(t, PgToken::All)) {
            if objtype == ObjectType::ObjectView || objtype == ObjectType::ObjectForeignTable {
                return Err(self.syntax(Some(all)));
            }
            return Err(self.unsupported(all, "ALTER ... ALL IN TABLESPACE"));
        }
        let missing_ok = self.parse_opt_if_exists();
        let relation = match objtype {
            ObjectType::ObjectTable | ObjectType::ObjectForeignTable => {
                self.parse_relation_expr()?
            }
            _ => self.parse_qualified_name()?,
        };
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let next = keyword_id(self.peek_nth(1));
        let stmt = match keyword_id(Some(token)) {
            Some(PgToken::Rename) => self.parse_rename_tail(objtype, relation, missing_ok)?,
            Some(PgToken::Set)
                if next == Some(PgToken::Schema) && objtype != ObjectType::ObjectIndex =>
            {
                self.pos += 2;
                let newschema = self.parse_col_id()?;
                node_of(node::Node::AlterObjectSchemaStmt(Box::new(
                    AlterObjectSchemaStmt {
                        object_type: objtype.into(),
                        relation: Some(relation),
                        object: None,
                        newschema,
                        missing_ok,
                    },
                )))
            }
            Some(PgToken::Depends) | Some(PgToken::No)
                if matches!(objtype, ObjectType::ObjectIndex | ObjectType::ObjectMatview)
                    && !missing_ok
                    && (is_keyword(token, PgToken::Depends) || next == Some(PgToken::Depends)) =>
            {
                self.table_depends_tail(objtype, relation)?
            }
            Some(PgToken::Attach | PgToken::Detach) => {
                let partition_cmd = match objtype {
                    ObjectType::ObjectTable => self.table_partition_cmd()?,
                    ObjectType::ObjectIndex
                        if !missing_ok && is_keyword(token, PgToken::Attach) =>
                    {
                        self.bump();
                        self.expect_kw(PgToken::Partition)?;
                        let name = self.parse_qualified_name()?;
                        with_def(
                            At::AtAttachPartition,
                            partition_cmd_node(PartitionCmd {
                                name: Some(name),
                                bound: None,
                                concurrent: false,
                            }),
                        )
                    }
                    _ => return Err(self.syntax(Some(token))),
                };
                alter_table_stmt(relation, vec![cmd_node(partition_cmd)], objtype, missing_ok)
            }
            _ => {
                let cmds = self.table_alter_table_cmds()?;
                alter_table_stmt(relation, cmds, objtype, missing_ok)
            }
        };
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// `alter_table_cmds` at the cursor, after `ALTER <object> [IF
    /// EXISTS] name`: the `AlterTableStmt` of `relation` with `objtype`
    /// (`OBJECT_TABLE`, ...; `ALTER SEQUENCE` passes `OBJECT_SEQUENCE`,
    /// parser/ddl/schema_obj.rs). gram.y lets every `alter_table_cmd`
    /// through for each object (the oracle: `ALTER SEQUENCE s ADD COLUMN
    /// a int`); the executor rejects some later. What may follow the
    /// last command is the caller's.
    pub(in crate::parser) fn parse_alter_table_cmds_stmt(
        &mut self,
        relation: RangeVar,
        objtype: ObjectType,
        missing_ok: bool,
    ) -> Result<Node> {
        let cmds = self.table_alter_table_cmds()?;
        Ok(alter_table_stmt(relation, cmds, objtype, missing_ok))
    }

    /// The `RenameStmt` forms after `ALTER <object> [IF EXISTS] name` (the
    /// cursor at `RENAME`): `RENAME TO name` (`renameType` the object),
    /// `RENAME [COLUMN] name TO name` (`OBJECT_COLUMN`, `relationType` the
    /// object; not for an index), `RENAME CONSTRAINT name TO name`
    /// (`OBJECT_TABCONSTRAINT`; a table only). `relationType` is
    /// `OBJECT_ACCESS_METHOD` (C's 0) where the rule does not set it.
    fn parse_rename_tail(
        &mut self,
        objtype: ObjectType,
        relation: RangeVar,
        missing_ok: bool,
    ) -> Result<Node> {
        self.bump();
        let mut stmt = RenameStmt {
            rename_type: objtype.into(),
            relation_type: ObjectType::ObjectAccessMethod.into(),
            relation: Some(relation),
            behavior: DropBehavior::DropRestrict.into(),
            missing_ok,
            ..RenameStmt::default()
        };
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if is_keyword(token, PgToken::To) {
            self.bump();
            stmt.newname = self.parse_col_id()?;
        } else if is_keyword(token, PgToken::Constraint) && objtype == ObjectType::ObjectTable {
            self.bump();
            stmt.rename_type = ObjectType::ObjectTabconstraint.into();
            stmt.subname = self.parse_col_id()?;
            self.expect_kw(PgToken::To)?;
            stmt.newname = self.parse_col_id()?;
        } else if objtype != ObjectType::ObjectIndex
            && (is_keyword(token, PgToken::Column) || is_col_id(&token.kind))
        {
            self.eat_keyword(PgToken::Column);
            stmt.rename_type = ObjectType::ObjectColumn.into();
            stmt.relation_type = objtype.into();
            stmt.subname = self.parse_col_id()?;
            self.expect_kw(PgToken::To)?;
            stmt.newname = self.parse_col_id()?;
        } else {
            return Err(self.syntax(Some(token)));
        }
        Ok(node_of(node::Node::RenameStmt(Box::new(stmt))))
    }

    /// `opt_no DEPENDS ON EXTENSION name` (gram.y 9922, 9932) after `ALTER
    /// INDEX` or `ALTER MATERIALIZED VIEW` and the name: an
    /// `AlterObjectDependsStmt` with `remove` for `NO`.
    fn table_depends_tail(&mut self, objtype: ObjectType, relation: RangeVar) -> Result<Node> {
        let remove = self.eat_keyword(PgToken::No);
        self.expect_kw(PgToken::Depends)?;
        self.expect_kw(PgToken::On)?;
        self.expect_kw(PgToken::Extension)?;
        let extname = self.parse_col_id()?;
        Ok(node_of(node::Node::AlterObjectDependsStmt(Box::new(
            AlterObjectDependsStmt {
                object_type: objtype.into(),
                relation: Some(relation),
                object: None,
                extname: Some(PgString { sval: extname }),
                remove,
            },
        ))))
    }

    /// `partition_cmd` (gram.y 2311) at `ATTACH` or `DETACH`: `ATTACH
    /// PARTITION qualified_name PartitionBoundSpec`, `DETACH PARTITION
    /// qualified_name [CONCURRENTLY]`, `DETACH PARTITION qualified_name
    /// FINALIZE`: an `AlterTableCmd` whose `def` is a `PartitionCmd`.
    fn table_partition_cmd(&mut self) -> Result<AlterTableCmd> {
        let attach = self.eat_keyword(PgToken::Attach);
        if !attach {
            self.expect_kw(PgToken::Detach)?;
        }
        self.expect_kw(PgToken::Partition)?;
        let name = self.parse_qualified_name()?;
        let mut part = PartitionCmd {
            name: Some(name),
            bound: None,
            concurrent: false,
        };
        let subtype = if attach {
            part.bound = Some(self.table_partition_bound_spec()?);
            At::AtAttachPartition
        } else if self.eat_keyword(PgToken::Finalize) {
            At::AtDetachPartitionFinalize
        } else {
            part.concurrent = self.eat_keyword(PgToken::Concurrently);
            At::AtDetachPartition
        };
        Ok(with_def(subtype, partition_cmd_node(part)))
    }

    /// `alter_table_cmds: alter_table_cmd | alter_table_cmds ','
    /// alter_table_cmd` (gram.y 2306), up to the end of the statement.
    fn table_alter_table_cmds(&mut self) -> Result<Vec<Node>> {
        let mut cmds = Vec::new();
        loop {
            cmds.push(cmd_node(self.table_alter_table_cmd()?));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                _ => return Ok(cmds),
            }
        }
    }

    /// One `alter_table_cmd` (gram.y 2371) at the cursor. A token that
    /// starts none is a syntax error there (every form starts with a
    /// keyword listed here). The caller sees what follows it.
    fn table_alter_table_cmd(&mut self) -> Result<AlterTableCmd> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let next = keyword_id(self.peek_nth(1));
        match keyword_id(Some(token)) {
            Some(PgToken::AddP) => {
                self.bump();
                self.table_add_cmd()
            }
            Some(PgToken::Drop) => {
                self.bump();
                self.table_drop_cmd()
            }
            Some(PgToken::Alter) => {
                self.bump();
                if self.eat_keyword(PgToken::Constraint) {
                    return self.table_alter_constraint_cmd();
                }
                self.eat_keyword(PgToken::Column);
                self.table_alter_column_cmd()
            }
            Some(PgToken::Validate) => {
                self.bump();
                self.expect_kw(PgToken::Constraint)?;
                Ok(named(At::AtValidateConstraint, self.parse_col_id()?))
            }
            Some(PgToken::Set) => {
                self.bump();
                self.table_set_cmd()
            }
            Some(PgToken::Reset) => {
                self.bump();
                Ok(with_def(
                    At::AtResetRelOptions,
                    list_node(self.parse_reloptions()?),
                ))
            }
            Some(PgToken::Cluster) => {
                self.bump();
                self.expect_kw(PgToken::On)?;
                Ok(named(At::AtClusterOn, self.parse_col_id()?))
            }
            Some(PgToken::EnableP) => {
                self.bump();
                self.table_enable_cmd()
            }
            Some(PgToken::DisableP) => {
                self.bump();
                self.table_disable_cmd()
            }
            Some(PgToken::Force) => {
                self.bump();
                self.table_expect_row_level_security()?;
                Ok(cmd(At::AtForceRowSecurity))
            }
            Some(PgToken::No) if next == Some(PgToken::Force) => {
                self.pos += 2;
                self.table_expect_row_level_security()?;
                Ok(cmd(At::AtNoForceRowSecurity))
            }
            Some(PgToken::No) => {
                self.bump();
                self.expect_kw(PgToken::Inherit)?;
                let parent = self.parse_qualified_name()?;
                Ok(with_def(At::AtDropInherit, range_var_node(parent)))
            }
            Some(PgToken::Inherit) => {
                self.bump();
                let parent = self.parse_qualified_name()?;
                Ok(with_def(At::AtAddInherit, range_var_node(parent)))
            }
            Some(PgToken::Of) => {
                self.bump();
                let location = self.table_cursor_location()?;
                let names = self.parse_any_name_nodes()?;
                let type_name = type_name_from_names(names, location);
                Ok(with_def(
                    At::AtAddOf,
                    node_of(node::Node::TypeName(type_name)),
                ))
            }
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::Of)?;
                Ok(cmd(At::AtDropOf))
            }
            Some(PgToken::Owner) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let role = self.parse_role_spec()?;
                Ok(AlterTableCmd {
                    newowner: Some(role),
                    ..cmd(At::AtChangeOwner)
                })
            }
            Some(PgToken::Replica) => {
                self.bump();
                self.expect_kw(PgToken::IdentityP)?;
                self.table_replica_identity()
            }
            Some(PgToken::Options) => {
                self.bump();
                Ok(with_def(
                    At::AtGenericOptions,
                    list_node(self.table_alter_generic_options()?),
                ))
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// `ENABLE|DISABLE|FORCE|NO FORCE` then `ROW LEVEL SECURITY`.
    fn table_expect_row_level_security(&mut self) -> Result<()> {
        self.expect_kw(PgToken::Row)?;
        self.expect_kw(PgToken::Level)?;
        self.expect_kw(PgToken::Security)?;
        Ok(())
    }

    /// After `ADD_P`: `[COLUMN] [IF NOT EXISTS] columnDef`
    /// (`AT_AddColumn`, `missing_ok` for `IF NOT EXISTS`) or
    /// `TableConstraint` (`AT_AddConstraint`). Without `COLUMN`, a
    /// `TableConstraint` start wins (`EXCLUDE` only before `(` or
    /// `USING`; `ADD exclude int` adds a column).
    fn table_add_cmd(&mut self) -> Result<AlterTableCmd> {
        let column = self.eat_keyword(PgToken::Column);
        if !column && self.table_at_constraint() {
            let def = self.table_constraint()?;
            return Ok(with_def(At::AtAddConstraint, def));
        }
        let missing_ok = self.parse_opt_if_not_exists()?;
        let def = self.table_column_def()?;
        Ok(AlterTableCmd {
            missing_ok,
            ..with_def(At::AtAddColumn, column_def_node(def))
        })
    }

    /// After `DROP`: `CONSTRAINT [IF EXISTS] name opt_drop_behavior`
    /// (`AT_DropConstraint`) or `[COLUMN] [IF EXISTS] ColId
    /// opt_drop_behavior` (`AT_DropColumn`). `IF` with no `EXISTS` after
    /// it is a column named `if` (the oracle: `DROP if CASCADE`).
    fn table_drop_cmd(&mut self) -> Result<AlterTableCmd> {
        let subtype = if self.eat_keyword(PgToken::Constraint) {
            At::AtDropConstraint
        } else {
            self.eat_keyword(PgToken::Column);
            At::AtDropColumn
        };
        let missing_ok = self.parse_opt_if_exists();
        let name = self.parse_col_id()?;
        let behavior = self.parse_opt_drop_behavior();
        Ok(AlterTableCmd {
            missing_ok,
            behavior: behavior.into(),
            ..named(subtype, name)
        })
    }

    /// After `ALTER CONSTRAINT`: `name ConstraintAttributeSpec`
    /// (`AT_AlterConstraint`): a `Constraint` of `CONSTR_FOREIGN`, the
    /// name, `deferrable` and `initdeferred` (`NOT VALID` and `NO
    /// INHERIT` are the action's errors), at no location.
    fn table_alter_constraint_cmd(&mut self) -> Result<AlterTableCmd> {
        let conname = self.parse_col_id()?;
        let cas = self.table_constraint_attribute_spec()?;
        let mut c = constraint(ConstrType::ConstrForeign, 0);
        c.conname = conname;
        cas.apply(
            &mut c,
            CasTakes {
                what: "ALTER CONSTRAINT statement",
                deferrable: true,
                not_valid: false,
                no_inherit: false,
            },
        )?;
        Ok(with_def(At::AtAlterConstraint, constraint_node(c)))
    }

    /// After `ALTER [COLUMN]`: the column (a `ColId`, or an `Iconst` for
    /// `SET STATISTICS` only, 1 to 32767: the action's error at it), then
    /// one of the column forms of `alter_table_cmd`.
    fn table_alter_column_cmd(&mut self) -> Result<AlterTableCmd> {
        let Some(column) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(column.span.start)?;
        if column.kind == TokenKind::IntegerLiteral {
            let (num, _) = self.parse_iconst_value()?;
            self.expect_kw(PgToken::Set)?;
            self.expect_kw(PgToken::Statistics)?;
            let def = self.table_set_statistics_value()?;
            if num <= 0 || num > i32::from(i16::MAX) {
                return Err(Error::Syntax {
                    message: "column number must be in range from 1 to 32767".into(),
                    offset: column.span.start,
                });
            }
            return Ok(AlterTableCmd {
                num,
                def: def.map(Box::new),
                ..cmd(At::AtSetStatistics)
            });
        }
        let name = self.parse_col_id()?;
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let next = keyword_id(self.peek_nth(1));
        match keyword_id(Some(token)) {
            Some(PgToken::Set) => self.parse_alter_column_set(name, location, next),
            Some(PgToken::Drop) => {
                self.bump();
                self.table_alter_column_drop(name)
            }
            Some(PgToken::Reset) => {
                self.bump();
                Ok(AlterTableCmd {
                    def: Some(Box::new(list_node(self.parse_reloptions()?))),
                    ..named(At::AtResetOptions, name)
                })
            }
            Some(PgToken::AddP) => {
                self.bump();
                let Some(generated) = self.peek() else {
                    return Err(self.syntax(None));
                };
                let at = offset_i32(generated.span.start)?;
                self.expect_kw(PgToken::Generated)?;
                let (when, _) = self.table_generated_when()?;
                self.expect_kw(PgToken::As)?;
                self.expect_kw(PgToken::IdentityP)?;
                let mut c = constraint(ConstrType::ConstrIdentity, at);
                c.generated_when = when.into();
                c.options = self.table_opt_parenthesized_seq_opt_list()?;
                Ok(AlterTableCmd {
                    def: Some(Box::new(constraint_node(c))),
                    ..named(At::AtAddIdentity, name)
                })
            }
            Some(PgToken::Restart) => self.table_identity_options(name),
            Some(PgToken::TypeP) => self.table_alter_column_type(name, location),
            Some(PgToken::Options) => {
                self.bump();
                Ok(AlterTableCmd {
                    def: Some(Box::new(list_node(self.table_alter_generic_options()?))),
                    ..named(At::AtAlterColumnGenericOptions, name)
                })
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// `ALTER [COLUMN] name SET ...` (the cursor at `SET`, `next` the
    /// keyword after it): `DEFAULT a_expr`, `NOT NULL`, `EXPRESSION AS
    /// '(' a_expr ')'`, `STATISTICS set_statistics_value`, `reloptions`,
    /// `STORAGE`, `COMPRESSION`, `DATA TYPE ...`, or an identity option
    /// list (`SET GENERATED ...`, `SET <seq option>`).
    fn parse_alter_column_set(
        &mut self,
        name: String,
        location: i32,
        next: Option<PgToken>,
    ) -> Result<AlterTableCmd> {
        if next == Some(PgToken::Generated) || starts_seq_opt_elem(next) {
            return self.table_identity_options(name);
        }
        if next == Some(PgToken::DataP) {
            self.pos += 2;
            return self.table_alter_column_type(name, location);
        }
        self.bump();
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if token.kind == TokenKind::LParen {
            return Ok(AlterTableCmd {
                def: Some(Box::new(list_node(self.parse_reloptions()?))),
                ..named(At::AtSetOptions, name)
            });
        }
        match keyword_id(Some(token)) {
            Some(PgToken::Default) => {
                self.bump();
                let expr = self.parse_expr()?;
                self.table_after_cmd_expr()?;
                Ok(AlterTableCmd {
                    def: Some(expr),
                    ..named(At::AtColumnDefault, name)
                })
            }
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::NullP)?;
                Ok(named(At::AtSetNotNull, name))
            }
            Some(PgToken::Expression) => {
                self.bump();
                self.expect_kw(PgToken::As)?;
                let expr = self.parse_paren_a_expr()?;
                Ok(AlterTableCmd {
                    def: Some(Box::new(expr)),
                    ..named(At::AtSetExpression, name)
                })
            }
            Some(PgToken::Statistics) => {
                self.bump();
                let def = self.table_set_statistics_value()?;
                Ok(AlterTableCmd {
                    def: def.map(Box::new),
                    ..named(At::AtSetStatistics, name)
                })
            }
            Some(PgToken::Storage) => {
                self.bump();
                let storage = self.table_storage_name()?;
                Ok(AlterTableCmd {
                    def: Some(Box::new(string_node(storage))),
                    ..named(At::AtSetStorage, name)
                })
            }
            Some(PgToken::Compression) => {
                self.bump();
                let compression = self.table_storage_name()?;
                Ok(AlterTableCmd {
                    def: Some(Box::new(string_node(compression))),
                    ..named(At::AtSetCompression, name)
                })
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// `ALTER [COLUMN] name DROP ...` after `DROP`: `DEFAULT`
    /// (`AT_ColumnDefault`, no `def`), `NOT NULL`, `EXPRESSION [IF
    /// EXISTS]`, `IDENTITY_P [IF EXISTS]`.
    fn table_alter_column_drop(&mut self, name: String) -> Result<AlterTableCmd> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let subtype = match keyword_id(Some(token)) {
            Some(PgToken::Default) => {
                self.bump();
                return Ok(named(At::AtColumnDefault, name));
            }
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::NullP)?;
                return Ok(named(At::AtDropNotNull, name));
            }
            Some(PgToken::Expression) => At::AtDropExpression,
            Some(PgToken::IdentityP) => At::AtDropIdentity,
            _ => return Err(self.syntax(Some(token))),
        };
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        if self.at_keyword(PgToken::IfP) {
            // `IF` here is only the clause: `EXISTS` must follow.
            self.bump();
            return Err(self.syntax(self.peek()));
        }
        Ok(AlterTableCmd {
            missing_ok,
            ..named(subtype, name)
        })
    }

    /// `ALTER [COLUMN] name [SET DATA] TYPE_P Typename opt_collate_clause
    /// alter_using` (the cursor at `TYPE`): `AT_AlterColumnType` whose
    /// `def` is a `ColumnDef` with only the type, the `COLLATE` clause,
    /// the `USING` expression as `raw_default`, and the column's location.
    fn table_alter_column_type(&mut self, name: String, location: i32) -> Result<AlterTableCmd> {
        self.expect_kw(PgToken::TypeP)?;
        let type_name = self.parse_typename()?;
        let mut def = ColumnDef {
            type_name: Some(type_name),
            location,
            ..ColumnDef::default()
        };
        if let Some(collate) = self.peek().filter(|t| is_keyword(t, PgToken::Collate)) {
            self.bump();
            let collname = self.parse_any_name_nodes()?;
            def.coll_clause = Some(Box::new(CollateClause {
                arg: None,
                collname,
                location: offset_i32(collate.span.start)?,
            }));
        }
        if self.eat_keyword(PgToken::Using) {
            def.raw_default = Some(self.parse_expr()?);
            self.table_after_cmd_expr()?;
        }
        Ok(AlterTableCmd {
            def: Some(Box::new(column_def_node(def))),
            ..named(At::AtAlterColumnType, name)
        })
    }

    /// The token after an `a_expr` that ends an `alter_table_cmd` (`SET
    /// DEFAULT`, `USING`): `,`, `;` or the end; else
    /// [`Parser::expr_follow_error`]'s.
    fn table_after_cmd_expr(&self) -> Result<()> {
        match self.peek() {
            None => Ok(()),
            Some(t) if matches!(t.kind, TokenKind::Comma | TokenKind::Semicolon) => Ok(()),
            t => Err(self.expr_follow_error(t)),
        }
    }

    /// `alter_identity_column_option_list` (gram.y 3060) after `ALTER
    /// [COLUMN] name`: `AT_SetIdentity` with a `List` of `DefElem`s, each
    /// `RESTART [opt_with NumericOnly]` (`restart`), `SET GENERATED
    /// generated_when` (`generated`, the `Integer` of `a` or `d`), or `SET
    /// SeqOptElem` (parser/ddl/seqopt.rs; `as`, `restart` and `owned_by`
    /// are the action's error at the option). All at their first keyword.
    fn table_identity_options(&mut self, name: String) -> Result<AlterTableCmd> {
        let mut list = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            let next = keyword_id(self.peek_nth(1));
            match keyword_id(Some(token)) {
                Some(PgToken::Restart) => {
                    self.bump();
                    let with = self.parse_opt_with();
                    let arg = if with || self.at_numeric_only() {
                        Some(self.parse_numeric_only()?.0.into_node())
                    } else {
                        None
                    };
                    list.push(def_elem_node(make_def_elem(
                        "restart".into(),
                        arg,
                        location,
                    )));
                }
                Some(PgToken::Set) if next == Some(PgToken::Generated) => {
                    self.pos += 2;
                    let (when, _) = self.table_generated_when()?;
                    let value = i32::from(when.as_bytes().first().copied().unwrap_or_default());
                    list.push(def_elem_node(make_def_elem(
                        "generated".into(),
                        Some(integer_node(value)),
                        location,
                    )));
                }
                Some(PgToken::Set) if starts_seq_opt_elem(next) => {
                    self.bump();
                    let elem_at = self.peek().map_or(self.sql.len(), |t| t.span.start);
                    let elem = self.parse_seq_opt_elem()?;
                    if let Some(node::Node::DefElem(def)) = elem.node.as_ref() {
                        if matches!(def.defname.as_str(), "as" | "restart" | "owned_by") {
                            return Err(Error::Syntax {
                                message: format!(
                                    "sequence option \"{}\" not supported here",
                                    def.defname
                                ),
                                offset: elem_at,
                            });
                        }
                    }
                    list.push(elem);
                }
                Some(PgToken::Set) if list.is_empty() => {
                    return Err(self.syntax(self.peek_nth(1)));
                }
                _ if list.is_empty() => return Err(self.syntax(Some(token))),
                _ => break,
            }
        }
        if list.is_empty() {
            return Err(self.syntax(None));
        }
        Ok(AlterTableCmd {
            def: Some(Box::new(list_node(list))),
            ..named(At::AtSetIdentity, name)
        })
    }

    /// `set_statistics_value: SignedIconst | DEFAULT` (gram.y 3093): an
    /// `Integer`, or no `def` for `DEFAULT`.
    fn table_set_statistics_value(&mut self) -> Result<Option<Node>> {
        if self.eat_keyword(PgToken::Default) {
            return Ok(None);
        }
        let (value, _) = self.parse_signed_iconst()?;
        Ok(Some(NumericValue::Integer(value).into_node()))
    }

    /// After a table-level `SET`: `WITHOUT OIDS`, `WITHOUT CLUSTER`,
    /// `LOGGED`, `UNLOGGED`, `TABLESPACE name`, `ACCESS METHOD
    /// set_access_method_name` (`ColId`, or no name for `DEFAULT`), or
    /// `reloptions` (`AT_SetRelOptions`). `SET SCHEMA` is a statement of
    /// its own, never a command in a list (the oracle's error at `SCHEMA`).
    fn table_set_cmd(&mut self) -> Result<AlterTableCmd> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if token.kind == TokenKind::LParen {
            return Ok(with_def(
                At::AtSetRelOptions,
                list_node(self.parse_reloptions()?),
            ));
        }
        match keyword_id(Some(token)) {
            Some(PgToken::Without) => {
                self.bump();
                match keyword_id(self.peek()) {
                    Some(PgToken::Oids) => {
                        self.bump();
                        Ok(cmd(At::AtDropOids))
                    }
                    Some(PgToken::Cluster) => {
                        self.bump();
                        Ok(cmd(At::AtDropCluster))
                    }
                    _ => Err(self.syntax(self.peek())),
                }
            }
            Some(PgToken::Logged) => {
                self.bump();
                Ok(cmd(At::AtSetLogged))
            }
            Some(PgToken::Unlogged) => {
                self.bump();
                Ok(cmd(At::AtSetUnLogged))
            }
            Some(PgToken::Tablespace) => {
                self.bump();
                Ok(named(At::AtSetTableSpace, self.parse_col_id()?))
            }
            Some(PgToken::Access) => {
                self.bump();
                self.expect_kw(PgToken::Method)?;
                if self.eat_keyword(PgToken::Default) {
                    return Ok(cmd(At::AtSetAccessMethod));
                }
                Ok(named(At::AtSetAccessMethod, self.parse_col_id()?))
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// After `ENABLE_P`: `TRIGGER name|ALL|USER`, `ALWAYS TRIGGER name`,
    /// `REPLICA TRIGGER name`, `RULE name`, `ALWAYS RULE name`, `REPLICA
    /// RULE name`, `ROW LEVEL SECURITY`.
    fn table_enable_cmd(&mut self) -> Result<AlterTableCmd> {
        match keyword_id(self.peek()) {
            Some(PgToken::Trigger) => {
                self.bump();
                self.table_trigger_target(
                    At::AtEnableTrig,
                    At::AtEnableTrigAll,
                    At::AtEnableTrigUser,
                )
            }
            Some(PgToken::Always) => {
                self.bump();
                self.table_trigger_or_rule(At::AtEnableAlwaysTrig, At::AtEnableAlwaysRule)
            }
            Some(PgToken::Replica) => {
                self.bump();
                self.table_trigger_or_rule(At::AtEnableReplicaTrig, At::AtEnableReplicaRule)
            }
            Some(PgToken::Rule) => {
                self.bump();
                Ok(named(At::AtEnableRule, self.parse_col_id()?))
            }
            Some(PgToken::Row) => {
                self.table_expect_row_level_security()?;
                Ok(cmd(At::AtEnableRowSecurity))
            }
            _ => Err(self.syntax(self.peek())),
        }
    }

    /// After `DISABLE_P`: `TRIGGER name|ALL|USER`, `RULE name`, `ROW LEVEL
    /// SECURITY`.
    fn table_disable_cmd(&mut self) -> Result<AlterTableCmd> {
        match keyword_id(self.peek()) {
            Some(PgToken::Trigger) => {
                self.bump();
                self.table_trigger_target(
                    At::AtDisableTrig,
                    At::AtDisableTrigAll,
                    At::AtDisableTrigUser,
                )
            }
            Some(PgToken::Rule) => {
                self.bump();
                Ok(named(At::AtDisableRule, self.parse_col_id()?))
            }
            Some(PgToken::Row) => {
                self.table_expect_row_level_security()?;
                Ok(cmd(At::AtDisableRowSecurity))
            }
            _ => Err(self.syntax(self.peek())),
        }
    }

    /// The `name | ALL | USER` after `ENABLE TRIGGER` or `DISABLE
    /// TRIGGER` (`ALL` and `USER` are reserved, so no trigger's name).
    fn table_trigger_target(&mut self, one: At, all: At, user: At) -> Result<AlterTableCmd> {
        if self.eat_keyword(PgToken::All) {
            return Ok(cmd(all));
        }
        if self.eat_keyword(PgToken::User) {
            return Ok(cmd(user));
        }
        Ok(named(one, self.parse_col_id()?))
    }

    /// `TRIGGER name` or `RULE name` after `ENABLE ALWAYS` or `ENABLE
    /// REPLICA`.
    fn table_trigger_or_rule(&mut self, trigger: At, rule: At) -> Result<AlterTableCmd> {
        let subtype = match keyword_id(self.peek()) {
            Some(PgToken::Trigger) => trigger,
            Some(PgToken::Rule) => rule,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok(named(subtype, self.parse_col_id()?))
    }

    /// `replica_identity` (gram.y 2991) after `REPLICA IDENTITY_P`:
    /// `NOTHING` `n`, `FULL` `f`, `DEFAULT` `d`, `USING INDEX name` `i`,
    /// a `ReplicaIdentityStmt` as the `def`.
    fn table_replica_identity(&mut self) -> Result<AlterTableCmd> {
        let (identity_type, name) = match keyword_id(self.peek()) {
            Some(PgToken::Nothing) => {
                self.bump();
                ("n", String::new())
            }
            Some(PgToken::Full) => {
                self.bump();
                ("f", String::new())
            }
            Some(PgToken::Default) => {
                self.bump();
                ("d", String::new())
            }
            Some(PgToken::Using) => {
                self.bump();
                self.expect_kw(PgToken::Index)?;
                ("i", self.parse_col_id()?)
            }
            _ => return Err(self.syntax(self.peek())),
        };
        Ok(with_def(
            At::AtReplicaIdentity,
            node_of(node::Node::ReplicaIdentityStmt(ReplicaIdentityStmt {
                identity_type: identity_type.into(),
                name,
            })),
        ))
    }
}

/// An `AlterTableStmt` node.
fn alter_table_stmt(
    relation: RangeVar,
    cmds: Vec<Node>,
    objtype: ObjectType,
    missing_ok: bool,
) -> Node {
    node_of(node::Node::AlterTableStmt(AlterTableStmt {
        relation: Some(relation),
        cmds,
        objtype: objtype.into(),
        missing_ok,
    }))
}

/// An `AlterTableCmd` node.
fn cmd_node(c: AlterTableCmd) -> Node {
    node_of(node::Node::AlterTableCmd(Box::new(c)))
}

/// A `PartitionCmd` node.
fn partition_cmd_node(c: PartitionCmd) -> Node {
    node_of(node::Node::PartitionCmd(c))
}
