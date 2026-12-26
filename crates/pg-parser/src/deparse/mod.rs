//! Render raw PostgreSQL 17 SELECT statements, expressions, and type names.

#[path = "select/dml.rs"]
mod dml;
mod expr;
mod ident;
mod select;
mod typename;

use crate::error::{Error, Result};
use crate::protobuf::{AExprKind, CoercionForm, Node, ParseResult};
use crate::{NodeEnum, NodeRef};

// Deparse counts AST edges, including typed helper nodes such as TypeName.
// This is independent of how the parser measures nested SQL syntax. The heap
// work stack lets us accept deep trees supplied by the PG17 oracle as well.
const MAX_DEPTH: usize = 1024;
const MAX_POSITION_PADDING: usize = 1024 * 1024;

#[derive(Default)]
struct Positions {
    anchored_prefix: usize,
    padding: usize,
}

impl Positions {
    fn preserve(&mut self, sql: &mut String, offset: usize, may_compact: bool) -> Result<()> {
        if sql.len() > offset && may_compact {
            let suffix = sql
                .get(self.anchored_prefix..)
                .and_then(ident::compact_fragment)
                .ok_or_else(|| unsupported("cannot compact JSON_TABLE prefix"))?;
            sql.truncate(self.anchored_prefix);
            sql.push_str(&suffix);
        }
        let padding = offset
            .checked_sub(sql.len())
            .ok_or_else(|| unsupported("cannot preserve JSON_TABLE path name location"))?;
        if padding > MAX_POSITION_PADDING - self.padding {
            return Err(unsupported("JSON_TABLE path location padding limit"));
        }
        self.padding += padding;
        self.anchored_prefix = offset;
        sql.extend(std::iter::repeat_n(' ', padding));
        Ok(())
    }
}

/// Render a sequence of raw SELECT statements as PostgreSQL SQL.
///
/// # Errors
///
/// Returns [Error::Unsupported] for unsupported statements or invalid raw
/// node shapes, and [Error::RecursionLimit] when a path exceeds 1024 raw AST edges.
pub fn deparse(protobuf: &ParseResult) -> Result<String> {
    let mut sql = String::new();
    let mut positions = Positions::default();
    for statement in &protobuf.stmts {
        let node = statement
            .stmt
            .as_deref()
            .ok_or_else(|| unsupported("missing raw statement"))?;
        let root = node_ref(node)?;
        if !matches!(root, NodeRef::SelectStmt(_)) {
            return Err(unsupported("deparse statement kind"));
        }
        if !sql.is_empty() {
            sql.push_str("; ");
        }
        render(root, MAX_DEPTH, &mut sql, &mut positions)?;
    }
    Ok(sql)
}

impl crate::parser::ParseResult {
    /// Render this tree as PostgreSQL SQL. See [deparse] for the supported scope.
    pub fn deparse(&self) -> Result<String> {
        deparse(&self.protobuf)
    }
}

impl ParseResult {
    /// Render this tree as PostgreSQL SQL. See [deparse] for the supported scope.
    pub fn deparse(&self) -> Result<String> {
        deparse(self)
    }
}

impl Node {
    /// Render this raw SELECT, expression, or type name as PostgreSQL SQL.
    pub fn deparse(&self) -> Result<String> {
        self.node
            .as_ref()
            .ok_or_else(|| unsupported("missing node kind"))?
            .deparse()
    }
}

impl NodeEnum {
    /// Render this raw SELECT, expression, or type name as PostgreSQL SQL.
    pub fn deparse(&self) -> Result<String> {
        if matches!(
            self,
            Self::InsertStmt(_) | Self::UpdateStmt(_) | Self::DeleteStmt(_) | Self::MergeStmt(_)
        ) {
            return Err(unsupported("write statement outside a SELECT CTE"));
        }
        let mut sql = String::new();
        render(
            self.to_ref(),
            MAX_DEPTH,
            &mut sql,
            &mut Positions::default(),
        )?;
        Ok(sql)
    }
}

