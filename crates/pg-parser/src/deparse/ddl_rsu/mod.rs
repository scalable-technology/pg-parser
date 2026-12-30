//! Raw PostgreSQL 17 routine, security, and utility statements.
//!
//! Every renderer accepts only the field values that a gram.y production can
//! build, and fails closed with [Error::Unsupported] on anything else. Child
//! nodes are queued on the shared heap work stack ([Render]); a renderer here
//! never recurses on the Rust stack. The only nested call renders a type name
//! to text to compare it with a copy that the grammar derived from it.
//!
//! [Error::Unsupported]: crate::Error::Unsupported

mod routine;
mod security;
mod utility;

use super::{ident, node_ref, unsupported, Render};
use crate::error::Result;
use crate::keywords::lookup_keyword;
use crate::protobuf as p;
use crate::NodeRef;

/// Statements this module renders at top level. A `DefineStmt` belongs here
/// only for aggregates and operators.
pub(super) fn is_supported_stmt(node: NodeRef<'_>) -> bool {
    match node {
        NodeRef::DefineStmt(stmt) => routine::is_define_kind(stmt.kind),
        NodeRef::CreateFunctionStmt(_)
        | NodeRef::AlterFunctionStmt(_)
        | NodeRef::CreateTrigStmt(_)
        | NodeRef::CreateEventTrigStmt(_)
        | NodeRef::AlterEventTrigStmt(_)
        | NodeRef::RuleStmt(_)
        | NodeRef::CreateCastStmt(_)
        | NodeRef::CreateTransformStmt(_)
        | NodeRef::CreatePlangStmt(_)
        | NodeRef::CreateOpClassStmt(_)
        | NodeRef::CreateOpFamilyStmt(_)
        | NodeRef::AlterOpFamilyStmt(_)
        | NodeRef::AlterOperatorStmt(_)
        | NodeRef::CreatePolicyStmt(_)
        | NodeRef::AlterPolicyStmt(_)
        | NodeRef::GrantStmt(_)
        | NodeRef::GrantRoleStmt(_)
        | NodeRef::AlterDefaultPrivilegesStmt(_)
        | NodeRef::CreateRoleStmt(_)
        | NodeRef::AlterRoleStmt(_)
        | NodeRef::AlterRoleSetStmt(_)
        | NodeRef::DropRoleStmt(_)
        | NodeRef::ReassignOwnedStmt(_)
        | NodeRef::DropOwnedStmt(_)
        | NodeRef::SecLabelStmt(_)
        | NodeRef::TransactionStmt(_)
        | NodeRef::VariableSetStmt(_)
        | NodeRef::VariableShowStmt(_)
        | NodeRef::DiscardStmt(_)
        | NodeRef::ConstraintsSetStmt(_)
        | NodeRef::AlterSystemStmt(_)
        | NodeRef::ExplainStmt(_)
        | NodeRef::CopyStmt(_)
        | NodeRef::DoStmt(_)
        | NodeRef::CallStmt(_)
        | NodeRef::CommentStmt(_)
        | NodeRef::TruncateStmt(_)
        | NodeRef::LockStmt(_)
        | NodeRef::VacuumStmt(_)
        | NodeRef::ReindexStmt(_)
        | NodeRef::ClusterStmt(_)
        | NodeRef::DeclareCursorStmt(_)
        | NodeRef::FetchStmt(_)
        | NodeRef::ClosePortalStmt(_)
        | NodeRef::PrepareStmt(_)
        | NodeRef::ExecuteStmt(_)
        | NodeRef::DeallocateStmt(_)
        | NodeRef::ListenStmt(_)
        | NodeRef::UnlistenStmt(_)
        | NodeRef::NotifyStmt(_)
        | NodeRef::LoadStmt(_)
        | NodeRef::CheckPointStmt(_)
        | NodeRef::CreatedbStmt(_)
        | NodeRef::AlterDatabaseStmt(_)
        | NodeRef::AlterDatabaseSetStmt(_)
        | NodeRef::DropdbStmt(_)
        | NodeRef::AlterDatabaseRefreshCollStmt(_)
        | NodeRef::CreateFdwStmt(_)
        | NodeRef::AlterFdwStmt(_)
        | NodeRef::CreateForeignServerStmt(_)
        | NodeRef::AlterForeignServerStmt(_)
        | NodeRef::CreateUserMappingStmt(_)
        | NodeRef::AlterUserMappingStmt(_)
        | NodeRef::DropUserMappingStmt(_)
        | NodeRef::ImportForeignSchemaStmt(_)
        | NodeRef::CreatePublicationStmt(_)
        | NodeRef::AlterPublicationStmt(_)
        | NodeRef::CreateSubscriptionStmt(_)
        | NodeRef::AlterSubscriptionStmt(_)
        | NodeRef::DropSubscriptionStmt(_)
        | NodeRef::CreateStatsStmt(_)
        | NodeRef::AlterStatsStmt(_) => true,
        _ => false,
    }
}

