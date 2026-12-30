//! Schemas, sequences, types, domains, collations, text search objects,
//! extensions, tablespaces, access methods and conversions.
use super::table::{column_def, constraint, Column, Constraint};
use super::{
    any_name_list, collate_clause, default_behavior, definition, drop_behavior, list, name_list,
    persistence, qualified_name, qualified_name_with, reloptions, require, required, role_spec,
    seq_options, string, type_name, with_options, SeqOptions,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf::{self as p, ObjectType as O};
use crate::NodeRef;

/// The DefineStmt kinds this module renders. CREATE AGGREGATE and CREATE
/// OPERATOR belong to the routine statements.
pub(super) fn is_define_kind(kind: i32) -> bool {
    matches!(
        O::try_from(kind),
        Ok(O::ObjectType
            | O::ObjectCollation
            | O::ObjectTsparser
            | O::ObjectTsdictionary
            | O::ObjectTstemplate
            | O::ObjectTsconfiguration)
    )
}

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::CreateSchemaStmt(s) => create_schema(r, s)?,
        NodeRef::CreateSeqStmt(s) => create_sequence(r, s)?,
        NodeRef::AlterSeqStmt(s) => alter_sequence(r, s)?,
        NodeRef::CompositeTypeStmt(s) => composite_type(r, s)?,
        NodeRef::CreateEnumStmt(s) => create_enum(r, s)?,
        NodeRef::AlterEnumStmt(s) => alter_enum(r, s)?,
        NodeRef::CreateRangeStmt(s) => {
            r.text("CREATE TYPE ");
            r.names(&s.type_name)?;
            r.text(" AS RANGE ");
            definition(r, &s.params)?;
        }
        NodeRef::CreateDomainStmt(s) => create_domain(r, s)?,
        NodeRef::AlterDomainStmt(s) => alter_domain(r, s)?,
        NodeRef::DefineStmt(s) if is_define_kind(s.kind) => define(r, s)?,
        NodeRef::AlterTsdictionaryStmt(s) => {
            r.text("ALTER TEXT SEARCH DICTIONARY ");
            r.names(&s.dictname)?;
            r.text(" ");
            definition(r, &s.options)?;
        }
        NodeRef::AlterTsconfigurationStmt(s) => alter_ts_configuration(r, s)?,
        NodeRef::AlterCollationStmt(s) => {
            r.text("ALTER COLLATION ");
            r.names(&s.collname)?;
            r.text(" REFRESH VERSION");
        }
        NodeRef::CreateExtensionStmt(s) => create_extension(r, s)?,
        NodeRef::AlterExtensionStmt(s) => alter_extension(r, s)?,
        NodeRef::CreateTableSpaceStmt(s) => create_tablespace(r, s)?,
        NodeRef::AlterTableSpaceOptionsStmt(s) => {
            r.text("ALTER TABLESPACE ");
            r.ident(&s.tablespacename)?;
            r.text(if s.is_reset { " RESET " } else { " SET " });
            reloptions(r, &s.options)?;
        }
        NodeRef::DropTableSpaceStmt(s) => {
            r.text(if s.missing_ok {
                "DROP TABLESPACE IF EXISTS "
            } else {
                "DROP TABLESPACE "
            });
            r.ident(&s.tablespacename)?;
        }
        NodeRef::CreateAmStmt(s) => {
            r.text("CREATE ACCESS METHOD ");
            r.ident(&s.amname)?;
            r.text(match s.amtype.as_str() {
                "i" => " TYPE INDEX HANDLER ",
                "t" => " TYPE TABLE HANDLER ",
                _ => return Err(unsupported("access method type")),
            });
            r.names(&s.handler_name)?;
        }
        NodeRef::CreateConversionStmt(s) => {
            r.text(if s.def {
                "CREATE DEFAULT CONVERSION "
            } else {
                "CREATE CONVERSION "
            });
            r.names(&s.conversion_name)?;
            r.text(" FOR ");
            r.literal(&s.for_encoding_name)?;
            r.text(" TO ");
            r.literal(&s.to_encoding_name)?;
            r.text(" FROM ");
            r.names(&s.func_name)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn create_schema<'a>(r: &mut Render<'a>, s: &'a p::CreateSchemaStmt) -> Result<()> {
    let p::CreateSchemaStmt {
        schemaname,
        authrole,
        schema_elts,
        if_not_exists,
    } = s;
    require(
        (!schemaname.is_empty() || authrole.is_some())
            && (!if_not_exists || schema_elts.is_empty()),
        "CREATE SCHEMA fields",
    )?;
    r.text(if *if_not_exists {
        "CREATE SCHEMA IF NOT EXISTS"
    } else {
        "CREATE SCHEMA"
    });
    if !schemaname.is_empty() {
        r.text(" ");
        r.ident(schemaname)?;
    }
    if let Some(role) = authrole {
        r.text(" AUTHORIZATION ");
        role_spec(r, role)?;
    }
    for element in schema_elts {
        // schema_stmt; each element is queued and rendered as a statement.
        require(
            matches!(
                node_ref(element)?,
                NodeRef::CreateStmt(_)
                    | NodeRef::IndexStmt(_)
                    | NodeRef::CreateSeqStmt(_)
                    | NodeRef::CreateTrigStmt(_)
                    | NodeRef::GrantStmt(_)
                    | NodeRef::ViewStmt(_)
            ),
            "schema element",
        )?;
        r.text(" ");
        r.node(element)?;
    }
    Ok(())
}

fn create_sequence<'a>(r: &mut Render<'a>, s: &'a p::CreateSeqStmt) -> Result<()> {
    let p::CreateSeqStmt {
        sequence,
        options,
        owner_id,
        for_identity,
        if_not_exists,
    } = s;
    require(*owner_id == 0 && !for_identity, "analyzed CREATE SEQUENCE")?;
    let sequence = required(sequence, "created sequence")?;
    r.text("CREATE ");
    r.text(persistence(&sequence.relpersistence, &["p", "t", "u"])?);
    r.text(if *if_not_exists {
        "SEQUENCE IF NOT EXISTS "
    } else {
        "SEQUENCE "
    });
    qualified_name_with(r, sequence, &["p", "t", "u"])?;
    if !options.is_empty() {
        r.text(" ");
        seq_options(r, options, SeqOptions::Sequence)?;
    }
    Ok(())
}

