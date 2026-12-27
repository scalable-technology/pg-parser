//! `CREATE [OR REPLACE] FUNCTION` and `PROCEDURE` (`CreateFunctionStmt`,
//! gram.y 8258), and the function options `ALTER FUNCTION` shares
//! (`common_func_opt_item`, gram.y 8620).
//!
//! The trees are the oracle's (`pg-parser-oracle dump-ast`): each option a
//! `DefElem` at its first keyword, with gram.y's `defname` and argument
//! node (`"as"` a `List` of `String`s, `"language"`, `"volatility"` and
//! `"parallel"` a `String`, `"strict"`, `"security"`, `"leakproof"` and
//! `"window"` a `Boolean`, `"cost"` and `"rows"` an `Integer` or `Float`,
//! `"support"` a `List` of `String`s, `"transform"` a `List` of
//! `TypeName`s, `"set"` a `VariableSetStmt`). gram.y accepts repeated and
//! conflicting options (`STRICT STRICT`, `IMMUTABLE VOLATILE`, two `AS`):
//! `CREATE FUNCTION` itself rejects them later, so the oracle accepts them
//! and so does this.

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{
    boolean_node, def_elem_node, keyword_id, list_node, make_def_elem, string_node, type_name_node,
};
use crate::parser::ddl::set::variable_set_node;
use crate::parser::ddl::signature::function_parameter_node;
use crate::parser::names::is_type_function_name;
use crate::parser::{is_keyword, offset_i32, Parser};
use crate::protobuf::{
    node, CreateFunctionStmt, FunctionParameter, FunctionParameterMode, Node, ReturnStmt,
    Token as PgToken, TypeName,
};

/// `TableFuncTypeName` (gram.y 19133): a `TABLE` function with one column
/// returns `SETOF` that column's type, else `SETOF pg_catalog.record`;
/// the location is the `TABLE` keyword's (gram.y 8283).
fn table_func_type_name(columns: &[Node], location: i32) -> TypeName {
    let single = match columns {
        [only] => match &only.node {
            Some(node::Node::FunctionParameter(param)) => param.arg_type.clone(),
            _ => None,
        },
        _ => None,
    };
    let mut type_name = single.unwrap_or_else(|| TypeName {
        names: vec![
            string_node("pg_catalog".into()),
            string_node("record".into()),
        ],
        typemod: -1,
        ..TypeName::default()
    });
    type_name.setof = true;
    type_name.location = location;
    type_name
}

/// `mergeTableFuncParameters` (gram.y 19108): a `TABLE` function's
/// arguments may only be `IN`, `VARIADIC` or have no mode. The action's
/// error ends the statement whatever follows (the oracle: `CREATE
/// FUNCTION f(out a int) RETURNS TABLE (b int)`).
fn check_table_func_args(params: &[Node], offset: usize) -> Result<()> {
    let allowed = [
        FunctionParameterMode::FuncParamDefault,
        FunctionParameterMode::FuncParamIn,
        FunctionParameterMode::FuncParamVariadic,
    ]
    .map(i32::from);
    let bad = params.iter().any(|p| match &p.node {
        Some(node::Node::FunctionParameter(param)) => !allowed.contains(&param.mode),
        _ => false,
    });
    if bad {
        return Err(Error::Syntax {
            message: "OUT and INOUT arguments aren't allowed in TABLE functions".into(),
            offset,
        });
    }
    Ok(())
}

