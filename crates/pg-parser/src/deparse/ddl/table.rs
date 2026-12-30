//! Tables, foreign tables, ALTER TABLE, indexes, views, CREATE TABLE AS,
//! materialized views, and the column, constraint and partition clauses.
use super::{
    any_name_type, collate_clause, column_list, definition, drop_behavior, explicit_operator,
    generic_options, list, persistence, qualified_name, relation_expr, relation_name, reloptions,
    require, required, role_list, role_spec, seq_options, string, type_name, with_options,
    SeqOptions,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{self as p, AlterTableType as At, ConstrType as C, Node, ObjectType as O};
use crate::NodeRef;

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::CreateStmt(s) => create_table(r, s)?,
        NodeRef::CreateForeignTableStmt(s) => create_foreign_table(r, s)?,
        NodeRef::AlterTableStmt(s) => alter_table(r, s)?,
        NodeRef::AlterTableMoveAllStmt(s) => move_all(r, s)?,
        NodeRef::IndexStmt(s) => index(r, s)?,
        NodeRef::ViewStmt(s) => view(r, s)?,
        NodeRef::CreateTableAsStmt(s) => create_table_as(r, s)?,
        NodeRef::RefreshMatViewStmt(s) => refresh(r, s)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// Where a ColumnDef appears, which decides the fields it may carry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    /// `columnDef` of CREATE TABLE and ADD COLUMN.
    Table,
    /// `columnOptions` of a typed or partition table: no type.
    Typed,
    /// `TableFuncElement` of a composite type: name, type and collation.
    Attribute,
}

/// A ColumnDef in one of the [`Column`] positions.
pub(super) fn column_def<'a>(r: &mut Render<'a>, c: &'a p::ColumnDef, at: Column) -> Result<()> {
    let p::ColumnDef {
        colname,
        type_name: ty,
        compression,
        inhcount,
        is_local,
        is_not_null,
        is_from_type,
        storage,
        storage_name,
        raw_default,
        cooked_default,
        identity,
        identity_sequence,
        generated,
        coll_clause,
        coll_oid,
        constraints,
        fdwoptions,
        location: _,
    } = c;
    require(
        *inhcount == 0
            && *is_local
            && !is_not_null
            && !is_from_type
            && storage.is_empty()
            && raw_default.is_none()
            && cooked_default.is_none()
            && identity.is_empty()
            && identity_sequence.is_none()
            && generated.is_empty()
            && *coll_oid == 0,
        "analyzed column definition",
    )?;
    if at != Column::Table {
        require(
            compression.is_empty() && storage_name.is_empty() && fdwoptions.is_empty(),
            "column storage options",
        )?;
    }
    if at == Column::Attribute {
        require(constraints.is_empty(), "attribute constraint")?;
    }
    r.ident(colname)?;
    match (ty, at) {
        (Some(ty), Column::Table | Column::Attribute) => {
            r.text(" ");
            type_name(r, ty)?;
        }
        (None, Column::Typed) => {}
        _ => return Err(unsupported("column type")),
    }
    if !storage_name.is_empty() {
        r.text(" STORAGE ");
        name_or_default(r, storage_name)?;
    }
    if !compression.is_empty() {
        r.text(" COMPRESSION ");
        name_or_default(r, compression)?;
    }
    if !fdwoptions.is_empty() {
        r.text(" ");
        generic_options(r, fdwoptions, false)?;
    }
    if let Some(clause) = coll_clause {
        collate_clause(r, clause)?;
    }
    for constraint in constraints {
        let NodeRef::Constraint(constraint) = node_ref(constraint)? else {
            return Err(unsupported("expected column constraint"));
        };
        r.text(" ");
        self::constraint(r, constraint, Constraint::Column)?;
    }
    Ok(())
}

/// `ColId` or `DEFAULT`, as in STORAGE, COMPRESSION and SET ACCESS METHOD.
fn name_or_default(r: &mut Render<'_>, name: &str) -> Result<()> {
    if name == "default" {
        r.text("DEFAULT");
        Ok(())
    } else {
        r.ident(name)
    }
}

/// Where a Constraint appears.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Constraint {
    /// `ColConstraint`, including the bare attribute words.
    Column,
    /// `TableConstraint`.
    Table,
    /// `DomainConstraint` of ALTER DOMAIN ADD.
    Domain,
}

/// The single-character foreign key actions of `key_action`.
fn key_action(action: &str) -> Result<&'static str> {
    Ok(match action {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => return Err(unsupported("foreign key action")),
    })
}

