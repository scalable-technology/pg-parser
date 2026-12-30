//! Statements that name an existing object of any type: DROP, RENAME,
//! OWNER TO, SET SCHEMA, DEPENDS ON EXTENSION and ALTER EXTENSION ADD/DROP.
use super::{
    any_name_node, default_behavior, drop_behavior, list, numeric, object_type, object_with_args,
    qualified_name, relation_expr, require, required, role_id, role_spec, string, type_name,
    type_relation, Signature,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{self as p, Node, ObjectType as O};
use crate::NodeRef;

/// How a statement's `object` node names its object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A String: `name`.
    Name,
    /// A List of Strings: `any_name`.
    AnyName,
    /// A TypeName: `Typename`.
    Type,
    Function,
    Aggregate,
    Operator,
    /// A List of the access method then `any_name`: `name USING am`.
    UsingAm,
    /// A List of `any_name` then the object name: `name ON table`.
    OnTable,
    /// A List of two TypeNames: `(source AS target)`.
    Cast,
    /// A List of a TypeName and a language: `FOR type LANGUAGE name`.
    Transform,
    /// `NumericOnly`.
    LargeObject,
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::DropStmt(s) => drop(r, s)?,
        NodeRef::RenameStmt(s) => rename(r, s)?,
        NodeRef::AlterOwnerStmt(s) => owner(r, s)?,
        NodeRef::AlterObjectSchemaStmt(s) => set_schema(r, s)?,
        NodeRef::AlterObjectDependsStmt(s) => depends(r, s)?,
        NodeRef::AlterExtensionContentsStmt(s) => extension_contents(r, s)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// The SQL keywords that name an object type.
fn keyword(kind: O) -> Result<&'static str> {
    Ok(match kind {
        O::ObjectAccessMethod => "ACCESS METHOD",
        O::ObjectAggregate => "AGGREGATE",
        O::ObjectCast => "CAST",
        O::ObjectCollation => "COLLATION",
        O::ObjectConversion => "CONVERSION",
        O::ObjectDatabase => "DATABASE",
        O::ObjectDomain => "DOMAIN",
        O::ObjectEventTrigger => "EVENT TRIGGER",
        O::ObjectExtension => "EXTENSION",
        O::ObjectFdw => "FOREIGN DATA WRAPPER",
        O::ObjectForeignServer => "SERVER",
        O::ObjectForeignTable => "FOREIGN TABLE",
        O::ObjectFunction => "FUNCTION",
        O::ObjectIndex => "INDEX",
        O::ObjectLanguage => "LANGUAGE",
        O::ObjectLargeobject => "LARGE OBJECT",
        O::ObjectMatview => "MATERIALIZED VIEW",
        O::ObjectOpclass => "OPERATOR CLASS",
        O::ObjectOperator => "OPERATOR",
        O::ObjectOpfamily => "OPERATOR FAMILY",
        O::ObjectPolicy => "POLICY",
        O::ObjectProcedure => "PROCEDURE",
        O::ObjectPublication => "PUBLICATION",
        O::ObjectRole => "ROLE",
        O::ObjectRoutine => "ROUTINE",
        O::ObjectRule => "RULE",
        O::ObjectSchema => "SCHEMA",
        O::ObjectSequence => "SEQUENCE",
        O::ObjectSubscription => "SUBSCRIPTION",
        O::ObjectStatisticExt => "STATISTICS",
        O::ObjectTable => "TABLE",
        O::ObjectTablespace => "TABLESPACE",
        O::ObjectTransform => "TRANSFORM",
        O::ObjectTrigger => "TRIGGER",
        O::ObjectTsconfiguration => "TEXT SEARCH CONFIGURATION",
        O::ObjectTsdictionary => "TEXT SEARCH DICTIONARY",
        O::ObjectTsparser => "TEXT SEARCH PARSER",
        O::ObjectTstemplate => "TEXT SEARCH TEMPLATE",
        O::ObjectType => "TYPE",
        O::ObjectView => "VIEW",
        _ => return Err(unsupported("object type")),
    })
}

/// `object_type_any_name`: relations and schema-qualified objects.
fn is_any_name_type(kind: O) -> bool {
    matches!(
        kind,
        O::ObjectTable
            | O::ObjectSequence
            | O::ObjectView
            | O::ObjectMatview
            | O::ObjectIndex
            | O::ObjectForeignTable
            | O::ObjectCollation
            | O::ObjectConversion
            | O::ObjectStatisticExt
            | O::ObjectTsparser
            | O::ObjectTsdictionary
            | O::ObjectTstemplate
            | O::ObjectTsconfiguration
    )
}