impl<'a> Parser<'a> {
    /// `CreateFunctionStmt` (gram.y 8258) with the cursor at `FUNCTION`
    /// or `PROCEDURE` (`replace` is `opt_or_replace`):
    ///
    /// `FUNCTION func_name func_args_with_defaults [RETURNS func_return |
    /// RETURNS TABLE '(' table_func_column_list ')'] opt_createfunc_opt_list
    /// opt_routine_body`, or `PROCEDURE func_name func_args_with_defaults
    /// opt_createfunc_opt_list opt_routine_body` (`is_procedure`, no
    /// return type).
    ///
    /// `RETURNS` right after the arguments is the return type unless
    /// `NULL` follows it: `RETURNS NULL ON NULL INPUT` is an option, and a
    /// `func_type` cannot start with the reserved `NULL`. A `TABLE`
    /// function's columns are `FUNC_PARAM_TABLE` parameters after the
    /// arguments, its return type [`table_func_type_name`]'s. A procedure
    /// takes `RETURNS` only as that option (the oracle: `CREATE PROCEDURE
    /// p() RETURNS int` at `int`).
    pub(super) fn parse_create_function(&mut self, replace: bool) -> Result<Node> {
        let is_procedure = self.at_keyword(PgToken::Procedure);
        self.bump();
        let funcname = self.parse_func_name()?;
        let mut parameters = self.parse_func_args_with_defaults()?;
        let mut return_type = None;
        if !is_procedure
            && self.at_keyword(PgToken::Returns)
            && keyword_id(self.peek_nth(1)) != Some(PgToken::NullP)
        {
            self.bump();
            match self.peek() {
                Some(table) if is_keyword(table, PgToken::Table) => {
                    self.bump();
                    let columns = self.parse_table_func_columns()?;
                    check_table_func_args(&parameters, table.span.start)?;
                    let location = offset_i32(table.span.start)?;
                    return_type = Some(table_func_type_name(&columns, location));
                    parameters.extend(columns);
                }
                _ => return_type = Some(self.parse_func_type()?),
            }
        }
        let options = self.parse_createfunc_opt_list()?;
        let sql_body = self.parse_opt_routine_body()?;
        self.finish_stmt()?;
        Ok(Node {
            node: Some(node::Node::CreateFunctionStmt(Box::new(
                CreateFunctionStmt {
                    is_procedure,
                    replace,
                    funcname,
                    parameters,
                    return_type,
                    options,
                    sql_body,
                },
            ))),
        })
    }

    /// `'(' table_func_column_list ')'` (gram.y 8794), `table_func_column:
    /// param_name func_type` (gram.y 8782): `FunctionParameter` nodes of
    /// mode `FUNC_PARAM_TABLE`. `param_name` is a `type_function_name`
    /// (the oracle: `TABLE (int int)`, `TABLE (a)`, `TABLE ()` and
    /// `TABLE (a int, b out int)` are syntax errors).
    fn parse_table_func_columns(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut columns = Vec::new();
        loop {
            let name = match self.peek() {
                Some(t) if is_type_function_name(&t.kind) => self.take_name(t)?,
                t => return Err(self.syntax(t)),
            };
            let arg_type = self.parse_func_type()?;
            columns.push(function_parameter_node(FunctionParameter {
                name,
                arg_type: Some(arg_type),
                mode: FunctionParameterMode::FuncParamTable.into(),
                defexpr: None,
            }));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(columns);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `opt_createfunc_opt_list` (gram.y 8606): `createfunc_opt_item`s
    /// (gram.y 8692) until a token that starts none:
    /// - `AS func_as`: `Sconst` or `Sconst ',' Sconst` (gram.y 8715), a
    ///   `List` of `String`s (`'body'`, or `'obj_file', 'link_symbol'`);
    /// - `LANGUAGE NonReservedWord_or_Sconst`: a `String` (`sql`,
    ///   `'plpgsql'`; `LANGUAGE select` is a syntax error);
    /// - `TRANSFORM transform_type_list`: `FOR TYPE_P Typename` joined by
    ///   `,` (gram.y 8772), a `List` of `TypeName`s;
    /// - `WINDOW`: `Boolean` true;
    /// - a `common_func_opt_item` ([`Parser::parse_common_func_opt_item`]).
    fn parse_createfunc_opt_list(&mut self) -> Result<Vec<Node>> {
        let mut options = Vec::new();
        while let Some(t) = self.peek() {
            let location = offset_i32(t.span.start)?;
            let (name, arg) = match keyword_id(Some(t)) {
                Some(PgToken::As) => {
                    self.bump();
                    let mut items = vec![string_node(self.parse_sconst()?.0)];
                    if self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                        self.bump();
                        items.push(string_node(self.parse_sconst()?.0));
                    }
                    ("as", list_node(items))
                }
                Some(PgToken::Language) => {
                    self.bump();
                    let language = self.parse_non_reserved_word_or_sconst()?;
                    ("language", string_node(language))
                }
                Some(PgToken::Transform) => {
                    self.bump();
                    let mut types = Vec::new();
                    loop {
                        self.expect_kw(PgToken::For)?;
                        self.expect_kw(PgToken::TypeP)?;
                        types.push(type_name_node(self.parse_typename()?));
                        if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                            break;
                        }
                        self.bump();
                    }
                    ("transform", list_node(types))
                }
                Some(PgToken::Window) => {
                    self.bump();
                    ("window", boolean_node(true))
                }
                _ => match self.parse_common_func_opt_item()? {
                    Some(item) => {
                        options.push(item);
                        continue;
                    }
                    None => break,
                },
            };
            options.push(def_elem_node(make_def_elem(
                name.into(),
                Some(arg),
                location,
            )));
        }
        Ok(options)
    }

