//! Helpers every statement family shares (M4a-0, M4a-6a): token tests,
//! node and statement builders (`RenameStmt`, `DropStmt`), the `CREATE`
//! head, names, `RangeVar`, `RoleSpec`, constants, `DefElem` lists, column
//! lists, the whole `Typename`, `ConstraintAttributeSpec`, the `RENAME TO`
//! / `OWNER TO` / `SET SCHEMA` / `DEPENDS ON EXTENSION` forms, and
//! expressions in DDL (`'(' a_expr ')'`, `DEFAULT b_expr`, the end of an
//! expression).
//!
//! Each helper cites its rule in the vendored `third_party/postgresql/gram.y`
//! (REL_17_4) and was checked with `pg-parser-oracle dump-ast`. A helper
//! reads from the cursor and leaves the cursor past what it read. A token
//! it cannot take is a syntax error at that token only where every rule
//! that uses the helper rejects it there; the callers decide what may
//! follow.

use super::super::expr::{class, ends_expression, Class};
use super::super::indirection::is_star;
use super::super::names::{is_col_id, is_col_label, is_non_reserved_word, is_type_function_name};
use super::super::operators::binary_operator;
use super::super::select::continues_expression;
use super::super::{internal, is_keyword, offset_i32, sconst_value, Parser};
use crate::error::{Error, Result, Span};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, AlterObjectDependsStmt, AlterObjectSchemaStmt, AlterOwnerStmt, Boolean, Constraint,
    DefElem, DefElemAction, DropBehavior, DropStmt, Float, Integer, List, Node, ObjectType,
    RangeVar, RenameStmt, RoleSpec, RoleSpecType, String as PgString, Token as PgToken, TypeName,
};
use crate::values::numbers::{self, ConstValue};

/// A `Node` of `inner`.
pub(in crate::parser) fn node_of(inner: node::Node) -> Node {
    Node { node: Some(inner) }
}

/// `makeBoolean(value)`: a `Boolean` node.
pub(in crate::parser) fn boolean_node(boolval: bool) -> Node {
    node_of(node::Node::Boolean(Boolean { boolval }))
}

/// `makeInteger(ival)`: an `Integer` node.
pub(in crate::parser) fn integer_node(ival: i32) -> Node {
    node_of(node::Node::Integer(Integer { ival }))
}

/// `makeIntConst(ival, location)`: an integer `A_Const`.
pub(in crate::parser) fn int_const(ival: i32, location: i32) -> Node {
    NumericValue::Integer(ival).into_a_const(location)
}

/// A `String` node (`makeString`).
pub(in crate::parser) fn string_node(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

/// A `List` node over `items` (a list inside a list, as `any_name_list`
/// holds each `any_name`).
pub(in crate::parser) fn list_node(items: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::List(List { items })),
    }
}

/// A `RangeVar` node.
pub(in crate::parser) fn range_var_node(range_var: RangeVar) -> Node {
    Node {
        node: Some(node::Node::RangeVar(range_var)),
    }
}

/// A `RoleSpec` node.
pub(in crate::parser) fn role_spec_node(role: RoleSpec) -> Node {
    Node {
        node: Some(node::Node::RoleSpec(role)),
    }
}

/// A `DefElem` node.
pub(in crate::parser) fn def_elem_node(def: DefElem) -> Node {
    Node {
        node: Some(node::Node::DefElem(Box::new(def))),
    }
}

/// A `TypeName` node.
pub(in crate::parser) fn type_name_node(type_name: TypeName) -> Node {
    Node {
        node: Some(node::Node::TypeName(type_name)),
    }
}

/// `makeDefElem(name, arg, location)`: no namespace, `DEFELEM_UNSPEC`.
pub(in crate::parser) fn make_def_elem(name: String, arg: Option<Node>, location: i32) -> DefElem {
    make_def_elem_extended(
        String::new(),
        name,
        arg,
        DefElemAction::DefelemUnspec,
        location,
    )
}

/// `makeDefElemExtended(namespace, name, arg, action, location)`.
pub(in crate::parser) fn make_def_elem_extended(
    namespace: String,
    name: String,
    arg: Option<Node>,
    action: DefElemAction,
    location: i32,
) -> DefElem {
    DefElem {
        defnamespace: namespace,
        defname: name,
        arg: arg.map(Box::new),
        defaction: action.into(),
        location,
    }
}

/// The keyword id of `token`, if it is a keyword.
pub(in crate::parser) fn keyword_id(token: Option<&Token>) -> Option<PgToken> {
    match token?.kind {
        TokenKind::Keyword { token, .. } => Some(token),
        _ => None,
    }
}