/// `drop_type_name`: global or database-level objects named by `name`.
fn is_drop_name_type(kind: O) -> bool {
    matches!(
        kind,
        O::ObjectAccessMethod
            | O::ObjectEventTrigger
            | O::ObjectExtension
            | O::ObjectFdw
            | O::ObjectLanguage
            | O::ObjectPublication
            | O::ObjectSchema
            | O::ObjectForeignServer
    )
}

fn signature(kind: O) -> Option<Shape> {
    match kind {
        O::ObjectFunction | O::ObjectProcedure | O::ObjectRoutine => Some(Shape::Function),
        O::ObjectAggregate => Some(Shape::Aggregate),
        O::ObjectOperator => Some(Shape::Operator),
        _ => None,
    }
}

fn with_args<'a>(r: &mut Render<'a>, node: &'a Node, kind: Signature) -> Result<()> {
    let NodeRef::ObjectWithArgs(object) = node_ref(node)? else {
        return Err(unsupported("expected object signature"));
    };
    object_with_args(r, object, kind)
}

/// Render an object name of the given shape.
fn target<'a>(r: &mut Render<'a>, shape: Shape, node: &'a Node) -> Result<()> {
    match shape {
        Shape::Name => r.ident(string(node)?)?,
        Shape::AnyName => any_name_node(r, node)?,
        Shape::Type => {
            let NodeRef::TypeName(ty) = node_ref(node)? else {
                return Err(unsupported("expected type name"));
            };
            type_name(r, ty)?;
        }
        Shape::Function => with_args(r, node, Signature::Function)?,
        Shape::Aggregate => with_args(r, node, Signature::Aggregate)?,
        Shape::Operator => with_args(r, node, Signature::Operator)?,
        Shape::UsingAm => {
            let [method, names @ ..] = list(node)? else {
                return Err(unsupported("operator class name"));
            };
            r.names(names)?;
            r.text(" USING ");
            r.ident(string(method)?)?;
        }
        Shape::OnTable => {
            let items = list(node)?;
            let (name, table) = items
                .split_last()
                .ok_or_else(|| unsupported("object on table"))?;
            r.ident(string(name)?)?;
            r.text(" ON ");
            r.names(table)?;
        }
        Shape::Cast => {
            let [source, target] = list(node)? else {
                return Err(unsupported("cast signature"));
            };
            let (NodeRef::TypeName(source), NodeRef::TypeName(target)) =
                (node_ref(source)?, node_ref(target)?)
            else {
                return Err(unsupported("cast signature"));
            };
            r.text("(");
            type_name(r, source)?;
            r.text(" AS ");
            type_name(r, target)?;
            r.text(")");
        }
        Shape::Transform => {
            let [ty, language] = list(node)? else {
                return Err(unsupported("transform signature"));
            };
            let NodeRef::TypeName(ty) = node_ref(ty)? else {
                return Err(unsupported("transform signature"));
            };
            r.text("FOR ");
            type_name(r, ty)?;
            r.text(" LANGUAGE ");
            r.ident(string(language)?)?;
        }
        Shape::LargeObject => numeric(r, node)?,
    }
    Ok(())
}

fn drop<'a>(r: &mut Render<'a>, s: &'a p::DropStmt) -> Result<()> {
    let p::DropStmt {
        objects,
        remove_type,
        behavior,
        missing_ok,
        concurrent,
    } = s;
    let kind = object_type(*remove_type)?;
    // (shape, whether the grammar takes exactly one object)
    let (shape, single) = if is_any_name_type(kind) {
        (Shape::AnyName, false)
    } else if is_drop_name_type(kind) {
        (Shape::Name, false)
    } else if let Some(shape) = signature(kind) {
        (shape, false)
    } else {
        match kind {
            O::ObjectType | O::ObjectDomain => (Shape::Type, false),
            O::ObjectPolicy | O::ObjectRule | O::ObjectTrigger => (Shape::OnTable, true),
            O::ObjectOpclass | O::ObjectOpfamily => (Shape::UsingAm, true),
            O::ObjectCast => (Shape::Cast, true),
            O::ObjectTransform => (Shape::Transform, true),
            _ => return Err(unsupported("DROP object type")),
        }
    };
    require(
        !objects.is_empty() && (!single || objects.len() == 1),
        "DROP object count",
    )?;
    require(!concurrent || kind == O::ObjectIndex, "DROP CONCURRENTLY")?;
    if shape == Shape::OnTable {
        // `name ON any_name`: at least the table and the object name.
        require(list(&objects[0])?.len() >= 2, "object on table")?;
    }
    r.text("DROP ");
    r.text(keyword(kind)?);
    if *concurrent {
        r.text(" CONCURRENTLY");
    }
    if *missing_ok {
        r.text(" IF EXISTS");
    }
    r.text(" ");
    for (i, object) in objects.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        target(r, shape, object)?;
    }
    drop_behavior(r, *behavior)
}

