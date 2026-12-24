//! Expressions: atoms, constants, parentheses, and what may follow an
//! expression.

use super::{offset_i32, sconst_value, Parser};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, BitString, Boolean, ColumnRef, Float, Integer, Node, ParamRef,
    String as PgString, Token as PgToken,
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
    /// `IDENT`: a name that is not a keyword, `"..."`, or `U&"..."`.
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
/// each class with `dump-ast` (corpus/negative/m2 and m2b):
/// - a number or bit string: always (`SELECT 'a' 1`, `SELECT a B'1'`);
/// - a name: always inside parentheses (`SELECT (a "b")`) and after an
///   alias (`SELECT 1 "a" b`); right after a target it is the alias;
/// - a string or `$n`: unless `bare_name`, i.e. the expression is exactly
///   one name token, not in parentheses. Then it is a typed literal
///   (`SELECT a 'x'`, `SELECT "a" $1`), which is not built yet (M2c).
pub(super) fn ends_expression(token: &Token, bare_name: bool) -> bool {
    match class(token) {
        Class::Number | Class::BitString | Class::Name => true,
        Class::String | Class::Param => !bare_name,
        Class::Other => false,
    }
}

impl Parser<'_> {
    /// (constant | name | `$n` | '(' expr ')'), then any number of
    /// `:: Typename` ([`Parser::parse_typecasts`]). Parentheses make no
    /// `Node`. Sets [`Parser::height`].
    ///
    /// The recursion (this, [`Parser::parse_paren_expr`] and the type
    /// modifiers of a cast) passes only a `Box`: a `Node` is 584 bytes, and a
    /// debug frame holding a few of them costs kilobytes of stack per level.
    /// The `Node` is built in [`Parser::parse_atom`] or after the recursion
    /// returned, in frames that are never part of it.
    pub(super) fn parse_expr(&mut self) -> Result<Box<Node>> {
        let operand = match self.peek() {
            // The inner parse_expr sets the height.
            Some(open) if open.kind == TokenKind::LParen => self.parse_paren_expr(open),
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
    /// At the start of an expression the oracle rejects `,` (`SELECT ,1`,
    /// `SELECT (,1)`), `;` (`SELECT 1,;`, `SELECT (;`), `)` (`SELECT )`,
    /// `SELECT ()`) and the end of input (`SELECT 1,`, `SELECT (`).
    #[inline(never)]
    fn parse_atom(&mut self, token: Option<&Token>) -> Result<Box<Node>> {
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
            TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent => {
                node::Node::ColumnRef(ColumnRef {
                    fields: vec![Node {
                        node: Some(node::Node::String(PgString {
                            sval: self.name_value(token)?,
                        })),
                    }],
                    location,
                })
            }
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
        let start = self.pos;
        let inner = self.parse_expr();
        self.leave();
        match inner {
            Ok(inner) => self.close_paren(inner, start),
            Err(e) => Err(e),
        }
    }

    /// The `)` after the `inner` expression of [`Parser::parse_paren_expr`],
    /// which started at token `start`.
    ///
    /// After the inner expression the oracle rejects what
    /// [`ends_expression`] names (`SELECT (1 2)`, `SELECT (a b)`,
    /// `SELECT ('a' 'b')`, `SELECT ((a) 'x')`), `;` (`SELECT (1;`) and the
    /// end of input (`SELECT (1`). Anything else may be valid (`,` makes a
    /// row, an operator, `.`, a typed literal `(a 'x')`, ...), so it is
    /// Unsupported.
    #[inline(never)]
    fn close_paren(&mut self, inner: Box<Node>, start: usize) -> Result<Box<Node>> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(inner)
            }
            Some(t)
                if t.kind == TokenKind::Semicolon
                    || ends_expression(t, self.is_bare_name(start)) =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token inside parentheses")),
            None => Err(self.syntax(None)),
        }
    }
}
