//! Raw PG17 schema, table, index, view, type, domain, sequence, extension,
//! tablespace, collation and text-search DDL, plus the generic DROP, RENAME,
//! OWNER TO, SET SCHEMA and DEPENDS ON EXTENSION statements.
//!
//! Helper nodes (column definitions, constraints, options, signatures) are
//! written inline by their parent statement, so no helper is reachable from
//! another statement's dispatch. Every expression, type name and nested
//! statement is queued on the heap work stack, never rendered recursively.
mod object;
mod schema;
mod table;

use super::{ident::operator, node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{self as p, Node};
use crate::NodeRef;

/// Whether `node` is a statement this module renders.
pub(super) fn is_supported_stmt(node: NodeRef<'_>) -> bool {
    match node {
        NodeRef::DefineStmt(define) => schema::is_define_kind(define.kind),
        NodeRef::DropStmt(_)
        | NodeRef::RenameStmt(_)
        | NodeRef::AlterOwnerStmt(_)
        | NodeRef::AlterObjectSchemaStmt(_)
        | NodeRef::AlterObjectDependsStmt(_)
        | NodeRef::AlterExtensionContentsStmt(_)
        | NodeRef::CreateStmt(_)
        | NodeRef::CreateForeignTableStmt(_)
        | NodeRef::AlterTableStmt(_)
        | NodeRef::AlterTableMoveAllStmt(_)
        | NodeRef::IndexStmt(_)
        | NodeRef::ViewStmt(_)
        | NodeRef::CreateTableAsStmt(_)
        | NodeRef::RefreshMatViewStmt(_)
        | NodeRef::CreateSchemaStmt(_)
        | NodeRef::CreateSeqStmt(_)
        | NodeRef::AlterSeqStmt(_)
        | NodeRef::CompositeTypeStmt(_)
        | NodeRef::CreateEnumStmt(_)
        | NodeRef::AlterEnumStmt(_)
        | NodeRef::CreateRangeStmt(_)
        | NodeRef::CreateDomainStmt(_)
        | NodeRef::AlterDomainStmt(_)
        | NodeRef::AlterTsdictionaryStmt(_)
        | NodeRef::AlterTsconfigurationStmt(_)
        | NodeRef::AlterCollationStmt(_)
        | NodeRef::CreateExtensionStmt(_)
        | NodeRef::AlterExtensionStmt(_)
        | NodeRef::CreateTableSpaceStmt(_)
        | NodeRef::AlterTableSpaceOptionsStmt(_)
        | NodeRef::DropTableSpaceStmt(_)
        | NodeRef::CreateAmStmt(_)
        | NodeRef::CreateConversionStmt(_) => true,
        _ => false,
    }
}

/// Render one statement of this module, or return false for another kind.
pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    if !is_supported_stmt(node) {
        return Ok(false);
    }
    if !(object::render(r, node)? || table::render(r, node)? || schema::render(r, node)?) {
        return Err(unsupported("DDL statement kind"));
    }
    Ok(true)
}

fn required<'a, T>(value: &'a Option<T>, what: &'static str) -> Result<&'a T> {
    value.as_ref().ok_or_else(|| unsupported(what))
}

fn require(condition: bool, what: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(unsupported(what))
    }
}

fn string(node: &Node) -> Result<&str> {
    match node_ref(node)? {
        NodeRef::String(s) => Ok(&s.sval),
        _ => Err(unsupported("expected name")),
    }
}

fn list(node: &Node) -> Result<&[Node]> {
    match node_ref(node)? {
        NodeRef::List(l) => Ok(&l.items),
        _ => Err(unsupported("expected list")),
    }
}

fn object_type(value: i32) -> Result<p::ObjectType> {
    p::ObjectType::try_from(value).map_err(|_| unsupported("object type"))
}

/// `name_list` or `columnList`: identifiers separated by commas.
fn name_list(r: &mut Render<'_>, nodes: &[Node]) -> Result<()> {
    require(!nodes.is_empty(), "empty name list")?;
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        r.ident(string(node)?)?;
    }
    Ok(())
}

/// `'(' columnList ')'`.
fn column_list(r: &mut Render<'_>, nodes: &[Node]) -> Result<()> {
    r.text("(");
    name_list(r, nodes)?;
    r.text(")");
    Ok(())
}