/// A Constraint in one of the [`Constraint`] positions.
pub(super) fn constraint<'a>(
    r: &mut Render<'a>,
    c: &'a p::Constraint,
    at: Constraint,
) -> Result<()> {
    let p::Constraint {
        contype,
        conname,
        deferrable,
        initdeferred,
        skip_validation,
        initially_valid,
        is_no_inherit,
        raw_expr,
        cooked_expr,
        generated_when: when,
        inhcount,
        nulls_not_distinct,
        keys,
        including,
        exclusions,
        options,
        indexname,
        indexspace,
        reset_default_tblspc,
        access_method,
        where_clause,
        pktable,
        fk_attrs,
        pk_attrs,
        fk_matchtype,
        fk_upd_action,
        fk_del_action,
        fk_del_set_cols,
        old_conpfeqop,
        old_pktable_oid,
        location: _,
    } = c;
    let kind = C::try_from(*contype).map_err(|_| unsupported("constraint type"))?;
    require(
        cooked_expr.is_empty()
            && *inhcount == 0
            && !reset_default_tblspc
            && old_conpfeqop.is_empty()
            && *old_pktable_oid == 0,
        "analyzed constraint",
    )?;
    // Each field a kind does not use must keep its makeNode default.
    let uses_expr = matches!(kind, C::ConstrCheck | C::ConstrDefault | C::ConstrGenerated);
    let index_kind = matches!(
        kind,
        C::ConstrUnique | C::ConstrPrimary | C::ConstrExclusion
    );
    let foreign = kind == C::ConstrForeign;
    require(
        (uses_expr || raw_expr.is_none())
            && (matches!(kind, C::ConstrIdentity | C::ConstrGenerated) || when.is_empty())
            && (kind == C::ConstrUnique || !nulls_not_distinct)
            && (matches!(kind, C::ConstrUnique | C::ConstrPrimary)
                || (kind == C::ConstrNotnull && at == Constraint::Domain)
                || keys.is_empty())
            && (index_kind || (including.is_empty() && indexspace.is_empty()))
            && (kind == C::ConstrExclusion
                || (exclusions.is_empty() && access_method.is_empty() && where_clause.is_none()))
            && (index_kind || kind == C::ConstrIdentity || options.is_empty())
            && (matches!(kind, C::ConstrUnique | C::ConstrPrimary) || indexname.is_empty())
            && (foreign
                || (pktable.is_none()
                    && fk_attrs.is_empty()
                    && pk_attrs.is_empty()
                    && fk_matchtype.is_empty()
                    && fk_upd_action.is_empty()
                    && fk_del_action.is_empty()
                    && fk_del_set_cols.is_empty()))
            && (matches!(kind, C::ConstrCheck | C::ConstrForeign) || !skip_validation)
            && (kind == C::ConstrCheck
                || (kind == C::ConstrNotnull && at == Constraint::Domain)
                || !is_no_inherit),
        "constraint fields",
    )?;
    // ConstraintAttributeSpec only follows table constraints; a column
    // constraint gets separate attribute words, and CHECK is never deferrable.
    let attributes = at != Constraint::Column && (index_kind || foreign);
    require(
        (attributes || (!deferrable && !initdeferred)) && (!initdeferred || *deferrable),
        "constraint deferral",
    )?;
    let attribute_word = matches!(
        kind,
        C::ConstrAttrDeferrable
            | C::ConstrAttrNotDeferrable
            | C::ConstrAttrDeferred
            | C::ConstrAttrImmediate
    );
    if !conname.is_empty() {
        require(!attribute_word, "named constraint attribute")?;
        r.text("CONSTRAINT ");
        r.ident(conname)?;
        r.text(" ");
    }
    // initially_valid: true for column CHECK and FOREIGN KEY, !NOT VALID
    // for table and domain CHECK and FOREIGN KEY, true for domain NOT NULL.
    let valid = match (kind, at) {
        (C::ConstrCheck | C::ConstrForeign, Constraint::Column) => {
            require(!skip_validation, "column constraint NOT VALID")?;
            true
        }
        (C::ConstrCheck | C::ConstrForeign, _) => !skip_validation,
        (C::ConstrNotnull, Constraint::Domain) => true,
        _ => false,
    };
    require(*initially_valid == valid, "constraint validity")?;
    match (kind, at) {
        (C::ConstrNull, Constraint::Column) => r.text("NULL"),
        (C::ConstrNotnull, Constraint::Column) => {
            require(keys.is_empty(), "NOT NULL keys")?;
            r.text("NOT NULL");
        }
        (C::ConstrNotnull, Constraint::Domain) => {
            // DomainConstraintElem names the domain's value column.
            require(
                matches!(keys.as_slice(), [key] if matches!(string(key), Ok("value"))),
                "domain NOT NULL keys",
            )?;
            r.text("NOT NULL");
        }
        (C::ConstrCheck, Constraint::Column | Constraint::Table | Constraint::Domain) => {
            r.text("CHECK (");
            r.value(required(raw_expr, "CHECK expression")?)?;
            r.text(")");
        }
        (C::ConstrDefault, Constraint::Column) => {
            // DEFAULT takes b_expr; grouping keeps an operator expression
            // from absorbing a following constraint. A bare DEFAULT is an
            // a_expr only, so it needs its own group: DEFAULT (DEFAULT).
            let value = required(raw_expr, "DEFAULT expression")?;
            r.text("DEFAULT ");
            if let NodeRef::SetToDefault(_) = node_ref(value)? {
                r.text("(");
                r.expr(value)?;
                r.text(")");
            } else {
                r.expr(value)?;
            }
        }
        (C::ConstrIdentity, Constraint::Column) => identity(r, when, options)?,
        (C::ConstrGenerated, Constraint::Column) => {
            require(when == "a", "generated column timing")?;
            r.text("GENERATED ALWAYS AS (");
            r.value(required(raw_expr, "generation expression")?)?;
            r.text(") STORED");
        }
        (C::ConstrUnique | C::ConstrPrimary, Constraint::Column | Constraint::Table) => {
            r.text(if kind == C::ConstrUnique {
                "UNIQUE"
            } else {
                "PRIMARY KEY"
            });
            if *nulls_not_distinct {
                r.text(" NULLS NOT DISTINCT");
            }
            if !indexname.is_empty() {
                // ExistingIndex takes no key, option or tablespace clause.
                require(
                    at == Constraint::Table
                        && keys.is_empty()
                        && including.is_empty()
                        && options.is_empty()
                        && indexspace.is_empty()
                        && !nulls_not_distinct,
                    "constraint using an index",
                )?;
                r.text(" USING INDEX ");
                r.ident(indexname)?;
            } else {
                match at {
                    Constraint::Table => {
                        r.text(" ");
                        column_list(r, keys)?;
                    }
                    _ => require(keys.is_empty() && including.is_empty(), "column key list")?,
                }
                index_tail(r, including, options, indexspace)?;
            }
        }
        (C::ConstrExclusion, Constraint::Table) => {
            require(!exclusions.is_empty(), "empty EXCLUDE list")?;
            r.text("EXCLUDE USING ");
            r.ident(access_method)?;
            r.text(" (");
            for (i, item) in exclusions.iter().enumerate() {
                if i != 0 {
                    r.text(", ");
                }
                let [element, operator] = list(item)? else {
                    return Err(unsupported("EXCLUDE element"));
                };
                index_elem(r, element)?;
                r.text(" WITH ");
                explicit_operator(r, list(operator)?)?;
            }
            r.text(")");
            index_tail(r, including, options, indexspace)?;
            if let Some(predicate) = where_clause {
                r.text(" WHERE (");
                r.value(predicate)?;
                r.text(")");
            }
        }
        (C::ConstrForeign, Constraint::Column | Constraint::Table) => {
            if at == Constraint::Table {
                r.text("FOREIGN KEY ");
                column_list(r, fk_attrs)?;
                r.text(" ");
            } else {
                require(fk_attrs.is_empty(), "column foreign key columns")?;
            }
            r.text("REFERENCES ");
            qualified_name(r, required(pktable, "referenced table")?)?;
            if !pk_attrs.is_empty() {
                r.text(" ");
                column_list(r, pk_attrs)?;
            }
            match fk_matchtype.as_str() {
                "s" => {}
                "f" => r.text(" MATCH FULL"),
                _ => return Err(unsupported("foreign key match type")),
            }
            if fk_del_action != "a" {
                r.text(" ON DELETE ");
                r.text(key_action(fk_del_action)?);
            }
            if !fk_del_set_cols.is_empty() {
                require(
                    matches!(fk_del_action.as_str(), "n" | "d"),
                    "SET column list",
                )?;
                r.text(" ");
                column_list(r, fk_del_set_cols)?;
            }
            if fk_upd_action != "a" {
                r.text(" ON UPDATE ");
                r.text(key_action(fk_upd_action)?);
            }
        }
        (C::ConstrAttrDeferrable, Constraint::Column) => r.text("DEFERRABLE"),
        (C::ConstrAttrNotDeferrable, Constraint::Column) => r.text("NOT DEFERRABLE"),
        (C::ConstrAttrDeferred, Constraint::Column) => r.text("INITIALLY DEFERRED"),
        (C::ConstrAttrImmediate, Constraint::Column) => r.text("INITIALLY IMMEDIATE"),
        _ => return Err(unsupported("constraint in this position")),
    }
    if *deferrable {
        r.text(" DEFERRABLE");
    }
    if *initdeferred {
        r.text(" INITIALLY DEFERRED");
    }
    if *skip_validation {
        r.text(" NOT VALID");
    }
    if *is_no_inherit {
        r.text(" NO INHERIT");
    }
    Ok(())
}

