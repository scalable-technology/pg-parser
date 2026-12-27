//! Raw PG17 expressions. Expansion only queues borrowed children; it never recurses.
use super::{ident::operator, node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{self as p, Node};
use crate::NodeRef;

fn require(ok: bool, what: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(unsupported(what))
    }
}
fn needed(node: Option<&Node>) -> Result<&Node> {
    node.ok_or_else(|| unsupported("missing expression"))
}
fn string(node: &Node) -> Result<&str> {
    match node_ref(node)? {
        NodeRef::String(s) => Ok(&s.sval),
        _ => Err(unsupported("expected string")),
    }
}
fn list(node: &Node) -> Result<&[Node]> {
    match node_ref(node)? {
        NodeRef::List(l) => Ok(&l.items),
        _ => Err(unsupported("expected expression list")),
    }
}
fn call_name(names: &[Node], name: &str) -> bool {
    matches!(names, [a,b] if string(a) == Ok("pg_catalog") && string(b) == Ok(name))
}
fn expressions<'a>(r: &mut Render<'a>, args: &'a [Node], separator: &'static str) -> Result<()> {
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            r.text(separator);
        }
        r.expr(arg)?;
    }
    Ok(())
}
fn indices<'a>(r: &mut Render<'a>, n: &'a p::AIndices) -> Result<()> {
    require(
        n.is_slice || (n.lidx.is_none() && n.uidx.is_some()),
        "invalid subscript",
    )?;
    r.text("[");
    if n.is_slice {
        if let Some(a) = &n.lidx {
            r.value(a)?;
        }
        r.text(":");
    }
    if let Some(a) = &n.uidx {
        r.value(a)?;
    }
    r.text("]");
    Ok(())
}

