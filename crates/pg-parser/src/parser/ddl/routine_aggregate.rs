//! Aggregates (Wave 3 W3-d): `CREATE [OR REPLACE] AGGREGATE` in both
//! styles (`DefineStmt`, gram.y 6235 and 6247), `ALTER AGGREGATE ...
//! RENAME TO`, `OWNER TO` and `SET SCHEMA` (gram.y 9278, 10290, 9955), and
//! `DROP AGGREGATE` (`RemoveAggrStmt`, gram.y 8938).
//!
//! The trees are the oracle's (`pg-parser-oracle dump-ast`):
//! - `aggr_args` (gram.y 8564) is a two-item list: a `List` of the
//!   `FunctionParameter`s (a `NULL` item, `Node { node: None }`, for
//!   `(*)`), then an `Integer`: -1 with no `ORDER BY`, else how many
//!   arguments come before it (0 for `(ORDER BY ...)`);
//! - `aggregate_with_argtypes` (gram.y 8588) is an `ObjectWithArgs` of the
//!   name, the parameters' types (`extractArgTypes`) and the parameters;
//! - a new-style `definition` is the shared `def_list`
//!   ([`Parser::parse_definition`]); an old-style one is `IDENT '='
//!   def_arg` items (gram.y 6441), so a keyword name (`parallel = safe`)
//!   is a syntax error there.
//!
//! Two of gram.y's actions reject: an `OUT` or `INOUT` argument
//! ("aggregates cannot have output arguments", gram.y 8524), and an
//! ordered-set aggregate whose last direct argument is `VARIADIC` but
//! whose aggregated arguments are not exactly one `VARIADIC` argument of
//! the same type (`makeOrderedSetArgs`, gram.y 18816). "The same type" is
//! PostgreSQL's `equal()` of the two `TypeName`s, which ignores locations
//! ([`same_type`]).

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{
    def_elem_node, drop_stmt, integer_node, is_ident, is_op, keyword_id, list_node, make_def_elem,
    node_of, rename_node, rename_stmt,
};
use crate::parser::ddl::signature::{
    extract_arg_types, function_parameter_node, object_with_args_node,
};
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, AlterObjectSchemaStmt, AlterOwnerStmt, DefineStmt, FunctionParameter,
    FunctionParameterMode, Node, ObjectType, ObjectWithArgs, RenameStmt, Token as PgToken,
    TypeName,
};

/// `aggr_args` (gram.y 8564) read: the parameters (direct ones first) and
/// the number before `ORDER BY` (-1 with none).
struct AggrArgs {
    params: Vec<Node>,
    ndirect: i32,
}

impl AggrArgs {
    /// `DefineStmt.args`: `list_make2(params, makeInteger(ndirect))`, the
    /// parameters a `NULL` item when there are none (`(*)`).
    fn into_define_args(self) -> Vec<Node> {
        let params = if self.params.is_empty() {
            Node { node: None }
        } else {
            list_node(self.params)
        };
        vec![params, integer_node(self.ndirect)]
    }

    /// `aggregate_with_argtypes` (gram.y 8588) of `objname`, its
    /// `objargs` taken from `copy`, a second read of the same arguments
    /// (parser/ddl/signature.rs: a deep type is never cloned).
    fn into_object(self, objname: Vec<Node>, copy: AggrArgs) -> ObjectWithArgs {
        ObjectWithArgs {
            objname,
            objargs: extract_arg_types(copy.params),
            objfuncargs: self.params,
            args_unspecified: false,
        }
    }
}

/// The `FunctionParameter` of an `aggr_arg` node.
fn param(node: &Node) -> Option<&FunctionParameter> {
    match &node.node {
        Some(node::Node::FunctionParameter(p)) => Some(p),
        _ => None,
    }
}

/// PostgreSQL's `equal()` of two `TypeName`s (it skips every location):
/// `Some(true)` or `Some(false)` when it can be decided here. Type
/// modifiers are compared when they are constants, column references or
/// parameters, and differ when their node kinds differ; for two other
/// expressions of one kind (`numeric(1 + 1)`) this gives `None`, and the
/// caller is Unsupported rather than guess.
fn same_type(a: &TypeName, b: &TypeName) -> Option<bool> {
    if a.names != b.names
        || a.type_oid != b.type_oid
        || a.setof != b.setof
        || a.pct_type != b.pct_type
        || a.typemod != b.typemod
        || a.array_bounds != b.array_bounds
    {
        return Some(false);
    }
    if a.typmods.len() != b.typmods.len() {
        return Some(false);
    }
    for (x, y) in a.typmods.iter().zip(&b.typmods) {
        let same = match (&x.node, &y.node) {
            (Some(node::Node::AConst(x)), Some(node::Node::AConst(y))) => {
                x.isnull == y.isnull && x.val == y.val
            }
            // `fields` are `String` and `A_Star` nodes, which have no
            // location.
            (Some(node::Node::ColumnRef(x)), Some(node::Node::ColumnRef(y))) => {
                x.fields == y.fields
            }
            (Some(node::Node::ParamRef(x)), Some(node::Node::ParamRef(y))) => x.number == y.number,
            (Some(x), Some(y)) if std::mem::discriminant(x) != std::mem::discriminant(y) => false,
            _ => return None,
        };
        if !same {
            return Some(false);
        }
    }
    Some(true)
}