/// `any_name`, a dotted name list held as a List node.
fn any_name_node(r: &mut Render<'_>, node: &Node) -> Result<()> {
    r.names(list(node)?)
}

/// `any_name_list`: comma-separated List nodes of names.
fn any_name_list(r: &mut Render<'_>, nodes: &[Node]) -> Result<()> {
    require(!nodes.is_empty(), "empty name list")?;
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        any_name_node(r, node)?;
    }
    Ok(())
}

/// The dotted name of a raw RangeVar: `[catalog.]schema.]relation`.
fn relation_name(r: &mut Render<'_>, v: &p::RangeVar) -> Result<()> {
    let p::RangeVar {
        catalogname,
        schemaname,
        relname,
        inh: _,
        relpersistence: _,
        alias,
        location: _,
    } = v;
    require(
        alias.is_none() && (catalogname.is_empty() || !schemaname.is_empty()),
        "relation name shape",
    )?;
    if !catalogname.is_empty() {
        r.ident(catalogname)?;
        r.text(".");
    }
    if !schemaname.is_empty() {
        r.ident(schemaname)?;
        r.text(".");
    }
    r.ident(relname)
}

/// `qualified_name`, with the persistence a statement allows.
fn qualified_name_with(r: &mut Render<'_>, v: &p::RangeVar, persistence: &[&str]) -> Result<()> {
    require(v.inh, "qualified name inheritance")?;
    require(
        persistence.contains(&v.relpersistence.as_str()),
        "relation persistence",
    )?;
    relation_name(r, v)
}

/// `qualified_name` of a permanent relation.
fn qualified_name(r: &mut Render<'_>, v: &p::RangeVar) -> Result<()> {
    qualified_name_with(r, v, &["p"])
}

/// A RangeVar built by makeRangeVarFromAnyName for a composite type, which
/// is a makeNode RangeVar with inheritance off.
fn type_relation(r: &mut Render<'_>, v: &p::RangeVar) -> Result<()> {
    require(!v.inh && v.relpersistence == "p", "type relation flags")?;
    relation_name(r, v)
}

/// `relation_expr`: a permanent relation, `ONLY` when inheritance is off.
fn relation_expr(r: &mut Render<'_>, v: &p::RangeVar) -> Result<()> {
    require(v.relpersistence == "p", "relation persistence")?;
    if !v.inh {
        r.text("ONLY ");
    }
    relation_name(r, v)
}

/// The OptTemp / OptNoLog keyword for a relation's persistence.
fn persistence(value: &str, allowed: &[&str]) -> Result<&'static str> {
    require(allowed.contains(&value), "relation persistence")?;
    Ok(match value {
        "t" => "TEMPORARY ",
        "u" => "UNLOGGED ",
        _ => "",
    })
}

/// `RoleSpec`.
fn role_spec(r: &mut Render<'_>, role: &p::RoleSpec) -> Result<()> {
    use p::RoleSpecType as T;
    let p::RoleSpec {
        roletype,
        rolename,
        location: _,
    } = role;
    let kind = T::try_from(*roletype).map_err(|_| unsupported("role type"))?;
    if kind != T::RolespecCstring {
        require(rolename.is_empty(), "role keyword name")?;
    }
    match kind {
        // RoleSpec maps the word public to PUBLIC, quoted or not, and
        // rejects none, so neither name can be spelled as CSTRING.
        T::RolespecCstring => {
            require(
                rolename != "public" && rolename != "none",
                "reserved role name",
            )?;
            r.ident(rolename)?;
        }
        T::RolespecCurrentRole => r.text("CURRENT_ROLE"),
        T::RolespecCurrentUser => r.text("CURRENT_USER"),
        T::RolespecSessionUser => r.text("SESSION_USER"),
        T::RolespecPublic => r.text("PUBLIC"),
        T::Undefined => return Err(unsupported("role type")),
    }
    Ok(())
}

fn role_list(r: &mut Render<'_>, nodes: &[Node]) -> Result<()> {
    require(!nodes.is_empty(), "empty role list")?;
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::RoleSpec(role) = node_ref(node)? else {
            return Err(unsupported("expected role"));
        };
        role_spec(r, role)?;
    }
    Ok(())
}

