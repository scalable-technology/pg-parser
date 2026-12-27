//! `COMMENT ON <object> IS comment_text` (M4a-1, W3-b): `CommentStmt`
//! (gram.y 7049), every object kind.
//!
//! The `object` node is the oracle's (`dump-ast`):
//! - `object_type_any_name any_name` and `COLUMN any_name`: a `List` of
//!   `String`s;
//! - `object_type_name name`: a `String`;
//! - `TYPE_P Typename`, `DOMAIN_P Typename`: a `TypeName`;
//! - `FUNCTION`, `PROCEDURE`, `ROUTINE function_with_argtypes`: an
//!   `ObjectWithArgs`;
//! - `OPERATOR operator_with_argtypes`: an `ObjectWithArgs` with
//!   `objargs` only (parser/ddl/routine_operator.rs);
//! - `AGGREGATE aggregate_with_argtypes`: an `ObjectWithArgs` of the
//!   aggregate's arguments ([`Parser::parse_comment_aggregate`]);
//! - `CONSTRAINT name ON any_name`, `object_type_name_on_any_name name ON
//!   any_name` (`POLICY`, `RULE`, `TRIGGER`): a `List` of the table's
//!   names and then the `String` name;
//! - `CONSTRAINT name ON DOMAIN_P any_name`: a `List` of a `TypeName` of
//!   the domain's names (location -1) and the `String` name;
//! - `TRANSFORM FOR Typename LANGUAGE name`: a `List` of the `TypeName`
//!   and the `String`;
//! - `OPERATOR CLASS|FAMILY any_name USING name`: a `List` of the access
//!   method's `String`, then the names;
//! - `LARGE_P OBJECT_P NumericOnly`: the `Integer` or `Float`;
//! - `CAST '(' Typename AS Typename ')'`: a `List` of the two `TypeName`s.

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{is_op, keyword_id, list_node, string_node, type_name_node};
use crate::parser::ddl::signature::{
    extract_arg_types, function_parameter_node, object_with_args_node,
};
use crate::parser::names::is_col_id;
use crate::parser::Parser;
use crate::protobuf::{
    node, CommentStmt, FunctionParameter, FunctionParameterMode, Node, ObjectType, ObjectWithArgs,
    Token as PgToken, TypeName,
};

