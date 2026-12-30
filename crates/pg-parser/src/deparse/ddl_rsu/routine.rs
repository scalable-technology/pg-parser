//! Functions, procedures, triggers, event triggers, rules, casts,
//! transforms, languages, operator classes and families, aggregates and
//! operators.

use super::{
    aggregate_params, any_operator, boolean, def_arg, def_elem, definition, func_type,
    function_with_argtypes, is_statement, list, name_list, numeric, oper_argtypes,
    operator_with_argtypes, parameter, parameter_node, relation, rendered, required, set_clause,
    string, type_list, type_name, type_node, SetContext,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf as p;
use crate::NodeRef;

pub(super) fn is_define_kind(kind: i32) -> bool {
    kind == p::ObjectType::ObjectAggregate as i32 || kind == p::ObjectType::ObjectOperator as i32
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::CreateFunctionStmt(stmt) => create_function(r, stmt)?,
        NodeRef::ReturnStmt(stmt) => {
            r.text("RETURN ");
            r.value(required(stmt.returnval.as_deref(), "missing RETURN value")?)?;
        }
        NodeRef::AlterFunctionStmt(stmt) => {
            use p::ObjectType as O;
            r.text(match O::try_from(stmt.objtype) {
                Ok(O::ObjectFunction) => "ALTER FUNCTION ",
                Ok(O::ObjectProcedure) => "ALTER PROCEDURE ",
                Ok(O::ObjectRoutine) => "ALTER ROUTINE ",
                _ => return Err(unsupported("invalid ALTER FUNCTION kind")),
            });
            function_with_argtypes(r, required(stmt.func.as_ref(), "missing function")?)?;
            if stmt.actions.is_empty() {
                return Err(unsupported("ALTER FUNCTION without actions"));
            }
            for action in &stmt.actions {
                r.text(" ");
                function_option(r, action, false)?;
            }
        }
        NodeRef::CreateTrigStmt(stmt) => create_trigger(r, stmt)?,
        NodeRef::CreateEventTrigStmt(stmt) => {
            r.text("CREATE EVENT TRIGGER ");
            r.ident(&stmt.trigname)?;
            r.text(" ON ");
            r.ident(&stmt.eventname)?;
            for (index, node) in stmt.whenclause.iter().enumerate() {
                r.text(if index == 0 { " WHEN " } else { " AND " });
                let elem = def_elem(node)?;
                r.ident(&elem.defname)?;
                r.text(" IN (");
                let values = list(required(elem.arg.as_deref(), "missing event values")?)?;
                if values.is_empty() {
                    return Err(unsupported("empty event values"));
                }
                for (index, value) in values.iter().enumerate() {
                    if index != 0 {
                        r.text(", ");
                    }
                    r.literal(string(value)?)?;
                }
                r.text(")");
            }
            r.text(" EXECUTE FUNCTION ");
            r.names(&stmt.funcname)?;
            r.text("()");
        }
        NodeRef::AlterEventTrigStmt(stmt) => {
            r.text("ALTER EVENT TRIGGER ");
            r.ident(&stmt.trigname)?;
            r.text(match stmt.tgenabled.as_str() {
                "O" => " ENABLE",
                "R" => " ENABLE REPLICA",
                "A" => " ENABLE ALWAYS",
                "D" => " DISABLE",
                _ => return Err(unsupported("invalid event trigger state")),
            });
        }
        NodeRef::RuleStmt(stmt) => create_rule(r, stmt)?,
        NodeRef::CreateCastStmt(stmt) => {
            r.text("CREATE CAST (");
            type_name(
                r,
                required(stmt.sourcetype.as_ref(), "missing cast source")?,
            )?;
            r.text(" AS ");
            type_name(
                r,
                required(stmt.targettype.as_ref(), "missing cast target")?,
            )?;
            r.text(")");
            match (&stmt.func, stmt.inout) {
                (Some(func), false) => {
                    r.text(" WITH FUNCTION ");
                    function_with_argtypes(r, func)?;
                }
                (None, false) => r.text(" WITHOUT FUNCTION"),
                (None, true) => r.text(" WITH INOUT"),
                (Some(_), true) => return Err(unsupported("cast with function and INOUT")),
            }
            use p::CoercionContext as C;
            r.text(match C::try_from(stmt.context) {
                Ok(C::CoercionImplicit) => " AS IMPLICIT",
                Ok(C::CoercionAssignment) => " AS ASSIGNMENT",
                Ok(C::CoercionExplicit) => "",
                _ => return Err(unsupported("invalid cast context")),
            });
        }
        NodeRef::CreateTransformStmt(stmt) => {
            r.text(if stmt.replace {
                "CREATE OR REPLACE TRANSFORM FOR "
            } else {
                "CREATE TRANSFORM FOR "
            });
            type_name(
                r,
                required(stmt.type_name.as_ref(), "missing transform type")?,
            )?;
            r.text(" LANGUAGE ");
            r.ident(&stmt.lang)?;
            r.text(" (");
            match (&stmt.fromsql, &stmt.tosql) {
                (None, None) => return Err(unsupported("transform without functions")),
                (from, to) => {
                    if let Some(from) = from {
                        r.text("FROM SQL WITH FUNCTION ");
                        function_with_argtypes(r, from)?;
                    }
                    if let Some(to) = to {
                        if from.is_some() {
                            r.text(", ");
                        }
                        r.text("TO SQL WITH FUNCTION ");
                        function_with_argtypes(r, to)?;
                    }
                }
            }
            r.text(")");
        }
        NodeRef::CreatePlangStmt(stmt) => {
            r.text(match (stmt.replace, stmt.pltrusted) {
                (false, false) => "CREATE LANGUAGE ",
                (false, true) => "CREATE TRUSTED LANGUAGE ",
                (true, false) => "CREATE OR REPLACE LANGUAGE ",
                (true, true) => "CREATE OR REPLACE TRUSTED LANGUAGE ",
            });
            r.ident(&stmt.plname)?;
            if stmt.plhandler.is_empty() {
                return Err(unsupported("language without handler"));
            }
            r.text(" HANDLER ");
            r.names(&stmt.plhandler)?;
            if !stmt.plinline.is_empty() {
                r.text(" INLINE ");
                r.names(&stmt.plinline)?;
            }
            if !stmt.plvalidator.is_empty() {
                r.text(" VALIDATOR ");
                r.names(&stmt.plvalidator)?;
            }
        }
        NodeRef::CreateOpClassStmt(stmt) => {
            r.text("CREATE OPERATOR CLASS ");
            r.names(&stmt.opclassname)?;
            if stmt.is_default {
                r.text(" DEFAULT");
            }
            r.text(" FOR TYPE ");
            type_name(
                r,
                required(stmt.datatype.as_ref(), "missing operator class type")?,
            )?;
            r.text(" USING ");
            r.ident(&stmt.amname)?;
            if !stmt.opfamilyname.is_empty() {
                r.text(" FAMILY ");
                r.names(&stmt.opfamilyname)?;
            }
            r.text(" AS ");
            opclass_items(r, &stmt.items, false)?;
        }
        NodeRef::CreateOpFamilyStmt(stmt) => {
            r.text("CREATE OPERATOR FAMILY ");
            r.names(&stmt.opfamilyname)?;
            r.text(" USING ");
            r.ident(&stmt.amname)?;
        }
        NodeRef::AlterOpFamilyStmt(stmt) => {
            r.text("ALTER OPERATOR FAMILY ");
            r.names(&stmt.opfamilyname)?;
            r.text(" USING ");
            r.ident(&stmt.amname)?;
            r.text(if stmt.is_drop { " DROP " } else { " ADD " });
            opclass_items(r, &stmt.items, stmt.is_drop)?;
        }
        NodeRef::AlterOperatorStmt(stmt) => {
            r.text("ALTER OPERATOR ");
            operator_with_argtypes(r, required(stmt.opername.as_ref(), "missing operator")?)?;
            r.text(" SET (");
            if stmt.options.is_empty() {
                return Err(unsupported("empty operator options"));
            }
            for (index, node) in stmt.options.iter().enumerate() {
                if index != 0 {
                    r.text(", ");
                }
                let elem = def_elem(node)?;
                r.ident(&elem.defname)?;
                r.text(" = ");
                match &elem.arg {
                    Some(arg) => def_arg(r, arg)?,
                    None => r.text("NONE"),
                }
            }
            r.text(")");
        }
        NodeRef::DefineStmt(stmt) if is_define_kind(stmt.kind) => define(r, stmt)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn create_function<'a>(r: &mut Render<'a>, stmt: &'a p::CreateFunctionStmt) -> Result<()> {
    use p::FunctionParameterMode as M;
    r.text(match (stmt.replace, stmt.is_procedure) {
        (false, false) => "CREATE FUNCTION ",
        (false, true) => "CREATE PROCEDURE ",
        (true, false) => "CREATE OR REPLACE FUNCTION ",
        (true, true) => "CREATE OR REPLACE PROCEDURE ",
    });
    r.names(&stmt.funcname)?;
    // RETURNS TABLE columns are the trailing TABLE parameters.
    let split = stmt
        .parameters
        .iter()
        .map(parameter_node)
        .collect::<Result<Vec<_>>>()?
        .iter()
        .rposition(|value| value.mode != M::FuncParamTable as i32)
        .map_or(0, |last| last + 1);
    let (params, columns) = stmt.parameters.split_at(split);
    r.text("(");
    for (index, node) in params.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let value = parameter_node(node)?;
        if value.mode == M::FuncParamTable as i32 {
            return Err(unsupported("TABLE parameter before arguments"));
        }
        if !columns.is_empty()
            && !matches!(
                M::try_from(value.mode),
                Ok(M::FuncParamDefault | M::FuncParamIn | M::FuncParamVariadic)
            )
        {
            return Err(unsupported("OUT parameter in a TABLE function"));
        }
        parameter(r, value, true)?;
    }
    r.text(")");
    if !columns.is_empty() {
        if stmt.is_procedure {
            return Err(unsupported("procedure with RETURNS TABLE"));
        }
        let return_type = required(stmt.return_type.as_ref(), "missing TABLE return type")?;
        check_table_return(return_type, columns)?;
        r.text(" RETURNS TABLE (");
        for (index, node) in columns.iter().enumerate() {
            if index != 0 {
                r.text(", ");
            }
            let value = parameter_node(node)?;
            if value.name.is_empty() || value.defexpr.is_some() {
                return Err(unsupported("invalid TABLE column"));
            }
            r.ident(&value.name)?;
            r.text(" ");
            func_type(r, required(value.arg_type.as_ref(), "missing column type")?);
        }
        r.text(")");
    } else if let Some(return_type) = &stmt.return_type {
        if stmt.is_procedure {
            return Err(unsupported("procedure with a return type"));
        }
        r.text(" RETURNS ");
        func_type(r, return_type);
    }
    for option in &stmt.options {
        r.text(" ");
        function_option(r, option, true)?;
    }
    if let Some(body) = stmt.sql_body.as_deref() {
        match node_ref(body)? {
            NodeRef::ReturnStmt(value) => {
                r.text(" ");
                r.reference(value.to_ref());
            }
            // BEGIN ATOMIC keeps its statements as the only item of a list,
            // so an empty body differs from no body.
            NodeRef::List(outer) => {
                let [inner] = outer.items.as_slice() else {
                    return Err(unsupported("invalid routine body"));
                };
                r.text(" BEGIN ATOMIC ");
                if let Some(inner) = &inner.node {
                    // An empty body is no inner node, never an empty list.
                    let p::node::Node::List(statements) = inner else {
                        return Err(unsupported("invalid routine body"));
                    };
                    if statements.items.is_empty() {
                        return Err(unsupported("empty routine body list"));
                    }
                    for statement in &statements.items {
                        let statement = node_ref(statement)?;
                        if !is_statement(statement) {
                            return Err(unsupported("invalid routine body statement"));
                        }
                        r.reference(statement);
                        r.text("; ");
                    }
                }
                r.text("END");
            }
            _ => return Err(unsupported("invalid routine body")),
        }
    }
    Ok(())
}

