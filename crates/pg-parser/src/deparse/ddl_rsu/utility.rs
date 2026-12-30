//! Transactions, session settings, EXPLAIN, COPY, maintenance, cursors,
//! prepared statements, notifications, comments, databases, foreign data,
//! publications, subscriptions and extended statistics.

use super::{
    aggregate_with_argtypes, def_elem, definition, drop_behavior, function_with_argtypes,
    generic_options, is_numeric, joined_name, list, name_list, numeric, operator_with_argtypes,
    opt_definition, relation, relation_list, required, role_spec, set_clause, signed_int,
    strict_ident, string, transaction_modes, type_list, type_node, utility_options, SetContext,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf as p;
use crate::NodeRef;

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::TransactionStmt(stmt) => transaction(r, stmt)?,
        NodeRef::VariableSetStmt(stmt) => set_clause(r, stmt, SetContext::Statement)?,
        NodeRef::VariableShowStmt(stmt) => {
            r.text("SHOW ");
            if stmt.name == "all" {
                r.text("ALL");
            } else {
                joined_name(r, &stmt.name)?;
            }
        }
        NodeRef::DiscardStmt(stmt) => {
            use p::DiscardMode as D;
            r.text(match D::try_from(stmt.target) {
                Ok(D::DiscardAll) => "DISCARD ALL",
                Ok(D::DiscardPlans) => "DISCARD PLANS",
                Ok(D::DiscardSequences) => "DISCARD SEQUENCES",
                Ok(D::DiscardTemp) => "DISCARD TEMP",
                _ => return Err(unsupported("invalid DISCARD")),
            });
        }
        NodeRef::ConstraintsSetStmt(stmt) => {
            r.text("SET CONSTRAINTS ");
            if stmt.constraints.is_empty() {
                r.text("ALL");
            } else {
                relation_list(r, &stmt.constraints, false)?;
            }
            r.text(if stmt.deferred {
                " DEFERRED"
            } else {
                " IMMEDIATE"
            });
        }
        NodeRef::AlterSystemStmt(stmt) => {
            r.text("ALTER SYSTEM ");
            set_clause(
                r,
                required(stmt.setstmt.as_ref(), "missing ALTER SYSTEM")?,
                SetContext::System,
            )?;
        }
        NodeRef::ExplainStmt(stmt) => {
            r.text("EXPLAIN ");
            if !stmt.options.is_empty() {
                utility_options(r, &stmt.options)?;
                r.text(" ");
            }
            let query = node_ref(required(stmt.query.as_deref(), "missing EXPLAIN query")?)?;
            if !matches!(
                query,
                NodeRef::SelectStmt(_)
                    | NodeRef::InsertStmt(_)
                    | NodeRef::UpdateStmt(_)
                    | NodeRef::DeleteStmt(_)
                    | NodeRef::MergeStmt(_)
                    | NodeRef::DeclareCursorStmt(_)
                    | NodeRef::CreateTableAsStmt(_)
                    | NodeRef::RefreshMatViewStmt(_)
                    | NodeRef::ExecuteStmt(_)
            ) {
                return Err(unsupported("statement EXPLAIN cannot take"));
            }
            r.reference(query);
        }
        NodeRef::CopyStmt(stmt) => copy(r, stmt)?,
        NodeRef::DoStmt(stmt) => {
            if stmt.args.is_empty() {
                return Err(unsupported("empty DO"));
            }
            r.text("DO");
            for node in &stmt.args {
                let elem = def_elem(node)?;
                let value = string(required(elem.arg.as_deref(), "missing DO value")?)?;
                match elem.defname.as_str() {
                    "as" => r.text(" "),
                    "language" => r.text(" LANGUAGE "),
                    _ => return Err(unsupported("invalid DO option")),
                }
                r.literal(value)?;
            }
        }
        NodeRef::CallStmt(stmt) => {
            let call = required(stmt.funccall.as_deref(), "missing CALL function")?;
            if stmt.funcexpr.is_some()
                || !stmt.outargs.is_empty()
                || call.funcformat != p::CoercionForm::CoerceExplicitCall as i32
                || call.over.is_some()
                || call.agg_filter.is_some()
                || call.agg_within_group
            {
                return Err(unsupported("invalid CALL"));
            }
            r.text("CALL ");
            r.reference(call.to_ref());
        }
        NodeRef::CommentStmt(stmt) => {
            r.text("COMMENT ON ");
            let target = required(stmt.object.as_deref(), "missing commented object")?;
            object(r, stmt.objtype, target, false)?;
            // An empty comment and NULL are the same raw value.
            r.text(" IS ");
            if stmt.comment.is_empty() {
                r.text("NULL");
            } else {
                r.literal(&stmt.comment)?;
            }
        }
        NodeRef::TruncateStmt(stmt) => {
            r.text("TRUNCATE ");
            relation_list(r, &stmt.relations, true)?;
            if stmt.restart_seqs {
                r.text(" RESTART IDENTITY");
            }
            drop_behavior(r, stmt.behavior)?;
        }
        NodeRef::LockStmt(stmt) => {
            r.text("LOCK TABLE ");
            relation_list(r, &stmt.relations, true)?;
            r.text(match stmt.mode {
                1 => " IN ACCESS SHARE MODE",
                2 => " IN ROW SHARE MODE",
                3 => " IN ROW EXCLUSIVE MODE",
                4 => " IN SHARE UPDATE EXCLUSIVE MODE",
                5 => " IN SHARE MODE",
                6 => " IN SHARE ROW EXCLUSIVE MODE",
                7 => " IN EXCLUSIVE MODE",
                8 => " IN ACCESS EXCLUSIVE MODE",
                _ => return Err(unsupported("invalid lock mode")),
            });
            if stmt.nowait {
                r.text(" NOWAIT");
            }
        }
        NodeRef::VacuumStmt(stmt) => {
            r.text(if stmt.is_vacuumcmd {
                "VACUUM"
            } else {
                "ANALYZE"
            });
            if !stmt.options.is_empty() {
                r.text(" ");
                utility_options(r, &stmt.options)?;
            }
            for (index, node) in stmt.rels.iter().enumerate() {
                r.text(if index == 0 { " " } else { ", " });
                let NodeRef::VacuumRelation(rel) = node_ref(node)? else {
                    return Err(unsupported("invalid VACUUM relation"));
                };
                if rel.oid != 0 {
                    return Err(unsupported("analyzed VACUUM relation"));
                }
                relation(
                    r,
                    required(rel.relation.as_ref(), "missing relation")?,
                    false,
                )?;
                if !rel.va_cols.is_empty() {
                    r.text(" (");
                    name_list(r, &rel.va_cols)?;
                    r.text(")");
                }
            }
        }
        NodeRef::ReindexStmt(stmt) => reindex(r, stmt)?,
        NodeRef::ClusterStmt(stmt) => {
            r.text("CLUSTER");
            if !stmt.params.is_empty() {
                r.text(" ");
                utility_options(r, &stmt.params)?;
            }
            match &stmt.relation {
                Some(rel) => {
                    r.text(" ");
                    relation(r, rel, false)?;
                    if !stmt.indexname.is_empty() {
                        r.text(" USING ");
                        r.ident(&stmt.indexname)?;
                    }
                }
                None if stmt.indexname.is_empty() => {}
                None => return Err(unsupported("CLUSTER index without table")),
            }
        }
        NodeRef::DeclareCursorStmt(stmt) => declare_cursor(r, stmt)?,
        NodeRef::FetchStmt(stmt) => fetch(r, stmt)?,
        NodeRef::ClosePortalStmt(stmt) => {
            r.text("CLOSE ");
            if stmt.portalname.is_empty() {
                r.text("ALL");
            } else {
                r.ident(&stmt.portalname)?;
            }
        }
        NodeRef::PrepareStmt(stmt) => {
            r.text("PREPARE ");
            r.ident(&stmt.name)?;
            if !stmt.argtypes.is_empty() {
                r.text(" (");
                type_list(r, &stmt.argtypes)?;
                r.text(")");
            }
            r.text(" AS ");
            let query = node_ref(required(stmt.query.as_deref(), "missing PREPARE query")?)?;
            preparable(r, query)?;
        }
        NodeRef::ExecuteStmt(stmt) => {
            r.text("EXECUTE ");
            r.ident(&stmt.name)?;
            if !stmt.params.is_empty() {
                r.text("(");
                r.values(&stmt.params, ", ")?;
                r.text(")");
            }
        }
        NodeRef::DeallocateStmt(stmt) => match (stmt.isall, stmt.name.is_empty()) {
            (true, true) => r.text("DEALLOCATE ALL"),
            (false, false) => {
                r.text("DEALLOCATE ");
                r.ident(&stmt.name)?;
            }
            _ => return Err(unsupported("invalid DEALLOCATE")),
        },
        NodeRef::ListenStmt(stmt) => {
            r.text("LISTEN ");
            r.ident(&stmt.conditionname)?;
        }
        NodeRef::UnlistenStmt(stmt) => {
            r.text("UNLISTEN ");
            if stmt.conditionname.is_empty() {
                r.text("*");
            } else {
                r.ident(&stmt.conditionname)?;
            }
        }
        NodeRef::NotifyStmt(stmt) => {
            r.text("NOTIFY ");
            r.ident(&stmt.conditionname)?;
            // An empty payload and no payload are the same raw value.
            if !stmt.payload.is_empty() {
                r.text(", ");
                r.literal(&stmt.payload)?;
            }
        }
        NodeRef::LoadStmt(stmt) => {
            r.text("LOAD ");
            r.literal(&stmt.filename)?;
        }
        NodeRef::CheckPointStmt(_) => r.text("CHECKPOINT"),
        NodeRef::CreatedbStmt(stmt) => {
            r.text("CREATE DATABASE ");
            r.ident(&stmt.dbname)?;
            createdb_options(r, &stmt.options)?;
        }
        NodeRef::AlterDatabaseStmt(stmt) => {
            r.text("ALTER DATABASE ");
            r.ident(&stmt.dbname)?;
            createdb_options(r, &stmt.options)?;
        }
        NodeRef::AlterDatabaseSetStmt(stmt) => {
            r.text("ALTER DATABASE ");
            r.ident(&stmt.dbname)?;
            r.text(" ");
            set_clause(
                r,
                required(stmt.setstmt.as_ref(), "missing SET")?,
                SetContext::SetReset,
            )?;
        }
        NodeRef::DropdbStmt(stmt) => {
            r.text(if stmt.missing_ok {
                "DROP DATABASE IF EXISTS "
            } else {
                "DROP DATABASE "
            });
            r.ident(&stmt.dbname)?;
            if !stmt.options.is_empty() {
                for node in &stmt.options {
                    let elem = def_elem(node)?;
                    if elem.defname != "force" || elem.arg.is_some() {
                        return Err(unsupported("invalid DROP DATABASE option"));
                    }
                }
                r.text(" WITH (");
                r.list(&stmt.options, ", ", |r, _| {
                    r.text("FORCE");
                    Ok(())
                })?;
                r.text(")");
            }
        }
        NodeRef::AlterDatabaseRefreshCollStmt(stmt) => {
            r.text("ALTER DATABASE ");
            r.ident(&stmt.dbname)?;
            r.text(" REFRESH COLLATION VERSION");
        }
        NodeRef::CreateFdwStmt(stmt) => {
            r.text("CREATE FOREIGN DATA WRAPPER ");
            r.ident(&stmt.fdwname)?;
            fdw_options(r, &stmt.func_options)?;
            generic_options(r, &stmt.options, false)?;
        }
        NodeRef::AlterFdwStmt(stmt) => {
            if stmt.func_options.is_empty() && stmt.options.is_empty() {
                return Err(unsupported("empty ALTER FOREIGN DATA WRAPPER"));
            }
            r.text("ALTER FOREIGN DATA WRAPPER ");
            r.ident(&stmt.fdwname)?;
            fdw_options(r, &stmt.func_options)?;
            generic_options(r, &stmt.options, true)?;
        }
        NodeRef::CreateForeignServerStmt(stmt) => {
            r.text(if stmt.if_not_exists {
                "CREATE SERVER IF NOT EXISTS "
            } else {
                "CREATE SERVER "
            });
            r.ident(&stmt.servername)?;
            if !stmt.servertype.is_empty() {
                r.text(" TYPE ");
                r.literal(&stmt.servertype)?;
            }
            if !stmt.version.is_empty() {
                r.text(" VERSION ");
                r.literal(&stmt.version)?;
            }
            r.text(" FOREIGN DATA WRAPPER ");
            r.ident(&stmt.fdwname)?;
            generic_options(r, &stmt.options, false)?;
        }
        NodeRef::AlterForeignServerStmt(stmt) => {
            r.text("ALTER SERVER ");
            r.ident(&stmt.servername)?;
            if stmt.has_version {
                r.text(" VERSION ");
                if stmt.version.is_empty() {
                    r.text("NULL");
                } else {
                    r.literal(&stmt.version)?;
                }
            } else if !stmt.version.is_empty() || stmt.options.is_empty() {
                return Err(unsupported("invalid ALTER SERVER"));
            }
            generic_options(r, &stmt.options, true)?;
        }
        NodeRef::CreateUserMappingStmt(stmt) => {
            r.text(if stmt.if_not_exists {
                "CREATE USER MAPPING IF NOT EXISTS FOR "
            } else {
                "CREATE USER MAPPING FOR "
            });
            user_mapping(r, stmt.user.as_ref(), &stmt.servername)?;
            generic_options(r, &stmt.options, false)?;
        }
        NodeRef::AlterUserMappingStmt(stmt) => {
            if stmt.options.is_empty() {
                return Err(unsupported("empty ALTER USER MAPPING"));
            }
            r.text("ALTER USER MAPPING FOR ");
            user_mapping(r, stmt.user.as_ref(), &stmt.servername)?;
            generic_options(r, &stmt.options, true)?;
        }
        NodeRef::DropUserMappingStmt(stmt) => {
            r.text(if stmt.missing_ok {
                "DROP USER MAPPING IF EXISTS FOR "
            } else {
                "DROP USER MAPPING FOR "
            });
            user_mapping(r, stmt.user.as_ref(), &stmt.servername)?;
        }
        NodeRef::ImportForeignSchemaStmt(stmt) => {
            use p::ImportForeignSchemaType as T;
            r.text("IMPORT FOREIGN SCHEMA ");
            r.ident(&stmt.remote_schema)?;
            match T::try_from(stmt.list_type) {
                Ok(T::FdwImportSchemaAll) if stmt.table_list.is_empty() => {}
                Ok(kind @ (T::FdwImportSchemaLimitTo | T::FdwImportSchemaExcept)) => {
                    r.text(if kind == T::FdwImportSchemaLimitTo {
                        " LIMIT TO ("
                    } else {
                        " EXCEPT ("
                    });
                    relation_list(r, &stmt.table_list, true)?;
                    r.text(")");
                }
                _ => return Err(unsupported("invalid IMPORT FOREIGN SCHEMA list")),
            }
            r.text(" FROM SERVER ");
            r.ident(&stmt.server_name)?;
            r.text(" INTO ");
            r.ident(&stmt.local_schema)?;
            generic_options(r, &stmt.options, false)?;
        }
        NodeRef::CreatePublicationStmt(stmt) => {
            r.text("CREATE PUBLICATION ");
            r.ident(&stmt.pubname)?;
            match (stmt.for_all_tables, stmt.pubobjects.is_empty()) {
                (true, true) => r.text(" FOR ALL TABLES"),
                (false, true) => {}
                (false, false) => {
                    r.text(" FOR ");
                    publication_objects(r, &stmt.pubobjects)?;
                }
                (true, false) => return Err(unsupported("invalid publication")),
            }
            opt_definition(r, &stmt.options)?;
        }
        NodeRef::AlterPublicationStmt(stmt) => {
            use p::AlterPublicationAction as A;
            if stmt.for_all_tables {
                return Err(unsupported("invalid ALTER PUBLICATION"));
            }
            r.text("ALTER PUBLICATION ");
            r.ident(&stmt.pubname)?;
            let action = A::try_from(stmt.action).map_err(|_| unsupported("publication action"))?;
            if !stmt.options.is_empty() {
                if action != A::ApAddObjects || !stmt.pubobjects.is_empty() {
                    return Err(unsupported("invalid ALTER PUBLICATION"));
                }
                r.text(" SET ");
                definition(r, &stmt.options)?;
            } else {
                r.text(match action {
                    A::ApAddObjects => " ADD ",
                    A::ApDropObjects => " DROP ",
                    A::ApSetObjects => " SET ",
                    A::Undefined => return Err(unsupported("invalid ALTER PUBLICATION")),
                });
                publication_objects(r, &stmt.pubobjects)?;
            }
        }
        NodeRef::CreateSubscriptionStmt(stmt) => {
            r.text("CREATE SUBSCRIPTION ");
            r.ident(&stmt.subname)?;
            r.text(" CONNECTION ");
            r.literal(&stmt.conninfo)?;
            r.text(" PUBLICATION ");
            name_list(r, &stmt.publication)?;
            opt_definition(r, &stmt.options)?;
        }
        NodeRef::AlterSubscriptionStmt(stmt) => alter_subscription(r, stmt)?,
        NodeRef::DropSubscriptionStmt(stmt) => {
            r.text(if stmt.missing_ok {
                "DROP SUBSCRIPTION IF EXISTS "
            } else {
                "DROP SUBSCRIPTION "
            });
            r.ident(&stmt.subname)?;
            drop_behavior(r, stmt.behavior)?;
        }
        NodeRef::CreateStatsStmt(stmt) => create_statistics(r, stmt)?,
        NodeRef::AlterStatsStmt(stmt) => {
            r.text(if stmt.missing_ok {
                "ALTER STATISTICS IF EXISTS "
            } else {
                "ALTER STATISTICS "
            });
            r.names(&stmt.defnames)?;
            r.text(" SET STATISTICS ");
            match stmt.stxstattarget.as_deref() {
                None => r.text("DEFAULT"),
                Some(target) => {
                    let NodeRef::Integer(value) = node_ref(target)? else {
                        return Err(unsupported("invalid statistics target"));
                    };
                    r.owned(signed_int(value.ival.into())?);
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn transaction<'a>(r: &mut Render<'a>, stmt: &'a p::TransactionStmt) -> Result<()> {
    use p::TransactionStmtKind as K;
    let kind = K::try_from(stmt.kind).map_err(|_| unsupported("transaction kind"))?;
    let options = !stmt.options.is_empty();
    let savepoint = !stmt.savepoint_name.is_empty();
    let gid = !stmt.gid.is_empty();
    // Which fields each kind may set: options, chain, savepoint, gid.
    let shape = match kind {
        K::TransStmtBegin | K::TransStmtStart => (true, false, false, false),
        K::TransStmtCommit | K::TransStmtRollback => (false, true, false, false),
        K::TransStmtSavepoint | K::TransStmtRelease | K::TransStmtRollbackTo => {
            (false, false, true, false)
        }
        K::TransStmtPrepare | K::TransStmtCommitPrepared | K::TransStmtRollbackPrepared => {
            (false, false, false, true)
        }
        K::Undefined => return Err(unsupported("transaction kind")),
    };
    if (options && !shape.0)
        || (stmt.chain && !shape.1)
        || savepoint != shape.2
        || (gid && !shape.3)
    {
        return Err(unsupported("invalid transaction statement"));
    }
    match kind {
        K::TransStmtBegin | K::TransStmtStart => {
            r.text(if kind == K::TransStmtBegin {
                "BEGIN"
            } else {
                "START TRANSACTION"
            });
            if options {
                r.text(" ");
                transaction_modes(r, &stmt.options)?;
            }
        }
        K::TransStmtCommit | K::TransStmtRollback => {
            r.text(if kind == K::TransStmtCommit {
                "COMMIT"
            } else {
                "ROLLBACK"
            });
            if stmt.chain {
                r.text(" AND CHAIN");
            }
        }
        K::TransStmtSavepoint | K::TransStmtRelease | K::TransStmtRollbackTo => {
            r.text(match kind {
                K::TransStmtSavepoint => "SAVEPOINT ",
                K::TransStmtRelease => "RELEASE SAVEPOINT ",
                _ => "ROLLBACK TO SAVEPOINT ",
            });
            r.ident(&stmt.savepoint_name)?;
        }
        _ => {
            // The global transaction id is an Sconst; '' is a valid id.
            r.text(match kind {
                K::TransStmtPrepare => "PREPARE TRANSACTION ",
                K::TransStmtCommitPrepared => "COMMIT PREPARED ",
                _ => "ROLLBACK PREPARED ",
            });
            r.literal(&stmt.gid)?;
        }
    }
    Ok(())
}

/// `PreparableStmt`.
fn preparable<'a>(r: &mut Render<'a>, query: NodeRef<'a>) -> Result<()> {
    if !matches!(
        query,
        NodeRef::SelectStmt(_)
            | NodeRef::InsertStmt(_)
            | NodeRef::UpdateStmt(_)
            | NodeRef::DeleteStmt(_)
            | NodeRef::MergeStmt(_)
    ) {
        return Err(unsupported("statement that cannot be prepared"));
    }
    r.reference(query);
    Ok(())
}

fn copy<'a>(r: &mut Render<'a>, stmt: &'a p::CopyStmt) -> Result<()> {
    r.text("COPY ");
    match (&stmt.relation, stmt.query.as_deref()) {
        (Some(rel), None) => {
            relation(r, rel, false)?;
            if !stmt.attlist.is_empty() {
                r.text(" (");
                name_list(r, &stmt.attlist)?;
                r.text(")");
            }
            r.text(if stmt.is_from { " FROM " } else { " TO " });
        }
        (None, Some(query)) => {
            if stmt.is_from || !stmt.attlist.is_empty() || stmt.where_clause.is_some() {
                return Err(unsupported("invalid COPY query"));
            }
            r.text("(");
            preparable(r, node_ref(query)?)?;
            r.text(") TO ");
        }
        _ => return Err(unsupported("invalid COPY source")),
    }
    if stmt.is_program {
        r.text("PROGRAM ");
        r.literal(&stmt.filename)?;
    } else if stmt.filename.is_empty() {
        r.text(if stmt.is_from { "STDIN" } else { "STDOUT" });
    } else {
        r.literal(&stmt.filename)?;
    }
    copy_options(r, &stmt.options)?;
    if let Some(condition) = stmt.where_clause.as_deref() {
        if !stmt.is_from {
            return Err(unsupported("COPY TO with WHERE"));
        }
        r.text(" WHERE ");
        r.value(condition)?;
    }
    Ok(())
}

/// The old `copy_opt_list` makes Boolean values that the parenthesized
/// list cannot spell, so those lists keep the old syntax.
fn copy_options(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    if nodes.is_empty() {
        return Ok(());
    }
    let elems = nodes.iter().map(def_elem).collect::<Result<Vec<_>>>()?;
    let old_style = elems.iter().any(|elem| {
        matches!(
            elem.arg.as_deref().map(node_ref),
            Some(Ok(NodeRef::Boolean(_)))
        )
    });
    if old_style {
        r.text(" WITH");
        for elem in elems {
            let arg = elem.arg.as_deref().map(node_ref).transpose()?;
            match (elem.defname.as_str(), arg) {
                ("format", Some(NodeRef::String(value))) if value.sval == "binary" => {
                    r.text(" BINARY");
                }
                ("format", Some(NodeRef::String(value))) if value.sval == "csv" => {
                    r.text(" CSV");
                }
                ("freeze", Some(NodeRef::Boolean(value))) if value.boolval => r.text(" FREEZE"),
                ("header", Some(NodeRef::Boolean(value))) if value.boolval => r.text(" HEADER"),
                (
                    name @ ("delimiter" | "null" | "quote" | "escape" | "encoding"),
                    Some(NodeRef::String(value)),
                ) => {
                    r.text(match name {
                        "delimiter" => " DELIMITER ",
                        "null" => " NULL ",
                        "quote" => " QUOTE ",
                        "escape" => " ESCAPE ",
                        _ => " ENCODING ",
                    });
                    r.literal(&value.sval)?;
                }
                (name @ ("force_quote" | "force_not_null" | "force_null"), Some(arg)) => {
                    r.text(match name {
                        "force_quote" => " FORCE QUOTE ",
                        "force_not_null" => " FORCE NOT NULL ",
                        _ => " FORCE NULL ",
                    });
                    match arg {
                        NodeRef::AStar(_) => r.text("*"),
                        NodeRef::List(columns) => name_list(r, &columns.items)?,
                        _ => return Err(unsupported("invalid COPY option")),
                    }
                }
                _ => return Err(unsupported("invalid COPY option")),
            }
        }
        return Ok(());
    }
    r.text(" WITH (");
    for (index, elem) in elems.into_iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        r.ident(&elem.defname)?;
        let Some(arg) = elem.arg.as_deref() else {
            continue;
        };
        r.text(" ");
        match node_ref(arg)? {
            NodeRef::String(value) => r.literal(&value.sval)?,
            NodeRef::AStar(_) => r.text("*"),
            NodeRef::List(items) => {
                if items.items.is_empty() {
                    return Err(unsupported("empty COPY option list"));
                }
                r.text("(");
                for (index, item) in items.items.iter().enumerate() {
                    if index != 0 {
                        r.text(", ");
                    }
                    r.literal(string(item)?)?;
                }
                r.text(")");
            }
            _ => numeric(r, arg)?,
        }
    }
    r.text(")");
    Ok(())
}

