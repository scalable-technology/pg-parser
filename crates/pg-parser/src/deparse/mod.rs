//! Render raw PostgreSQL 17 SELECT, DML and table and schema DDL statements,
//! expressions, and type names.

mod ddl;
#[path = "select/dml.rs"]
mod dml;
mod expr;
mod ident;
mod select;
mod typename;

use crate::error::{Error, Result};
use crate::protobuf::{self as p, AExprKind, CoercionForm, Node, ParseResult};
use crate::{NodeEnum, NodeRef};

// Deparse counts AST edges, including typed helper nodes such as TypeName.
// This is independent of how the parser measures nested SQL syntax. The heap
// work stack lets us accept deep trees supplied by the PG17 oracle as well.
const MAX_DEPTH: usize = 1024;

/// Render raw SELECT, INSERT, UPDATE, DELETE, and MERGE statements, and the
/// table, index, view, schema, sequence, type, domain, extension,
/// tablespace, collation and text-search DDL statements, as PostgreSQL SQL.
///
/// # Errors
///
/// Returns [Error::Unsupported] for unsupported statements or invalid raw
/// node shapes, and [Error::RecursionLimit] when a path exceeds 1024 raw AST edges.
pub fn deparse(protobuf: &ParseResult) -> Result<String> {
    let mut sql = String::new();
    for statement in &protobuf.stmts {
        let node = statement
            .stmt
            .as_deref()
            .ok_or_else(|| unsupported("missing raw statement"))?;
        let root = node_ref(node)?;
        if !matches!(
            root,
            NodeRef::SelectStmt(_)
                | NodeRef::InsertStmt(_)
                | NodeRef::UpdateStmt(_)
                | NodeRef::DeleteStmt(_)
                | NodeRef::MergeStmt(_)
        ) && !ddl::is_supported_stmt(root)
        {
            return Err(unsupported("deparse statement kind"));
        }
        if !sql.is_empty() {
            sql.push_str("; ");
        }
        render(root, MAX_DEPTH, &mut sql)?;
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
    /// Render this raw SELECT, DML statement, expression, or type name as PostgreSQL SQL.
    pub fn deparse(&self) -> Result<String> {
        self.node
            .as_ref()
            .ok_or_else(|| unsupported("missing node kind"))?
            .deparse()
    }
}

impl NodeEnum {
    /// Render this raw SELECT, DML statement, expression, or type name as PostgreSQL SQL.
    pub fn deparse(&self) -> Result<String> {
        let mut sql = String::new();
        render(self.to_ref(), MAX_DEPTH, &mut sql)?;
        Ok(sql)
    }
}

enum Part<'a> {
    Text(&'static str),
    Owned(String),
    Node(NodeRef<'a>),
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

fn render(root: NodeRef<'_>, max_depth: usize, sql: &mut String) -> Result<()> {
    let mut work = vec![(Part::Node(root), 0)];
    let mut out = Render { parts: Vec::new() };
    let mut repeated_sources = Vec::new();
    while let Some((part, depth)) = work.pop() {
        match part {
            Part::Text(text) => sql.push_str(text),
            Part::Owned(text) => sql.push_str(&text),
            Part::StartRepeatedSource => repeated_sources.push((sql.len(), sql.len())),
            Part::EndFirstSource => {
                let (_, end) = repeated_sources
                    .last_mut()
                    .ok_or_else(|| unsupported("missing repeated source"))?;
                *end = sql.len();
            }
            Part::CheckRepeatedSource => {
                let &(start, end) = repeated_sources
                    .last()
                    .ok_or_else(|| unsupported("missing repeated source"))?;
                if sql.get(start..end) != sql.get(end..) {
                    return Err(unsupported("conflicting repeated sources"));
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
                            && !ddl::render(&mut out, node)?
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
        let source = expression_node(source)?;
        let duplicates = duplicates
            .iter()
            .map(|duplicate| expression_node(duplicate))
            .collect::<Result<Vec<_>>>()?;
        self.repeated(source, &duplicates);
        Ok(())
    }

    /// Render `source`, then each copy, and fail unless every copy's text is
    /// the source's; the copies' text is discarded. A faithful rendering
    /// makes this PG's equal() of the trees, which skips locations, with the
    /// depth limit and heap stack of any other child.
    fn repeated(&mut self, source: NodeRef<'a>, copies: &[NodeRef<'a>]) {
        if copies.is_empty() {
            return self.reference(source);
        }
        self.parts.push(Part::StartRepeatedSource);
        self.reference(source);
        self.parts.push(Part::EndFirstSource);
        for &copy in copies {
            self.reference(copy);
            self.parts.push(Part::CheckRepeatedSource);
        }
        self.parts.push(Part::EndRepeatedSource);
    }

    fn list(
        &mut self,
        nodes: &'a [Node],
        separator: &'static str,
        mut emit: impl FnMut(&mut Self, &'a Node) -> Result<()>,
    ) -> Result<()> {
        for (index, node) in nodes.iter().enumerate() {
            if index != 0 {
                self.text(separator);
            }
            emit(self, node)?;
        }
        Ok(())
    }

    fn nodes(&mut self, nodes: &'a [Node], separator: &'static str) -> Result<()> {
        self.list(nodes, separator, Self::node)
    }

    fn value(&mut self, node: &'a Node) -> Result<()> {
        self.reference(expression_node(node)?);
        Ok(())
    }

    fn values(&mut self, nodes: &'a [Node], separator: &'static str) -> Result<()> {
        self.list(nodes, separator, Self::value)
    }

    fn sorts(&mut self, nodes: &'a [Node]) -> Result<()> {
        self.list(nodes, ", ", |r, node| {
            let NodeRef::SortBy(sort) = node_ref(node)? else {
                return Err(unsupported("expected ORDER BY item"));
            };
            r.reference(sort.to_ref());
            Ok(())
        })
    }

    fn table_item(&mut self, node: &'a Node) -> Result<()> {
        let item = node_ref(node)?;
        if !matches!(
            item,
            NodeRef::RangeVar(_)
                | NodeRef::JoinExpr(_)
                | NodeRef::RangeSubselect(_)
                | NodeRef::RangeFunction(_)
                | NodeRef::RangeTableFunc(_)
                | NodeRef::RangeTableSample(_)
                | NodeRef::JsonTable(_)
        ) {
            return Err(unsupported("expected FROM item"));
        }
        self.reference(item);
        Ok(())
    }

    fn table_items(&mut self, nodes: &'a [Node]) -> Result<()> {
        self.list(nodes, ", ", Self::table_item)
    }

    fn targets(&mut self, nodes: &'a [Node]) -> Result<()> {
        self.list(nodes, ", ", |r, node| {
            let NodeRef::ResTarget(target) = node_ref(node)? else {
                return Err(unsupported("expected result target"));
            };
            r.reference(target.to_ref());
            Ok(())
        })
    }

    fn groups(&mut self, nodes: &'a [Node]) -> Result<()> {
        self.list(nodes, ", ", |r, node| {
            if let NodeRef::GroupingSet(group) = node_ref(node)? {
                r.reference(group.to_ref());
                Ok(())
            } else {
                // At group-item level, a bare CUBE/ROLLUP call is a grouping
                // set. Parenthesize ordinary calls and compound expressions.
                let grouping_call = matches!(node_ref(node)?, NodeRef::FuncCall(call)
                    if matches!(call.funcname.as_slice(), [Node { node: Some(NodeEnum::String(name)) }]
                        if matches!(name.sval.as_str(), "cube" | "rollup")));
                if grouping_call {
                    r.text("(");
                }
                r.expr(node)?;
                if grouping_call {
                    r.text(")");
                }
                Ok(())
            }
        })
    }

    fn cycle_constant(&mut self, node: &'a Node) -> Result<()> {
        let value = match node_ref(node)? {
            NodeRef::AConst(value) => value,
            // AexprConst's typed string literals are TypeCasts of a string.
            NodeRef::TypeCast(cast) => {
                let arg = cast.arg.as_deref().map(node_ref).transpose()?;
                let (Some(NodeRef::AConst(arg)), Some(ty)) = (arg, &cast.type_name) else {
                    return Err(unsupported("expected CYCLE constant"));
                };
                let (false, Some(p::a_const::Val::Sval(arg))) = (arg.isnull, &arg.val) else {
                    return Err(unsupported("typed CYCLE constant"));
                };
                return typename::literal(self, ty, &arg.sval);
            }
            _ => return Err(unsupported("expected CYCLE constant")),
        };
        // CYCLE takes AexprConst, which has no leading sign production.
        match &value.val {
            Some(p::a_const::Val::Ival(v)) if v.ival < 0 => {
                return Err(unsupported("signed CYCLE constant"));
            }
            Some(p::a_const::Val::Fval(v)) if v.fval.starts_with(['-', '+']) => {
                return Err(unsupported("signed CYCLE constant"));
            }
            _ => {}
        }
        self.reference(value.to_ref());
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
            | NodeRef::JsonIsPredicate(_)
            // DEFAULT is an a_expr only, not b_expr/c_expr, so sub-expression
            // positions such as POSITION((DEFAULT) IN x) and DEFAULT (DEFAULT)
            // require parentheses.
            | NodeRef::SetToDefault(_) => true,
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

    fn window_reference(&mut self, name: &str) -> Result<()> {
        // These unreserved words start clauses inside a window specification.
        if matches!(name, "partition" | "range" | "rows" | "groups") {
            self.owned(format!("\"{name}\""));
            Ok(())
        } else {
            self.ident(name)
        }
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