/// The keywords that open ALTER on a relation kind.
fn relation_keyword(kind: O) -> Result<&'static str> {
    match kind {
        O::ObjectTable
        | O::ObjectSequence
        | O::ObjectView
        | O::ObjectMatview
        | O::ObjectIndex
        | O::ObjectForeignTable => keyword(kind),
        _ => Err(unsupported("relation type")),
    }
}

/// `relation_expr` for tables and foreign tables, else `qualified_name`.
fn relation<'a>(r: &mut Render<'a>, kind: O, v: &'a p::RangeVar) -> Result<()> {
    if matches!(kind, O::ObjectTable | O::ObjectForeignTable) {
        relation_expr(r, v)
    } else {
        qualified_name(r, v)
    }
}

/// `ALTER <kind> [IF EXISTS] relation`.
fn alter_relation<'a>(
    r: &mut Render<'a>,
    kind: O,
    v: &'a p::RangeVar,
    missing_ok: bool,
) -> Result<()> {
    r.text("ALTER ");
    r.text(relation_keyword(kind)?);
    if missing_ok {
        r.text(" IF EXISTS");
    }
    r.text(" ");
    relation(r, kind, v)
}

/// `RENAME` objects named by the `object` node, and their shapes.
fn rename_object_shape(kind: O) -> Option<Shape> {
    match kind {
        O::ObjectCollation
        | O::ObjectConversion
        | O::ObjectDomain
        | O::ObjectStatisticExt
        | O::ObjectTsparser
        | O::ObjectTsdictionary
        | O::ObjectTstemplate
        | O::ObjectTsconfiguration
        | O::ObjectType => Some(Shape::AnyName),
        O::ObjectFdw
        | O::ObjectLanguage
        | O::ObjectPublication
        | O::ObjectForeignServer
        | O::ObjectSubscription
        | O::ObjectEventTrigger => Some(Shape::Name),
        O::ObjectOpclass | O::ObjectOpfamily => Some(Shape::UsingAm),
        // gram.y's RenameStmt has no ALTER OPERATOR ... RENAME TO.
        O::ObjectFunction | O::ObjectProcedure | O::ObjectRoutine | O::ObjectAggregate => {
            signature(kind)
        }
        _ => None,
    }
}

