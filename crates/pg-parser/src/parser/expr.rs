//! Expressions: atoms, constants, parentheses, and what may follow an
//! expression.

use super::names::is_col_id;
use super::{is_keyword, offset_i32, sconst_value, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, BitString, Boolean, ColumnRef, Float, Integer, Node, ParamRef,
    SetToDefault, String as PgString, Token as PgToken,
};
use crate::values::numbers::{self, ConstValue};

/// The `AConst` value of a decoded number or bit string.
fn const_val(value: ConstValue) -> a_const::Val {
    match value {
        ConstValue::Integer(ival) => a_const::Val::Ival(Integer { ival }),
        ConstValue::Float(fval) => a_const::Val::Fval(Float { fval }),
        ConstValue::BitString(bsval) => a_const::Val::Bsval(BitString { bsval }),
    }
}

/// The gram.y token a lexer token is, for the checks of what may follow an
/// expression. Lexer kinds that `base_yylex` hands the grammar as the same
/// token are one class, so a rule proven for one holds for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    /// `ICONST` or `FCONST`.
    Number,
    /// `BCONST` or `XCONST`.
    BitString,
    /// `SCONST`: `'...'`, `E'...'`, a dollar-quoted string, or `U&'...'`.
    String,
    /// `PARAM`: `$n`.
    Param,
    /// `IDENT`: a name that is not a keyword, `"..."`, or `U&"..."`. A
    /// keyword is [`Class::Other`] even where it is a name: whether one may
    /// follow an expression depends on the keyword (parser/mod.rs).
    Name,
    /// Anything else.
    Other,
}

pub(super) fn class(token: &Token) -> Class {
    match token.kind {
        TokenKind::IntegerLiteral | TokenKind::FloatLiteral => Class::Number,
        TokenKind::BitStringLiteral | TokenKind::HexStringLiteral => Class::BitString,
        TokenKind::StringLiteral
        | TokenKind::EscapeStringLiteral
        | TokenKind::DollarQuotedString
        | TokenKind::UnicodeStringLiteral => Class::String,
        TokenKind::Param(_) => Class::Param,
        TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent => Class::Name,
        _ => Class::Other,
    }
}

/// Whether the oracle rejects `token` right after a complete expression
/// (`SELECT e <token>`, `SELECT (e <token>)`) or after an alias. Proven for
/// each class with `dump-ast` (corpus/negative/m2, m2b and m2c):
/// - a number or bit string: always (`SELECT 'a' 1`, `SELECT a B'1'`,
///   `SELECT abort 1`);
/// - a name: always inside parentheses (`SELECT (a "b")`,
///   `SELECT (abort b)`) and after an alias (`SELECT 1 "a" b`,
///   `SELECT 1 abort b`); right after a target it is the alias;
/// - a string or `$n`: always. After a `func_name` it is a typed literal,
///   which [`Parser::parse_expr`] reads before the expression ends
///   (parser/typename.rs, M2c-11). So one that is left after an expression
///   follows something that is no `func_name`: a constant, a cast, a
///   subscript or `*`, a col_name keyword alone (`SELECT 'a' 'b'`,
///   `SELECT a::t 'x'`, `SELECT a[1] 'x'`, `SELECT a.* $1`,
///   `SELECT coalesce 'x'`), or a typed literal (`SELECT a 'x' 'y'`).
///
/// A keyword is [`Class::Other`], never rejected here: the alias rules in
/// parser/mod.rs decide what a keyword after an expression is.
pub(super) fn ends_expression(token: &Token) -> bool {
    match class(token) {
        Class::Number | Class::BitString | Class::Name | Class::String | Class::Param => true,
        Class::Other => false,
    }
}

