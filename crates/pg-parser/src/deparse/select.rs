//! Raw PG17 SELECT syntax. Child rendering is always deferred to the heap work stack.
use super::{ident::operator, node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf as p;
use crate::NodeRef;

fn required<'a>(node: &'a Option<Box<p::Node>>, what: &'static str) -> Result<&'a p::Node> {
    node.as_deref().ok_or_else(|| unsupported(what))
}

fn identifiers<'a>(r: &mut Render<'a>, nodes: &'a [p::Node]) -> Result<()> {
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        match node_ref(node)? {
            NodeRef::String(s) => r.ident(&s.sval)?,
            _ => return Err(unsupported("identifier list")),
        }
    }
    Ok(())
}

fn alias<'a>(r: &mut Render<'a>, a: &'a Option<p::Alias>) -> Result<()> {
    if let Some(a) = a {
        r.text(" AS ");
        r.reference(a.to_ref());
    }
    Ok(())
}

fn relation_name<'a>(r: &mut Render<'a>, v: &'a p::RangeVar) -> Result<()> {
    if !v.catalogname.is_empty() {
        r.ident(&v.catalogname)?;
        r.text(".");
    }
    if !v.schemaname.is_empty() {
        r.ident(&v.schemaname)?;
        r.text(".");
    }
    if v.relname.is_empty() || (!v.catalogname.is_empty() && v.schemaname.is_empty()) {
        return Err(unsupported("empty relation name"));
    }
    r.ident(&v.relname)
}

fn clause<'a>(r: &mut Render<'a>, prefix: &'static str, nodes: &'a [p::Node]) -> Result<()> {
    if !nodes.is_empty() {
        r.text(prefix);
        r.nodes(nodes, ", ")?;
    }
    Ok(())
}