/// gram.y's TableFuncTypeName: SETOF the only column's type, else SETOF
/// pg_catalog.record.
fn check_table_return(return_type: &p::TypeName, columns: &[p::Node]) -> Result<()> {
    let fine = return_type.setof
        && match columns {
            [only] => {
                let column = required(parameter_node(only)?.arg_type.as_ref(), "column type")?;
                let actual = rendered(return_type.to_ref())?;
                let expected = rendered(column.to_ref())?;
                actual == expected
                    || (!column.setof && actual.strip_prefix("SETOF ") == Some(&expected))
            }
            _ => {
                matches!(return_type.names.as_slice(), [schema, name]
                    if string(schema).ok() == Some("pg_catalog")
                        && string(name).ok() == Some("record"))
                    && !return_type.pct_type
                    && return_type.typmods.is_empty()
                    && return_type.array_bounds.is_empty()
                    && return_type.type_oid == 0
                    && return_type.typemod == -1
            }
        };
    if !fine {
        return Err(unsupported("inconsistent TABLE return type"));
    }
    Ok(())
}

/// One `createfunc_opt_item` (`create`) or `common_func_opt_item`.
fn function_option<'a>(r: &mut Render<'a>, node: &'a p::Node, create: bool) -> Result<()> {
    let elem = def_elem(node)?;
    let arg = elem.arg.as_deref();
    match elem.defname.as_str() {
        "as" if create => {
            let items = list(required(arg, "missing AS")?)?;
            if !matches!(items.len(), 1 | 2) {
                return Err(unsupported("invalid AS"));
            }
            r.text("AS ");
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    r.text(", ");
                }
                r.literal(string(item)?)?;
            }
        }
        "language" if create => {
            r.text("LANGUAGE ");
            r.literal(string(required(arg, "missing LANGUAGE")?)?)?;
        }
        "transform" if create => {
            let types = list(required(arg, "missing TRANSFORM")?)?;
            if types.is_empty() {
                return Err(unsupported("empty TRANSFORM"));
            }
            r.text("TRANSFORM ");
            for (index, item) in types.iter().enumerate() {
                if index != 0 {
                    r.text(", ");
                }
                r.text("FOR TYPE ");
                type_node(r, item)?;
            }
        }
        "window" if create && boolean(arg)? => r.text("WINDOW"),
        "strict" => r.text(if boolean(arg)? {
            "STRICT"
        } else {
            "CALLED ON NULL INPUT"
        }),
        "security" => r.text(if boolean(arg)? {
            "SECURITY DEFINER"
        } else {
            "SECURITY INVOKER"
        }),
        "leakproof" => r.text(if boolean(arg)? {
            "LEAKPROOF"
        } else {
            "NOT LEAKPROOF"
        }),
        "volatility" => r.text(match string(required(arg, "missing volatility")?)? {
            "immutable" => "IMMUTABLE",
            "stable" => "STABLE",
            "volatile" => "VOLATILE",
            _ => return Err(unsupported("invalid volatility")),
        }),
        "cost" => {
            r.text("COST ");
            numeric(r, required(arg, "missing COST")?)?;
        }
        "rows" => {
            r.text("ROWS ");
            numeric(r, required(arg, "missing ROWS")?)?;
        }
        "support" => {
            r.text("SUPPORT ");
            r.names(list(required(arg, "missing SUPPORT")?)?)?;
        }
        "parallel" => {
            r.text("PARALLEL ");
            r.ident(string(required(arg, "missing PARALLEL")?)?)?;
        }
        "set" => {
            let NodeRef::VariableSetStmt(set) = node_ref(required(arg, "missing SET")?)? else {
                return Err(unsupported("invalid function SET"));
            };
            set_clause(r, set, SetContext::Function)?;
        }
        _ => return Err(unsupported("invalid function option")),
    }
    Ok(())
}