fn reindex<'a>(r: &mut Render<'a>, stmt: &'a p::ReindexStmt) -> Result<()> {
    use p::ReindexObjectType as K;
    r.text("REINDEX ");
    if !stmt.params.is_empty() {
        utility_options(r, &stmt.params)?;
        r.text(" ");
    }
    match K::try_from(stmt.kind) {
        Ok(kind @ (K::ReindexObjectIndex | K::ReindexObjectTable)) if stmt.name.is_empty() => {
            r.text(if kind == K::ReindexObjectIndex {
                "INDEX "
            } else {
                "TABLE "
            });
            relation(
                r,
                required(stmt.relation.as_ref(), "missing relation")?,
                false,
            )?;
        }
        Ok(K::ReindexObjectSchema) if stmt.relation.is_none() && !stmt.name.is_empty() => {
            r.text("SCHEMA ");
            r.ident(&stmt.name)?;
        }
        Ok(kind @ (K::ReindexObjectSystem | K::ReindexObjectDatabase))
            if stmt.relation.is_none() =>
        {
            r.text(if kind == K::ReindexObjectSystem {
                "SYSTEM"
            } else {
                "DATABASE"
            });
            if !stmt.name.is_empty() {
                r.text(" ");
                r.ident(&stmt.name)?;
            }
        }
        _ => return Err(unsupported("invalid REINDEX")),
    }
    Ok(())
}