/// Render one node if it is a statement of this module (or a `ReturnStmt`).
/// `Ok(false)` leaves the node to the other renderers.
pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    Ok(routine::render(r, node)? || security::render(r, node)? || utility::render(r, node)?)
}

/// A statement of a `BEGIN ATOMIC` body (`stmt`). BEGIN is only a top-level
/// statement (`TransactionStmtLegacy`). Statements of other renderers are
/// not known here, so they fail closed.
fn is_statement(node: NodeRef<'_>) -> bool {
    if let NodeRef::TransactionStmt(stmt) = node {
        return stmt.kind != p::TransactionStmtKind::TransStmtBegin as i32;
    }
    matches!(
        node,
        NodeRef::SelectStmt(_)
            | NodeRef::InsertStmt(_)
            | NodeRef::UpdateStmt(_)
            | NodeRef::DeleteStmt(_)
            | NodeRef::MergeStmt(_)
            | NodeRef::ReturnStmt(_)
    ) || is_supported_stmt(node)
}

fn required<'a, T>(value: Option<&'a T>, what: &str) -> Result<&'a T> {
    value.ok_or_else(|| unsupported(what))
}

fn string(node: &p::Node) -> Result<&str> {
    match node_ref(node)? {
        NodeRef::String(value) => Ok(&value.sval),
        _ => Err(unsupported("expected string")),
    }
}

fn list(node: &p::Node) -> Result<&[p::Node]> {
    match node_ref(node)? {
        NodeRef::List(list) => Ok(&list.items),
        _ => Err(unsupported("expected list")),
    }
}

fn boolean(node: Option<&p::Node>) -> Result<bool> {
    match node.map(node_ref).transpose()? {
        Some(NodeRef::Boolean(value)) => Ok(value.boolval),
        _ => Err(unsupported("expected boolean")),
    }
}

/// Quote a name wherever it is a keyword, so it is always an IDENT token.
/// For positions that take only IDENT, and for names next to clause keywords.
fn strict_ident(r: &mut Render<'_>, name: &str) -> Result<()> {
    let quoted = ident::quote_identifier(name)?;
    if !quoted.starts_with('"') && lookup_keyword(name).is_some() {
        r.owned(format!("\"{name}\""));
    } else {
        r.owned(quoted);
    }
    Ok(())
}

/// A dotted name that gram.y joined into one string (`var_name`,
/// `parameter_name`). One quoted identifier spells the same string. A name
/// too long for one identifier is split at dots into parts that each fit,
/// and a part may itself hold dots: `"a..b".c` joins to `a..b.c`.
fn joined_name(r: &mut Render<'_>, name: &str) -> Result<()> {
    const MAX: usize = crate::values::ident::NAMEDATALEN - 1;
    if name.len() <= MAX {
        return strict_ident(r, name);
    }
    let bytes = name.as_bytes();
    let end = bytes.len();
    // A dot at `dot` may end a part that starts at `start` when the part is
    // 1..=MAX bytes and the rest after the dot splits too.
    let ends_part = |fits: &[bool], start: usize, dot: usize| {
        bytes[dot] == b'.' && dot > start && dot - start <= MAX && fits[dot + 1]
    };
    // fits[i]: the bytes from i split into parts of 1..=MAX bytes.
    let mut fits = vec![false; end + 1];
    for start in (0..end).rev() {
        fits[start] = end - start <= MAX
            || (start + 1..(start + MAX + 1).min(end)).any(|dot| ends_part(&fits, start, dot));
    }
    if !fits[0] {
        return Err(unsupported("dotted name part too long"));
    }
    let mut start = 0;
    while end - start > MAX {
        let dot = (start + 1..(start + MAX + 1).min(end))
            .rfind(|&dot| ends_part(&fits, start, dot))
            .ok_or_else(|| unsupported("dotted name part too long"))?;
        strict_ident(r, &name[start..dot])?;
        r.text(".");
        start = dot + 1;
    }
    strict_ident(r, &name[start..])
}