impl<'a> Parser<'a> {
    /// `CommentStmt` (gram.y 7049) at the cursor (`COMMENT`), built whole.
    pub(in crate::parser) fn parse_comment_stmt(&mut self) -> Result<Node> {
        self.bump();
        self.expect_kw(PgToken::On)?;
        let (objtype, object) = self.parse_comment_object()?;
        self.expect_kw(PgToken::Is)?;
        // `comment_text: Sconst | NULL_P`; NULL is no comment (the oracle
        // prints "" for both NULL and '').
        let comment = if self.eat_keyword(PgToken::NullP) {
            String::new()
        } else {
            self.parse_sconst()?.0
        };
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CommentStmt(Box::new(CommentStmt {
                objtype: objtype.into(),
                object: Some(Box::new(object)),
                comment,
            }))),
        })
    }

    /// The object kind and `object` node after `COMMENT ON` (module docs).
    /// A keyword that names no object kind is a syntax error at it.
    fn parse_comment_object(&mut self) -> Result<(ObjectType, Node)> {
        use ObjectType as O;
        use PgToken as T;
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let second = keyword_id(self.peek_nth(1));
        let third = keyword_id(self.peek_nth(2));
        // `object_type_any_name` (gram.y 6950) and `COLUMN`: how many
        // keywords name the kind.
        let any_name = match (keyword_id(Some(first)), second, third) {
            (Some(T::Table), _, _) => Some((O::ObjectTable, 1)),
            (Some(T::Sequence), _, _) => Some((O::ObjectSequence, 1)),
            (Some(T::View), _, _) => Some((O::ObjectView, 1)),
            (Some(T::Materialized), Some(T::View), _) => Some((O::ObjectMatview, 2)),
            (Some(T::Index), _, _) => Some((O::ObjectIndex, 1)),
            (Some(T::Foreign), Some(T::Table), _) => Some((O::ObjectForeignTable, 2)),
            (Some(T::Collation), _, _) => Some((O::ObjectCollation, 1)),
            (Some(T::ConversionP), _, _) => Some((O::ObjectConversion, 1)),
            (Some(T::Statistics), _, _) => Some((O::ObjectStatisticExt, 1)),
            (Some(T::TextP), Some(T::Search), Some(T::Parser)) => Some((O::ObjectTsparser, 3)),
            (Some(T::TextP), Some(T::Search), Some(T::Dictionary)) => {
                Some((O::ObjectTsdictionary, 3))
            }
            (Some(T::TextP), Some(T::Search), Some(T::Template)) => Some((O::ObjectTstemplate, 3)),
            (Some(T::TextP), Some(T::Search), Some(T::Configuration)) => {
                Some((O::ObjectTsconfiguration, 3))
            }
            (Some(T::Column), _, _) => Some((O::ObjectColumn, 1)),
            _ => None,
        };
        if let Some((objtype, len)) = any_name {
            self.pos += len;
            return Ok((objtype, list_node(self.parse_any_name_nodes()?)));
        }
        // `object_type_name` (gram.y 6972, with `drop_type_name`).
        let name = match (keyword_id(Some(first)), second, third) {
            (Some(T::Access), Some(T::Method), _) => Some((O::ObjectAccessMethod, 2)),
            (Some(T::Event), Some(T::Trigger), _) => Some((O::ObjectEventTrigger, 2)),
            (Some(T::Extension), _, _) => Some((O::ObjectExtension, 1)),
            (Some(T::Foreign), Some(T::DataP), Some(T::Wrapper)) => Some((O::ObjectFdw, 3)),
            (Some(T::Language), _, _) => Some((O::ObjectLanguage, 1)),
            (Some(T::Procedural), Some(T::Language), _) => Some((O::ObjectLanguage, 2)),
            (Some(T::Publication), _, _) => Some((O::ObjectPublication, 1)),
            (Some(T::Schema), _, _) => Some((O::ObjectSchema, 1)),
            (Some(T::Server), _, _) => Some((O::ObjectForeignServer, 1)),
            (Some(T::Database), _, _) => Some((O::ObjectDatabase, 1)),
            (Some(T::Role), _, _) => Some((O::ObjectRole, 1)),
            (Some(T::Subscription), _, _) => Some((O::ObjectSubscription, 1)),
            (Some(T::Tablespace), _, _) => Some((O::ObjectTablespace, 1)),
            _ => None,
        };
        if let Some((objtype, len)) = name {
            self.pos += len;
            return Ok((objtype, string_node(self.parse_col_id()?)));
        }
        let on_table = match keyword_id(Some(first)) {
            Some(T::Policy) => Some(O::ObjectPolicy),
            Some(T::Rule) => Some(O::ObjectRule),
            Some(T::Trigger) => Some(O::ObjectTrigger),
            _ => None,
        };
        if let Some(objtype) = on_table {
            self.bump();
            return Ok((objtype, self.parse_name_on_any_name()?));
        }
        match keyword_id(Some(first)) {
            Some(T::TypeP) => {
                self.bump();
                Ok((O::ObjectType, type_name_node(self.parse_typename()?)))
            }
            Some(T::DomainP) => {
                self.bump();
                Ok((O::ObjectDomain, type_name_node(self.parse_typename()?)))
            }
            Some(kind @ (T::Function | T::Procedure | T::Routine)) => {
                self.bump();
                let objtype = match kind {
                    T::Function => O::ObjectFunction,
                    T::Procedure => O::ObjectProcedure,
                    _ => O::ObjectRoutine,
                };
                let function = self.parse_function_with_argtypes()?;
                Ok((objtype, object_with_args_node(function)))
            }
            Some(T::Constraint) => {
                self.bump();
                self.parse_comment_constraint()
            }
            Some(T::Transform) => {
                self.bump();
                self.expect_kw(T::For)?;
                let type_name = self.parse_typename()?;
                self.expect_kw(T::Language)?;
                let language = self.parse_col_id()?;
                Ok((
                    O::ObjectTransform,
                    list_node(vec![type_name_node(type_name), string_node(language)]),
                ))
            }
            // `OPERATOR CLASS|FAMILY any_name USING name`. `CLASS` and
            // `FAMILY` are unreserved, so they also start an
            // `any_operator` (`class.+`): that form is Unsupported.
            Some(T::Operator)
                if matches!(second, Some(T::Class | T::Family))
                    && !self.peek_nth(2).is_some_and(|t| t.kind == TokenKind::Dot) =>
            {
                let objtype = if second == Some(T::Class) {
                    O::ObjectOpclass
                } else {
                    O::ObjectOpfamily
                };
                self.pos += 2;
                let mut names = self.parse_any_name_nodes()?;
                self.expect_kw(T::Using)?;
                names.insert(0, string_node(self.parse_col_id()?));
                Ok((objtype, list_node(names)))
            }
            Some(T::LargeP) => {
                self.bump();
                self.expect_kw(T::ObjectP)?;
                Ok((
                    O::ObjectLargeobject,
                    self.parse_numeric_only()?.0.into_node(),
                ))
            }
            Some(T::Cast) => {
                self.bump();
                self.expect_token(TokenKind::LParen)?;
                let source = self.parse_typename()?;
                self.expect_kw(T::As)?;
                let target = self.parse_typename()?;
                self.expect_token(TokenKind::RParen)?;
                Ok((
                    O::ObjectCast,
                    list_node(vec![type_name_node(source), type_name_node(target)]),
                ))
            }
            Some(T::Operator) => {
                self.bump();
                let operator = self.parse_operator_with_argtypes()?;
                Ok((O::ObjectOperator, object_with_args_node(operator)))
            }
            Some(T::Aggregate) => {
                self.bump();
                let aggregate = self.parse_comment_aggregate()?;
                Ok((O::ObjectAggregate, object_with_args_node(aggregate)))
            }
            _ => Err(self.syntax(Some(first))),
        }
    }

    /// `name ON any_name` (`POLICY`, `RULE`, `TRIGGER`, `CONSTRAINT`): a
    /// `List` of the table's names and then the name (`lappend`).
    fn parse_name_on_any_name(&mut self) -> Result<Node> {
        let name = self.parse_col_id()?;
        self.expect_kw(PgToken::On)?;
        let mut names = self.parse_any_name_nodes()?;
        names.push(string_node(name));
        Ok(list_node(names))
    }

    /// `CONSTRAINT name ON any_name` (`OBJECT_TABCONSTRAINT`) or
    /// `CONSTRAINT name ON DOMAIN_P any_name` (`OBJECT_DOMCONSTRAINT`), the
    /// cursor at the name. `DOMAIN` is unreserved, so a table's name too:
    /// it is the keyword only when a name follows it (the oracle: `ON
    /// domain IS` is the table `domain`).
    fn parse_comment_constraint(&mut self) -> Result<(ObjectType, Node)> {
        let domain = self
            .peek_nth(1)
            .is_some_and(|t| keyword_id(Some(t)) == Some(PgToken::On))
            && keyword_id(self.peek_nth(2)) == Some(PgToken::DomainP)
            && self.peek_nth(3).is_some_and(|t| is_col_id(&t.kind));
        if !domain {
            return Ok((
                ObjectType::ObjectTabconstraint,
                self.parse_name_on_any_name()?,
            ));
        }
        let name = self.parse_col_id()?;
        self.pos += 2;
        let names = self.parse_any_name_nodes()?;
        let domain = TypeName {
            names,
            typemod: -1,
            location: -1,
            ..TypeName::default()
        };
        Ok((
            ObjectType::ObjectDomconstraint,
            list_node(vec![type_name_node(domain), string_node(name)]),
        ))
    }

    /// `aggregate_with_argtypes: func_name aggr_args` (gram.y 8590), the
    /// cursor at the name: an `ObjectWithArgs` whose `objfuncargs` are the
    /// first sublist of `aggr_args` and whose `objargs` are its types
    /// (`extractAggrArgTypes`). `aggr_args` (gram.y 8564):
    /// - `'(' '*' ')'`: no arguments;
    /// - `'(' aggr_args_list ')'`, `'(' ORDER BY aggr_args_list ')'`: the
    ///   arguments;
    /// - `'(' aggr_args_list ORDER BY aggr_args_list ')'`:
    ///   `makeOrderedSetArgs` (gram.y 18816), the direct and then the
    ///   aggregated arguments, except that a `VARIADIC` last direct
    ///   argument must be matched by exactly one aggregated argument, also
    ///   `VARIADIC` and of an `equal()` type, which is then dropped; any
    ///   other aggregated list there is the action's error.
    ///
    /// Each `aggr_arg` is a `func_arg` whose mode is none, `IN` or
    /// `VARIADIC`; `OUT` and `INOUT` are the action's error "aggregates
    /// cannot have output arguments".
    ///
    /// Named for its caller: the W3 aggregate track builds `aggr_args` for
    /// `CREATE`, `ALTER` and `DROP AGGREGATE` on its own.
    fn parse_comment_aggregate(&mut self) -> Result<ObjectWithArgs> {
        let objname = self.parse_func_name()?;
        self.expect_token(TokenKind::LParen)?;
        let mut args = Vec::new();
        if is_op(self.sql, self.peek(), "*") {
            self.bump();
        } else {
            if !self.at_keyword(PgToken::Order) {
                args = self.parse_aggr_args_list()?;
            }
            if self.eat_keyword(PgToken::Order) {
                self.expect_kw(PgToken::By)?;
                let ordered = self.parse_aggr_args_list()?;
                if !ordered_set_drops_variadic(&args, &ordered)? {
                    args.extend(ordered);
                }
            }
        }
        self.expect_token(TokenKind::RParen)?;
        let objfuncargs: Vec<Node> = args
            .into_iter()
            .map(|(param, _)| function_parameter_node(param))
            .collect();
        Ok(ObjectWithArgs {
            objname,
            objargs: extract_arg_types(&objfuncargs),
            objfuncargs,
            args_unspecified: false,
        })
    }

    /// `aggr_args_list: aggr_arg | aggr_args_list ',' aggr_arg` (gram.y
    /// 8583): each `aggr_arg` (gram.y 8522), checked for its mode, and the
    /// byte offset of its first token (for `makeOrderedSetArgs`' error).
    fn parse_aggr_args_list(&mut self) -> Result<Vec<(FunctionParameter, usize)>> {
        let mut args = Vec::new();
        loop {
            let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
            let param = self.parse_func_arg()?;
            if !matches!(
                param.mode(),
                FunctionParameterMode::FuncParamDefault
                    | FunctionParameterMode::FuncParamIn
                    | FunctionParameterMode::FuncParamVariadic
            ) {
                return Err(Error::Syntax {
                    message: "aggregates cannot have output arguments".into(),
                    offset,
                });
            }
            args.push((param, offset));
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                return Ok(args);
            }
            self.bump();
        }
    }
}