/// Whether `token` is the operator token whose text is `text` (`=`, `*`,
/// `%`, `+`, `-`). scan.l returns a lone `+ - * / % ^ < > =` as itself.
pub(in crate::parser) fn is_op(sql: &str, token: Option<&Token>, text: &str) -> bool {
    token.is_some_and(|t| t.kind == TokenKind::Operator && t.text(sql) == text)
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

/// Whether `token` is a `reserved_keyword` (gram.y), so neither a ColId
/// nor a NonReservedWord. An `_LA` token is in no keyword list, so it is no
/// reserved keyword either.
pub(in crate::parser) fn is_reserved_keyword(token: &Token) -> bool {
    matches!(token.kind, TokenKind::Keyword { .. })
        && is_col_label(&token.kind)
        && !is_non_reserved_word(&token.kind)
}

/// Whether `token` can start a `func_type` (gram.y 8488), so a
/// `Typename`: `SETOF`, a `type_function_name` (IDENT, an unreserved or
/// type_func_name keyword: `GenericType`), or one of the col_name
/// keywords that start a `SimpleTypename` (`Numeric`, `Bit`, `Character`,
/// `ConstDatetime`, `ConstInterval`, `JsonType`; parser/typename.rs).
pub(in crate::parser) fn starts_func_type(token: &Token) -> bool {
    if is_type_function_name(&token.kind) {
        return true;
    }
    matches!(
        keyword_id(Some(token)),
        Some(
            PgToken::Setof
                | PgToken::IntP
                | PgToken::Integer
                | PgToken::Smallint
                | PgToken::Bigint
                | PgToken::Real
                | PgToken::FloatP
                | PgToken::DecimalP
                | PgToken::Dec
                | PgToken::Numeric
                | PgToken::BooleanP
                | PgToken::Bit
                | PgToken::Character
                | PgToken::CharP
                | PgToken::Varchar
                | PgToken::National
                | PgToken::Nchar
                | PgToken::Time
                | PgToken::Timestamp
                | PgToken::Interval
                | PgToken::Json
        )
    )
}

/// Whether `token` starts a `ColConstraint` (gram.y 3859): `CONSTRAINT`,
/// a `ColConstraintElem` (`NOT`, `NULL`, `UNIQUE`, `PRIMARY`, `CHECK`,
/// `DEFAULT`, `GENERATED`, `REFERENCES`), a `ConstraintAttr`
/// (`DEFERRABLE`, `INITIALLY`; `NOT` above) or `COLLATE`. A table's
/// `ColQualList` and a domain's share the rule.
pub(in crate::parser) fn starts_col_constraint(token: &Token) -> bool {
    matches!(
        keyword_id(Some(token)),
        Some(
            PgToken::Constraint
                | PgToken::Not
                | PgToken::NullP
                | PgToken::Unique
                | PgToken::Primary
                | PgToken::Check
                | PgToken::Default
                | PgToken::Generated
                | PgToken::References
                | PgToken::Deferrable
                | PgToken::Initially
                | PgToken::Collate
        )
    )
}

/// A `RenameStmt` of `rename_type` to `newname`, the other fields as
/// `makeNode` leaves those gram.y does not set: `relationType`
/// `OBJECT_ACCESS_METHOD` and `behavior` `DROP_RESTRICT` (both C's 0; the
/// oracle prints them), no `relation`, `object` or `subname`, not
/// `missing_ok`. The caller sets what its rule does.
pub(in crate::parser) fn rename_stmt(rename_type: ObjectType, newname: String) -> RenameStmt {
    RenameStmt {
        rename_type: rename_type.into(),
        relation_type: ObjectType::ObjectAccessMethod.into(),
        relation: None,
        object: None,
        subname: String::new(),
        newname,
        behavior: DropBehavior::DropRestrict.into(),
        missing_ok: false,
    }
}

/// A `RenameStmt` node.
pub(in crate::parser) fn rename_node(stmt: RenameStmt) -> Node {
    node_of(node::Node::RenameStmt(Box::new(stmt)))
}

/// A `DropStmt` node.
pub(in crate::parser) fn drop_stmt(
    remove_type: ObjectType,
    objects: Vec<Node>,
    behavior: DropBehavior,
    missing_ok: bool,
    concurrent: bool,
) -> Node {
    node_of(node::Node::DropStmt(DropStmt {
        objects,
        remove_type: remove_type.into(),
        behavior: behavior.into(),
        missing_ok,
        concurrent,
    }))
}

/// `makeRangeVarFromAnyName` (gram.y 19198) of `names` at `location`:
/// `relname`, `schemaname`, `catalogname` from the last name back, `inh`
/// false, `relpersistence` `"p"`. More than three names is the action's
/// error at `offset` ("improper qualified name (too many dotted names):
/// a.b.c.d"); so is none, which no caller passes.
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

/// The object an `ALTER ... RENAME TO | OWNER TO | SET SCHEMA` names, as
/// gram.y's `RenameStmt`, `AlterOwnerStmt` and `AlterObjectSchemaStmt`
/// put it in the tree ([`Parser::parse_alter_forms`]).
#[derive(Debug, Clone)]
pub(in crate::parser) enum AlterTarget {
    /// An `any_name` (`TYPE`, `DOMAIN`, `COLLATION`, `CONVERSION`,
    /// `STATISTICS`, `TEXT SEARCH ...`): `object` is a `List` of `String`s.
    AnyName(Vec<Node>),
    /// A `name` (`SERVER`, `PUBLICATION`, `SUBSCRIPTION`, `FOREIGN DATA
    /// WRAPPER`, `EXTENSION`, `EVENT TRIGGER`, `LANGUAGE`): `object` is a
    /// `String`.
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

/// `CAS_*` bits of `ConstraintAttributeSpec` (gram.y 6098).
const CAS_NOT_DEFERRABLE: u32 = 1 << 0;
const CAS_DEFERRABLE: u32 = 1 << 1;
const CAS_INITIALLY_IMMEDIATE: u32 = 1 << 2;
const CAS_INITIALLY_DEFERRED: u32 = 1 << 3;
const CAS_NOT_VALID: u32 = 1 << 4;
const CAS_NO_INHERIT: u32 = 1 << 5;

/// What a `ConstraintAttributeSpec` held
/// ([`Parser::parse_constraint_attribute_spec`]): its bits and the
/// location of its first element, for `processCASbits`' errors.
///
/// gram.y passes `@N` of the spec, which its `YYLLOC_DEFAULT` makes -1
/// (the spec starts `EMPTY`), so PostgreSQL's error has no position; the
/// oracle compares no error position, and this one is the spec's start.
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct CasBits {
    bits: u32,
    offset: usize,
}

/// Which flags a constraint takes from its `ConstraintAttributeSpec`
/// (`processCASbits`, gram.y 19273: `NULL` for a flag it does not take).
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct CasTakes {
    /// The name in the error (`CHECK`, `UNIQUE`, `PRIMARY KEY`,
    /// `TRIGGER`, ...).
    pub(in crate::parser) what: &'static str,
    pub(in crate::parser) deferrable: bool,
    pub(in crate::parser) not_valid: bool,
    pub(in crate::parser) no_inherit: bool,
}

/// The flags `processCASbits` sets ([`CasBits::flags`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::parser) struct CasFlags {
    pub(in crate::parser) deferrable: bool,
    pub(in crate::parser) initdeferred: bool,
    pub(in crate::parser) not_valid: bool,
    pub(in crate::parser) no_inherit: bool,
}

impl CasBits {
    /// `processCASbits(bits, @N, what, ...)`: each flag `takes` takes set
    /// from the bits (`initdeferred` with `deferrable`), and the action's
    /// error at the spec for a bit it does not take ("TRIGGER constraints
    /// cannot be marked NOT VALID"), checked in the action's order.
    pub(in crate::parser) fn flags(self, takes: CasTakes) -> Result<CasFlags> {
        let error = |verb: &str| Error::Syntax {
            message: format!("{} constraints cannot be marked {verb}", takes.what),
            offset: self.offset,
        };
        let mut flags = CasFlags::default();
        if self.bits & (CAS_DEFERRABLE | CAS_INITIALLY_DEFERRED) != 0 {
            if !takes.deferrable {
                return Err(error("DEFERRABLE"));
            }
            flags.deferrable = true;
        }
        flags.initdeferred = self.bits & CAS_INITIALLY_DEFERRED != 0;
        if self.bits & CAS_NOT_VALID != 0 {
            if !takes.not_valid {
                return Err(error("NOT VALID"));
            }
            flags.not_valid = true;
        }
        if self.bits & CAS_NO_INHERIT != 0 {
            if !takes.no_inherit {
                return Err(error("NO INHERIT"));
            }
            flags.no_inherit = true;
        }
        Ok(flags)
    }

    /// [`CasBits::flags`] into the `Constraint` `c`: `deferrable`,
    /// `initdeferred`, `skip_validation` (`NOT VALID`) and `is_no_inherit`,
    /// each only set (a flag already true stays true).
    pub(in crate::parser) fn apply(self, c: &mut Constraint, takes: CasTakes) -> Result<()> {
        let flags = self.flags(takes)?;
        c.deferrable |= flags.deferrable;
        c.initdeferred |= flags.initdeferred;
        c.skip_validation |= flags.not_valid;
        c.is_no_inherit |= flags.no_inherit;
        Ok(())
    }
}

/// What `CREATE [OR REPLACE] [OptTemp]` held, and the object keyword
/// after it ([`Parser::create_head`], [`Parser::read_create_head`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::parser) struct CreateHead {
    /// `opt_or_replace`: `OR REPLACE` (gram.y 8318).
    pub(in crate::parser) or_replace: bool,
    /// `OptTemp` (gram.y 3705): `Some("t")` for `TEMPORARY`, `TEMP`,
    /// `LOCAL TEMP[ORARY]` and `GLOBAL TEMP[ORARY]` (PostgreSQL warns on
    /// `GLOBAL`, which is no error), `Some("u")` for `UNLOGGED`, `None`
    /// if absent (the caller's default is `"p"`, `RELPERSISTENCE_PERMANENT`).
    pub(in crate::parser) persistence: Option<&'static str>,
    /// The keyword after the head (`TABLE`, `FUNCTION`, ...), if a keyword.
    pub(in crate::parser) object: Option<PgToken>,
    /// The keyword after that one, if a keyword (`FOREIGN TABLE`,
    /// `CONSTRAINT TRIGGER`, `UNIQUE INDEX`, ...).
    pub(in crate::parser) next: Option<PgToken>,
    /// How many tokens the head is, `CREATE` included.
    len: usize,
}

/// Push a `reloption_elem`'s `DefElem` onto `list`, or give its
/// `def_arg`'s error. Out of [`Parser::parse_reloption`]'s frame, which is
/// under that `def_arg`'s recursion; `arg` by reference, so that frame
/// holds no copy of it.
#[inline(never)]
fn push_reloption(
    list: &mut Vec<Node>,
    namespace: String,
    name: String,
    arg: &mut Option<Result<Node>>,
    location: i32,
) -> Result<()> {
    let arg = arg.take().transpose()?;
    list.push(def_elem_node(make_def_elem_extended(
        namespace,
        name,
        arg,
        DefElemAction::DefelemUnspec,
        location,
    )));
    Ok(())
}