/// `name_list`, `columnList`: identifiers from String nodes.
fn name_list(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty name list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        r.ident(string(node)?)?;
    }
    Ok(())
}

/// `any_name_list`: each item is a List of String nodes.
fn any_name_list(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty name list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        r.names(list(node)?)?;
    }
    Ok(())
}

/// `qualified_name`, or `relation_expr` when `only` is allowed (ONLY and a
/// trailing `*` both come from relation_expr; `*` keeps `inh`).
fn relation<'a>(r: &mut Render<'a>, value: &'a p::RangeVar, only: bool) -> Result<()> {
    if value.relpersistence != "p" || value.alias.is_some() || (!only && !value.inh) {
        return Err(unsupported("invalid relation name"));
    }
    if !value.inh {
        r.text("ONLY ");
    }
    if !value.catalogname.is_empty() {
        if value.schemaname.is_empty() {
            return Err(unsupported("invalid relation name"));
        }
        r.ident(&value.catalogname)?;
        r.text(".");
    }
    if !value.schemaname.is_empty() {
        r.ident(&value.schemaname)?;
        r.text(".");
    }
    if value.relname.is_empty() {
        return Err(unsupported("invalid relation name"));
    }
    r.ident(&value.relname)
}

fn relation_list<'a>(r: &mut Render<'a>, nodes: &'a [p::Node], only: bool) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty relation list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::RangeVar(value) = node_ref(node)? else {
            return Err(unsupported("expected relation"));
        };
        relation(r, value, only)?;
    }
    Ok(())
}

/// `RoleSpec`. PUBLIC and the reserved role names are keywords; "public"
/// and "none" cannot be role names at all.
fn role_spec(r: &mut Render<'_>, role: &p::RoleSpec) -> Result<()> {
    use p::RoleSpecType as T;
    match T::try_from(role.roletype) {
        Ok(T::RolespecCstring) if !matches!(role.rolename.as_str(), "public" | "none") => {
            return strict_ident(r, &role.rolename);
        }
        Ok(T::RolespecCurrentRole) => r.text("CURRENT_ROLE"),
        Ok(T::RolespecCurrentUser) => r.text("CURRENT_USER"),
        Ok(T::RolespecSessionUser) => r.text("SESSION_USER"),
        Ok(T::RolespecPublic) => r.text("PUBLIC"),
        _ => return Err(unsupported("invalid role")),
    }
    if !role.rolename.is_empty() {
        return Err(unsupported("invalid role"));
    }
    Ok(())
}

fn role_node(r: &mut Render<'_>, node: &p::Node) -> Result<()> {
    let NodeRef::RoleSpec(role) = node_ref(node)? else {
        return Err(unsupported("expected role"));
    };
    role_spec(r, role)
}

fn role_list(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty role list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        role_node(r, node)?;
    }
    Ok(())
}

/// A role name that gram.y keeps as a string (`RoleId`).
fn role_id(r: &mut Render<'_>, name: &str) -> Result<()> {
    if matches!(name, "public" | "none") {
        return Err(unsupported("reserved role name"));
    }
    strict_ident(r, name)
}

/// `SignedIconst`. Its smallest value is -2147483647: one less lexes as a
/// float.
fn signed_int(value: i64) -> Result<String> {
    if value <= i64::from(i32::MIN) || value > i64::from(i32::MAX) {
        return Err(unsupported("integer out of range"));
    }
    Ok(value.to_string())
}

/// `NumericOnly`: an Integer or Float value node.
fn numeric(r: &mut Render<'_>, node: &p::Node) -> Result<()> {
    match node_ref(node)? {
        NodeRef::Integer(value) => r.owned(signed_int(value.ival.into())?),
        NodeRef::Float(value) => r.owned(ident::float_spelling(&value.fval)?.into()),
        _ => return Err(unsupported("expected number")),
    }
    Ok(())
}

