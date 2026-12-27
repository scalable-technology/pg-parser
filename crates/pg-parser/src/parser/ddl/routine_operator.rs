//! Operators and their classes and families, casts, transforms and
//! `CREATE LANGUAGE` (W3-b):
//! - `CREATE OPERATOR any_operator definition` (`DefineStmt`, gram.y
//!   6260), `ALTER OPERATOR operator_with_argtypes SET (...)`
//!   (`AlterOperatorStmt`, gram.y 10233), `OWNER TO` (gram.y 10362) and
//!   `SET SCHEMA` (gram.y 10015), and `DROP OPERATOR` (`RemoveOperStmt`,
//!   gram.y 8965);
//! - `CREATE OPERATOR CLASS` (`CreateOpClassStmt`, gram.y 6558), `CREATE
//!   OPERATOR FAMILY` (gram.y 6664), `ALTER OPERATOR FAMILY ... ADD|DROP`
//!   (`AlterOpFamilyStmt`, gram.y 6675), `ALTER OPERATOR CLASS|FAMILY ...
//!   RENAME TO|OWNER TO|SET SCHEMA` (gram.y 9378, 10025, 10371) and `DROP
//!   OPERATOR CLASS|FAMILY` (gram.y 6725, 6750);
//! - `CREATE CAST` (`CreateCastStmt`, gram.y 9068) and `DROP CAST` (gram.y
//!   9112);
//! - `CREATE [OR REPLACE] TRANSFORM` (`CreateTransformStmt`, gram.y 9136)
//!   and `DROP TRANSFORM` (gram.y 9168);
//! - `CREATE [OR REPLACE] [TRUSTED] [PROCEDURAL] LANGUAGE` (`CreatePLangStmt`,
//!   gram.y 4986): with no `HANDLER` it is a `CreateExtensionStmt`.
//!
//! **`CLASS` and `FAMILY` are unreserved keywords**, so a `ColId` too, and
//! `any_operator: all_Op | ColId '.' any_operator` may start with one.
//! After `OPERATOR`, Bison reads `CLASS` as the keyword unless a `.`
//! follows it, where the item `CLASS . any_name` cannot shift and the
//! `ColId` reduces (the oracle: `DROP OPERATOR class.+ (int, int)` is an
//! operator, `DROP OPERATOR class (int, int)` a syntax error at the `(`).
//! [`is_class_or_family`] decides it so.
//!
//! **Depth.** `any_operator` is right recursive: each `ColId '.'` stays on
//! PostgreSQL's parser stack until the operator. As in
//! [`Parser::read_qual_op`], each opens a nesting level, closed at the
//! operator, so a name with more than `max_depth` of them is
//! RecursionLimit at its `ColId`; the loop itself is iterative.

use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::parser::ddl::common::{
    def_elem_node, drop_stmt, is_op, keyword_id, list_node, make_def_elem, node_of, string_node,
    type_name_node, AlterForms, AlterTarget,
};
use crate::parser::ddl::signature::object_with_args_node;
use crate::parser::names::is_col_id;
use crate::parser::operators::binary_operator;
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, AlterObjectSchemaStmt, AlterOpFamilyStmt, AlterOperatorStmt, AlterOwnerStmt,
    CoercionContext, CreateCastStmt, CreateExtensionStmt, CreateOpClassItem, CreateOpClassStmt,
    CreateOpFamilyStmt, CreatePLangStmt, CreateTransformStmt, DefineStmt, Node, ObjectType,
    ObjectWithArgs, Token as PgToken,
};

/// `OPCLASS_ITEM_OPERATOR`, `OPCLASS_ITEM_FUNCTION` and
/// `OPCLASS_ITEM_STORAGETYPE` (parsenodes.h): `CreateOpClassItem.itemtype`.
const OPCLASS_ITEM_OPERATOR: i32 = 1;
const OPCLASS_ITEM_FUNCTION: i32 = 2;
const OPCLASS_ITEM_STORAGETYPE: i32 = 3;