enum Part<'a> {
    Text(&'static str),
    Owned(String),
    Node(NodeRef<'a>),
    Position(usize),
    StartRepeatedSource,
    EndFirstSource,
    CheckRepeatedSource,
    EndRepeatedSource,
}

/// Output commands for one node, queued in SQL order. Expansion of each
/// child is deferred so neither call depth nor temporary Rust stack size is
/// proportional to AST depth. No part owns a node.
struct Render<'a> {
    parts: Vec<Part<'a>>,
}

fn render(
    root: NodeRef<'_>,
    max_depth: usize,
    sql: &mut String,
    positions: &mut Positions,
) -> Result<()> {
    let mut work = vec![(Part::Node(root), 0)];
    let mut out = Render { parts: Vec::new() };
    let mut repeated_sources = Vec::new();
    while let Some((part, depth)) = work.pop() {
        match part {
            Part::Text(text) => sql.push_str(text),
            Part::Owned(text) => sql.push_str(&text),
            Part::Position(position) => {
                positions.preserve(sql, position, repeated_sources.is_empty())?;
            }
            Part::StartRepeatedSource => repeated_sources.push((sql.len(), sql.len())),
            Part::EndFirstSource => {
                let (_, end) = repeated_sources
                    .last_mut()
                    .ok_or_else(|| unsupported("missing SET tuple comparison"))?;
                *end = sql.len();
            }
            Part::CheckRepeatedSource => {
                let &(start, end) = repeated_sources
                    .last()
                    .ok_or_else(|| unsupported("missing SET tuple comparison"))?;
                if sql.get(start..end) != sql.get(end..) {
                    return Err(unsupported("conflicting SET tuple sources"));
                }
                sql.truncate(end);
            }
            Part::EndRepeatedSource => {
                repeated_sources.pop();
            }
            Part::Node(node) => {
                if depth > max_depth {
                    return Err(Error::RecursionLimit {
                        limit: max_depth,
                        offset: 0,
                    });
                }
                match node {
                    NodeRef::AConst(value) => ident::constant(&mut out, value)?,
                    NodeRef::TypeName(ty) => typename::render(&mut out, ty)?,
                    _ => {
                        if !expr::render(&mut out, node)?
                            && !select::render(&mut out, node)?
                            && !dml::render(&mut out, node)?
                        {
                            return Err(unsupported("deparse node kind"));
                        }
                    }
                }
                work.extend(out.parts.drain(..).rev().map(|part| (part, depth + 1)));
            }
        }
    }
    Ok(())
}

impl<'a> Render<'a> {
    fn text(&mut self, text: &'static str) {
        self.parts.push(Part::Text(text));
    }

    fn owned(&mut self, text: String) {
        self.parts.push(Part::Owned(text));
    }

    fn position(&mut self, position: i32) -> Result<()> {
        let position = usize::try_from(position).map_err(|_| unsupported("negative position"))?;
        self.parts.push(Part::Position(position));
        Ok(())
    }

    fn reference(&mut self, node: NodeRef<'a>) {
        self.parts.push(Part::Node(node));
    }

    fn node(&mut self, node: &'a Node) -> Result<()> {
        self.reference(node_ref(node)?);
        Ok(())
    }