fn is_numeric(node: &p::Node) -> bool {
    matches!(node_ref(node), Ok(NodeRef::Integer(_) | NodeRef::Float(_)))
}

fn def_elem(node: &p::Node) -> Result<&p::DefElem> {
    match node_ref(node)? {
        NodeRef::DefElem(elem)
            if elem.defnamespace.is_empty()
                && elem.defaction == p::DefElemAction::DefelemUnspec as i32 =>
        {
            Ok(elem)
        }
        _ => Err(unsupported("invalid option")),
    }
}

/// `func_type`: a `Typename`, or a column's type as `name.col%TYPE`.
fn func_type<'a>(r: &mut Render<'a>, value: &'a p::TypeName) {
    r.reference(value.to_ref());
}

/// `Typename`, which has no `%TYPE` form.
fn type_name<'a>(r: &mut Render<'a>, value: &'a p::TypeName) -> Result<()> {
    if value.pct_type {
        return Err(unsupported("%TYPE outside a function signature"));
    }
    func_type(r, value);
    Ok(())
}

fn type_node<'a>(r: &mut Render<'a>, node: &'a p::Node) -> Result<()> {
    let NodeRef::TypeName(value) = node_ref(node)? else {
        return Err(unsupported("expected type name"));
    };
    type_name(r, value)
}

/// `type_list`.
fn type_list<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty type list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        type_node(r, node)?;
    }
    Ok(())
}

/// Render a subtree to text. Only for comparing a field with the copy that
/// gram.y derived from another field; the subtree has its own depth limit.
fn rendered(node: NodeRef<'_>) -> Result<String> {
    let mut sql = String::new();
    super::render(node, super::MAX_DEPTH, &mut sql)?;
    Ok(sql)
}

fn same_type(a: &p::TypeName, b: &p::TypeName) -> Result<bool> {
    Ok(rendered(a.to_ref())? == rendered(b.to_ref())?)
}

/// `def_arg` and `operator_def_arg`: a type or function name, a keyword or
/// string, an operator, or a number.
fn def_arg<'a>(r: &mut Render<'a>, node: &'a p::Node) -> Result<()> {
    match node_ref(node)? {
        NodeRef::TypeName(value) => func_type(r, value),
        NodeRef::String(value) => r.literal(&value.sval)?,
        NodeRef::List(value) => ident::operator(r, &value.items, true)?,
        _ => numeric(r, node)?,
    }
    Ok(())
}

/// `definition`: `(name = value, name)`.
fn definition<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty definition"));
    }
    r.text("(");
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let elem = def_elem(node)?;
        r.ident(&elem.defname)?;
        if let Some(arg) = &elem.arg {
            r.text(" = ");
            def_arg(r, arg)?;
        }
    }
    r.text(")");
    Ok(())
}

/// ` WITH (definition)` when there are options.
fn opt_definition<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    if !nodes.is_empty() {
        r.text(" WITH ");
        definition(r, nodes)?;
    }
    Ok(())
}

/// `OPTIONS (name 'value', ...)`. With `alter`, items may also be SET, ADD
/// or DROP. Empty lists are omitted only where the grammar allows it.
fn generic_options(r: &mut Render<'_>, nodes: &[p::Node], alter: bool) -> Result<()> {
    if nodes.is_empty() {
        return Ok(());
    }
    use p::DefElemAction as A;
    r.text(" OPTIONS (");
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::DefElem(elem) = node_ref(node)? else {
            return Err(unsupported("invalid generic option"));
        };
        if !elem.defnamespace.is_empty() {
            return Err(unsupported("invalid generic option"));
        }
        let action = A::try_from(elem.defaction).map_err(|_| unsupported("option action"))?;
        match action {
            A::DefelemUnspec => {}
            A::DefelemSet if alter => r.text("SET "),
            A::DefelemAdd if alter => r.text("ADD "),
            A::DefelemDrop if alter && elem.arg.is_none() => {
                r.text("DROP ");
                r.ident(&elem.defname)?;
                continue;
            }
            _ => return Err(unsupported("invalid generic option action")),
        }
        r.ident(&elem.defname)?;
        r.text(" ");
        r.literal(string(required(
            elem.arg.as_deref(),
            "missing option value",
        )?)?)?;
    }
    r.text(")");
    Ok(())
}