fn select<'a>(r: &mut Render<'a>, s: &'a p::SelectStmt) -> Result<()> {
    use p::{LimitOption as L, SetOperation as S};
    let op = S::try_from(s.op).map_err(|_| unsupported("SELECT set operation"))?;
    let limit = L::try_from(s.limit_option).map_err(|_| unsupported("SELECT limit option"))?;
    if matches!(op, S::Undefined)
        || !matches!(limit, L::Default | L::Count | L::WithTies)
        || (s.group_distinct && s.group_clause.is_empty())
        || (limit == L::WithTies && (s.limit_count.is_none() || s.sort_clause.is_empty()))
        || (limit == L::Default && (s.limit_count.is_some() || s.limit_offset.is_some()))
        || (limit == L::Count && s.limit_count.is_none() && s.limit_offset.is_none())
        || (!s.distinct_clause.is_empty() && s.target_list.is_empty())
    {
        return Err(unsupported("inconsistent SELECT flags"));
    }
    for target in &s.target_list {
        if !matches!(node_ref(target)?, NodeRef::ResTarget(_)) {
            return Err(unsupported("SELECT target kind"));
        }
    }
    for from in &s.from_clause {
        if !matches!(
            node_ref(from)?,
            NodeRef::RangeVar(_)
                | NodeRef::JoinExpr(_)
                | NodeRef::RangeSubselect(_)
                | NodeRef::RangeFunction(_)
                | NodeRef::RangeTableFunc(_)
                | NodeRef::RangeTableSample(_)
                | NodeRef::JsonTable(_)
        ) {
            return Err(unsupported("SELECT FROM kind"));
        }
    }
    for sort in &s.sort_clause {
        if !matches!(node_ref(sort)?, NodeRef::SortBy(_)) {
            return Err(unsupported("SELECT ORDER BY kind"));
        }
    }
    for lock in &s.locking_clause {
        let NodeRef::LockingClause(lock) = node_ref(lock)? else {
            return Err(unsupported("SELECT locking kind"));
        };
        if limit == L::WithTies && lock.wait_policy == p::LockWaitPolicy::LockWaitSkip as i32 {
            return Err(unsupported("WITH TIES with SKIP LOCKED"));
        }
    }
    if let Some(w) = &s.with_clause {
        r.reference(w.to_ref());
        r.text(" ");
    }
    if op != S::SetopNone {
        if !s.target_list.is_empty()
            || !s.distinct_clause.is_empty()
            || s.into_clause.is_some()
            || !s.from_clause.is_empty()
            || s.where_clause.is_some()
            || !s.group_clause.is_empty()
            || s.having_clause.is_some()
            || !s.window_clause.is_empty()
            || !s.values_lists.is_empty()
        {
            return Err(unsupported("set operation has simple SELECT fields"));
        }
        let left = s
            .larg
            .as_deref()
            .ok_or_else(|| unsupported("set operation left branch"))?;
        let right = s
            .rarg
            .as_deref()
            .ok_or_else(|| unsupported("set operation right branch"))?;
        // Parenthesize both branches, including nested operations and local ORDER/LIMIT.
        r.text("(");
        r.reference(left.to_ref());
        r.text(")");
        r.text(match op {
            S::SetopUnion => " UNION ",
            S::SetopIntersect => " INTERSECT ",
            S::SetopExcept => " EXCEPT ",
            _ => return Err(unsupported("set operation")),
        });
        if s.all {
            r.text("ALL ");
        }
        r.text("(");
        r.reference(right.to_ref());
        r.text(")");
    } else {
        if s.larg.is_some() || s.rarg.is_some() || s.all {
            return Err(unsupported("simple SELECT set flags"));
        }
        if !s.values_lists.is_empty() {
            if !s.target_list.is_empty()
                || !s.distinct_clause.is_empty()
                || s.into_clause.is_some()
                || !s.from_clause.is_empty()
                || s.where_clause.is_some()
                || !s.group_clause.is_empty()
                || s.having_clause.is_some()
                || !s.window_clause.is_empty()
            {
                return Err(unsupported("VALUES has SELECT clauses"));
            }
            r.text("VALUES ");
            for (i, row) in s.values_lists.iter().enumerate() {
                let NodeRef::List(row) = node_ref(row)? else {
                    return Err(unsupported("VALUES row"));
                };
                if row.items.is_empty() {
                    return Err(unsupported("VALUES row width"));
                }
                if i != 0 {
                    r.text(", ");
                }
                r.text("(");
                r.nodes(&row.items, ", ")?;
                r.text(")");
            }
        } else {
            r.text("SELECT");
            if !s.distinct_clause.is_empty() {
                if matches!(s.distinct_clause.as_slice(), [p::Node { node: None }]) {
                    r.text(" DISTINCT");
                } else {
                    r.text(" DISTINCT ON (");
                    r.nodes(&s.distinct_clause, ", ")?;
                    r.text(")");
                }
            }
            if !s.target_list.is_empty() {
                r.text(" ");
                r.nodes(&s.target_list, ", ")?;
            }
            if let Some(into) = &s.into_clause {
                r.text(" INTO ");
                // SELECT INTO is narrower than CREATE TABLE AS's IntoClause.
                if !into.col_names.is_empty()
                    || !into.access_method.is_empty()
                    || !into.options.is_empty()
                    || into.on_commit != p::OnCommitAction::OncommitNoop as i32
                    || !into.table_space_name.is_empty()
                    || into.view_query.is_some()
                    || into.skip_data
                {
                    return Err(unsupported("SELECT INTO options"));
                }
                let rel = into
                    .rel
                    .as_ref()
                    .ok_or_else(|| unsupported("SELECT INTO relation"))?;
                if rel.alias.is_some() || !rel.inh {
                    return Err(unsupported("SELECT INTO relation flags"));
                }
                r.text(match rel.relpersistence.as_str() {
                    "p" => "",
                    "t" => "TEMPORARY ",
                    "u" => "UNLOGGED ",
                    _ => return Err(unsupported("SELECT INTO persistence")),
                });
                relation_name(r, rel)?;
            }
            clause(r, " FROM ", &s.from_clause)?;
            if let Some(w) = &s.where_clause {
                r.text(" WHERE ");
                r.value(w)?;
            }
            if !s.group_clause.is_empty() {
                r.text(if s.group_distinct {
                    " GROUP BY DISTINCT "
                } else {
                    " GROUP BY "
                });
                r.nodes(&s.group_clause, ", ")?;
            }
            if let Some(h) = &s.having_clause {
                r.text(" HAVING ");
                r.value(h)?;
            }
            if !s.window_clause.is_empty() {
                r.text(" WINDOW ");
                for (i, node) in s.window_clause.iter().enumerate() {
                    let NodeRef::WindowDef(w) = node_ref(node)? else {
                        return Err(unsupported("WINDOW definition"));
                    };
                    if w.name.is_empty() {
                        return Err(unsupported("unnamed WINDOW definition"));
                    }
                    if i != 0 {
                        r.text(", ");
                    }
                    r.ident(&w.name)?;
                    r.text(" AS ");
                    window(r, w)?;
                }
            }
        }
    }
    clause(r, " ORDER BY ", &s.sort_clause)?;
    if let Some(offset) = &s.limit_offset {
        r.text(" OFFSET (");
        r.value(offset)?;
        r.text(")");
    }
    if let Some(count) = &s.limit_count {
        if limit == L::WithTies {
            r.text(" FETCH FIRST (");
            r.value(count)?;
            r.text(") ROWS WITH TIES");
        } else {
            r.text(" LIMIT (");
            r.value(count)?;
            r.text(")");
        }
    }
    for lock in &s.locking_clause {
        r.text(" ");
        r.node(lock)?;
    }
    Ok(())
}

fn join<'a>(r: &mut Render<'a>, j: &'a p::JoinExpr) -> Result<()> {
    use p::JoinType as J;
    let kind = J::try_from(j.jointype).map_err(|_| unsupported("join type"))?;
    if j.rtindex != 0
        || (j.is_natural && (!j.using_clause.is_empty() || j.quals.is_some()))
        || (!j.using_clause.is_empty() && j.quals.is_some())
        || (j.join_using_alias.is_some() && j.using_clause.is_empty())
    {
        return Err(unsupported("join flags"));
    }
    let cross = !j.is_natural && j.using_clause.is_empty() && j.quals.is_none();
    if cross && kind != J::JoinInner {
        return Err(unsupported("outer join without condition"));
    }
    r.text("(");
    r.node(required(&j.larg, "join left")?)?;
    if j.is_natural {
        r.text(" NATURAL");
    }
    r.text(match kind {
        J::JoinInner if cross => " CROSS JOIN ",
        J::JoinInner => " JOIN ",
        J::JoinLeft => " LEFT JOIN ",
        J::JoinFull => " FULL JOIN ",
        J::JoinRight => " RIGHT JOIN ",
        _ => return Err(unsupported("raw join type")),
    });
    r.node(required(&j.rarg, "join right")?)?;
    if !j.using_clause.is_empty() {
        r.text(" USING (");
        identifiers(r, &j.using_clause)?;
        r.text(")");
        if let Some(a) = &j.join_using_alias {
            if !a.colnames.is_empty() {
                return Err(unsupported("join USING alias columns"));
            }
            r.text(" AS ");
            r.ident(&a.aliasname)?;
        }
    }
    if let Some(q) = &j.quals {
        r.text(" ON ");
        r.node(q)?;
    }
    r.text(")");
    alias(r, &j.alias)
}

