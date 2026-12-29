//! Raw INSERT, UPDATE, DELETE, and MERGE statements, including CTE bodies.

use super::{ident, node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf as p;
use crate::NodeRef;

fn required<'a, T>(value: Option<&'a T>, name: &str) -> Result<&'a T> {
    value.ok_or_else(|| unsupported(name))
}

fn with_clause<'a>(r: &mut Render<'a>, with: Option<&'a p::WithClause>) {
    if let Some(with) = with {
        r.reference(with.to_ref());
        r.text(" ");
    }
}

fn relation<'a>(r: &mut Render<'a>, value: Option<&'a p::RangeVar>) -> Result<()> {
    let value = required(value, "missing write relation")?;
    if value
        .alias
        .as_ref()
        .is_some_and(|alias| !alias.colnames.is_empty())
    {
        return Err(unsupported("write relation column alias list"));
    }
    r.reference(value.to_ref());
    Ok(())
}

fn returning<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    if !nodes.is_empty() {
        r.text(" RETURNING ");
        r.targets(nodes)?;
    }
    Ok(())
}

fn from_clause<'a>(r: &mut Render<'a>, label: &'static str, nodes: &'a [p::Node]) -> Result<()> {
    if !nodes.is_empty() {
        r.text(label);
        r.table_items(nodes)?;
    }
    Ok(())
}

fn condition<'a>(
    r: &mut Render<'a>,
    label: &'static str,
    value: Option<&'a p::Node>,
) -> Result<()> {
    if let Some(value) = value {
        r.text(label);
        r.value(value)?;
    }
    Ok(())
}

fn where_or_current<'a>(r: &mut Render<'a>, value: Option<&'a p::Node>) -> Result<()> {
    if let Some(value) = value {
        if let NodeRef::CurrentOfExpr(current) = node_ref(value)? {
            r.text(" WHERE ");
            return cursor(r, current);
        }
    }
    condition(r, " WHERE ", value)
}

fn cursor<'a>(r: &mut Render<'a>, cursor: &'a p::CurrentOfExpr) -> Result<()> {
    if cursor.xpr.is_some() || cursor.cvarno != 0 || cursor.cursor_param != 0 {
        return Err(unsupported("analyzed cursor reference"));
    }
    r.text("CURRENT OF ");
    r.ident(&cursor.cursor_name)
}

fn target(node: &p::Node) -> Result<&p::ResTarget> {
    match node_ref(node)? {
        NodeRef::ResTarget(target) => Ok(target),
        _ => Err(unsupported("invalid write target")),
    }
}

fn column<'a>(r: &mut Render<'a>, target: &'a p::ResTarget) -> Result<()> {
    r.ident(&target.name)?;
    for (i, field) in target.indirection.iter().enumerate() {
        match node_ref(field)? {
            NodeRef::String(field) => {
                r.text(".");
                r.ident(&field.sval)?;
            }
            // The raw grammar's check_indirection allows `.*` only last.
            NodeRef::AStar(_) if i + 1 == target.indirection.len() => r.text(".*"),
            NodeRef::AIndices(index)
                if index.is_slice || (index.lidx.is_none() && index.uidx.is_some()) =>
            {
                r.text("[");
                if let Some(lower) = &index.lidx {
                    r.value(lower)?;
                }
                if index.is_slice {
                    r.text(":");
                }
                if let Some(upper) = &index.uidx {
                    r.value(upper)?;
                }
                r.text("]");
            }
            _ => return Err(unsupported("invalid write target indirection")),
        }
    }
    Ok(())
}

fn columns<'a>(r: &mut Render<'a>, cols: &'a [p::Node]) -> Result<()> {
    if !cols.is_empty() {
        r.text(" (");
        for (index, node) in cols.iter().enumerate() {
            if index > 0 {
                r.text(", ");
            }
            let target = target(node)?;
            if target.val.is_some() {
                return Err(unsupported("insert column has a value"));
            }
            column(r, target)?;
        }
        r.text(")");
    }
    Ok(())
}