// PostgreSQL's CURSOR_OPT_* bits that DECLARE can set.
const CURSOR_BINARY: i32 = 0x0001;
const CURSOR_SCROLL: i32 = 0x0002;
const CURSOR_NO_SCROLL: i32 = 0x0004;
const CURSOR_INSENSITIVE: i32 = 0x0008;
const CURSOR_ASENSITIVE: i32 = 0x0010;
const CURSOR_HOLD: i32 = 0x0020;
const CURSOR_FAST_PLAN: i32 = 0x0100;

fn declare_cursor<'a>(r: &mut Render<'a>, stmt: &'a p::DeclareCursorStmt) -> Result<()> {
    let options = stmt.options;
    let known = CURSOR_BINARY
        | CURSOR_SCROLL
        | CURSOR_NO_SCROLL
        | CURSOR_INSENSITIVE
        | CURSOR_ASENSITIVE
        | CURSOR_HOLD
        | CURSOR_FAST_PLAN;
    if options & CURSOR_FAST_PLAN == 0 || options & !known != 0 {
        return Err(unsupported("invalid cursor options"));
    }
    r.text("DECLARE ");
    r.ident(&stmt.portalname)?;
    for (bit, text) in [
        (CURSOR_BINARY, " BINARY"),
        (CURSOR_ASENSITIVE, " ASENSITIVE"),
        (CURSOR_INSENSITIVE, " INSENSITIVE"),
        (CURSOR_NO_SCROLL, " NO SCROLL"),
        (CURSOR_SCROLL, " SCROLL"),
    ] {
        if options & bit != 0 {
            r.text(text);
        }
    }
    r.text(if options & CURSOR_HOLD != 0 {
        " CURSOR WITH HOLD FOR "
    } else {
        " CURSOR FOR "
    });
    let query = node_ref(required(stmt.query.as_deref(), "missing cursor query")?)?;
    if !matches!(query, NodeRef::SelectStmt(_)) {
        return Err(unsupported("cursor query is not SELECT"));
    }
    r.reference(query);
    Ok(())
}