// PG17 parsenodes.h FRAMEOPTION_* bits, not protobuf enum ordinals.
const NONDEFAULT: i32 = 0x00001;
const RANGE: i32 = 0x00002;
const ROWS: i32 = 0x00004;
const GROUPS: i32 = 0x00008;
const BETWEEN: i32 = 0x00010;
const START_MASK: i32 = 0x00aa0;
const END_MASK: i32 = 0x01540;
const EXCLUDE_MASK: i32 = 0x38000;
const DEFAULT_FRAME: i32 = RANGE | 0x20 | 0x400;

fn bound<'a>(r: &mut Render<'a>, bits: i32, offset: &'a Option<Box<p::Node>>) -> Result<()> {
    match bits {
        0x20 if offset.is_none() => r.text("UNBOUNDED PRECEDING"),
        0x80 if offset.is_none() => r.text("UNBOUNDED FOLLOWING"),
        0x200 if offset.is_none() => r.text("CURRENT ROW"),
        0x800 | 0x2000 => {
            r.text("(");
            r.node(required(offset, "window offset")?)?;
            r.text(")");
            r.text(if bits == 0x800 {
                " PRECEDING"
            } else {
                " FOLLOWING"
            });
        }
        _ => return Err(unsupported("window frame bound")),
    }
    Ok(())
}

fn window<'a>(r: &mut Render<'a>, w: &'a p::WindowDef) -> Result<()> {
    for sort in &w.order_clause {
        if !matches!(node_ref(sort)?, NodeRef::SortBy(_)) {
            return Err(unsupported("window ORDER BY kind"));
        }
    }
    let f = w.frame_options;
    if f & !0x3ffff != 0 {
        return Err(unsupported("unknown window frame flags"));
    }
    let start = f & (START_MASK | 0x2000);
    let end = (f & (END_MASK | 0x4000)) >> 1;
    if f & NONDEFAULT == 0 {
        if f != DEFAULT_FRAME || w.start_offset.is_some() || w.end_offset.is_some() {
            return Err(unsupported("default window frame flags"));
        }
    } else {
        let mode = f & (RANGE | ROWS | GROUPS);
        if !matches!(mode, RANGE | ROWS | GROUPS)
            || !matches!(start, 0x20 | 0x200 | 0x800 | 0x2000)
            || !matches!(end, 0x80 | 0x200 | 0x800 | 0x2000)
            || (f & BETWEEN == 0 && (end != 0x200 || start == 0x2000))
            || (start == 0x200 && end == 0x800)
            || (start == 0x2000 && matches!(end, 0x200 | 0x800))
            || !matches!(f & EXCLUDE_MASK, 0 | 0x8000 | 0x10000 | 0x20000)
        {
            return Err(unsupported("inconsistent window frame flags"));
        }
    }
    r.text("(");
    if !w.refname.is_empty() {
        r.ident(&w.refname)?;
        r.text(" ");
    }
    if !w.partition_clause.is_empty() {
        r.text("PARTITION BY ");
        r.nodes(&w.partition_clause, ", ")?;
        r.text(" ");
    }
    if !w.order_clause.is_empty() {
        r.text("ORDER BY ");
        r.nodes(&w.order_clause, ", ")?;
        r.text(" ");
    }
    if f & NONDEFAULT != 0 {
        r.text(match f & (RANGE | ROWS | GROUPS) {
            RANGE => "RANGE ",
            ROWS => "ROWS ",
            GROUPS => "GROUPS ",
            _ => return Err(unsupported("window frame mode")),
        });
        if f & BETWEEN != 0 {
            r.text("BETWEEN ");
        }
        bound(r, start, &w.start_offset)?;
        if f & BETWEEN != 0 {
            r.text(" AND ");
            bound(r, end, &w.end_offset)?;
        } else if w.end_offset.is_some() {
            return Err(unsupported("window end offset"));
        }
        r.text(match f & EXCLUDE_MASK {
            0 => "",
            0x8000 => " EXCLUDE CURRENT ROW",
            0x10000 => " EXCLUDE GROUP",
            0x20000 => " EXCLUDE TIES",
            _ => return Err(unsupported("window exclusion")),
        });
    }
    r.text(")");
    Ok(())
}