/// `RoleId`: a plain role name, which is never a RoleSpec keyword.
fn role_id(r: &mut Render<'_>, name: &str) -> Result<()> {
    require(name != "public" && name != "none", "reserved role name")?;
    r.ident(name)
}

/// `opt_drop_behavior`: RESTRICT is the default and is left implicit.
fn drop_behavior(r: &mut Render<'_>, behavior: i32) -> Result<()> {
    match p::DropBehavior::try_from(behavior) {
        Ok(p::DropBehavior::DropRestrict) => {}
        Ok(p::DropBehavior::DropCascade) => r.text(" CASCADE"),
        _ => return Err(unsupported("drop behavior")),
    }
    Ok(())
}

/// A node that the grammar leaves at its makeNode default, DROP_RESTRICT.
fn default_behavior(behavior: i32) -> Result<()> {
    require(
        behavior == p::DropBehavior::DropRestrict as i32,
        "unexpected drop behavior",
    )
}

/// A TypeName in a `Typename` position, which has no `%TYPE` form.
fn type_name<'a>(r: &mut Render<'a>, ty: &'a p::TypeName) -> Result<()> {
    require(!ty.pct_type, "%TYPE outside a function type")?;
    r.reference(ty.to_ref());
    Ok(())
}

/// A TypeName in a `func_type` position, which may be `%TYPE`.
fn func_type<'a>(r: &mut Render<'a>, ty: &'a p::TypeName) -> Result<()> {
    r.reference(ty.to_ref());
    Ok(())
}

/// A TypeName in a `SimpleTypename` position: no SETOF, %TYPE or bounds.
fn simple_type_name<'a>(r: &mut Render<'a>, ty: &'a p::TypeName) -> Result<()> {
    require(
        !ty.setof && ty.array_bounds.is_empty(),
        "SETOF or array bounds in a simple type name",
    )?;
    type_name(r, ty)
}

/// A TypeName built by makeTypeNameFromNameList from an `any_name`.
fn any_name_type(r: &mut Render<'_>, ty: &p::TypeName) -> Result<()> {
    let p::TypeName {
        names,
        type_oid,
        setof,
        pct_type,
        typmods,
        typemod,
        array_bounds,
        location: _,
    } = ty;
    require(
        *type_oid == 0
            && !setof
            && !pct_type
            && typmods.is_empty()
            && *typemod == -1
            && array_bounds.is_empty(),
        "type name built from a name list",
    )?;
    r.names(names)
}

/// `NumericOnly`: an Integer or a Float constant, with its sign.
fn numeric(r: &mut Render<'_>, node: &Node) -> Result<()> {
    match node_ref(node)? {
        // -2147483648 is lexed as a float, so this Integer has no spelling.
        NodeRef::Integer(value) if value.ival != i32::MIN => r.owned(value.ival.to_string()),
        NodeRef::Float(value) => r.owned(super::ident::float_spelling(&value.fval)?.into()),
        _ => return Err(unsupported("expected numeric constant")),
    }
    Ok(())
}

/// The DefElem fields shared by every option list.
fn def_elem_fields(node: &Node) -> Result<&p::DefElem> {
    let NodeRef::DefElem(def) = node_ref(node)? else {
        return Err(unsupported("expected option"));
    };
    require(!def.defname.is_empty(), "empty option name")?;
    Ok(def)
}

fn unspecified_action(def: &p::DefElem) -> Result<()> {
    require(
        def.defaction == p::DefElemAction::DefelemUnspec as i32,
        "option action",
    )
}

/// `def_arg`: a function type, an operator, a number or a string. Reserved
/// keywords and NONE are Strings, so a string literal has the same tree.
fn def_arg<'a>(r: &mut Render<'a>, node: &'a Node) -> Result<()> {
    match node_ref(node)? {
        NodeRef::TypeName(ty) => func_type(r, ty),
        NodeRef::String(s) => r.literal(&s.sval),
        NodeRef::List(names) => explicit_operator(r, &names.items),
        NodeRef::Integer(_) | NodeRef::Float(_) => numeric(r, node),
        _ => Err(unsupported("option argument")),
    }
}