fn fetch(r: &mut Render<'_>, stmt: &p::FetchStmt) -> Result<()> {
    use p::FetchDirection as D;
    r.text(if stmt.ismove { "MOVE " } else { "FETCH " });
    let all = stmt.how_many == i64::MAX;
    match D::try_from(stmt.direction) {
        Ok(D::FetchForward) if all => r.text("FORWARD ALL"),
        Ok(D::FetchBackward) if all => r.text("BACKWARD ALL"),
        Ok(direction) => {
            r.text(match direction {
                D::FetchForward => "FORWARD ",
                D::FetchBackward => "BACKWARD ",
                D::FetchAbsolute => "ABSOLUTE ",
                D::FetchRelative => "RELATIVE ",
                D::Undefined => return Err(unsupported("invalid FETCH direction")),
            });
            r.owned(signed_int(stmt.how_many)?);
        }
        Err(_) => return Err(unsupported("invalid FETCH direction")),
    }
    r.text(" FROM ");
    r.ident(&stmt.portalname)
}

/// `createdb_opt_list`: `name = value`, where value DEFAULT is no node.
fn createdb_options(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    r.text(" WITH");
    for node in nodes {
        let elem = def_elem(node)?;
        r.text(" ");
        // createdb_opt_name takes any IDENT; a quoted keyword is one.
        strict_ident(r, &elem.defname)?;
        r.text(" = ");
        match elem.arg.as_deref() {
            None => r.text("DEFAULT"),
            Some(arg) => match node_ref(arg)? {
                NodeRef::String(value) => r.literal(&value.sval)?,
                _ => numeric(r, arg)?,
            },
        }
    }
    Ok(())
}