// gram.y: func_expr_windowless, used by function items in FROM.
pub(super) fn windowless(node: NodeRef<'_>) -> bool {
    match node {
        NodeRef::FuncCall(call) => {
            call.agg_filter.is_none()
                && call.over.is_none()
                && !call.agg_within_group
                && (call.funcformat == p::CoercionForm::CoerceExplicitCall as i32
                    || (call.funcformat == p::CoercionForm::CoerceSqlSyntax as i32
                        && sql_function_name(call).is_ok_and(|name| !infix_sql_function(name))))
        }
        NodeRef::AExpr(expr) => expr.kind == p::AExprKind::AexprNullif as i32,
        NodeRef::XmlExpr(expr) => expr.op != p::XmlExprOp::IsDocument as i32,
        NodeRef::JsonObjectAgg(agg) => agg
            .constructor
            .as_ref()
            .is_some_and(|c| c.agg_filter.is_none() && c.over.is_none()),
        NodeRef::JsonArrayAgg(agg) => agg
            .constructor
            .as_ref()
            .is_some_and(|c| c.agg_filter.is_none() && c.over.is_none()),
        NodeRef::TypeCast(_)
        | NodeRef::SqlvalueFunction(_)
        | NodeRef::CoalesceExpr(_)
        | NodeRef::MinMaxExpr(_)
        | NodeRef::XmlSerialize(_)
        | NodeRef::JsonObjectConstructor(_)
        | NodeRef::JsonArrayConstructor(_)
        | NodeRef::JsonArrayQueryConstructor(_)
        | NodeRef::JsonParseExpr(_)
        | NodeRef::JsonScalarExpr(_)
        | NodeRef::JsonSerializeExpr(_)
        | NodeRef::MergeSupportFunc(_)
        | NodeRef::JsonFuncExpr(_) => true,
        _ => false,
    }
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::ColumnRef(n) => {
            require(!n.fields.is_empty(), "empty column reference")?;
            for (i, field) in n.fields.iter().enumerate() {
                if i > 0 {
                    r.text(".");
                }
                match node_ref(field)? {
                    NodeRef::String(s) => r.ident(&s.sval)?,
                    NodeRef::AStar(_) if i + 1 == n.fields.len() => r.text("*"),
                    _ => return Err(unsupported("column reference field")),
                }
            }
        }
        NodeRef::SetToDefault(n) => {
            require(
                n.xpr.is_none() && n.type_id == 0 && n.type_mod == 0 && n.collation == 0,
                "analyzed DEFAULT",
            )?;
            r.text("DEFAULT");
        }
        NodeRef::ParamRef(n) => {
            // The PG17 scanner stores the low 32 bits of the decimal token.
            r.owned(format!("${}", n.number as u32));
        }
        NodeRef::AExpr(n) => aexpr(r, n)?,
        NodeRef::TypeCast(n) => {
            r.text("CAST(");
            r.value(needed(n.arg.as_deref())?)?;
            r.text(" AS ");
            r.reference(
                n.type_name
                    .as_ref()
                    .ok_or_else(|| unsupported("cast type"))?
                    .to_ref(),
            );
            r.text(")");
        }
        NodeRef::CollateClause(n) => {
            r.expr(needed(n.arg.as_deref())?)?;
            r.text(" COLLATE ");
            r.names(&n.collname)?;
        }
        NodeRef::AIndirection(n) => {
            require(!n.indirection.is_empty(), "empty indirection")?;
            r.text("(");
            r.value(needed(n.arg.as_deref())?)?;
            r.text(")");
            for (i, field) in n.indirection.iter().enumerate() {
                match node_ref(field)? {
                    NodeRef::AIndices(n) => indices(r, n)?,
                    NodeRef::String(s) => {
                        r.text(".");
                        r.ident(&s.sval)?;
                    }
                    NodeRef::AStar(_) if i + 1 == n.indirection.len() => r.text(".*"),
                    _ => return Err(unsupported("indirection field")),
                }
            }
        }
        NodeRef::BoolExpr(n) => {
            require(n.xpr.is_none(), "analyzed boolean expression")?;
            match p::BoolExprType::try_from(n.boolop)
                .map_err(|_| unsupported("boolean operator"))?
            {
                p::BoolExprType::NotExpr => {
                    let [arg] = n.args.as_slice() else {
                        return Err(unsupported("NOT arity"));
                    };
                    r.text("NOT (");
                    r.value(arg)?;
                    r.text(")");
                }
                p::BoolExprType::AndExpr | p::BoolExprType::OrExpr => {
                    require(n.args.len() >= 2, "boolean arity")?;
                    expressions(
                        r,
                        &n.args,
                        if n.boolop == p::BoolExprType::AndExpr as i32 {
                            " AND "
                        } else {
                            " OR "
                        },
                    )?;
                }
                _ => return Err(unsupported("boolean operator")),
            }
        }
        NodeRef::NullTest(n) => {
            require(n.xpr.is_none() && !n.argisrow, "analyzed null test")?;
            r.expr(needed(n.arg.as_deref())?)?;
            r.text(match p::NullTestType::try_from(n.nulltesttype) {
                Ok(p::NullTestType::IsNull) => " IS NULL",
                Ok(p::NullTestType::IsNotNull) => " IS NOT NULL",
                _ => return Err(unsupported("null test")),
            });
        }
        NodeRef::BooleanTest(n) => {
            require(n.xpr.is_none(), "analyzed boolean test")?;
            r.expr(needed(n.arg.as_deref())?)?;
            r.text(match p::BoolTestType::try_from(n.booltesttype) {
                Ok(p::BoolTestType::IsTrue) => " IS TRUE",
                Ok(p::BoolTestType::IsNotTrue) => " IS NOT TRUE",
                Ok(p::BoolTestType::IsFalse) => " IS FALSE",
                Ok(p::BoolTestType::IsNotFalse) => " IS NOT FALSE",
                Ok(p::BoolTestType::IsUnknown) => " IS UNKNOWN",
                Ok(p::BoolTestType::IsNotUnknown) => " IS NOT UNKNOWN",
                _ => return Err(unsupported("boolean test")),
            });
        }
        NodeRef::FuncCall(n) => function(r, n)?,
        NodeRef::NamedArgExpr(_) => return Err(unsupported("context-only expression helper")),
        NodeRef::CaseExpr(n) => {
            require(
                n.xpr.is_none() && n.casetype == 0 && n.casecollid == 0 && !n.args.is_empty(),
                "CASE shape",
            )?;
            r.text("CASE ");
            if let Some(a) = &n.arg {
                r.value(a)?;
                r.text(" ");
            }
            for a in &n.args {
                match node_ref(a)? {
                    NodeRef::CaseWhen(w) => casewhen(r, w)?,
                    _ => return Err(unsupported("CASE arm")),
                }
                r.text(" ");
            }
            if let Some(a) = &n.defresult {
                r.text("ELSE ");
                r.value(a)?;
                r.text(" ");
            }
            r.text("END");
        }
        NodeRef::CaseWhen(_) => return Err(unsupported("context-only expression helper")),
        NodeRef::CoalesceExpr(n) => {
            require(
                n.xpr.is_none()
                    && n.coalescetype == 0
                    && n.coalescecollid == 0
                    && !n.args.is_empty(),
                "COALESCE shape",
            )?;
            r.text("COALESCE(");
            r.values(&n.args, ", ")?;
            r.text(")");
        }
        NodeRef::MinMaxExpr(n) => {
            require(
                n.xpr.is_none()
                    && n.minmaxtype == 0
                    && n.minmaxcollid == 0
                    && n.inputcollid == 0
                    && !n.args.is_empty(),
                "min/max shape",
            )?;
            r.text(match p::MinMaxOp::try_from(n.op) {
                Ok(p::MinMaxOp::IsGreatest) => "GREATEST(",
                Ok(p::MinMaxOp::IsLeast) => "LEAST(",
                _ => return Err(unsupported("min/max operator")),
            });
            r.values(&n.args, ", ")?;
            r.text(")");
        }
        NodeRef::GroupingFunc(n) => {
            require(
                n.xpr.is_none() && n.refs.is_empty() && n.agglevelsup == 0 && !n.args.is_empty(),
                "GROUPING shape",
            )?;
            r.text("GROUPING(");
            r.values(&n.args, ", ")?;
            r.text(")");
        }
        NodeRef::MergeSupportFunc(n) => {
            require(
                n.xpr.is_none() && n.msftype == 25 && n.msfcollid == 0,
                "MERGE_ACTION shape",
            )?;
            r.text("MERGE_ACTION()");
        }
        NodeRef::RowExpr(n) => {
            require(
                n.xpr.is_none() && n.row_typeid == 0 && n.colnames.is_empty(),
                "analyzed row",
            )?;
            match p::CoercionForm::try_from(n.row_format) {
                Ok(p::CoercionForm::CoerceExplicitCall) => r.text("ROW("),
                Ok(p::CoercionForm::CoerceImplicitCast) if n.args.len() >= 2 => r.text("("),
                _ => return Err(unsupported("row format")),
            }
            r.values(&n.args, ", ")?;
            r.text(")");
        }
        NodeRef::AArrayExpr(n) => {
            r.text("ARRAY[");
            r.values(&n.elements, ", ")?;
            r.text("]");
        }
        NodeRef::SubLink(n) => sublink(r, n)?,
        NodeRef::SqlvalueFunction(n) => sqlvalue(r, n)?,
        NodeRef::XmlExpr(n) => xml(r, n)?,
        NodeRef::XmlSerialize(n) => {
            r.text("XMLSERIALIZE(");
            xmloption(r, n.xmloption)?;
            r.value(needed(n.expr.as_deref())?)?;
            r.text(" AS ");
            r.reference(
                n.type_name
                    .as_ref()
                    .ok_or_else(|| unsupported("XMLSERIALIZE type"))?
                    .to_ref(),
            );
            if n.indent {
                r.text(" INDENT");
            }
            r.text(")");
        }
        NodeRef::JsonValueExpr(_) => return Err(unsupported("context-only expression helper")),
        NodeRef::JsonFormat(_) => return Err(unsupported("context-only JSON format")),
        NodeRef::JsonOutput(_) => return Err(unsupported("context-only JSON output")),
        NodeRef::JsonKeyValue(_) => return Err(unsupported("context-only expression helper")),
        NodeRef::JsonArgument(_) => return Err(unsupported("context-only expression helper")),
        NodeRef::JsonIsPredicate(n) => {
            require(
                matches!(n.format.as_ref(), Some(f) if f.format_type == p::JsonFormatType::JsFormatDefault as i32 && f.encoding == p::JsonEncoding::JsEncDefault as i32),
                "JSON predicate format",
            )?;
            r.expr(needed(n.expr.as_deref())?)?;
            format(r, n.format.as_ref())?;
            r.text(" IS JSON");
            r.text(match p::JsonValueType::try_from(n.item_type) {
                Ok(p::JsonValueType::JsTypeAny) => "",
                Ok(p::JsonValueType::JsTypeObject) => " OBJECT",
                Ok(p::JsonValueType::JsTypeArray) => " ARRAY",
                Ok(p::JsonValueType::JsTypeScalar) => " SCALAR",
                _ => return Err(unsupported("JSON predicate type")),
            });
            if n.unique_keys {
                r.text(" WITH UNIQUE KEYS");
            }
        }
        NodeRef::JsonObjectConstructor(n) => {
            require(
                !n.exprs.is_empty() || (!n.absent_on_null && !n.unique),
                "empty JSON object flags",
            )?;
            r.text("JSON_OBJECT(");
            for (i, a) in n.exprs.iter().enumerate() {
                if i > 0 {
                    r.text(", ");
                }
                match node_ref(a)? {
                    NodeRef::JsonKeyValue(n) => keyvalue(r, n)?,
                    _ => return Err(unsupported("JSON object entry")),
                }
            }
            if !n.exprs.is_empty() {
                nulls(r, n.absent_on_null);
                if n.unique {
                    r.text(" WITH UNIQUE KEYS");
                }
            }
            output(r, n.output.as_ref())?;
            r.text(")");
        }
        NodeRef::JsonArrayConstructor(n) => {
            require(
                !n.exprs.is_empty() || n.absent_on_null,
                "empty JSON array flags",
            )?;
            r.text("JSON_ARRAY(");
            for (i, a) in n.exprs.iter().enumerate() {
                if i > 0 {
                    r.text(", ");
                }
                match node_ref(a)? {
                    NodeRef::JsonValueExpr(n) => jsonvalue(r, n)?,
                    _ => return Err(unsupported("JSON array entry")),
                }
            }
            if !n.exprs.is_empty() {
                nulls(r, n.absent_on_null);
            }
            output(r, n.output.as_ref())?;
            r.text(")");
        }
        NodeRef::JsonArrayQueryConstructor(n) => {
            require(n.absent_on_null, "JSON query null flag")?;
            let query = needed(n.query.as_deref())?;
            require(
                matches!(node_ref(query)?, NodeRef::SelectStmt(_)),
                "JSON array query",
            )?;
            r.text("JSON_ARRAY(");
            r.node(query)?;
            format(r, n.format.as_ref())?;
            output(r, n.output.as_ref())?;
            r.text(")");
        }
        NodeRef::JsonParseExpr(n) => {
            require(n.output.is_none(), "JSON parse output")?;
            r.text("JSON(");
            jsonvalue(
                r,
                n.expr.as_deref().ok_or_else(|| unsupported("JSON input"))?,
            )?;
            if n.unique_keys {
                r.text(" WITH UNIQUE KEYS");
            }
            r.text(")");
        }
        NodeRef::JsonScalarExpr(n) => {
            require(n.output.is_none(), "JSON scalar output")?;
            r.text("JSON_SCALAR(");
            r.value(needed(n.expr.as_deref())?)?;
            r.text(")");
        }
        NodeRef::JsonSerializeExpr(n) => {
            r.text("JSON_SERIALIZE(");
            jsonvalue(
                r,
                n.expr.as_deref().ok_or_else(|| unsupported("JSON input"))?,
            )?;
            output(r, n.output.as_ref())?;
            r.text(")");
        }
        NodeRef::JsonFuncExpr(n) => jsonfunc(r, n)?,
        NodeRef::JsonBehavior(_) => return Err(unsupported("context-only JSON behavior")),
        NodeRef::JsonObjectAgg(n) => {
            let c = n
                .constructor
                .as_deref()
                .ok_or_else(|| unsupported("JSON aggregate constructor"))?;
            require(c.agg_order.is_empty(), "JSON object aggregate order")?;
            r.text("JSON_OBJECTAGG(");
            keyvalue(
                r,
                n.arg
                    .as_deref()
                    .ok_or_else(|| unsupported("JSON aggregate argument"))?,
            )?;
            nulls(r, n.absent_on_null);
            if n.unique {
                r.text(" WITH UNIQUE KEYS");
            }
            output(r, c.output.as_ref())?;
            r.text(")");
            aggregate_tail(r, c.agg_filter.as_deref(), c.over.as_deref())?;
        }
        NodeRef::JsonArrayAgg(n) => {
            let c = n
                .constructor
                .as_deref()
                .ok_or_else(|| unsupported("JSON aggregate constructor"))?;
            r.text("JSON_ARRAYAGG(");
            jsonvalue(
                r,
                n.arg
                    .as_deref()
                    .ok_or_else(|| unsupported("JSON aggregate argument"))?,
            )?;
            if !c.agg_order.is_empty() {
                r.text(" ORDER BY ");
                r.sorts(&c.agg_order)?;
            }
            nulls(r, n.absent_on_null);
            output(r, c.output.as_ref())?;
            r.text(")");
            aggregate_tail(r, c.agg_filter.as_deref(), c.over.as_deref())?;
        }
        // These are analyzed nodes or fragments with no standalone raw syntax.
        NodeRef::AIndices(_)
        | NodeRef::AStar(_)
        | NodeRef::JsonReturning(_)
        | NodeRef::JsonAggConstructor(_)
        | NodeRef::JsonExpr(_)
        | NodeRef::JsonConstructorExpr(_)
        | NodeRef::FuncExpr(_)
        | NodeRef::OpExpr(_)
        | NodeRef::DistinctExpr(_)
        | NodeRef::NullIfExpr(_)
        | NodeRef::ScalarArrayOpExpr(_)
        | NodeRef::ArrayExpr(_)
        | NodeRef::RowCompareExpr(_)
        | NodeRef::CaseTestExpr(_)
        | NodeRef::Param(_)
        | NodeRef::Var(_)
        | NodeRef::FieldSelect(_)
        | NodeRef::FieldStore(_)
        | NodeRef::SubscriptingRef(_)
        | NodeRef::SubPlan(_)
        | NodeRef::AlternativeSubPlan(_)
        | NodeRef::CollateExpr(_)
        | NodeRef::CoerceViaIo(_)
        | NodeRef::RelabelType(_)
        | NodeRef::ArrayCoerceExpr(_)
        | NodeRef::ConvertRowtypeExpr(_)
        | NodeRef::CoerceToDomain(_)
        | NodeRef::CoerceToDomainValue(_) => {
            return Err(unsupported("analyzed or context-only expression"))
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// These raw atoms have neither an exposed operator nor a leading sign. Keep
// grouping for every other shape, including negative constants and SQL-syntax
// function calls that can render as infix expressions.
fn atomic_operator_rhs(node: &Node) -> Result<bool> {
    use p::a_const::Val;
    Ok(match node_ref(node)? {
        NodeRef::AConst(constant) => match &constant.val {
            Some(Val::Ival(value)) => value.ival >= 0,
            Some(Val::Fval(value)) => !value.fval.starts_with(['-', '+']),
            Some(Val::Sval(_) | Val::Bsval(_) | Val::Boolval(_)) => true,
            None => constant.isnull,
        },
        NodeRef::ColumnRef(_) | NodeRef::ParamRef(_) => true,
        NodeRef::FuncCall(call) => call.funcformat == p::CoercionForm::CoerceExplicitCall as i32,
        _ => false,
    })
}

fn aexpr<'a>(r: &mut Render<'a>, n: &'a p::AExpr) -> Result<()> {
    use p::AExprKind::*;
    let kind = p::AExprKind::try_from(n.kind).map_err(|_| unsupported("expression kind"))?;
    let right = needed(n.rexpr.as_deref())?;
    if kind == AexprOp {
        if let Some(left) = &n.lexpr {
            r.expr(left)?;
            r.text(" ");
        }
        operator(r, &n.name, n.lexpr.is_none())?;
        r.text(" ");
        // Preserve precedence and protect signed/prefix operands from -- or /*.
        let grouped = n.lexpr.is_none() || !atomic_operator_rhs(right)?;
        if grouped {
            r.text("(");
        }
        r.value(right)?;
        if grouped {
            r.text(")");
        }
        return Ok(());
    }
    let left = needed(n.lexpr.as_deref())?;
    let name = match n.name.as_slice() {
        [name] => string(name)?,
        _ => "",
    };
    match kind {
        AexprOpAny | AexprOpAll => {
            r.expr(left)?;
            r.text(" ");
            operator(r, &n.name, false)?;
            r.text(if kind == AexprOpAny {
                " ANY ("
            } else {
                " ALL ("
            });
            r.value(right)?;
            r.text(")");
        }
        AexprDistinct | AexprNotDistinct => {
            require(name == "=", "distinct operator")?;
            r.expr(left)?;
            r.text(if kind == AexprDistinct {
                " IS DISTINCT FROM "
            } else {
                " IS NOT DISTINCT FROM "
            });
            r.expr(right)?;
        }
        AexprNullif => {
            require(name == "=", "NULLIF operator")?;
            r.text("NULLIF(");
            r.value(left)?;
            r.text(", ");
            r.value(right)?;
            r.text(")");
        }
        AexprIn => {
            require(name == "=" || name == "<>", "IN operator")?;
            let args = list(right)?;
            require(!args.is_empty(), "empty IN")?;
            r.expr(left)?;
            r.text(if name == "=" { " IN (" } else { " NOT IN (" });
            r.values(args, ", ")?;
            r.text(")");
        }
        AexprBetween | AexprNotBetween | AexprBetweenSym | AexprNotBetweenSym => {
            let keyword = match kind {
                AexprBetween => "BETWEEN",
                AexprNotBetween => "NOT BETWEEN",
                AexprBetweenSym => "BETWEEN SYMMETRIC",
                _ => "NOT BETWEEN SYMMETRIC",
            };
            require(name == keyword, "BETWEEN name")?;
            let [lower, upper] = list(right)? else {
                return Err(unsupported("BETWEEN bounds"));
            };
            r.expr(left)?;
            r.text(" ");
            r.text(keyword);
            r.text(" ");
            r.text("(");
            r.value(lower)?;
            r.text(")");
            r.text(" AND ");
            r.expr(upper)?;
        }
        AexprLike | AexprIlike => {
            let keyword = match (kind, name) {
                (AexprLike, "~~") => " LIKE ",
                (AexprLike, "!~~") => " NOT LIKE ",
                (AexprIlike, "~~*") => " ILIKE ",
                (AexprIlike, "!~~*") => " NOT ILIKE ",
                _ => return Err(unsupported("LIKE operator")),
            };
            r.expr(left)?;
            r.text(keyword);
            r.expr(right)?;
        }
        AexprSimilar => {
            require(name == "~" || name == "!~", "SIMILAR operator")?;
            let f = match node_ref(right)? {
                NodeRef::FuncCall(f) => f,
                _ => return Err(unsupported("SIMILAR escape function")),
            };
            require(
                call_name(&f.funcname, "similar_to_escape")
                    && (f.args.len() == 1 || f.args.len() == 2)
                    && plain_call(f),
                "SIMILAR shape",
            )?;
            r.expr(left)?;
            r.text(if name == "~" {
                " SIMILAR TO "
            } else {
                " NOT SIMILAR TO "
            });
            let (pattern, escape) = f
                .args
                .split_first()
                .ok_or_else(|| unsupported("SIMILAR pattern"))?;
            r.expr(pattern)?;
            if let [escape] = escape {
                r.text(" ESCAPE ");
                r.expr(escape)?;
            }
        }
        _ => return Err(unsupported("expression kind")),
    }
    Ok(())
}
fn plain_call(n: &p::FuncCall) -> bool {
    n.agg_order.is_empty()
        && n.agg_filter.is_none()
        && n.over.is_none()
        && !n.agg_within_group
        && !n.agg_star
        && !n.agg_distinct
        && !n.func_variadic
        && n.funcformat == p::CoercionForm::CoerceExplicitCall as i32
}
fn function<'a>(r: &mut Render<'a>, n: &'a p::FuncCall) -> Result<()> {
    if n.funcformat == p::CoercionForm::CoerceSqlSyntax as i32 {
        return sqlfunction(r, n);
    }
    require(
        n.funcformat == p::CoercionForm::CoerceExplicitCall as i32,
        "function format",
    )?;
    require(
        !n.agg_star
            || (n.args.is_empty()
                && !n.agg_distinct
                && !n.func_variadic
                && (n.agg_order.is_empty() || n.agg_within_group)),
        "star aggregate flags",
    )?;
    require(
        !n.func_variadic || (!n.args.is_empty() && !n.agg_distinct && !n.agg_within_group),
        "variadic flags",
    )?;
    require(
        !n.agg_within_group || (!n.agg_order.is_empty() && !n.agg_distinct && !n.func_variadic),
        "WITHIN GROUP flags",
    )?;
    require(
        !n.agg_distinct || !n.args.is_empty(),
        "DISTINCT argument list",
    )?;
    require(
        !n.args.is_empty() || n.agg_order.is_empty() || n.agg_within_group,
        "aggregate order without arguments",
    )?;
    r.names(&n.funcname)?;
    r.text("(");
    if n.agg_star {
        r.text("*");
    }
    if n.agg_distinct {
        r.text("DISTINCT ");
    }
    for (i, a) in n.args.iter().enumerate() {
        if i > 0 {
            r.text(", ");
        }
        if n.func_variadic && i + 1 == n.args.len() {
            r.text("VARIADIC ");
        }
        if let NodeRef::NamedArgExpr(arg) = node_ref(a)? {
            namedarg(r, arg)?;
        } else {
            r.value(a)?;
        }
    }
    if !n.agg_order.is_empty() && !n.agg_within_group {
        r.text(" ORDER BY ");
        r.sorts(&n.agg_order)?;
    }
    r.text(")");
    if n.agg_within_group {
        r.text(" WITHIN GROUP (ORDER BY ");
        r.sorts(&n.agg_order)?;
        r.text(")");
    }
    aggregate_tail(r, n.agg_filter.as_deref(), n.over.as_deref())
}
fn aggregate_tail<'a>(
    r: &mut Render<'a>,
    filter: Option<&'a Node>,
    over: Option<&'a p::WindowDef>,
) -> Result<()> {
    if let Some(a) = filter {
        r.text(" FILTER (WHERE ");
        r.value(a)?;
        r.text(")");
    }
    if let Some(w) = over {
        r.text(" OVER ");
        r.reference(w.to_ref());
    }
    Ok(())
}