fn assignments<'a>(r: &mut Render<'a>, mut targets: &'a [p::Node]) -> Result<()> {
    if targets.is_empty() {
        return Err(unsupported("empty SET list"));
    }
    while let Some((first, rest)) = targets.split_first() {
        let name = target(first)?;
        let value = required(name.val.as_deref(), "missing SET value")?;
        if let NodeRef::MultiAssignRef(multi) = node_ref(value)? {
            let width = usize::try_from(multi.ncolumns)
                .ok()
                .filter(|width| *width != 0)
                .ok_or_else(|| unsupported("invalid SET tuple width"))?;
            let (columns, remaining) = targets
                .split_at_checked(width)
                .ok_or_else(|| unsupported("incomplete SET tuple"))?;
            let source = required(multi.source.as_deref(), "missing SET tuple value")?;
            let mut duplicates = Vec::new();
            r.text("(");
            for (index, node) in columns.iter().enumerate() {
                let column_target = target(node)?;
                let value = required(column_target.val.as_deref(), "missing SET tuple member")?;
                let NodeRef::MultiAssignRef(member) = node_ref(value)? else {
                    return Err(unsupported("invalid SET tuple member"));
                };
                if usize::try_from(member.colno).ok() != Some(index + 1)
                    || member.ncolumns != multi.ncolumns
                {
                    return Err(unsupported("inconsistent SET tuple member"));
                }
                if index != 0 {
                    let duplicate =
                        required(member.source.as_deref(), "missing SET tuple member value")?;
                    duplicates.push(duplicate);
                    r.text(", ");
                }
                column(r, column_target)?;
            }
            r.text(") = ");
            r.repeated_source(source, &duplicates)?;
            targets = remaining;
        } else {
            column(r, name)?;
            r.text(" = ");
            r.value(value)?;
            targets = rest;
        }
        if !targets.is_empty() {
            r.text(", ");
        }
    }
    Ok(())
}

fn overriding(r: &mut Render<'_>, kind: i32) -> Result<()> {
    use p::OverridingKind::*;
    match p::OverridingKind::try_from(kind) {
        Ok(OverridingNotSet) => {}
        Ok(OverridingSystemValue) => r.text(" OVERRIDING SYSTEM VALUE"),
        Ok(OverridingUserValue) => r.text(" OVERRIDING USER VALUE"),
        _ => return Err(unsupported("invalid OVERRIDING kind")),
    }
    Ok(())
}

fn index_expr<'a>(r: &mut Render<'a>, index: &'a p::IndexElem) -> Result<()> {
    use p::{SortByDir as Dir, SortByNulls as Nulls};
    if !index.indexcolname.is_empty() || (index.opclass.is_empty() && !index.opclassopts.is_empty())
    {
        return Err(unsupported("invalid conflict index options"));
    }
    match (index.name.is_empty(), &index.expr) {
        (false, None) => r.ident(&index.name)?,
        (true, Some(expr)) => {
            r.text("(");
            r.value(expr)?;
            r.text(")");
        }
        _ => return Err(unsupported("invalid conflict index expression")),
    }
    if !index.collation.is_empty() {
        r.text(" COLLATE ");
        r.names(&index.collation)?;
    }
    if !index.opclass.is_empty() {
        r.text(" ");
        r.names(&index.opclass)?;
        if !index.opclassopts.is_empty() {
            r.text("(");
            for (i, option) in index.opclassopts.iter().enumerate() {
                if i > 0 {
                    r.text(", ");
                }
                index_option(r, option)?;
            }
            r.text(")");
        }
    }
    match Dir::try_from(index.ordering) {
        Ok(Dir::SortbyDefault) => {}
        Ok(Dir::SortbyAsc) => r.text(" ASC"),
        Ok(Dir::SortbyDesc) => r.text(" DESC"),
        _ => return Err(unsupported("invalid conflict ordering")),
    }
    match Nulls::try_from(index.nulls_ordering) {
        Ok(Nulls::SortbyNullsDefault) => {}
        Ok(Nulls::SortbyNullsFirst) => r.text(" NULLS FIRST"),
        Ok(Nulls::SortbyNullsLast) => r.text(" NULLS LAST"),
        _ => return Err(unsupported("invalid conflict NULLS ordering")),
    }
    Ok(())
}

