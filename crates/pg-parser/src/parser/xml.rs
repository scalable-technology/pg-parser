//! XML functions: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) `XMLCONCAT` (line 15867),
//! `XMLELEMENT` (lines 15871 to 15883; `xml_attributes`,
//! `xml_attribute_list`, lines 16121 and 16124), `XMLEXISTS` (line 15887;
//! `xmlexists_argument`, `xml_passing_mech`, lines 16161 and 16180),
//! `XMLFOREST` (line 15896), `XMLPARSE` (line 15900;
//! `document_or_content`, `xml_whitespace_option`, lines 16146 and 16155),
//! `XMLPI` (lines 15910 and 15914), `XMLROOT` (line 15918;
//! `xml_root_version`, `opt_xml_root_standalone`, lines 16105 and 16111)
//! and `XMLSERIALIZE` (line 15923; `xml_indent_option`, line 16150).
//!
//! Lane: M2e-9. parser/expr.rs routes each start here
//! ([`Parser::parse_c_expr`]): the col_name keyword before `(` (alone each
//! is a column: `SELECT xmlconcat`, `SELECT xmlconcat.a`).
//!
//! **The trees**, as the oracle dumps them. Each is at its keyword.
//! `makeXmlExpr` gives an `XmlExpr` whose `xmloption` is 0 in C,
//! `XMLOPTION_DOCUMENT` (the protobuf's 1), unless the form sets it:
//! - `XMLCONCAT(expr_list)`: `IS_XMLCONCAT`, the list in `args`;
//! - `XMLELEMENT(NAME label [, XMLATTRIBUTES(attrs)] [, expr_list])`:
//!   `IS_XMLELEMENT`, the label in `name`, the attributes in `named_args`,
//!   the content in `args`;
//! - `XMLFOREST(attrs)`: `IS_XMLFOREST`, the list in `named_args`;
//! - an attribute (`xml_attribute_el`): a `ResTarget` at the first token
//!   of its `a_expr`, named by the `ColLabel` after `AS`, else unnamed;
//! - `XMLPARSE(DOCUMENT|CONTENT a [PRESERVE|STRIP WHITESPACE])`:
//!   `IS_XMLPARSE`, `args` the `a_expr` and a boolean constant at -1 (true
//!   for `PRESERVE`), `xmloption` the first keyword;
//! - `XMLPI(NAME label [, a])`: `IS_XMLPI`;
//! - `XMLROOT(a, VERSION v | VERSION NO VALUE [, STANDALONE ...])`:
//!   `IS_XMLROOT`, `args` the `a_expr`, the version (`NO VALUE` a null
//!   constant at -1) and an integer constant at -1: `XML_STANDALONE_YES`
//!   0, `_NO` 1, `_NO_VALUE` 2, `_OMITTED` 3;
//! - `XMLSERIALIZE(DOCUMENT|CONTENT a AS SimpleTypename [[NO] INDENT])`: an
//!   `XmlSerialize` (no `SETOF`, no array bounds: the oracle rejects
//!   `AS setof text` and `AS text[]`);
//! - `XMLEXISTS(c PASSING [BY REF|BY VALUE] c [BY REF|BY VALUE])`: the call
//!   `pg_catalog.xmlexists(c, c)`, `COERCE_SQL_SYNTAX`. Its operands are
//!   `c_expr`s ([`Parser::parse_xml_c_expr`]).
//!
//! **What may follow.** Each is a `func_expr` with no indirection: `.`,
//! `[` and `(` after it are the oracle's syntax error (`SELECT
//! xmlconcat(a)[1]`, `xmlconcat(a)(1)`, `xmlserialize(document a AS
//! text).b`); the oracle rejects `OVER`, `FILTER` and `WITHIN GROUP` after
//! it too (only a `func_application` takes them), which what follows a
//! target or an operand decides. `::` casts it, and an operator, a BETWEEN
//! lower bound (a `b_expr`) included, takes it.
//!
//! **Depth, height and stack.** The `(` of a form opens one nesting level
//! ([`Parser::enter`]), closed at its `)`, and so do the `(` of
//! XMLSERIALIZE's type modifiers; `XMLATTRIBUTES (` opens none (its list
//! is read in the form's loop, and each attribute's `a_expr` is one
//! [`Parser::parse_expr`] as the content's are). Heights: an `XmlExpr` is
//! one higher than its tallest child (an `a_expr`, a constant, or a
//! `ResTarget`, itself one higher than its value), and a leaf (0) with no
//! child (`xmlelement(name a)`); an `XmlSerialize` one higher than its
//! `a_expr` and its type modifiers (the `TypeName` counts as a `TypeCast`'s
//! does, parser/typename.rs); the XMLEXISTS call one higher than its
//! operands. Past `max_depth` RecursionLimit at the form's `(`. One level
//! is this module's loop frame ([`Parser::parse_xml_expr`]) and one
//! `parse_expr` (or, for an XMLEXISTS operand, [`Parser::parse_xml_c_expr`]
//! and [`Parser::parse_operand`]), with the state on the heap and the nodes
//! built in frames off the recursion, as a CASE level is
//! (parser/special.rs). Measured (debug, 256 KiB, depth bound lifted):
//! 720 to 744 bytes a level for each form nested in an `a_expr` argument,
//! 787 for XMLEXISTS nested in its operand (parentheses: 695), so
//! `max_depth` levels of each fit (the tests at the end).

use super::expr::{ends_expression, starts_no_expression};
use super::names::is_col_label;
use super::{internal, is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, Boolean, CoercionForm, FuncCall, Integer, Node, ResTarget,
    String as PgString, Token as PgToken, TypeName, XmlExpr, XmlExprOp, XmlOptionType,
    XmlSerialize,
};

/// An XML function of `func_expr_common_subexpr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Concat,
    Element,
    Exists,
    Forest,
    Parse,
    Pi,
    Root,
    Serialize,
}

impl Form {
    fn of(id: PgToken) -> Option<Self> {
        Some(match id {
            PgToken::Xmlconcat => Form::Concat,
            PgToken::Xmlelement => Form::Element,
            PgToken::Xmlexists => Form::Exists,
            PgToken::Xmlforest => Form::Forest,
            PgToken::Xmlparse => Form::Parse,
            PgToken::Xmlpi => Form::Pi,
            PgToken::Xmlroot => Form::Root,
            PgToken::Xmlserialize => Form::Serialize,
            _ => return None,
        })
    }
}

/// An expression of a form: what it is, so where it goes and what may
/// follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    /// An `a_expr` of an `expr_list` (XMLCONCAT's, XMLELEMENT's content):
    /// `,` and the next one, or `)`.
    List,
    /// The `a_expr` of an `xml_attribute_el`: `[AS ColLabel]`, then `,`
    /// and the next one, or `)`.
    Attribute,
    /// XMLPARSE's `a_expr`: `[PRESERVE|STRIP WHITESPACE]` and `)`.
    Parse,
    /// XMLPI's `a_expr`: `)`.
    Pi,
    /// XMLROOT's first `a_expr`: `,` and `VERSION`.
    Root,
    /// XMLROOT's version `a_expr`: `[, STANDALONE ...]` and `)`.
    Version,
    /// XMLSERIALIZE's `a_expr`: `AS SimpleTypename`.
    Serialize,
    /// A type modifier of XMLSERIALIZE's type: `,` and the next one, or `)`.
    Typmod,
    /// XMLEXISTS's first `c_expr`: `PASSING`.
    Exists,
    /// XMLEXISTS's `c_expr` after `PASSING`: `[BY REF|BY VALUE]` and `)`.
    Passing,
}