fn alter_sequence<'a>(r: &mut Render<'a>, s: &'a p::AlterSeqStmt) -> Result<()> {
    let p::AlterSeqStmt {
        sequence,
        options,
        for_identity,
        missing_ok,
    } = s;
    require(!for_identity, "analyzed ALTER SEQUENCE")?;
    r.text(if *missing_ok {
        "ALTER SEQUENCE IF EXISTS "
    } else {
        "ALTER SEQUENCE "
    });
    qualified_name(r, required(sequence, "altered sequence")?)?;
    r.text(" ");
    seq_options(r, options, SeqOptions::Sequence)
}

fn composite_type<'a>(r: &mut Render<'a>, s: &'a p::CompositeTypeStmt) -> Result<()> {
    let p::CompositeTypeStmt {
        typevar,
        coldeflist,
    } = s;
    r.text("CREATE TYPE ");
    super::type_relation(r, required(typevar, "composite type name")?)?;
    r.text(" AS (");
    for (i, node) in coldeflist.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        let NodeRef::ColumnDef(c) = node_ref(node)? else {
            return Err(unsupported("expected attribute"));
        };
        column_def(r, c, Column::Attribute)?;
    }
    r.text(")");
    Ok(())
}

fn create_enum(r: &mut Render<'_>, s: &p::CreateEnumStmt) -> Result<()> {
    r.text("CREATE TYPE ");
    r.names(&s.type_name)?;
    r.text(" AS ENUM (");
    for (i, value) in s.vals.iter().enumerate() {
        if i != 0 {
            r.text(", ");
        }
        r.literal(string(value)?)?;
    }
    r.text(")");
    Ok(())
}

fn alter_enum(r: &mut Render<'_>, s: &p::AlterEnumStmt) -> Result<()> {
    let p::AlterEnumStmt {
        type_name,
        old_val,
        new_val,
        new_val_neighbor,
        new_val_is_after,
        skip_if_new_val_exists,
    } = s;
    // The protobuf holds NULL and '' alike, so RENAME VALUE '' TO 'x' and
    // ADD VALUE 'x' BEFORE '' have one tree. Neither is rendered.
    //
    // Plain ADD VALUE 'x' (old_val and new_val_neighbor NULL, new_val_is_after
    // true) shares its tree with ADD VALUE 'x' AFTER ''. proto3 strings cannot
    // tell NULL from '', in libpg_query too, so no protobuf consumer can tell
    // them apart. It is rendered as the plain form, the one real DDL uses.
    require(
        !(old_val.is_empty() && new_val_neighbor.is_empty() && !new_val_is_after),
        "ambiguous enum value change",
    )?;
    r.text("ALTER TYPE ");
    r.names(type_name)?;
    if !old_val.is_empty() {
        require(
            new_val_neighbor.is_empty() && !new_val_is_after && !skip_if_new_val_exists,
            "RENAME VALUE fields",
        )?;
        r.text(" RENAME VALUE ");
        r.literal(old_val)?;
        r.text(" TO ");
        return r.literal(new_val);
    }
    r.text(if *skip_if_new_val_exists {
        " ADD VALUE IF NOT EXISTS "
    } else {
        " ADD VALUE "
    });
    r.literal(new_val)?;
    if !new_val_neighbor.is_empty() {
        r.text(if *new_val_is_after {
            " AFTER "
        } else {
            " BEFORE "
        });
        r.literal(new_val_neighbor)?;
    }
    Ok(())
}