// PostgreSQL's TRIGGER_TYPE_* bits.
const TRIGGER_BEFORE: i32 = 1 << 1;
const TRIGGER_INSERT: i32 = 1 << 2;
const TRIGGER_DELETE: i32 = 1 << 3;
const TRIGGER_UPDATE: i32 = 1 << 4;
const TRIGGER_TRUNCATE: i32 = 1 << 5;
const TRIGGER_INSTEAD: i32 = 1 << 6;

fn create_trigger<'a>(r: &mut Render<'a>, stmt: &'a p::CreateTrigStmt) -> Result<()> {
    let events = stmt.events;
    if events == 0
        || events & !(TRIGGER_INSERT | TRIGGER_DELETE | TRIGGER_UPDATE | TRIGGER_TRUNCATE) != 0
        || (!stmt.columns.is_empty() && events & TRIGGER_UPDATE == 0)
    {
        return Err(unsupported("invalid trigger events"));
    }
    if stmt.isconstraint {
        if stmt.replace
            || stmt.timing != 0
            || !stmt.row
            || !stmt.transition_rels.is_empty()
            || (stmt.initdeferred && !stmt.deferrable)
        {
            return Err(unsupported("invalid constraint trigger"));
        }
        r.text("CREATE CONSTRAINT TRIGGER ");
    } else {
        if stmt.deferrable || stmt.initdeferred || stmt.constrrel.is_some() {
            return Err(unsupported("constraint options on a trigger"));
        }
        r.text(if stmt.replace {
            "CREATE OR REPLACE TRIGGER "
        } else {
            "CREATE TRIGGER "
        });
    }
    r.ident(&stmt.trigname)?;
    r.text(match stmt.timing {
        0 => " AFTER ",
        TRIGGER_BEFORE => " BEFORE ",
        TRIGGER_INSTEAD => " INSTEAD OF ",
        _ => return Err(unsupported("invalid trigger timing")),
    });
    let mut first = true;
    for (bit, name) in [
        (TRIGGER_INSERT, "INSERT"),
        (TRIGGER_DELETE, "DELETE"),
        (TRIGGER_UPDATE, "UPDATE"),
        (TRIGGER_TRUNCATE, "TRUNCATE"),
    ] {
        if events & bit != 0 {
            if !first {
                r.text(" OR ");
            }
            first = false;
            r.text(name);
            if bit == TRIGGER_UPDATE && !stmt.columns.is_empty() {
                r.text(" OF ");
                name_list(r, &stmt.columns)?;
            }
        }
    }
    r.text(" ON ");
    relation(
        r,
        required(stmt.relation.as_ref(), "missing trigger table")?,
        false,
    )?;
    if stmt.isconstraint {
        if let Some(from) = &stmt.constrrel {
            r.text(" FROM ");
            relation(r, from, false)?;
        }
        if stmt.deferrable {
            r.text(" DEFERRABLE");
        }
        if stmt.initdeferred {
            r.text(" INITIALLY DEFERRED");
        }
    }
    if !stmt.transition_rels.is_empty() {
        r.text(" REFERENCING");
        for node in &stmt.transition_rels {
            let NodeRef::TriggerTransition(value) = node_ref(node)? else {
                return Err(unsupported("invalid transition relation"));
            };
            r.text(match (value.is_new, value.is_table) {
                (true, true) => " NEW TABLE AS ",
                (true, false) => " NEW ROW AS ",
                (false, true) => " OLD TABLE AS ",
                (false, false) => " OLD ROW AS ",
            });
            r.ident(&value.name)?;
        }
    }
    if stmt.row {
        r.text(" FOR EACH ROW");
    }
    if let Some(when) = stmt.when_clause.as_deref() {
        r.text(" WHEN (");
        r.value(when)?;
        r.text(")");
    }
    r.text(" EXECUTE FUNCTION ");
    r.names(&stmt.funcname)?;
    r.text("(");
    for (index, arg) in stmt.args.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        r.literal(string(arg)?)?;
    }
    r.text(")");
    Ok(())
}