/// `GENERATED generated_when AS IDENTITY_P OptParenthesizedSeqOptList`.
fn identity<'a>(r: &mut Render<'a>, when: &str, options: &'a [Node]) -> Result<()> {
    r.text("GENERATED ");
    r.text(match when {
        "a" => "ALWAYS",
        "d" => "BY DEFAULT",
        _ => return Err(unsupported("identity generation")),
    });
    r.text(" AS IDENTITY");
    if !options.is_empty() {
        r.text(" (");
        seq_options(r, options, SeqOptions::Sequence)?;
        r.text(")");
    }
    Ok(())
}

/// `opt_c_include opt_definition OptConsTableSpace`.
fn index_tail<'a>(
    r: &mut Render<'a>,
    including: &'a [Node],
    options: &'a [Node],
    indexspace: &str,
) -> Result<()> {
    if !including.is_empty() {
        r.text(" INCLUDE ");
        column_list(r, including)?;
    }
    if !options.is_empty() {
        r.text(" WITH ");
        definition(r, options)?;
    }
    if !indexspace.is_empty() {
        r.text(" USING INDEX TABLESPACE ");
        r.ident(indexspace)?;
    }
    Ok(())
}

/// `index_elem`: a column, or an expression in parentheses, then its
/// collation, operator class, ordering and null ordering.
fn index_elem<'a>(r: &mut Render<'a>, node: &'a Node) -> Result<()> {
    let NodeRef::IndexElem(e) = node_ref(node)? else {
        return Err(unsupported("expected index element"));
    };
    let p::IndexElem {
        name,
        expr,
        indexcolname,
        collation,
        opclass,
        opclassopts,
        ordering,
        nulls_ordering,
    } = e;
    require(indexcolname.is_empty(), "analyzed index element")?;
    match (name.is_empty(), expr) {
        (false, None) => r.ident(name)?,
        (true, Some(expr)) => {
            // func_expr_windowless and '(' a_expr ')' build the same node.
            r.text("(");
            r.value(expr)?;
            r.text(")");
        }
        _ => return Err(unsupported("index element key")),
    }
    if !collation.is_empty() {
        r.text(" COLLATE ");
        r.names(collation)?;
    }
    if !opclass.is_empty() {
        r.text(" ");
        r.names(opclass)?;
        if !opclassopts.is_empty() {
            r.text(" ");
            reloptions(r, opclassopts)?;
        }
    } else {
        require(opclassopts.is_empty(), "operator class options")?;
    }
    r.text(match p::SortByDir::try_from(*ordering) {
        Ok(p::SortByDir::SortbyDefault) => "",
        Ok(p::SortByDir::SortbyAsc) => " ASC",
        Ok(p::SortByDir::SortbyDesc) => " DESC",
        _ => return Err(unsupported("index ordering")),
    });
    r.text(match p::SortByNulls::try_from(*nulls_ordering) {
        Ok(p::SortByNulls::SortbyNullsDefault) => "",
        Ok(p::SortByNulls::SortbyNullsFirst) => " NULLS FIRST",
        Ok(p::SortByNulls::SortbyNullsLast) => " NULLS LAST",
        _ => return Err(unsupported("index null ordering")),
    });
    Ok(())
}

fn index_elems<'a>(r: &mut Render<'a>, nodes: &'a [Node]) -> Result<()> {
    require(!nodes.is_empty(), "empty index element list")?;
    r.text("(");
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        index_elem(r, node)?;
    }
    r.text(")");
    Ok(())
}

/// `TableLikeClause`: LIKE with its INCLUDING and EXCLUDING options.
fn table_like(r: &mut Render<'_>, like: &p::TableLikeClause) -> Result<()> {
    const ALL: u32 = 0x7FFF_FFFF;
    const OPTIONS: [(u32, &str); 9] = [
        (1 << 0, "COMMENTS"),
        (1 << 1, "COMPRESSION"),
        (1 << 2, "CONSTRAINTS"),
        (1 << 3, "DEFAULTS"),
        (1 << 4, "GENERATED"),
        (1 << 5, "IDENTITY"),
        (1 << 6, "INDEXES"),
        (1 << 7, "STATISTICS"),
        (1 << 8, "STORAGE"),
    ];
    const KNOWN: u32 = (1 << 9) - 1;
    let p::TableLikeClause {
        relation,
        options,
        relation_oid,
    } = like;
    require(*relation_oid == 0, "analyzed LIKE clause")?;
    r.text("LIKE ");
    qualified_name(r, required(relation, "LIKE relation")?)?;
    // Only INCLUDING ALL sets the bits above the named options.
    if options & !KNOWN == 0 {
        for (bit, name) in OPTIONS {
            if options & bit != 0 {
                r.text(" INCLUDING ");
                r.text(name);
            }
        }
    } else if options | KNOWN == ALL {
        r.text(" INCLUDING ALL");
        for (bit, name) in OPTIONS {
            if options & bit == 0 {
                r.text(" EXCLUDING ");
                r.text(name);
            }
        }
    } else {
        return Err(unsupported("LIKE option bits"));
    }
    Ok(())
}

/// The elements of a table: TableElementList, or TypedTableElementList.
fn table_elements<'a>(r: &mut Render<'a>, nodes: &'a [Node], typed: bool) -> Result<()> {
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        match node_ref(node)? {
            NodeRef::ColumnDef(c) => {
                column_def(r, c, if typed { Column::Typed } else { Column::Table })?
            }
            NodeRef::Constraint(c) => constraint(r, c, Constraint::Table)?,
            NodeRef::TableLikeClause(like) if !typed => table_like(r, like)?,
            _ => return Err(unsupported("table element")),
        }
    }
    Ok(())
}

/// `PartitionBoundSpec`.
fn partition_bound<'a>(r: &mut Render<'a>, b: &'a p::PartitionBoundSpec) -> Result<()> {
    let p::PartitionBoundSpec {
        strategy,
        is_default,
        modulus,
        remainder,
        listdatums,
        lowerdatums,
        upperdatums,
        location: _,
    } = b;
    let no_hash = *modulus == 0 && *remainder == 0;
    match (strategy.as_str(), is_default) {
        ("", true) => {
            require(
                no_hash
                    && listdatums.is_empty()
                    && lowerdatums.is_empty()
                    && upperdatums.is_empty(),
                "DEFAULT partition bound",
            )?;
            r.text("DEFAULT");
        }
        ("h", false) => {
            require(
                *modulus >= 0
                    && *remainder >= 0
                    && listdatums.is_empty()
                    && lowerdatums.is_empty()
                    && upperdatums.is_empty(),
                "hash partition bound",
            )?;
            r.owned(format!(
                "FOR VALUES WITH (MODULUS {modulus}, REMAINDER {remainder})"
            ));
        }
        ("l", false) => {
            require(
                no_hash
                    && !listdatums.is_empty()
                    && lowerdatums.is_empty()
                    && upperdatums.is_empty(),
                "list partition bound",
            )?;
            r.text("FOR VALUES IN (");
            r.values(listdatums, ", ")?;
            r.text(")");
        }
        ("r", false) => {
            require(
                no_hash
                    && listdatums.is_empty()
                    && !lowerdatums.is_empty()
                    && !upperdatums.is_empty(),
                "range partition bound",
            )?;
            r.text("FOR VALUES FROM (");
            r.values(lowerdatums, ", ")?;
            r.text(") TO (");
            r.values(upperdatums, ", ")?;
            r.text(")");
        }
        _ => return Err(unsupported("partition bound strategy")),
    }
    Ok(())
}