fn create_domain<'a>(r: &mut Render<'a>, s: &'a p::CreateDomainStmt) -> Result<()> {
    let p::CreateDomainStmt {
        domainname,
        type_name: ty,
        coll_clause,
        constraints,
    } = s;
    r.text("CREATE DOMAIN ");
    r.names(domainname)?;
    r.text(" AS ");
    type_name(r, required(ty, "domain base type")?)?;
    if let Some(clause) = coll_clause {
        collate_clause(r, clause)?;
    }
    for node in constraints {
        let NodeRef::Constraint(c) = node_ref(node)? else {
            return Err(unsupported("expected domain constraint"));
        };
        r.text(" ");
        constraint(r, c, Constraint::Column)?;
    }
    Ok(())
}

fn alter_domain<'a>(r: &mut Render<'a>, s: &'a p::AlterDomainStmt) -> Result<()> {
    let p::AlterDomainStmt {
        subtype,
        type_name,
        name,
        def,
        behavior,
        missing_ok,
    } = s;
    let kind = subtype.as_str();
    require(
        (kind == "X" || (!missing_ok && default_behavior(*behavior).is_ok()))
            && (matches!(kind, "X" | "V") || name.is_empty())
            && (matches!(kind, "T" | "C") || def.is_none()),
        "ALTER DOMAIN fields",
    )?;
    r.text("ALTER DOMAIN ");
    r.names(type_name)?;
    match kind {
        "T" => match def {
            Some(value) => {
                r.text(" SET DEFAULT ");
                r.value(value)?;
            }
            None => r.text(" DROP DEFAULT"),
        },
        "N" => r.text(" DROP NOT NULL"),
        "O" => r.text(" SET NOT NULL"),
        "C" => {
            let NodeRef::Constraint(c) = node_ref(required(def, "domain constraint")?)? else {
                return Err(unsupported("domain constraint"));
            };
            require(
                matches!(
                    p::ConstrType::try_from(c.contype),
                    Ok(p::ConstrType::ConstrCheck | p::ConstrType::ConstrNotnull)
                ),
                "domain constraint type",
            )?;
            r.text(" ADD ");
            constraint(r, c, Constraint::Domain)?;
        }
        "X" => {
            r.text(if *missing_ok {
                " DROP CONSTRAINT IF EXISTS "
            } else {
                " DROP CONSTRAINT "
            });
            r.ident(name)?;
            drop_behavior(r, *behavior)?;
        }
        "V" => {
            r.text(" VALIDATE CONSTRAINT ");
            r.ident(name)?;
        }
        _ => return Err(unsupported("ALTER DOMAIN subcommand")),
    }
    Ok(())
}

fn define<'a>(r: &mut Render<'a>, s: &'a p::DefineStmt) -> Result<()> {
    let p::DefineStmt {
        kind,
        oldstyle,
        defnames,
        args,
        definition: defs,
        if_not_exists,
        replace,
    } = s;
    let kind = super::object_type(*kind)?;
    require(
        !oldstyle && args.is_empty() && !replace && (!if_not_exists || kind == O::ObjectCollation),
        "CREATE definition fields",
    )?;
    r.text(match kind {
        O::ObjectType => "CREATE TYPE ",
        O::ObjectCollation => "CREATE COLLATION ",
        O::ObjectTsparser => "CREATE TEXT SEARCH PARSER ",
        O::ObjectTsdictionary => "CREATE TEXT SEARCH DICTIONARY ",
        O::ObjectTstemplate => "CREATE TEXT SEARCH TEMPLATE ",
        O::ObjectTsconfiguration => "CREATE TEXT SEARCH CONFIGURATION ",
        _ => return Err(unsupported("CREATE definition kind")),
    });
    if *if_not_exists {
        r.text("IF NOT EXISTS ");
    }
    r.names(defnames)?;
    if kind == O::ObjectCollation {
        // CREATE COLLATION ... FROM any_name is the only list-valued `from`.
        if let [only] = defs.as_slice() {
            if let NodeRef::DefElem(def) = node_ref(only)? {
                if let (Some(NodeRef::List(names)), "from", "", 1) = (
                    def.arg.as_deref().map(node_ref).transpose()?,
                    def.defname.as_str(),
                    def.defnamespace.as_str(),
                    def.defaction,
                ) {
                    r.text(" FROM ");
                    return r.names(&names.items);
                }
            }
        }
    }
    if kind == O::ObjectType && defs.is_empty() {
        // A shell type.
        return Ok(());
    }
    r.text(" ");
    definition(r, defs)
}

