//! Event triggers and the `ALTER` and `DROP` forms of languages (M4a-5):
//! `CREATE EVENT TRIGGER` (`CreateEventTrigStmt`, gram.y 6145), `ALTER
//! EVENT TRIGGER` (`AlterEventTrigStmt`, gram.y 6190; `RENAME TO`, gram.y
//! 9752; `OWNER TO`, gram.y 10479), `ALTER [PROCEDURAL] LANGUAGE ...
//! RENAME TO` (gram.y 9368) and `OWNER TO` (gram.y 10344), and `DROP
//! EVENT TRIGGER` and `DROP [PROCEDURAL] LANGUAGE` (`DROP drop_type_name
//! [IF EXISTS] name_list opt_drop_behavior`, gram.y 6837). `CREATE
//! LANGUAGE` is not built.

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{
    def_elem_node, keyword_id, list_node, make_def_elem, string_node,
};
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, AlterEventTrigStmt, AlterOwnerStmt, CreateEventTrigStmt, Node, ObjectType,
    Token as PgToken,
};

use super::rename_stmt;

impl<'a> Parser<'a> {
    /// `CreateEventTrigStmt` (gram.y 6145) with the cursor at `EVENT`:
    /// `EVENT TRIGGER name ON ColLabel [WHEN event_trigger_when_list]
    /// EXECUTE FUNCTION_or_PROCEDURE func_name '(' ')'`. Each
    /// `event_trigger_when_item: ColId IN_P '(' event_trigger_value_list
    /// ')'` (gram.y 6178) is a `DefElem` named by the `ColId`, at it, whose
    /// argument is a `List` of the `SCONST` values; the items are joined
    /// by `AND`. The function takes no arguments (the oracle: `f(1)` at
    /// `1`).
    pub(super) fn parse_create_event_trigger(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::Trigger)?;
        let trigname = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let eventname = self.parse_col_label()?;
        let mut whenclause = Vec::new();
        if self.eat_keyword(PgToken::When) {
            loop {
                let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
                let name = self.parse_col_id()?;
                self.expect_kw(PgToken::InP)?;
                self.expect_token(TokenKind::LParen)?;
                let mut values = Vec::new();
                loop {
                    values.push(string_node(self.parse_sconst()?.0));
                    match self.peek() {
                        Some(t) if t.kind == TokenKind::Comma => self.bump(),
                        Some(t) if t.kind == TokenKind::RParen => {
                            self.bump();
                            break;
                        }
                        t => return Err(self.syntax(t)),
                    }
                }
                whenclause.push(def_elem_node(make_def_elem(
                    name,
                    Some(list_node(values)),
                    location,
                )));
                if !self.eat_keyword(PgToken::And) {
                    break;
                }
            }
        }
        self.expect_kw(PgToken::Execute)?;
        match keyword_id(self.peek()) {
            Some(PgToken::Function | PgToken::Procedure) => self.bump(),
            _ => return Err(self.syntax(self.peek())),
        }
        let funcname = self.parse_func_name()?;
        self.expect_token(TokenKind::LParen)?;
        self.expect_token(TokenKind::RParen)?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CreateEventTrigStmt(CreateEventTrigStmt {
                trigname,
                eventname,
                whenclause,
                funcname,
            })),
        })
    }

    /// `ALTER EVENT TRIGGER name ...` (the cursor at `ALTER`):
    /// - `enable_trigger` (gram.y 6201): `ENABLE` (`O`), `ENABLE REPLICA`
    ///   (`R`), `ENABLE ALWAYS` (`A`), `DISABLE` (`D`), an
    ///   `AlterEventTrigStmt`;
    /// - `RENAME TO name`: a `RenameStmt` whose `object` is the name's
    ///   `String`;
    /// - `OWNER TO RoleSpec`: an `AlterOwnerStmt`, likewise.
    pub(super) fn parse_alter_event_trigger(&mut self) -> Result<Node> {
        self.pos += 2;
        self.expect_kw(PgToken::Trigger)?;
        let trigname = self.parse_col_id()?;
        let tgenabled = match keyword_id(self.peek()) {
            Some(PgToken::EnableP) => {
                self.bump();
                match keyword_id(self.peek()) {
                    Some(PgToken::Replica) => {
                        self.bump();
                        "R"
                    }
                    Some(PgToken::Always) => {
                        self.bump();
                        "A"
                    }
                    _ => "O",
                }
            }
            Some(PgToken::DisableP) => {
                self.bump();
                "D"
            }
            _ => return self.parse_rename_or_owner(ObjectType::ObjectEventTrigger, trigname),
        };
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::AlterEventTrigStmt(AlterEventTrigStmt {
                trigname,
                tgenabled: tgenabled.into(),
            })),
        })
    }

    /// `ALTER [PROCEDURAL] LANGUAGE name RENAME TO name | OWNER TO
    /// RoleSpec` (the cursor at `ALTER`).
    pub(super) fn parse_alter_language(&mut self) -> Result<Node> {
        self.bump();
        self.eat_keyword(PgToken::Procedural);
        self.expect_kw(PgToken::Language)?;
        let name = self.parse_col_id()?;
        self.parse_rename_or_owner(ObjectType::ObjectLanguage, name)
    }

    /// `RENAME TO name` (a `RenameStmt`) or `OWNER TO RoleSpec` (an
    /// `AlterOwnerStmt`) of the object named `name`, its `object` a
    /// `String`, then the end of the statement. Anything else is a syntax
    /// error at it.
    fn parse_rename_or_owner(&mut self, objtype: ObjectType, name: String) -> Result<Node> {
        let stmt = match keyword_id(self.peek()) {
            Some(PgToken::Rename) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                rename_stmt(
                    objtype,
                    None,
                    Some(string_node(name)),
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
                        object: Some(Box::new(string_node(name))),
                        newowner: Some(newowner),
                    }))),
                }
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.finish_stmt()?;
        Ok(stmt)
    }
}