fn create_rule<'a>(r: &mut Render<'a>, stmt: &'a p::RuleStmt) -> Result<()> {
    use p::CmdType as C;
    r.text(if stmt.replace {
        "CREATE OR REPLACE RULE "
    } else {
        "CREATE RULE "
    });
    r.ident(&stmt.rulename)?;
    r.text(match C::try_from(stmt.event) {
        Ok(C::CmdSelect) => " AS ON SELECT TO ",
        Ok(C::CmdUpdate) => " AS ON UPDATE TO ",
        Ok(C::CmdDelete) => " AS ON DELETE TO ",
        Ok(C::CmdInsert) => " AS ON INSERT TO ",
        _ => return Err(unsupported("invalid rule event")),
    });
    relation(
        r,
        required(stmt.relation.as_ref(), "missing rule table")?,
        false,
    )?;
    if let Some(condition) = stmt.where_clause.as_deref() {
        r.text(" WHERE ");
        r.value(condition)?;
    }
    r.text(if stmt.instead {
        " DO INSTEAD "
    } else {
        " DO ALSO "
    });
    let actions = stmt
        .actions
        .iter()
        .map(|action| {
            let action = node_ref(action)?;
            match action {
                NodeRef::SelectStmt(_)
                | NodeRef::InsertStmt(_)
                | NodeRef::UpdateStmt(_)
                | NodeRef::DeleteStmt(_)
                | NodeRef::NotifyStmt(_) => Ok(action),
                _ => Err(unsupported("invalid rule action")),
            }
        })
        .collect::<Result<Vec<_>>>()?;
    match actions.as_slice() {
        [] => r.text("NOTHING"),
        [only] => r.reference(*only),
        _ => {
            r.text("(");
            for (index, action) in actions.into_iter().enumerate() {
                if index != 0 {
                    r.text("; ");
                }
                r.reference(action);
            }
            r.text(")");
        }
    }
    Ok(())
}