/// `definition`: `'(' def_elem, ... ')'`.
fn definition<'a>(r: &mut Render<'a>, defs: &'a [Node]) -> Result<()> {
    require(!defs.is_empty(), "empty definition")?;
    r.text("(");
    for (i, node) in defs.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let def = def_elem_fields(node)?;
        unspecified_action(def)?;
        require(def.defnamespace.is_empty(), "option namespace")?;
        r.ident(&def.defname)?;
        if let Some(arg) = &def.arg {
            r.text(" = ");
            def_arg(r, arg)?;
        }
    }
    r.text(")");
    Ok(())
}

/// `reloptions`: `'(' [namespace.]name [= def_arg], ... ')'`.
fn reloptions<'a>(r: &mut Render<'a>, defs: &'a [Node]) -> Result<()> {
    require(!defs.is_empty(), "empty storage options")?;
    r.text("(");
    for (i, node) in defs.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let def = def_elem_fields(node)?;
        unspecified_action(def)?;
        if !def.defnamespace.is_empty() {
            r.ident(&def.defnamespace)?;
            r.text(".");
        }
        r.ident(&def.defname)?;
        if let Some(arg) = &def.arg {
            r.text(" = ");
            def_arg(r, arg)?;
        }
    }
    r.text(")");
    Ok(())
}

/// `opt_reloptions` and `OptWith`: ` WITH (...)` when there are options.
fn with_options<'a>(r: &mut Render<'a>, defs: &'a [Node]) -> Result<()> {
    if !defs.is_empty() {
        r.text(" WITH ");
        reloptions(r, defs)?;
    }
    Ok(())
}

/// `create_generic_options` (alter false) or `alter_generic_options`.
fn generic_options(r: &mut Render<'_>, defs: &[Node], alter: bool) -> Result<()> {
    use p::DefElemAction as A;
    require(!defs.is_empty(), "empty generic options")?;
    r.text("OPTIONS (");
    for (i, node) in defs.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let def = def_elem_fields(node)?;
        require(def.defnamespace.is_empty(), "option namespace")?;
        let action = A::try_from(def.defaction).map_err(|_| unsupported("option action"))?;
        match action {
            A::DefelemUnspec => {}
            A::DefelemSet if alter => r.text("SET "),
            A::DefelemAdd if alter => r.text("ADD "),
            A::DefelemDrop if alter => {
                require(def.arg.is_none(), "DROP option value")?;
                r.text("DROP ");
                r.ident(&def.defname)?;
                continue;
            }
            _ => return Err(unsupported("option action")),
        }
        r.ident(&def.defname)?;
        let arg = required(&def.arg, "generic option value")?;
        let NodeRef::String(value) = node_ref(arg)? else {
            return Err(unsupported("generic option value"));
        };
        r.text(" ");
        r.literal(&value.sval)?;
    }
    r.text(")");
    Ok(())
}

/// Where a list of sequence options appears.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SeqOptions {
    /// `SeqOptList` of CREATE/ALTER SEQUENCE and identity columns.
    Sequence,
    /// `alter_identity_column_option_list` of ALTER COLUMN.
    Identity,
}

/// One `SeqOptElem`.
fn seq_option<'a>(r: &mut Render<'a>, def: &'a p::DefElem) -> Result<()> {
    unspecified_action(def)?;
    require(def.defnamespace.is_empty(), "option namespace")?;
    let arg = def.arg.as_deref();
    match (def.defname.as_str(), arg.map(node_ref).transpose()?) {
        ("as", Some(NodeRef::TypeName(ty))) => {
            r.text("AS ");
            simple_type_name(r, ty)?;
        }
        ("cache", Some(_)) => {
            r.text("CACHE ");
            numeric(r, required(&def.arg, "CACHE value")?)?;
        }
        ("cycle", Some(NodeRef::Boolean(b))) => {
            r.text(if b.boolval { "CYCLE" } else { "NO CYCLE" })
        }
        ("increment", Some(_)) => {
            r.text("INCREMENT BY ");
            numeric(r, required(&def.arg, "INCREMENT value")?)?;
        }
        ("logged", None) => r.text("LOGGED"),
        ("unlogged", None) => r.text("UNLOGGED"),
        ("maxvalue", None) => r.text("NO MAXVALUE"),
        ("minvalue", None) => r.text("NO MINVALUE"),
        ("maxvalue", Some(_)) => {
            r.text("MAXVALUE ");
            numeric(r, required(&def.arg, "MAXVALUE value")?)?;
        }
        ("minvalue", Some(_)) => {
            r.text("MINVALUE ");
            numeric(r, required(&def.arg, "MINVALUE value")?)?;
        }
        ("owned_by", Some(NodeRef::List(names))) => {
            r.text("OWNED BY ");
            r.names(&names.items)?;
        }
        ("sequence_name", Some(NodeRef::List(names))) => {
            r.text("SEQUENCE NAME ");
            r.names(&names.items)?;
        }
        ("start", Some(_)) => {
            r.text("START WITH ");
            numeric(r, required(&def.arg, "START value")?)?;
        }
        ("restart", None) => r.text("RESTART"),
        ("restart", Some(_)) => {
            r.text("RESTART WITH ");
            numeric(r, required(&def.arg, "RESTART value")?)?;
        }
        _ => return Err(unsupported("sequence option")),
    }
    Ok(())
}

