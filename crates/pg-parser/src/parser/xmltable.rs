//! XMLTABLE, XMLNAMESPACES and column options (gram.y 13970–14125).
//!
//! Row and document values are `c_expr`s; namespace values and column
//! options are `b_expr`s. Apply options after reading the whole column,
//! as gram.y does. Lists and nodes live on the heap. Extra nesting levels
//! bound the retained FROM/column reader frames on a 256 KiB stack.

use super::names::{is_col_id, is_col_label};
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{node, Node, RangeTableFunc, RangeTableFuncCol, ResTarget, Token as PgToken};

// Debug aarch64 probes fit 24 nested row/document subqueries, 20 namespace
// subqueries and 16 column subqueries on 256 KiB. Sixteen levels here,
// plus each expression/subquery's own levels, stop before all six bounds.
const TABLE_LEVELS: usize = 16;

struct XmlTable {
    node: Box<RangeTableFunc>,
    tallest: usize,
}

enum ColumnOption {
    Expr(String, Box<Node>),
    Null(bool),
}

impl Parser<'_> {
    /// FROM attaches LATERAL and the optional alias after this rule.
    #[inline(never)]
    pub(super) fn parse_xmltable(&mut self) -> Result<Box<Node>> {
        let at = self.require_keyword(PgToken::Xmltable)?;
        let open = self.require_kind(TokenKind::LParen)?;
        self.enter_levels(open, TABLE_LEVELS)?;
        let mut table = new_table(offset_i32(at.span.start)?);
        if self
            .peek()
            .is_some_and(|t| is_keyword(t, PgToken::Xmlnamespaces))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            self.bump();
            self.require_kind(TokenKind::LParen)?;
            self.xml_namespace_list(&mut table)?;
            self.require_kind(TokenKind::RParen)?;
            self.require_kind(TokenKind::Comma)?;
        }
        table.node.rowexpr = Some(self.xmltable_c_expr()?);
        table.tallest = table.tallest.max(self.height);
        self.require_keyword(PgToken::Passing)?;
        self.xmltable_passing_mech(false)?;
        table.node.docexpr = Some(self.xmltable_c_expr()?);
        table.tallest = table.tallest.max(self.height);
        self.xmltable_passing_mech(true)?;
        self.require_keyword(PgToken::Columns)?;
        self.xmltable_column_list(&mut table)?;
        self.require_kind(TokenKind::RParen)?;
        self.height = self.checked_height(at, table.tallest + 1)?;
        for _ in 0..TABLE_LEVELS {
            self.leave();
        }
        Ok(table_node(table.node))
    }

    /// Use XMLEXISTS's c_expr mode: OPERATOR(...) is a call here;
    /// casts and other a_expr continuations belong inside parentheses.
    #[inline(never)]
    fn xmltable_c_expr(&mut self) -> Result<Box<Node>> {
        if let Some(error) = self.c_expr_start_error() {
            return Err(error);
        }
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        self.enter(at)?;
        let outer = self.c_expr_at.replace(self.depth);
        let expr = self.parse_operand();
        self.c_expr_at = outer;
        self.leave();
        expr
    }

    #[inline(never)]
    fn xmltable_b_expr(&mut self) -> Result<Box<Node>> {
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        self.enter(at)?;
        let expr = self.parse_b_expr()?;
        self.leave();
        Ok(expr)
    }

    /// Before the document BY is a name unless REF or VALUE follows.
    fn xmltable_passing_mech(&mut self, after: bool) -> Result<()> {
        if !self.peek().is_some_and(|t| is_keyword(t, PgToken::By)) {
            return Ok(());
        }
        let next = self.tokens.get(self.pos + 1);
        if next.is_some_and(|t| is_keyword(t, PgToken::RefP) || is_keyword(t, PgToken::ValueP)) {
            self.pos += 2;
        } else if after {
            return Err(self.syntax(next));
        }
        Ok(())
    }

    #[inline(never)]
    fn xml_namespace_list(&mut self, table: &mut XmlTable) -> Result<()> {
        loop {
            let namespace = self.xml_namespace_el()?;
            table.tallest = table.tallest.max(self.height);
            table.node.namespaces.push(*namespace);
            if !self.eat_kind(TokenKind::Comma) {
                return Ok(());
            }
        }
    }

    #[inline(never)]
    fn xml_namespace_el(&mut self) -> Result<Box<Node>> {
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        let default = self.eat_keyword(PgToken::Default);
        let val = self.xmltable_b_expr()?;
        let name = if default {
            String::new()
        } else {
            self.require_keyword(PgToken::As)?;
            let name = self.peek().filter(|t| is_col_label(&t.kind));
            self.take_name(name.ok_or_else(|| self.syntax(self.peek()))?)?
        };
        self.height = self.checked_height(at, self.height + 1)?;
        Ok(namespace_node(name, val, offset_i32(at.span.start)?))
    }

    #[inline(never)]
    fn xmltable_column_list(&mut self, table: &mut XmlTable) -> Result<()> {
        loop {
            let col = self.xmltable_column_el()?;
            table.tallest = table.tallest.max(self.height);
            table.node.columns.push(*col);
            if !self.eat_kind(TokenKind::Comma) {
                return Ok(());
            }
        }
    }

    #[inline(never)]
    fn xmltable_column_el(&mut self) -> Result<Box<Node>> {
        let at = self.peek().filter(|t| is_col_id(&t.kind));
        let at = at.ok_or_else(|| self.syntax(self.peek()))?;
        let mut column = new_column(self.take_name(at)?, offset_i32(at.span.start)?);
        if self.eat_keyword(PgToken::For) {
            self.require_keyword(PgToken::Ordinality)?;
            column.for_ordinality = true;
            self.height = 0;
        } else {
            self.xmltable_column_type(&mut column)?;
            let type_height = self.height;
            self.xmltable_column_option_list(&mut column)?;
            self.height = self.checked_height(at, type_height.max(self.height))?;
        }
        Ok(column_node(column))
    }

    /// Typename, including modifiers and array forms. Retain every
    /// modifier's height; the shared DDL reader does not retain it.
    #[inline(never)]
    fn xmltable_column_type(&mut self, column: &mut RangeTableFuncCol) -> Result<()> {
        let at = self.peek().ok_or_else(|| self.syntax(None))?;
        self.enter(at)?;
        let (mut ty, modifiers) = self.parse_type_name()?;
        let mut height = 0;
        if modifiers && self.eat_kind(TokenKind::LParen) {
            self.enter(at)?;
            loop {
                ty.typmods.push(*self.parse_expr()?);
                height = height.max(self.height + 1);
                if !self.eat_kind(TokenKind::Comma) {
                    break;
                }
            }
            self.require_kind(TokenKind::RParen)?;
            self.leave();
        }
        ty.array_bounds = self.parse_array_bounds()?;
        column.type_name = Some(*ty);
        self.height = self.checked_height(at, height)?;
        self.leave();
        Ok(())
    }

    #[inline(never)]
    fn xmltable_column_option_list(&mut self, column: &mut RangeTableFuncCol) -> Result<()> {
        let mut options = Vec::new();
        let mut height = 0;
        while let Some(at) = self.peek() {
            let Some(option) = self.xmltable_column_option_el()? else {
                break;
            };
            if matches!(option, ColumnOption::Expr(..)) {
                height = height.max(self.height + 1);
            }
            options.push((at, option));
        }
        let mut nullability_seen = false;
        for (at, option) in options {
            let message = match option {
                ColumnOption::Expr(name, expr) if name == "default" => {
                    if column.coldefexpr.replace(expr).is_some() {
                        Some("only one DEFAULT value is allowed".to_owned())
                    } else {
                        None
                    }
                }
                ColumnOption::Expr(name, expr) if name == "path" => {
                    if column.colexpr.replace(expr).is_some() {
                        Some("only one PATH value per column is allowed".to_owned())
                    } else {
                        None
                    }
                }
                ColumnOption::Null(value) => {
                    column.is_not_null = value;
                    let seen = std::mem::replace(&mut nullability_seen, true);
                    seen.then(|| format!("conflicting or redundant NULL / NOT NULL declarations for column \"{}\"", column.colname))
                }
                ColumnOption::Expr(name, _) => {
                    Some(format!("unrecognized column option \"{name}\""))
                }
            };
            if let Some(message) = message {
                return Err(Error::Syntax {
                    message,
                    offset: at.span.start,
                });
            }
        }
        self.height = height;
        Ok(())
    }

    #[inline(never)]
    fn xmltable_column_option_el(&mut self) -> Result<Option<ColumnOption>> {
        if self.eat_keyword(PgToken::Not) {
            self.require_keyword(PgToken::NullP)?;
            return Ok(Some(ColumnOption::Null(true)));
        }
        if self.eat_keyword(PgToken::NullP) {
            return Ok(Some(ColumnOption::Null(false)));
        }
        let name = match self.peek() {
            Some(t) if is_keyword(t, PgToken::Default) => "default".to_owned(),
            Some(t) if is_keyword(t, PgToken::Path) => "path".to_owned(),
            Some(t)
                if matches!(
                    t.kind,
                    TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent
                ) =>
            {
                self.name_value(t)?
            }
            _ => return Ok(None),
        };
        self.bump();
        Ok(Some(ColumnOption::Expr(name, self.xmltable_b_expr()?)))
    }
}

// Keep node-sized temporaries off the recursive reader frames in debug builds.
#[inline(never)]
fn new_table(location: i32) -> Box<XmlTable> {
    Box::new(XmlTable {
        node: Box::new(RangeTableFunc {
            location,
            ..RangeTableFunc::default()
        }),
        tallest: 0,
    })
}

#[inline(never)]
fn table_node(table: Box<RangeTableFunc>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::RangeTableFunc(table)),
    })
}

#[inline(never)]
fn namespace_node(name: String, val: Box<Node>, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::ResTarget(Box::new(ResTarget {
            name,
            val: Some(val),
            location,
            ..ResTarget::default()
        }))),
    })
}

#[inline(never)]
fn new_column(colname: String, location: i32) -> Box<RangeTableFuncCol> {
    Box::new(RangeTableFuncCol {
        colname,
        location,
        ..RangeTableFuncCol::default()
    })
}

#[inline(never)]
fn column_node(column: Box<RangeTableFuncCol>) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::RangeTableFuncCol(column)),
    })
}