/// `PartitionSpec`: ` PARTITION BY strategy (part_params)`.
fn partition_spec<'a>(r: &mut Render<'a>, spec: &'a p::PartitionSpec) -> Result<()> {
    let p::PartitionSpec {
        strategy,
        part_params,
        location: _,
    } = spec;
    r.text(match p::PartitionStrategy::try_from(*strategy) {
        Ok(p::PartitionStrategy::List) => " PARTITION BY LIST (",
        Ok(p::PartitionStrategy::Range) => " PARTITION BY RANGE (",
        Ok(p::PartitionStrategy::Hash) => " PARTITION BY HASH (",
        _ => return Err(unsupported("partition strategy")),
    });
    require(!part_params.is_empty(), "empty partition key")?;
    for (i, node) in part_params.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::PartitionElem(e) = node_ref(node)? else {
            return Err(unsupported("expected partition key"));
        };
        let p::PartitionElem {
            name,
            expr,
            collation,
            opclass,
            location: _,
        } = e;
        match (name.is_empty(), expr) {
            (false, None) => r.ident(name)?,
            (true, Some(expr)) => {
                r.text("(");
                r.value(expr)?;
                r.text(")");
            }
            _ => return Err(unsupported("partition key")),
        }
        if !collation.is_empty() {
            r.text(" COLLATE ");
            r.names(collation)?;
        }
        if !opclass.is_empty() {
            r.text(" ");
            r.names(opclass)?;
        }
    }
    r.text(")");
    Ok(())
}

/// `OnCommitOption`.
fn on_commit(r: &mut Render<'_>, value: i32) -> Result<()> {
    use p::OnCommitAction as A;
    r.text(match A::try_from(value) {
        Ok(A::OncommitNoop) => "",
        Ok(A::OncommitPreserveRows) => " ON COMMIT PRESERVE ROWS",
        Ok(A::OncommitDeleteRows) => " ON COMMIT DELETE ROWS",
        Ok(A::OncommitDrop) => " ON COMMIT DROP",
        _ => return Err(unsupported("ON COMMIT action")),
    });
    Ok(())
}

fn qualified_names(r: &mut Render<'_>, nodes: &[Node]) -> Result<()> {
    for (i, node) in nodes.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::RangeVar(v) = node_ref(node)? else {
            return Err(unsupported("expected relation"));
        };
        qualified_name(r, v)?;
    }
    Ok(())
}

/// The relation, then `(elements) [INHERITS]`, `OF type [(elements)]`, or
/// `PARTITION OF parent [(elements)] bound`, shared with foreign tables.
fn table_body<'a>(r: &mut Render<'a>, s: &'a p::CreateStmt) -> Result<()> {
    if s.if_not_exists {
        r.text("IF NOT EXISTS ");
    }
    relation_name(r, required(&s.relation, "created table")?)?;
    let typed = |r: &mut Render<'a>| -> Result<()> {
        if !s.table_elts.is_empty() {
            r.text(" (");
            table_elements(r, &s.table_elts, true)?;
            r.text(")");
        }
        Ok(())
    };
    match (&s.of_typename, &s.partbound) {
        (Some(of), None) => {
            require(s.inh_relations.is_empty(), "typed table inheritance")?;
            r.text(" OF ");
            any_name_type(r, of)?;
            typed(r)?;
        }
        (None, Some(bound)) => {
            let [parent] = s.inh_relations.as_slice() else {
                return Err(unsupported("partition parent"));
            };
            r.text(" PARTITION OF ");
            qualified_names(r, std::slice::from_ref(parent))?;
            typed(r)?;
            r.text(" ");
            partition_bound(r, bound)?;
        }
        (None, None) => {
            r.text(" (");
            table_elements(r, &s.table_elts, false)?;
            r.text(")");
            if !s.inh_relations.is_empty() {
                r.text(" INHERITS (");
                qualified_names(r, &s.inh_relations)?;
                r.text(")");
            }
        }
        (Some(_), Some(_)) => return Err(unsupported("typed partition")),
    }
    Ok(())
}

fn create_table<'a>(r: &mut Render<'a>, s: &'a p::CreateStmt) -> Result<()> {
    let p::CreateStmt {
        relation,
        table_elts: _,
        inh_relations: _,
        partbound: _,
        partspec,
        of_typename: _,
        constraints,
        options,
        oncommit,
        tablespacename,
        access_method,
        if_not_exists: _,
    } = s;
    let relation = required(relation, "created table")?;
    require(
        relation.inh && constraints.is_empty(),
        "CREATE TABLE fields",
    )?;
    r.text("CREATE ");
    r.text(persistence(&relation.relpersistence, &["p", "t", "u"])?);
    r.text("TABLE ");
    table_body(r, s)?;
    if let Some(spec) = partspec {
        partition_spec(r, spec)?;
    }
    if !access_method.is_empty() {
        r.text(" USING ");
        r.ident(access_method)?;
    }
    with_options(r, options)?;
    on_commit(r, *oncommit)?;
    if !tablespacename.is_empty() {
        r.text(" TABLESPACE ");
        r.ident(tablespacename)?;
    }
    Ok(())
}

fn create_foreign_table<'a>(r: &mut Render<'a>, s: &'a p::CreateForeignTableStmt) -> Result<()> {
    let p::CreateForeignTableStmt {
        base_stmt,
        servername,
        options,
    } = s;
    let base = required(base_stmt, "foreign table")?;
    let relation = required(&base.relation, "created foreign table")?;
    require(
        relation.inh
            && relation.relpersistence == "p"
            && base.of_typename.is_none()
            && base.partspec.is_none()
            && base.constraints.is_empty()
            && base.options.is_empty()
            && base.oncommit == p::OnCommitAction::OncommitNoop as i32
            && base.tablespacename.is_empty()
            && base.access_method.is_empty(),
        "CREATE FOREIGN TABLE fields",
    )?;
    r.text("CREATE FOREIGN TABLE ");
    table_body(r, base)?;
    r.text(" SERVER ");
    r.ident(servername)?;
    if !options.is_empty() {
        r.text(" ");
        generic_options(r, options, false)?;
    }
    Ok(())
}

// The AlterTableCmd fields a subcommand may set.
const NAME: u8 = 1;
const DEF: u8 = 2;
const BEHAVIOR: u8 = 4;
const MISSING: u8 = 8;
const OWNER: u8 = 16;
const NUM: u8 = 32;