impl Item {
    /// Whether the item is a `c_expr` ([`Parser::parse_xml_c_expr`]), not
    /// an `a_expr`.
    fn is_c_expr(self) -> bool {
        matches!(self, Item::Exists | Item::Passing)
    }
}

/// Where [`Parser::read_xml`] is: before the next token to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Right after the form's `(`.
    Open,
    /// Right after an item of this kind.
    After(Item),
    /// After XMLELEMENT's `NAME ColLabel`, or the `)` of its
    /// `xml_attributes`: `,` and more, or `)`.
    Element { attributes: bool },
    /// After XMLPI's `NAME ColLabel`: `,` and an `a_expr`, or `)`.
    PiName,
    /// After XMLROOT's `VERSION NO VALUE`: `[, STANDALONE ...]` and `)`.
    NoValue,
    /// After XMLSERIALIZE's type: `[[NO] INDENT]` and `)`.
    Indent,
}

/// The form [`Parser::parse_xml_expr`] is reading. On the heap: the frame
/// that holds it is on the recursion.
struct Xml {
    form: Form,
    /// The byte offset of the keyword: the node's location.
    at: usize,
    /// The `(` token: where its RecursionLimit is.
    open: usize,
    phase: Phase,
    /// The item the caller parses next ([`Parser::xml_step`]), and the byte
    /// offset of its first token (an attribute's location).
    item: Item,
    item_at: usize,
    /// XMLELEMENT's and XMLPI's `ColLabel`.
    name: String,
    named_args: Vec<Node>,
    args: Vec<Node>,
    xmloption: XmlOptionType,
    /// XMLSERIALIZE's `a_expr`, type and `INDENT`.
    expr: Option<Box<Node>>,
    type_name: Option<Box<TypeName>>,
    indent: bool,
    /// The height of the tallest child, if there is one.
    tallest: Option<usize>,
    /// The `)` was read.
    done: bool,
    /// The error that ended the form, if any.
    error: Option<Error>,
}

/// An `AConst` at -1, as gram.y's actions make the constants they add.
fn added_const(val: Option<a_const::Val>) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: val.is_none(),
            location: -1,
            val,
        })),
    }
}

/// `makeIntConst(ival, -1)`.
fn int_const(ival: i32) -> Node {
    added_const(Some(a_const::Val::Ival(Integer { ival })))
}

/// The node of the whole form `xml`, as gram.y's action makes it. Never
/// inlined: a `Node` is 584 bytes, and this frame is never on the
/// recursion.
#[inline(never)]
fn xml_node(xml: &mut Xml) -> Result<Box<Node>> {
    let location = offset_i32(xml.at)?;
    let args = std::mem::take(&mut xml.args);
    let op = match xml.form {
        Form::Exists => {
            let names = ["pg_catalog", "xmlexists"].map(|sval| Node {
                node: Some(node::Node::String(PgString {
                    sval: sval.to_owned(),
                })),
            });
            return Ok(Box::new(Node {
                node: Some(node::Node::FuncCall(Box::new(FuncCall {
                    funcname: names.into(),
                    args,
                    funcformat: CoercionForm::CoerceSqlSyntax.into(),
                    location,
                    ..FuncCall::default()
                }))),
            }));
        }
        Form::Serialize => {
            return Ok(Box::new(Node {
                node: Some(node::Node::XmlSerialize(Box::new(XmlSerialize {
                    xmloption: xml.xmloption.into(),
                    expr: xml.expr.take(),
                    type_name: xml.type_name.take().map(|t| *t),
                    indent: xml.indent,
                    location,
                }))),
            }));
        }
        Form::Concat => XmlExprOp::IsXmlconcat,
        Form::Element => XmlExprOp::IsXmlelement,
        Form::Forest => XmlExprOp::IsXmlforest,
        Form::Parse => XmlExprOp::IsXmlparse,
        Form::Pi => XmlExprOp::IsXmlpi,
        Form::Root => XmlExprOp::IsXmlroot,
    };
    Ok(Box::new(Node {
        node: Some(node::Node::XmlExpr(Box::new(XmlExpr {
            op: op.into(),
            name: std::mem::take(&mut xml.name),
            named_args: std::mem::take(&mut xml.named_args),
            args,
            xmloption: xml.xmloption.into(),
            location,
            ..XmlExpr::default()
        }))),
    }))
}

/// An unnamed `ResTarget` over `val` at `location` (`xml_attribute_el:
/// a_expr`); `AS ColLabel` names it later ([`Parser::read_xml`]).
#[inline(never)]
fn attribute(val: Box<Node>, location: usize) -> Result<Node> {
    Ok(Node {
        node: Some(node::Node::ResTarget(Box::new(ResTarget {
            val: Some(val),
            location: offset_i32(location)?,
            ..ResTarget::default()
        }))),
    })
}