fn index_option<'a>(r: &mut Render<'a>, option: &'a p::Node) -> Result<()> {
    let NodeRef::DefElem(option) = node_ref(option)? else {
        return Err(unsupported("invalid index option"));
    };
    if option.defaction != p::DefElemAction::DefelemUnspec as i32 {
        return Err(unsupported("invalid index option action"));
    }
    if !option.defnamespace.is_empty() {
        r.ident(&option.defnamespace)?;
        r.text(".");
    }
    r.ident(&option.defname)?;
    if let Some(arg) = &option.arg {
        r.text(" = ");
        match node_ref(arg)? {
            NodeRef::String(value) => r.literal(&value.sval)?,
            NodeRef::Integer(value) if value.ival != i32::MIN => {
                r.owned(value.ival.to_string());
            }
            NodeRef::Float(value) => r.owned(ident::float_spelling(&value.fval)?.into()),
            NodeRef::TypeName(name) => r.reference(name.to_ref()),
            NodeRef::List(operator) => ident::operator(r, &operator.items, false)?,
            _ => return Err(unsupported("invalid index option value")),
        }
    }
    Ok(())
}

fn conflict<'a>(r: &mut Render<'a>, conflict: &'a p::OnConflictClause) -> Result<()> {
    r.text(" ON CONFLICT");
    if let Some(infer) = &conflict.infer {
        if infer.conname.is_empty() && !infer.index_elems.is_empty() {
            r.text(" (");
            for (index, node) in infer.index_elems.iter().enumerate() {
                if index > 0 {
                    r.text(", ");
                }
                let NodeRef::IndexElem(elem) = node_ref(node)? else {
                    return Err(unsupported("invalid conflict index element"));
                };
                index_expr(r, elem)?;
            }
            r.text(")");
            condition(r, " WHERE ", infer.where_clause.as_deref())?;
        } else if !infer.conname.is_empty()
            && infer.index_elems.is_empty()
            && infer.where_clause.is_none()
        {
            r.text(" ON CONSTRAINT ");
            r.ident(&infer.conname)?;
        } else {
            return Err(unsupported("invalid conflict target"));
        }
    }
    match p::OnConflictAction::try_from(conflict.action) {
        Ok(p::OnConflictAction::OnconflictUpdate) => {
            r.text(" DO UPDATE SET ");
            assignments(r, &conflict.target_list)?;
            condition(r, " WHERE ", conflict.where_clause.as_deref())?;
        }
        Ok(p::OnConflictAction::OnconflictNothing)
            if conflict.target_list.is_empty() && conflict.where_clause.is_none() =>
        {
            r.text(" DO NOTHING");
        }
        _ => return Err(unsupported("invalid conflict action")),
    }
    Ok(())
}