/// Check that every AlterTableCmd field outside `uses` keeps its default.
fn uses(cmd: &p::AlterTableCmd, uses: u8) -> Result<()> {
    require(
        !cmd.recurse
            && (uses & NAME != 0 || cmd.name.is_empty())
            && (uses & NUM != 0 || cmd.num == 0)
            && (uses & OWNER != 0 || cmd.newowner.is_none())
            && (uses & DEF != 0 || cmd.def.is_none())
            && (uses & BEHAVIOR != 0 || cmd.behavior == p::DropBehavior::DropRestrict as i32)
            && (uses & MISSING != 0 || !cmd.missing_ok),
        "ALTER TABLE subcommand fields",
    )
}

fn def(cmd: &p::AlterTableCmd) -> Result<NodeRef<'_>> {
    node_ref(required(&cmd.def, "ALTER TABLE subcommand value")?)
}

fn def_list(cmd: &p::AlterTableCmd) -> Result<&[Node]> {
    match def(cmd)? {
        NodeRef::List(l) => Ok(&l.items),
        _ => Err(unsupported("ALTER TABLE option list")),
    }
}

/// `ALTER COLUMN name`.
fn alter_column(r: &mut Render<'_>, name: &str) -> Result<()> {
    r.text("ALTER COLUMN ");
    r.ident(name)
}

/// `ALTER COLUMN name TYPE ...`'s ColumnDef: the type, collation and USING.
fn alter_column_type<'a>(
    r: &mut Render<'a>,
    cmd: &'a p::AlterTableCmd,
    word: &'static str,
) -> Result<()> {
    let NodeRef::ColumnDef(c) = def(cmd)? else {
        return Err(unsupported("ALTER TYPE column definition"));
    };
    let p::ColumnDef {
        colname,
        type_name: ty,
        compression,
        inhcount,
        is_local,
        is_not_null,
        is_from_type,
        storage,
        storage_name,
        raw_default,
        cooked_default,
        identity,
        identity_sequence,
        generated,
        coll_clause,
        coll_oid,
        constraints,
        fdwoptions,
        location: _,
    } = c;
    require(
        colname.is_empty()
            && compression.is_empty()
            && *inhcount == 0
            && !is_local
            && !is_not_null
            && !is_from_type
            && storage.is_empty()
            && storage_name.is_empty()
            && cooked_default.is_none()
            && identity.is_empty()
            && identity_sequence.is_none()
            && generated.is_empty()
            && *coll_oid == 0
            && constraints.is_empty()
            && fdwoptions.is_empty(),
        "ALTER TYPE column definition",
    )?;
    r.text(word);
    r.ident(&cmd.name)?;
    r.text(" TYPE ");
    type_name(r, required(ty, "ALTER TYPE type")?)?;
    if let Some(clause) = coll_clause {
        collate_clause(r, clause)?;
    }
    if let Some(using) = raw_default {
        require(word == "ALTER COLUMN ", "ALTER ATTRIBUTE USING")?;
        r.text(" USING ");
        r.value(using)?;
    }
    Ok(())
}

/// A `SignedIconst` statistics target, or DEFAULT.
fn statistics_target(r: &mut Render<'_>, cmd: &p::AlterTableCmd) -> Result<()> {
    match cmd.def.as_deref().map(node_ref).transpose()? {
        None => r.text("DEFAULT"),
        Some(NodeRef::Integer(n)) if n.ival != i32::MIN => r.owned(n.ival.to_string()),
        _ => return Err(unsupported("statistics target")),
    }
    Ok(())
}

/// `partition_cmd` and `index_partition_cmd`.
fn partition_cmd<'a>(r: &mut Render<'a>, cmd: &'a p::AlterTableCmd, kind: At) -> Result<()> {
    uses(cmd, DEF)?;
    let NodeRef::PartitionCmd(pc) = def(cmd)? else {
        return Err(unsupported("partition command"));
    };
    let p::PartitionCmd {
        name,
        bound,
        concurrent,
    } = pc;
    let name = required(name, "partition name")?;
    match kind {
        At::AtAttachPartition => {
            require(!concurrent, "ATTACH PARTITION CONCURRENTLY")?;
            r.text("ATTACH PARTITION ");
            qualified_name(r, name)?;
            if let Some(bound) = bound {
                r.text(" ");
                partition_bound(r, bound)?;
            }
        }
        _ => {
            require(bound.is_none(), "DETACH PARTITION bound")?;
            r.text("DETACH PARTITION ");
            qualified_name(r, name)?;
            if *concurrent {
                require(
                    kind == At::AtDetachPartition,
                    "DETACH FINALIZE CONCURRENTLY",
                )?;
                r.text(" CONCURRENTLY");
            }
            if kind == At::AtDetachPartitionFinalize {
                r.text(" FINALIZE");
            }
        }
    }
    Ok(())
}