/// `RENAME TO`, `OWNER TO` and `SET SCHEMA`, and no other form: an
/// operator class's and (after `ADD` and `DROP`) an operator family's.
const CLASS_FORMS: AlterForms = AlterForms {
    rename: true,
    owner: true,
    set_schema: true,
    only: true,
};

/// Whether the tokens at `kw` and after it are `CLASS` or `FAMILY` as the
/// keyword (module docs): the keyword, with no `.` after it.
fn is_class_or_family(kw: Option<&Token>, after: Option<&Token>) -> Option<PgToken> {
    match keyword_id(kw) {
        Some(id @ (PgToken::Class | PgToken::Family))
            if !after.is_some_and(|t| t.kind == TokenKind::Dot) =>
        {
            Some(id)
        }
        _ => None,
    }
}

/// A `CreateOpClassItem` node.
fn opclass_item_node(item: CreateOpClassItem) -> Node {
    node_of(node::Node::CreateOpClassItem(item))
}

impl<'a> Parser<'a> {
    // ---- names ---------------------------------------------------------

    /// `any_operator: all_Op | ColId '.' any_operator` (gram.y 9004):
    /// `String` nodes, the schema names and then the operator
    /// ([`binary_operator`]: `!=` is `<>`). After a `ColId` only `.` may
    /// follow; after a `.` only a `ColId` or an operator (the oracle:
    /// `CREATE OPERATOR a (...)` at `(`, `a.+.b` at the second `.`,
    /// `left.+` at `left`, `=>` at `=>`). Depth: module docs.
    #[inline(never)]
    pub(in crate::parser) fn parse_any_operator(&mut self) -> Result<Vec<Node>> {
        let mut names = Vec::new();
        let mut levels = 0;
        let result = loop {
            let Some(token) = self.peek() else {
                break Err(self.syntax(None));
            };
            if is_col_id(&token.kind) {
                let dot = self.peek_nth(1);
                if !dot.is_some_and(|t| t.kind == TokenKind::Dot) {
                    break Err(self.syntax(dot));
                }
                if let Err(e) = self.enter(token) {
                    break Err(e);
                }
                levels += 1;
                match self.name_value(token) {
                    Ok(name) => names.push(string_node(name)),
                    Err(e) => break Err(e),
                }
                self.pos += 2;
                continue;
            }
            match binary_operator(self.sql, token) {
                Some((op, _)) => {
                    names.push(string_node(op.to_owned()));
                    self.bump();
                    break Ok(names);
                }
                None => break Err(self.syntax(Some(token))),
            }
        };
        for _ in 0..levels {
            self.leave();
        }
        result
    }