/// `makeOrderedSetArgs` (gram.y 18816) of `direct` and `ordered` (the
/// aggregated arguments, not empty): `Ok(true)` if `ordered` is dropped (a
/// `VARIADIC` last direct argument and one `VARIADIC` aggregated argument
/// of an `equal()` type), `Ok(false)` if it is kept (no direct arguments,
/// or the last is not `VARIADIC`), else the action's error at the first
/// aggregated argument.
///
/// `equal()` on two `TypeName`s ignores their locations and compares the
/// rest, type modifier expressions too. pg-parser does not compare
/// expressions, so two types that both have modifiers are Unsupported;
/// with modifiers on one side only they differ.
fn ordered_set_drops_variadic(
    direct: &[(FunctionParameter, usize)],
    ordered: &[(FunctionParameter, usize)],
) -> Result<bool> {
    let variadic =
        |param: &FunctionParameter| param.mode() == FunctionParameterMode::FuncParamVariadic;
    let Some((last, _)) = direct.last().filter(|(p, _)| variadic(p)) else {
        return Ok(false);
    };
    let Some((first, offset)) = ordered.first() else {
        return Ok(false);
    };
    let same = ordered.len() == 1
        && variadic(first)
        && match (&last.arg_type, &first.arg_type) {
            (Some(a), Some(b)) if !a.typmods.is_empty() && !b.typmods.is_empty() => {
                return Err(Error::Unsupported {
                    feature: "VARIADIC ordered-set arguments with type modifiers".into(),
                    offset: *offset,
                })
            }
            (Some(a), Some(b)) => {
                let unplaced = |t: &TypeName| TypeName {
                    location: 0,
                    ..t.clone()
                };
                unplaced(a) == unplaced(b)
            }
            _ => false,
        };
    if same {
        return Ok(true);
    }
    Err(Error::Syntax {
        message: "an ordered-set aggregate with a VARIADIC direct argument must have one \
                  VARIADIC aggregated argument of the same data type"
            .into(),
        offset: *offset,
    })
}