// PostgreSQL's OPCLASS_ITEM_* values.
const OPCLASS_OPERATOR: i32 = 1;
const OPCLASS_FUNCTION: i32 = 2;
const OPCLASS_STORAGE: i32 = 3;

fn opclass_items<'a>(r: &mut Render<'a>, items: &'a [p::Node], drop: bool) -> Result<()> {
    if items.is_empty() {
        return Err(unsupported("empty operator class items"));
    }
    for (index, node) in items.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::CreateOpClassItem(item) = node_ref(node)? else {
            return Err(unsupported("invalid operator class item"));
        };
        if item.number < 0 && item.itemtype != OPCLASS_STORAGE {
            return Err(unsupported("invalid operator class item number"));
        }
        if drop {
            if item.name.is_some() || !item.order_family.is_empty() || item.storedtype.is_some() {
                return Err(unsupported("invalid operator family DROP item"));
            }
            r.text(match item.itemtype {
                OPCLASS_OPERATOR => "OPERATOR ",
                OPCLASS_FUNCTION => "FUNCTION ",
                _ => return Err(unsupported("invalid operator family DROP item")),
            });
            r.owned(item.number.to_string());
            r.text(" (");
            type_list(r, &item.class_args)?;
            r.text(")");
            continue;
        }
        match item.itemtype {
            OPCLASS_OPERATOR if item.class_args.is_empty() && item.storedtype.is_none() => {
                let name = required(item.name.as_ref(), "missing operator")?;
                if name.args_unspecified || !name.objfuncargs.is_empty() {
                    return Err(unsupported("invalid operator class operator"));
                }
                r.text("OPERATOR ");
                r.owned(item.number.to_string());
                r.text(" ");
                any_operator(r, &name.objname)?;
                if !name.objargs.is_empty() {
                    oper_argtypes(r, &name.objargs)?;
                }
                if !item.order_family.is_empty() {
                    r.text(" FOR ORDER BY ");
                    r.names(&item.order_family)?;
                }
            }
            OPCLASS_FUNCTION if item.order_family.is_empty() && item.storedtype.is_none() => {
                r.text("FUNCTION ");
                r.owned(item.number.to_string());
                r.text(" ");
                if !item.class_args.is_empty() {
                    r.text("(");
                    type_list(r, &item.class_args)?;
                    r.text(") ");
                }
                function_with_argtypes(r, required(item.name.as_ref(), "missing function")?)?;
            }
            OPCLASS_STORAGE
                if item.name.is_none()
                    && item.number == 0
                    && item.order_family.is_empty()
                    && item.class_args.is_empty() =>
            {
                r.text("STORAGE ");
                type_name(
                    r,
                    required(item.storedtype.as_ref(), "missing storage type")?,
                )?;
            }
            _ => return Err(unsupported("invalid operator class item")),
        }
    }
    Ok(())
}