fn rename<'a>(r: &mut Render<'a>, s: &'a p::RenameStmt) -> Result<()> {
    let p::RenameStmt {
        rename_type,
        relation_type,
        relation,
        object,
        subname,
        newname,
        behavior,
        missing_ok,
    } = s;
    let kind = object_type(*rename_type)?;
    let relation_kind = object_type(*relation_type)?;
    // relationType is set only for columns and attributes; the makeNode
    // default is the first ObjectType, OBJECT_ACCESS_METHOD.
    if !matches!(kind, O::ObjectColumn | O::ObjectAttribute) {
        require(
            relation_kind == O::ObjectAccessMethod,
            "rename relation type",
        )?;
    }
    if kind != O::ObjectAttribute {
        default_behavior(*behavior)?;
    }
    if let Some(shape) = rename_object_shape(kind) {
        require(
            relation.is_none() && !missing_ok && subname.is_empty(),
            "rename fields",
        )?;
        r.text("ALTER ");
        r.text(keyword(kind)?);
        r.text(" ");
        target(r, shape, required(object, "renamed object")?)?;
        r.text(" RENAME TO ");
        r.ident(newname)?;
        return Ok(());
    }
    match kind {
        O::ObjectDomconstraint => {
            require(relation.is_none() && !missing_ok, "rename fields")?;
            r.text("ALTER DOMAIN ");
            any_name_node(r, required(object, "renamed domain")?)?;
            r.text(" RENAME CONSTRAINT ");
            r.ident(subname)?;
            return renamed_to(r, newname);
        }
        O::ObjectDatabase | O::ObjectRole | O::ObjectSchema | O::ObjectTablespace => {
            require(
                relation.is_none() && object.is_none() && !missing_ok,
                "rename fields",
            )?;
            r.text("ALTER ");
            r.text(keyword(kind)?);
            r.text(" ");
            if kind == O::ObjectRole {
                role_id(r, subname)?;
                r.text(" RENAME TO ");
                return role_id(r, newname);
            }
            r.ident(subname)?;
        }
        O::ObjectTable
        | O::ObjectSequence
        | O::ObjectView
        | O::ObjectMatview
        | O::ObjectIndex
        | O::ObjectForeignTable => {
            require(object.is_none() && subname.is_empty(), "rename fields")?;
            alter_relation(
                r,
                kind,
                required(relation, "renamed relation")?,
                *missing_ok,
            )?;
        }
        O::ObjectColumn => {
            require(object.is_none(), "rename fields")?;
            require(
                matches!(
                    relation_kind,
                    O::ObjectTable | O::ObjectView | O::ObjectMatview | O::ObjectForeignTable
                ),
                "rename column relation type",
            )?;
            alter_relation(
                r,
                relation_kind,
                required(relation, "renamed column's relation")?,
                *missing_ok,
            )?;
            r.text(" RENAME COLUMN ");
            r.ident(subname)?;
            return renamed_to(r, newname);
        }
        O::ObjectTabconstraint => {
            require(object.is_none(), "rename fields")?;
            alter_relation(
                r,
                O::ObjectTable,
                required(relation, "renamed constraint's table")?,
                *missing_ok,
            )?;
            r.text(" RENAME CONSTRAINT ");
            r.ident(subname)?;
            return renamed_to(r, newname);
        }
        O::ObjectPolicy | O::ObjectRule | O::ObjectTrigger => {
            require(
                object.is_none() && (!missing_ok || kind == O::ObjectPolicy),
                "rename fields",
            )?;
            r.text("ALTER ");
            r.text(keyword(kind)?);
            if *missing_ok {
                r.text(" IF EXISTS");
            }
            r.text(" ");
            r.ident(subname)?;
            r.text(" ON ");
            qualified_name(r, required(relation, "renamed object's table")?)?;
        }
        O::ObjectAttribute => {
            require(
                object.is_none() && !missing_ok && relation_kind == O::ObjectType,
                "rename fields",
            )?;
            r.text("ALTER TYPE ");
            type_relation(r, required(relation, "renamed attribute's type")?)?;
            r.text(" RENAME ATTRIBUTE ");
            r.ident(subname)?;
            r.text(" TO ");
            r.ident(newname)?;
            return drop_behavior(r, *behavior);
        }
        _ => return Err(unsupported("RENAME object type")),
    }
    r.text(" RENAME TO ");
    r.ident(newname)
}

fn renamed_to(r: &mut Render<'_>, newname: &str) -> Result<()> {
    r.text(" TO ");
    r.ident(newname)
}

fn owner<'a>(r: &mut Render<'a>, s: &'a p::AlterOwnerStmt) -> Result<()> {
    let p::AlterOwnerStmt {
        object_type: kind,
        relation,
        object,
        newowner,
    } = s;
    let kind = object_type(*kind)?;
    let shape = match kind {
        O::ObjectCollation
        | O::ObjectConversion
        | O::ObjectDomain
        | O::ObjectType
        | O::ObjectStatisticExt
        | O::ObjectTsdictionary
        | O::ObjectTsconfiguration => Shape::AnyName,
        O::ObjectDatabase
        | O::ObjectLanguage
        | O::ObjectSchema
        | O::ObjectTablespace
        | O::ObjectFdw
        | O::ObjectForeignServer
        | O::ObjectEventTrigger
        | O::ObjectPublication
        | O::ObjectSubscription => Shape::Name,
        O::ObjectOpclass | O::ObjectOpfamily => Shape::UsingAm,
        O::ObjectLargeobject => Shape::LargeObject,
        _ => signature(kind).ok_or_else(|| unsupported("OWNER TO object type"))?,
    };
    require(relation.is_none(), "OWNER TO relation")?;
    r.text("ALTER ");
    r.text(keyword(kind)?);
    r.text(" ");
    target(r, shape, required(object, "owned object")?)?;
    r.text(" OWNER TO ");
    role_spec(r, required(newowner, "new owner")?)
}