    /// PG represents one tuple assignment by copying its source onto every
    /// member. Render the source once and check those copies before discarding
    /// their text. Defer the checks to the heap stack just like any other child.
    fn repeated_source(&mut self, source: &'a Node, duplicates: &[&'a Node]) -> Result<()> {
        if duplicates.is_empty() {
            return self.node(source);
        }
        self.parts.push(Part::StartRepeatedSource);
        self.node(source)?;
        self.parts.push(Part::EndFirstSource);
        for duplicate in duplicates {
            self.node(duplicate)?;
            self.parts.push(Part::CheckRepeatedSource);
        }
        self.parts.push(Part::EndRepeatedSource);
        Ok(())
    }

    fn nodes(&mut self, nodes: &'a [Node], separator: &'static str) -> Result<()> {
        for (index, node) in nodes.iter().enumerate() {
            if index != 0 {
                self.text(separator);
            }
            self.node(node)?;
        }
        Ok(())
    }

    fn value(&mut self, node: &'a Node) -> Result<()> {
        self.reference(expression_node(node)?);
        Ok(())
    }

    fn expr(&mut self, node: &'a Node) -> Result<()> {
        let node = expression_node(node)?;
        let grouped = match node {
            NodeRef::AExpr(expr) => expr.kind != AExprKind::AexprNullif as i32,
            NodeRef::FuncCall(call) => call.funcformat == CoercionForm::CoerceSqlSyntax as i32,
            NodeRef::BoolExpr(_)
            | NodeRef::NullTest(_)
            | NodeRef::BooleanTest(_)
            | NodeRef::TypeCast(_)
            | NodeRef::CollateClause(_)
            | NodeRef::SubLink(_)
            | NodeRef::JsonIsPredicate(_) => true,
            _ => false,
        };
        if grouped {
            self.text("(");
        }
        self.reference(node);
        if grouped {
            self.text(")");
        }
        Ok(())
    }

    fn ident(&mut self, name: &str) -> Result<()> {
        self.owned(ident::quote_identifier(name)?);
        Ok(())
    }

    fn literal(&mut self, value: &str) -> Result<()> {
        self.owned(ident::quote_literal(value)?);
        Ok(())
    }

    fn names(&mut self, names: &[Node]) -> Result<()> {
        if names.is_empty() {
            return Err(unsupported("missing name"));
        }
        for (index, node) in names.iter().enumerate() {
            if index != 0 {
                self.text(".");
            }
            let NodeRef::String(name) = node_ref(node)? else {
                return Err(unsupported("expected name"));
            };
            self.ident(&name.sval)?;
        }
        Ok(())
    }
}

fn node_ref(node: &Node) -> Result<NodeRef<'_>> {
    node.node
        .as_ref()
        .map(NodeEnum::to_ref)
        .ok_or_else(|| unsupported("missing node kind"))
}

fn expression_node(node: &Node) -> Result<NodeRef<'_>> {
    let node = node_ref(node)?;
    match node {
        NodeRef::AConst(_)
        | NodeRef::AArrayExpr(_)
        | NodeRef::AExpr(_)
        | NodeRef::AIndirection(_)
        | NodeRef::BoolExpr(_)
        | NodeRef::BooleanTest(_)
        | NodeRef::CaseExpr(_)
        | NodeRef::CoalesceExpr(_)
        | NodeRef::CollateClause(_)
        | NodeRef::ColumnRef(_)
        | NodeRef::FuncCall(_)
        | NodeRef::GroupingFunc(_)
        | NodeRef::JsonArrayAgg(_)
        | NodeRef::JsonArrayConstructor(_)
        | NodeRef::JsonArrayQueryConstructor(_)
        | NodeRef::JsonFuncExpr(_)
        | NodeRef::JsonIsPredicate(_)
        | NodeRef::JsonObjectAgg(_)
        | NodeRef::JsonObjectConstructor(_)
        | NodeRef::JsonParseExpr(_)
        | NodeRef::JsonScalarExpr(_)
        | NodeRef::JsonSerializeExpr(_)
        | NodeRef::MergeSupportFunc(_)
        | NodeRef::MinMaxExpr(_)
        | NodeRef::NullTest(_)
        | NodeRef::ParamRef(_)
        | NodeRef::RowExpr(_)
        | NodeRef::SetToDefault(_)
        | NodeRef::SqlvalueFunction(_)
        | NodeRef::SubLink(_)
        | NodeRef::TypeCast(_)
        | NodeRef::XmlExpr(_)
        | NodeRef::XmlSerialize(_) => Ok(node),
        _ => Err(unsupported("expected raw SQL expression")),
    }
}

fn unsupported(feature: &str) -> Error {
    Error::Unsupported {
        feature: feature.into(),
        offset: 0,
    }
}