fn define<'a>(r: &mut Render<'a>, stmt: &'a p::DefineStmt) -> Result<()> {
    if stmt.if_not_exists {
        return Err(unsupported("IF NOT EXISTS on CREATE AGGREGATE or OPERATOR"));
    }
    if stmt.kind == p::ObjectType::ObjectOperator as i32 {
        if stmt.replace || stmt.oldstyle || !stmt.args.is_empty() {
            return Err(unsupported("invalid CREATE OPERATOR"));
        }
        r.text("CREATE OPERATOR ");
        any_operator(r, &stmt.defnames)?;
        r.text(" ");
        return definition(r, &stmt.definition);
    }
    r.text(if stmt.replace {
        "CREATE OR REPLACE AGGREGATE "
    } else {
        "CREATE AGGREGATE "
    });
    r.names(&stmt.defnames)?;
    if stmt.oldstyle {
        if !stmt.args.is_empty() || stmt.definition.is_empty() {
            return Err(unsupported("invalid old-style aggregate"));
        }
        // old_aggr_elem: IDENT '=' def_arg.
        r.text(" (");
        for (index, node) in stmt.definition.iter().enumerate() {
            if index != 0 {
                r.text(", ");
            }
            let elem = def_elem(node)?;
            super::strict_ident(r, &elem.defname)?;
            r.text(" = ");
            def_arg(
                r,
                required(elem.arg.as_deref(), "missing aggregate option value")?,
            )?;
        }
        r.text(")");
        return Ok(());
    }
    aggr_args(r, &stmt.args)?;
    r.text(" ");
    definition(r, &stmt.definition)
}

