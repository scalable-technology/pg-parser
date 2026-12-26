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
//! - `CREATE SCHEMA` with no schema elements, `ALTER SCHEMA ... RENAME TO
//!   | OWNER TO`;
//! - `CREATE [TEMP|UNLOGGED] SEQUENCE`, `ALTER SEQUENCE ... SeqOptList |
//!   RENAME TO | SET SCHEMA` (parser/ddl/seqopt.rs) and `ALTER SEQUENCE
//!   ... alter_table_cmds` (the table slice's command reader);
//! - `CREATE EXTENSION`, `ALTER EXTENSION ... UPDATE [TO v] | SET SCHEMA`;
//! - `CREATE SUBSCRIPTION`, `ALTER SUBSCRIPTION`, `DROP SUBSCRIPTION`;
//! - `CREATE COLLATION`, `CREATE [DEFAULT] CONVERSION`, `CREATE TEXT
//!   SEARCH ...`, `CREATE ACCESS METHOD`;
//! - `REFRESH MATERIALIZED VIEW`;
//! - `RENAME TO`, `OWNER TO` and `SET SCHEMA` of the objects named by an
//!   `any_name` or a `name` ([`AlterTarget`]);
//! - types, enums and domains: schema_obj_type.rs; `CREATE INDEX`:
//!   schema_obj_index.rs; `DROP`: schema_obj_drop.rs.
//!
//! **Not built (Unsupported, never Ok).** Schema elements (`CREATE SCHEMA
//! a CREATE TABLE ...`) and every other statement of the family:
//! Unsupported at the token where it leaves what is built.

#[path = "schema_obj_drop.rs"]
mod drop;
#[path = "schema_obj_index.rs"]
mod index;
#[path = "schema_obj_type.rs"]
mod types;

use super::super::{offset_i32, Parser};
use super::common::{def_elem_node, keyword_id, list_node, make_def_elem, string_node, CreateHead};
use super::seqopt::starts_seq_opt_elem;
use crate::error::{Error, Result};
use crate::lexer::Token;
use crate::protobuf::{
    node, AlterExtensionStmt, AlterObjectSchemaStmt, AlterOwnerStmt, AlterSeqStmt, Boolean,
    CreateExtensionStmt, CreateSchemaStmt, CreateSeqStmt, CreateSubscriptionStmt, DropBehavior,
    Node, ObjectType, RangeVar, RefreshMatViewStmt, RenameStmt, Token as PgToken,
};

/// A node of `stmt`.
pub(in crate::parser) fn stmt_node(stmt: node::Node) -> Node {
    Node { node: Some(stmt) }
}

/// The object an `ALTER ... RENAME TO | OWNER TO | SET SCHEMA` names, as
/// gram.y's `RenameStmt`, `AlterOwnerStmt` and `AlterObjectSchemaStmt`
/// put it in the tree.
#[derive(Debug, Clone)]
pub(in crate::parser) enum AlterTarget {
    /// An `any_name` (`TYPE`, `DOMAIN`, `COLLATION`, `CONVERSION`,
    /// `STATISTICS`, `TEXT SEARCH ...`): `object` is a `List` of `String`s.
    AnyName(Vec<Node>),
    /// A `name` (`SERVER`, `PUBLICATION`, `SUBSCRIPTION`, `FOREIGN DATA
    /// WRAPPER`, `EXTENSION`): `object` is a `String`.
    Name(String),
    /// A `name` that `RenameStmt` holds in `subname` (`SCHEMA`,
    /// `TABLESPACE`); `AlterOwnerStmt` holds it as a `String` `object`.
    SubName(String),
}

impl AlterTarget {
    fn object(&self) -> Node {
        match self {
            AlterTarget::AnyName(names) => list_node(names.clone()),
            AlterTarget::Name(name) | AlterTarget::SubName(name) => string_node(name.clone()),
        }
    }
}

/// Which of `RENAME TO`, `OWNER TO` and `SET SCHEMA` an object takes.
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct AlterForms {
    pub(in crate::parser) rename: bool,
    pub(in crate::parser) owner: bool,
    pub(in crate::parser) set_schema: bool,
    /// The object has no other `ALTER` form (`SCHEMA`), so any other
    /// token after its name is a syntax error, not Unsupported.
    pub(in crate::parser) only: bool,
}