/// A `def_arg` alternative (gram.y 6421), as [`Parser::parse_def_arg`]
/// tells them apart at its first token.
#[derive(Clone, Copy, Debug)]
enum DefArg<'a> {
    /// `Sconst`.
    Sconst,
    /// `NumericOnly`.
    NumericOnly,
    /// `qual_all_Op` as `OPERATOR(...)` or a qualified operator.
    QualOp,
    /// `qual_all_Op` as one operator token, with its name.
    Operator(&'a str),
    /// `NONE` or another `reserved_keyword`.
    Name(&'a Token),
    /// `func_type`.
    FuncType,
}

impl<'a> Parser<'a> {
    /// The token `n` tokens past the cursor (`0` is the cursor).
    pub(in crate::parser) fn peek_nth(&self, n: usize) -> Option<&'a Token> {
        self.tokens.get(self.pos + n)
    }

    /// Whether the cursor is the keyword `id` (by token id, never by text).
    pub(in crate::parser) fn at_keyword(&self, id: PgToken) -> bool {
        self.peek().is_some_and(|t| is_keyword(t, id))
    }

    /// The keyword `id` at the cursor, and move past it; else a syntax
    /// error at the cursor. Its byte offset as a tree location.
    pub(in crate::parser) fn expect_kw(&mut self, id: PgToken) -> Result<i32> {
        match self.peek() {
            Some(t) if is_keyword(t, id) => {
                self.bump();
                offset_i32(t.span.start)
            }
            t => Err(self.syntax(t)),
        }
    }

    /// A token of kind `kind` (`(`, `)`, `,`, ...) at the cursor, and move
    /// past it; else a syntax error at the cursor.
    pub(in crate::parser) fn expect_token(&mut self, kind: TokenKind) -> Result<&'a Token> {
        match self.peek() {
            Some(t) if t.kind == kind => {
                self.bump();
                Ok(t)
            }
            t => Err(self.syntax(t)),
        }
    }

    /// Whether the cursor is the end of the statement: `;` or the end of
    /// input.
    pub(in crate::parser) fn at_stmt_end(&self) -> bool {
        self.peek().is_none_or(|t| t.kind == TokenKind::Semicolon)
    }

    /// The end of a statement that is built whole: `;` or the end of input
    /// at the cursor, else a syntax error at the token there (nothing can
    /// follow a complete statement). A family whose statement is only
    /// partly built must not call this for the unbuilt rest: there the
    /// next token may be valid PostgreSQL, so it is Unsupported.
    pub(in crate::parser) fn finish_stmt(&self) -> Result<()> {
        match self.peek() {
            None => Ok(()),
            Some(t) if t.kind == TokenKind::Semicolon => Ok(()),
            Some(t) => Err(self.syntax(Some(t))),
        }
    }

    /// `stmt`, a statement built whole, then [`Parser::finish_stmt`]: a
    /// reader passes the result of its last step here instead of holding
    /// the node in its own frame while that step parses (parser/ddl/mod.rs,
    /// "Stack").
    pub(in crate::parser) fn finished(&self, stmt: Result<Node>) -> Result<Node> {
        let stmt = stmt?;
        self.finish_stmt()?;
        Ok(stmt)
    }

    // ---- CREATE head -------------------------------------------------

    /// `CREATE [OR REPLACE] [OptTemp]` at the cursor (which is `CREATE`),
    /// peeked only (the router's lookahead). `OR` with no `REPLACE` after
    /// it and `LOCAL`/`GLOBAL` with no `TEMP[ORARY]` after them end the
    /// head, so the object keyword is theirs and the family rejects it.
    pub(in crate::parser) fn create_head(&self) -> CreateHead {
        let mut head = CreateHead {
            len: 1,
            ..CreateHead::default()
        };
        let at = |n: usize| keyword_id(self.peek_nth(n));
        if at(1) == Some(PgToken::Or) && at(2) == Some(PgToken::Replace) {
            head.or_replace = true;
            head.len = 3;
        }
        let temp = |id: Option<PgToken>| matches!(id, Some(PgToken::Temp | PgToken::Temporary));
        match at(head.len) {
            id if temp(id) => {
                head.persistence = Some("t");
                head.len += 1;
            }
            Some(PgToken::Local | PgToken::Global) if temp(at(head.len + 1)) => {
                head.persistence = Some("t");
                head.len += 2;
            }
            Some(PgToken::Unlogged) => {
                head.persistence = Some("u");
                head.len += 1;
            }
            _ => {}
        }
        head.object = at(head.len);
        head.next = at(head.len + 1);
        head
    }

    /// [`Parser::create_head`], and move past the head: the cursor is then
    /// at the object keyword. Each family checks that its object takes
    /// what the head holds (`CREATE OR REPLACE TABLE` and `CREATE TEMP
    /// FUNCTION` are the oracle's syntax errors at the object keyword).
    pub(in crate::parser) fn read_create_head(&mut self) -> CreateHead {
        let head = self.create_head();
        self.pos += head.len;
        head
    }

    // ---- names -------------------------------------------------------

    /// `ColId` (gram.y 17468) at the cursor, its value, past it; else a
    /// syntax error there.
    pub(in crate::parser) fn parse_col_id(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_col_id(&t.kind) => self.take_name(t),
            t => Err(self.syntax(t)),
        }
    }

    /// `ColLabel` (gram.y 17491): any name or keyword (not an `_LA` token).
    pub(in crate::parser) fn parse_col_label(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_col_label(&t.kind) => self.take_name(t),
            t => Err(self.syntax(t)),
        }
    }

    /// `NonReservedWord` (gram.y 17482): IDENT or any non-reserved keyword.
    pub(in crate::parser) fn parse_non_reserved_word(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_non_reserved_word(&t.kind) => self.take_name(t),
            t => Err(self.syntax(t)),
        }
    }

    /// `NonReservedWord_or_Sconst` (gram.y 1885), its value.
    pub(in crate::parser) fn parse_non_reserved_word_or_sconst(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if class(t) == Class::String => Ok(self.parse_sconst()?.0),
            _ => self.parse_non_reserved_word(),
        }
    }

    /// `name_list: name | name_list ',' name` (gram.y 17157), `name:
    /// ColId`: `String` nodes.
    pub(in crate::parser) fn parse_name_list(&mut self) -> Result<Vec<Node>> {
        let mut names = vec![string_node(self.parse_col_id()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            names.push(string_node(self.parse_col_id()?));
        }
        Ok(names)
    }

    /// `any_name: ColId | ColId attrs` (gram.y 7003): `String` nodes. A
    /// token that is no ColId is a syntax error at it; for the rest see
    /// [`Parser::parse_any_name`]. No length check: `DROP TABLE a.b.c.d`
    /// is the oracle's `DropStmt` with four names.
    pub(in crate::parser) fn parse_any_name_nodes(&mut self) -> Result<Vec<Node>> {
        match self.peek() {
            Some(t) if is_col_id(&t.kind) => {}
            t => return Err(self.syntax(t)),
        }
        Ok(self
            .parse_any_name()?
            .into_iter()
            .map(string_node)
            .collect())
    }

    /// `any_name_list` (gram.y 6998): one `List` node per `any_name`.
    pub(in crate::parser) fn parse_any_name_list(&mut self) -> Result<Vec<Node>> {
        let mut names = vec![list_node(self.parse_any_name_nodes()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            names.push(list_node(self.parse_any_name_nodes()?));
        }
        Ok(names)
    }

    // ---- RangeVar ----------------------------------------------------

    /// `qualified_name: ColId | ColId indirection` (gram.y 17146), as
    /// `makeRangeVar` / `makeRangeVarFromQualifiedName` (gram.y 19198)
    /// build it: `relname`, then `schemaname`, then `catalogname` from the
    /// last name back, `inh` true, `relpersistence` `"p"`, no alias, the
    /// location of the first name.
    ///
    /// Each `.` is followed by an `attr_name` (`ColLabel`: any keyword, so
    /// `a.select` is valid); anything else after it is a syntax error at
    /// it. `indirection` also takes `.*` and `[...]`, which
    /// `check_qualified_name` rejects (the oracle: `TRUNCATE a.*`,
    /// `TRUNCATE a[1]`), so `*` after a `.` and a `[` after the name are
    /// syntax errors at that token. More than three names is the action's
    /// error at the first name (`TRUNCATE a.b.c.d`: "improper qualified
    /// name (too many dotted names): a.b.c.d").
    pub(in crate::parser) fn parse_qualified_name(&mut self) -> Result<RangeVar> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        if !is_col_id(&first.kind) {
            return Err(self.syntax(Some(first)));
        }
        let location = offset_i32(first.span.start)?;
        let mut names = vec![self.take_name(first)?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            self.bump();
            match self.peek() {
                Some(attr) if is_col_label(&attr.kind) => names.push(self.take_name(attr)?),
                attr => return Err(self.syntax(attr)),
            }
        }
        if let Some(t) = self.peek().filter(|t| t.kind == TokenKind::LBracket) {
            return Err(self.syntax(Some(t)));
        }
        let mut range_var = range_var_from_any_name(&names, location, first.span.start)?;
        range_var.inh = true;
        Ok(range_var)
    }

    /// `qualified_name_list` (gram.y 17134): `RangeVar` nodes.
    pub(in crate::parser) fn parse_qualified_name_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![range_var_node(self.parse_qualified_name()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(range_var_node(self.parse_qualified_name()?));
        }
        Ok(list)
    }

    /// `relation_expr` (gram.y 13757): `qualified_name`, `qualified_name
    /// '*'` (both `inh` true), `ONLY qualified_name` or `ONLY '('
    /// qualified_name ')'` (`inh` false; the location is the name's, inside
    /// the parentheses). The oracle (`TRUNCATE a, ONLY g, ONLY (h), i *`)
    /// gives each this tree; it rejects `ONLY a *` and `ONLY (a) *` at the
    /// `*`, which the caller sees next.
    pub(in crate::parser) fn parse_relation_expr(&mut self) -> Result<RangeVar> {
        if self.eat_keyword(PgToken::Only) {
            let paren = self.peek().is_some_and(|t| t.kind == TokenKind::LParen);
            if paren {
                self.bump();
            }
            let mut range_var = self.parse_qualified_name()?;
            if paren {
                self.expect_token(TokenKind::RParen)?;
            }
            range_var.inh = false;
            return Ok(range_var);
        }
        let range_var = self.parse_qualified_name()?;
        if self.peek().is_some_and(|t| is_star(self.sql, t)) {
            self.bump();
        }
        Ok(range_var)
    }

    /// `relation_expr_list` (gram.y 13796): `RangeVar` nodes.
    pub(in crate::parser) fn parse_relation_expr_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![range_var_node(self.parse_relation_expr()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(range_var_node(self.parse_relation_expr()?));
        }
        Ok(list)
    }

    // ---- RoleSpec ----------------------------------------------------

    /// `RoleSpec` (gram.y 17339) at the cursor:
    /// - `CURRENT_ROLE`, `CURRENT_USER`, `SESSION_USER` (reserved
    ///   keywords): that `roletype`, no name;
    /// - a `NonReservedWord` whose value (after downcasing or unquoting)
    ///   is `public`: `ROLESPEC_PUBLIC`, no name; so `public`, `PUBLIC`
    ///   and `"public"` are all PUBLIC, and `"PUBLIC"` is the role named
    ///   `PUBLIC`;
    /// - one whose value is `none`: the action's error, at it ("role name
    ///   \"none\" is reserved"; `none`, `NONE` and `"none"`; `"NONE"` is a
    ///   role);
    /// - any other: `ROLESPEC_CSTRING` with that name (`int`, `trim`,
    ///   `authorization`, `"current_user"`).
    ///
    /// The location is the token's. Anything else is a syntax error there
    /// (the oracle: `GRANT a TO select`, `TO user`, `TO current_catalog`).
    pub(in crate::parser) fn parse_role_spec(&mut self) -> Result<RoleSpec> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let special = match keyword_id(Some(token)) {
            Some(PgToken::CurrentRole) => Some(RoleSpecType::RolespecCurrentRole),
            Some(PgToken::CurrentUser) => Some(RoleSpecType::RolespecCurrentUser),
            Some(PgToken::SessionUser) => Some(RoleSpecType::RolespecSessionUser),
            _ => None,
        };
        if let Some(roletype) = special {
            self.bump();
            return Ok(RoleSpec {
                roletype: roletype.into(),
                rolename: String::new(),
                location,
            });
        }
        if !is_non_reserved_word(&token.kind) {
            return Err(self.syntax(Some(token)));
        }
        let name = self.take_name(token)?;
        match name.as_str() {
            "public" => Ok(RoleSpec {
                roletype: RoleSpecType::RolespecPublic.into(),
                rolename: String::new(),
                location,
            }),
            "none" => Err(Error::Syntax {
                message: "role name \"none\" is reserved".into(),
                offset: token.span.start,
            }),
            _ => Ok(RoleSpec {
                roletype: RoleSpecType::RolespecCstring.into(),
                rolename: name,
                location,
            }),
        }
    }

    /// `role_list: RoleSpec | role_list ',' RoleSpec` (gram.y 17381):
    /// `RoleSpec` nodes.
    pub(in crate::parser) fn parse_role_list(&mut self) -> Result<Vec<Node>> {
        let mut roles = vec![role_spec_node(self.parse_role_spec()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            roles.push(role_spec_node(self.parse_role_spec()?));
        }
        Ok(roles)
    }

    /// `RoleId: RoleSpec` (gram.y 17296): the role's name. The action
    /// rejects every `RoleSpec` that is not a plain name, at it: "role
    /// name \"public\" is reserved", "CURRENT_USER cannot be used as a
    /// role name here" (and `CURRENT_ROLE`, `SESSION_USER`); `none` is
    /// RoleSpec's own error (the oracle: `CREATE ROLE public`,
    /// `CREATE ROLE "public"`, `CREATE ROLE current_user`).
    pub(in crate::parser) fn parse_role_id(&mut self) -> Result<String> {
        let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
        let role = self.parse_role_spec()?;
        let reserved = |message: String| Error::Syntax { message, offset };
        match role.roletype() {
            RoleSpecType::RolespecCstring => Ok(role.rolename),
            RoleSpecType::RolespecPublic => {
                Err(reserved("role name \"public\" is reserved".into()))
            }
            RoleSpecType::RolespecSessionUser => Err(reserved(
                "SESSION_USER cannot be used as a role name here".into(),
            )),
            RoleSpecType::RolespecCurrentUser => Err(reserved(
                "CURRENT_USER cannot be used as a role name here".into(),
            )),
            RoleSpecType::RolespecCurrentRole => Err(reserved(
                "CURRENT_ROLE cannot be used as a role name here".into(),
            )),
            RoleSpecType::Undefined => Err(internal(offset, "a RoleSpec with no type")),
        }
    }

    // ---- small optional clauses ----------------------------------------

    /// `opt_drop_behavior` (gram.y 1147): `CASCADE`, `RESTRICT`, or
    /// nothing, which is `DROP_RESTRICT`.
    pub(in crate::parser) fn parse_opt_drop_behavior(&mut self) -> DropBehavior {
        if self.eat_keyword(PgToken::Cascade) {
            DropBehavior::DropCascade
        } else {
            self.eat_keyword(PgToken::Restrict);
            DropBehavior::DropRestrict
        }
    }

    /// `opt_if_exists: IF_P EXISTS | EMPTY` (gram.y 9125). `IF` is an
    /// unreserved keyword, so a name too (`DROP TABLE if`): only `IF`
    /// with `EXISTS` right after it is the clause, else nothing is read.
    pub(in crate::parser) fn parse_opt_if_exists(&mut self) -> bool {
        let clause = self.at_keyword(PgToken::IfP)
            && self
                .peek_nth(1)
                .is_some_and(|t| is_keyword(t, PgToken::Exists));
        if clause {
            self.pos += 2;
        }
        clause
    }

    /// `opt_if_not_exists: IF_P NOT EXISTS | EMPTY` (gram.y 6542). `IF`
    /// then `NOT` is the clause (no rule lets `NOT` follow a name where
    /// this clause may stand), so then `EXISTS` must follow: a syntax
    /// error at the token after `NOT` otherwise. `IF` with anything else
    /// after it is left for the caller (a name).
    pub(in crate::parser) fn parse_opt_if_not_exists(&mut self) -> Result<bool> {
        if !(self.at_keyword(PgToken::IfP)
            && self
                .peek_nth(1)
                .is_some_and(|t| is_keyword(t, PgToken::Not)))
        {
            return Ok(false);
        }
        self.pos += 2;
        self.expect_kw(PgToken::Exists)?;
        Ok(true)
    }

    /// `opt_with: WITH | WITH_LA | EMPTY` (gram.y 1187); whether one was
    /// read.
    pub(in crate::parser) fn parse_opt_with(&mut self) -> bool {
        self.eat_keyword(PgToken::With) || self.eat_keyword(PgToken::WithLa)
    }

    // ---- constants ---------------------------------------------------

    /// `Iconst: ICONST` (gram.y 17289): an integer token whose value fits
    /// `i32` (a larger one is an `FCONST`), and its location; else a
    /// syntax error at the cursor.
    pub(in crate::parser) fn parse_iconst_value(&mut self) -> Result<(i32, i32)> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::IntegerLiteral => {
                match numbers::number(t.text(self.sql)) {
                    ConstValue::Integer(value) => {
                        self.bump();
                        Ok((value, offset_i32(t.span.start)?))
                    }
                    _ => Err(self.syntax(Some(t))),
                }
            }
            t => Err(self.syntax(t)),
        }
    }

    /// `SignedIconst: Iconst | '+' Iconst | '-' Iconst` (gram.y 17292),
    /// and the location of its first token. `-` of an `Iconst` cannot
    /// overflow: an `Iconst` is at most `i32::MAX` (`-2147483648` is `-`
    /// and an `FCONST`, so no `SignedIconst`).
    pub(in crate::parser) fn parse_signed_iconst(&mut self) -> Result<(i32, i32)> {
        let first = self.peek();
        let sign = if is_op(self.sql, first, "-") {
            -1
        } else if is_op(self.sql, first, "+") {
            1
        } else {
            return self.parse_iconst_value();
        };
        let location = match first {
            Some(t) => offset_i32(t.span.start)?,
            None => return Err(self.syntax(None)),
        };
        self.bump();
        let (value, _) = self.parse_iconst_value()?;
        Ok((sign * value, location))
    }

    /// `Sconst: SCONST` (gram.y 17290) at the cursor: `'...'`, `E'...'`,
    /// a dollar-quoted string or `U&'...'`, its decoded value and
    /// location; else a syntax error there.
    pub(in crate::parser) fn parse_sconst(&mut self) -> Result<(String, i32)> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let value = match token.kind {
            TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString => sconst_value(self.sql, token)?,
            TokenKind::UnicodeStringLiteral => self.unicode_value(token)?,
            _ => return Err(self.syntax(Some(token))),
        };
        self.bump();
        Ok((value, offset_i32(token.span.start)?))
    }

    /// Whether a `NumericOnly` starts at the cursor: a number, or `+` or
    /// `-` and a number.
    pub(in crate::parser) fn at_numeric_only(&self) -> bool {
        let number = |t: Option<&Token>| t.is_some_and(|t| class(t) == Class::Number);
        number(self.peek())
            || ((is_op(self.sql, self.peek(), "+") || is_op(self.sql, self.peek(), "-"))
                && number(self.peek_nth(1)))
    }

    /// `NumericOnly` (gram.y 4961): `FCONST`, `'+' FCONST`, `'-' FCONST`
    /// (`doNegateFloat`: the text with `-` before it, gram.y 19008), or
    /// `SignedIconst`; and the location of its first token (the sign's).
    /// An integer token too large for `i32` is an `FCONST` (the oracle:
    /// `SET a TO -2147483648` is the Float `-2147483648`, `-0x10` the
    /// Integer -16, `+1.5` the Float `1.5`). A sign with no number after
    /// it is a syntax error at the token after the sign (`SET a TO -x` at
    /// `x`, `- -1` at the second `-`).
    pub(in crate::parser) fn parse_numeric_only(&mut self) -> Result<(NumericValue, i32)> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(first.span.start)?;
        let negative = if is_op(self.sql, Some(first), "-") {
            self.bump();
            true
        } else {
            if is_op(self.sql, Some(first), "+") {
                self.bump();
            }
            false
        };
        let Some(number) = self.peek().filter(|t| class(t) == Class::Number) else {
            return Err(self.syntax(self.peek()));
        };
        self.bump();
        let value = match numbers::number(number.text(self.sql)) {
            ConstValue::Integer(ival) if negative => NumericValue::Integer(-ival),
            ConstValue::Integer(ival) => NumericValue::Integer(ival),
            ConstValue::Float(fval) if negative => NumericValue::Float(format!("-{fval}")),
            ConstValue::Float(fval) => NumericValue::Float(fval),
            ConstValue::BitString(_) => {
                return Err(internal(
                    number.span.start,
                    "a number token decoded as bits",
                ))
            }
        };
        Ok((value, location))
    }

    /// `NumericOnly_list` (gram.y 4974): `Integer` and `Float` nodes.
    pub(in crate::parser) fn parse_numeric_only_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![self.parse_numeric_only()?.0.into_node()];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(self.parse_numeric_only()?.0.into_node());
        }
        Ok(list)
    }

    // ---- DefElem lists -------------------------------------------------

    /// `reloptions: '(' reloption_list ')'` (gram.y 3026), with
    /// `reloption_elem` (gram.y 3040): `ColLabel ['.' ColLabel] ['='
    /// def_arg]`, a `DefElem` at its first name, the first name its
    /// namespace when there are two (`toast.x = 'y'`). The oracle rejects
    /// `()` and a third name (`a.b.c = 1`, at the second `.`).
    pub(in crate::parser) fn parse_reloptions(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            self.parse_reloption(&mut list)?;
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

    /// One `reloption_elem` of [`Parser::parse_reloptions`], pushed onto
    /// `list`. A frame of its own: its `def_arg` recurses through a
    /// type's modifiers (`x = t(<expr>)`), and the loop's frame stays small
    /// under it (report jfzdqp: `parse_reloptions` was 5008 bytes in a
    /// debug build).
    #[inline(never)]
    fn parse_reloption(&mut self, list: &mut Vec<Node>) -> Result<()> {
        let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
        let mut name = self.parse_col_label()?;
        let mut namespace = String::new();
        if self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            self.bump();
            namespace = std::mem::replace(&mut name, self.parse_col_label()?);
        }
        let mut arg = if is_op(self.sql, self.peek(), "=") {
            self.bump();
            Some(self.parse_def_arg())
        } else {
            None
        };
        push_reloption(list, namespace, name, &mut arg, location)
    }

    /// `opt_reloptions: WITH reloptions | EMPTY` (gram.y 3030): only
    /// `WITH` right before `(` is the clause; anything else reads nothing
    /// (the caller decides what a `WITH` without `(` is).
    pub(in crate::parser) fn parse_opt_reloptions(&mut self) -> Result<Vec<Node>> {
        let clause = self.at_keyword(PgToken::With)
            && self
                .peek_nth(1)
                .is_some_and(|t| t.kind == TokenKind::LParen);
        if !clause {
            return Ok(Vec::new());
        }
        self.bump();
        self.parse_reloptions()
    }

    /// `definition: '(' def_list ')'` (gram.y 6403), with `def_elem:
    /// ColLabel '=' def_arg | ColLabel` (gram.y 6410): `DefElem` nodes at
    /// their names.
    pub(in crate::parser) fn parse_definition(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let location = offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))?;
            let name = self.parse_col_label()?;
            let arg = if is_op(self.sql, self.peek(), "=") {
                self.bump();
                Some(self.parse_def_arg()?)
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

    /// `def_arg` (gram.y 6421), the value of a `DefElem`:
    /// - `Sconst`: a `String` (`'x'`, `E'x'`, `$$x$$`, `U&'x'`);
    /// - `NumericOnly`: an `Integer` or `Float` (`10`, `-1`, `+ 2`, `.5`);
    /// - `qual_all_Op`: a `List` of `String`s, an operator token alone
    ///   (`+`, `<>`, `~~`, `*`; `!=` is `<>`) or `OPERATOR(a.b.+)`. A
    ///   `+` or `-` before a number is the number's sign;
    /// - `NONE`: the `String` `none`; any other `reserved_keyword`: the
    ///   `String` of its name (`select`, `null`, `true`, `in`);
    /// - `func_type`: a `TypeName` ([`Parser::parse_func_type`]: `int`,
    ///   `int[]`, `setof int`, `varchar(3)`, `a.b%type`, `off`).
    ///
    /// Anything else is a syntax error at it (the oracle: `$1`, `b'1'`,
    /// `-x` at `x`).
    ///
    /// **Stack.** Only `func_type` recurses (its type modifiers are
    /// expressions), so this frame only picks the alternative: each one's
    /// `Node` temporaries (584 bytes each in a debug build) are in
    /// [`Parser::parse_def_arg_type`] or [`Parser::parse_def_arg_leaf`]
    /// (report jfzdqp: this frame was 6144 bytes).
    pub(in crate::parser) fn parse_def_arg(&mut self) -> Result<Node> {
        let token = self.peek();
        match token.and_then(|t| self.def_arg_at(t)) {
            Some(DefArg::FuncType) => self.parse_def_arg_type(),
            Some(leaf) => self.parse_def_arg_leaf(leaf),
            None => Err(self.syntax(token)),
        }
    }

    /// The `def_arg` alternative `token`, at the cursor, starts, in
    /// [`Parser::parse_def_arg`]'s order.
    fn def_arg_at(&self, token: &'a Token) -> Option<DefArg<'a>> {
        Some(if class(token) == Class::String {
            DefArg::Sconst
        } else if self.at_numeric_only() {
            DefArg::NumericOnly
        } else if self.at_qual_op() {
            DefArg::QualOp
        } else if let Some((name, _)) = binary_operator(self.sql, token) {
            DefArg::Operator(name)
        } else if is_keyword(token, PgToken::None) || is_reserved_keyword(token) {
            DefArg::Name(token)
        } else if starts_func_type(token) {
            DefArg::FuncType
        } else {
            return None;
        })
    }

    /// A `def_arg` alternative that holds no expression.
    #[inline(never)]
    fn parse_def_arg_leaf(&mut self, leaf: DefArg<'a>) -> Result<Node> {
        match leaf {
            DefArg::Sconst => Ok(string_node(self.parse_sconst()?.0)),
            DefArg::NumericOnly => Ok(self.parse_numeric_only()?.0.into_node()),
            DefArg::QualOp => {
                let names = self.read_qual_op()?;
                Ok(list_node(names.into_iter().map(string_node).collect()))
            }
            DefArg::Operator(name) => {
                self.bump();
                Ok(list_node(vec![string_node(name.to_owned())]))
            }
            DefArg::Name(token) => Ok(string_node(self.take_name(token)?)),
            DefArg::FuncType => self.parse_def_arg_type(),
        }
    }

    /// `def_arg`'s `func_type`: a `TypeName` node.
    #[inline(never)]
    fn parse_def_arg_type(&mut self) -> Result<Node> {
        self.parse_func_type().map(type_name_node)
    }

    // ---- types ---------------------------------------------------------

    /// The whole `Typename` (gram.y 14043) at the cursor: `[SETOF]
    /// SimpleTypename`, its `opt_type_modifiers` (an `expr_list` in `(`,
    /// one nesting level), then `opt_array_bounds` or `ARRAY [n]`
    /// (parser/typename.rs). What may follow it is the caller's.
    ///
    /// Not on any recursion: each type modifier is a [`Parser::parse_expr`]
    /// from this frame, which bounds its own nesting.
    pub(in crate::parser) fn parse_typename(&mut self) -> Result<TypeName> {
        self.parse_typename_with_modifier_charge(1)
    }

    /// [`Parser::parse_typename`], charging `modifier_levels` (instead of 1)
    /// when `(` type modifiers are actually present.
    pub(in crate::parser) fn parse_typename_with_modifier_charge(
        &mut self,
        modifier_levels: usize,
    ) -> Result<TypeName> {
        let (mut type_name, modifiers) = self.parse_type_name()?;
        self.parse_type_modifiers_with_charge(&mut type_name, modifiers, modifier_levels)?;
        type_name.array_bounds = self.parse_array_bounds()?;
        Ok(*type_name)
    }

    /// `func_type` (gram.y 8488): `Typename`, `type_function_name attrs
    /// '%' TYPE_P`, or `SETOF type_function_name attrs '%' TYPE_P`. The
    /// `%TYPE` forms are a `TypeName` of the names with `pct_type` (and
    /// `setof`), at the first name (after `SETOF`). `attrs` is at least
    /// one `.attr_name`: the oracle rejects `a%type` at the `%`, which the
    /// caller sees after the `Typename` `a`.
    pub(in crate::parser) fn parse_func_type(&mut self) -> Result<TypeName> {
        self.parse_func_type_with_modifier_charge(1)
    }

    /// [`Parser::parse_func_type`], charging `modifier_levels` only when
    /// `(` type modifiers are actually present so modifier-free types
    /// (such as `RETURNS void` in nested `BEGIN ATOMIC` bodies) spend no
    /// extra nesting budget.
    pub(in crate::parser) fn parse_func_type_with_modifier_charge(
        &mut self,
        modifier_levels: usize,
    ) -> Result<TypeName> {
        let setof = usize::from(self.at_keyword(PgToken::Setof));
        if let Some(end) = self.pct_type_end(setof) {
            let Some(first) = self.peek_nth(setof) else {
                return Err(self.syntax(None));
            };
            let location = offset_i32(first.span.start)?;
            let mut names = Vec::new();
            let mut at = self.pos + setof;
            while at < end {
                if let Some(t) = self.tokens.get(at) {
                    names.push(string_node(self.name_value(t)?));
                }
                at += 2;
            }
            self.pos = end + 2;
            return Ok(TypeName {
                names,
                setof: setof == 1,
                pct_type: true,
                typemod: -1,
                location,
                ..TypeName::default()
            });
        }
        self.parse_typename_with_modifier_charge(modifier_levels)
    }

    /// The token index of the `%` of a `type_function_name attrs '%'
    /// TYPE_P` that starts `skip` tokens past the cursor, if one does.
    fn pct_type_end(&self, skip: usize) -> Option<usize> {
        let start = self.pos + skip;
        let first = self.tokens.get(start)?;
        if !is_type_function_name(&first.kind) {
            return None;
        }
        let mut at = start + 1;
        while let (Some(dot), Some(attr)) = (self.tokens.get(at), self.tokens.get(at + 1)) {
            if dot.kind != TokenKind::Dot || !is_col_label(&attr.kind) {
                break;
            }
            at += 2;
        }
        let pct = at > start + 1
            && is_op(self.sql, self.tokens.get(at), "%")
            && self
                .tokens
                .get(at + 1)
                .is_some_and(|t| is_keyword(t, PgToken::TypeP));
        pct.then_some(at)
    }

    // ---- expressions in DDL -------------------------------------------

    /// `'(' a_expr ')'` at the cursor (a `CHECK`, `USING`, `WITH CHECK`,
    /// `WHEN`, `GENERATED ... AS`, `SET EXPRESSION AS` clause, an index or
    /// partition key element): the expression. A `,` right after it is a
    /// syntax error: no `a_expr` goes on with a `,` outside brackets of
    /// its own, and no such rule takes one (the oracle, at each caller:
    /// `CHECK (a, b)`, `USING (a, b)`, `WHEN (x, y)`, `CREATE INDEX ON t
    /// ((a, b))`, `PARTITION BY RANGE ((a, b))`). Any other token that is
    /// not the `)` is [`Parser::expr_follow_error`]'s. Boxed, as
    /// [`Parser::parse_expr`] returns it (parser/ddl/mod.rs, "Stack").
    pub(in crate::parser) fn parse_paren_a_expr(&mut self) -> Result<Box<Node>> {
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

    /// The `b_expr` of a `DEFAULT b_expr` (gram.y 3956, `ColConstraintElem`:
    /// a table's column and a domain) at the cursor, past `DEFAULT`.
    ///
    /// [`Parser::parse_b_expr`] was built for POSITION's operands, where a
    /// `b_expr` is always followed by `IN` or `)`: it rejects the end of
    /// input and `COLLATE` right after the `b_expr` (both a syntax error
    /// there). After a `DEFAULT` both legitimately end it (`ALTER TABLE t
    /// ADD a int DEFAULT 1` at the end of a unit, `DEFAULT 'x' COLLATE
    /// "C"`, where `COLLATE` is the next `ColQual`). So when it fails with
    /// a syntax error at the end of input or at a `COLLATE` token, the
    /// `b_expr` is read again from the same start over a copy of just its
    /// tokens with a `,` (which ends a `b_expr` cleanly) in place of what
    /// ended it: valid only if that whole copy is one `b_expr`. Each token
    /// is copied at most once per `DEFAULT`, so the work stays linear, and
    /// the second read starts at the first one's depth, so it is bounded
    /// the same. (A workaround: the shared `parse_b_expr` needs a mode for
    /// this, reported for parser/operators.rs.) What may follow is
    /// [`Parser::default_b_expr_follow`]'s.
    pub(in crate::parser) fn parse_default_b_expr(&mut self) -> Result<Box<Node>> {
        let (start, depth) = (self.pos, self.depth);
        let first = self.parse_b_expr();
        let Err(Error::Syntax { offset, .. }) = &first else {
            return first;
        };
        let offset = *offset;
        let end = if offset == self.sql.len() {
            self.tokens.len()
        } else {
            match self.tokens.binary_search_by_key(&offset, |t| t.span.start) {
                Ok(i)
                    if self
                        .tokens
                        .get(i)
                        .is_some_and(|t| is_keyword(t, PgToken::Collate)) =>
                {
                    i
                }
                _ => return first,
            }
        };
        if end <= start {
            return first;
        }
        let Some(body) = self.tokens.get(start..end) else {
            return first;
        };
        let mut tokens = body.to_vec();
        tokens.push(Token {
            kind: TokenKind::Comma,
            span: self
                .tokens
                .get(end)
                .map_or(Span::new(offset, offset), |t| t.span),
        });
        // The decoded `U&` values of just these tokens (the list is in
        // token order), re-indexed from the copy's start: a binary search,
        // never a scan of every `U&` token in the input.
        let from = self.unicode.partition_point(|(i, _)| *i < start);
        let to = self.unicode.partition_point(|(i, _)| *i < end);
        let unicode: Vec<(usize, String)> = self
            .unicode
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .map(|(i, value)| (i - start, value.clone()))
            .collect();
        let mut sub = Parser {
            sql: self.sql,
            tokens: &tokens,
            unicode: &unicode,
            pos: 0,
            depth,
            max_depth: self.max_depth,
            height: 0,
            subquery: None,
            c_expr_at: None,
            json_query: None,
            insert_source: None,
            query_with_suffix: None,
            assignment_copies: 0,
            last_operand: (usize::MAX, usize::MAX),
            last_cast: usize::MAX,
            windowless: None,
        };
        let expr = match sub.parse_b_expr() {
            Ok(expr) => expr,
            Err(Error::Syntax { offset: o, .. }) if o == offset => return first,
            Err(e) => return Err(e),
        };
        if sub.pos + 1 != tokens.len() {
            return Err(match self.tokens.get(start + sub.pos) {
                Some(at) => self.unsupported(at, "column DEFAULT"),
                None => self.syntax(None),
            });
        }
        // The failed first read left its levels open (an error ends a
        // parse); this one closed them all.
        self.pos = end;
        self.depth = depth;
        self.height = sub.height;
        Ok(expr)
    }

    /// The token after a `DEFAULT b_expr` ([`Parser::parse_default_b_expr`]):
    /// `Ok` at the end of the statement and at a token that starts a
    /// `ColConstraint` ([`starts_col_constraint`]), and, when `in_list` (a
    /// column of a table element list or of an `alter_table_cmd`), at `,`
    /// and `)` (the callers check which). Else a syntax error where the
    /// oracle rejects after any `b_expr`: what [`ends_expression`] names,
    /// an `a_expr`-only keyword such as `AND`, `IS` or `AT`, `NOT_LA`
    /// (which only starts `NOT LIKE`, `NOT IN` and their kin: `b_expr` has
    /// neither boolean operators nor `IS [NOT] NULL` nor `AT TIME ZONE`),
    /// and `,` and `)` when not `in_list` (a domain: the oracle, `CREATE
    /// DOMAIN d int DEFAULT 1, 2`). Unsupported for any other token: it
    /// may go on with an expression not built yet.
    pub(in crate::parser) fn default_b_expr_follow(&self, in_list: bool) -> Result<()> {
        match self.peek() {
            None => Ok(()),
            Some(t) if t.kind == TokenKind::Semicolon || starts_col_constraint(t) => Ok(()),
            Some(t) if matches!(t.kind, TokenKind::Comma | TokenKind::RParen) => {
                if in_list {
                    Ok(())
                } else {
                    Err(self.syntax(Some(t)))
                }
            }
            Some(t)
                if ends_expression(t)
                    || continues_expression(t)
                    || is_keyword(t, PgToken::NotLa) =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token after a column DEFAULT")),
        }
    }

    /// The error for `token`, which the caller cannot take right after an
    /// `a_expr` that [`Parser::parse_expr`] returned in DDL:
    /// - the end of input and `;`: a syntax error (the caller needed more);
    /// - what [`ends_expression`] names (a number, a string, `$n`, `..`):
    ///   the oracle rejects it after any expression;
    /// - a `BARE_LABEL` keyword that could continue the expression (`AND`,
    ///   `OR`, `IS`, `BETWEEN`, `IN`, `LIKE`, ...): `parse_expr` leaves one
    ///   only where a `SELECT` target would take it as a label
    ///   (module docs), and no DDL rule takes a label there, so a syntax
    ///   error;
    /// - anything else: Unsupported (it may go on with an expression not
    ///   built yet).
    ///
    /// Only for an `a_expr`: after a `b_expr` (`parse_b_expr`) a keyword
    /// such as `COLLATE` legitimately ends it (a column's `DEFAULT 'x'
    /// COLLATE "C"`), so that caller decides itself.
    pub(in crate::parser) fn expr_follow_error(&self, token: Option<&Token>) -> Error {
        match token {
            None => self.syntax(None),
            Some(t)
                if t.kind == TokenKind::Semicolon
                    || ends_expression(t)
                    || continues_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token after an expression"),
        }
    }
}

impl Parser<'_> {
    /// The byte offset of the cursor's token (or the end of input) as a
    /// tree location.
    pub(in crate::parser) fn cursor_location(&self) -> Result<i32> {
        offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))
    }

    /// Unsupported at the cursor (or a syntax error at the end of input).
    pub(in crate::parser) fn unsupported_here(&self, context: &str) -> Error {
        match self.peek() {
            Some(t) => self.unsupported(t, context),
            None => self.syntax(None),
        }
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

    /// `'(' columnList ')'` (gram.y 4317, `columnElem: ColId`): `String`
    /// nodes.
    pub(in crate::parser) fn parse_column_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let list = self.parse_name_list()?;
        self.expect_token(TokenKind::RParen)?;
        Ok(list)
    }

    /// `opt_column_list: '(' columnList ')' | EMPTY` (gram.y 4312):
    /// `String` nodes.
    pub(in crate::parser) fn parse_opt_column_list(&mut self) -> Result<Vec<Node>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(Vec::new());
        }
        self.parse_column_list()
    }

    /// `'(' expr_list ')'`: one or more `a_expr` items.
    #[inline(never)]
    pub(in crate::parser) fn parse_paren_expr_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            if let Some(error) = self.clause_expr_start_error() {
                return Err(error);
            }
            list.push(*self.parse_expr()?);
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                // Named arguments belong to func_arg_expr.
                Some(t) if matches!(t.kind, TokenKind::ColonEq | TokenKind::EqualsGt) => {
                    return Err(self.syntax(Some(t)));
                }
                t => return Err(self.expr_follow_error(t)),
            }
        }
    }

    /// `opt_type_modifiers: '(' expr_list ')' | EMPTY` (gram.y 14109) into
    /// `type_name.typmods`, when the type takes modifiers (`modifiers`) and
    /// a `(` is at the cursor. One nesting level; each modifier is a
    /// [`Parser::parse_expr`], which bounds its own nesting.
    pub(in crate::parser) fn parse_type_modifiers(
        &mut self,
        type_name: &mut TypeName,
        modifiers: bool,
    ) -> Result<()> {
        self.parse_type_modifiers_with_charge(type_name, modifiers, 1)
    }

    fn parse_type_modifiers_with_charge(
        &mut self,
        type_name: &mut TypeName,
        modifiers: bool,
        levels: usize,
    ) -> Result<()> {
        let Some(open) = self
            .peek()
            .filter(|t| modifiers && t.kind == TokenKind::LParen)
        else {
            return Ok(());
        };
        self.enter_levels(open, levels)?;
        self.bump();
        let result = loop {
            let item = match self.parse_expr() {
                Ok(item) => item,
                Err(err) => break Err(err),
            };
            type_name.typmods.push(*item);
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break Ok(());
                }
                // An `expr_list`: no `ORDER BY` (the oracle:
                // `SELECT 1::t(a ORDER BY b)`).
                Some(t) if is_keyword(t, PgToken::Order) => break Err(self.syntax(Some(t))),
                t => break Err(self.after_type_modifier(t, false)),
            }
        };
        self.depth -= levels;
        result
    }

    /// `ConstraintAttributeSpec` (gram.y 6098): `ConstraintAttributeElem`s
    /// (gram.y 6127: `NOT DEFERRABLE`, `DEFERRABLE`, `INITIALLY
    /// IMMEDIATE`, `INITIALLY DEFERRED`, `NOT VALID`, `NO INHERIT`) until a
    /// token that starts none, each checked against the bits before it
    /// (the action's errors at the element: `INITIALLY DEFERRED` with `NOT
    /// DEFERRABLE`, and the conflicting pairs). Repeating an element is
    /// valid (`DEFERRABLE DEFERRABLE`). `NO`, `NOT` and `INITIALLY` must go
    /// on with their second keyword. For a table's constraints and a
    /// constraint trigger; [`CasBits::flags`] is `processCASbits`.
    pub(in crate::parser) fn parse_constraint_attribute_spec(&mut self) -> Result<CasBits> {
        let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
        let mut bits = 0;
        while let Some(token) = self.peek() {
            let next = keyword_id(self.peek_nth(1));
            let bit = match keyword_id(Some(token)) {
                Some(PgToken::Deferrable) => CAS_DEFERRABLE,
                Some(PgToken::Not) => match next {
                    Some(PgToken::Deferrable) => CAS_NOT_DEFERRABLE,
                    Some(PgToken::Valid) => CAS_NOT_VALID,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                Some(PgToken::Initially) => match next {
                    Some(PgToken::Immediate) => CAS_INITIALLY_IMMEDIATE,
                    Some(PgToken::Deferred) => CAS_INITIALLY_DEFERRED,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                Some(PgToken::No) => match next {
                    Some(PgToken::Inherit) => CAS_NO_INHERIT,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                _ => break,
            };
            self.pos += if bit == CAS_DEFERRABLE { 1 } else { 2 };
            let spec = bits | bit;
            let both = |a: u32, b: u32| spec & (a | b) == (a | b);
            let message = if both(CAS_NOT_DEFERRABLE, CAS_INITIALLY_DEFERRED) {
                Some("constraint declared INITIALLY DEFERRED must be DEFERRABLE")
            } else if both(CAS_NOT_DEFERRABLE, CAS_DEFERRABLE)
                || both(CAS_INITIALLY_IMMEDIATE, CAS_INITIALLY_DEFERRED)
            {
                Some("conflicting constraint properties")
            } else {
                None
            };
            if let Some(message) = message {
                return Err(Error::Syntax {
                    message: message.into(),
                    offset: token.span.start,
                });
            }
            bits = spec;
        }
        Ok(CasBits { bits, offset })
    }

    /// `opt_no DEPENDS ON EXTENSION name` (gram.y 9880 to 9932, `opt_no`
    /// 9944) at the cursor (`NO` or `DEPENDS`), after `ALTER <object>
    /// <name>` (a routine, a trigger, an index, a materialized view): an
    /// `AlterObjectDependsStmt` of `relation` and `object`, `remove` for
    /// `NO`. After `NO` only `DEPENDS` may follow.
    pub(in crate::parser) fn parse_depends_on_extension(
        &mut self,
        objtype: ObjectType,
        relation: Option<RangeVar>,
        object: Option<Node>,
    ) -> Result<Node> {
        let remove = self.eat_keyword(PgToken::No);
        self.expect_kw(PgToken::Depends)?;
        self.expect_kw(PgToken::On)?;
        self.expect_kw(PgToken::Extension)?;
        let extname = self.parse_col_id()?;
        Ok(node_of(node::Node::AlterObjectDependsStmt(Box::new(
            AlterObjectDependsStmt {
                object_type: objtype.into(),
                relation,
                object: object.map(Box::new),
                extname: Some(PgString { sval: extname }),
                remove,
            },
        ))))
    }

    /// After `ALTER <object> <name>`: `RENAME TO name` (gram.y 9278,
    /// `RenameStmt`), `OWNER TO RoleSpec` (gram.y 10290, `AlterOwnerStmt`)
    /// or `SET SCHEMA name` (gram.y 9954, `AlterObjectSchemaStmt`), each
    /// only if `forms` names it, and then the end of the statement. Any
    /// other token there may start an `ALTER` form not built here (`ALTER
    /// TYPE a ADD ATTRIBUTE`, `ALTER SERVER s OPTIONS (...)`), so it is
    /// Unsupported, and so is a form the object does not take; with
    /// `forms.only` both are syntax errors.
    ///
    /// The oracle (`ALTER SCHEMA a RENAME TO b`, `ALTER SERVER a RENAME TO
    /// b`, `ALTER TYPE a OWNER TO r`): `RenameStmt` holds the name in
    /// `subname` for `SCHEMA` and `TABLESPACE`, else as `object`
    /// ([`rename_stmt`]'s defaults otherwise).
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
                let mut stmt = rename_stmt(kind, newname);
                match &target {
                    AlterTarget::SubName(name) => stmt.subname = name.clone(),
                    _ => stmt.object = Some(Box::new(target.object())),
                }
                return self.finish_stmt().map(|()| rename_node(stmt));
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
        Ok(node_of(stmt))
    }
}

/// A `NumericOnly` value ([`Parser::parse_numeric_only`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::parser) enum NumericValue {
    /// `makeInteger`: an `Integer`.
    Integer(i32),
    /// `makeFloat`: a `Float` with the source text (and a `-`).
    Float(String),
}

impl NumericValue {
    /// The value as gram.y's `NumericOnly` makes it: an `Integer` or a
    /// `Float` node.
    pub(in crate::parser) fn into_node(self) -> Node {
        Node {
            node: Some(match self {
                NumericValue::Integer(ival) => node::Node::Integer(Integer { ival }),
                NumericValue::Float(fval) => node::Node::Float(Float { fval }),
            }),
        }
    }

    /// `makeAConst(NumericOnly, location)`: an `A_Const` with `ival` or
    /// `fval` (gram.y's `var_value`).
    pub(in crate::parser) fn into_a_const(self, location: i32) -> Node {
        use crate::protobuf::{a_const, AConst};
        let val = match self {
            NumericValue::Integer(ival) => a_const::Val::Ival(Integer { ival }),
            NumericValue::Float(fval) => a_const::Val::Fval(Float { fval }),
        };
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(val),
            })),
        }
    }
}