/// `fdw_options`: HANDLER and VALIDATOR, each a name or NO.
fn fdw_options(r: &mut Render<'_>, nodes: &[p::Node]) -> Result<()> {
    for node in nodes {
        let elem = def_elem(node)?;
        let label = match elem.defname.as_str() {
            "handler" => "HANDLER",
            "validator" => "VALIDATOR",
            _ => return Err(unsupported("invalid foreign data wrapper option")),
        };
        r.text(" ");
        match elem.arg.as_deref() {
            None => {
                r.text("NO ");
                r.text(label);
            }
            Some(arg) => {
                r.text(label);
                r.text(" ");
                r.names(list(arg)?)?;
            }
        }
    }
    Ok(())
}

fn user_mapping(r: &mut Render<'_>, user: Option<&p::RoleSpec>, server: &str) -> Result<()> {
    role_spec(r, required(user, "missing user")?)?;
    r.text(" SERVER ");
    r.ident(server)
}

fn publication_objects<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    use p::PublicationObjSpecType as T;
    if nodes.is_empty() {
        return Err(unsupported("empty publication object list"));
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::PublicationObjSpec(spec) = node_ref(node)? else {
            return Err(unsupported("invalid publication object"));
        };
        match (T::try_from(spec.pubobjtype), &spec.pubtable) {
            (Ok(T::PublicationobjTable), Some(table)) if spec.name.is_empty() => {
                r.text("TABLE ");
                relation(r, required(table.relation.as_ref(), "missing table")?, true)?;
                if !table.columns.is_empty() {
                    r.text(" (");
                    name_list(r, &table.columns)?;
                    r.text(")");
                }
                if let Some(condition) = table.where_clause.as_deref() {
                    r.text(" WHERE (");
                    r.value(condition)?;
                    r.text(")");
                }
            }
            (Ok(T::PublicationobjTablesInSchema), None) if !spec.name.is_empty() => {
                r.text("TABLES IN SCHEMA ");
                r.ident(&spec.name)?;
            }
            (Ok(T::PublicationobjTablesInCurSchema), None) if spec.name.is_empty() => {
                r.text("TABLES IN SCHEMA CURRENT_SCHEMA");
            }
            _ => return Err(unsupported("invalid publication object")),
        }
    }
    Ok(())
}