/// A space-separated `SeqOptList`, or ALTER COLUMN's identity options.
fn seq_options<'a>(r: &mut Render<'a>, defs: &'a [Node], context: SeqOptions) -> Result<()> {
    require(!defs.is_empty(), "empty sequence options")?;
    for (i, node) in defs.iter().enumerate() {
        if i != 0 {
            r.text(" ");
        }
        let def = def_elem_fields(node)?;
        if context == SeqOptions::Identity {
            match def.defname.as_str() {
                "restart" => {}
                "generated" => {
                    unspecified_action(def)?;
                    require(def.defnamespace.is_empty(), "option namespace")?;
                    let arg = required(&def.arg, "SET GENERATED value")?;
                    let NodeRef::Integer(when) = node_ref(arg)? else {
                        return Err(unsupported("SET GENERATED value"));
                    };
                    r.text("SET GENERATED ");
                    r.text(generated_when(when.ival)?);
                    continue;
                }
                // alter_identity_column_option rejects these after SET.
                "as" | "owned_by" => return Err(unsupported("identity option")),
                _ => r.text("SET "),
            }
        }
        seq_option(r, def)?;
    }
    Ok(())
}

/// `generated_when` from ATTRIBUTE_IDENTITY_ALWAYS or _BY_DEFAULT.
fn generated_when(value: i32) -> Result<&'static str> {
    match u8::try_from(value) {
        Ok(b'a') => Ok("ALWAYS"),
        Ok(b'd') => Ok("BY DEFAULT"),
        _ => Err(unsupported("identity generation")),
    }
}

/// How an ObjectWithArgs names its object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Signature {
    /// `function_with_argtypes`.
    Function,
    /// `aggregate_with_argtypes`.
    Aggregate,
    /// `operator_with_argtypes`.
    Operator,
}

/// Whether two TypeNames are equal. Derived equality recurses, so it runs
/// only on leaf-shaped names, bounds and typmods; any deeper shape, which a
/// hand-built tree may hold, is reported unequal.
fn same_type(a: &p::TypeName, b: &p::TypeName) -> bool {
    let leaf = |node: &Node, column: bool| match node_ref(node) {
        Ok(NodeRef::String(_) | NodeRef::Integer(_) | NodeRef::AConst(_)) => true,
        Ok(NodeRef::ColumnRef(c)) => {
            column
                && c.fields
                    .iter()
                    .all(|f| matches!(node_ref(f), Ok(NodeRef::String(_))))
        }
        _ => false,
    };
    let shallow = |ty: &p::TypeName| {
        ty.names.iter().all(|n| leaf(n, false))
            && ty.array_bounds.iter().all(|n| leaf(n, false))
            && ty.typmods.iter().all(|n| leaf(n, true))
    };
    shallow(a) && shallow(b) && a == b
}