    /// `oper_argtypes` (gram.y 8987): `'(' Typename ',' Typename ')'`,
    /// with `NONE` for the missing side of a prefix operator (`(NONE,
    /// int)`, the `Typename`'s slot an empty `Node`) or of a right unary one
    /// (`(int, NONE)`). `'(' Typename ')'` is the action's error "missing
    /// argument" at the `)`.
    fn parse_oper_argtypes(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let left_none = self.eat_keyword(PgToken::None);
        let left = if left_none {
            Node { node: None }
        } else {
            type_name_node(self.parse_typename()?)
        };
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen && !left_none => {
                return Err(Error::Syntax {
                    message: "missing argument".into(),
                    offset: t.span.start,
                })
            }
            Some(t) if t.kind == TokenKind::Comma => self.bump(),
            t => return Err(self.syntax(t)),
        }
        let right = if !left_none && self.eat_keyword(PgToken::None) {
            Node { node: None }
        } else {
            type_name_node(self.parse_typename()?)
        };
        self.expect_token(TokenKind::RParen)?;
        Ok(vec![left, right])
    }

    /// `operator_with_argtypes: any_operator oper_argtypes` (gram.y 9017):
    /// an `ObjectWithArgs` with `objargs` and no `objfuncargs`.
    pub(in crate::parser) fn parse_operator_with_argtypes(&mut self) -> Result<ObjectWithArgs> {
        let objname = self.parse_any_operator()?;
        let objargs = self.parse_oper_argtypes()?;
        Ok(ObjectWithArgs {
            objname,
            objargs,
            objfuncargs: Vec::new(),
            args_unspecified: false,
        })
    }

    /// `type_list: Typename | type_list ',' Typename` (gram.y 14185) in
    /// `(` and `)`: `TypeName` nodes.
    fn parse_paren_type_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut types = Vec::new();
        loop {
            types.push(type_name_node(self.parse_typename()?));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(types);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `any_name USING name` (an operator class's or family's name and its
    /// access method): `lcons(makeString(am), names)`, as every `ALTER`,
    /// `DROP` and `COMMENT` of one holds it, and the parts.
    fn parse_name_using(&mut self) -> Result<(Vec<Node>, String)> {
        let names = self.parse_any_name_nodes()?;
        self.expect_kw(PgToken::Using)?;
        let amname = self.parse_col_id()?;
        Ok((names, amname))
    }

    // ---- CREATE --------------------------------------------------------

    /// `CREATE OPERATOR ...` with the cursor at `OPERATOR` (the head read,
    /// no `OR REPLACE` or `OptTemp`): `CLASS`, `FAMILY` or an operator.
    pub(super) fn parse_create_operator(&mut self) -> Result<Node> {
        match is_class_or_family(self.peek_nth(1), self.peek_nth(2)) {
            Some(PgToken::Class) => return self.parse_create_opclass(),
            Some(_) => {
                self.pos += 2;
                let (opfamilyname, amname) = self.parse_name_using()?;
                self.finish_stmt()?;
                return Ok(node_of(node::Node::CreateOpFamilyStmt(
                    CreateOpFamilyStmt {
                        opfamilyname,
                        amname,
                    },
                )));
            }
            None => {}
        }
        self.bump();
        let defnames = self.parse_any_operator()?;
        let definition = self.parse_definition()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::DefineStmt(DefineStmt {
            kind: ObjectType::ObjectOperator.into(),
            oldstyle: false,
            defnames,
            args: Vec::new(),
            definition,
            if_not_exists: false,
            replace: false,
        })))
    }

    /// `CREATE OPERATOR CLASS any_name opt_default FOR TYPE_P Typename
    /// USING name opt_opfamily AS opclass_item_list` (gram.y 6558), the
    /// cursor at `OPERATOR`.
    fn parse_create_opclass(&mut self) -> Result<Node> {
        self.pos += 2;
        let opclassname = self.parse_any_name_nodes()?;
        let is_default = self.eat_keyword(PgToken::Default);
        self.expect_kw(PgToken::For)?;
        self.expect_kw(PgToken::TypeP)?;
        let datatype = self.parse_typename()?;
        self.expect_kw(PgToken::Using)?;
        let amname = self.parse_col_id()?;
        let opfamilyname = if self.eat_keyword(PgToken::Family) {
            self.parse_any_name_nodes()?
        } else {
            Vec::new()
        };
        self.expect_kw(PgToken::As)?;
        let items = self.parse_opclass_item_list()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateOpClassStmt(CreateOpClassStmt {
            opclassname,
            opfamilyname,
            amname,
            datatype: Some(datatype),
            items,
            is_default,
        })))
    }

    /// `opclass_item_list` (gram.y 6574): `CreateOpClassItem` nodes.
    fn parse_opclass_item_list(&mut self) -> Result<Vec<Node>> {
        let mut items = vec![opclass_item_node(self.parse_opclass_item()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            items.push(opclass_item_node(self.parse_opclass_item()?));
        }
        Ok(items)
    }

    /// `opclass_item` (gram.y 6579):
    /// - `OPERATOR Iconst any_operator [oper_argtypes] opclass_purpose
    ///   opt_recheck`: `name` an `ObjectWithArgs` of the operator (with
    ///   `objargs` only when given), `order_family` the `FOR ORDER BY`
    ///   names (`FOR SEARCH` is none); `RECHECK` is read and dropped (a
    ///   NOTICE in PostgreSQL);
    /// - `FUNCTION Iconst ['(' type_list ')'] function_with_argtypes`:
    ///   the types as `class_args`;
    /// - `STORAGE Typename`: `storedtype`.
    fn parse_opclass_item(&mut self) -> Result<CreateOpClassItem> {
        match keyword_id(self.peek()) {
            Some(PgToken::Operator) => {
                self.bump();
                let (number, _) = self.parse_iconst_value()?;
                let objname = self.parse_any_operator()?;
                let objargs = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
                    self.parse_oper_argtypes()?
                } else {
                    Vec::new()
                };
                let mut order_family = Vec::new();
                // `opclass_purpose`: `FOR SEARCH` is no family.
                if self.eat_keyword(PgToken::For) && !self.eat_keyword(PgToken::Search) {
                    self.expect_kw(PgToken::Order)?;
                    self.expect_kw(PgToken::By)?;
                    order_family = self.parse_any_name_nodes()?;
                }
                self.eat_keyword(PgToken::Recheck);
                Ok(CreateOpClassItem {
                    itemtype: OPCLASS_ITEM_OPERATOR,
                    name: Some(ObjectWithArgs {
                        objname,
                        objargs,
                        objfuncargs: Vec::new(),
                        args_unspecified: false,
                    }),
                    number,
                    order_family,
                    ..CreateOpClassItem::default()
                })
            }
            Some(PgToken::Function) => {
                self.bump();
                let (number, _) = self.parse_iconst_value()?;
                let class_args = if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
                    self.parse_paren_type_list()?
                } else {
                    Vec::new()
                };
                let name = self.parse_function_with_argtypes()?;
                Ok(CreateOpClassItem {
                    itemtype: OPCLASS_ITEM_FUNCTION,
                    name: Some(name),
                    number,
                    class_args,
                    ..CreateOpClassItem::default()
                })
            }
            Some(PgToken::Storage) => {
                self.bump();
                Ok(CreateOpClassItem {
                    itemtype: OPCLASS_ITEM_STORAGETYPE,
                    storedtype: Some(self.parse_typename()?),
                    ..CreateOpClassItem::default()
                })
            }
            _ => Err(self.syntax(self.peek())),
        }
    }

    /// `opclass_drop_list` (gram.y 6698): `OPERATOR|FUNCTION Iconst '('
    /// type_list ')'`, each a `CreateOpClassItem` with the types as
    /// `class_args`.
    fn parse_opclass_drop_list(&mut self) -> Result<Vec<Node>> {
        let mut items = Vec::new();
        loop {
            let itemtype = match keyword_id(self.peek()) {
                Some(PgToken::Operator) => OPCLASS_ITEM_OPERATOR,
                Some(PgToken::Function) => OPCLASS_ITEM_FUNCTION,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            let (number, _) = self.parse_iconst_value()?;
            let class_args = self.parse_paren_type_list()?;
            items.push(opclass_item_node(CreateOpClassItem {
                itemtype,
                number,
                class_args,
                ..CreateOpClassItem::default()
            }));
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                return Ok(items);
            }
            self.bump();
        }
    }

    /// `CREATE CAST '(' Typename AS Typename ')'` and then `WITH FUNCTION
    /// function_with_argtypes`, `WITHOUT FUNCTION` or `WITH INOUT`, and
    /// `cast_context` (gram.y 9068, 9106): `AS IMPLICIT`, `AS ASSIGNMENT`
    /// or nothing (`COERCION_EXPLICIT`). The cursor at `CAST`.
    pub(super) fn parse_create_cast(&mut self) -> Result<Node> {
        self.bump();
        let (sourcetype, targettype) = self.parse_cast_types()?;
        let mut func = None;
        let mut inout = false;
        if self.eat_keyword(PgToken::Without) {
            self.expect_kw(PgToken::Function)?;
        } else {
            self.expect_kw(PgToken::With)?;
            if self.eat_keyword(PgToken::Inout) {
                inout = true;
            } else {
                self.expect_kw(PgToken::Function)?;
                func = Some(self.parse_function_with_argtypes()?);
            }
        }
        let context = if self.eat_keyword(PgToken::As) {
            let context = match keyword_id(self.peek()) {
                Some(PgToken::ImplicitP) => CoercionContext::CoercionImplicit,
                Some(PgToken::Assignment) => CoercionContext::CoercionAssignment,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            context
        } else {
            CoercionContext::CoercionExplicit
        };
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateCastStmt(CreateCastStmt {
            sourcetype: Some(sourcetype),
            targettype: Some(targettype),
            func,
            context: context.into(),
            inout,
        })))
    }

    /// `'(' Typename AS Typename ')'` of a cast.
    fn parse_cast_types(
        &mut self,
    ) -> Result<(crate::protobuf::TypeName, crate::protobuf::TypeName)> {
        self.expect_token(TokenKind::LParen)?;
        let source = self.parse_typename()?;
        self.expect_kw(PgToken::As)?;
        let target = self.parse_typename()?;
        self.expect_token(TokenKind::RParen)?;
        Ok((source, target))
    }

    /// `CREATE [OR REPLACE] TRANSFORM FOR Typename LANGUAGE name '('
    /// transform_element_list ')'` (gram.y 9136), the cursor at
    /// `TRANSFORM`. `transform_element_list` (gram.y 9149) is `FROM SQL_P
    /// WITH FUNCTION function_with_argtypes` and `TO SQL_P WITH FUNCTION
    /// ...`, each at most once, in either order, at least one.
    pub(super) fn parse_create_transform(&mut self, replace: bool) -> Result<Node> {
        self.bump();
        let (type_name, lang) = self.parse_transform_for()?;
        self.expect_token(TokenKind::LParen)?;
        let mut fromsql = None;
        let mut tosql = None;
        loop {
            let from = match keyword_id(self.peek()) {
                Some(PgToken::From) if fromsql.is_none() => true,
                Some(PgToken::To) if tosql.is_none() => false,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            self.expect_kw(PgToken::SqlP)?;
            self.expect_kw(PgToken::With)?;
            self.expect_kw(PgToken::Function)?;
            let func = Some(self.parse_function_with_argtypes()?);
            if from {
                fromsql = func;
            } else {
                tosql = func;
            }
            match self.peek() {
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                Some(t) if t.kind == TokenKind::Comma && fromsql.is_some() != tosql.is_some() => {
                    self.bump();
                }
                t => return Err(self.syntax(t)),
            }
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateTransformStmt(
            CreateTransformStmt {
                replace,
                type_name: Some(type_name),
                lang,
                fromsql,
                tosql,
            },
        )))
    }

    /// `FOR Typename LANGUAGE name` of a transform.
    fn parse_transform_for(&mut self) -> Result<(crate::protobuf::TypeName, String)> {
        self.expect_kw(PgToken::For)?;
        let type_name = self.parse_typename()?;
        self.expect_kw(PgToken::Language)?;
        let lang = self.parse_col_id()?;
        Ok((type_name, lang))
    }

    /// `CREATE opt_or_replace opt_trusted opt_procedural LANGUAGE name`
    /// (gram.y 4986), the cursor after the `CREATE [OR REPLACE]` head:
    /// - with nothing after the name, a `CreateExtensionStmt` of the name,
    ///   `if_not_exists` for `OR REPLACE` (`TRUSTED` is dropped);
    /// - `HANDLER handler_name [INLINE handler_name] [VALIDATOR
    ///   handler_name | NO VALIDATOR]`: a `CreatePLangStmt`.
    ///
    /// `handler_name: name | name attrs` is an `any_name`.
    pub(super) fn parse_create_language(&mut self, replace: bool) -> Result<Node> {
        let pltrusted = self.eat_keyword(PgToken::Trusted);
        self.eat_keyword(PgToken::Procedural);
        self.expect_kw(PgToken::Language)?;
        let plname = self.parse_col_id()?;
        if !self.eat_keyword(PgToken::Handler) {
            self.finish_stmt()?;
            return Ok(node_of(node::Node::CreateExtensionStmt(
                CreateExtensionStmt {
                    extname: plname,
                    if_not_exists: replace,
                    options: Vec::new(),
                },
            )));
        }
        let plhandler = self.parse_any_name_nodes()?;
        let plinline = if self.eat_keyword(PgToken::InlineP) {
            self.parse_any_name_nodes()?
        } else {
            Vec::new()
        };
        let plvalidator = match keyword_id(self.peek()) {
            Some(PgToken::Validator) => {
                self.bump();
                self.parse_any_name_nodes()?
            }
            Some(PgToken::No) => {
                self.bump();
                self.expect_kw(PgToken::Validator)?;
                Vec::new()
            }
            _ => Vec::new(),
        };
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreatePlangStmt(CreatePLangStmt {
            replace,
            plname,
            plhandler,
            plinline,
            plvalidator,
            pltrusted,
        })))
    }

    // ---- ALTER ---------------------------------------------------------

    /// `ALTER OPERATOR ...` with the cursor at `ALTER`: `CLASS`, `FAMILY`,
    /// or `operator_with_argtypes` and then `SET SCHEMA name`
    /// (`AlterObjectSchemaStmt`), `OWNER TO RoleSpec` (`AlterOwnerStmt`) or
    /// `SET '(' operator_def_list ')'` (`AlterOperatorStmt`). Operators
    /// take no `RENAME`.
    pub(super) fn parse_alter_operator(&mut self) -> Result<Node> {
        if let Some(kind) = is_class_or_family(self.peek_nth(2), self.peek_nth(3)) {
            return self.parse_alter_opclass(kind);
        }
        self.pos += 2;
        let opername = self.parse_operator_with_argtypes()?;
        let object = |o: ObjectWithArgs| Some(Box::new(object_with_args_node(o)));
        let stmt = match (keyword_id(self.peek()), keyword_id(self.peek_nth(1))) {
            (Some(PgToken::Owner), _) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newowner = self.parse_role_spec()?;
                node::Node::AlterOwnerStmt(Box::new(AlterOwnerStmt {
                    object_type: ObjectType::ObjectOperator.into(),
                    relation: None,
                    object: object(opername),
                    newowner: Some(newowner),
                }))
            }
            (Some(PgToken::Set), Some(PgToken::Schema)) => {
                self.pos += 2;
                let newschema = self.parse_col_id()?;
                node::Node::AlterObjectSchemaStmt(Box::new(AlterObjectSchemaStmt {
                    object_type: ObjectType::ObjectOperator.into(),
                    relation: None,
                    object: object(opername),
                    newschema,
                    missing_ok: false,
                }))
            }
            (Some(PgToken::Set), _) => {
                self.bump();
                let options = self.parse_operator_def_list()?;
                node::Node::AlterOperatorStmt(AlterOperatorStmt {
                    opername: Some(opername),
                    options,
                })
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.finish_stmt()?;
        Ok(node_of(stmt))
    }

    /// `'(' operator_def_list ')'` (gram.y 10244), each `operator_def_elem`
    /// a `DefElem` at its `ColLabel`: `ColLabel '=' NONE` and a bare
    /// `ColLabel` with no argument, `ColLabel '=' operator_def_arg` (a
    /// `def_arg` but `NONE`, [`Parser::parse_def_arg`]) with it.
    pub(in crate::parser) fn parse_operator_def_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
            let name = self.parse_col_label()?;
            let arg = if is_op(self.sql, self.peek(), "=") {
                self.bump();
                if self.eat_keyword(PgToken::None) {
                    None
                } else {
                    Some(self.parse_def_arg()?)
                }
            } else {
                None
            };
            list.push(def_elem_node(make_def_elem(name, arg, location)));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `ALTER OPERATOR CLASS|FAMILY any_name USING name ...` (the cursor
    /// at `ALTER`): for a family `ADD opclass_item_list` or `DROP
    /// opclass_drop_list` (`AlterOpFamilyStmt`), for both `RENAME TO`,
    /// `OWNER TO` and `SET SCHEMA`, whose `object` is the access method
    /// and then the names.
    fn parse_alter_opclass(&mut self, kind: PgToken) -> Result<Node> {
        self.pos += 3;
        let (names, amname) = self.parse_name_using()?;
        let family = kind == PgToken::Family;
        if family && matches!(keyword_id(self.peek()), Some(PgToken::AddP | PgToken::Drop)) {
            let is_drop = self.at_keyword(PgToken::Drop);
            self.bump();
            let items = if is_drop {
                self.parse_opclass_drop_list()?
            } else {
                self.parse_opclass_item_list()?
            };
            self.finish_stmt()?;
            return Ok(node_of(node::Node::AlterOpFamilyStmt(AlterOpFamilyStmt {
                opfamilyname: names,
                amname,
                is_drop,
                items,
            })));
        }
        let objtype = if family {
            ObjectType::ObjectOpfamily
        } else {
            ObjectType::ObjectOpclass
        };
        let mut object = vec![string_node(amname)];
        object.extend(names);
        self.parse_alter_forms(objtype, AlterTarget::AnyName(object), CLASS_FORMS)
    }

    // ---- DROP ----------------------------------------------------------

    /// `DROP OPERATOR ...` with the cursor at `DROP`: `CLASS` or `FAMILY
    /// [IF EXISTS] any_name USING name opt_drop_behavior` (one `List` of
    /// the access method and the names), or `RemoveOperStmt` (gram.y
    /// 8965): `[IF EXISTS] operator_with_argtypes_list opt_drop_behavior`.
    pub(super) fn parse_drop_operator(&mut self) -> Result<Node> {
        if let Some(kind) = is_class_or_family(self.peek_nth(2), self.peek_nth(3)) {
            self.pos += 3;
            let missing_ok = self.parse_opt_if_exists();
            let (names, amname) = self.parse_name_using()?;
            let behavior = self.parse_opt_drop_behavior();
            self.finish_stmt()?;
            let remove_type = if kind == PgToken::Family {
                ObjectType::ObjectOpfamily
            } else {
                ObjectType::ObjectOpclass
            };
            let mut object = vec![string_node(amname)];
            object.extend(names);
            return Ok(drop_stmt(
                remove_type,
                vec![list_node(object)],
                behavior,
                missing_ok,
                false,
            ));
        }
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let mut objects = vec![object_with_args_node(self.parse_operator_with_argtypes()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            objects.push(object_with_args_node(self.parse_operator_with_argtypes()?));
        }
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(drop_stmt(
            ObjectType::ObjectOperator,
            objects,
            behavior,
            missing_ok,
            false,
        ))
    }

    /// `DROP CAST opt_if_exists '(' Typename AS Typename ')'
    /// opt_drop_behavior` (gram.y 9112), the cursor at `DROP`: one `List`
    /// of the two types.
    pub(super) fn parse_drop_cast(&mut self) -> Result<Node> {
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let (source, target) = self.parse_cast_types()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        let object = list_node(vec![type_name_node(source), type_name_node(target)]);
        Ok(drop_stmt(
            ObjectType::ObjectCast,
            vec![object],
            behavior,
            missing_ok,
            false,
        ))
    }

    /// `DROP TRANSFORM opt_if_exists FOR Typename LANGUAGE name
    /// opt_drop_behavior` (gram.y 9168), the cursor at `DROP`: one `List`
    /// of the type and the language's `String`.
    pub(super) fn parse_drop_transform(&mut self) -> Result<Node> {
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let (type_name, lang) = self.parse_transform_for()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        let object = list_node(vec![type_name_node(type_name), string_node(lang)]);
        Ok(drop_stmt(
            ObjectType::ObjectTransform,
            vec![object],
            behavior,
            missing_ok,
            false,
        ))
    }
}
