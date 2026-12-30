//! Policies, grants, default privileges, roles, owned objects and security
//! labels.

use super::{
    any_name_list, boolean, def_elem, drop_behavior, function_list, is_restrict, joined_name, list,
    name_list, numeric, relation, relation_list, required, role_id, role_list, role_spec,
    set_clause, signed_int, string, SetContext,
};
use crate::deparse::{node_ref, unsupported, Render};
use crate::error::Result;
use crate::protobuf as p;
use crate::NodeRef;

pub(super) fn render<'a>(r: &mut Render<'a>, node: NodeRef<'a>) -> Result<bool> {
    match node {
        NodeRef::CreatePolicyStmt(stmt) => {
            r.text("CREATE POLICY ");
            r.ident(&stmt.policy_name)?;
            r.text(" ON ");
            relation(
                r,
                required(stmt.table.as_ref(), "missing policy table")?,
                false,
            )?;
            r.text(if stmt.permissive {
                " AS PERMISSIVE"
            } else {
                " AS RESTRICTIVE"
            });
            r.text(match stmt.cmd_name.as_str() {
                "all" => " FOR ALL",
                "select" => " FOR SELECT",
                "insert" => " FOR INSERT",
                "update" => " FOR UPDATE",
                "delete" => " FOR DELETE",
                _ => return Err(unsupported("invalid policy command")),
            });
            // An omitted TO list is the list of PUBLIC.
            r.text(" TO ");
            role_list(r, &stmt.roles)?;
            policy_expressions(r, stmt.qual.as_deref(), stmt.with_check.as_deref())?;
        }
        NodeRef::AlterPolicyStmt(stmt) => {
            r.text("ALTER POLICY ");
            r.ident(&stmt.policy_name)?;
            r.text(" ON ");
            relation(
                r,
                required(stmt.table.as_ref(), "missing policy table")?,
                false,
            )?;
            if !stmt.roles.is_empty() {
                r.text(" TO ");
                role_list(r, &stmt.roles)?;
            }
            policy_expressions(r, stmt.qual.as_deref(), stmt.with_check.as_deref())?;
        }
        NodeRef::GrantStmt(stmt) => grant(r, stmt, false)?,
        NodeRef::GrantRoleStmt(stmt) => grant_role(r, stmt)?,
        NodeRef::AlterDefaultPrivilegesStmt(stmt) => {
            r.text("ALTER DEFAULT PRIVILEGES");
            for node in &stmt.options {
                let elem = def_elem(node)?;
                let items = list(required(elem.arg.as_deref(), "missing option value")?)?;
                match elem.defname.as_str() {
                    "schemas" => {
                        r.text(" IN SCHEMA ");
                        name_list(r, items)?;
                    }
                    "roles" => {
                        r.text(" FOR ROLE ");
                        role_list(r, items)?;
                    }
                    _ => return Err(unsupported("invalid default privileges option")),
                }
            }
            r.text(" ");
            grant(
                r,
                required(stmt.action.as_ref(), "missing default privileges")?,
                true,
            )?;
        }
        NodeRef::CreateRoleStmt(stmt) => {
            use p::RoleStmtType as T;
            r.text(match T::try_from(stmt.stmt_type) {
                Ok(T::RolestmtRole) => "CREATE ROLE ",
                Ok(T::RolestmtUser) => "CREATE USER ",
                Ok(T::RolestmtGroup) => "CREATE GROUP ",
                _ => return Err(unsupported("invalid CREATE ROLE kind")),
            });
            role_id(r, &stmt.role)?;
            r.text(" WITH");
            role_options(r, &stmt.options, true)?;
        }
        NodeRef::AlterRoleStmt(stmt) => {
            let role = required(stmt.role.as_ref(), "missing role")?;
            match stmt.action {
                1 => {
                    r.text("ALTER ROLE ");
                    role_spec(r, role)?;
                    r.text(" WITH");
                    role_options(r, &stmt.options, false)?;
                }
                // Only ALTER GROUP ... DROP USER removes members.
                -1 => {
                    let [option] = stmt.options.as_slice() else {
                        return Err(unsupported("invalid ALTER GROUP"));
                    };
                    let elem = def_elem(option)?;
                    if elem.defname != "rolemembers" {
                        return Err(unsupported("invalid ALTER GROUP"));
                    }
                    r.text("ALTER GROUP ");
                    role_spec(r, role)?;
                    r.text(" DROP USER ");
                    role_list(r, list(required(elem.arg.as_deref(), "missing members")?)?)?;
                }
                _ => return Err(unsupported("invalid ALTER ROLE action")),
            }
        }
        NodeRef::AlterRoleSetStmt(stmt) => {
            r.text("ALTER ROLE ");
            match &stmt.role {
                Some(role) => role_spec(r, role)?,
                None => r.text("ALL"),
            }
            if !stmt.database.is_empty() {
                r.text(" IN DATABASE ");
                r.ident(&stmt.database)?;
            }
            r.text(" ");
            let set = required(stmt.setstmt.as_ref(), "missing SET")?;
            set_clause(r, set, SetContext::SetReset)?;
        }
        NodeRef::DropRoleStmt(stmt) => {
            r.text(if stmt.missing_ok {
                "DROP ROLE IF EXISTS "
            } else {
                "DROP ROLE "
            });
            role_list(r, &stmt.roles)?;
        }
        NodeRef::ReassignOwnedStmt(stmt) => {
            r.text("REASSIGN OWNED BY ");
            role_list(r, &stmt.roles)?;
            r.text(" TO ");
            role_spec(r, required(stmt.newrole.as_ref(), "missing new owner")?)?;
        }
        NodeRef::DropOwnedStmt(stmt) => {
            r.text("DROP OWNED BY ");
            role_list(r, &stmt.roles)?;
            drop_behavior(r, stmt.behavior)?;
        }
        NodeRef::SecLabelStmt(stmt) => {
            r.text("SECURITY LABEL");
            if !stmt.provider.is_empty() {
                r.text(" FOR ");
                r.literal(&stmt.provider)?;
            }
            r.text(" ON ");
            let object = required(stmt.object.as_deref(), "missing labeled object")?;
            super::utility::object(r, stmt.objtype, object, true)?;
            // An empty label and NULL are the same raw value.
            r.text(" IS ");
            if stmt.label.is_empty() {
                r.text("NULL");
            } else {
                r.literal(&stmt.label)?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn policy_expressions<'a>(
    r: &mut Render<'a>,
    qual: Option<&'a p::Node>,
    with_check: Option<&'a p::Node>,
) -> Result<()> {
    if let Some(qual) = qual {
        r.text(" USING (");
        r.value(qual)?;
        r.text(")");
    }
    if let Some(check) = with_check {
        r.text(" WITH CHECK (");
        r.value(check)?;
        r.text(")");
    }
    Ok(())
}

/// `privilege` items, or ALL for an empty list.
fn privileges<'a>(r: &mut Render<'a>, nodes: &'a [p::Node], allow_all: bool) -> Result<()> {
    if nodes.is_empty() {
        if !allow_all {
            return Err(unsupported("empty privilege list"));
        }
        r.text("ALL PRIVILEGES");
        return Ok(());
    }
    for (index, node) in nodes.iter().enumerate() {
        if index != 0 {
            r.text(", ");
        }
        let NodeRef::AccessPriv(privilege) = node_ref(node)? else {
            return Err(unsupported("invalid privilege"));
        };
        match privilege.priv_name.as_str() {
            // ALL (columns) is a list of one nameless privilege.
            "" if allow_all && nodes.len() == 1 && !privilege.cols.is_empty() => {
                r.text("ALL PRIVILEGES");
            }
            "" => return Err(unsupported("invalid privilege")),
            "select" => r.text("SELECT"),
            "references" => r.text("REFERENCES"),
            "create" => r.text("CREATE"),
            "alter system" if privilege.cols.is_empty() => r.text("ALTER SYSTEM"),
            name => r.ident(name)?,
        }
        if !privilege.cols.is_empty() {
            r.text(" (");
            name_list(r, &privilege.cols)?;
            r.text(")");
        }
    }
    Ok(())
}

/// GRANT and REVOKE on objects; with `defaults`, the action of ALTER
/// DEFAULT PRIVILEGES.
fn grant<'a>(r: &mut Render<'a>, stmt: &'a p::GrantStmt, defaults: bool) -> Result<()> {
    use p::{GrantTargetType as G, ObjectType as O};
    let targtype = G::try_from(stmt.targtype).map_err(|_| unsupported("grant target"))?;
    if defaults != (targtype == G::AclTargetDefaults) || (defaults && stmt.grantor.is_some()) {
        return Err(unsupported("invalid grant target"));
    }
    if stmt.is_grant {
        if !is_restrict(stmt.behavior) {
            return Err(unsupported("GRANT with CASCADE"));
        }
        r.text("GRANT ");
    } else {
        r.text(if stmt.grant_option {
            "REVOKE GRANT OPTION FOR "
        } else {
            "REVOKE "
        });
    }
    privileges(r, &stmt.privileges, true)?;
    r.text(" ON ");
    let objtype = O::try_from(stmt.objtype).map_err(|_| unsupported("grant object type"))?;
    match targtype {
        G::AclTargetObject => {
            let objects = &stmt.objects;
            match objtype {
                O::ObjectTable => {
                    r.text("TABLE ");
                    relation_list(r, objects, false)?;
                }
                O::ObjectSequence => {
                    r.text("SEQUENCE ");
                    relation_list(r, objects, false)?;
                }
                O::ObjectFdw => {
                    r.text("FOREIGN DATA WRAPPER ");
                    name_list(r, objects)?;
                }
                O::ObjectForeignServer => {
                    r.text("FOREIGN SERVER ");
                    name_list(r, objects)?;
                }
                O::ObjectFunction | O::ObjectProcedure | O::ObjectRoutine => {
                    r.text(match objtype {
                        O::ObjectFunction => "FUNCTION ",
                        O::ObjectProcedure => "PROCEDURE ",
                        _ => "ROUTINE ",
                    });
                    function_list(r, objects)?;
                }
                O::ObjectDatabase | O::ObjectLanguage | O::ObjectSchema | O::ObjectTablespace => {
                    r.text(match objtype {
                        O::ObjectDatabase => "DATABASE ",
                        O::ObjectLanguage => "LANGUAGE ",
                        O::ObjectSchema => "SCHEMA ",
                        _ => "TABLESPACE ",
                    });
                    name_list(r, objects)?;
                }
                O::ObjectDomain | O::ObjectType => {
                    r.text(if objtype == O::ObjectDomain {
                        "DOMAIN "
                    } else {
                        "TYPE "
                    });
                    any_name_list(r, objects)?;
                }
                O::ObjectLargeobject => {
                    r.text("LARGE OBJECT ");
                    if objects.is_empty() {
                        return Err(unsupported("empty large object list"));
                    }
                    for (index, node) in objects.iter().enumerate() {
                        if index != 0 {
                            r.text(", ");
                        }
                        numeric(r, node)?;
                    }
                }
                O::ObjectParameterAcl => {
                    r.text("PARAMETER ");
                    if objects.is_empty() {
                        return Err(unsupported("empty parameter list"));
                    }
                    for (index, node) in objects.iter().enumerate() {
                        if index != 0 {
                            r.text(", ");
                        }
                        joined_name(r, string(node)?)?;
                    }
                }
                _ => return Err(unsupported("invalid grant object type")),
            }
        }
        G::AclTargetAllInSchema => {
            r.text(match objtype {
                O::ObjectTable => "ALL TABLES IN SCHEMA ",
                O::ObjectSequence => "ALL SEQUENCES IN SCHEMA ",
                O::ObjectFunction => "ALL FUNCTIONS IN SCHEMA ",
                O::ObjectProcedure => "ALL PROCEDURES IN SCHEMA ",
                O::ObjectRoutine => "ALL ROUTINES IN SCHEMA ",
                _ => return Err(unsupported("invalid grant object type")),
            });
            name_list(r, &stmt.objects)?;
        }
        G::AclTargetDefaults => {
            if !stmt.objects.is_empty() {
                return Err(unsupported("objects in default privileges"));
            }
            r.text(match objtype {
                O::ObjectTable => "TABLES",
                O::ObjectFunction => "FUNCTIONS",
                O::ObjectSequence => "SEQUENCES",
                O::ObjectType => "TYPES",
                O::ObjectSchema => "SCHEMAS",
                _ => return Err(unsupported("invalid grant object type")),
            });
        }
        G::Undefined => return Err(unsupported("invalid grant target")),
    }
    r.text(if stmt.is_grant { " TO " } else { " FROM " });
    role_list(r, &stmt.grantees)?;
    if stmt.is_grant && stmt.grant_option {
        r.text(" WITH GRANT OPTION");
    }
    if let Some(grantor) = &stmt.grantor {
        r.text(" GRANTED BY ");
        role_spec(r, grantor)?;
    }
    if !stmt.is_grant {
        drop_behavior(r, stmt.behavior)?;
    }
    Ok(())
}