/// `utility_option_list` of EXPLAIN, VACUUM, ANALYZE, CLUSTER and REINDEX:
/// `(name [value], ...)`, never empty.
fn utility_options(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty option list"));
    }
    r.text("(");
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let elem = def_elem(node)?;
        if elem.defname == "analyze" {
            r.text("ANALYZE");
        } else {
            r.ident(&elem.defname)?;
        }
        if let Some(arg) = &elem.arg {
            r.text(" ");
            match node_ref(arg)? {
                NodeRef::String(value) => r.literal(&value.sval)?,
                _ => numeric(r, arg)?,
            }
        }
    }
    r.text(")");
    Ok(())
}

/// ` CASCADE` or nothing for RESTRICT, which is the default everywhere.
fn drop_behavior(r: &mut Render<'_>, behavior: i32) -> Result<()> {
    use p::DropBehavior as B;
    match B::try_from(behavior) {
        Ok(B::DropRestrict) => {}
        Ok(B::DropCascade) => r.text(" CASCADE"),
        _ => return Err(unsupported("invalid drop behavior")),
    }
    Ok(())
}

fn is_restrict(behavior: i32) -> bool {
    behavior == p::DropBehavior::DropRestrict as i32
}

/// One `func_arg`, optionally with a default: `[mode] [name] type`.
fn parameter<'a>(r: &mut Render<'a>, value: &'a p::FunctionParameter, default: bool) -> Result<()> {
    use p::FunctionParameterMode as M;
    match M::try_from(value.mode) {
        Ok(M::FuncParamDefault) => {}
        Ok(M::FuncParamIn) => r.text("IN "),
        Ok(M::FuncParamOut) => r.text("OUT "),
        Ok(M::FuncParamInout) => r.text("INOUT "),
        Ok(M::FuncParamVariadic) => r.text("VARIADIC "),
        _ => return Err(unsupported("invalid parameter mode")),
    }
    if !value.name.is_empty() {
        r.ident(&value.name)?;
        r.text(" ");
    }
    func_type(
        r,
        required(value.arg_type.as_ref(), "missing parameter type")?,
    );
    if let Some(expr) = &value.defexpr {
        if !default {
            return Err(unsupported("parameter default"));
        }
        r.text(" DEFAULT ");
        r.value(expr)?;
    }
    Ok(())
}

fn parameter_node(node: &p::Node) -> Result<&p::FunctionParameter> {
    match node_ref(node)? {
        NodeRef::FunctionParameter(value) => Ok(value),
        _ => Err(unsupported("expected function parameter")),
    }
}

/// `func_args`: parameters without defaults.
fn func_args<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    r.text("(");
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let value = parameter_node(node)?;
        if value.mode == p::FunctionParameterMode::FuncParamTable as i32 {
            return Err(unsupported("TABLE parameter"));
        }
        parameter(r, value, false)?;
    }
    r.text(")");
    Ok(())
}

/// `objargs` is gram.y's `extractArgTypes(objfuncargs)`: the types of every
/// parameter but OUT and TABLE ones.
fn check_arg_types(objargs: &[p::Node], params: &[p::Node]) -> Result<()> {
    let mut expected = Vec::new();
    for node in params {
        let value = parameter_node(node)?;
        let mode = value.mode;
        if mode != p::FunctionParameterMode::FuncParamOut as i32
            && mode != p::FunctionParameterMode::FuncParamTable as i32
        {
            expected.push(required(value.arg_type.as_ref(), "missing parameter type")?);
        }
    }
    if expected.len() != objargs.len() {
        return Err(unsupported("inconsistent argument types"));
    }
    for (expected, actual) in expected.into_iter().zip(objargs) {
        let NodeRef::TypeName(actual) = node_ref(actual)? else {
            return Err(unsupported("inconsistent argument types"));
        };
        if !same_type(expected, actual)? {
            return Err(unsupported("inconsistent argument types"));
        }
    }
    Ok(())
}