/// A parameter of `func_args` or `aggr_args`.
fn signature_parameter<'a>(
    r: &mut Render<'a>,
    parameter: &'a p::FunctionParameter,
    kind: Signature,
) -> Result<()> {
    use p::FunctionParameterMode as M;
    let p::FunctionParameter {
        name,
        arg_type,
        mode,
        defexpr,
    } = parameter;
    require(defexpr.is_none(), "default in a signature")?;
    let mode = M::try_from(*mode).map_err(|_| unsupported("parameter mode"))?;
    r.text(match (mode, kind) {
        (M::FuncParamDefault, _) => "",
        (M::FuncParamIn, _) => "IN ",
        (M::FuncParamVariadic, _) => "VARIADIC ",
        (M::FuncParamOut, Signature::Function) => "OUT ",
        (M::FuncParamInout, Signature::Function) => "INOUT ",
        _ => return Err(unsupported("parameter mode")),
    });
    if !name.is_empty() {
        // param_name is type_function_name, so the words that start a mode
        // or a type (OUT, INOUT, SETOF) are quoted as column-name keywords.
        r.ident(name)?;
        r.text(" ");
    }
    func_type(r, required(arg_type, "parameter type")?)
}

/// `function_with_argtypes`, `aggregate_with_argtypes` or
/// `operator_with_argtypes`.
fn object_with_args<'a>(
    r: &mut Render<'a>,
    object: &'a p::ObjectWithArgs,
    kind: Signature,
) -> Result<()> {
    let p::ObjectWithArgs {
        objname,
        objargs,
        objfuncargs,
        args_unspecified,
    } = object;
    if kind == Signature::Operator {
        require(
            !args_unspecified && objfuncargs.is_empty() && objargs.len() == 2,
            "operator signature",
        )?;
        any_operator(r, objname)?;
        r.text(" (");
        for (i, arg) in objargs.iter().enumerate() {
            if i != 0 {
                r.text(", ");
            }
            match arg.node.as_ref().map(crate::NodeEnum::to_ref) {
                None => r.text("NONE"),
                Some(NodeRef::TypeName(ty)) => type_name(r, ty)?,
                Some(_) => return Err(unsupported("operator argument")),
            }
        }
        // oper_argtypes needs at least one type.
        require(
            objargs.iter().any(|arg| arg.node.is_some()),
            "operator without arguments",
        )?;
        r.text(")");
        return Ok(());
    }
    r.names(objname)?;
    if *args_unspecified {
        require(
            kind == Signature::Function && objargs.is_empty() && objfuncargs.is_empty(),
            "unspecified arguments",
        )?;
        return Ok(());
    }
    // objargs is extractArgTypes(objfuncargs): every non-OUT type.
    let mut expected = objargs.iter();
    for parameter in objfuncargs {
        let NodeRef::FunctionParameter(parameter) = node_ref(parameter)? else {
            return Err(unsupported("expected function parameter"));
        };
        if parameter.mode == p::FunctionParameterMode::FuncParamOut as i32 {
            continue;
        }
        let actual = required(&parameter.arg_type, "parameter type")?;
        let Some(NodeRef::TypeName(listed)) = expected.next().map(node_ref).transpose()? else {
            return Err(unsupported("signature argument types"));
        };
        require(same_type(listed, actual), "signature argument types")?;
    }
    require(expected.next().is_none(), "signature argument types")?;
    if kind == Signature::Aggregate && objfuncargs.is_empty() {
        r.text("(*)");
        return Ok(());
    }
    r.text("(");
    for (i, parameter) in objfuncargs.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::FunctionParameter(parameter) = node_ref(parameter)? else {
            return Err(unsupported("expected function parameter"));
        };
        signature_parameter(r, parameter, kind)?;
    }
    r.text(")");
    Ok(())
}

/// `any_operator`: `[schema.]...op`, without the OPERATOR() wrapper.
fn any_operator(r: &mut Render<'_>, names: &[Node]) -> Result<()> {
    let (symbol, qualifiers) = names
        .split_last()
        .ok_or_else(|| unsupported("empty operator name"))?;
    for qualifier in qualifiers {
        r.ident(string(qualifier)?)?;
        r.text(".");
    }
    operator(r, std::slice::from_ref(symbol), false)
}

/// `any_operator` in an EXCLUDE or `qual_all_Op` position.
fn explicit_operator(r: &mut Render<'_>, names: &[Node]) -> Result<()> {
    operator(r, names, true)
}

/// `CollateClause` with no argument: ` COLLATE any_name`.
fn collate_clause(r: &mut Render<'_>, clause: &p::CollateClause) -> Result<()> {
    require(clause.arg.is_none(), "collation expression")?;
    r.text(" COLLATE ");
    r.names(&clause.collname)
}