fn grant_role<'a>(r: &mut Render<'a>, stmt: &'a p::GrantRoleStmt) -> Result<()> {
    if stmt.is_grant {
        if !is_restrict(stmt.behavior) {
            return Err(unsupported("GRANT with CASCADE"));
        }
        r.text("GRANT ");
        privileges(r, &stmt.granted_roles, false)?;
        r.text(" TO ");
        role_list(r, &stmt.grantee_roles)?;
        for (index, node) in stmt.opt.iter().enumerate() {
            r.text(if index == 0 { " WITH " } else { ", " });
            let elem = def_elem(node)?;
            // The lexer turns WITH before ORDINALITY or TIME into WITH_LA,
            // which grant_role_opt_list does not follow; quoted, they are IDENT.
            if matches!(elem.defname.as_str(), "ordinality" | "time") {
                r.owned(format!("\"{}\"", elem.defname));
            } else {
                r.ident(&elem.defname)?;
            }
            r.text(if boolean(elem.arg.as_deref())? {
                " TRUE"
            } else {
                " FALSE"
            });
        }
    } else {
        r.text("REVOKE ");
        match stmt.opt.as_slice() {
            [] => {}
            // REVOKE name OPTION FOR is one option set to false.
            [option] => {
                let elem = def_elem(option)?;
                if boolean(elem.arg.as_deref())? {
                    return Err(unsupported("invalid REVOKE option"));
                }
                r.ident(&elem.defname)?;
                r.text(" OPTION FOR ");
            }
            _ => return Err(unsupported("invalid REVOKE options")),
        }
        privileges(r, &stmt.granted_roles, false)?;
        r.text(" FROM ");
        role_list(r, &stmt.grantee_roles)?;
    }
    if let Some(grantor) = &stmt.grantor {
        r.text(" GRANTED BY ");
        role_spec(r, grantor)?;
    }
    if !stmt.is_grant {
        drop_behavior(r, stmt.behavior)?;
    }
    Ok(())
}