fn set_schema<'a>(r: &mut Render<'a>, s: &'a p::AlterObjectSchemaStmt) -> Result<()> {
    let p::AlterObjectSchemaStmt {
        object_type: kind,
        relation,
        object,
        newschema,
        missing_ok,
    } = s;
    let kind = object_type(*kind)?;
    let shape = match kind {
        O::ObjectCollation
        | O::ObjectConversion
        | O::ObjectDomain
        | O::ObjectStatisticExt
        | O::ObjectTsparser
        | O::ObjectTsdictionary
        | O::ObjectTstemplate
        | O::ObjectTsconfiguration
        | O::ObjectType => Some(Shape::AnyName),
        O::ObjectExtension => Some(Shape::Name),
        O::ObjectOpclass | O::ObjectOpfamily => Some(Shape::UsingAm),
        O::ObjectTable
        | O::ObjectSequence
        | O::ObjectView
        | O::ObjectMatview
        | O::ObjectForeignTable => None,
        _ => Some(signature(kind).ok_or_else(|| unsupported("SET SCHEMA object type"))?),
    };
    if let Some(shape) = shape {
        require(relation.is_none() && !missing_ok, "SET SCHEMA fields")?;
        r.text("ALTER ");
        r.text(keyword(kind)?);
        r.text(" ");
        target(r, shape, required(object, "moved object")?)?;
    } else {
        require(object.is_none(), "SET SCHEMA fields")?;
        alter_relation(r, kind, required(relation, "moved relation")?, *missing_ok)?;
    }
    r.text(" SET SCHEMA ");
    r.ident(newschema)
}

fn depends<'a>(r: &mut Render<'a>, s: &'a p::AlterObjectDependsStmt) -> Result<()> {
    let p::AlterObjectDependsStmt {
        object_type: kind,
        relation,
        object,
        extname,
        remove,
    } = s;
    let kind = object_type(*kind)?;
    r.text("ALTER ");
    r.text(keyword(kind)?);
    r.text(" ");
    match kind {
        O::ObjectFunction | O::ObjectProcedure | O::ObjectRoutine => {
            require(relation.is_none(), "DEPENDS ON relation")?;
            target(r, Shape::Function, required(object, "dependent object")?)?;
        }
        O::ObjectTrigger => {
            let [name] = list(required(object, "dependent trigger")?)? else {
                return Err(unsupported("dependent trigger"));
            };
            r.ident(string(name)?)?;
            r.text(" ON ");
            qualified_name(r, required(relation, "trigger's table")?)?;
        }
        O::ObjectMatview | O::ObjectIndex => {
            require(object.is_none(), "DEPENDS ON object")?;
            qualified_name(r, required(relation, "dependent relation")?)?;
        }
        _ => return Err(unsupported("DEPENDS ON object type")),
    }
    r.text(if *remove {
        " NO DEPENDS ON EXTENSION "
    } else {
        " DEPENDS ON EXTENSION "
    });
    r.ident(&required(extname, "extension name")?.sval)
}

fn extension_contents<'a>(r: &mut Render<'a>, s: &'a p::AlterExtensionContentsStmt) -> Result<()> {
    let p::AlterExtensionContentsStmt {
        extname,
        action,
        objtype,
        object,
    } = s;
    let kind = object_type(*objtype)?;
    let shape = if is_any_name_type(kind) {
        Shape::AnyName
    } else if is_drop_name_type(kind)
        || matches!(
            kind,
            O::ObjectDatabase | O::ObjectRole | O::ObjectSubscription | O::ObjectTablespace
        )
    {
        Shape::Name
    } else if let Some(shape) = signature(kind) {
        shape
    } else {
        match kind {
            O::ObjectCast => Shape::Cast,
            O::ObjectDomain | O::ObjectType => Shape::Type,
            O::ObjectOpclass | O::ObjectOpfamily => Shape::UsingAm,
            O::ObjectTransform => Shape::Transform,
            _ => return Err(unsupported("ALTER EXTENSION object type")),
        }
    };
    r.text("ALTER EXTENSION ");
    r.ident(extname)?;
    r.text(match action {
        1 => " ADD ",
        -1 => " DROP ",
        _ => return Err(unsupported("ALTER EXTENSION action")),
    });
    r.text(keyword(kind)?);
    r.text(" ");
    target(r, shape, required(object, "extension member")?)
}