fn when<'a>(r: &mut Render<'a>, when: &'a p::MergeWhenClause) -> Result<()> {
    use p::{CmdType as Cmd, MergeMatchKind as Match, OverridingKind as O};
    let kind = Match::try_from(when.match_kind).map_err(|_| unsupported("invalid MERGE match"))?;
    r.text(match kind {
        Match::MergeWhenMatched => " WHEN MATCHED",
        Match::MergeWhenNotMatchedBySource => " WHEN NOT MATCHED BY SOURCE",
        Match::MergeWhenNotMatchedByTarget => " WHEN NOT MATCHED BY TARGET",
        _ => return Err(unsupported("invalid MERGE match")),
    });
    condition(r, " AND ", when.condition.as_deref())?;
    r.text(" THEN ");
    let no_override = when.r#override == O::OverridingNotSet as i32;
    let targets_source = kind == Match::MergeWhenNotMatchedByTarget;
    match Cmd::try_from(when.command_type) {
        Ok(Cmd::CmdInsert) if targets_source && !when.values.is_empty() => {
            r.text("INSERT");
            columns(r, &when.target_list)?;
            overriding(r, when.r#override)?;
            r.text(" VALUES (");
            r.values(&when.values, ", ")?;
            r.text(")");
        }
        Ok(Cmd::CmdInsert) if targets_source && no_override && when.target_list.is_empty() => {
            r.text("INSERT DEFAULT VALUES");
        }
        Ok(Cmd::CmdUpdate) if !targets_source && no_override && when.values.is_empty() => {
            r.text("UPDATE SET ");
            assignments(r, &when.target_list)?;
        }
        Ok(command @ (Cmd::CmdDelete | Cmd::CmdNothing))
            if no_override
                && when.values.is_empty()
                && when.target_list.is_empty()
                && (!targets_source || command == Cmd::CmdNothing) =>
        {
            r.text(if command == Cmd::CmdDelete {
                "DELETE"
            } else {
                "DO NOTHING"
            });
        }
        _ => return Err(unsupported("invalid MERGE action")),
    }
    Ok(())
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::InsertStmt(statement) => {
            with_clause(r, statement.with_clause.as_ref());
            r.text("INSERT INTO ");
            let target = required(statement.relation.as_ref(), "missing insert target")?;
            if !target.inh {
                return Err(unsupported("ONLY on INSERT target"));
            }
            relation(r, Some(target))?;
            if let Some(query) = statement.select_stmt.as_deref() {
                if !matches!(node_ref(query)?, NodeRef::SelectStmt(_)) {
                    return Err(unsupported("INSERT query is not SELECT"));
                }
                columns(r, &statement.cols)?;
                overriding(r, statement.r#override)?;
                r.text(" ");
                r.node(query)?;
            } else if statement.cols.is_empty()
                && statement.r#override == p::OverridingKind::OverridingNotSet as i32
            {
                r.text(" DEFAULT VALUES");
            } else {
                return Err(unsupported("invalid DEFAULT VALUES"));
            }
            if let Some(clause) = &statement.on_conflict_clause {
                conflict(r, clause)?;
            }
            returning(r, &statement.returning_list)?;
        }
        NodeRef::UpdateStmt(statement) => {
            with_clause(r, statement.with_clause.as_ref());
            r.text("UPDATE ");
            relation(r, statement.relation.as_ref())?;
            r.text(" SET ");
            assignments(r, &statement.target_list)?;
            from_clause(r, " FROM ", &statement.from_clause)?;
            where_or_current(r, statement.where_clause.as_deref())?;
            returning(r, &statement.returning_list)?;
        }
        NodeRef::DeleteStmt(statement) => {
            with_clause(r, statement.with_clause.as_ref());
            r.text("DELETE FROM ");
            relation(r, statement.relation.as_ref())?;
            from_clause(r, " USING ", &statement.using_clause)?;
            where_or_current(r, statement.where_clause.as_deref())?;
            returning(r, &statement.returning_list)?;
        }
        NodeRef::MergeStmt(statement) => {
            with_clause(r, statement.with_clause.as_ref());
            r.text("MERGE INTO ");
            relation(r, statement.relation.as_ref())?;
            r.text(" USING ");
            r.table_item(required(
                statement.source_relation.as_deref(),
                "missing MERGE source",
            )?)?;
            r.text(" ON ");
            r.value(required(
                statement.join_condition.as_deref(),
                "missing MERGE condition",
            )?)?;
            if statement.merge_when_clauses.is_empty() {
                return Err(unsupported("empty MERGE actions"));
            }
            for action in &statement.merge_when_clauses {
                let NodeRef::MergeWhenClause(action) = node_ref(action)? else {
                    return Err(unsupported("invalid MERGE WHEN clause"));
                };
                when(r, action)?;
            }
            returning(r, &statement.returning_list)?;
        }
        NodeRef::CurrentOfExpr(value) => cursor(r, value)?,
        _ => return Ok(false),
    }
    Ok(true)
}
