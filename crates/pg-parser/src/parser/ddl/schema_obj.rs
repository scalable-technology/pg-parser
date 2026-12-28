//! Catalog object statements (M4a): `CREATE` and `ALTER` of schemas,
//! indexes, sequences, types, domains, extensions, collations,
//! conversions, text search objects, statistics, access methods, foreign
//! data wrappers, servers, publications, subscriptions, tablespaces,
//! databases and large objects; `IMPORT FOREIGN SCHEMA`; `REFRESH
//! MATERIALIZED VIEW`; and every generic `DROP` (`DropStmt`: tables,
//! views, indexes, sequences, schemas, types, ...).
//!
//! **Built (M4a-3).** Each tree is the oracle's (`pg-parser-oracle
//! dump-ast`), field for field:
//!
//! - `CREATE SCHEMA` with inline schema elements, `ALTER SCHEMA ... RENAME TO
//!   | OWNER TO`;
//! - `CREATE [TEMP|UNLOGGED] SEQUENCE`, `ALTER SEQUENCE ... SeqOptList |
//!   RENAME TO | SET SCHEMA` (parser/ddl/seqopt.rs) and `ALTER SEQUENCE
//!   ... alter_table_cmds` (the table slice's command reader);
//! - `CREATE EXTENSION`, `ALTER EXTENSION ... UPDATE [TO v] | SET SCHEMA |
//!   ADD <object> | DROP <object>`;
//! - `CREATE SUBSCRIPTION`, `ALTER SUBSCRIPTION`, `DROP SUBSCRIPTION`;
//! - publications, table/schema lists and row filters: schema_obj_publication.rs;
//! - extended statistics and their expressions: schema_obj_statistics.rs;
//! - `CREATE COLLATION`, `ALTER COLLATION ... REFRESH VERSION`, `CREATE
//!   [DEFAULT] CONVERSION`, `CREATE TEXT SEARCH ...`, `ALTER TEXT SEARCH
//!   DICTIONARY ... (definition)`, `ALTER TEXT SEARCH CONFIGURATION ...
//!   ADD | ALTER | DROP MAPPING`, `CREATE ACCESS METHOD`;
//! - `CREATE DATABASE`, `ALTER LARGE OBJECT ... OWNER TO`;
//! - tablespaces: parser/ddl/tablespace.rs;
//! - `REFRESH MATERIALIZED VIEW`;
//! - `RENAME TO`, `OWNER TO` and `SET SCHEMA` of the objects named by an
//!   `any_name` or a `name` ([`AlterTarget`]);
//! - types, enums and domains: schema_obj_type.rs; `CREATE INDEX`:
//!   schema_obj_index.rs; `DROP`: schema_obj_drop.rs.
//!
//! **Not built (Unsupported, never Ok).** Every other statement of the family:
//! Unsupported at the token where it leaves what is built.

#[path = "schema_obj_drop.rs"]
mod drop;
#[path = "schema_obj_index.rs"]
mod index;
#[path = "schema_obj_publication.rs"]
mod publication;
#[path = "schema_obj_schema.rs"]
mod schema;
#[path = "schema_obj_statistics.rs"]
mod statistics;
#[path = "schema_obj_type.rs"]
mod types;

use super::super::{offset_i32, Parser};
use super::common::{
    boolean_node, def_elem_node, keyword_id, list_node, make_def_elem, node_of, rename_stmt,
    string_node, AlterForms, AlterTarget, CreateHead, ALL_FORMS,
};
use super::seqopt::starts_seq_opt_elem;
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AlterCollationStmt, AlterExtensionContentsStmt, AlterExtensionStmt,
    AlterObjectSchemaStmt, AlterOwnerStmt, AlterSeqStmt, AlterTsConfigurationStmt,
    AlterTsDictionaryStmt, CreateExtensionStmt, CreateSeqStmt, CreateSubscriptionStmt,
    CreatedbStmt, Node, ObjectType, RangeVar, RefreshMatViewStmt, RenameStmt, Token as PgToken,
};