fn alter_ts_configuration(r: &mut Render<'_>, s: &p::AlterTsConfigurationStmt) -> Result<()> {
    use p::AlterTsConfigType as K;
    let p::AlterTsConfigurationStmt {
        kind,
        cfgname,
        tokentype,
        dicts,
        r#override,
        replace,
        missing_ok,
    } = s;
    let kind = K::try_from(*kind).map_err(|_| unsupported("text search mapping action"))?;
    require(
        *r#override == (kind == K::AlterTsconfigAlterMappingForToken)
            && *replace
                == matches!(
                    kind,
                    K::AlterTsconfigReplaceDict | K::AlterTsconfigReplaceDictForToken
                )
            && (!missing_ok || kind == K::AlterTsconfigDropMapping)
            && (tokentype.is_empty() == (kind == K::AlterTsconfigReplaceDict)),
        "text search mapping fields",
    )?;
    r.text("ALTER TEXT SEARCH CONFIGURATION ");
    r.names(cfgname)?;
    match kind {
        K::AlterTsconfigAddMapping | K::AlterTsconfigAlterMappingForToken => {
            r.text(if kind == K::AlterTsconfigAddMapping {
                " ADD MAPPING FOR "
            } else {
                " ALTER MAPPING FOR "
            });
            name_list(r, tokentype)?;
            r.text(" WITH ");
            any_name_list(r, dicts)?;
        }
        K::AlterTsconfigReplaceDict | K::AlterTsconfigReplaceDictForToken => {
            let [old, new] = dicts.as_slice() else {
                return Err(unsupported("text search dictionary replacement"));
            };
            r.text(" ALTER MAPPING");
            if kind == K::AlterTsconfigReplaceDictForToken {
                r.text(" FOR ");
                name_list(r, tokentype)?;
            }
            r.text(" REPLACE ");
            r.names(list(old)?)?;
            r.text(" WITH ");
            r.names(list(new)?)?;
        }
        K::AlterTsconfigDropMapping => {
            require(dicts.is_empty(), "DROP MAPPING dictionaries")?;
            r.text(if *missing_ok {
                " DROP MAPPING IF EXISTS FOR "
            } else {
                " DROP MAPPING FOR "
            });
            name_list(r, tokentype)?;
        }
        K::AlterTsconfigTypeUndefined => return Err(unsupported("text search mapping action")),
    }
    Ok(())
}

/// An extension option's String argument.
fn option_string(def: &p::DefElem) -> Result<&str> {
    string(required(&def.arg, "extension option value")?)
}

fn create_extension(r: &mut Render<'_>, s: &p::CreateExtensionStmt) -> Result<()> {
    let p::CreateExtensionStmt {
        extname,
        if_not_exists,
        options,
    } = s;
    r.text(if *if_not_exists {
        "CREATE EXTENSION IF NOT EXISTS "
    } else {
        "CREATE EXTENSION "
    });
    r.ident(extname)?;
    for node in options {
        let def = super::def_elem_fields(node)?;
        super::unspecified_action(def)?;
        require(def.defnamespace.is_empty(), "option namespace")?;
        match def.defname.as_str() {
            "schema" => {
                r.text(" SCHEMA ");
                r.ident(option_string(def)?)?;
            }
            "new_version" => {
                r.text(" VERSION ");
                r.literal(option_string(def)?)?;
            }
            "cascade" => {
                require(
                    matches!(def.arg.as_deref().map(node_ref).transpose()?,
                        Some(NodeRef::Boolean(b)) if b.boolval),
                    "CASCADE value",
                )?;
                r.text(" CASCADE");
            }
            _ => return Err(unsupported("CREATE EXTENSION option")),
        }
    }
    Ok(())
}

fn alter_extension(r: &mut Render<'_>, s: &p::AlterExtensionStmt) -> Result<()> {
    let p::AlterExtensionStmt { extname, options } = s;
    r.text("ALTER EXTENSION ");
    r.ident(extname)?;
    r.text(" UPDATE");
    for node in options {
        let def = super::def_elem_fields(node)?;
        super::unspecified_action(def)?;
        require(
            def.defnamespace.is_empty() && def.defname == "new_version",
            "ALTER EXTENSION option",
        )?;
        r.text(" TO ");
        r.literal(option_string(def)?)?;
    }
    Ok(())
}

fn create_tablespace<'a>(r: &mut Render<'a>, s: &'a p::CreateTableSpaceStmt) -> Result<()> {
    let p::CreateTableSpaceStmt {
        tablespacename,
        owner,
        location,
        options,
    } = s;
    r.text("CREATE TABLESPACE ");
    r.ident(tablespacename)?;
    if let Some(owner) = owner {
        r.text(" OWNER ");
        role_spec(r, owner)?;
    }
    r.text(" LOCATION ");
    r.literal(location)?;
    with_options(r, options)
}