    /// One `common_func_opt_item` (gram.y 8620) at the cursor as its
    /// `DefElem`, or `None` (nothing read) if the token starts none:
    /// - `CALLED ON NULL INPUT` (`strict` false), `RETURNS NULL ON NULL
    ///   INPUT` and `STRICT` (`strict` true);
    /// - `IMMUTABLE`, `STABLE`, `VOLATILE`: `volatility`, that word;
    /// - `[EXTERNAL] SECURITY DEFINER|INVOKER`: `security` true or false;
    /// - `LEAKPROOF`, `NOT LEAKPROOF`: `leakproof` true or false;
    /// - `COST NumericOnly`, `ROWS NumericOnly`: an `Integer` or `Float`
    ///   (`COST -1`, `ROWS +2.5`, `COST 1e3`);
    /// - `SUPPORT any_name`: a `List` of `String`s;
    /// - `FunctionSetResetClause` (`SET set_rest_more`, `RESET
    ///   reset_rest`): `set`, the `VariableSetStmt`, at `SET`/`RESET`;
    /// - `PARALLEL ColId`: `parallel`, its name (`PARALLEL 'safe'` is a
    ///   syntax error).
    ///
    /// After the first keyword of a several-keyword item, any other token
    /// is a syntax error at it (the oracle: `CALLED ON NULL`, `NOT
    /// STRICT`, `EXTERNAL DEFINER`, `RETURNS int` in the options).
    pub(super) fn parse_common_func_opt_item(&mut self) -> Result<Option<Node>> {
        let Some(t) = self.peek() else {
            return Ok(None);
        };
        let location = offset_i32(t.span.start)?;
        let volatility = |word: &str| ("volatility", string_node(word.into()));
        let (name, arg) = match keyword_id(Some(t)) {
            Some(PgToken::Called) => {
                self.bump();
                self.expect_kw(PgToken::On)?;
                self.expect_kw(PgToken::NullP)?;
                self.expect_kw(PgToken::InputP)?;
                ("strict", boolean_node(false))
            }
            Some(PgToken::Returns) => {
                self.bump();
                self.expect_kw(PgToken::NullP)?;
                self.expect_kw(PgToken::On)?;
                self.expect_kw(PgToken::NullP)?;
                self.expect_kw(PgToken::InputP)?;
                ("strict", boolean_node(true))
            }
            Some(PgToken::StrictP) => {
                self.bump();
                ("strict", boolean_node(true))
            }
            Some(PgToken::Immutable) => {
                self.bump();
                volatility("immutable")
            }
            Some(PgToken::Stable) => {
                self.bump();
                volatility("stable")
            }
            Some(PgToken::Volatile) => {
                self.bump();
                volatility("volatile")
            }
            Some(PgToken::External | PgToken::Security) => {
                if self.eat_keyword(PgToken::External) {
                    self.expect_kw(PgToken::Security)?;
                } else {
                    self.bump();
                }
                let definer = match keyword_id(self.peek()) {
                    Some(PgToken::Definer) => true,
                    Some(PgToken::Invoker) => false,
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                ("security", boolean_node(definer))
            }
            Some(PgToken::Leakproof) => {
                self.bump();
                ("leakproof", boolean_node(true))
            }
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::Leakproof)?;
                ("leakproof", boolean_node(false))
            }
            Some(id @ (PgToken::Cost | PgToken::Rows)) => {
                self.bump();
                let value = self.parse_numeric_only()?.0.into_node();
                (if id == PgToken::Cost { "cost" } else { "rows" }, value)
            }
            Some(PgToken::Support) => {
                self.bump();
                ("support", list_node(self.parse_any_name_nodes()?))
            }
            Some(PgToken::Set | PgToken::Reset) => {
                let stmt = self.parse_function_set_reset_clause()?;
                ("set", variable_set_node(stmt))
            }
            Some(PgToken::Parallel) => {
                self.bump();
                ("parallel", string_node(self.parse_col_id()?))
            }
            _ => return Ok(None),
        };
        Ok(Some(def_elem_node(make_def_elem(
            name.into(),
            Some(arg),
            location,
        ))))
    }

    /// `opt_routine_body` (gram.y 8731) at the cursor:
    /// - `ReturnStmt: RETURN a_expr` (gram.y 8721): a `ReturnStmt`. Only
    ///   the end of the statement may follow the expression
    ///   ([`Parser::expr_follow_error`] for anything else: the oracle,
    ///   `RETURN a AND`). A keyword that starts a `createfunc_opt_item`
    ///   (or `RETURN`, `BEGIN`) is a syntax error there: the body is last,
    ///   and the oracle reports each at the keyword after every operand
    ///   ending (`RETURN 1 LANGUAGE sql`, `RETURN NULL::char SET x`). `NOT`
    ///   is not one: `RETURN 1 NOT LIKE 'a'` continues the expression;
    /// - `BEGIN_P ATOMIC routine_body_stmt_list END_P`: it holds
    ///   statements (Wave 2), so Unsupported at `BEGIN`. `BEGIN` with no
    ///   `ATOMIC` after it is a syntax error at the token after it;
    /// - nothing: no body.
    fn parse_opt_routine_body(&mut self) -> Result<Option<Box<Node>>> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Return) => {
                self.bump();
                let returnval = self.parse_expr()?;
                if !self.at_stmt_end() {
                    let next = self.peek();
                    return Err(match keyword_id(next) {
                        Some(
                            PgToken::As
                            | PgToken::BeginP
                            | PgToken::Called
                            | PgToken::Cost
                            | PgToken::External
                            | PgToken::Immutable
                            | PgToken::Language
                            | PgToken::Leakproof
                            | PgToken::Parallel
                            | PgToken::Reset
                            | PgToken::Return
                            | PgToken::Returns
                            | PgToken::Rows
                            | PgToken::Security
                            | PgToken::Set
                            | PgToken::Stable
                            | PgToken::StrictP
                            | PgToken::Support
                            | PgToken::Transform
                            | PgToken::Volatile
                            | PgToken::Window,
                        ) => self.syntax(next),
                        _ => self.expr_follow_error(next),
                    });
                }
                Ok(Some(Box::new(Node {
                    node: Some(node::Node::ReturnStmt(Box::new(ReturnStmt {
                        returnval: Some(returnval),
                    }))),
                })))
            }
            Some(t) if is_keyword(t, PgToken::BeginP) => match self.peek_nth(1) {
                Some(next) if is_keyword(next, PgToken::Atomic) => {
                    Err(self.unsupported(t, "BEGIN ATOMIC routine body"))
                }
                next => Err(self.syntax(next)),
            },
            _ => Ok(None),
        }
    }
}