/// `OptRoleList` (`create`) or `AlterOptRoleList`.
fn role_options<'a>(r: &mut Render<'a>, nodes: &'a [p::Node], create: bool) -> Result<()> {
    for node in nodes {
        let elem = def_elem(node)?;
        let arg = elem.arg.as_deref();
        r.text(" ");
        let flag = |on: &'static str, off: &'static str| -> Result<&'static str> {
            Ok(if boolean(arg)? { on } else { off })
        };
        match elem.defname.as_str() {
            "password" => match arg {
                None => r.text("PASSWORD NULL"),
                Some(value) => {
                    r.text("PASSWORD ");
                    // Patch 01 adds PASSWORD $n.
                    match node_ref(value)? {
                        NodeRef::ParamRef(param) => r.reference(param.to_ref()),
                        _ => r.literal(string(value)?)?,
                    }
                }
            },
            "inherit" => r.text(flag("INHERIT", "NOINHERIT")?),
            "superuser" => r.text(flag("SUPERUSER", "NOSUPERUSER")?),
            "createrole" => r.text(flag("CREATEROLE", "NOCREATEROLE")?),
            "isreplication" => r.text(flag("REPLICATION", "NOREPLICATION")?),
            "createdb" => r.text(flag("CREATEDB", "NOCREATEDB")?),
            "canlogin" => r.text(flag("LOGIN", "NOLOGIN")?),
            "bypassrls" => r.text(flag("BYPASSRLS", "NOBYPASSRLS")?),
            "connectionlimit" => {
                let NodeRef::Integer(limit) = node_ref(required(arg, "missing limit")?)? else {
                    return Err(unsupported("invalid connection limit"));
                };
                r.text("CONNECTION LIMIT ");
                r.owned(signed_int(limit.ival.into())?);
            }
            "validUntil" => {
                r.text("VALID UNTIL ");
                r.literal(string(required(arg, "missing VALID UNTIL")?)?)?;
            }
            name @ ("rolemembers" | "adminmembers" | "addroleto") => {
                r.text(match (name, create) {
                    ("rolemembers", true) => "ROLE ",
                    ("rolemembers", false) => "USER ",
                    ("adminmembers", true) => "ADMIN ",
                    ("addroleto", true) => "IN ROLE ",
                    _ => return Err(unsupported("invalid role option")),
                });
                role_list(r, list(required(arg, "missing role list")?)?)?;
            }
            "sysid" if create => {
                let NodeRef::Integer(id) = node_ref(required(arg, "missing SYSID")?)? else {
                    return Err(unsupported("invalid SYSID"));
                };
                if id.ival < 0 {
                    return Err(unsupported("invalid SYSID"));
                }
                r.text("SYSID ");
                r.owned(id.ival.to_string());
            }
            _ => return Err(unsupported("invalid role option")),
        }
    }
    Ok(())
}