/// `aggr_args`: (parameters or NIL, number of direct arguments or -1).
fn aggr_args<'a>(r: &mut Render<'a>, args: &'a [p::Node]) -> Result<()> {
    let [params, count] = args else {
        return Err(unsupported("invalid aggregate arguments"));
    };
    let NodeRef::Integer(count) = node_ref(count)? else {
        return Err(unsupported("invalid aggregate arguments"));
    };
    let params: &[p::Node] = match &params.node {
        None => &[],
        Some(p::node::Node::List(params)) if !params.items.is_empty() => &params.items,
        _ => return Err(unsupported("invalid aggregate arguments")),
    };
    match (count.ival, params) {
        (-1, []) => r.text("(*)"),
        (-1, params) => {
            r.text("(");
            aggregate_params(r, params)?;
            r.text(")");
        }
        (0, params) if !params.is_empty() => {
            r.text("(ORDER BY ");
            aggregate_params(r, params)?;
            r.text(")");
        }
        (direct, params) if direct > 0 => {
            let direct = usize::try_from(direct).map_err(|_| unsupported("aggregate count"))?;
            if direct > params.len() {
                return Err(unsupported("invalid aggregate argument count"));
            }
            let (direct, ordered) = params.split_at(direct);
            let last = parameter_node(required(direct.last(), "missing direct argument")?)?;
            let variadic = last.mode == p::FunctionParameterMode::FuncParamVariadic as i32;
            r.text("(");
            aggregate_params(r, direct)?;
            r.text(" ORDER BY ");
            // gram.y drops the VARIADIC aggregated argument that must
            // repeat a VARIADIC last direct argument.
            match (variadic, ordered) {
                (true, []) => parameter(r, last, false)?,
                (false, ordered) if !ordered.is_empty() => aggregate_params(r, ordered)?,
                _ => return Err(unsupported("invalid ordered-set arguments")),
            }
            r.text(")");
        }
        _ => return Err(unsupported("invalid aggregate arguments")),
    }
    Ok(())
}