fn sql_function_name(call: &p::FuncCall) -> Result<&str> {
    let [schema, name] = call.funcname.as_slice() else {
        return Err(unsupported("SQL function name"));
    };
    require(string(schema)? == "pg_catalog", "SQL function schema")?;
    string(name)
}

fn infix_sql_function(name: &str) -> bool {
    matches!(name, "timezone" | "is_normalized" | "overlaps")
}

fn sqlfunction<'a>(r: &mut Render<'a>, n: &'a p::FuncCall) -> Result<()> {
    require(
        n.agg_order.is_empty()
            && n.agg_filter.is_none()
            && n.over.is_none()
            && !n.agg_within_group
            && !n.agg_star
            && !n.agg_distinct
            && !n.func_variadic,
        "SQL function flags",
    )?;
    let name = sql_function_name(n)?;
    // FROM accepts the self-delimited forms directly as windowless functions.
    // The infix forms need grouping when emitted as expressions.
    let infix = infix_sql_function(name);
    if infix {
        r.text("(");
    }
    match (name, n.args.as_slice()) {
        ("system_user", []) => r.text("SYSTEM_USER"),
        ("pg_collation_for", [arg]) => {
            r.text("COLLATION FOR (");
            r.value(arg)?;
            r.text(")");
        }
        ("timezone", [arg]) => {
            r.expr(arg)?;
            r.text(" AT LOCAL");
        }
        ("timezone", [zone, input]) => {
            r.expr(input)?;
            r.text(" AT TIME ZONE ");
            r.expr(zone)?;
        }
        ("extract", [field, input]) => {
            r.text("EXTRACT(");
            if matches!(node_ref(field)?, NodeRef::ParamRef(_)) {
                r.value(field)?;
            } else {
                r.literal(const_string(field)?)?;
            }
            r.text(" FROM ");
            r.value(input)?;
            r.text(")");
        }
        ("is_normalized", [input, form @ ..]) if form.len() <= 1 => {
            r.expr(input)?;
            r.text(" IS ");
            if let [form] = form {
                r.text(normal_form(form)?);
                r.text(" ");
            }
            r.text("NORMALIZED");
        }
        ("normalize", [input, form @ ..]) if form.len() <= 1 => {
            r.text("NORMALIZE(");
            r.value(input)?;
            if let [form] = form {
                r.text(", ");
                r.text(normal_form(form)?);
            }
            r.text(")");
        }
        ("overlay", [input, replacement, start, length @ ..]) if length.len() <= 1 => {
            r.text("OVERLAY(");
            r.value(input)?;
            r.text(" PLACING ");
            r.value(replacement)?;
            r.text(" FROM ");
            r.value(start)?;
            if let [length] = length {
                r.text(" FOR ");
                r.value(length)?;
            }
            r.text(")");
        }
        ("position", [input, needle]) => {
            r.text("POSITION(");
            r.expr(needle)?;
            r.text(" IN ");
            r.expr(input)?;
            r.text(")");
        }
        ("substring", [input, start, length @ ..]) if length.len() <= 1 => {
            r.text("SUBSTRING(");
            r.value(input)?;
            r.text(" FROM ");
            r.value(start)?;
            if let [length] = length {
                r.text(" FOR ");
                r.value(length)?;
            }
            r.text(")");
        }
        ("btrim" | "ltrim" | "rtrim", args) if !args.is_empty() => {
            r.text(match name {
                "ltrim" => "TRIM(LEADING FROM ",
                "rtrim" => "TRIM(TRAILING FROM ",
                _ => "TRIM(BOTH FROM ",
            });
            r.values(args, ", ")?;
            r.text(")");
        }
        ("xmlexists", [path, input]) => {
            r.text("XMLEXISTS((");
            r.value(path)?;
            r.text(") PASSING ");
            r.value(input)?;
            r.text(")");
        }
        ("overlaps", [left_start, left_end, right_start, right_end]) => {
            r.text("(");
            r.value(left_start)?;
            r.text(", ");
            r.value(left_end)?;
            r.text(") OVERLAPS (");
            r.value(right_start)?;
            r.text(", ");
            r.value(right_end)?;
            r.text(")");
        }
        _ => return Err(unsupported("SQL syntax function")),
    }
    if infix {
        r.text(")");
    }
    Ok(())
}
fn normal_form(n: &Node) -> Result<&'static str> {
    match const_string(n)? {
        "NFC" => Ok("NFC"),
        "NFD" => Ok("NFD"),
        "NFKC" => Ok("NFKC"),
        "NFKD" => Ok("NFKD"),
        _ => Err(unsupported("normal form")),
    }
}
fn const_string(n: &Node) -> Result<&str> {
    match node_ref(n)? {
        NodeRef::AConst(p::AConst {
            isnull: false,
            val: Some(p::a_const::Val::Sval(s)),
            ..
        }) => Ok(&s.sval),
        _ => Err(unsupported("string constant")),
    }
}
fn sublink<'a>(r: &mut Render<'a>, n: &'a p::SubLink) -> Result<()> {
    use p::SubLinkType::*;
    require(n.xpr.is_none() && n.sub_link_id == 0, "analyzed sublink")?;
    let query = needed(n.subselect.as_deref())?;
    r.text("(");
    require(
        matches!(node_ref(query)?, NodeRef::SelectStmt(_)),
        "sublink query",
    )?;
    match p::SubLinkType::try_from(n.sub_link_type).map_err(|_| unsupported("sublink type"))? {
        ExistsSublink | ExprSublink | ArraySublink => {
            require(
                n.testexpr.is_none() && n.oper_name.is_empty(),
                "sublink fields",
            )?;
            r.text(match p::SubLinkType::try_from(n.sub_link_type) {
                Ok(ExistsSublink) => "EXISTS (",
                Ok(ArraySublink) => "ARRAY(",
                _ => "(",
            });
        }
        AnySublink | AllSublink | RowcompareSublink => {
            r.expr(needed(n.testexpr.as_deref())?)?;
            if n.oper_name.is_empty() {
                require(n.sub_link_type == AnySublink as i32, "IN sublink type")?;
                r.text(" IN (");
            } else {
                r.text(" ");
                operator(r, &n.oper_name, false)?;
                r.text(match p::SubLinkType::try_from(n.sub_link_type) {
                    Ok(AnySublink) => " ANY (",
                    Ok(AllSublink) => " ALL (",
                    _ => " (",
                });
            }
        }
        _ => return Err(unsupported("context-only sublink")),
    }
    r.node(query)?;
    r.text("))");
    Ok(())
}
fn sqlvalue<'a>(r: &mut Render<'a>, n: &'a p::SqlValueFunction) -> Result<()> {
    use p::SqlValueFunctionOp::*;
    require(n.xpr.is_none() && n.r#type == 0, "analyzed SQL value")?;
    let op = p::SqlValueFunctionOp::try_from(n.op).map_err(|_| unsupported("SQL value op"))?;
    let precision = matches!(
        op,
        SvfopCurrentTimeN | SvfopCurrentTimestampN | SvfopLocaltimeN | SvfopLocaltimestampN
    );
    require(
        if precision {
            n.typmod >= 0
        } else {
            n.typmod == -1
        },
        "SQL value precision",
    )?;
    r.text(match op {
        SvfopCurrentDate => "CURRENT_DATE",
        SvfopCurrentTime | SvfopCurrentTimeN => "CURRENT_TIME",
        SvfopCurrentTimestamp | SvfopCurrentTimestampN => "CURRENT_TIMESTAMP",
        SvfopLocaltime | SvfopLocaltimeN => "LOCALTIME",
        SvfopLocaltimestamp | SvfopLocaltimestampN => "LOCALTIMESTAMP",
        SvfopCurrentRole => "CURRENT_ROLE",
        SvfopCurrentUser => "CURRENT_USER",
        SvfopUser => "USER",
        SvfopSessionUser => "SESSION_USER",
        SvfopCurrentCatalog => "CURRENT_CATALOG",
        SvfopCurrentSchema => "CURRENT_SCHEMA",
        _ => return Err(unsupported("SQL value op")),
    });
    if precision {
        r.owned(format!("({})", n.typmod));
    }
    Ok(())
}
fn xmloption(r: &mut Render<'_>, option: i32) -> Result<()> {
    r.text(match p::XmlOptionType::try_from(option) {
        Ok(p::XmlOptionType::XmloptionDocument) => "DOCUMENT ",
        Ok(p::XmlOptionType::XmloptionContent) => "CONTENT ",
        _ => return Err(unsupported("XML option")),
    });
    Ok(())
}
fn xml<'a>(r: &mut Render<'a>, n: &'a p::XmlExpr) -> Result<()> {
    use p::XmlExprOp::*;
    require(
        n.xpr.is_none() && n.r#type == 0 && n.typmod == 0 && n.arg_names.is_empty() && !n.indent,
        "analyzed XML",
    )?;
    let op = p::XmlExprOp::try_from(n.op).map_err(|_| unsupported("XML op"))?;
    require(
        op == IsXmlparse || n.xmloption == p::XmlOptionType::XmloptionDocument as i32,
        "unused XML option",
    )?;
    require(
        matches!(op, IsXmlelement | IsXmlforest) || n.named_args.is_empty(),
        "XML named arguments",
    )?;
    require(
        matches!(op, IsXmlelement | IsXmlpi) || n.name.is_empty(),
        "XML name",
    )?;
    match op {
        IsXmlconcat => {
            require(!n.args.is_empty(), "XMLCONCAT arity")?;
            r.text("XMLCONCAT(");
            r.values(&n.args, ", ")?;
            r.text(")");
        }
        IsXmlelement | IsXmlforest => {
            if op == IsXmlelement {
                r.text("XMLELEMENT(NAME ");
                r.ident(&n.name)?;
                if !n.named_args.is_empty() {
                    r.text(", XMLATTRIBUTES(");
                }
            } else {
                require(
                    !n.named_args.is_empty() && n.args.is_empty(),
                    "XMLFOREST shape",
                )?;
                r.text("XMLFOREST(");
            }
            for (i, arg) in n.named_args.iter().enumerate() {
                require(
                    matches!(node_ref(arg)?, NodeRef::ResTarget(_)),
                    "XML attribute",
                )?;
                if i > 0 {
                    r.text(", ");
                }
                r.node(arg)?;
            }
            if op == IsXmlelement {
                if !n.named_args.is_empty() {
                    r.text(")");
                }
                if !n.args.is_empty() {
                    r.text(", ");
                    r.values(&n.args, ", ")?;
                }
            }
            r.text(")");
        }
        IsXmlparse => {
            let [input, preserve] = n.args.as_slice() else {
                return Err(unsupported("XMLPARSE arity"));
            };
            r.text("XMLPARSE(");
            xmloption(r, n.xmloption)?;
            r.value(input)?;
            let preserve = match node_ref(preserve)? {
                NodeRef::AConst(p::AConst {
                    isnull: false,
                    val: Some(p::a_const::Val::Boolval(b)),
                    ..
                }) => b.boolval,
                _ => return Err(unsupported("XML whitespace flag")),
            };
            r.text(if preserve {
                " PRESERVE WHITESPACE)"
            } else {
                " STRIP WHITESPACE)"
            });
        }
        IsXmlpi => {
            require(n.args.len() <= 1, "XMLPI arity")?;
            r.text("XMLPI(NAME ");
            r.ident(&n.name)?;
            if let Some(a) = n.args.first() {
                r.text(", ");
                r.value(a)?;
            }
            r.text(")");
        }
        IsXmlroot => {
            let [input, version, standalone] = n.args.as_slice() else {
                return Err(unsupported("XMLROOT arity"));
            };
            r.text("XMLROOT(");
            r.value(input)?;
            r.text(", VERSION ");
            if matches!(node_ref(version)?,NodeRef::AConst(a) if a.isnull&&a.val.is_none()) {
                r.text("NO VALUE");
            } else {
                r.value(version)?;
            }
            let flag = match node_ref(standalone)? {
                NodeRef::AConst(p::AConst {
                    isnull: false,
                    val: Some(p::a_const::Val::Ival(v)),
                    ..
                }) => v.ival,
                _ => return Err(unsupported("XML standalone flag")),
            };
            r.text(match flag {
                0 => ", STANDALONE YES",
                1 => ", STANDALONE NO",
                2 => ", STANDALONE NO VALUE",
                3 => "",
                _ => return Err(unsupported("XML standalone flag")),
            });
            r.text(")");
        }
        IsDocument => {
            let [input] = n.args.as_slice() else {
                return Err(unsupported("IS DOCUMENT arity"));
            };
            r.text("(");
            r.expr(input)?;
            r.text(" IS DOCUMENT)");
        }
        _ => return Err(unsupported("analyzed XML operation")),
    }
    Ok(())
}
fn format<'a>(r: &mut Render<'a>, f: Option<&'a p::JsonFormat>) -> Result<()> {
    let f = f.ok_or_else(|| unsupported("missing JSON format"))?;
    {
        match p::JsonFormatType::try_from(f.format_type) {
            Ok(p::JsonFormatType::JsFormatDefault) => {
                require(
                    f.encoding == p::JsonEncoding::JsEncDefault as i32,
                    "default JSON encoding",
                )?;
                return Ok(());
            }
            Ok(p::JsonFormatType::JsFormatJson) => r.text(" FORMAT JSON"),
            _ => return Err(unsupported("JSON format")),
        }
        r.text(match p::JsonEncoding::try_from(f.encoding) {
            Ok(p::JsonEncoding::JsEncDefault) => "",
            Ok(p::JsonEncoding::JsEncUtf8) => " ENCODING UTF8",
            Ok(p::JsonEncoding::JsEncUtf16) => " ENCODING UTF16",
            Ok(p::JsonEncoding::JsEncUtf32) => " ENCODING UTF32",
            _ => return Err(unsupported("JSON encoding")),
        });
    }
    Ok(())
}
fn output<'a>(r: &mut Render<'a>, o: Option<&'a p::JsonOutput>) -> Result<()> {
    if let Some(o) = o {
        let ret = o
            .returning
            .as_ref()
            .ok_or_else(|| unsupported("JSON returning"))?;
        require(ret.typid == 0 && ret.typmod == 0, "analyzed JSON output")?;
        r.text(" RETURNING ");
        r.reference(
            o.type_name
                .as_ref()
                .ok_or_else(|| unsupported("JSON output type"))?
                .to_ref(),
        );
        format(r, ret.format.as_ref())?;
    }
    Ok(())
}
fn nulls(r: &mut Render<'_>, absent: bool) {
    r.text(if absent {
        " ABSENT ON NULL"
    } else {
        " NULL ON NULL"
    });
}
fn behavior<'a>(r: &mut Render<'a>, n: &'a p::JsonBehavior) -> Result<()> {
    require(!n.coerce, "analyzed JSON behavior")?;
    if n.btype == p::JsonBehaviorType::JsonBehaviorDefault as i32 {
        r.text("DEFAULT ");
        r.value(needed(n.expr.as_deref())?)?;
        return Ok(());
    }
    require(n.expr.is_none(), "JSON behavior expression")?;
    r.text(match p::JsonBehaviorType::try_from(n.btype) {
        Ok(p::JsonBehaviorType::JsonBehaviorNull) => "NULL",
        Ok(p::JsonBehaviorType::JsonBehaviorError) => "ERROR",
        Ok(p::JsonBehaviorType::JsonBehaviorTrue) => "TRUE",
        Ok(p::JsonBehaviorType::JsonBehaviorFalse) => "FALSE",
        Ok(p::JsonBehaviorType::JsonBehaviorUnknown) => "UNKNOWN",
        Ok(p::JsonBehaviorType::JsonBehaviorEmptyArray) => "EMPTY ARRAY",
        Ok(p::JsonBehaviorType::JsonBehaviorEmptyObject) => "EMPTY OBJECT",
        _ => return Err(unsupported("JSON behavior")),
    });
    Ok(())
}
fn jsonfunc<'a>(r: &mut Render<'a>, n: &'a p::JsonFuncExpr) -> Result<()> {
    use p::JsonExprOp::*;
    require(n.column_name.is_empty(), "JSON column name")?;
    let op = p::JsonExprOp::try_from(n.op).map_err(|_| unsupported("JSON function op"))?;
    r.text(match op {
        JsonExistsOp => "JSON_EXISTS(",
        JsonQueryOp => "JSON_QUERY(",
        JsonValueOp => "JSON_VALUE(",
        _ => return Err(unsupported("JSON function op")),
    });
    jsonvalue(
        r,
        n.context_item
            .as_deref()
            .ok_or_else(|| unsupported("JSON context item"))?,
    )?;
    r.text(", ");
    r.value(needed(n.pathspec.as_deref())?)?;
    if !n.passing.is_empty() {
        r.text(" PASSING ");
        for (i, a) in n.passing.iter().enumerate() {
            if i > 0 {
                r.text(", ");
            }
            match node_ref(a)? {
                NodeRef::JsonArgument(n) => passing(r, n)?,
                _ => return Err(unsupported("JSON passing argument")),
            }
        }
    }
    if op == JsonExistsOp {
        require(
            n.output.is_none() && n.on_empty.is_none(),
            "JSON_EXISTS clauses",
        )?;
    } else {
        output(r, n.output.as_ref())?;
    }
    if op == JsonQueryOp {
        r.text(match p::JsonWrapper::try_from(n.wrapper) {
            Ok(p::JsonWrapper::JswUnspec) => "",
            Ok(p::JsonWrapper::JswNone) => " WITHOUT WRAPPER",
            Ok(p::JsonWrapper::JswConditional) => " WITH CONDITIONAL WRAPPER",
            Ok(p::JsonWrapper::JswUnconditional) => " WITH UNCONDITIONAL WRAPPER",
            _ => return Err(unsupported("JSON wrapper")),
        });
        r.text(match p::JsonQuotes::try_from(n.quotes) {
            Ok(p::JsonQuotes::JsQuotesUnspec) => "",
            Ok(p::JsonQuotes::JsQuotesKeep) => " KEEP QUOTES",
            Ok(p::JsonQuotes::JsQuotesOmit) => " OMIT QUOTES",
            _ => return Err(unsupported("JSON quotes")),
        });
    } else {
        require(
            n.wrapper == p::JsonWrapper::JswUnspec as i32
                && n.quotes == p::JsonQuotes::JsQuotesUnspec as i32,
            "JSON function wrapper/quotes",
        )?;
    }
    if let Some(b) = &n.on_empty {
        r.text(" ");
        behavior(r, b)?;
        r.text(" ON EMPTY");
    }
    if let Some(b) = &n.on_error {
        r.text(" ");
        behavior(r, b)?;
        r.text(" ON ERROR");
    }
    r.text(")");
    Ok(())
}