/// `function_with_argtypes`: `name(args)`, or a bare name when the
/// arguments are unspecified.
fn function_with_argtypes<'a>(r: &mut Render<'a>, value: &'a p::ObjectWithArgs) -> Result<()> {
    r.names(&value.objname)?;
    if value.args_unspecified {
        if !value.objargs.is_empty() || !value.objfuncargs.is_empty() {
            return Err(unsupported("arguments of an unspecified function"));
        }
        return Ok(());
    }
    check_arg_types(&value.objargs, &value.objfuncargs)?;
    func_args(r, &value.objfuncargs)
}

fn function_node<'a>(r: &mut Render<'a>, node: &'a p::Node) -> Result<()> {
    let NodeRef::ObjectWithArgs(value) = node_ref(node)? else {
        return Err(unsupported("expected function"));
    };
    function_with_argtypes(r, value)
}

fn function_list<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Err(unsupported("empty function list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        function_node(r, node)?;
    }
    Ok(())
}

/// An `aggr_arg`: only IN, VARIADIC or unmarked, and never a default.
fn aggregate_param(node: &p::Node) -> Result<&p::FunctionParameter> {
    use p::FunctionParameterMode as M;
    let value = parameter_node(node)?;
    match M::try_from(value.mode) {
        Ok(M::FuncParamDefault | M::FuncParamIn | M::FuncParamVariadic)
            if value.defexpr.is_none() =>
        {
            Ok(value)
        }
        _ => Err(unsupported("invalid aggregate argument")),
    }
}

fn aggregate_params<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        parameter(r, aggregate_param(node)?, false)?;
    }
    Ok(())
}

/// `aggregate_with_argtypes`. The grammar keeps no ORDER BY split here, so
/// `(*)` and plain argument lists spell every value.
fn aggregate_with_argtypes<'a>(r: &mut Render<'a>, value: &'a p::ObjectWithArgs) -> Result<()> {
    if value.args_unspecified {
        return Err(unsupported("aggregate without arguments"));
    }
    r.names(&value.objname)?;
    check_arg_types(&value.objargs, &value.objfuncargs)?;
    if value.objfuncargs.is_empty() {
        r.text("(*)");
    } else {
        r.text("(");
        aggregate_params(r, &value.objfuncargs)?;
        r.text(")");
    }
    Ok(())
}

/// `any_operator`: `[schema.]symbol`, as in CREATE OPERATOR.
fn any_operator<'a>(r: &mut Render<'a>, names: &'a [p::Node]) -> Result<()> {
    let (symbol, qualifiers) = names
        .split_last()
        .ok_or_else(|| unsupported("empty operator name"))?;
    for qualifier in qualifiers {
        r.ident(string(qualifier)?)?;
        r.text(".");
    }
    ident::operator(r, std::slice::from_ref(symbol), false)
}

/// `oper_argtypes`: `(left, right)`, where NONE is a missing node.
fn oper_argtypes<'a>(r: &mut Render<'a>, args: &'a [p::Node]) -> Result<()> {
    let [left, right] = args else {
        return Err(unsupported("operator needs two argument types"));
    };
    if left.node.is_none() && right.node.is_none() {
        return Err(unsupported("operator without argument types"));
    }
    r.text(" (");
    for (index, arg) in [left, right].into_iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        if arg.node.is_none() {
            r.text("NONE");
        } else {
            type_node(r, arg)?;
        }
    }
    r.text(")");
    Ok(())
}

/// `operator_with_argtypes`.
fn operator_with_argtypes<'a>(r: &mut Render<'a>, value: &'a p::ObjectWithArgs) -> Result<()> {
    if value.args_unspecified || !value.objfuncargs.is_empty() {
        return Err(unsupported("invalid operator signature"));
    }
    any_operator(r, &value.objname)?;
    oper_argtypes(r, &value.objargs)
}

/// The `VariableSetStmt` forms each position allows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SetContext {
    /// `SET [LOCAL|SESSION] set_rest` and `RESET reset_rest`.
    Statement,
    /// `SetResetClause` of ALTER ROLE and ALTER DATABASE.
    SetReset,
    /// `FunctionSetResetClause`: no TRANSACTION forms.
    Function,
    /// ALTER SYSTEM: only `generic_set` and `generic_reset`.
    System,
}

