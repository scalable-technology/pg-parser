//! Routine statements (M4a-5): functions, procedures and routines, and
//! triggers.
//!
//! Built whole:
//! - `CREATE [OR REPLACE] FUNCTION` and `PROCEDURE` (`CreateFunctionStmt`,
//!   gram.y 8258), with every `createfunc_opt_item` and a `RETURN a_expr`
//!   body (parser/ddl/routine_function.rs);
//! - `CREATE [OR REPLACE] [CONSTRAINT] TRIGGER` (`CreateTrigStmt`, gram.y
//!   5900; parser/ddl/routine_trigger.rs);
//! - `DROP FUNCTION|PROCEDURE|ROUTINE [IF EXISTS] ...` (`RemoveFuncStmt`,
//!   gram.y 8868) and `DROP TRIGGER|RULE [IF EXISTS] name ON any_name`
//!   (`DropStmt`, gram.y 6859);
//! - `ALTER FUNCTION|PROCEDURE|ROUTINE function_with_argtypes` and its
//!   options (`AlterFunctionStmt`, gram.y 8813), `RENAME TO` (gram.y
//!   9348), `OWNER TO` (gram.y 10335), `SET SCHEMA` (gram.y 10005) and
//!   `[NO] DEPENDS ON EXTENSION` (gram.y 9880);
//! - `ALTER TRIGGER name ON qualified_name RENAME TO` (gram.y 9741) and
//!   `[NO] DEPENDS ON EXTENSION` (gram.y 9911), and `ALTER RULE ... RENAME
//!   TO` (gram.y 9730);
//! - event triggers: `CREATE`, `ALTER` and `DROP EVENT TRIGGER`, and the
//!   `ALTER` and `DROP` forms of `[PROCEDURAL] LANGUAGE`
//!   (parser/ddl/routine_event.rs).
//!
//! Not built (Unsupported at the statement's first token): aggregates,
//! operators (and their classes and families), casts, transforms,
//! `CREATE LANGUAGE`, `CREATE RULE`, and the `ALTER` and `DROP` forms of
//! those not listed above; a `BEGIN ATOMIC` body (Unsupported at `BEGIN`:
//! it holds statements, Wave 2).
//!
//! No routine object takes `OptTemp`: `CREATE TEMP FUNCTION`, `CREATE
//! UNLOGGED PROCEDURE`, `CREATE TEMP TRIGGER`, `CREATE TEMP AGGREGATE`,
//! ... are the oracle's syntax errors at the object keyword, and so are
//! `CREATE OR REPLACE OPERATOR`, `CAST` and `EVENT TRIGGER`.

#[path = "routine_event.rs"]
mod event;
#[path = "routine_function.rs"]
mod function;
#[path = "routine_trigger.rs"]
mod trigger;

use super::super::names::is_col_id;
use super::super::Parser;
use super::common::{keyword_id, list_node, string_node};
use super::signature::object_with_args_node;
use crate::error::Result;
use crate::lexer::Token;
use crate::protobuf::{
    node, AlterFunctionStmt, AlterObjectDependsStmt, AlterObjectSchemaStmt, AlterOwnerStmt,
    DropBehavior, DropStmt, Node, ObjectType, ObjectWithArgs, RangeVar, RenameStmt,
    String as PgString, Token as PgToken,
};

/// A `DropStmt` node, never `CONCURRENTLY`.
fn drop_stmt(
    remove_type: ObjectType,
    objects: Vec<Node>,
    behavior: DropBehavior,
    missing_ok: bool,
) -> Node {
    Node {
        node: Some(node::Node::DropStmt(DropStmt {
            objects,
            remove_type: remove_type.into(),
            behavior: behavior.into(),
            missing_ok,
            concurrent: false,
        })),
    }
}

/// A `RenameStmt` node as `makeNode` leaves the fields gram.y does not
/// set: `relationType` `OBJECT_ACCESS_METHOD` and `behavior`
/// `DROP_RESTRICT` (both C's 0; the oracle prints them).
fn rename_stmt(
    rename_type: ObjectType,
    relation: Option<RangeVar>,
    object: Option<Node>,
    subname: String,
    newname: String,
) -> Node {
    Node {
        node: Some(node::Node::RenameStmt(Box::new(RenameStmt {
            rename_type: rename_type.into(),
            relation_type: ObjectType::ObjectAccessMethod.into(),
            relation,
            object: object.map(Box::new),
            subname,
            newname,
            behavior: DropBehavior::DropRestrict.into(),
            missing_ok: false,
        }))),
    }
}