fn namedarg<'a>(r: &mut Render<'a>, n: &'a p::NamedArgExpr) -> Result<()> {
    require(
        n.xpr.is_none() && n.argnumber == -1,
        "analyzed named argument",
    )?;
    r.ident(&n.name)?;
    r.text(" => ");
    r.value(needed(n.arg.as_deref())?)?;

    Ok(())
}
fn casewhen<'a>(r: &mut Render<'a>, n: &'a p::CaseWhen) -> Result<()> {
    require(n.xpr.is_none(), "analyzed CASE arm")?;
    r.text("WHEN ");
    r.value(needed(n.expr.as_deref())?)?;
    r.text(" THEN ");
    r.value(needed(n.result.as_deref())?)?;

    Ok(())
}
fn jsonvalue<'a>(r: &mut Render<'a>, n: &'a p::JsonValueExpr) -> Result<()> {
    require(n.formatted_expr.is_none(), "analyzed JSON value")?;
    r.expr(needed(n.raw_expr.as_deref())?)?;
    format(r, n.format.as_ref())?;

    Ok(())
}
fn keyvalue<'a>(r: &mut Render<'a>, n: &'a p::JsonKeyValue) -> Result<()> {
    r.expr(needed(n.key.as_deref())?)?;
    r.text(" : ");
    jsonvalue(
        r,
        n.value
            .as_deref()
            .ok_or_else(|| unsupported("JSON value"))?,
    )?;

    Ok(())
}
fn passing<'a>(r: &mut Render<'a>, n: &'a p::JsonArgument) -> Result<()> {
    jsonvalue(
        r,
        n.val
            .as_deref()
            .ok_or_else(|| unsupported("JSON passing value"))?,
    )?;
    r.text(" AS ");
    r.ident(&n.name)?;

    Ok(())
}