fn function_columns<'a>(r: &mut Render<'a>, columns: &'a [p::Node]) -> Result<()> {
    for (i, column) in columns.iter().enumerate() {
        let NodeRef::ColumnDef(c) = node_ref(column)? else {
            return Err(unsupported("range column definition"));
        };
        if c.colname.is_empty()
            || !c.compression.is_empty()
            || c.inhcount != 0
            || !c.is_local
            || c.is_not_null
            || c.is_from_type
            || !c.storage.is_empty()
            || !c.storage_name.is_empty()
            || c.raw_default.is_some()
            || c.cooked_default.is_some()
            || !c.identity.is_empty()
            || c.identity_sequence.is_some()
            || !c.generated.is_empty()
            || c.coll_oid != 0
            || !c.constraints.is_empty()
            || !c.fdwoptions.is_empty()
        {
            return Err(unsupported("range column definition fields"));
        }
        if i != 0 {
            r.text(", ");
        }
        r.ident(&c.colname)?;
        r.text(" ");
        r.reference(
            c.type_name
                .as_ref()
                .ok_or_else(|| unsupported("range column type"))?
                .to_ref(),
        );
        if let Some(coll) = &c.coll_clause {
            if coll.arg.is_some() {
                return Err(unsupported("range column collation expression"));
            }
            r.text(" COLLATE ");
            r.names(&coll.collname)?;
        }
    }
    Ok(())
}

fn range_function<'a>(r: &mut Render<'a>, f: &'a p::RangeFunction) -> Result<()> {
    if f.functions.is_empty() || (!f.is_rowsfrom && f.functions.len() != 1) {
        return Err(unsupported("range function count"));
    }
    if f.lateral {
        r.text("LATERAL ");
    }
    if f.is_rowsfrom {
        r.text("ROWS FROM (");
    }
    for (i, item) in f.functions.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::List(pair) = node_ref(item)? else {
            return Err(unsupported("range function pair"));
        };
        let [expr, defs] = pair.items.as_slice() else {
            return Err(unsupported("range function pair length"));
        };
        r.node(expr)?;
        if defs.node.is_some() {
            let NodeRef::List(defs) = node_ref(defs)? else {
                return Err(unsupported("range function column list"));
            };
            if !f.is_rowsfrom || defs.items.is_empty() {
                return Err(unsupported("range function column definitions"));
            }
            r.text(" AS (");
            function_columns(r, &defs.items)?;
            r.text(")");
        }
    }
    if f.is_rowsfrom {
        r.text(")");
    }
    if f.ordinality {
        r.text(" WITH ORDINALITY");
    }
    if f.coldeflist.is_empty() {
        alias(r, &f.alias)?;
    } else {
        r.text(" AS ");
        if let Some(a) = &f.alias {
            if !a.colnames.is_empty() {
                return Err(unsupported("range function alias and definitions"));
            }
            r.ident(&a.aliasname)?;
        }
        r.text("(");
        function_columns(r, &f.coldeflist)?;
        r.text(")");
    }
    Ok(())
}

// JSON helpers are expanded in their table context; the expression dispatcher
// deliberately rejects them as standalone expressions.
fn json_format(r: &mut Render<'_>, f: &p::JsonFormat) -> Result<()> {
    if f.format_type == p::JsonFormatType::JsFormatDefault as i32 {
        if f.encoding != p::JsonEncoding::JsEncDefault as i32 {
            return Err(unsupported("JSON_TABLE default encoding"));
        }
        return Ok(());
    }
    if f.format_type != p::JsonFormatType::JsFormatJson as i32 {
        return Err(unsupported("JSON_TABLE format"));
    }
    r.text(" FORMAT JSON");
    r.text(match p::JsonEncoding::try_from(f.encoding) {
        Ok(p::JsonEncoding::JsEncDefault) => "",
        Ok(p::JsonEncoding::JsEncUtf8) => " ENCODING UTF8",
        Ok(p::JsonEncoding::JsEncUtf16) => " ENCODING UTF16",
        Ok(p::JsonEncoding::JsEncUtf32) => " ENCODING UTF32",
        _ => return Err(unsupported("JSON_TABLE encoding")),
    });
    Ok(())
}

fn json_value<'a>(r: &mut Render<'a>, v: &'a p::JsonValueExpr) -> Result<()> {
    if v.formatted_expr.is_some() {
        return Err(unsupported("analyzed JSON_TABLE value"));
    }
    r.expr(required(&v.raw_expr, "JSON_TABLE raw value")?)?;
    json_format(
        r,
        v.format
            .as_ref()
            .ok_or_else(|| unsupported("JSON_TABLE value format"))?,
    )
}

fn json_behavior<'a>(r: &mut Render<'a>, b: &'a p::JsonBehavior) -> Result<()> {
    use p::JsonBehaviorType as B;
    if b.coerce {
        return Err(unsupported("analyzed JSON_TABLE behavior"));
    }
    let kind = B::try_from(b.btype).map_err(|_| unsupported("JSON_TABLE behavior"))?;
    if kind == B::JsonBehaviorDefault {
        r.text("DEFAULT ");
        r.expr(required(&b.expr, "JSON_TABLE default value")?)?;
    } else {
        if b.expr.is_some() {
            return Err(unsupported("JSON_TABLE behavior expression"));
        }
        r.text(match kind {
            B::JsonBehaviorNull => "NULL",
            B::JsonBehaviorError => "ERROR",
            B::JsonBehaviorEmpty => "EMPTY",
            B::JsonBehaviorTrue => "TRUE",
            B::JsonBehaviorFalse => "FALSE",
            B::JsonBehaviorUnknown => "UNKNOWN",
            B::JsonBehaviorEmptyArray => "EMPTY ARRAY",
            B::JsonBehaviorEmptyObject => "EMPTY OBJECT",
            _ => return Err(unsupported("JSON_TABLE behavior kind")),
        });
    }
    Ok(())
}