/// `var_value`: a string or number constant, or (patch 01) a parameter.
fn var_value<'a>(r: &mut Render<'a>, node: &'a p::Node) -> Result<()> {
    let value = match node_ref(node)? {
        NodeRef::ParamRef(param) => {
            r.reference(param.to_ref());
            return Ok(());
        }
        NodeRef::AConst(value) => value,
        _ => return Err(unsupported("invalid SET value")),
    };
    match (&value.isnull, &value.val) {
        (
            false,
            Some(p::a_const::Val::Sval(_) | p::a_const::Val::Ival(_) | p::a_const::Val::Fval(_)),
        ) => {
            r.reference(value.to_ref());
            Ok(())
        }
        _ => Err(unsupported("invalid SET value")),
    }
}

/// `transaction_mode_list`.
fn transaction_modes(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let elem = def_elem(node)?;
        let NodeRef::AConst(value) = node_ref(required(elem.arg.as_deref(), "missing mode")?)?
        else {
            return Err(unsupported("invalid transaction mode"));
        };
        use p::a_const::Val;
        let text = match (elem.defname.as_str(), value.isnull, &value.val) {
            ("transaction_isolation", false, Some(Val::Sval(level))) => match level.sval.as_str() {
                "read uncommitted" => "ISOLATION LEVEL READ UNCOMMITTED",
                "read committed" => "ISOLATION LEVEL READ COMMITTED",
                "repeatable read" => "ISOLATION LEVEL REPEATABLE READ",
                "serializable" => "ISOLATION LEVEL SERIALIZABLE",
                _ => return Err(unsupported("invalid isolation level")),
            },
            ("transaction_read_only", false, Some(Val::Ival(flag))) if flag.ival == 1 => {
                "READ ONLY"
            }
            ("transaction_read_only", false, Some(Val::Ival(flag))) if flag.ival == 0 => {
                "READ WRITE"
            }
            ("transaction_deferrable", false, Some(Val::Ival(flag))) if flag.ival == 1 => {
                "DEFERRABLE"
            }
            ("transaction_deferrable", false, Some(Val::Ival(flag))) if flag.ival == 0 => {
                "NOT DEFERRABLE"
            }
            _ => return Err(unsupported("invalid transaction mode")),
        };
        r.text(text);
    }
    Ok(())
}

/// `SET ...` or `RESET ...` without the leading `SET [LOCAL]`/`RESET`
/// chosen by the caller: renders the whole clause.
fn set_clause<'a>(
    r: &mut Render<'a>,
    stmt: &'a p::VariableSetStmt,
    context: SetContext,
) -> Result<()> {
    use p::VariableSetKind as K;
    let kind = K::try_from(stmt.kind).map_err(|_| unsupported("invalid SET kind"))?;
    if stmt.is_local && context != SetContext::Statement {
        return Err(unsupported("SET LOCAL here"));
    }
    match kind {
        K::VarReset | K::VarResetAll => {
            if stmt.is_local || !stmt.args.is_empty() {
                return Err(unsupported("invalid RESET"));
            }
            r.text("RESET ");
            if kind == K::VarResetAll {
                if !stmt.name.is_empty() {
                    return Err(unsupported("invalid RESET ALL"));
                }
                r.text("ALL");
            } else {
                joined_name(r, &stmt.name)?;
            }
            return Ok(());
        }
        _ => {}
    }
    r.text(if stmt.is_local { "SET LOCAL " } else { "SET " });
    match kind {
        K::VarSetValue => {
            if stmt.args.is_empty() {
                return Err(unsupported("SET without a value"));
            }
            // Only SET TIME ZONE takes an INTERVAL literal.
            if let [arg] = stmt.args.as_slice() {
                if let NodeRef::TypeCast(cast) = node_ref(arg)? {
                    if stmt.name != "timezone" || context == SetContext::System {
                        return Err(unsupported("invalid SET value"));
                    }
                    r.text("TIME ZONE ");
                    return zone_interval(r, cast);
                }
            }
            joined_name(r, &stmt.name)?;
            r.text(" TO ");
            for (index, arg) in stmt.args.iter().enumerate() {
                if index != 0 {
                    r.text(", ");
                }
                var_value(r, arg)?;
            }
        }
        K::VarSetDefault if stmt.args.is_empty() => {
            joined_name(r, &stmt.name)?;
            r.text(" TO DEFAULT");
        }
        K::VarSetCurrent if stmt.args.is_empty() && context != SetContext::System => {
            joined_name(r, &stmt.name)?;
            r.text(" FROM CURRENT");
        }
        // TRANSACTION SNAPSHOT is in set_rest_more; the others only in set_rest.
        K::VarSetMulti if context != SetContext::System => {
            let set_rest = matches!(context, SetContext::Statement | SetContext::SetReset);
            match stmt.name.as_str() {
                "TRANSACTION" | "SESSION CHARACTERISTICS" if set_rest && !stmt.args.is_empty() => {
                    r.text(if stmt.name == "TRANSACTION" {
                        "TRANSACTION "
                    } else {
                        "SESSION CHARACTERISTICS AS TRANSACTION "
                    });
                    transaction_modes(r, &stmt.args)?;
                }
                "TRANSACTION SNAPSHOT" => {
                    let [arg] = stmt.args.as_slice() else {
                        return Err(unsupported("invalid SET TRANSACTION SNAPSHOT"));
                    };
                    let NodeRef::AConst(p::AConst {
                        isnull: false,
                        val: Some(p::a_const::Val::Sval(value)),
                        ..
                    }) = node_ref(arg)?
                    else {
                        return Err(unsupported("invalid SET TRANSACTION SNAPSHOT"));
                    };
                    r.text("TRANSACTION SNAPSHOT ");
                    r.literal(&value.sval)?;
                }
                _ => return Err(unsupported("invalid SET kind")),
            }
        }
        _ => return Err(unsupported("invalid SET kind")),
    }
    Ok(())
}