/// `RENAME TO`, `OWNER TO` and `SET SCHEMA` (a `TYPE`, `DOMAIN`,
/// `COLLATION`, `CONVERSION`, `STATISTICS`).
pub(in crate::parser) const ALL_FORMS: AlterForms = AlterForms {
    rename: true,
    owner: true,
    set_schema: true,
    only: false,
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
                    | PgToken::Collation
                    | PgToken::ConversionP
                    | PgToken::Default
                    | PgToken::TextP
                    | PgToken::Access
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
            Some(T::Collation | T::ConversionP | T::Statistics) => {
                one(self);
                let kind = match object {
                    Some(T::Collation) => ObjectType::ObjectCollation,
                    Some(T::ConversionP) => ObjectType::ObjectConversion,
                    _ => ObjectType::ObjectStatisticExt,
                };
                if kind == ObjectType::ObjectStatisticExt && self.at_if_exists() {
                    // `ALTER STATISTICS IF EXISTS any_name SET STATISTICS`.
                    return Err(self.unsupported_here("ALTER STATISTICS IF EXISTS"));
                }
                let names = self.parse_any_name_nodes()?;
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
                self.parse_alter_forms(
                    kind,
                    AlterTarget::AnyName(names),
                    AlterForms {
                        rename: true,
                        owner,
                        set_schema: true,
                        only: false,
                    },
                )
            }
            Some(T::Server | T::Publication | T::Subscription | T::Tablespace) => {
                one(self);
                let name = self.parse_col_id()?;
                let (kind, target) = match object {
                    Some(T::Server) => (ObjectType::ObjectForeignServer, AlterTarget::Name(name)),
                    Some(T::Publication) => {
                        (ObjectType::ObjectPublication, AlterTarget::Name(name))
                    }
                    Some(T::Subscription) => return self.parse_alter_subscription(first, name),
                    _ => (ObjectType::ObjectTablespace, AlterTarget::SubName(name)),
                };
                self.parse_alter_forms(
                    kind,
                    target,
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

    /// Unsupported at the cursor (or the end of input).
    pub(in crate::parser) fn unsupported_here(&self, context: &str) -> Error {
        match self.peek() {
            Some(t) => self.unsupported(t, context),
            None => self.syntax(None),
        }
    }

    /// Whether `IF EXISTS` is at the cursor.
    fn at_if_exists(&self) -> bool {
        keyword_id(self.peek()) == Some(PgToken::IfP)
            && keyword_id(self.peek_nth(1)) == Some(PgToken::Exists)
    }

    /// After `ALTER <object> <name>`: `RENAME TO name` (gram.y 9278,
    /// `RenameStmt`), `OWNER TO RoleSpec` (gram.y 10290, `AlterOwnerStmt`)
    /// or `SET SCHEMA name` (gram.y 9954, `AlterObjectSchemaStmt`), each
    /// only if `forms` names it, and then the end of the statement. Any
    /// other token there may start an `ALTER` form not built here (`ALTER
    /// TYPE a ADD ATTRIBUTE`, `ALTER SERVER s OPTIONS (...)`), so it is
    /// Unsupported, and so is a form the object does not take.
    ///
    /// The oracle (`ALTER SCHEMA a RENAME TO b`, `ALTER SERVER a RENAME TO
    /// b`, `ALTER TYPE a OWNER TO r`): `RenameStmt` holds the name in
    /// `subname` for `SCHEMA` and `TABLESPACE`, else as `object`;
    /// `relation_type` is `OBJECT_ACCESS_METHOD` (the zero of the C enum)
    /// and `behavior` `DROP_RESTRICT`.
    pub(in crate::parser) fn parse_alter_forms(
        &mut self,
        kind: ObjectType,
        target: AlterTarget,
        forms: AlterForms,
    ) -> Result<Node> {
        let first = keyword_id(self.peek());
        let second = keyword_id(self.peek_nth(1));
        let stmt = match (first, second) {
            (Some(PgToken::Rename), Some(PgToken::To)) if forms.rename => {
                self.pos += 2;
                let newname = self.parse_col_id()?;
                let (object, subname) = match &target {
                    AlterTarget::SubName(name) => (None, name.clone()),
                    _ => (Some(Box::new(target.object())), String::new()),
                };
                node::Node::RenameStmt(Box::new(RenameStmt {
                    rename_type: kind.into(),
                    relation_type: ObjectType::ObjectAccessMethod.into(),
                    relation: None,
                    object,
                    subname,
                    newname,
                    behavior: DropBehavior::DropRestrict.into(),
                    missing_ok: false,
                }))
            }
            (Some(PgToken::Owner), _) if forms.owner => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newowner = self.parse_role_spec()?;
                node::Node::AlterOwnerStmt(Box::new(AlterOwnerStmt {
                    object_type: kind.into(),
                    relation: None,
                    object: Some(Box::new(target.object())),
                    newowner: Some(newowner),
                }))
            }
            (Some(PgToken::Set), Some(PgToken::Schema)) if forms.set_schema => {
                self.pos += 2;
                let newschema = self.parse_col_id()?;
                node::Node::AlterObjectSchemaStmt(Box::new(AlterObjectSchemaStmt {
                    object_type: kind.into(),
                    relation: None,
                    object: Some(Box::new(target.object())),
                    newschema,
                    missing_ok: false,
                }))
            }
            (Some(PgToken::Rename | PgToken::Set), _) if forms.only => {
                return Err(self.syntax(self.peek_nth(1)))
            }
            _ if forms.only => return Err(self.syntax(self.peek())),
            _ => return Err(self.unsupported_here("ALTER form")),
        };
        self.finish_stmt()?;
        Ok(stmt_node(stmt))
    }

    // ---- schemas -------------------------------------------------------

    /// `CreateSchemaStmt` (gram.y 1526) after `CREATE` (the cursor is at
    /// `SCHEMA`): `CREATE SCHEMA [IF NOT EXISTS] ColId`, or `CREATE SCHEMA
    /// [IF NOT EXISTS] [ColId] AUTHORIZATION RoleSpec`. `AUTHORIZATION` is
    /// a type_func_name keyword, so no `ColId`: right after `SCHEMA` (or
    /// `IF NOT EXISTS`) it starts the second form with no name.
    ///
    /// `OptSchemaEltList` (a `CREATE TABLE`, `INDEX`, `SEQUENCE`,
    /// `TRIGGER`, `VIEW` or a `GRANT` after the head) is other slices'
    /// statements: Unsupported at its first token (the oracle builds the
    /// elements, or rejects them after `IF NOT EXISTS`). Only `CREATE` and
    /// `GRANT` start one; any other token there is a syntax error.
    fn parse_create_schema(&mut self) -> Result<Node> {
        self.bump();
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let mut schemaname = String::new();
        if !self.at_keyword(PgToken::Authorization) {
            schemaname = self.parse_col_id()?;
        }
        let authrole = if self.eat_keyword(PgToken::Authorization) {
            Some(self.parse_role_spec()?)
        } else {
            None
        };
        if matches!(
            keyword_id(self.peek()),
            Some(PgToken::Create | PgToken::Grant)
        ) {
            return Err(self.unsupported_here("schema element"));
        }
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::CreateSchemaStmt(CreateSchemaStmt {
            schemaname,
            authrole,
            schema_elts: Vec::new(),
            if_not_exists,
        })))
    }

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
        Ok(stmt_node(node::Node::CreateSeqStmt(CreateSeqStmt {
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
                rename_type: ObjectType::ObjectSequence.into(),
                relation_type: ObjectType::ObjectAccessMethod.into(),
                relation: Some(sequence),
                object: None,
                subname: String::new(),
                newname,
                behavior: DropBehavior::DropRestrict.into(),
                missing_ok,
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
        } else if first == Some(PgToken::Rename) {
            // No `alter_table_cmd` starts with `RENAME`: only `RENAME TO`.
            return Err(self.syntax(self.peek_nth(1)));
        } else {
            let stmt =
                self.parse_alter_table_cmds_stmt(sequence, ObjectType::ObjectSequence, missing_ok)?;
            self.finish_stmt()?;
            return Ok(stmt);
        };
        self.finish_stmt()?;
        Ok(stmt_node(stmt))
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
                    (
                        "cascade",
                        stmt_node(node::Node::Boolean(Boolean { boolval: true })),
                    )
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
        Ok(stmt_node(node::Node::CreateExtensionStmt(
            CreateExtensionStmt {
                extname,
                if_not_exists,
                options,
            },
        )))
    }

    /// `ALTER EXTENSION name` (the cursor past `EXTENSION`) and `UPDATE
    /// alter_extension_opt_list` (gram.y 5166: `TO
    /// NonReservedWord_or_Sconst`, each a `new_version` `DefElem` at `TO`)
    /// or `SET SCHEMA name`. `ADD` and `DROP` of a member object
    /// (`AlterExtensionContentsStmt`) are Unsupported.
    fn parse_alter_extension(&mut self) -> Result<Node> {
        let extname = self.parse_col_id()?;
        if !self.at_keyword(PgToken::Update) {
            return self.parse_alter_forms(
                ObjectType::ObjectExtension,
                AlterTarget::Name(extname),
                AlterForms {
                    rename: false,
                    owner: false,
                    set_schema: true,
                    only: false,
                },
            );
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
        Ok(stmt_node(node::Node::AlterExtensionStmt(
            AlterExtensionStmt { extname, options },
        )))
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
        Ok(stmt_node(node::Node::CreateSubscriptionStmt(
            CreateSubscriptionStmt {
                subname,
                conninfo,
                publication,
                options,
            },
        )))
    }

    /// `opt_definition: WITH definition | EMPTY` (gram.y 4171). Only `WITH`
    /// is the clause (`WITH_LA` is `WITH` before `TIME` or `ORDINALITY`,
    /// which no `(` follows).
    pub(in crate::parser) fn parse_opt_definition(&mut self) -> Result<Vec<Node>> {
        if self.eat_keyword(PgToken::With) {
            return self.parse_definition();
        }
        Ok(Vec::new())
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
                Some(stmt_node(node::Node::Boolean(Boolean { boolval }))),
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
        Ok(stmt_node(node::Node::AlterSubscriptionStmt(stmt)))
    }

    // ---- collations, conversions, text search, access methods --------

    /// A `DefineStmt` of `kind` for `defnames` with `definition`.
    fn define_stmt(
        kind: ObjectType,
        defnames: Vec<Node>,
        definition: Vec<Node>,
        if_not_exists: bool,
    ) -> Node {
        stmt_node(node::Node::DefineStmt(crate::protobuf::DefineStmt {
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
        Ok(stmt_node(node::Node::CreateConversionStmt(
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
        Ok(stmt_node(node::Node::CreateAmStmt(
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
    fn parse_refresh_mat_view(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Materialized)?;
        self.expect_kw(PgToken::View)?;
        let concurrent = self.eat_keyword(PgToken::Concurrently);
        let relation = self.parse_qualified_name()?;
        let mut skip_data = false;
        if self.eat_keyword(PgToken::With) {
            skip_data = self.eat_keyword(PgToken::No);
            self.expect_kw(PgToken::DataP)?;
        }
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::RefreshMatViewStmt(
            RefreshMatViewStmt {
                concurrent,
                skip_data,
                relation: Some(relation),
            },
        )))
    }
}

/// `makeRangeVarFromAnyName` (gram.y 19198) of `names` at `location`:
/// `relname`, `schemaname`, `catalogname` from the last name back, `inh`
/// false, `relpersistence` `"p"`. More than three names is the action's
/// error at `offset` ("improper qualified name (too many dotted names):
/// a.b.c.d").
pub(in crate::parser) fn range_var_from_any_name(
    names: &[String],
    location: i32,
    offset: usize,
) -> Result<RangeVar> {
    let mut range_var = RangeVar {
        inh: false,
        relpersistence: "p".into(),
        location,
        ..RangeVar::default()
    };
    match names {
        [rel] => range_var.relname = rel.clone(),
        [schema, rel] => {
            range_var.schemaname = schema.clone();
            range_var.relname = rel.clone();
        }
        [catalog, schema, rel] => {
            range_var.catalogname = catalog.clone();
            range_var.schemaname = schema.clone();
            range_var.relname = rel.clone();
        }
        _ => {
            return Err(Error::Syntax {
                message: format!(
                    "improper qualified name (too many dotted names): {}",
                    names.join(".")
                ),
                offset,
            })
        }
    }
    Ok(range_var)
}