/// One `alter_table_cmd`.
fn alter_table_cmd<'a>(r: &mut Render<'a>, cmd: &'a p::AlterTableCmd) -> Result<()> {
    let kind = At::try_from(cmd.subtype).map_err(|_| unsupported("ALTER TABLE subcommand"))?;
    let name = cmd.name.as_str();
    match kind {
        At::AtAddColumn => {
            uses(cmd, DEF | MISSING)?;
            let NodeRef::ColumnDef(c) = def(cmd)? else {
                return Err(unsupported("ADD COLUMN definition"));
            };
            r.text(if cmd.missing_ok {
                "ADD COLUMN IF NOT EXISTS "
            } else {
                "ADD COLUMN "
            });
            column_def(r, c, Column::Table)?;
        }
        At::AtColumnDefault => {
            uses(cmd, NAME | DEF)?;
            alter_column(r, name)?;
            match &cmd.def {
                Some(value) => {
                    r.text(" SET DEFAULT ");
                    r.value(value)?;
                }
                None => r.text(" DROP DEFAULT"),
            }
        }
        At::AtDropNotNull | At::AtSetNotNull => {
            uses(cmd, NAME)?;
            alter_column(r, name)?;
            r.text(if kind == At::AtSetNotNull {
                " SET NOT NULL"
            } else {
                " DROP NOT NULL"
            });
        }
        At::AtSetExpression => {
            uses(cmd, NAME | DEF)?;
            alter_column(r, name)?;
            r.text(" SET EXPRESSION AS (");
            r.value(required(&cmd.def, "generation expression")?)?;
            r.text(")");
        }
        At::AtDropExpression => {
            uses(cmd, NAME | MISSING)?;
            alter_column(r, name)?;
            r.text(if cmd.missing_ok {
                " DROP EXPRESSION IF EXISTS"
            } else {
                " DROP EXPRESSION"
            });
        }
        At::AtSetStatistics => {
            uses(cmd, NAME | NUM | DEF)?;
            r.text("ALTER COLUMN ");
            match (name.is_empty(), cmd.num) {
                (false, 0) => r.ident(name)?,
                (true, 1..=32767) => r.owned(cmd.num.to_string()),
                _ => return Err(unsupported("statistics column")),
            }
            r.text(" SET STATISTICS ");
            statistics_target(r, cmd)?;
        }
        At::AtSetOptions | At::AtResetOptions => {
            uses(cmd, NAME | DEF)?;
            alter_column(r, name)?;
            r.text(if kind == At::AtSetOptions {
                " SET "
            } else {
                " RESET "
            });
            reloptions(r, def_list(cmd)?)?;
        }
        At::AtSetStorage | At::AtSetCompression => {
            uses(cmd, NAME | DEF)?;
            let NodeRef::String(value) = def(cmd)? else {
                return Err(unsupported("storage name"));
            };
            alter_column(r, name)?;
            r.text(if kind == At::AtSetStorage {
                " SET STORAGE "
            } else {
                " SET COMPRESSION "
            });
            name_or_default(r, &value.sval)?;
        }
        At::AtAddIdentity => {
            uses(cmd, NAME | DEF)?;
            let NodeRef::Constraint(c) = def(cmd)? else {
                return Err(unsupported("identity definition"));
            };
            require(
                c.contype == C::ConstrIdentity as i32 && c.conname.is_empty(),
                "identity definition",
            )?;
            alter_column(r, name)?;
            r.text(" ADD ");
            constraint(r, c, Constraint::Column)?;
        }
        At::AtSetIdentity => {
            uses(cmd, NAME | DEF)?;
            alter_column(r, name)?;
            r.text(" ");
            seq_options(r, def_list(cmd)?, SeqOptions::Identity)?;
        }
        At::AtDropIdentity => {
            uses(cmd, NAME | MISSING)?;
            alter_column(r, name)?;
            r.text(if cmd.missing_ok {
                " DROP IDENTITY IF EXISTS"
            } else {
                " DROP IDENTITY"
            });
        }
        At::AtDropColumn => {
            uses(cmd, NAME | BEHAVIOR | MISSING)?;
            r.text(if cmd.missing_ok {
                "DROP COLUMN IF EXISTS "
            } else {
                "DROP COLUMN "
            });
            r.ident(name)?;
            drop_behavior(r, cmd.behavior)?;
        }
        At::AtAlterColumnType => {
            uses(cmd, NAME | DEF)?;
            alter_column_type(r, cmd, "ALTER COLUMN ")?;
        }
        At::AtAlterColumnGenericOptions => {
            uses(cmd, NAME | DEF)?;
            alter_column(r, name)?;
            r.text(" ");
            generic_options(r, def_list(cmd)?, true)?;
        }
        At::AtAddConstraint => {
            uses(cmd, DEF)?;
            let NodeRef::Constraint(c) = def(cmd)? else {
                return Err(unsupported("ADD constraint"));
            };
            r.text("ADD ");
            constraint(r, c, Constraint::Table)?;
        }
        At::AtAlterConstraint => {
            uses(cmd, DEF)?;
            let NodeRef::Constraint(c) = def(cmd)? else {
                return Err(unsupported("ALTER CONSTRAINT"));
            };
            alter_constraint(r, c)?;
        }
        At::AtValidateConstraint => {
            uses(cmd, NAME)?;
            r.text("VALIDATE CONSTRAINT ");
            r.ident(name)?;
        }
        At::AtDropConstraint => {
            uses(cmd, NAME | BEHAVIOR | MISSING)?;
            r.text(if cmd.missing_ok {
                "DROP CONSTRAINT IF EXISTS "
            } else {
                "DROP CONSTRAINT "
            });
            r.ident(name)?;
            drop_behavior(r, cmd.behavior)?;
        }
        At::AtClusterOn => {
            uses(cmd, NAME)?;
            r.text("CLUSTER ON ");
            r.ident(name)?;
        }
        At::AtSetAccessMethod => {
            uses(cmd, NAME)?;
            r.text("SET ACCESS METHOD ");
            if name.is_empty() {
                r.text("DEFAULT");
            } else {
                r.ident(name)?;
            }
        }
        At::AtSetTableSpace => {
            uses(cmd, NAME)?;
            r.text("SET TABLESPACE ");
            r.ident(name)?;
        }
        At::AtEnableTrig
        | At::AtEnableAlwaysTrig
        | At::AtEnableReplicaTrig
        | At::AtDisableTrig
        | At::AtEnableRule
        | At::AtEnableAlwaysRule
        | At::AtEnableReplicaRule
        | At::AtDisableRule => {
            uses(cmd, NAME)?;
            r.text(match kind {
                At::AtEnableTrig => "ENABLE TRIGGER ",
                At::AtEnableAlwaysTrig => "ENABLE ALWAYS TRIGGER ",
                At::AtEnableReplicaTrig => "ENABLE REPLICA TRIGGER ",
                At::AtDisableTrig => "DISABLE TRIGGER ",
                At::AtEnableRule => "ENABLE RULE ",
                At::AtEnableAlwaysRule => "ENABLE ALWAYS RULE ",
                At::AtEnableReplicaRule => "ENABLE REPLICA RULE ",
                _ => "DISABLE RULE ",
            });
            r.ident(name)?;
        }
        At::AtDropOids
        | At::AtDropCluster
        | At::AtSetLogged
        | At::AtSetUnLogged
        | At::AtEnableTrigAll
        | At::AtEnableTrigUser
        | At::AtDisableTrigAll
        | At::AtDisableTrigUser
        | At::AtDropOf
        | At::AtEnableRowSecurity
        | At::AtDisableRowSecurity
        | At::AtForceRowSecurity
        | At::AtNoForceRowSecurity => {
            uses(cmd, 0)?;
            r.text(match kind {
                At::AtDropOids => "SET WITHOUT OIDS",
                At::AtDropCluster => "SET WITHOUT CLUSTER",
                At::AtSetLogged => "SET LOGGED",
                At::AtSetUnLogged => "SET UNLOGGED",
                At::AtEnableTrigAll => "ENABLE TRIGGER ALL",
                At::AtEnableTrigUser => "ENABLE TRIGGER USER",
                At::AtDisableTrigAll => "DISABLE TRIGGER ALL",
                At::AtDisableTrigUser => "DISABLE TRIGGER USER",
                At::AtDropOf => "NOT OF",
                At::AtEnableRowSecurity => "ENABLE ROW LEVEL SECURITY",
                At::AtDisableRowSecurity => "DISABLE ROW LEVEL SECURITY",
                At::AtForceRowSecurity => "FORCE ROW LEVEL SECURITY",
                _ => "NO FORCE ROW LEVEL SECURITY",
            });
        }
        At::AtAddInherit | At::AtDropInherit => {
            uses(cmd, DEF)?;
            let NodeRef::RangeVar(parent) = def(cmd)? else {
                return Err(unsupported("inherited table"));
            };
            r.text(if kind == At::AtAddInherit {
                "INHERIT "
            } else {
                "NO INHERIT "
            });
            qualified_name(r, parent)?;
        }
        At::AtAddOf => {
            uses(cmd, DEF)?;
            let NodeRef::TypeName(ty) = def(cmd)? else {
                return Err(unsupported("OF type"));
            };
            r.text("OF ");
            any_name_type(r, ty)?;
        }
        At::AtChangeOwner => {
            uses(cmd, OWNER)?;
            r.text("OWNER TO ");
            role_spec(r, required(&cmd.newowner, "new owner")?)?;
        }
        At::AtSetRelOptions | At::AtResetRelOptions => {
            uses(cmd, DEF)?;
            r.text(if kind == At::AtSetRelOptions {
                "SET "
            } else {
                "RESET "
            });
            reloptions(r, def_list(cmd)?)?;
        }
        At::AtReplicaIdentity => {
            uses(cmd, DEF)?;
            let NodeRef::ReplicaIdentityStmt(identity) = def(cmd)? else {
                return Err(unsupported("replica identity"));
            };
            r.text("REPLICA IDENTITY ");
            match (identity.identity_type.as_str(), identity.name.is_empty()) {
                ("n", true) => r.text("NOTHING"),
                ("f", true) => r.text("FULL"),
                ("d", true) => r.text("DEFAULT"),
                ("i", false) => {
                    r.text("USING INDEX ");
                    r.ident(&identity.name)?;
                }
                _ => return Err(unsupported("replica identity")),
            }
        }
        At::AtGenericOptions => {
            uses(cmd, DEF)?;
            generic_options(r, def_list(cmd)?, true)?;
        }
        At::AtAttachPartition | At::AtDetachPartition | At::AtDetachPartitionFinalize => {
            partition_cmd(r, cmd, kind)?;
        }
        _ => return Err(unsupported("ALTER TABLE subcommand")),
    }
    Ok(())
}