fn alter_subscription<'a>(r: &mut Render<'a>, stmt: &'a p::AlterSubscriptionStmt) -> Result<()> {
    use p::AlterSubscriptionType as K;
    let kind = K::try_from(stmt.kind).map_err(|_| unsupported("subscription action"))?;
    let conninfo = !stmt.conninfo.is_empty();
    let publications = !stmt.publication.is_empty();
    r.text("ALTER SUBSCRIPTION ");
    r.ident(&stmt.subname)?;
    match kind {
        K::AlterSubscriptionOptions | K::AlterSubscriptionSkip if !conninfo && !publications => {
            r.text(if kind == K::AlterSubscriptionSkip {
                " SKIP "
            } else {
                " SET "
            });
            definition(r, &stmt.options)?;
        }
        // CONNECTION takes an Sconst; '' is valid there.
        K::AlterSubscriptionConnection if !publications && stmt.options.is_empty() => {
            r.text(" CONNECTION ");
            r.literal(&stmt.conninfo)?;
        }
        K::AlterSubscriptionRefresh if !conninfo && !publications => {
            r.text(" REFRESH PUBLICATION");
            opt_definition(r, &stmt.options)?;
        }
        K::AlterSubscriptionAddPublication
        | K::AlterSubscriptionDropPublication
        | K::AlterSubscriptionSetPublication
            if !conninfo =>
        {
            r.text(match kind {
                K::AlterSubscriptionAddPublication => " ADD PUBLICATION ",
                K::AlterSubscriptionDropPublication => " DROP PUBLICATION ",
                _ => " SET PUBLICATION ",
            });
            name_list(r, &stmt.publication)?;
            opt_definition(r, &stmt.options)?;
        }
        K::AlterSubscriptionEnabled if !conninfo && !publications => {
            let [option] = stmt.options.as_slice() else {
                return Err(unsupported("invalid ENABLE"));
            };
            let elem = def_elem(option)?;
            if elem.defname != "enabled" {
                return Err(unsupported("invalid ENABLE"));
            }
            r.text(if super::boolean(elem.arg.as_deref())? {
                " ENABLE"
            } else {
                " DISABLE"
            });
        }
        _ => return Err(unsupported("invalid ALTER SUBSCRIPTION")),
    }
    Ok(())
}