fn json_columns(columns: &[p::Node]) -> Result<()> {
    if columns.is_empty() {
        return Err(unsupported("JSON_TABLE columns"));
    }
    for column in columns {
        if !matches!(node_ref(column)?, NodeRef::JsonTableColumn(_)) {
            return Err(unsupported("JSON_TABLE column kind"));
        }
    }
    Ok(())
}

fn json_path<'a>(r: &mut Render<'a>, path: &'a p::JsonTablePathSpec, nested: bool) -> Result<()> {
    let value = required(&path.string, "JSON_TABLE path string")?;
    let NodeRef::AConst(p::AConst {
        isnull: false,
        val: Some(p::a_const::Val::Sval(_)),
        ..
    }) = node_ref(value)?
    else {
        return Err(unsupported("JSON_TABLE path string kind"));
    };
    r.node(value)?;
    if !path.name.is_empty() {
        // The root stores the position of AS. NESTED PATH stores the
        // identifier's position instead.
        if nested {
            r.text(" AS ");
            r.position(path.name_location)?;
        } else {
            r.position(path.name_location)?;
            r.text("AS ");
        }
        r.ident(&path.name)?;
    } else if path.name_location != -1 {
        return Err(unsupported("unnamed JSON_TABLE path location"));
    }
    Ok(())
}