/// `ALTER CONSTRAINT name ConstraintAttributeSpec`, which the grammar
/// stores as a FOREIGN KEY constraint holding only its deferral.
fn alter_constraint(r: &mut Render<'_>, c: &p::Constraint) -> Result<()> {
    let unset = p::Constraint {
        contype: C::ConstrForeign as i32,
        conname: c.conname.clone(),
        deferrable: c.deferrable,
        initdeferred: c.initdeferred,
        location: c.location,
        ..p::Constraint::default()
    };
    // The comparison is shallow: every Node field of `unset` is empty, and
    // `c`'s Node fields are compared only against empty vectors and None.
    require(
        c.raw_expr.is_none() && c.where_clause.is_none() && *c == unset,
        "ALTER CONSTRAINT fields",
    )?;
    require(!c.initdeferred || c.deferrable, "constraint deferral")?;
    r.text("ALTER CONSTRAINT ");
    r.ident(&c.conname)?;
    if c.deferrable {
        r.text(" DEFERRABLE");
    }
    if c.initdeferred {
        r.text(" INITIALLY DEFERRED");
    }
    Ok(())
}

/// One `alter_type_cmd` of ALTER TYPE on a composite type.
fn alter_type_cmd<'a>(r: &mut Render<'a>, cmd: &'a p::AlterTableCmd) -> Result<()> {
    let kind = At::try_from(cmd.subtype).map_err(|_| unsupported("ALTER TYPE subcommand"))?;
    match kind {
        At::AtAddColumn => {
            uses(cmd, DEF | BEHAVIOR)?;
            let NodeRef::ColumnDef(c) = def(cmd)? else {
                return Err(unsupported("ADD ATTRIBUTE definition"));
            };
            r.text("ADD ATTRIBUTE ");
            column_def(r, c, Column::Attribute)?;
        }
        At::AtDropColumn => {
            uses(cmd, NAME | BEHAVIOR | MISSING)?;
            r.text(if cmd.missing_ok {
                "DROP ATTRIBUTE IF EXISTS "
            } else {
                "DROP ATTRIBUTE "
            });
            r.ident(&cmd.name)?;
        }
        At::AtAlterColumnType => {
            uses(cmd, NAME | DEF | BEHAVIOR)?;
            alter_column_type(r, cmd, "ALTER ATTRIBUTE ")?;
        }
        _ => return Err(unsupported("ALTER TYPE subcommand")),
    }
    drop_behavior(r, cmd.behavior)
}

fn alter_table<'a>(r: &mut Render<'a>, s: &'a p::AlterTableStmt) -> Result<()> {
    let p::AlterTableStmt {
        relation,
        cmds,
        objtype,
        missing_ok,
    } = s;
    let kind = super::object_type(*objtype)?;
    let relation = required(relation, "altered relation")?;
    require(!cmds.is_empty(), "empty ALTER TABLE")?;
    let mut commands = Vec::with_capacity(cmds.len());
    for cmd in cmds {
        let NodeRef::AlterTableCmd(cmd) = node_ref(cmd)? else {
            return Err(unsupported("expected ALTER TABLE subcommand"));
        };
        commands.push(cmd);
    }
    let partition = commands.iter().any(|cmd| {
        matches!(
            At::try_from(cmd.subtype),
            Ok(At::AtAttachPartition | At::AtDetachPartition | At::AtDetachPartitionFinalize)
        )
    });
    if partition {
        // partition_cmd stands alone; only ALTER TABLE detaches, and
        // ALTER INDEX attaches with no bound and no IF EXISTS.
        let [cmd] = commands.as_slice() else {
            return Err(unsupported("partition command list"));
        };
        let has_bound = matches!(
            node_ref(required(&cmd.def, "partition command")?)?,
            NodeRef::PartitionCmd(pc) if pc.bound.is_some()
        );
        match kind {
            O::ObjectTable => require(
                cmd.subtype != At::AtAttachPartition as i32 || has_bound,
                "ATTACH PARTITION bound",
            )?,
            O::ObjectIndex => require(
                cmd.subtype == At::AtAttachPartition as i32 && !has_bound && !missing_ok,
                "ALTER INDEX partition command",
            )?,
            _ => return Err(unsupported("partition command relation")),
        }
    }
    r.text("ALTER ");
    r.text(match kind {
        O::ObjectTable => "TABLE ",
        O::ObjectForeignTable => "FOREIGN TABLE ",
        O::ObjectIndex => "INDEX ",
        O::ObjectSequence => "SEQUENCE ",
        O::ObjectView => "VIEW ",
        O::ObjectMatview => "MATERIALIZED VIEW ",
        O::ObjectType => "TYPE ",
        _ => return Err(unsupported("ALTER TABLE relation type")),
    });
    if *missing_ok {
        require(kind != O::ObjectType, "ALTER TYPE IF EXISTS")?;
        r.text("IF EXISTS ");
    }
    if matches!(kind, O::ObjectTable | O::ObjectForeignTable) {
        relation_expr(r, relation)?;
    } else if kind == O::ObjectType {
        super::type_relation(r, relation)?;
    } else {
        qualified_name(r, relation)?;
    }
    r.text(" ");
    for (i, cmd) in commands.into_iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        if kind == O::ObjectType {
            alter_type_cmd(r, cmd)?;
        } else {
            alter_table_cmd(r, cmd)?;
        }
    }
    Ok(())
}

fn move_all(r: &mut Render<'_>, s: &p::AlterTableMoveAllStmt) -> Result<()> {
    let p::AlterTableMoveAllStmt {
        orig_tablespacename,
        objtype,
        roles,
        new_tablespacename,
        nowait,
    } = s;
    r.text(match super::object_type(*objtype)? {
        O::ObjectTable => "ALTER TABLE ALL IN TABLESPACE ",
        O::ObjectIndex => "ALTER INDEX ALL IN TABLESPACE ",
        O::ObjectMatview => "ALTER MATERIALIZED VIEW ALL IN TABLESPACE ",
        _ => return Err(unsupported("ALTER ALL IN TABLESPACE relation type")),
    });
    r.ident(orig_tablespacename)?;
    if !roles.is_empty() {
        r.text(" OWNED BY ");
        role_list(r, roles)?;
    }
    r.text(" SET TABLESPACE ");
    r.ident(new_tablespacename)?;
    if *nowait {
        r.text(" NOWAIT");
    }
    Ok(())
}

