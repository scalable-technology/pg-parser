use super::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{a_const, Node, TypeName};
use crate::NodeRef;

// PostgreSQL's INTERVAL_MASK(field), using the datetime.h field numbers.
const MONTH: i32 = 1 << 1;
const YEAR: i32 = 1 << 2;
const DAY: i32 = 1 << 3;
const HOUR: i32 = 1 << 10;
const MINUTE: i32 = 1 << 11;
const SECOND: i32 = 1 << 12;
const FULL_RANGE: i32 = 0x7fff;
const INTERVAL_FIELDS: &[(i32, &str)] = &[
    (YEAR, " YEAR"),
    (MONTH, " MONTH"),
    (DAY, " DAY"),
    (HOUR, " HOUR"),
    (MINUTE, " MINUTE"),
    (SECOND, " SECOND"),
    (YEAR | MONTH, " YEAR TO MONTH"),
    (DAY | HOUR, " DAY TO HOUR"),
    (DAY | HOUR | MINUTE, " DAY TO MINUTE"),
    (DAY | HOUR | MINUTE | SECOND, " DAY TO SECOND"),
    (HOUR | MINUTE, " HOUR TO MINUTE"),
    (HOUR | MINUTE | SECOND, " HOUR TO SECOND"),
    (MINUTE | SECOND, " MINUTE TO SECOND"),
];

fn catalog_type(names: &[Node]) -> Option<&str> {
    let [schema, name] = names else {
        return None;
    };
    match (node_ref(schema).ok()?, node_ref(name).ok()?) {
        (NodeRef::String(schema), NodeRef::String(name)) if schema.sval == "pg_catalog" => {
            Some(&name.sval)
        }
        _ => None,
    }
}

fn nonnegative_int_modifier(node: &Node) -> Option<i32> {
    let NodeRef::AConst(value) = node_ref(node).ok()? else {
        return None;
    };
    match (value.isnull, value.val.as_ref()) {
        (false, Some(a_const::Val::Ival(value))) if value.ival >= 0 => Some(value.ival),
        _ => None,
    }
}

/// INTERVAL typmods as their SQL fields and precision, or None when no
/// INTERVAL spelling produces them.
fn interval_spec(mods: &[Node]) -> Option<(&'static str, Option<i32>)> {
    let (range, precision) = match mods {
        [] => return Some(("", None)),
        [range] => (nonnegative_int_modifier(range)?, None),
        [range, precision] => (
            nonnegative_int_modifier(range)?,
            Some(nonnegative_int_modifier(precision)?),
        ),
        _ => return None,
    };
    if range == FULL_RANGE {
        return precision.map(|precision| ("", Some(precision)));
    }
    let (_, fields) = INTERVAL_FIELDS.iter().find(|(mask, _)| *mask == range)?;
    if precision.is_some() && range & SECOND == 0 {
        return None;
    }
    Some((fields, precision))
}

fn interval(r: &mut Render<'_>, mods: &[Node]) -> bool {
    let Some((fields, precision)) = interval_spec(mods) else {
        return false;
    };
    r.text("INTERVAL");
    r.text(fields);
    if let Some(precision) = precision {
        r.owned(format!("({precision})"));
    }
    true
}

fn is_bare_star(node: &Node) -> bool {
    matches!(
        node_ref(node),
        Ok(NodeRef::ColumnRef(col))
            if matches!(
                col.fields.as_slice(),
                [only] if matches!(node_ref(only), Ok(NodeRef::AStar(_)))
            )
    )
}

fn modifiers<'a>(r: &mut Render<'a>, mods: &'a [Node]) -> Result<()> {
    if !mods.is_empty() {
        if mods.iter().any(is_bare_star) {
            return Err(unsupported("bare star in type modifier"));
        }
        r.text("(");
        r.values(mods, ", ")?;
        r.text(")");
    }
    Ok(())
}

pub(super) fn render<'a>(r: &mut Render<'a>, ty: &'a TypeName) -> Result<()> {
    let TypeName {
        names,
        type_oid,
        setof,
        pct_type,
        typmods,
        typemod,
        array_bounds,
        location: _,
    } = ty;
    if *type_oid != 0 || *typemod != -1 {
        return Err(unsupported("analyzed type name"));
    }
    if *setof {
        r.text("SETOF ");
    }
    if *pct_type {
        if names.len() < 2 || !typmods.is_empty() || !array_bounds.is_empty() {
            return Err(unsupported("invalid %TYPE name"));
        }
        r.names(names)?;
        r.text("%TYPE");
        return Ok(());
    }
    match catalog_type(names) {
        Some("interval") if interval(r, typmods) => {}
        Some("int2") if typmods.is_empty() => r.text("SMALLINT"),
        Some("int4") if typmods.is_empty() => r.text("INT"),
        Some("int8") if typmods.is_empty() => r.text("BIGINT"),
        Some("float4") if typmods.is_empty() => r.text("REAL"),
        Some("float8") if typmods.is_empty() => r.text("DOUBLE PRECISION"),
        Some("bool") if typmods.is_empty() => r.text("BOOLEAN"),
        Some("json") if typmods.is_empty() => r.text("JSON"),
        Some("numeric") => {
            r.text("NUMERIC");
            modifiers(r, typmods)?;
        }
        Some(kind @ ("time" | "timetz" | "timestamp" | "timestamptz"))
            if typmods.is_empty()
                || matches!(typmods.as_slice(), [n] if nonnegative_int_modifier(n).is_some()) =>
        {
            r.text(if matches!(kind, "timestamp" | "timestamptz") {
                "TIMESTAMP"
            } else {
                "TIME"
            });
            modifiers(r, typmods)?;
            if matches!(kind, "timestamptz" | "timetz") {
                r.text(" WITH TIME ZONE");
            }
        }
        _ => {
            r.names(names)?;
            modifiers(r, typmods)?;
        }
    }
    for bound in array_bounds {
        match node_ref(bound)? {
            NodeRef::Integer(bound) if bound.ival == -1 => r.text("[]"),
            NodeRef::Integer(bound) if bound.ival >= 0 => {
                r.owned(format!("[{}]", bound.ival));
            }
            _ => return Err(unsupported("invalid array bound")),
        }
    }
    Ok(())
}

/// Render AexprConst's typed string literal, such as `DATE 'x'`, a raw
/// TypeCast. Only the prefix spelling is accepted where AexprConst is.
pub(super) fn literal<'a>(r: &mut Render<'a>, ty: &'a TypeName, value: &str) -> Result<()> {
    if ty.setof || ty.pct_type || !ty.array_bounds.is_empty() {
        return Err(unsupported("typed literal type"));
    }
    if ty.type_oid == 0 && ty.typemod == -1 && catalog_type(&ty.names) == Some("interval") {
        // ConstInterval puts the fields after the string: INTERVAL 'x' DAY.
        if let Some((fields, precision)) = interval_spec(&ty.typmods) {
            r.text("INTERVAL");
            if fields.is_empty() {
                if let Some(precision) = precision {
                    r.owned(format!("({precision})"));
                }
            }
            r.text(" ");
            r.literal(value)?;
            if !fields.is_empty() {
                r.text(fields);
                if let Some(precision) = precision {
                    r.owned(format!("({precision})"));
                }
            }
            return Ok(());
        }
    }
    // Every other spelling from render is a ConstTypename, or a func_name
    // with optional modifiers, and both may precede the string.
    render(r, ty)?;
    r.text(" ");
    r.literal(value)
}