fn json_column<'a>(r: &mut Render<'a>, c: &'a p::JsonTableColumn) -> Result<()> {
    use p::JsonTableColumnType as C;
    let kind = C::try_from(c.coltype).map_err(|_| unsupported("JSON_TABLE column kind"))?;
    if kind == C::JtcNested {
        if !c.name.is_empty()
            || c.type_name.is_some()
            || c.columns.is_empty()
            || c.format.is_some()
            || c.wrapper != p::JsonWrapper::JswUnspec as i32
            || c.quotes != p::JsonQuotes::JsQuotesUnspec as i32
            || c.on_empty.is_some()
            || c.on_error.is_some()
        {
            return Err(unsupported("nested JSON_TABLE column flags"));
        }
        json_columns(&c.columns)?;
        r.text("NESTED ");
        json_path(
            r,
            c.pathspec
                .as_deref()
                .ok_or_else(|| unsupported("nested JSON_TABLE path"))?,
            true,
        )?;
        r.text(" COLUMNS (");
        r.nodes(&c.columns, ", ")?;
        r.text(")");
        return Ok(());
    }
    if c.name.is_empty() || !c.columns.is_empty() {
        return Err(unsupported("JSON_TABLE column name/children"));
    }
    r.ident(&c.name)?;
    if kind == C::JtcForOrdinality {
        if c.type_name.is_some()
            || c.pathspec.is_some()
            || c.format.is_some()
            || c.wrapper != p::JsonWrapper::JswUnspec as i32
            || c.quotes != p::JsonQuotes::JsQuotesUnspec as i32
            || c.on_empty.is_some()
            || c.on_error.is_some()
        {
            return Err(unsupported("JSON_TABLE ordinality flags"));
        }
        r.text(" FOR ORDINALITY");
        return Ok(());
    }
    if !matches!(kind, C::JtcRegular | C::JtcExists | C::JtcFormatted) {
        return Err(unsupported("JSON_TABLE column kind"));
    }
    r.text(" ");
    r.reference(
        c.type_name
            .as_ref()
            .ok_or_else(|| unsupported("JSON_TABLE column type"))?
            .to_ref(),
    );
    let format = c
        .format
        .as_ref()
        .ok_or_else(|| unsupported("JSON_TABLE column format"))?;
    if kind == C::JtcFormatted {
        if format.format_type != p::JsonFormatType::JsFormatJson as i32 {
            return Err(unsupported("JSON_TABLE explicit format"));
        }
        json_format(r, format)?;
    } else if format.format_type != p::JsonFormatType::JsFormatDefault as i32
        || format.encoding != p::JsonEncoding::JsEncDefault as i32
    {
        return Err(unsupported("JSON_TABLE default format"));
    }
    if kind == C::JtcExists {
        r.text(" EXISTS");
    }
    if let Some(path) = &c.pathspec {
        if !path.name.is_empty() {
            return Err(unsupported("JSON_TABLE column path name"));
        }
        r.text(" PATH ");
        r.reference(path.to_ref());
    }
    if kind == C::JtcExists {
        if c.wrapper != p::JsonWrapper::JswNone as i32
            || c.quotes != p::JsonQuotes::JsQuotesUnspec as i32
            || c.on_empty.is_some()
        {
            return Err(unsupported("JSON_TABLE EXISTS flags"));
        }
    } else {
        r.text(
            match p::JsonWrapper::try_from(c.wrapper)
                .map_err(|_| unsupported("JSON_TABLE wrapper"))?
            {
                p::JsonWrapper::JswUnspec => "",
                p::JsonWrapper::JswNone => " WITHOUT WRAPPER",
                p::JsonWrapper::JswConditional => " WITH CONDITIONAL WRAPPER",
                p::JsonWrapper::JswUnconditional => " WITH UNCONDITIONAL WRAPPER",
                _ => return Err(unsupported("JSON_TABLE wrapper")),
            },
        );
        r.text(
            match p::JsonQuotes::try_from(c.quotes).map_err(|_| unsupported("JSON_TABLE quotes"))? {
                p::JsonQuotes::JsQuotesUnspec => "",
                p::JsonQuotes::JsQuotesKeep => " KEEP QUOTES",
                p::JsonQuotes::JsQuotesOmit => " OMIT QUOTES",
                _ => return Err(unsupported("JSON_TABLE quotes")),
            },
        );
        if let Some(b) = &c.on_empty {
            r.text(" ");
            json_behavior(r, b)?;
            r.text(" ON EMPTY");
        }
    }
    if let Some(b) = &c.on_error {
        r.text(" ");
        json_behavior(r, b)?;
        r.text(" ON ERROR");
    }
    Ok(())
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::SelectStmt(s) => select(r, s)?,
        NodeRef::ResTarget(t) => {
            if !t.indirection.is_empty() {
                return Err(unsupported("SELECT target indirection"));
            }
            r.value(required(&t.val, "SELECT target expression")?)?;
            if !t.name.is_empty() {
                r.text(" AS ");
                r.ident(&t.name)?;
            }
        }
        NodeRef::Alias(a) => {
            if a.aliasname.is_empty() {
                return Err(unsupported("empty alias"));
            }
            r.ident(&a.aliasname)?;
            if !a.colnames.is_empty() {
                r.text("(");
                identifiers(r, &a.colnames)?;
                r.text(")");
            }
        }
        NodeRef::RangeVar(v) => {
            if v.relpersistence != "p" {
                return Err(unsupported("range persistence"));
            }
            if !v.inh {
                r.text("ONLY ");
            }
            relation_name(r, v)?;
            alias(r, &v.alias)?;
        }
        NodeRef::RangeSubselect(s) => {
            if s.lateral {
                r.text("LATERAL ");
            }
            let query = required(&s.subquery, "range subquery")?;
            if !matches!(node_ref(query)?, NodeRef::SelectStmt(_)) {
                return Err(unsupported("range non-SELECT subquery"));
            }
            r.text("(");
            r.node(query)?;
            r.text(")");
            alias(r, &s.alias)?;
        }
        NodeRef::JoinExpr(j) => join(r, j)?,
        NodeRef::RangeFunction(f) => range_function(r, f)?,
        NodeRef::RangeTableSample(s) => {
            if s.method.is_empty() || s.args.is_empty() {
                return Err(unsupported("TABLESAMPLE method/arguments"));
            }
            let relation = required(&s.relation, "TABLESAMPLE relation")?;
            if !matches!(node_ref(relation)?, NodeRef::RangeVar(_)) {
                return Err(unsupported("TABLESAMPLE non-relation"));
            }
            r.node(relation)?;
            r.text(" TABLESAMPLE ");
            r.names(&s.method)?;
            r.text("(");
            r.nodes(&s.args, ", ")?;
            r.text(")");
            if let Some(repeat) = &s.repeatable {
                r.text(" REPEATABLE (");
                r.node(repeat)?;
                r.text(")");
            }
        }
        NodeRef::SortBy(s) => {
            r.expr(required(&s.node, "ORDER BY expression")?)?;
            let dir =
                p::SortByDir::try_from(s.sortby_dir).map_err(|_| unsupported("sort direction"))?;
            if dir != p::SortByDir::SortbyUsing && !s.use_op.is_empty() {
                return Err(unsupported("sort operator without USING"));
            }
            r.text(match dir {
                p::SortByDir::SortbyDefault => "",
                p::SortByDir::SortbyAsc => " ASC",
                p::SortByDir::SortbyDesc => " DESC",
                p::SortByDir::SortbyUsing => " USING ",
                _ => return Err(unsupported("sort direction")),
            });
            if dir == p::SortByDir::SortbyUsing {
                operator(r, &s.use_op, false)?;
            }
            r.text(
                match p::SortByNulls::try_from(s.sortby_nulls)
                    .map_err(|_| unsupported("sort null order"))?
                {
                    p::SortByNulls::SortbyNullsDefault => "",
                    p::SortByNulls::SortbyNullsFirst => " NULLS FIRST",
                    p::SortByNulls::SortbyNullsLast => " NULLS LAST",
                    _ => return Err(unsupported("sort null order")),
                },
            );
        }
        NodeRef::GroupingSet(g) => {
            use p::GroupingSetKind as G;
            if matches!(g.kind, kind if kind == G::GroupingSetRollup as i32 || kind == G::GroupingSetCube as i32)
            {
                for item in &g.content {
                    if matches!(node_ref(item)?, NodeRef::GroupingSet(_)) {
                        return Err(unsupported("grouping set in ROLLUP/CUBE expression list"));
                    }
                }
            }
            r.text(
                match G::try_from(g.kind).map_err(|_| unsupported("grouping set kind"))? {
                    G::GroupingSetEmpty if g.content.is_empty() => "(",
                    G::GroupingSetRollup if !g.content.is_empty() => "ROLLUP (",
                    G::GroupingSetCube if !g.content.is_empty() => "CUBE (",
                    G::GroupingSetSets if !g.content.is_empty() => "GROUPING SETS (",
                    _ => return Err(unsupported("grouping set shape")),
                },
            );
            r.nodes(&g.content, ", ")?;
            r.text(")");
        }
        NodeRef::WindowDef(w) => {
            if w.name.is_empty() {
                window(r, w)?;
            } else {
                if !w.refname.is_empty()
                    || !w.partition_clause.is_empty()
                    || !w.order_clause.is_empty()
                    || w.frame_options != DEFAULT_FRAME
                    || w.start_offset.is_some()
                    || w.end_offset.is_some()
                {
                    return Err(unsupported("named window reference flags"));
                }
                r.ident(&w.name)?;
            }
        }
        NodeRef::LockingClause(l) => {
            r.text(
                match p::LockClauseStrength::try_from(l.strength)
                    .map_err(|_| unsupported("lock strength"))?
                {
                    p::LockClauseStrength::LcsForkeyshare => "FOR KEY SHARE",
                    p::LockClauseStrength::LcsForshare => "FOR SHARE",
                    p::LockClauseStrength::LcsFornokeyupdate => "FOR NO KEY UPDATE",
                    p::LockClauseStrength::LcsForupdate => "FOR UPDATE",
                    _ => return Err(unsupported("lock strength")),
                },
            );
            if !l.locked_rels.is_empty() {
                r.text(" OF ");
                for (i, rel) in l.locked_rels.iter().enumerate() {
                    let NodeRef::RangeVar(v) = node_ref(rel)? else {
                        return Err(unsupported("locked relation"));
                    };
                    if v.alias.is_some() || !v.inh || v.relpersistence != "p" {
                        return Err(unsupported("locked relation flags"));
                    }
                    if i != 0 {
                        r.text(", ");
                    }
                    relation_name(r, v)?;
                }
            }
            r.text(
                match p::LockWaitPolicy::try_from(l.wait_policy)
                    .map_err(|_| unsupported("lock wait policy"))?
                {
                    p::LockWaitPolicy::LockWaitBlock => "",
                    p::LockWaitPolicy::LockWaitSkip => " SKIP LOCKED",
                    p::LockWaitPolicy::LockWaitError => " NOWAIT",
                    _ => return Err(unsupported("lock wait policy")),
                },
            );
        }
        NodeRef::WithClause(w) => {
            if w.ctes.is_empty() {
                return Err(unsupported("empty WITH"));
            }
            for cte in &w.ctes {
                if !matches!(node_ref(cte)?, NodeRef::CommonTableExpr(_)) {
                    return Err(unsupported("WITH item kind"));
                }
            }
            r.text(if w.recursive {
                "WITH RECURSIVE "
            } else {
                "WITH "
            });
            r.nodes(&w.ctes, ", ")?;
        }
        NodeRef::CommonTableExpr(c) => {
            if c.cterecursive
                || c.cterefcount != 0
                || !c.ctecolnames.is_empty()
                || !c.ctecoltypes.is_empty()
                || !c.ctecoltypmods.is_empty()
                || !c.ctecolcollations.is_empty()
            {
                return Err(unsupported("analyzed CTE"));
            }
            r.ident(&c.ctename)?;
            if !c.aliascolnames.is_empty() {
                r.text("(");
                identifiers(r, &c.aliascolnames)?;
                r.text(")");
            }
            r.text(
                match p::CteMaterialize::try_from(c.ctematerialized)
                    .map_err(|_| unsupported("CTE materialization"))?
                {
                    p::CteMaterialize::Default => " AS (",
                    p::CteMaterialize::Always => " AS MATERIALIZED (",
                    p::CteMaterialize::Never => " AS NOT MATERIALIZED (",
                    _ => return Err(unsupported("CTE materialization")),
                },
            );
            let query = required(&c.ctequery, "CTE query")?;
            if !matches!(
                node_ref(query)?,
                NodeRef::SelectStmt(_)
                    | NodeRef::InsertStmt(_)
                    | NodeRef::UpdateStmt(_)
                    | NodeRef::DeleteStmt(_)
                    | NodeRef::MergeStmt(_)
            ) {
                return Err(unsupported("CTE query kind"));
            }
            r.node(query)?;
            r.text(")");
            if let Some(s) = &c.search_clause {
                r.text(" ");
                r.reference(s.to_ref());
            }
            if let Some(s) = &c.cycle_clause {
                r.text(" ");
                r.reference(s.to_ref());
            }
        }
        NodeRef::CtesearchClause(s) => {
            if s.search_col_list.is_empty() {
                return Err(unsupported("CTE SEARCH columns"));
            }
            r.text(if s.search_breadth_first {
                "SEARCH BREADTH FIRST BY "
            } else {
                "SEARCH DEPTH FIRST BY "
            });
            identifiers(r, &s.search_col_list)?;
            r.text(" SET ");
            r.ident(&s.search_seq_column)?;
        }
        NodeRef::CtecycleClause(c) => {
            if c.cycle_col_list.is_empty()
                || c.cycle_mark_type != 0
                || c.cycle_mark_typmod != 0
                || c.cycle_mark_collation != 0
                || c.cycle_mark_neop != 0
            {
                return Err(unsupported("CTE CYCLE fields"));
            }
            r.text("CYCLE ");
            identifiers(r, &c.cycle_col_list)?;
            r.text(" SET ");
            r.ident(&c.cycle_mark_column)?;
            r.text(" TO ");
            r.node(required(&c.cycle_mark_value, "CTE cycle mark")?)?;
            r.text(" DEFAULT ");
            r.node(required(&c.cycle_mark_default, "CTE cycle default")?)?;
            r.text(" USING ");
            r.ident(&c.cycle_path_column)?;
        }
        NodeRef::RangeTableFunc(t) => {
            if t.columns.is_empty() {
                return Err(unsupported("XMLTABLE columns"));
            }
            for column in &t.columns {
                if !matches!(node_ref(column)?, NodeRef::RangeTableFuncCol(_)) {
                    return Err(unsupported("XMLTABLE column kind"));
                }
            }
            if t.lateral {
                r.text("LATERAL ");
            }
            r.text("XMLTABLE(");
            if !t.namespaces.is_empty() {
                r.text("XMLNAMESPACES(");
                for (i, ns) in t.namespaces.iter().enumerate() {
                    let NodeRef::ResTarget(ns) = node_ref(ns)? else {
                        return Err(unsupported("XML namespace"));
                    };
                    if !ns.indirection.is_empty() {
                        return Err(unsupported("XML namespace indirection"));
                    }
                    if i != 0 {
                        r.text(", ");
                    }
                    if ns.name.is_empty() {
                        r.text("DEFAULT ");
                    }
                    r.node(required(&ns.val, "XML namespace value")?)?;
                    if !ns.name.is_empty() {
                        r.text(" AS ");
                        r.ident(&ns.name)?;
                    }
                }
                r.text("), ");
            }
            r.expr(required(&t.rowexpr, "XMLTABLE row expression")?)?;
            r.text(" PASSING ");
            r.expr(required(&t.docexpr, "XMLTABLE document")?)?;
            r.text(" COLUMNS ");
            r.nodes(&t.columns, ", ")?;
            r.text(")");
            alias(r, &t.alias)?;
        }
        NodeRef::RangeTableFuncCol(c) => {
            r.ident(&c.colname)?;
            if c.for_ordinality {
                if c.type_name.is_some()
                    || c.is_not_null
                    || c.colexpr.is_some()
                    || c.coldefexpr.is_some()
                {
                    return Err(unsupported("XMLTABLE ordinality flags"));
                }
                r.text(" FOR ORDINALITY");
            } else {
                r.text(" ");
                r.reference(
                    c.type_name
                        .as_ref()
                        .ok_or_else(|| unsupported("XMLTABLE column type"))?
                        .to_ref(),
                );
                if let Some(path) = &c.colexpr {
                    r.text(" PATH ");
                    r.expr(path)?;
                }
                if let Some(default) = &c.coldefexpr {
                    r.text(" DEFAULT ");
                    r.expr(default)?;
                }
                if c.is_not_null {
                    r.text(" NOT NULL");
                }
            }
        }
        NodeRef::JsonTable(t) => {
            json_columns(&t.columns)?;
            for arg in &t.passing {
                if !matches!(node_ref(arg)?, NodeRef::JsonArgument(_)) {
                    return Err(unsupported("JSON_TABLE passing kind"));
                }
            }
            if t.lateral {
                r.text("LATERAL ");
            }
            r.text("JSON_TABLE(");
            json_value(
                r,
                t.context_item
                    .as_deref()
                    .ok_or_else(|| unsupported("JSON_TABLE context"))?,
            )?;
            r.text(", ");
            r.reference(
                t.pathspec
                    .as_deref()
                    .ok_or_else(|| unsupported("JSON_TABLE path"))?
                    .to_ref(),
            );
            if !t.passing.is_empty() {
                r.text(" PASSING ");
                for (i, arg) in t.passing.iter().enumerate() {
                    if i != 0 {
                        r.text(", ");
                    }
                    let NodeRef::JsonArgument(arg) = node_ref(arg)? else {
                        return Err(unsupported("JSON_TABLE passing kind"));
                    };
                    json_value(
                        r,
                        arg.val
                            .as_deref()
                            .ok_or_else(|| unsupported("JSON_TABLE passing value"))?,
                    )?;
                    r.text(" AS ");
                    r.ident(&arg.name)?;
                }
            }
            r.text(" COLUMNS (");
            r.nodes(&t.columns, ", ")?;
            r.text(")");
            if let Some(b) = &t.on_error {
                r.text(" ");
                json_behavior(r, b)?;
                r.text(" ON ERROR");
            }
            r.text(")");
            alias(r, &t.alias)?;
        }
        NodeRef::JsonTablePathSpec(path) => json_path(r, path, false)?,
        NodeRef::JsonTableColumn(c) => json_column(r, c)?,
        _ => return Ok(false),
    }
    Ok(true)
}