fn create_statistics<'a>(r: &mut Render<'a>, stmt: &'a p::CreateStatsStmt) -> Result<()> {
    if !stmt.stxcomment.is_empty() || stmt.transformed {
        return Err(unsupported("analyzed CREATE STATISTICS"));
    }
    r.text("CREATE STATISTICS ");
    if stmt.if_not_exists {
        r.text("IF NOT EXISTS ");
        r.names(&stmt.defnames)?;
        r.text(" ");
    } else if !stmt.defnames.is_empty() {
        r.names(&stmt.defnames)?;
        r.text(" ");
    }
    if !stmt.stat_types.is_empty() {
        r.text("(");
        name_list(r, &stmt.stat_types)?;
        r.text(") ");
    }
    r.text("ON ");
    if stmt.exprs.is_empty() {
        return Err(unsupported("CREATE STATISTICS without columns"));
    }
    for (index, node) in stmt.exprs.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::StatsElem(elem) = node_ref(node)? else {
            return Err(unsupported("invalid statistics element"));
        };
        match (elem.name.is_empty(), elem.expr.as_deref()) {
            (false, None) => r.ident(&elem.name)?,
            (true, Some(expr)) => {
                r.text("(");
                r.value(expr)?;
                r.text(")");
            }
            _ => return Err(unsupported("invalid statistics element")),
        }
    }
    r.text(" FROM ");
    if stmt.relations.is_empty() {
        return Err(unsupported("CREATE STATISTICS without tables"));
    }
    r.table_items(&stmt.relations)
}