impl<'a> Parser<'a> {
    /// `CREATE [OR REPLACE] AGGREGATE func_name ...` with the cursor at
    /// `AGGREGATE` (`replace` is `opt_or_replace`): `aggr_args definition`
    /// (new style), or `old_aggr_definition` (old style, `oldstyle` true,
    /// no `args`). Both start with `(`; the old style is the one whose
    /// `(` is followed by `IDENT '='`, which no `aggr_arg` starts with (a
    /// `func_arg` takes no `=`).
    pub(super) fn parse_create_aggregate(&mut self, replace: bool) -> Result<Node> {
        self.bump();
        let defnames = self.parse_func_name()?;
        let old_style = self.peek().is_some_and(|t| t.kind == TokenKind::LParen)
            && self.peek_nth(1).is_some_and(is_ident)
            && is_op(self.sql, self.peek_nth(2), "=");
        let mut stmt = Box::new(DefineStmt {
            kind: ObjectType::ObjectAggregate.into(),
            oldstyle: old_style,
            defnames,
            replace,
            ..DefineStmt::default()
        });
        if old_style {
            stmt.definition = self.parse_old_aggr_definition()?;
        } else {
            stmt.args = self.parse_aggr_args()?.into_define_args();
            stmt.definition = self.parse_definition()?;
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::DefineStmt(*stmt)))
    }

    /// `old_aggr_definition: '(' old_aggr_list ')'` (gram.y 6429), each
    /// `old_aggr_elem: IDENT '=' def_arg` a `DefElem` at its name.
    fn parse_old_aggr_definition(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let name = match self.peek() {
                Some(t) if is_ident(t) => t,
                t => return Err(self.syntax(t)),
            };
            let location = offset_i32(name.span.start)?;
            let defname = self.take_name(name)?;
            if !is_op(self.sql, self.peek(), "=") {
                return Err(self.syntax(self.peek()));
            }
            self.bump();
            let arg = self.parse_def_arg()?;
            list.push(def_elem_node(make_def_elem(defname, Some(arg), location)));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `aggr_args` (gram.y 8564): `'(' '*' ')'`, `'(' aggr_args_list ')'`,
    /// `'(' ORDER BY aggr_args_list ')'` or `'(' aggr_args_list ORDER BY
    /// aggr_args_list ')'`, the last checked by [`Parser::ordered_set_args`].
    fn parse_aggr_args(&mut self) -> Result<AggrArgs> {
        self.expect_token(TokenKind::LParen)?;
        if is_op(self.sql, self.peek(), "*") {
            self.bump();
            self.expect_token(TokenKind::RParen)?;
            return Ok(AggrArgs {
                params: Vec::new(),
                ndirect: -1,
            });
        }
        if self.eat_keyword(PgToken::Order) {
            self.expect_kw(PgToken::By)?;
            let params = self.parse_aggr_args_list()?;
            self.expect_token(TokenKind::RParen)?;
            return Ok(AggrArgs { params, ndirect: 0 });
        }
        let direct = self.parse_aggr_args_list()?;
        let Some(order) = self
            .peek()
            .filter(|t| keyword_id(Some(t)) == Some(PgToken::Order))
        else {
            self.expect_token(TokenKind::RParen)?;
            return Ok(AggrArgs {
                params: direct,
                ndirect: -1,
            });
        };
        self.bump();
        self.expect_kw(PgToken::By)?;
        let ordered = self.parse_aggr_args_list()?;
        self.expect_token(TokenKind::RParen)?;
        self.ordered_set_args(direct, ordered, order.span.start)
    }

    /// `makeOrderedSetArgs` (gram.y 18816) for `direct ORDER BY ordered`,
    /// both non-empty. If the last direct argument is `VARIADIC`, the
    /// ordered ones must be one `VARIADIC` argument of the same type, and
    /// are dropped; else the two lists are joined. The count is the
    /// direct arguments'. `offset` (the `ORDER`) places the Unsupported of
    /// [`same_type`]'s undecided case.
    fn ordered_set_args(
        &self,
        mut direct: Vec<Node>,
        ordered: Vec<Node>,
        offset: usize,
    ) -> Result<AggrArgs> {
        let variadic = i32::from(FunctionParameterMode::FuncParamVariadic);
        let ndirect = offset_i32(direct.len())?;
        let last = direct.last().and_then(param);
        if let Some(last) = last.filter(|p| p.mode == variadic) {
            let first = ordered.first().and_then(param);
            let same = match (first, ordered.len()) {
                (Some(first), 1) if first.mode == variadic => {
                    match (&last.arg_type, &first.arg_type) {
                        (Some(a), Some(b)) => same_type(a, b),
                        _ => Some(false),
                    }
                }
                _ => Some(false),
            };
            match same {
                Some(true) => {}
                Some(false) => {
                    return Err(Error::Syntax {
                        message: "an ordered-set aggregate with a VARIADIC direct argument \
                                  must have one VARIADIC aggregated argument of the same \
                                  data type"
                            .into(),
                        offset,
                    })
                }
                None => {
                    return Err(Error::Unsupported {
                        feature: "VARIADIC ordered-set aggregate arguments whose type \
                                  modifiers are not constants"
                            .into(),
                        offset,
                    })
                }
            }
        } else {
            direct.extend(ordered);
        }
        Ok(AggrArgs {
            params: direct,
            ndirect,
        })
    }

    /// `aggr_args_list` (gram.y 8583): `aggr_arg`s joined by `,`. Each is
    /// a `func_arg` whose mode is none, `IN` or `VARIADIC` (gram.y 8522:
    /// "aggregates cannot have output arguments" for `OUT` and `INOUT`).
    /// What follows the list is the caller's (`)` or `ORDER BY`).
    fn parse_aggr_args_list(&mut self) -> Result<Vec<Node>> {
        let allowed = [
            FunctionParameterMode::FuncParamDefault,
            FunctionParameterMode::FuncParamIn,
            FunctionParameterMode::FuncParamVariadic,
        ]
        .map(i32::from);
        let mut list = Vec::new();
        loop {
            let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
            let arg = self.parse_func_arg()?;
            if !allowed.contains(&arg.mode) {
                return Err(Error::Syntax {
                    message: "aggregates cannot have output arguments".into(),
                    offset,
                });
            }
            list.push(function_parameter_node(arg));
            if !self.eat_kind(TokenKind::Comma) {
                return Ok(list);
            }
        }
    }

    /// `aggregate_with_argtypes` (gram.y 8588): `func_name aggr_args`, an
    /// `ObjectWithArgs`. Unlike `function_with_argtypes`, the arguments
    /// are never left out (the oracle: `DROP AGGREGATE a` at the end).
    pub(in crate::parser::ddl) fn parse_aggregate_with_argtypes(
        &mut self,
    ) -> Result<ObjectWithArgs> {
        let objname = self.parse_func_name()?;
        let (args, copy) = self.read_twice(Self::parse_aggr_args)?;
        Ok(args.into_object(objname, copy))
    }

    /// `DROP AGGREGATE [IF EXISTS] aggregate_with_argtypes_list
    /// opt_drop_behavior` (gram.y 8938), the cursor at `DROP`: a
    /// `DropStmt` of `ObjectWithArgs` nodes.
    pub(super) fn parse_drop_aggregate(&mut self) -> Result<Node> {
        self.pos += 2;
        let missing_ok = self.parse_opt_if_exists();
        let mut objects = vec![object_with_args_node(self.parse_aggregate_with_argtypes()?)];
        while self.eat_kind(TokenKind::Comma) {
            objects.push(object_with_args_node(self.parse_aggregate_with_argtypes()?));
        }
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(drop_stmt(
            ObjectType::ObjectAggregate,
            objects,
            behavior,
            missing_ok,
            false,
        ))
    }

    /// `ALTER AGGREGATE aggregate_with_argtypes` and then `RENAME TO name`
    /// (`RenameStmt`, gram.y 9278), `OWNER TO RoleSpec` (`AlterOwnerStmt`,
    /// gram.y 10290) or `SET SCHEMA name` (`AlterObjectSchemaStmt`, gram.y
    /// 9955), the cursor at `ALTER`. An aggregate has no other `ALTER`
    /// form, so any other token there is a syntax error (the oracle:
    /// `ALTER AGGREGATE a(int) DEPENDS ON EXTENSION e`, `... SET SCHEMA
    /// 's'`).
    pub(super) fn parse_alter_aggregate(&mut self) -> Result<Node> {
        self.pos += 2;
        let object = self.parse_aggregate_with_argtypes()?;
        let object = Some(Box::new(object_with_args_node(object)));
        let kind = ObjectType::ObjectAggregate;
        let stmt = match keyword_id(self.peek()) {
            Some(PgToken::Rename) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newname = self.parse_col_id()?;
                rename_node(RenameStmt {
                    object,
                    ..rename_stmt(kind, newname)
                })
            }
            Some(PgToken::Owner) => {
                self.bump();
                self.expect_kw(PgToken::To)?;
                let newowner = self.parse_role_spec()?;
                node_of(node::Node::AlterOwnerStmt(Box::new(AlterOwnerStmt {
                    object_type: kind.into(),
                    relation: None,
                    object,
                    newowner: Some(newowner),
                })))
            }
            Some(PgToken::Set) => {
                self.bump();
                self.expect_kw(PgToken::Schema)?;
                let newschema = self.parse_col_id()?;
                node_of(node::Node::AlterObjectSchemaStmt(Box::new(
                    AlterObjectSchemaStmt {
                        object_type: kind.into(),
                        relation: None,
                        object,
                        newschema,
                        missing_ok: false,
                    },
                )))
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.finish_stmt()?;
        Ok(stmt)
    }
}