impl Parser<'_> {
    /// (constant | name | `$n` | '(' expr ')'), then the indirection list
    /// of a name, a `$n` or a `)` (parser/indirection.rs) and any number of
    /// `:: Typename` ([`Parser::parse_typecasts`] reads both); or
    /// `CAST '(' expr AS Typename ')'` and any number of `:: Typename`
    /// ([`Parser::parse_cast_expr`]); or a typed literal and any number of
    /// `:: Typename` ([`Parser::parse_typed_literal`]). Parentheses make no
    /// `Node`. Sets [`Parser::height`].
    ///
    /// The recursion (this, [`Parser::parse_paren_expr`],
    /// [`Parser::parse_cast_expr`], [`Parser::parse_typed_literal`] and the
    /// type modifiers of a cast or a typed literal) passes
    /// only a `Box`: a `Node` is 584 bytes, and a
    /// debug frame holding a few of them costs kilobytes of stack per level.
    /// The `Node` is built in [`Parser::parse_atom`] or after the recursion
    /// returned, in frames that are never part of it.
    pub(super) fn parse_expr(&mut self) -> Result<Box<Node>> {
        let operand = match self.peek() {
            // The inner parse_expr sets the height.
            Some(open) if open.kind == TokenKind::LParen => self.parse_paren_expr(open),
            // `CAST '(' a_expr AS Typename ')'` and the casts after it.
            Some(cast) if is_keyword(cast, PgToken::Cast) => return self.parse_cast_expr(),
            // `text 'x'`, `a.b(1) $1`, `INTERVAL '1' DAY`, `N'x'`, ..., and
            // the casts after it (parser/typename.rs).
            _ if self.at_typed_literal() => return self.parse_typed_literal(),
            token => {
                self.height = 0;
                self.parse_atom(token)
            }
        };
        match operand {
            Ok(operand) => self.parse_typecasts(operand),
            Err(e) => Err(e),
        }
    }

    /// An expression that is not parenthesized, at `token` (the cursor).
    ///
    /// A name is `columnref: ColId` ([`is_col_id`]: IDENT, an unreserved or
    /// a col_name keyword); `DEFAULT` is `a_expr: DEFAULT`, a
    /// `SetToDefault`. Other keywords may start other constructs (a SQL
    /// value function, `NOT`, a clause after an empty target list as in
    /// `SELECT FROM t`), so they are Unsupported.
    ///
    /// At the start of an expression the oracle rejects `,` (`SELECT ,1`,
    /// `SELECT (,1)`), `;` (`SELECT 1,;`, `SELECT (;`), `)` (`SELECT )`,
    /// `SELECT ()`), the end of input (`SELECT 1,`, `SELECT (`) and three
    /// `_LA` tokens that gram.y has only after something else, so they start
    /// no expression and no clause after `SELECT`: `NULLS_LA` in
    /// `opt_nulls_order`, after a sort key (`SELECT nulls first`,
    /// `SELECT (nulls first)`); `WITHOUT_LA` in `opt_timezone`, after `TIME`
    /// or `TIMESTAMP` (`SELECT without time zone`); `FORMAT_LA` in
    /// `json_format_clause`, after an expression, and in
    /// `utility_option_name`, inside a utility statement's option list
    /// (`SELECT format json`, `SELECT 1::a(format json)`). `AS` too: it is
    /// reserved, and every gram.y rule has something before it (`SELECT as`,
    /// `SELECT (as)`, `SELECT a[as]`, `SELECT CAST(AS int)`). `NOT_LA` and
    /// `WITH_LA` can start other constructs (`NOT_LA a_expr`, a `WITH`
    /// clause), so they are Unsupported.
    #[inline(never)]
    pub(super) fn parse_atom(&mut self, token: Option<&Token>) -> Result<Box<Node>> {
        let Some(token) = token else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let text = token.text(self.sql);
        let constant = |val| {
            node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(val),
            })
        };
        let string = |sval| constant(a_const::Val::Sval(PgString { sval }));
        let boolean = |boolval| constant(a_const::Val::Boolval(Boolean { boolval }));
        let node = match token.kind {
            // process_integer_literal: ival if it fits int32, else fval.
            TokenKind::IntegerLiteral => constant(const_val(numbers::number(text))),
            // scan.l {numeric} and {real}: always fval, the text verbatim.
            TokenKind::FloatLiteral => constant(const_val(ConstValue::Float(text.to_owned()))),
            TokenKind::BitStringLiteral | TokenKind::HexStringLiteral => {
                constant(const_val(numbers::bit_string(text, token.span.start)?))
            }
            TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString => string(sconst_value(self.sql, token)?),
            TokenKind::UnicodeStringLiteral => string(self.unicode_value(token)?),
            // gram.y `PARAM`: the number scan.l computed, unchecked.
            TokenKind::Param(number) => node::Node::ParamRef(ParamRef { number, location }),
            TokenKind::Keyword {
                token: PgToken::TrueP,
                ..
            } => boolean(true),
            TokenKind::Keyword {
                token: PgToken::FalseP,
                ..
            } => boolean(false),
            TokenKind::Keyword {
                token: PgToken::NullP,
                ..
            } => node::Node::AConst(AConst {
                isnull: true,
                location,
                val: None,
            }),
            TokenKind::Keyword {
                token: PgToken::Default,
                ..
            } => node::Node::SetToDefault(Box::new(SetToDefault {
                location,
                ..SetToDefault::default()
            })),
            TokenKind::Keyword {
                token: PgToken::NullsLa | PgToken::WithoutLa | PgToken::FormatLa | PgToken::As,
                ..
            } => return Err(self.syntax(Some(token))),
            _ if is_col_id(&token.kind) => node::Node::ColumnRef(ColumnRef {
                fields: vec![Node {
                    node: Some(node::Node::String(PgString {
                        sval: self.name_value(token)?,
                    })),
                }],
                location,
            }),
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::RParen => {
                return Err(self.syntax(Some(token)));
            }
            _ => return Err(self.unsupported(token, "expression")),
        };
        self.bump();
        Ok(Box::new(Node { node: Some(node) }))
    }

    /// `'(' expr ')'`, at the `(` token `open`, one nesting level deeper.
    ///
    /// This frame is on the recursion, so it holds as little as it can (no
    /// `?`, whose temporaries cost stack in a debug build); the checks after
    /// the inner expression are in [`Parser::close_paren`].
    // `?` here makes this debug frame 400 bytes, not 288 (measured, M2a-9).
    #[allow(clippy::question_mark)]
    fn parse_paren_expr(&mut self, open: &Token) -> Result<Box<Node>> {
        if let Err(e) = self.enter(open) {
            return Err(e);
        }
        self.bump();
        let inner = self.parse_expr();
        self.leave();
        match inner {
            Ok(inner) => self.close_paren(inner),
            Err(e) => Err(e),
        }
    }

    /// The `)` after the `inner` expression of [`Parser::parse_paren_expr`].
    ///
    /// After the inner expression the oracle rejects what
    /// [`ends_expression`] names (`SELECT (1 2)`, `SELECT (a b)`,
    /// `SELECT ('a' 'b')`, `SELECT ((a) 'x')`), `;` (`SELECT (1;`) and the
    /// end of input (`SELECT (1`). Anything else may be valid (`,` makes a
    /// row, an operator, ...), so it is Unsupported. (`.` and `[` never get
    /// here: the inner expression's indirection list took them, or rejected
    /// them after a constant, a cast or a typed literal.)
    #[inline(never)]
    fn close_paren(&mut self, inner: Box<Node>) -> Result<Box<Node>> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(inner)
            }
            Some(t) if t.kind == TokenKind::Semicolon || ends_expression(t) => {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token inside parentheses")),
            None => Err(self.syntax(None)),
        }
    }
}