fn index<'a>(r: &mut Render<'a>, s: &'a p::IndexStmt) -> Result<()> {
    let p::IndexStmt {
        idxname,
        relation,
        access_method,
        table_space,
        index_params,
        index_including_params,
        options,
        where_clause,
        exclude_op_names,
        idxcomment,
        index_oid,
        old_number,
        old_create_subid,
        old_first_relfilelocator_subid,
        unique,
        nulls_not_distinct,
        primary,
        isconstraint,
        deferrable,
        initdeferred,
        transformed,
        concurrent,
        if_not_exists,
        reset_default_tblspc,
    } = s;
    require(
        exclude_op_names.is_empty()
            && idxcomment.is_empty()
            && *index_oid == 0
            && *old_number == 0
            && *old_create_subid == 0
            && *old_first_relfilelocator_subid == 0
            && !primary
            && !isconstraint
            && !deferrable
            && !initdeferred
            && !transformed
            && !reset_default_tblspc
            && (!if_not_exists || !idxname.is_empty()),
        "CREATE INDEX fields",
    )?;
    r.text(if *unique {
        "CREATE UNIQUE INDEX "
    } else {
        "CREATE INDEX "
    });
    if *concurrent {
        r.text("CONCURRENTLY ");
    }
    if *if_not_exists {
        r.text("IF NOT EXISTS ");
    }
    if !idxname.is_empty() {
        r.ident(idxname)?;
        r.text(" ");
    }
    r.text("ON ");
    relation_expr(r, required(relation, "indexed table")?)?;
    r.text(" USING ");
    r.ident(access_method)?;
    r.text(" ");
    index_elems(r, index_params)?;
    if !index_including_params.is_empty() {
        r.text(" INCLUDE ");
        index_elems(r, index_including_params)?;
    }
    if *nulls_not_distinct {
        r.text(" NULLS NOT DISTINCT");
    }
    with_options(r, options)?;
    if !table_space.is_empty() {
        r.text(" TABLESPACE ");
        r.ident(table_space)?;
    }
    if let Some(predicate) = where_clause {
        r.text(" WHERE ");
        r.value(predicate)?;
    }
    Ok(())
}

/// A query that `AS SelectStmt` accepts.
fn select_query<'a>(r: &mut Render<'a>, query: &'a Option<Box<Node>>) -> Result<()> {
    let query = required(query, "query")?;
    require(
        matches!(node_ref(query)?, NodeRef::SelectStmt(_)),
        "query is not SELECT",
    )?;
    r.node(query)
}

fn view<'a>(r: &mut Render<'a>, s: &'a p::ViewStmt) -> Result<()> {
    let p::ViewStmt {
        view,
        aliases,
        query,
        replace,
        options,
        with_check_option,
    } = s;
    let view = required(view, "created view")?;
    r.text(if *replace {
        "CREATE OR REPLACE "
    } else {
        "CREATE "
    });
    r.text(persistence(&view.relpersistence, &["p", "t", "u"])?);
    r.text("VIEW ");
    require(view.inh, "view inheritance")?;
    relation_name(r, view)?;
    if !aliases.is_empty() {
        r.text(" ");
        column_list(r, aliases)?;
    }
    with_options(r, options)?;
    r.text(" AS ");
    select_query(r, query)?;
    use p::ViewCheckOption as V;
    r.text(match V::try_from(*with_check_option) {
        Ok(V::NoCheckOption) => "",
        Ok(V::LocalCheckOption) => " WITH LOCAL CHECK OPTION",
        Ok(V::CascadedCheckOption) => " WITH CASCADED CHECK OPTION",
        _ => return Err(unsupported("view check option")),
    });
    Ok(())
}

fn create_table_as<'a>(r: &mut Render<'a>, s: &'a p::CreateTableAsStmt) -> Result<()> {
    let p::CreateTableAsStmt {
        query,
        into,
        objtype,
        is_select_into,
        if_not_exists,
    } = s;
    let p::IntoClause {
        rel,
        col_names,
        access_method,
        options,
        on_commit: commit,
        table_space_name,
        view_query,
        skip_data,
    } = required(into, "CREATE TABLE AS target")?.as_ref();
    let rel = required(rel, "CREATE TABLE AS relation")?;
    require(
        !is_select_into && view_query.is_none(),
        "analyzed CREATE TABLE AS",
    )?;
    let kind = super::object_type(*objtype)?;
    r.text("CREATE ");
    match kind {
        O::ObjectTable => {
            r.text(persistence(&rel.relpersistence, &["p", "t", "u"])?);
            r.text("TABLE ");
        }
        O::ObjectMatview => {
            require(
                *commit == p::OnCommitAction::OncommitNoop as i32,
                "materialized view ON COMMIT",
            )?;
            r.text(persistence(&rel.relpersistence, &["p", "u"])?);
            r.text("MATERIALIZED VIEW ");
        }
        _ => return Err(unsupported("CREATE TABLE AS object type")),
    }
    if *if_not_exists {
        r.text("IF NOT EXISTS ");
    }
    require(rel.inh, "CREATE TABLE AS relation inheritance")?;
    relation_name(r, rel)?;
    if !col_names.is_empty() {
        r.text(" ");
        column_list(r, col_names)?;
    }
    if !access_method.is_empty() {
        r.text(" USING ");
        r.ident(access_method)?;
    }
    with_options(r, options)?;
    on_commit(r, *commit)?;
    if !table_space_name.is_empty() {
        r.text(" TABLESPACE ");
        r.ident(table_space_name)?;
    }
    r.text(" AS ");
    let body = required(query, "CREATE TABLE AS query")?;
    match node_ref(body)? {
        NodeRef::SelectStmt(_) => r.node(body)?,
        // CREATE TABLE ... AS EXECUTE name [(params)].
        NodeRef::ExecuteStmt(execute) if kind == O::ObjectTable => {
            r.text("EXECUTE ");
            r.ident(&execute.name)?;
            if !execute.params.is_empty() {
                r.text(" (");
                r.values(&execute.params, ", ")?;
                r.text(")");
            }
        }
        _ => return Err(unsupported("CREATE TABLE AS query")),
    }
    if *skip_data {
        r.text(" WITH NO DATA");
    }
    Ok(())
}

fn refresh(r: &mut Render<'_>, s: &p::RefreshMatViewStmt) -> Result<()> {
    let p::RefreshMatViewStmt {
        concurrent,
        skip_data,
        relation,
    } = s;
    r.text("REFRESH MATERIALIZED VIEW ");
    if *concurrent {
        r.text("CONCURRENTLY ");
    }
    qualified_name(r, required(relation, "refreshed view")?)?;
    if *skip_data {
        r.text(" WITH NO DATA");
    }
    Ok(())
}