impl Parser<'_> {
    /// A catalog object statement at the cursor (its first token): the
    /// entry the router calls (parser/ddl/mod.rs).
    pub(in crate::parser) fn parse_schema_obj_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Create) => self.parse_schema_obj_create(token),
            Some(PgToken::Alter) => self.parse_schema_obj_alter(token),
            Some(PgToken::Drop) => self.parse_drop(),
            Some(PgToken::Refresh) => self.parse_refresh_mat_view(),
            _ => Err(self.unsupported(token, "catalog object statement")),
        }
    }

    /// `CREATE [OR REPLACE] [OptTemp] <object>`: only `SEQUENCE` takes an
    /// `OptTemp`, and none of the objects built here takes `OR REPLACE`
    /// (the oracle: `CREATE OR REPLACE SEQUENCE`, `CREATE TEMP SCHEMA`
    /// and `CREATE TEMP INDEX` are syntax errors at the object keyword).
    fn parse_schema_obj_create(&mut self, first: &Token) -> Result<Node> {
        let head = self.read_create_head();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        let built = matches!(
            head.object,
            Some(
                PgToken::Schema
                    | PgToken::Sequence
                    | PgToken::Index
                    | PgToken::Unique
                    | PgToken::TypeP
                    | PgToken::DomainP
                    | PgToken::Extension
                    | PgToken::Subscription
                    | PgToken::Publication
                    | PgToken::Statistics
                    | PgToken::Collation
                    | PgToken::ConversionP
                    | PgToken::Default
                    | PgToken::TextP
                    | PgToken::Access
                    | PgToken::Tablespace
                    | PgToken::Database
            )
        );
        if !built {
            return Err(self.unsupported(first, "CREATE of this object"));
        }
        let temp_ok = head.object == Some(PgToken::Sequence);
        if head.or_replace || (head.persistence.is_some() && !temp_ok) {
            return Err(self.syntax(Some(object)));
        }
        match head.object {
            Some(PgToken::Schema) => self.parse_create_schema(),
            Some(PgToken::Sequence) => self.parse_create_seq(head),
            Some(PgToken::Index | PgToken::Unique) => self.parse_index_stmt(),
            Some(PgToken::TypeP) => self.parse_create_type(),
            Some(PgToken::DomainP) => self.parse_create_domain(),
            Some(PgToken::Extension) => self.parse_create_extension(),
            Some(PgToken::Collation) => self.parse_create_collation(),
            Some(PgToken::ConversionP | PgToken::Default) => self.parse_create_conversion(),
            Some(PgToken::TextP) => self.parse_create_text_search(),
            Some(PgToken::Access) => self.parse_create_am(),
            Some(PgToken::Publication) => self.parse_create_publication(),
            Some(PgToken::Statistics) => self.parse_create_statistics(),
            Some(PgToken::Tablespace) => self.parse_create_tablespace(),
            Some(PgToken::Database) => self.parse_createdb(),
            _ => self.parse_create_subscription(),
        }
    }

    /// `ALTER <object> ...` at the cursor (`ALTER`).
    fn parse_schema_obj_alter(&mut self, first: &Token) -> Result<Node> {
        use PgToken as T;
        let object = keyword_id(self.peek_nth(1));
        let one = |p: &mut Self| p.pos += 2;
        match object {
            Some(T::Schema) => {
                one(self);
                let name = self.parse_col_id()?;
                self.parse_alter_forms(
                    ObjectType::ObjectSchema,
                    AlterTarget::SubName(name),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: true,
                    },
                )
            }
            Some(T::Sequence) => {
                one(self);
                self.parse_alter_seq()
            }
            Some(T::TypeP) => {
                one(self);
                self.parse_alter_type()
            }
            Some(T::DomainP) => {
                one(self);
                self.parse_alter_domain()
            }
            Some(T::Extension) => {
                one(self);
                self.parse_alter_extension()
            }
            Some(T::Statistics) => {
                one(self);
                self.parse_alter_statistics()
            }
            Some(T::Publication) => {
                one(self);
                self.parse_alter_publication()
            }
            Some(T::Collation | T::ConversionP) => {
                one(self);
                let kind = match object {
                    Some(T::Collation) => ObjectType::ObjectCollation,
                    _ => ObjectType::ObjectConversion,
                };
                let names = self.parse_any_name_nodes()?;
                if kind == ObjectType::ObjectCollation {
                    return self.parse_alter_collation(names);
                }
                self.parse_alter_forms(kind, AlterTarget::AnyName(names), ALL_FORMS)
            }
            Some(T::TextP) => {
                self.pos += 2;
                self.expect_kw(T::Search)?;
                let (kind, owner) = match keyword_id(self.peek()) {
                    Some(T::Parser) => (ObjectType::ObjectTsparser, false),
                    Some(T::Dictionary) => (ObjectType::ObjectTsdictionary, true),
                    Some(T::Template) => (ObjectType::ObjectTstemplate, false),
                    Some(T::Configuration) => (ObjectType::ObjectTsconfiguration, true),
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                let names = self.parse_any_name_nodes()?;
                let next = self.peek();
                match kind {
                    ObjectType::ObjectTsdictionary
                        if next.is_some_and(|t| t.kind == TokenKind::LParen) =>
                    {
                        return self.parse_alter_ts_dictionary(names);
                    }
                    ObjectType::ObjectTsconfiguration
                        if matches!(keyword_id(next), Some(T::AddP | T::Alter | T::Drop)) =>
                    {
                        return self.parse_alter_ts_configuration(names);
                    }
                    _ => {}
                }
                self.parse_alter_forms(
                    kind,
                    AlterTarget::AnyName(names),
                    AlterForms {
                        rename: true,
                        owner,
                        set_schema: true,
                        only: true,
                    },
                )
            }
            Some(T::Tablespace) => {
                self.bump();
                self.parse_alter_tablespace()
            }
            Some(T::LargeP) => {
                self.bump();
                self.parse_alter_large_object()
            }
            Some(T::Server | T::Subscription) => {
                one(self);
                let name = self.parse_col_id()?;
                if object == Some(T::Subscription) {
                    return self.parse_alter_subscription(first, name);
                }
                self.parse_alter_forms(
                    ObjectType::ObjectForeignServer,
                    AlterTarget::Name(name),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: false,
                    },
                )
            }
            Some(T::Foreign)
                if keyword_id(self.peek_nth(2)) == Some(T::DataP)
                    && keyword_id(self.peek_nth(3)) == Some(T::Wrapper) =>
            {
                self.pos += 4;
                let name = self.parse_col_id()?;
                self.parse_alter_forms(
                    ObjectType::ObjectFdw,
                    AlterTarget::Name(name),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: false,
                    },
                )
            }
            _ => Err(self.unsupported(first, "ALTER of this object")),
        }
    }

    // ---- schemas -------------------------------------------------------

    // ---- sequences -----------------------------------------------------

    /// `CreateSeqStmt: CREATE OptTemp SEQUENCE [IF NOT EXISTS]
    /// qualified_name OptSeqOptList` (gram.y 4832), the cursor at
    /// `SEQUENCE`. The `RangeVar` takes the head's persistence (`"t"`,
    /// `"u"`, else `"p"`); `owner_id` 0 (`InvalidOid`).
    fn parse_create_seq(&mut self, head: CreateHead) -> Result<Node> {
        self.bump();
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let mut sequence = self.parse_qualified_name()?;
        sequence.relpersistence = head.persistence.unwrap_or("p").into();
        let options = if self.at_stmt_end() {
            Vec::new()
        } else {
            self.parse_seq_opt_list()?
        };
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateSeqStmt(CreateSeqStmt {
            sequence: Some(sequence),
            options,
            owner_id: 0,
            for_identity: false,
            if_not_exists,
        })))
    }

    /// `ALTER SEQUENCE [IF EXISTS] qualified_name` (the cursor past
    /// `SEQUENCE`) and then:
    /// - `SeqOptList`: `AlterSeqStmt` (gram.y 4857);
    /// - `RENAME TO name`: `RenameStmt` with the `RangeVar` (gram.y 9502);
    /// - `SET SCHEMA name`: `AlterObjectSchemaStmt` (gram.y 10135);
    /// - else `alter_table_cmds` (gram.y 2097: `OWNER TO`, `SET LOGGED`,
    ///   `SET (...)`, `NO FORCE`, ...): an `AlterTableStmt` of
    ///   `OBJECT_SEQUENCE`, read by the table slice
    ///   ([`Parser::parse_alter_table_cmds_stmt`]), which rejects a token
    ///   that starts no command.
    ///
    /// `NO` starts both a `SeqOptElem` and `NO FORCE` / `NO INHERIT`, so
    /// it is the option only before `CYCLE`, `MAXVALUE` or `MINVALUE`.
    /// No `SeqOptElem` starts like an `alter_table_cmd` otherwise
    /// (`OWNED` and `OWNER`, `RESTART` and `RESET` are distinct tokens).
    ///
    /// The forms but `alter_table_cmds` are
    /// [`Parser::parse_alter_seq_stmt`]'s: this frame is under every
    /// expression of a command (parser/ddl/mod.rs, "Stack").
    fn parse_alter_seq(&mut self) -> Result<Node> {
        let missing_ok = self.parse_opt_if_exists();
        let sequence = self.parse_qualified_name()?;
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let seq_opt = starts_seq_opt_elem(self.peek())
            && (first != Some(PgToken::No)
                || matches!(
                    second,
                    Some(PgToken::Cycle | PgToken::Maxvalue | PgToken::Minvalue)
                ));
        let set_schema = first == Some(PgToken::Set) && second == Some(PgToken::Schema);
        if seq_opt || set_schema || first == Some(PgToken::Rename) {
            return self.parse_alter_seq_stmt(sequence, missing_ok, seq_opt);
        }
        let stmt =
            self.parse_alter_table_cmds_stmt(sequence, ObjectType::ObjectSequence, missing_ok);
        self.finished(stmt)
    }

    /// The `AlterSeqStmt` (`seq_opt`), `RENAME TO` and `SET SCHEMA` forms
    /// of [`Parser::parse_alter_seq`], the cursor after the name.
    #[inline(never)]
    fn parse_alter_seq_stmt(
        &mut self,
        sequence: RangeVar,
        missing_ok: bool,
        seq_opt: bool,
    ) -> Result<Node> {
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let stmt = if seq_opt {
            let options = self.parse_seq_opt_list()?;
            node::Node::AlterSeqStmt(AlterSeqStmt {
                sequence: Some(sequence),
                options,
                for_identity: false,
                missing_ok,
            })
        } else if first == Some(PgToken::Rename) && second == Some(PgToken::To) {
            self.pos += 2;
            let newname = self.parse_col_id()?;
            node::Node::RenameStmt(Box::new(RenameStmt {
                relation: Some(sequence),
                missing_ok,
                ..rename_stmt(ObjectType::ObjectSequence, newname)
            }))
        } else if first == Some(PgToken::Set) && second == Some(PgToken::Schema) {
            self.pos += 2;
            let newschema = self.parse_col_id()?;
            node::Node::AlterObjectSchemaStmt(Box::new(AlterObjectSchemaStmt {
                object_type: ObjectType::ObjectSequence.into(),
                relation: Some(sequence),
                object: None,
                newschema,
                missing_ok,
            }))
        } else {
            // `RENAME` with no `TO`: no `alter_table_cmd` starts with
            // `RENAME`, so only `RENAME TO`.
            return Err(self.syntax(self.peek_nth(1)));
        };
        self.finish_stmt()?;
        Ok(node_of(stmt))
    }

    // ---- extensions ----------------------------------------------------

    /// `CreateExtensionStmt: CREATE EXTENSION [IF NOT EXISTS] name opt_with
    /// create_extension_opt_list` (gram.y 5111), the cursor at
    /// `EXTENSION`. Each item a `DefElem` at its keyword: `SCHEMA name`
    /// (`schema`), `VERSION NonReservedWord_or_Sconst` (`new_version`),
    /// `CASCADE` (`cascade`, `true`). `FROM ...` is the action's error
    /// ("CREATE EXTENSION ... FROM is no longer supported", at `FROM`).
    fn parse_create_extension(&mut self) -> Result<Node> {
        self.bump();
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let extname = self.parse_col_id()?;
        self.parse_opt_with();
        let mut options = Vec::new();
        while let Some(token) = self.peek() {
            let location = offset_i32(token.span.start)?;
            let (name, arg) = match keyword_id(Some(token)) {
                Some(PgToken::Schema) => {
                    self.bump();
                    ("schema", string_node(self.parse_col_id()?))
                }
                Some(PgToken::VersionP) => {
                    self.bump();
                    (
                        "new_version",
                        string_node(self.parse_non_reserved_word_or_sconst()?),
                    )
                }
                Some(PgToken::Cascade) => {
                    self.bump();
                    ("cascade", boolean_node(true))
                }
                Some(PgToken::From) => {
                    self.bump();
                    self.parse_non_reserved_word_or_sconst()?;
                    return Err(Error::Syntax {
                        message: "CREATE EXTENSION ... FROM is no longer supported".into(),
                        offset: token.span.start,
                    });
                }
                _ => break,
            };
            options.push(def_elem_node(make_def_elem(
                name.into(),
                Some(arg),
                location,
            )));
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateExtensionStmt(
            CreateExtensionStmt {
                extname,
                if_not_exists,
                options,
            },
        )))
    }

    /// `ALTER EXTENSION name` (the cursor past `EXTENSION`) and `UPDATE
    /// alter_extension_opt_list` (gram.y 5166: `TO
    /// NonReservedWord_or_Sconst`, each a `new_version` `DefElem` at `TO`),
    /// `SET SCHEMA name`, or `ADD` / `DROP` of a member object
    /// ([`Parser::parse_alter_extension_contents`]). These are all of
    /// `ALTER EXTENSION`, so any other token is a syntax error.
    fn parse_alter_extension(&mut self) -> Result<Node> {
        let extname = self.parse_col_id()?;
        match keyword_id(self.peek()) {
            Some(PgToken::Update) => {}
            Some(PgToken::AddP | PgToken::Drop) => {
                return self.parse_alter_extension_contents(extname)
            }
            Some(PgToken::Set) => {
                return self.parse_alter_forms(
                    ObjectType::ObjectExtension,
                    AlterTarget::Name(extname),
                    AlterForms {
                        rename: false,
                        owner: false,
                        set_schema: true,
                        only: true,
                    },
                )
            }
            _ => return Err(self.syntax(self.peek())),
        }
        self.bump();
        let mut options = Vec::new();
        while let Some(to) = self
            .peek()
            .filter(|t| keyword_id(Some(t)) == Some(PgToken::To))
        {
            self.bump();
            let version = self.parse_non_reserved_word_or_sconst()?;
            options.push(def_elem_node(make_def_elem(
                "new_version".into(),
                Some(string_node(version)),
                offset_i32(to.span.start)?,
            )));
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterExtensionStmt(
            AlterExtensionStmt { extname, options },
        )))
    }

    /// `AlterExtensionContentsStmt: ALTER EXTENSION name add_drop <object>`
    /// (gram.y 5196), the cursor at `ADD` (`action` +1) or `DROP` (-1).
    /// The objects are `COMMENT ON`'s, with the same `objtype` and
    /// `object` nodes ([`Parser::parse_comment_object`]), but for the
    /// kinds `COMMENT ON` takes and `ALTER EXTENSION` does not: `COLUMN`,
    /// `CONSTRAINT`, `POLICY`, `RULE`, `TRIGGER` and `LARGE OBJECT`, a
    /// syntax error at that keyword.
    ///
    /// An object can hold an expression (a type modifier of a
    /// `Typename`), so this frame is its own (parser/ddl/mod.rs,
    /// "Stack").
    #[inline(never)]
    fn parse_alter_extension_contents(&mut self, extname: String) -> Result<Node> {
        let action = if self.eat_keyword(PgToken::AddP) {
            1
        } else {
            self.expect_kw(PgToken::Drop)?;
            -1
        };
        let kind = self.peek();
        if matches!(
            keyword_id(kind),
            Some(
                PgToken::Column
                    | PgToken::Constraint
                    | PgToken::Policy
                    | PgToken::Rule
                    | PgToken::Trigger
                    | PgToken::LargeP
            )
        ) {
            return Err(self.syntax(kind));
        }
        let (objtype, object) = self.parse_comment_object()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterExtensionContentsStmt(Box::new(
            AlterExtensionContentsStmt {
                extname,
                action,
                objtype: objtype.into(),
                object: Some(Box::new(object)),
            },
        ))))
    }

    // ---- databases and large objects -------------------------------------

    /// `CreatedbStmt: CREATE DATABASE name opt_with createdb_opt_list`
    /// (gram.y 11276), the cursor at `DATABASE`: the list is `ALTER
    /// DATABASE`'s ([`Parser::parse_createdb_opt_list`], parser/ddl/security.rs).
    fn parse_createdb(&mut self) -> Result<Node> {
        self.bump();
        let dbname = self.parse_col_id()?;
        self.parse_opt_with();
        let options = self.parse_createdb_opt_list()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreatedbStmt(CreatedbStmt {
            dbname,
            options,
        })))
    }

    /// `ALTER LARGE_P OBJECT_P NumericOnly OWNER TO RoleSpec` (gram.y
    /// 10353), the cursor at `LARGE`: an `AlterOwnerStmt` of
    /// `OBJECT_LARGEOBJECT` whose object is the `Integer` or `Float`. It is
    /// the only `ALTER LARGE OBJECT`, so any other token is a syntax error.
    fn parse_alter_large_object(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::ObjectP)?;
        let (oid, _) = self.parse_numeric_only()?;
        self.expect_kw(PgToken::Owner)?;
        self.expect_kw(PgToken::To)?;
        let newowner = self.parse_role_spec()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterOwnerStmt(Box::new(
            AlterOwnerStmt {
                object_type: ObjectType::ObjectLargeobject.into(),
                relation: None,
                object: Some(Box::new(oid.into_node())),
                newowner: Some(newowner),
            },
        ))))
    }

    // ---- subscriptions -------------------------------------------------

    /// `CreateSubscriptionStmt: CREATE SUBSCRIPTION name CONNECTION Sconst
    /// PUBLICATION name_list opt_definition` (gram.y 10715), the cursor at
    /// `SUBSCRIPTION`. `opt_definition: WITH definition | EMPTY`.
    fn parse_create_subscription(&mut self) -> Result<Node> {
        self.bump();
        let subname = self.parse_col_id()?;
        self.expect_kw(PgToken::Connection)?;
        let (conninfo, _) = self.parse_sconst()?;
        self.expect_kw(PgToken::Publication)?;
        let publication = self.parse_name_list()?;
        let options = self.parse_opt_definition()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateSubscriptionStmt(
            CreateSubscriptionStmt {
                subname,
                conninfo,
                publication,
                options,
            },
        )))
    }

    /// `AlterSubscriptionStmt` (gram.y 10734) after `ALTER SUBSCRIPTION
    /// name` (`alter` is the `ALTER` token): `SET definition`
    /// (`ALTER_SUBSCRIPTION_OPTIONS`), `CONNECTION Sconst`, `REFRESH
    /// PUBLICATION opt_definition`, `ADD|DROP|SET PUBLICATION name_list
    /// opt_definition`, `ENABLE` / `DISABLE` (an `enabled` `DefElem` at
    /// the `ALTER`, `@1`), `SKIP definition`; or `RENAME TO` / `OWNER TO`
    /// ([`Parser::parse_alter_forms`]). These are all of `ALTER
    /// SUBSCRIPTION`, so any other token is a syntax error.
    fn parse_alter_subscription(&mut self, alter: &Token, subname: String) -> Result<Node> {
        use crate::protobuf::{AlterSubscriptionStmt, AlterSubscriptionType as K};
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let mut stmt = AlterSubscriptionStmt {
            subname,
            ..AlterSubscriptionStmt::default()
        };
        let enabled = |boolval: bool| -> Result<Vec<Node>> {
            Ok(vec![def_elem_node(make_def_elem(
                "enabled".into(),
                Some(boolean_node(boolval)),
                offset_i32(alter.span.start)?,
            ))])
        };
        let kind = match (first, second) {
            (Some(PgToken::Rename | PgToken::Owner), _) => {
                let name = std::mem::take(&mut stmt.subname);
                return self.parse_alter_forms(
                    ObjectType::ObjectSubscription,
                    AlterTarget::Name(name),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: true,
                    },
                );
            }
            (Some(PgToken::Set), Some(PgToken::Publication))
            | (Some(PgToken::AddP | PgToken::Drop), _) => {
                let kind = match first {
                    Some(PgToken::Set) => K::AlterSubscriptionSetPublication,
                    Some(PgToken::AddP) => K::AlterSubscriptionAddPublication,
                    _ => K::AlterSubscriptionDropPublication,
                };
                self.bump();
                self.expect_kw(PgToken::Publication)?;
                stmt.publication = self.parse_name_list()?;
                stmt.options = self.parse_opt_definition()?;
                kind
            }
            (Some(PgToken::Set), _) => {
                self.bump();
                stmt.options = self.parse_definition()?;
                K::AlterSubscriptionOptions
            }
            (Some(PgToken::Connection), _) => {
                self.bump();
                stmt.conninfo = self.parse_sconst()?.0;
                K::AlterSubscriptionConnection
            }
            (Some(PgToken::Refresh), _) => {
                self.bump();
                self.expect_kw(PgToken::Publication)?;
                stmt.options = self.parse_opt_definition()?;
                K::AlterSubscriptionRefresh
            }
            (Some(PgToken::EnableP), _) => {
                self.bump();
                stmt.options = enabled(true)?;
                K::AlterSubscriptionEnabled
            }
            (Some(PgToken::DisableP), _) => {
                self.bump();
                stmt.options = enabled(false)?;
                K::AlterSubscriptionEnabled
            }
            (Some(PgToken::Skip), _) => {
                self.bump();
                stmt.options = self.parse_definition()?;
                K::AlterSubscriptionSkip
            }
            _ => return Err(self.syntax(self.peek())),
        };
        stmt.kind = kind.into();
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterSubscriptionStmt(stmt)))
    }

    // ---- collations, conversions, text search, access methods --------

    /// A `DefineStmt` of `kind` for `defnames` with `definition`.
    fn define_stmt(
        kind: ObjectType,
        defnames: Vec<Node>,
        definition: Vec<Node>,
        if_not_exists: bool,
    ) -> Node {
        node_of(node::Node::DefineStmt(crate::protobuf::DefineStmt {
            kind: kind.into(),
            oldstyle: false,
            defnames,
            args: Vec::new(),
            definition,
            if_not_exists,
            replace: false,
        }))
    }

    /// `CREATE COLLATION [IF NOT EXISTS] any_name definition | FROM
    /// any_name` (gram.y 6372 to 6413, the cursor at `COLLATION`): a
    /// `DefineStmt` `OBJECT_COLLATION`; `FROM` is one `from` `DefElem`
    /// whose argument is the `List` of names, at the name after `FROM`
    /// (`@5`).
    fn parse_create_collation(&mut self) -> Result<Node> {
        self.bump();
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let defnames = self.parse_any_name_nodes()?;
        let definition = if self.eat_keyword(PgToken::From) {
            let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
            let from = self.parse_any_name_nodes()?;
            vec![def_elem_node(make_def_elem(
                "from".into(),
                Some(list_node(from)),
                location,
            ))]
        } else {
            self.parse_definition()?
        };
        self.finish_stmt()?;
        Ok(Self::define_stmt(
            ObjectType::ObjectCollation,
            defnames,
            definition,
            if_not_exists,
        ))
    }

    /// `ALTER COLLATION any_name` (the cursor past the name) and `REFRESH
    /// VERSION_P` (`AlterCollationStmt`, gram.y 11468), `RENAME TO`,
    /// `OWNER TO` or `SET SCHEMA`. These are all of `ALTER COLLATION`, so
    /// any other token is a syntax error.
    fn parse_alter_collation(&mut self, collname: Vec<Node>) -> Result<Node> {
        if !self.eat_keyword(PgToken::Refresh) {
            return self.parse_alter_forms(
                ObjectType::ObjectCollation,
                AlterTarget::AnyName(collname),
                AlterForms {
                    only: true,
                    ..ALL_FORMS
                },
            );
        }
        self.expect_kw(PgToken::VersionP)?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterCollationStmt(
            AlterCollationStmt { collname },
        )))
    }

    /// `AlterTSDictionaryStmt: ALTER TEXT_P SEARCH DICTIONARY any_name
    /// definition` (gram.y 11608), the cursor at the `(`. A `def_arg` can
    /// hold an expression (a `func_type`'s type modifiers), so this frame
    /// is its own (parser/ddl/mod.rs, "Stack").
    #[inline(never)]
    fn parse_alter_ts_dictionary(&mut self, dictname: Vec<Node>) -> Result<Node> {
        let options = self.parse_definition()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterTsdictionaryStmt(
            AlterTsDictionaryStmt { dictname, options },
        )))
    }

    /// `AlterTSConfigurationStmt` (gram.y 11619), the cursor at `ADD`,
    /// `ALTER` or `DROP` after `ALTER TEXT SEARCH CONFIGURATION any_name`,
    /// and then `MAPPING`:
    /// - `ADD MAPPING FOR name_list any_with any_name_list`
    ///   (`ALTER_TSCONFIG_ADD_MAPPING`);
    /// - `ALTER MAPPING FOR name_list any_with any_name_list`
    ///   (`ALTER_TSCONFIG_ALTER_MAPPING_FOR_TOKEN`, `override`);
    /// - `ALTER MAPPING [FOR name_list] REPLACE any_name any_with any_name`
    ///   (`ALTER_TSCONFIG_REPLACE_DICT[_FOR_TOKEN]`, `replace`): `dicts` is
    ///   the two names, a `List` each;
    /// - `DROP MAPPING [IF EXISTS] FOR name_list`
    ///   (`ALTER_TSCONFIG_DROP_MAPPING`, `missing_ok` for `IF EXISTS`).
    ///
    /// `tokentype` is the `name_list`'s `String`s, `dicts` of an
    /// `any_name_list` one `List` per name. `any_with` is `WITH` or
    /// `WITH_LA` (`WITH time`).
    fn parse_alter_ts_configuration(&mut self, cfgname: Vec<Node>) -> Result<Node> {
        use crate::protobuf::AlterTsConfigType as K;
        let action = keyword_id(self.peek());
        self.bump();
        self.expect_kw(PgToken::Mapping)?;
        let mut stmt = AlterTsConfigurationStmt {
            cfgname,
            ..AlterTsConfigurationStmt::default()
        };
        let kind = match action {
            Some(PgToken::AddP) => {
                self.expect_kw(PgToken::For)?;
                stmt.tokentype = self.parse_name_list()?;
                self.expect_any_with()?;
                stmt.dicts = self.parse_any_name_list()?;
                K::AlterTsconfigAddMapping
            }
            Some(PgToken::Alter) => {
                let for_token = !self.at_keyword(PgToken::Replace);
                if for_token {
                    self.expect_kw(PgToken::For)?;
                    stmt.tokentype = self.parse_name_list()?;
                }
                if self.eat_keyword(PgToken::Replace) {
                    let old = list_node(self.parse_any_name_nodes()?);
                    self.expect_any_with()?;
                    let new = list_node(self.parse_any_name_nodes()?);
                    stmt.dicts = vec![old, new];
                    stmt.replace = true;
                    if for_token {
                        K::AlterTsconfigReplaceDictForToken
                    } else {
                        K::AlterTsconfigReplaceDict
                    }
                } else {
                    self.expect_any_with()?;
                    stmt.dicts = self.parse_any_name_list()?;
                    stmt.r#override = true;
                    K::AlterTsconfigAlterMappingForToken
                }
            }
            _ => {
                if self.eat_keyword(PgToken::IfP) {
                    self.expect_kw(PgToken::Exists)?;
                    stmt.missing_ok = true;
                }
                self.expect_kw(PgToken::For)?;
                stmt.tokentype = self.parse_name_list()?;
                K::AlterTsconfigDropMapping
            }
        };
        stmt.kind = kind.into();
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterTsconfigurationStmt(stmt)))
    }

    /// `any_with: WITH | WITH_LA` (gram.y 11691) at the cursor, and move
    /// past it; else a syntax error there.
    fn expect_any_with(&mut self) -> Result<()> {
        if self.parse_opt_with() {
            Ok(())
        } else {
            Err(self.syntax(self.peek()))
        }
    }

    /// `CreateConversionStmt: CREATE opt_default CONVERSION any_name FOR
    /// Sconst TO Sconst FROM any_name` (gram.y 11705), the cursor at
    /// `DEFAULT` or `CONVERSION`.
    fn parse_create_conversion(&mut self) -> Result<Node> {
        let def = self.eat_keyword(PgToken::Default);
        self.expect_kw(PgToken::ConversionP)?;
        let conversion_name = self.parse_any_name_nodes()?;
        self.expect_kw(PgToken::For)?;
        let (for_encoding_name, _) = self.parse_sconst()?;
        self.expect_kw(PgToken::To)?;
        let (to_encoding_name, _) = self.parse_sconst()?;
        self.expect_kw(PgToken::From)?;
        let func_name = self.parse_any_name_nodes()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateConversionStmt(
            crate::protobuf::CreateConversionStmt {
                conversion_name,
                for_encoding_name,
                to_encoding_name,
                func_name,
                def,
            },
        )))
    }

    /// `CREATE TEXT SEARCH PARSER|DICTIONARY|TEMPLATE|CONFIGURATION
    /// any_name definition` (gram.y 6320 to 6360), the cursor at `TEXT`: a
    /// `DefineStmt` of that kind.
    fn parse_create_text_search(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Search)?;
        let kind = match keyword_id(self.peek()) {
            Some(PgToken::Parser) => ObjectType::ObjectTsparser,
            Some(PgToken::Dictionary) => ObjectType::ObjectTsdictionary,
            Some(PgToken::Template) => ObjectType::ObjectTstemplate,
            Some(PgToken::Configuration) => ObjectType::ObjectTsconfiguration,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        let defnames = self.parse_any_name_nodes()?;
        let definition = self.parse_definition()?;
        self.finish_stmt()?;
        Ok(Self::define_stmt(kind, defnames, definition, false))
    }

    /// `CreateAmStmt: CREATE ACCESS METHOD name TYPE_P am_type HANDLER
    /// handler_name` (gram.y 5877), the cursor at `ACCESS`: `amtype` `"i"`
    /// for `INDEX`, `"t"` for `TABLE`; `handler_name: name [attrs]`, the
    /// names as `String`s.
    fn parse_create_am(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Method)?;
        let amname = self.parse_col_id()?;
        self.expect_kw(PgToken::TypeP)?;
        let amtype = match keyword_id(self.peek()) {
            Some(PgToken::Index) => "i",
            Some(PgToken::Table) => "t",
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        self.expect_kw(PgToken::Handler)?;
        let handler_name = self.parse_any_name_nodes()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateAmStmt(
            crate::protobuf::CreateAmStmt {
                amname,
                handler_name,
                amtype: amtype.into(),
            },
        )))
    }

    // ---- REFRESH -------------------------------------------------------

    /// `RefreshMatViewStmt: REFRESH MATERIALIZED VIEW opt_concurrently
    /// qualified_name opt_with_data` (gram.y 4811): `skip_data` for `WITH
    /// NO DATA`; `WITH DATA` and nothing are the same tree.
    /// `CONCURRENTLY` is a type_func_name keyword, so never the name.
    pub(super) fn parse_refresh_mat_view(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Materialized)?;
        self.expect_kw(PgToken::View)?;
        let concurrent = self.eat_keyword(PgToken::Concurrently);
        let relation = self.parse_qualified_name()?;
        let skip_data = self.read_skip_data()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::RefreshMatViewStmt(
            RefreshMatViewStmt {
                concurrent,
                skip_data,
                relation: Some(relation),
            },
        )))
    }
}