impl Parser<'_> {
    /// The XML function at the cursor: `XMLCONCAT`, `XMLELEMENT`,
    /// `XMLEXISTS`, `XMLFOREST`, `XMLPARSE`, `XMLPI`, `XMLROOT` or
    /// `XMLSERIALIZE`, before `(`, then zero or more `:: Typename`. The
    /// node is [`xml_node`]'s (see the module docs).
    ///
    /// **Errors** (the oracle, each a syntax error at the token): where a
    /// keyword, a `ColLabel`, `,` or `)` of the form is expected, any other
    /// token (`xmlelement(a)` at `a`, `xmlpi(name a b)`, `xmlroot(a, b)`,
    /// `xmlserialize(a AS text)` at `a`, `xmlroot(a, version 1, standalone
    /// maybe)`, `xmlelement(name a, xmlattributes(b), c, xmlattributes(d))`
    /// at the second `(`); where an expression is expected, a token that
    /// starts none ([`starts_no_expression`]: `xmlconcat()`,
    /// `xmlroot(a, version)`); after an expression what
    /// [`Parser::xml_arg_error`] names.
    ///
    /// **Depth and stack.** See the module docs: one level is this frame
    /// and one [`Parser::parse_expr`] (or [`Parser::parse_xml_c_expr`]);
    /// the work is in [`Parser::open_xml`], [`Parser::xml_step`],
    /// [`Parser::push_xml_item`] and [`Parser::finish_xml`], which are never
    /// on the recursion.
    #[inline(never)]
    pub(super) fn parse_xml_expr(&mut self) -> Result<Box<Node>> {
        let mut xml = self.open_xml();
        while self.xml_step(&mut xml) {
            let item = if xml.item.is_c_expr() {
                self.parse_xml_c_expr()
            } else {
                self.parse_expr()
            };
            self.push_xml_item(&mut xml, item);
        }
        self.finish_xml(&mut xml)
    }

    /// The form's keyword at the cursor: move past it and its `(` (which
    /// parser/expr.rs routes here only before), open the level, and make
    /// the state.
    #[inline(never)]
    fn open_xml(&mut self) -> Box<Xml> {
        let mut xml = Box::new(Xml {
            form: Form::Concat,
            at: self.sql.len(),
            open: self.sql.len(),
            phase: Phase::Open,
            item: Item::List,
            item_at: self.sql.len(),
            name: String::new(),
            named_args: Vec::new(),
            args: Vec::new(),
            xmloption: XmlOptionType::XmloptionDocument,
            expr: None,
            type_name: None,
            indent: false,
            tallest: None,
            done: false,
            error: None,
        });
        if let Err(e) = self.open_xml_form(&mut xml) {
            xml.error = Some(e);
        }
        xml
    }

    /// [`Parser::open_xml`], with `?`.
    fn open_xml_form(&mut self, xml: &mut Xml) -> Result<()> {
        let keyword = self.peek();
        let form = match keyword.map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => Form::of(id),
            _ => None,
        };
        let (Some(keyword), Some(form)) = (keyword, form) else {
            return Err(internal(self.sql.len(), "no XML function at the cursor"));
        };
        xml.form = form;
        xml.at = keyword.span.start;
        self.bump();
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(internal(xml.at, "XML function without '('"));
        };
        xml.open = open.span.start;
        self.enter(open)?;
        self.bump();
        Ok(())
    }

    /// Whether [`Parser::parse_xml_expr`] parses the next item: false once
    /// the `)` was read or an error waits.
    #[inline(never)]
    fn xml_step(&mut self, xml: &mut Xml) -> bool {
        if xml.done || xml.error.is_some() {
            return false;
        }
        match self.read_xml(xml) {
            Ok(more) => more,
            Err(e) => {
                xml.error = Some(e);
                false
            }
        }
    }

    /// Read on from [`Xml::phase`] up to the next item (`true`: the caller
    /// parses it, [`Xml::item`]) or through the form's `)` (`false`).
    fn read_xml(&mut self, xml: &mut Xml) -> Result<bool> {
        match xml.phase {
            Phase::Open => match xml.form {
                Form::Concat => self.xml_item(xml, Item::List),
                Form::Forest => self.xml_item(xml, Item::Attribute),
                Form::Root => self.xml_item(xml, Item::Root),
                Form::Exists => self.xml_item(xml, Item::Exists),
                Form::Element | Form::Pi => {
                    self.expect_xml_keyword(PgToken::NameP)?;
                    xml.name = self.xml_label()?;
                    xml.phase = if xml.form == Form::Element {
                        Phase::Element { attributes: false }
                    } else {
                        Phase::PiName
                    };
                    self.read_xml(xml)
                }
                Form::Parse | Form::Serialize => {
                    let token = self.peek();
                    xml.xmloption = match token {
                        Some(t) if is_keyword(t, PgToken::DocumentP) => {
                            XmlOptionType::XmloptionDocument
                        }
                        Some(t) if is_keyword(t, PgToken::ContentP) => {
                            XmlOptionType::XmloptionContent
                        }
                        _ => return Err(self.syntax(token)),
                    };
                    self.bump();
                    let item = if xml.form == Form::Parse {
                        Item::Parse
                    } else {
                        Item::Serialize
                    };
                    self.xml_item(xml, item)
                }
            },
            Phase::Element { attributes } => {
                if self.close_xml(xml)? {
                    return Ok(false);
                }
                self.expect_xml(TokenKind::Comma)?;
                let starts_attributes = !attributes
                    && self
                        .peek()
                        .is_some_and(|t| is_keyword(t, PgToken::Xmlattributes))
                    && self
                        .tokens
                        .get(self.pos + 1)
                        .is_some_and(|t| t.kind == TokenKind::LParen);
                if starts_attributes {
                    self.pos += 2;
                    self.xml_item(xml, Item::Attribute)
                } else {
                    self.xml_item(xml, Item::List)
                }
            }
            Phase::PiName => {
                if self.close_xml(xml)? {
                    return Ok(false);
                }
                self.expect_xml(TokenKind::Comma)?;
                self.xml_item(xml, Item::Pi)
            }
            Phase::After(Item::List) => {
                if self.close_xml(xml)? {
                    return Ok(false);
                }
                self.xml_list_comma(xml, Item::List)
            }
            Phase::After(Item::Attribute) => {
                if self.peek().is_some_and(|t| is_keyword(t, PgToken::As)) {
                    self.bump();
                    let name = self.xml_label()?;
                    if let Some(node::Node::ResTarget(target)) =
                        xml.named_args.last_mut().and_then(|n| n.node.as_mut())
                    {
                        target.name = name;
                    }
                    // After the `ColLabel` only `,` or `)`.
                    let next = self.peek();
                    if !next.is_some_and(|t| matches!(t.kind, TokenKind::Comma | TokenKind::RParen))
                    {
                        return Err(self.syntax(next));
                    }
                }
                match self.peek() {
                    Some(t) if t.kind == TokenKind::RParen && xml.form == Form::Element => {
                        // The `)` of `XMLATTRIBUTES (`, which opened no level.
                        self.bump();
                        xml.phase = Phase::Element { attributes: true };
                        self.read_xml(xml)
                    }
                    _ => {
                        if self.close_xml(xml)? {
                            return Ok(false);
                        }
                        self.xml_list_comma(xml, Item::Attribute)
                    }
                }
            }
            Phase::After(Item::Parse) => {
                let token = self.peek();
                let preserve = match token {
                    Some(t) if is_keyword(t, PgToken::Preserve) => Some(true),
                    Some(t) if is_keyword(t, PgToken::StripP) => Some(false),
                    _ => None,
                };
                if let Some(preserve) = preserve {
                    self.bump();
                    self.expect_xml_keyword(PgToken::WhitespaceP)?;
                    xml.args
                        .push(added_const(Some(a_const::Val::Boolval(Boolean {
                            boolval: preserve,
                        }))));
                    return self.expect_close_xml(xml);
                }
                xml.args
                    .push(added_const(Some(a_const::Val::Boolval(Boolean {
                        boolval: false,
                    }))));
                self.close_after_arg(xml)
            }
            Phase::After(Item::Pi) => self.close_after_arg(xml),
            Phase::After(Item::Root) => {
                let next = self.peek();
                if !next.is_some_and(|t| t.kind == TokenKind::Comma) {
                    return Err(self.xml_arg_error(next));
                }
                self.bump();
                self.expect_xml_keyword(PgToken::VersionP)?;
                // `VERSION NO VALUE`; `NO` before anything else is a
                // column (`version no`, `version no + 1`).
                let no_value = self.peek().is_some_and(|t| is_keyword(t, PgToken::No))
                    && self
                        .tokens
                        .get(self.pos + 1)
                        .is_some_and(|t| is_keyword(t, PgToken::ValueP));
                if no_value {
                    self.pos += 2;
                    xml.args.push(added_const(None));
                    xml.tallest = Some(xml.tallest.unwrap_or(0));
                    xml.phase = Phase::NoValue;
                    return self.read_xml(xml);
                }
                self.xml_item(xml, Item::Version)
            }
            Phase::After(Item::Version) | Phase::NoValue => {
                let next = self.peek();
                match next {
                    Some(t) if t.kind == TokenKind::Comma => {
                        self.bump();
                        self.expect_xml_keyword(PgToken::StandaloneP)?;
                        let token = self.peek();
                        let standalone = match token {
                            Some(t) if is_keyword(t, PgToken::YesP) => 0,
                            Some(t) if is_keyword(t, PgToken::No) => {
                                let value = self
                                    .tokens
                                    .get(self.pos + 1)
                                    .is_some_and(|t| is_keyword(t, PgToken::ValueP));
                                if value {
                                    self.bump();
                                    2
                                } else {
                                    1
                                }
                            }
                            _ => return Err(self.syntax(token)),
                        };
                        self.bump();
                        xml.args.push(int_const(standalone));
                        self.expect_close_xml(xml)
                    }
                    Some(t) if t.kind == TokenKind::RParen => {
                        xml.args.push(int_const(3));
                        self.expect_close_xml(xml)
                    }
                    _ if xml.phase == Phase::NoValue => Err(self.syntax(next)),
                    _ => Err(self.xml_arg_error(next)),
                }
            }
            Phase::After(Item::Serialize) => {
                let next = self.peek();
                if !next.is_some_and(|t| is_keyword(t, PgToken::As)) {
                    return Err(self.xml_arg_error(next));
                }
                self.bump();
                let (type_name, modifiers) = self.parse_simple_type_name()?;
                xml.type_name = Some(type_name);
                match self.peek() {
                    Some(open) if modifiers && open.kind == TokenKind::LParen => {
                        self.enter(open)?;
                        self.bump();
                        self.xml_item(xml, Item::Typmod)
                    }
                    _ => {
                        xml.phase = Phase::Indent;
                        self.read_xml(xml)
                    }
                }
            }
            Phase::After(Item::Typmod) => match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => {
                    self.bump();
                    self.xml_item(xml, Item::Typmod)
                }
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    self.leave();
                    xml.phase = Phase::Indent;
                    self.read_xml(xml)
                }
                // A cast's modifiers are an `expr_list`: no `ORDER BY`
                // (`xmlserialize(document a as t(1 order by 2))`).
                Some(t) if is_keyword(t, PgToken::Order) => Err(self.syntax(Some(t))),
                t => Err(self.xml_arg_error(t)),
            },
            Phase::Indent => {
                match self.peek() {
                    Some(t) if is_keyword(t, PgToken::Indent) => {
                        self.bump();
                        xml.indent = true;
                    }
                    Some(t) if is_keyword(t, PgToken::No) => {
                        self.bump();
                        self.expect_xml_keyword(PgToken::Indent)?;
                    }
                    _ => {}
                }
                self.expect_close_xml(xml)
            }
            Phase::After(Item::Exists) => {
                self.unbuilt_paren()?;
                self.expect_xml_keyword(PgToken::Passing)?;
                self.xml_passing_mech(false)?;
                self.xml_item(xml, Item::Passing)
            }
            Phase::After(Item::Passing) => {
                self.unbuilt_paren()?;
                self.xml_passing_mech(true)?;
                self.expect_close_xml(xml)
            }
        }
    }

    /// The next item is `item`: a syntax error at a token that starts no
    /// expression, else `true` (the caller parses it).
    fn xml_item(&mut self, xml: &mut Xml, item: Item) -> Result<bool> {
        let next = self.peek();
        if starts_no_expression(next) {
            return Err(self.syntax(next));
        }
        xml.item = item;
        xml.item_at = next.map_or(self.sql.len(), |t| t.span.start);
        Ok(true)
    }

    /// After an item of a list (an `expr_list`, an `xml_attribute_list`)
    /// that no `)` ended: `,` and the next one `item`, else the error.
    fn xml_list_comma(&mut self, xml: &mut Xml, item: Item) -> Result<bool> {
        let next = self.peek();
        if next.is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            return self.xml_item(xml, item);
        }
        Err(self.xml_arg_error(next))
    }

    /// `[BY REF | BY VALUE]` at the cursor (`xml_passing_mech`). Before the
    /// operand (`after` false) `BY` is the mechanism only before `REF` or
    /// `VALUE`: else it is the column `by` (the oracle: `xmlexists(a
    /// passing by)`, and `xmlexists(a passing by b)` at `b`). After it a
    /// `BY` must be one.
    fn xml_passing_mech(&mut self, after: bool) -> Result<()> {
        if !self.peek().is_some_and(|t| is_keyword(t, PgToken::By)) {
            return Ok(());
        }
        let next = self.tokens.get(self.pos + 1);
        let mech =
            next.is_some_and(|t| is_keyword(t, PgToken::RefP) || is_keyword(t, PgToken::ValueP));
        if mech {
            self.pos += 2;
        } else if after {
            return Err(self.syntax(next));
        }
        Ok(())
    }

    /// `ColLabel` at the cursor (any keyword or name: `xmlelement(name
    /// select)`): its value, past it; else a syntax error at the token.
    fn xml_label(&mut self) -> Result<String> {
        match self.peek() {
            Some(t) if is_col_label(&t.kind) => {
                let name = self.name_value(t)?;
                self.bump();
                Ok(name)
            }
            t => Err(self.syntax(t)),
        }
    }

    /// The keyword `id` at the cursor, past it; else a syntax error at the
    /// token.
    fn expect_xml_keyword(&mut self, id: PgToken) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, id) => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// The token `kind` at the cursor, past it; else a syntax error at the
    /// token.
    fn expect_xml(&mut self, kind: TokenKind) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == kind => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// The form's `)` if it is at the cursor: past it, the level closed,
    /// and `true`.
    fn close_xml(&mut self, xml: &mut Xml) -> Result<bool> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            return Ok(false);
        }
        self.bump();
        self.leave();
        xml.done = true;
        Ok(true)
    }

    /// The form's `)`, which only may come here; else a syntax error at the
    /// token. `false`: the form is done.
    fn expect_close_xml(&mut self, xml: &mut Xml) -> Result<bool> {
        if self.close_xml(xml)? {
            return Ok(false);
        }
        Err(self.syntax(self.peek()))
    }

    /// The form's `)` after its last `a_expr`; else [`Parser::xml_arg_error`].
    fn close_after_arg(&mut self, xml: &mut Xml) -> Result<bool> {
        if self.close_xml(xml)? {
            return Ok(false);
        }
        Err(self.xml_arg_error(self.peek()))
    }

    /// The error at `token`, after an `a_expr` of a form, where nothing the
    /// form takes is. The `a_expr`'s [`Parser::parse_expr`] ended there, so
    /// no operator built continues it. A syntax error at the token (the
    /// oracle): the end; `,` and `)` where the form takes neither
    /// (`xmlpi(name a, 1, 2)`, `xmlroot(a)`); `;` and `]`; `AS` where no
    /// attribute is (`xmlconcat(a, b as c)`, `xmlpi(name a, b as c)`); what
    /// [`ends_expression`] names (`xmlconcat(a b)`, `xmlforest(a b)`);
    /// `=>` and `:=` (`xmlconcat(a => 1)`); `(`, which no `a_expr` takes,
    /// unless a keyword is before it: a keyword that starts no form here
    /// (`xmlconcat(between(a))`) reads as the column it is and leaves its
    /// `(` here (Unsupported, fail-closed), so only
    /// after `XMLATTRIBUTES`, a column here (`xmlelement(name a, b,
    /// xmlattributes(c))`), or after another token (`xmlelement(name a,
    /// (b)(c))`) is it the syntax error. Anything else may go on with the
    /// `a_expr` in grammar not built: Unsupported.
    #[cold]
    #[inline(never)]
    fn xml_arg_error(&self, token: Option<&Token>) -> Error {
        let paren_is_error = || self.unbuilt_paren().is_ok();
        match token {
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Comma
                        | TokenKind::RParen
                        | TokenKind::Semicolon
                        | TokenKind::RBracket
                        | TokenKind::EqualsGt
                        | TokenKind::ColonEq
                ) || (t.kind == TokenKind::LParen && paren_is_error())
                    || is_keyword(t, PgToken::As)
                    || ends_expression(t) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in an XML function"),
            None => self.syntax(None),
        }
    }

    /// Unsupported at a `(` at the cursor that follows a keyword other than
    /// `XMLATTRIBUTES`: a keyword that starts no form here read as the
    /// column it is and left its `(` (`xmlexists(between(a) passing b)`).
    /// After any other token (or `XMLATTRIBUTES`, a column here) a `(` after
    /// an expression is a syntax error, as no gram.y rule lets `(` follow
    /// one.
    fn unbuilt_paren(&self) -> Result<()> {
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Ok(());
        };
        let before = self.pos.checked_sub(1).and_then(|i| self.tokens.get(i));
        let unbuilt = before.is_some_and(|t| {
            matches!(t.kind, TokenKind::Keyword { .. }) && !is_keyword(t, PgToken::Xmlattributes)
        });
        if unbuilt {
            return Err(self.unsupported(open, "token in an XML function"));
        }
        Ok(())
    }

    /// Add the item [`Parser::parse_expr`] (or [`Parser::parse_xml_c_expr`])
    /// returned (its height is [`Parser::height`]) where it goes, or keep
    /// the error.
    #[inline(never)]
    fn push_xml_item(&mut self, xml: &mut Xml, item: Result<Box<Node>>) {
        let item = match item {
            Ok(item) => item,
            Err(e) => {
                xml.error = Some(e);
                return;
            }
        };
        let mut height = self.height;
        match xml.item {
            Item::Attribute => match attribute(item, xml.item_at) {
                Ok(target) => {
                    xml.named_args.push(target);
                    height += 1;
                }
                Err(e) => {
                    xml.error = Some(e);
                    return;
                }
            },
            Item::Serialize => xml.expr = Some(item),
            Item::Typmod => match xml.type_name.as_mut() {
                Some(type_name) => type_name.typmods.push(*item),
                None => {
                    xml.error = Some(internal(xml.item_at, "a type modifier with no type"));
                    return;
                }
            },
            _ => xml.args.push(*item),
        }
        xml.tallest = Some(xml.tallest.map_or(height, |t| t.max(height)));
        xml.phase = Phase::After(xml.item);
    }

    /// The whole form once its `)` was read, or the error that ended it:
    /// the node, one higher than its tallest child, and what follows it
    /// ([`Parser::after_xml_function`]).
    #[inline(never)]
    fn finish_xml(&mut self, xml: &mut Xml) -> Result<Box<Node>> {
        if let Some(e) = xml.error.take() {
            return Err(e);
        }
        let height = xml.tallest.map_or(0, |t| t + 1);
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: xml.open,
            });
        }
        let node = xml_node(xml)?;
        self.height = height;
        self.after_xml_function(node)
    }

    /// After a whole form (`node`, its height in [`Parser::height`]): `.`,
    /// `[` and `(` are the oracle's syntax error at them (no indirection,
    /// and no `a_expr` takes `(` there); then the `::` casts
    /// ([`Parser::parse_typecasts`]).
    fn after_xml_function(&mut self, node: Box<Node>) -> Result<Box<Node>> {
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) {
                return Err(self.syntax(Some(next)));
            }
        }
        self.parse_typecasts(node)
    }

    /// A `c_expr` (an XMLEXISTS operand) at the cursor: an operand
    /// ([`Parser::parse_operand`]) with no `::` cast after it. The `c_expr`
    /// is followed by `PASSING`, `BY` or `)`, never by an operator or a
    /// cast, which only an `a_expr` or a `b_expr` takes: with
    /// [`Parser::c_expr_at`] set to this depth, the operand's casts stop
    /// before a `::` that is not inside a bracket of it (parser/typename.rs,
    /// `read_casts`), and the caller's check of the next token rejects it.
    /// A CASE, a call's arguments and every other bracket open a level, so
    /// a `::` in them is deeper (`(a::text)` is a `c_expr`).
    ///
    /// **Errors** (the oracle): at the start, a token that starts an
    /// `a_expr` but no `c_expr` is a syntax error at it: an operator
    /// (`xmlexists(-a passing b)`, `xmlexists(a passing @ b)`), `NOT`,
    /// `DEFAULT` and `UNIQUE` (`xmlexists(default passing b)`). After the
    /// operand, a `::` (`xmlexists(a::text passing b)`) is the caller's
    /// syntax error at it.
    ///
    /// **`OPERATOR '('`** first here is no `qual_Op` (no `c_expr` starts
    /// with one) but the `func_name` `operator` (an unreserved keyword):
    /// the call `operator(k)` or the typed literal `operator(k) 'x'`, which
    /// [`Parser::parse_operand`]'s typed-literal reader builds, since
    /// [`Parser::c_expr_at`] is this depth (parser/typename.rs,
    /// `typed_literal_start`). The oracle: `xmlexists(operator(k) passing
    /// a)` is a `FuncCall`, `xmlexists(OPERATOR(pg_catalog.-) k passing
    /// a)` a syntax error at the `-` (an argument), and
    /// `xmlexists(operator(k)::xml passing a)` at the `::`. In a bracket of
    /// the operand it is `qual_Op` again (`xmlexists((operator(-) 1)
    /// passing a)`).
    ///
    /// **Stack.** On the recursion (with `parse_operand`): it holds the
    /// saved depth only; the start check is in
    /// [`Parser::c_expr_start_error`], which is never on it.
    #[allow(clippy::question_mark)]
    #[inline(never)]
    fn parse_xml_c_expr(&mut self) -> Result<Box<Node>> {
        if let Some(e) = self.c_expr_start_error() {
            return Err(e);
        }
        let outer = self.c_expr_at.replace(self.depth);
        let operand = self.parse_operand();
        self.c_expr_at = outer;
        operand
    }

    /// The error of a token at the cursor that starts no `c_expr`
    /// ([`Parser::parse_xml_c_expr`]), if it is one.
    #[cold]
    #[inline(never)]
    pub(super) fn c_expr_start_error(&self) -> Option<Error> {
        let token = self.peek()?;
        let not_c_expr = token.kind == TokenKind::Operator
            || [
                PgToken::Not,
                PgToken::NotLa,
                PgToken::Default,
                PgToken::Unique,
            ]
            .iter()
            .any(|&id| is_keyword(token, id));
        not_c_expr.then(|| self.syntax(Some(token)))
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{a_const, node, Node};

    /// A compact text of `node`: an `XmlExpr` `op(name; named; args)
    /// [content]@at`, an `XmlSerialize` `serialize[content](expr as
    /// type(mods)) indent@at`, a call `name(args)@at`, a `ResTarget`
    /// `name=value@at`, a column `name@at`, a constant its value `@at`.
    fn shape(node: &Node) -> String {
        let list = |nodes: &[Node]| nodes.iter().map(shape).collect::<Vec<_>>().join(", ");
        let opt = |n: &Option<Box<Node>>| n.as_deref().map_or("-".to_owned(), shape);
        match &node.node {
            Some(node::Node::XmlExpr(x)) => format!(
                "{:?}({}; {}; {}){}@{}",
                x.op(),
                x.name,
                list(&x.named_args),
                list(&x.args),
                if x.xmloption == 2 { " content" } else { "" },
                x.location
            ),
            Some(node::Node::XmlSerialize(x)) => {
                let t = x.type_name.as_ref().expect("a type");
                let names: Vec<String> = t.names.iter().map(shape).collect();
                format!(
                    "serialize{}({} as {}({})@{}){}@{}",
                    if x.xmloption == 2 { " content" } else { "" },
                    opt(&x.expr),
                    names.join("."),
                    list(&t.typmods),
                    t.location,
                    if x.indent { " indent" } else { "" },
                    x.location
                )
            }
            Some(node::Node::FuncCall(f)) => format!(
                "{}({}) {:?}@{}",
                f.funcname.iter().map(shape).collect::<Vec<_>>().join("."),
                list(&f.args),
                f.funcformat(),
                f.location
            ),
            Some(node::Node::ResTarget(t)) => format!("{}={}@{}", t.name, opt(&t.val), t.location),
            Some(node::Node::TypeCast(c)) => {
                let t = c.type_name.as_ref().expect("a type");
                format!(
                    "{}::{}({})@{}@{}",
                    opt(&c.arg),
                    list(&t.names),
                    list(&t.typmods),
                    t.location,
                    c.location
                )
            }
            Some(node::Node::ParamRef(p)) => format!("${}@{}", p.number, p.location),
            Some(node::Node::ColumnRef(c)) => format!("{}@{}", list(&c.fields), c.location),
            Some(node::Node::String(s)) => s.sval.clone(),
            Some(node::Node::AConst(c)) => {
                let val = match &c.val {
                    None => "null".to_owned(),
                    Some(a_const::Val::Ival(i)) => i.ival.to_string(),
                    Some(a_const::Val::Sval(s)) => format!("'{}'", s.sval),
                    Some(a_const::Val::Boolval(b)) => b.boolval.to_string(),
                    Some(other) => format!("{other:?}"),
                };
                format!("{val}@{}", c.location)
            }
            Some(other) => format!("{other:?}"),
            None => "None".to_owned(),
        }
    }

    /// The first target's value.
    fn target(sql: &str) -> Node {
        let tree = parse(sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
        let stmt = tree.protobuf.stmts.into_iter().next().expect("a statement");
        let Some(node::Node::SelectStmt(select)) = stmt.stmt.and_then(|s| s.node) else {
            panic!("{sql}: no SELECT");
        };
        let Some(node::Node::ResTarget(target)) =
            select.target_list.into_iter().next().and_then(|t| t.node)
        else {
            panic!("{sql}: no target");
        };
        *target.val.expect("a value")
    }

    /// Each gram.y alternative, as the oracle dumps it (`dump-ast`,
    /// pg_query 6.1.1): the constants the actions add at -1, the
    /// attributes' `ResTarget`s at their first token, `xmloption`
    /// DOCUMENT unless the form sets it.
    #[test]
    fn xml_trees_match_the_oracle_dump() {
        let cases = [
            ("SELECT xmlconcat(a, 1)", "IsXmlconcat(; ; a@17, 1@20)@7"),
            ("SELECT xmlelement(name a)", "IsXmlelement(a; ; )@7"),
            (
                "SELECT xmlelement(name \"A b\", xmlattributes(1 as x, b), c, 2)",
                "IsXmlelement(A b; x=1@44@44, =b@52@52; c@56, 2@59)@7",
            ),
            (
                "SELECT xmlelement(name select, xmlattributes(c as select))",
                "IsXmlelement(select; select=c@45@45; )@7",
            ),
            (
                "SELECT xmlelement(name a, xmlattributes)",
                "IsXmlelement(a; ; xmlattributes@26)@7",
            ),
            (
                "SELECT xmlelement(name a, xmlattributes(b), xmlattributes)",
                "IsXmlelement(a; =b@40@40; xmlattributes@44)@7",
            ),
            (
                "SELECT xmlforest(a, b as c, 1)",
                "IsXmlforest(; =a@17@17, c=b@20@20, =1@28@28; )@7",
            ),
            ("SELECT xmlforest((a) as b)", "IsXmlforest(; b=a@18@17; )@7"),
            (
                "SELECT xmlparse(document a)",
                "IsXmlparse(; ; a@25, false@-1)@7",
            ),
            (
                "SELECT xmlparse(content a preserve whitespace)",
                "IsXmlparse(; ; a@24, true@-1) content@7",
            ),
            (
                "SELECT xmlparse(content a strip whitespace)",
                "IsXmlparse(; ; a@24, false@-1) content@7",
            ),
            ("SELECT xmlpi(name a)", "IsXmlpi(a; ; )@7"),
            ("SELECT xmlpi(name a, b)", "IsXmlpi(a; ; b@21)@7"),
            (
                "SELECT xmlroot(a, version b)",
                "IsXmlroot(; ; a@15, b@26, 3@-1)@7",
            ),
            (
                "SELECT xmlroot(a, version no value, standalone yes)",
                "IsXmlroot(; ; a@15, null@-1, 0@-1)@7",
            ),
            (
                "SELECT xmlroot(a, version '1', standalone no)",
                "IsXmlroot(; ; a@15, '1'@26, 1@-1)@7",
            ),
            (
                "SELECT xmlroot(a, version '1', standalone no value)",
                "IsXmlroot(; ; a@15, '1'@26, 2@-1)@7",
            ),
            (
                "SELECT xmlroot(a, version no)",
                "IsXmlroot(; ; a@15, no@26, 3@-1)@7",
            ),
            (
                "SELECT xmlserialize(document a as text)",
                "serialize(a@29 as text()@34)@7",
            ),
            (
                "SELECT xmlserialize(content a as varchar(3) indent)",
                "serialize content(a@28 as pg_catalog.varchar(3@41)@33) indent@7",
            ),
            (
                "SELECT xmlserialize(content a as text no indent)",
                "serialize content(a@28 as text()@33)@7",
            ),
            (
                "SELECT xmlserialize(document a as a.b(1, c))",
                "serialize(a@29 as a.b(1@38, c@41)@34)@7",
            ),
            (
                "SELECT xmlexists('x' passing b)",
                "pg_catalog.xmlexists('x'@17, b@29) CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists('x' passing by ref b by value)",
                "pg_catalog.xmlexists('x'@17, b@36) CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(by passing by by ref)",
                "pg_catalog.xmlexists(by@17, by@28) CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(a passing by)",
                "pg_catalog.xmlexists(a@17, by@27) CoerceSqlSyntax@7",
            ),
        ];
        for (sql, want) in cases {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
    }

    /// Each form in a BETWEEN lower bound (a `b_expr`, which takes every
    /// `c_expr`), and the forms that stay what they were: a col_name
    /// keyword with no `(` is a column, `IS DOCUMENT` is M2d's.
    #[test]
    fn xml_forms_are_c_exprs() {
        for sql in [
            "SELECT a BETWEEN xmlconcat(b) AND c",
            "SELECT a BETWEEN xmlelement(name b, xmlattributes(c)) AND d",
            "SELECT a BETWEEN xmlforest(b) AND c",
            "SELECT a BETWEEN xmlparse(content b) AND c",
            "SELECT a BETWEEN xmlpi(name b) AND c",
            "SELECT a BETWEEN xmlroot(b, version c) AND d",
            "SELECT a BETWEEN xmlserialize(content b as text) AND c",
            "SELECT a BETWEEN xmlexists(b passing c) AND d",
            "SELECT a BETWEEN - xmlconcat(b) AND c",
            "SELECT xmlserialize(document a AS text)::text",
            "SELECT xmlparse(document a)::xml is not document",
            "SELECT xmlexists(a passing b)::int",
            "SELECT xmlexists((a::text) passing (b::xml))",
            "SELECT xmlexists(int '1' passing f(b))",
            "SELECT xmlexists(a[1] passing b.c)",
            "SELECT xmlexists(case when a then b end passing row(c))",
            "SELECT xmlexists(cast(a as xml) passing array[b])",
            "SELECT xmlexists(xmlconcat(a) passing xmlelement(name b))",
            // A `::` inside a bracket or a CASE of the operand is deeper.
            "SELECT xmlexists(case when a::int then b::text end passing c)",
            "SELECT xmlexists(a passing array[b::int])",
            "SELECT xmlexists(a passing f(b::int) filter (where c::bool))",
            "SELECT xmlexists(a passing (select b::int))",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        assert!(matches!(
            target("SELECT xmlconcat").node,
            Some(node::Node::ColumnRef(_))
        ));
        assert!(matches!(
            target("SELECT xmlconcat.a").node,
            Some(node::Node::ColumnRef(_))
        ));
        // IS DOCUMENT (M2d) over a form.
        assert_eq!(
            shape(&target("SELECT xmlconcat(a) is document")),
            "IsDocument(; ; IsXmlconcat(; ; a@17)@7)@20"
        );
    }

    /// `OPERATOR '('` first in an XMLEXISTS operand (a `c_expr`, which no
    /// `qual_Op` starts) is the `func_name` `operator`: a call, or a typed
    /// literal when a string or `$n` follows its `)` (the oracle).
    #[test]
    fn operator_paren_in_an_xmlexists_operand_is_a_name() {
        let cases = [
            (
                "SELECT xmlexists(operator(k) passing a)",
                "pg_catalog.xmlexists(operator(k@26) CoerceExplicitCall@17, a@37) \
                 CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(a passing operator(k))",
                "pg_catalog.xmlexists(a@17, operator(k@36) CoerceExplicitCall@27) \
                 CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(a passing by ref operator(k, 1))",
                "pg_catalog.xmlexists(a@17, operator(k@43, 1@46) CoerceExplicitCall@34) \
                 CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(operator(k) 'x' passing a)",
                "pg_catalog.xmlexists('x'@29::operator(k@26)@17@-1, a@41) CoerceSqlSyntax@7",
            ),
            (
                "SELECT xmlexists(operator(k) $1 passing a)",
                "pg_catalog.xmlexists($1@29::operator(k@26)@17@-1, a@40) CoerceSqlSyntax@7",
            ),
        ];
        for (sql, want) in cases {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
        // Inside a bracket of the operand it is an `a_expr` again, where
        // `OPERATOR '('` is `qual_Op`.
        assert!(parse("SELECT xmlexists((operator(-) 1) passing a)").is_ok());
        assert!(parse("SELECT xmlexists(f(operator(-) 1) passing a)").is_ok());
    }

    /// Each rejection the oracle gives, at its token: `^` marks it in the
    /// SQL (and is cut out), `None` is the end of input.
    #[test]
    fn invalid_xml_is_a_syntax_error_at_the_oracle_token() {
        let cases: &[(&str, Option<&str>)] = &[
            ("SELECT xmlelement(^a)", Some("a")),
            ("SELECT xmlelement(name^)", Some(")")),
            ("SELECT xmlelement(name a ^b)", Some("b")),
            ("SELECT xmlelement(name a,^)", Some(")")),
            ("SELECT xmlelement(name a, xmlattributes(^))", Some(")")),
            ("SELECT xmlelement(name a, b, xmlattributes^(c))", Some("(")),
            (
                "SELECT xmlelement(name a, xmlattributes(c), xmlattributes^(d))",
                Some("("),
            ),
            ("SELECT xmlelement(name a, xmlattributes(c as^))", Some(")")),
            (
                "SELECT xmlelement(name a, xmlattributes(c as d ^e))",
                Some("e"),
            ),
            ("SELECT xmlelement(name a, xmlattributes(c ^d))", Some("d")),
            ("SELECT xmlelement(name a, xmlattributes(c) ^d)", Some("d")),
            ("SELECT xmlelement(name a, xmlattributes(c)^(d))", Some("(")),
            ("SELECT xmlelement(name a, b ^c)", Some("c")),
            ("SELECT xmlelement(name a, (b)^(c))", Some("(")),
            ("SELECT xmlelement(name a, b ^as c)", Some("as")),
            (
                "SELECT xmlelement(name a, xmlattributes(b, c as ^1))",
                Some("1"),
            ),
            ("SELECT xmlroot(a^)", Some(")")),
            ("SELECT xmlroot(a, ^b)", Some("b")),
            ("SELECT xmlroot(a, version^)", Some(")")),
            ("SELECT xmlroot(a, version no value ^+ 1)", Some("+")),
            ("SELECT xmlroot(a, version 1, standalone^)", Some(")")),
            (
                "SELECT xmlroot(a, version 1, standalone ^maybe)",
                Some("maybe"),
            ),
            (
                "SELECT xmlroot(a, version 1, standalone no value ^value)",
                Some("value"),
            ),
            ("SELECT xmlroot(a, version 1, ^b)", Some("b")),
            (
                "SELECT xmlroot(a, version b, standalone yes^, c)",
                Some(","),
            ),
            ("SELECT xmlpi(name a, 1^, 2)", Some(",")),
            ("SELECT xmlpi(^a)", Some("a")),
            ("SELECT xmlpi(name a ^b)", Some("b")),
            ("SELECT xmlpi(name a, b ^as c)", Some("as")),
            ("SELECT xmlserialize(^a AS text)", Some("a")),
            ("SELECT xmlserialize(document a^)", Some(")")),
            ("SELECT xmlserialize(document a AS^)", Some(")")),
            ("SELECT xmlserialize(document a AS text^[])", Some("[")),
            (
                "SELECT xmlserialize(document a AS ^setof text)",
                Some("setof"),
            ),
            ("SELECT xmlserialize(document a AS text no^)", Some(")")),
            (
                "SELECT xmlserialize(document a AS text indent ^indent)",
                Some("indent"),
            ),
            ("SELECT xmlserialize(document a AS text ^b)", Some("b")),
            ("SELECT xmlserialize(document a AS t(b ^c))", Some("c")),
            ("SELECT xmlserialize(document a as int^(1))", Some("(")),
            (
                "SELECT xmlserialize(document a as t(1 ^order by 2))",
                Some("order"),
            ),
            ("SELECT xmlserialize(document a AS text)^.b", Some(".")),
            ("SELECT xmlparse(^a)", Some("a")),
            ("SELECT xmlparse(document^)", Some(")")),
            ("SELECT xmlparse(document a preserve^)", Some(")")),
            ("SELECT xmlparse(document a strip whitespace ^b)", Some("b")),
            ("SELECT xmlparse(content a^, b)", Some(",")),
            ("SELECT xmlconcat(^)", Some(")")),
            ("SELECT xmlconcat(a ^b)", Some("b")),
            ("SELECT xmlconcat(a)^[1]", Some("[")),
            ("SELECT xmlconcat(a ^=> 1)", Some("=>")),
            ("SELECT xmlforest(a as^)", Some(")")),
            ("SELECT xmlforest(a, ^)", Some(")")),
            ("SELECT xmlexists(a^)", Some(")")),
            ("SELECT xmlexists(a passing b ^c)", Some("c")),
            ("SELECT xmlexists(a ^+ b passing c)", Some("+")),
            ("SELECT xmlexists(a passing b^::xml)", Some("::")),
            ("SELECT xmlexists(^default passing b)", Some("default")),
            ("SELECT xmlexists(a passing by ref by ^ref b)", Some("ref")),
        ];
        let more: &[(&str, Option<&str>)] = &[
            ("SELECT xmlexists(a^::text passing b)", Some("::")),
            ("SELECT xmlexists((a)^::text::int passing b)", Some("::")),
            ("SELECT xmlexists(^-a passing b)", Some("-")),
            ("SELECT xmlexists(^not a passing b)", Some("not")),
            ("SELECT xmlexists(a passing b by^)", Some(")")),
            ("SELECT xmlexists(a passing b by ref ^by ref)", Some("by")),
            (
                "SELECT xmlexists(a ^collate \"C\" passing b)",
                Some("collate"),
            ),
            ("SELECT xmlexists(a passing b^, c)", Some(",")),
            (
                "SELECT xmlexists(^unique (select 1) passing b)",
                Some("unique"),
            ),
            ("SELECT xmlexists(a passing b[1]^::int)", Some("::")),
            (
                "SELECT xmlexists(a passing interval '1' day^::text)",
                Some("::"),
            ),
            (
                "SELECT xmlexists(xmlexists(a passing b)^::int passing c)",
                Some("::"),
            ),
            (
                "SELECT xmlexists(xmlexists(a^::t passing b) passing c)",
                Some("::"),
            ),
            // `OPERATOR '('` is the call `operator(...)` here
            // ([`Parser::parse_xml_c_expr`]): its arguments, and the
            // `c_expr` rule after it, reject what qual_Op would take.
            (
                "SELECT xmlexists(OPERATOR(pg_catalog.^-) k passing a)",
                Some("-"),
            ),
            ("SELECT xmlexists(a passing OPERATOR(-^) k)", Some(")")),
            ("SELECT xmlexists(operator(-^) passing a)", Some(")")),
            ("SELECT xmlexists(operator(k)^::xml passing a)", Some("::")),
            ("SELECT xmlexists(operator(k)^.a passing a)", Some(".")),
            ("SELECT xmlexists(operator(k)^[1] passing a)", Some("[")),
            ("SELECT xmlexists(operator(k) ^k passing a)", Some("k")),
        ];
        for &(marked, text) in cases.iter().chain(more) {
            let at = marked.find('^').expect("a marker");
            let sql = marked.replacen('^', "", 1);
            let error = match text {
                Some(text) => Error::Syntax {
                    message: format!("syntax error at or near \"{text}\""),
                    offset: at,
                },
                None => Error::Syntax {
                    message: "syntax error at end of input".into(),
                    offset: sql.len(),
                },
            };
            assert_eq!(parse(&sql).map(|_| ()), Err(error), "{sql}");
        }
    }

    /// `SELECT` and `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        let body = match shape {
            "parens" => nest("(", "1", ")"),
            "elements" => nest("xmlelement(name a, ", "1", ")"),
            "attributes" => nest("xmlelement(name a, xmlattributes(", "1", " AS b))"),
            "forests" => nest("xmlforest(", "1", ")"),
            "concats" => nest("xmlconcat(1, ", "1", ")"),
            "parses" => nest("xmlparse(content ", "'x'", ")"),
            "roots" => nest("xmlroot(", "a", ", version no value)"),
            "serializes" => nest("xmlserialize(content a as t(", "1", "))"),
            "exists" => nest("xmlexists(a passing ", "b", ")"),
            other => panic!("shape {other:?}"),
        };
        format!("SELECT {body}")
    }

    /// The nesting shapes of the stack tests, each with the levels that fit
    /// `max` in its tree: a level of `attributes` and `forests` is two
    /// nodes (an `XmlExpr` over a `ResTarget`), of `serializes` two levels
    /// (the form's `(` and its type modifiers' `(`) and one node; any
    /// other one level and one node.
    const SHAPES: [(&str, usize); 9] = [
        ("parens", 1),
        ("elements", 1),
        ("attributes", 2),
        ("forests", 2),
        ("concats", 1),
        ("parses", 1),
        ("roots", 1),
        ("serializes", 2),
        ("exists", 1),
    ];

    /// The bound in small: at `max_depth` 2 to 8 each shape parses at its
    /// bound and one more level is RecursionLimit.
    #[test]
    fn nested_xml_is_bounded_by_height_and_depth() {
        for max_depth in 2..=8 {
            let opts = ParserOptions { max_depth };
            for (shape, per_level) in SHAPES {
                let n = max_depth / per_level;
                let ok = nested(shape, n);
                assert!(
                    parse_with_options(&ok, opts).is_ok(),
                    "{shape} x{n} at {max_depth}: {:?}",
                    parse_with_options(&ok, opts)
                );
                let over = nested(shape, n + 1);
                assert!(
                    matches!(
                        parse_with_options(&over, opts),
                        Err(Error::RecursionLimit { limit, .. }) if limit == max_depth
                    ),
                    "{shape} x{} at {max_depth}: {:?}",
                    n + 1,
                    parse_with_options(&over, opts)
                );
            }
        }
        // The form's `(` is the level, and the height bound is at it.
        let limit =
            |sql: &str, max_depth| parse_with_options(sql, ParserOptions { max_depth }).map(|_| ());
        assert_eq!(
            limit("SELECT xmlconcat(a)", 0),
            Err(Error::RecursionLimit {
                limit: 0,
                offset: 16
            })
        );
        assert_eq!(limit("SELECT xmlelement(name a)", 1), Ok(()));
        assert_eq!(
            limit("SELECT xmlforest(a)", 1),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 16
            })
        );
        assert_eq!(limit("SELECT xmlforest(a)", 2), Ok(()));
    }

    /// The thread stack of the depth tests (parser/mod.rs, typename.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_probe_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_XML_STACK_CASE";

    /// Every shape at `max_depth` (256) and one past it, in tree nodes
    /// ([`SHAPES`]), and at 10^5 levels, parses and drops on a
    /// [`SMALL_STACK`] debug thread: `Ok` at the bound, RecursionLimit past
    /// it, never a stack overflow (in a child process, so an overflow
    /// fails the test instead of aborting the run).
    #[test]
    fn deep_xml_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for (shape, per_level) in SHAPES {
            let n = max / per_level;
            for levels in [n, n + 1, 100_000] {
                let outcome = outcome_in_child(shape, levels, max)
                    .unwrap_or_else(|| panic!("{shape} x{levels}: the child overflowed its stack"));
                if levels == n {
                    assert_eq!(outcome, "Ok", "{shape} x{levels}");
                } else {
                    assert!(
                        outcome.starts_with("RecursionLimit { limit: 256,"),
                        "{shape} x{levels}: {outcome}"
                    );
                }
            }
        }
    }

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set to
    /// `"<shape> <levels> <max_depth>"`, parse that case and drop its
    /// result on a [`SMALL_STACK`] thread and print the outcome. Without it
    /// (a normal test run) it does nothing.
    #[test]
    fn stack_probe_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let fields: Vec<&str> = case.split(' ').collect();
        let [shape, levels, max_depth] = fields.as_slice() else {
            panic!("case {case:?}");
        };
        let sql = nested(shape, levels.parse().expect("levels"));
        let max_depth: usize = max_depth.parse().expect("max_depth");
        let outcome = std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(
                move || match parse_with_options(&sql, ParserOptions { max_depth }) {
                    Ok(_) => "Ok".to_owned(),
                    Err(e) => format!("{e:?}"),
                },
            )
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked");
        println!("OUTCOME {outcome}");
    }

    /// Run one case in a child process (this test binary, running only
    /// [`stack_probe_child`]): `Some` outcome, or `None` if the child died,
    /// which is a stack overflow.
    fn outcome_in_child(shape: &str, levels: usize, max_depth: usize) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::xml::tests::stack_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STACK_CASE, format!("{shape} {levels} {max_depth}"))
            .output()
            .expect("run the child test");
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| line.split_once("OUTCOME ").map(|(_, o)| o.to_owned()))
    }

    /// The deepest nesting of each shape that parses and drops on a
    /// [`SMALL_STACK`] thread with the depth bound lifted, bisected, one
    /// child process per probe. A measurement, not a check: run it with
    /// `cargo test -p pg-parser --lib xml::tests::deepest -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; prints the deepest nesting per shape"]
    fn deepest_xml_nesting_on_a_small_stack() {
        for (shape, _) in SHAPES {
            let (mut ok, mut dead) = (1, 16_384);
            while dead - ok > 1 {
                let mid = (ok + dead) / 2;
                match outcome_in_child(shape, mid, usize::MAX).as_deref() {
                    Some("Ok") => ok = mid,
                    None => dead = mid,
                    Some(other) => panic!("{shape} x{mid}: {other}"),
                }
            }
            let bytes = SMALL_STACK / ok;
            println!("DEEPEST {shape} {ok} levels ({bytes} bytes a level at most)");
        }
    }
}