/// The object of COMMENT ON, or of SECURITY LABEL ON when `label`.
pub(super) fn object<'a>(
    r: &mut Render<'a>,
    objtype: i32,
    node: &'a p::Node,
    label: bool,
) -> Result<()> {
    use p::ObjectType as O;
    let objtype = O::try_from(objtype).map_err(|_| unsupported("object type"))?;
    // object_type_any_name, object_type_name, then the special forms.
    let any_name = match objtype {
        O::ObjectTable => Some("TABLE "),
        O::ObjectSequence => Some("SEQUENCE "),
        O::ObjectView => Some("VIEW "),
        O::ObjectMatview => Some("MATERIALIZED VIEW "),
        O::ObjectIndex => Some("INDEX "),
        O::ObjectForeignTable => Some("FOREIGN TABLE "),
        O::ObjectCollation => Some("COLLATION "),
        O::ObjectConversion => Some("CONVERSION "),
        O::ObjectStatisticExt => Some("STATISTICS "),
        O::ObjectTsparser => Some("TEXT SEARCH PARSER "),
        O::ObjectTsdictionary => Some("TEXT SEARCH DICTIONARY "),
        O::ObjectTstemplate => Some("TEXT SEARCH TEMPLATE "),
        O::ObjectTsconfiguration => Some("TEXT SEARCH CONFIGURATION "),
        O::ObjectColumn => Some("COLUMN "),
        _ => None,
    };
    if let Some(keyword) = any_name {
        r.text(keyword);
        return r.names(list(node)?);
    }
    let name = match objtype {
        O::ObjectAccessMethod => Some("ACCESS METHOD "),
        O::ObjectEventTrigger => Some("EVENT TRIGGER "),
        O::ObjectExtension => Some("EXTENSION "),
        O::ObjectFdw => Some("FOREIGN DATA WRAPPER "),
        O::ObjectLanguage => Some("LANGUAGE "),
        O::ObjectPublication => Some("PUBLICATION "),
        O::ObjectSchema => Some("SCHEMA "),
        O::ObjectForeignServer => Some("SERVER "),
        O::ObjectDatabase => Some("DATABASE "),
        O::ObjectRole => Some("ROLE "),
        O::ObjectSubscription => Some("SUBSCRIPTION "),
        O::ObjectTablespace => Some("TABLESPACE "),
        _ => None,
    };
    if let Some(keyword) = name {
        r.text(keyword);
        return r.ident(string(node)?);
    }
    let with_args = |node: &'a p::Node| match node_ref(node) {
        Ok(NodeRef::ObjectWithArgs(value)) => Ok(value),
        _ => Err(unsupported("expected object with arguments")),
    };
    match objtype {
        O::ObjectType | O::ObjectDomain => {
            r.text(if objtype == O::ObjectType {
                "TYPE "
            } else {
                "DOMAIN "
            });
            type_node(r, node)?;
        }
        O::ObjectAggregate => {
            r.text("AGGREGATE ");
            aggregate_with_argtypes(r, with_args(node)?)?;
        }
        O::ObjectFunction | O::ObjectProcedure | O::ObjectRoutine => {
            r.text(match objtype {
                O::ObjectFunction => "FUNCTION ",
                O::ObjectProcedure => "PROCEDURE ",
                _ => "ROUTINE ",
            });
            function_with_argtypes(r, with_args(node)?)?;
        }
        O::ObjectLargeobject if is_numeric(node) => {
            r.text("LARGE OBJECT ");
            numeric(r, node)?;
        }
        _ if label => return Err(unsupported("invalid SECURITY LABEL object")),
        O::ObjectOperator => {
            r.text("OPERATOR ");
            operator_with_argtypes(r, with_args(node)?)?;
        }
        O::ObjectTabconstraint | O::ObjectPolicy | O::ObjectRule | O::ObjectTrigger => {
            let items = list(node)?;
            let (last, table) = items
                .split_last()
                .ok_or_else(|| unsupported("missing object name"))?;
            if table.is_empty() {
                return Err(unsupported("missing object table"));
            }
            r.text(match objtype {
                O::ObjectTabconstraint => "CONSTRAINT ",
                O::ObjectPolicy => "POLICY ",
                O::ObjectRule => "RULE ",
                _ => "TRIGGER ",
            });
            r.ident(string(last)?)?;
            r.text(" ON ");
            r.names(table)?;
        }
        O::ObjectDomconstraint => {
            let [domain, name] = list(node)? else {
                return Err(unsupported("invalid domain constraint"));
            };
            let NodeRef::TypeName(domain) = node_ref(domain)? else {
                return Err(unsupported("invalid domain constraint"));
            };
            // makeTypeNameFromNameList: names only.
            if domain.setof
                || domain.pct_type
                || !domain.typmods.is_empty()
                || !domain.array_bounds.is_empty()
                || domain.type_oid != 0
                || domain.typemod != -1
            {
                return Err(unsupported("invalid domain constraint"));
            }
            r.text("CONSTRAINT ");
            r.ident(string(name)?)?;
            r.text(" ON DOMAIN ");
            r.names(&domain.names)?;
        }
        O::ObjectTransform => {
            let [ty, language] = list(node)? else {
                return Err(unsupported("invalid transform"));
            };
            r.text("TRANSFORM FOR ");
            type_node(r, ty)?;
            r.text(" LANGUAGE ");
            r.ident(string(language)?)?;
        }
        O::ObjectOpclass | O::ObjectOpfamily => {
            let items = list(node)?;
            let (method, name) = items
                .split_first()
                .ok_or_else(|| unsupported("missing access method"))?;
            r.text(if objtype == O::ObjectOpclass {
                "OPERATOR CLASS "
            } else {
                "OPERATOR FAMILY "
            });
            r.names(name)?;
            r.text(" USING ");
            r.ident(string(method)?)?;
        }
        O::ObjectCast => {
            let [source, target] = list(node)? else {
                return Err(unsupported("invalid cast"));
            };
            r.text("CAST (");
            type_node(r, source)?;
            r.text(" AS ");
            type_node(r, target)?;
            r.text(")");
        }
        _ => return Err(unsupported("invalid COMMENT object")),
    }
    Ok(())
}