impl<'a> Parser<'a> {
    /// A routine statement at the cursor (its first token): the entry the
    /// router calls (parser/ddl/mod.rs) for `CREATE`, `ALTER` and `DROP`
    /// of the objects routine.rs owns.
    pub(in crate::parser) fn parse_routine_stmt(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(first)) {
            Some(PgToken::Create) => self.parse_routine_create(first),
            Some(PgToken::Alter) => self.parse_routine_alter(first),
            Some(PgToken::Drop) => self.parse_routine_drop(first),
            _ => Err(self.unsupported(first, "routine statement")),
        }
    }

    /// `CREATE [OR REPLACE] [OptTemp] <object>` at `first`. `OptTemp` is a
    /// syntax error at the object keyword for every routine object, and
    /// `OR REPLACE` for `OPERATOR`, `CAST` and `EVENT` (the oracle).
    fn parse_routine_create(&mut self, first: &'a Token) -> Result<Node> {
        let head = self.read_create_head();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        if head.persistence.is_some() {
            return Err(self.syntax(Some(object)));
        }
        match keyword_id(Some(object)) {
            Some(PgToken::Function | PgToken::Procedure) => {
                self.parse_create_function(head.or_replace)
            }
            Some(PgToken::Trigger | PgToken::Constraint) => {
                self.parse_create_trigger(first, head.or_replace)
            }
            Some(PgToken::Operator | PgToken::Cast | PgToken::Event) if head.or_replace => {
                Err(self.syntax(Some(object)))
            }
            Some(PgToken::Event) => self.parse_create_event_trigger(),
            _ => Err(self.unsupported(first, "routine statement")),
        }
    }

    /// `func_name: type_function_name | ColId indirection` (gram.y 17178),
    /// for `CREATE FUNCTION` and a trigger's `EXECUTE FUNCTION`: its
    /// `String` nodes ([`Parser::func_name_end`]: `check_func_name` takes
    /// only `.attr_name` parts, so a `.*` or `[` after the name is left
    /// for the caller, which needs `(` there). A col_name keyword alone is
    /// no `func_name`: the syntax error is at the token after it (the
    /// oracle, `CREATE FUNCTION int()` at the `(`); any other token that
    /// starts none, at it.
    fn parse_func_name(&mut self) -> Result<Vec<Node>> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let Some(end) = self.func_name_end() else {
            let at = if is_col_id(&first.kind) {
                self.peek_nth(1)
            } else {
                Some(first)
            };
            return Err(self.syntax(at));
        };
        let mut names = Vec::new();
        let mut at = self.pos;
        while at < end {
            if let Some(t) = self.tokens.get(at) {
                names.push(string_node(self.name_value(t)?));
            }
            at += 2;
        }
        self.pos = end;
        Ok(names)
    }

    // ---- DROP ----------------------------------------------------------

    /// `DROP <object>` at `first`:
    /// - `RemoveFuncStmt` (gram.y 8868): `DROP FUNCTION|PROCEDURE|ROUTINE
    ///   [IF EXISTS] function_with_argtypes_list opt_drop_behavior`, one
    ///   `ObjectWithArgs` per routine;
    /// - `DROP object_type_name_on_any_name [IF EXISTS] name ON any_name
    ///   opt_drop_behavior` (gram.y 6859) for `TRIGGER` and `RULE`: one
    ///   `List` of the table's names and then the object's
    ///   (`lappend($5, makeString($3))`).
    ///
    /// The oracle: `DROP FUNCTION IF EXISTS f(int), g CASCADE`, `DROP
    /// FUNCTION if` (a function named `if`), `DROP TRIGGER t ON c.s.a`;
    /// `DROP TRIGGER t` at the end, `DROP TRIGGER s.t ON a` at the `.`.
    fn parse_routine_drop(&mut self, first: &'a Token) -> Result<Node> {
        let remove_type = match keyword_id(self.peek_nth(1)) {
            Some(PgToken::Function) => ObjectType::ObjectFunction,
            Some(PgToken::Procedure) => ObjectType::ObjectProcedure,
            Some(PgToken::Routine) => ObjectType::ObjectRoutine,
            Some(PgToken::Trigger) => return self.parse_drop_on_name(ObjectType::ObjectTrigger),
            Some(PgToken::Rule) => return self.parse_drop_on_name(ObjectType::ObjectRule),
            Some(PgToken::Event | PgToken::Language | PgToken::Procedural) => {
                return self.parse_drop_name_list()
            }
            _ => return Err(self.unsupported(first, "routine statement")),
        };
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let objects = self.parse_function_with_argtypes_list()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(drop_stmt(remove_type, objects, behavior, missing_ok))
    }

    /// `DROP drop_type_name [IF EXISTS] name_list opt_drop_behavior`
    /// (gram.y 6837) for `drop_type_name`'s `EVENT TRIGGER` and
    /// `opt_procedural LANGUAGE` (gram.y 6980), the cursor at `DROP`: the
    /// names as `String` nodes. The oracle: `DROP EVENT TRIGGER IF EXISTS
    /// a, b CASCADE`, `DROP PROCEDURAL LANGUAGE l`; `DROP EVENT x` at `x`.
    fn parse_drop_name_list(&mut self) -> Result<Node> {
        self.bump();
        let remove_type = if self.eat_keyword(PgToken::Event) {
            self.expect_kw(PgToken::Trigger)?;
            ObjectType::ObjectEventTrigger
        } else {
            self.eat_keyword(PgToken::Procedural);
            self.expect_kw(PgToken::Language)?;
            ObjectType::ObjectLanguage
        };
        let missing_ok = self.parse_opt_if_exists();
        let objects = self.parse_name_list()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(drop_stmt(remove_type, objects, behavior, missing_ok))
    }

    /// `DROP TRIGGER|RULE [IF EXISTS] name ON any_name opt_drop_behavior`
    /// (gram.y 6859), the cursor at `DROP`.
    fn parse_drop_on_name(&mut self, remove_type: ObjectType) -> Result<Node> {
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let name = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let mut names = self.parse_any_name_nodes()?;
        names.push(string_node(name));
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(drop_stmt(
            remove_type,
            vec![list_node(names)],
            behavior,
            missing_ok,
        ))
    }

    // ---- ALTER ---------------------------------------------------------

    /// `ALTER FUNCTION|PROCEDURE|ROUTINE function_with_argtypes ...` at
    /// `first`, by the keyword after the signature:
    /// - `RENAME TO name`: `RenameStmt` (gram.y 9348, 9420, 9440);
    /// - `OWNER TO RoleSpec`: `AlterOwnerStmt` (gram.y 10335, 10389, 10398);
    /// - `SET SCHEMA name`: `AlterObjectSchemaStmt` (gram.y 10005, 10045,
    ///   10055). `SET SCHEMA 'x'` is the option `SET set_rest_more`
    ///   (`SCHEMA Sconst`), and `SET schema TO x` the generic one, so only
    ///   `SET SCHEMA` and a `ColId` is this form;
    /// - `[NO] DEPENDS ON EXTENSION name`: `AlterObjectDependsStmt` (gram.y
    ///   9880);
    /// - else `alterfunc_opt_list opt_restrict`: `AlterFunctionStmt`
    ///   (gram.y 8813), at least one `common_func_opt_item`, then
    ///   `RESTRICT` (ignored) or nothing.
    ///
    /// `ALTER TRIGGER` and `ALTER RULE` are [`Parser::parse_alter_on_name`];
    /// the other routine objects are not built.
    fn parse_routine_alter(&mut self, first: &'a Token) -> Result<Node> {
        let objtype = match keyword_id(self.peek_nth(1)) {
            Some(PgToken::Function) => ObjectType::ObjectFunction,
            Some(PgToken::Procedure) => ObjectType::ObjectProcedure,
            Some(PgToken::Routine) => ObjectType::ObjectRoutine,
            Some(PgToken::Trigger) => return self.parse_alter_on_name(ObjectType::ObjectTrigger),
            Some(PgToken::Rule) => return self.parse_alter_on_name(ObjectType::ObjectRule),
            Some(PgToken::Event) => return self.parse_alter_event_trigger(),
            Some(PgToken::Language | PgToken::Procedural) => return self.parse_alter_language(),
            _ => return Err(self.unsupported(first, "routine statement")),
        };
        self.pos += 2;
        let func = self.parse_function_with_argtypes()?;
        let object = |func: ObjectWithArgs| Some(Box::new(object_with_args_node(func)));
        let stmt = match keyword_id(self.peek()) {
            Some(PgToken::Rename) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                rename_stmt(
                    objtype,
                    None,
                    Some(object_with_args_node(func)),
                    String::new(),
                    newname,
                )
            }
            Some(PgToken::Owner) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newowner = self.parse_role_spec()?;
                Node {
                    node: Some(node::Node::AlterOwnerStmt(Box::new(AlterOwnerStmt {
                        object_type: objtype.into(),
                        relation: None,
                        object: object(func),
                        newowner: Some(newowner),
                    }))),
                }
            }
            Some(PgToken::Set)
                if keyword_id(self.peek_nth(1)) == Some(PgToken::Schema)
                    && self.peek_nth(2).is_some_and(|t| is_col_id(&t.kind)) =>
            {
                self.pos += 2;
                let newschema = self.parse_col_id()?;
                Node {
                    node: Some(node::Node::AlterObjectSchemaStmt(Box::new(
                        AlterObjectSchemaStmt {
                            object_type: objtype.into(),
                            relation: None,
                            object: object(func),
                            newschema,
                            missing_ok: false,
                        },
                    ))),
                }
            }
            Some(PgToken::No | PgToken::Depends) => {
                self.parse_depends_on_extension(objtype, None, object_with_args_node(func))?
            }
            _ => {
                let mut actions = Vec::new();
                while let Some(item) = self.parse_common_func_opt_item()? {
                    actions.push(item);
                }
                if actions.is_empty() {
                    return Err(self.syntax(self.peek()));
                }
                self.eat_keyword(PgToken::Restrict);
                Node {
                    node: Some(node::Node::AlterFunctionStmt(AlterFunctionStmt {
                        objtype: objtype.into(),
                        func: Some(func),
                        actions,
                    })),
                }
            }
        };
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// `ALTER TRIGGER|RULE name ON qualified_name ...` (the cursor at
    /// `ALTER`): `RENAME TO name`, a `RenameStmt` with the table as
    /// `relation` and the name as `subname` (gram.y 9730, 9741), or, for a
    /// trigger only, `[NO] DEPENDS ON EXTENSION name` (gram.y 9911), whose
    /// `object` is a `List` of the trigger's name. Anything else is a
    /// syntax error there (the oracle: `ALTER TRIGGER t ON a OWNER TO r`).
    fn parse_alter_on_name(&mut self, objtype: ObjectType) -> Result<Node> {
        self.pos += 2;
        let subname = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let relation = self.parse_qualified_name()?;
        let stmt = match keyword_id(self.peek()) {
            Some(PgToken::Rename) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                rename_stmt(objtype, Some(relation), None, subname, newname)
            }
            Some(PgToken::No | PgToken::Depends) if objtype == ObjectType::ObjectTrigger => {
                let object = list_node(vec![string_node(subname)]);
                self.parse_depends_on_extension(objtype, Some(relation), object)?
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// `opt_no DEPENDS ON EXTENSION name` (gram.y 9880, `opt_no` 9944) at
    /// the cursor (`NO` or `DEPENDS`): an `AlterObjectDependsStmt`,
    /// `remove` for `NO`. After `NO` only `DEPENDS` may follow.
    fn parse_depends_on_extension(
        &mut self,
        objtype: ObjectType,
        relation: Option<RangeVar>,
        object: Node,
    ) -> Result<Node> {
        let remove = self.eat_keyword(PgToken::No);
        self.expect_kw(PgToken::Depends)?;
        self.expect_kw(PgToken::On)?;
        self.expect_kw(PgToken::Extension)?;
        let extname = self.parse_col_id()?;
        Ok(Node {
            node: Some(node::Node::AlterObjectDependsStmt(Box::new(
                AlterObjectDependsStmt {
                    object_type: objtype.into(),
                    relation,
                    object: Some(Box::new(object)),
                    extname: Some(PgString { sval: extname }),
                    remove,
                },
            ))),
        })
    }
}

#[cfg(test)]
#[path = "routine_tests.rs"]
mod tests;