/// An integer A_Const, with its value.
fn int_const(node: &p::Node) -> Option<(&p::AConst, i32)> {
    match node_ref(node).ok()? {
        NodeRef::AConst(value) if !value.isnull => match &value.val {
            Some(p::a_const::Val::Ival(int)) => Some((value, int.ival)),
            _ => None,
        },
        _ => None,
    }
}

/// `zone_value`'s `ConstInterval Sconst opt_interval` and
/// `ConstInterval '(' Iconst ')' Sconst`. The cast and its type name render
/// inline, so the string and the precision go on the work stack as the
/// children that carry the depth.
fn zone_interval<'a>(r: &mut Render<'a>, cast: &'a p::TypeCast) -> Result<()> {
    const HOUR: i32 = 1 << 10;
    const MINUTE: i32 = 1 << 11;
    const FULL_RANGE: i32 = 0x7fff;
    let ty = required(cast.type_name.as_ref(), "missing zone type")?;
    let arg = required(cast.arg.as_deref(), "missing zone value")?;
    let NodeRef::AConst(value) = node_ref(arg)? else {
        return Err(unsupported("invalid zone value"));
    };
    if value.isnull || !matches!(value.val, Some(p::a_const::Val::Sval(_))) {
        return Err(unsupported("invalid zone value"));
    }
    let interval = matches!(ty.names.as_slice(), [schema, name]
        if string(schema).ok() == Some("pg_catalog") && string(name).ok() == Some("interval"));
    if !interval
        || ty.setof
        || ty.pct_type
        || !ty.array_bounds.is_empty()
        || ty.type_oid != 0
        || ty.typemod != -1
    {
        return Err(unsupported("invalid zone interval"));
    }
    // gram.y allows only HOUR, MINUTE and HOUR TO MINUTE as the fields.
    let (fields, precision) = match ty.typmods.as_slice() {
        [] => ("", None),
        [range] => match int_const(range) {
            Some((_, HOUR)) => (" HOUR", None),
            Some((_, MINUTE)) => (" MINUTE", None),
            Some((_, range)) if range == HOUR | MINUTE => (" HOUR TO MINUTE", None),
            _ => return Err(unsupported("invalid zone interval")),
        },
        [range, precision] => match (int_const(range), int_const(precision)) {
            (Some((_, FULL_RANGE)), Some((precision, value))) if value >= 0 => {
                ("", Some(precision))
            }
            _ => return Err(unsupported("invalid zone interval")),
        },
        _ => return Err(unsupported("invalid zone interval")),
    };
    r.text("INTERVAL");
    if let Some(precision) = precision {
        r.text("(");
        r.reference(precision.to_ref());
        r.text(")");
    }
    r.text(" ");
    r.reference(value.to_ref());
    r.text(fields);
    Ok(())
}
