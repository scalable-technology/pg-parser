//! `CREATE [OR REPLACE] FUNCTION` and `PROCEDURE` (`CreateFunctionStmt`,
//! gram.y 8258) with a `RETURN` or `BEGIN ATOMIC ... END` body, and the
//! function options `ALTER FUNCTION` shares (`common_func_opt_item`,
//! gram.y 8620).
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
use crate::lexer::{Token, TokenKind};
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

/// The nesting levels a `CREATE FUNCTION` in a `BEGIN ATOMIC` body opens
/// ([`Parser::body_stmt_start`]): as many as the `Node`s each nested body adds to the tree (the
/// `CreateFunctionStmt`, its `sql_body` `List` and the statement `List`),
/// so a body nested past `max_depth` is the oracle's deep tree too, and
/// the readers that each nesting keeps on the stack fit in that many
/// expression levels
/// (the 256 KiB probe, crates/pg-parser-oracle/tests/ddl_agg_rule_atomic.rs).
const ATOMIC_LEVELS: usize = 3;

/// `TableFuncTypeName` (gram.y 19133): a `TABLE` function with one column
/// returns `SETOF` that column's type, else `SETOF pg_catalog.record`;
/// the location is the `TABLE` keyword's (gram.y 8283).
///
/// The one column's type is in the tree twice, and its modifiers can be as
/// deep as an expression. `copy` is a second read of the columns
/// ([`Parser::read_twice`]), and the type is moved out of it: the derived
/// `Clone` of a deep type overflowed a 256 KiB debug stack at 5 to 16 levels
/// (report n3hjks, crates/pg-parser-oracle/tests/ddl_signature_stack.rs).
fn table_func_type_name(copy: Vec<Node>, location: i32) -> TypeName {
    let mut columns = copy.into_iter();
    let single = match (columns.next(), columns.next()) {
        (Some(only), None) => match only.node {
            Some(node::Node::FunctionParameter(param)) => param.arg_type,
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
    ///
    /// The statement is built in place in a box ([`Parser::read_create_function`]),
    /// so the frames under a `BEGIN ATOMIC` body hold no node by value
    /// (parser/ddl/mod.rs, "Stack").
    pub(super) fn parse_create_function(&mut self, replace: bool) -> Result<Node> {
        self.read_create_function(replace).map(function_node)
    }

    /// [`Parser::parse_create_function`]'s statement, boxed: the head
    /// ([`Parser::read_function_head`]), the body, then the end of the
    /// statement. A nested `BEGIN ATOMIC` body repeats this frame
    /// ([`Parser::body_stmt_start`]).
    #[inline(never)]
    fn read_create_function(&mut self, replace: bool) -> Result<Box<CreateFunctionStmt>> {
        let mut stmt = Box::<CreateFunctionStmt>::default();
        stmt.replace = replace;
        self.read_function_head(&mut stmt)?;
        stmt.sql_body = self.parse_opt_routine_body()?;
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// Everything of a `CreateFunctionStmt` before its body, the cursor at
    /// `FUNCTION` or `PROCEDURE`: the name, the arguments, the return type
    /// and the options.
    #[inline(never)]
    fn read_function_head(&mut self, stmt: &mut CreateFunctionStmt) -> Result<()> {
        stmt.is_procedure = self.at_keyword(PgToken::Procedure);
        self.bump();
        stmt.funcname = self.parse_func_name()?;
        stmt.parameters = self.parse_func_args_with_defaults()?;
        if !stmt.is_procedure
            && self.at_keyword(PgToken::Returns)
            && keyword_id(self.peek_nth(1)) != Some(PgToken::NullP)
        {
            self.bump();
            match self.peek() {
                Some(table) if is_keyword(table, PgToken::Table) => {
                    self.bump();
                    let (columns, copy) = self.read_twice(Self::parse_table_func_columns)?;
                    check_table_func_args(&stmt.parameters, table.span.start)?;
                    let location = offset_i32(table.span.start)?;
                    stmt.return_type = Some(table_func_type_name(copy, location));
                    stmt.parameters.extend(columns);
                }
                _ => stmt.return_type = Some(self.parse_func_type()?),
            }
        }
        stmt.options = self.parse_createfunc_opt_list()?;
        Ok(())
    }

    /// `'(' table_func_column_list ')'` (gram.y 8794), `table_func_column:
    /// param_name func_type` (gram.y 8782): `FunctionParameter` nodes of
    /// mode `FUNC_PARAM_TABLE`. `param_name` is a `type_function_name`
    /// (the oracle: `TABLE (int int)`, `TABLE (a)`, `TABLE ()` and
    /// `TABLE (a int, b out int)` are syntax errors). Each type is
    /// [`Parser::parse_arg_type`]'s, as an argument's is.
    fn parse_table_func_columns(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut columns = Vec::new();
        loop {
            let name = match self.peek() {
                Some(t) if is_type_function_name(&t.kind) => self.take_name(t)?,
                t => return Err(self.syntax(t)),
            };
            let arg_type = self.parse_arg_type()?;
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
    /// - `BEGIN_P ATOMIC routine_body_stmt_list END_P`:
    ///   [`Parser::parse_atomic_body`]. `BEGIN` with no `ATOMIC` after it
    ///   is a syntax error at the token after it;
    /// - nothing: no body.
    fn parse_opt_routine_body(&mut self) -> Result<Option<Box<Node>>> {
        match self.peek() {
            Some(t) if is_keyword(t, PgToken::Return) => self.parse_return_body().map(Some),
            Some(t) if is_keyword(t, PgToken::BeginP) => match self.peek_nth(1) {
                Some(next) if is_keyword(next, PgToken::Atomic) => {
                    self.parse_atomic_body().map(Some)
                }
                next => Err(self.syntax(next)),
            },
            _ => Ok(None),
        }
    }

    /// The `RETURN a_expr` body of [`Parser::parse_opt_routine_body`], the
    /// cursor at `RETURN`.
    #[inline(never)]
    fn parse_return_body(&mut self) -> Result<Box<Node>> {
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
        Ok(Box::new(return_node(returnval)))
    }

    /// `BEGIN_P ATOMIC routine_body_stmt_list END_P` (gram.y 8736, 8754)
    /// with the cursor at `BEGIN`: `list_make1` of the statements, so a
    /// `List` holding a `List` of them, or a `NULL` item (`Node { node:
    /// None }`) for an empty body.
    ///
    /// Each `routine_body_stmt` is a `stmt` ([`Parser::parse_stmt`]) or
    /// `RETURN a_expr`, and is followed by `;`; empty statements are
    /// dropped. `stmt` holds no `TransactionStmtLegacy` (gram.y 991), so
    /// `END` at a statement's start ends the body and `BEGIN` there is a
    /// syntax error (the oracle: `BEGIN ATOMIC BEGIN; END`); `COMMIT`,
    /// `ABORT` and `START TRANSACTION` are statements.
    ///
    /// A body can hold a `CREATE FUNCTION` with a body: that is the only
    /// way one body gets inside another, and [`Parser::body_stmt_start`]
    /// opens [`ATOMIC_LEVELS`] nesting levels for it. The outermost body
    /// opens none (its readers are a constant on top of the statement's).
    #[inline(never)]
    fn parse_atomic_body(&mut self) -> Result<Box<Node>> {
        self.pos += 2;
        let mut stmts: Vec<Node> = Vec::new();
        while let Some(start) = self.body_stmt_start()? {
            let stmt = match start {
                BodyStmt::Routine { replace } => {
                    self.read_create_function(replace).map(boxed_function_node)
                }
                BodyStmt::Other(t) => self.read_body_stmt(t),
            };
            self.end_body_stmt(stmt, start, &mut stmts)?;
        }
        Ok(atomic_body_node(stmts))
    }

    /// The next statement of a `BEGIN ATOMIC` body, past any empty ones
    /// (`;`): `None` after the `END` that closes the body, a syntax error
    /// at `BEGIN` (a `TransactionStmtLegacy`) or at the end of input.
    ///
    /// A `CREATE [OR REPLACE] FUNCTION|PROCEDURE` with no `OptTemp` is the
    /// one statement that can hold another body. Its `CREATE` head is read
    /// here and [`ATOMIC_LEVELS`] levels are opened for it, and
    /// [`Parser::parse_atomic_body`] reads the rest with
    /// [`Parser::read_create_function`]. The router would send it there
    /// through [`Parser::parse_stmt`], `parse_ddl_stmt` and
    /// `parse_routine_create`, with the same tree and the same end check
    /// (`;` or the end of input), but their frames would repeat under every
    /// nested body. On this path each nesting keeps only
    /// [`Parser::parse_atomic_body`]'s frame,
    /// [`Parser::read_create_function`]'s and
    /// [`Parser::parse_opt_routine_body`]'s.
    #[inline(never)]
    fn body_stmt_start(&mut self) -> Result<Option<BodyStmt<'a>>> {
        loop {
            let Some(t) = self.peek() else {
                return Err(self.syntax(None));
            };
            if t.kind == TokenKind::Semicolon {
                self.bump();
                continue;
            }
            return match keyword_id(Some(t)) {
                Some(PgToken::EndP) => {
                    self.bump();
                    Ok(None)
                }
                Some(PgToken::BeginP) => Err(self.syntax(Some(t))),
                Some(PgToken::Create) if self.at_nested_routine() => {
                    self.enter_levels(t, ATOMIC_LEVELS)?;
                    let head = self.read_create_head();
                    Ok(Some(BodyStmt::Routine {
                        replace: head.or_replace,
                    }))
                }
                _ => Ok(Some(BodyStmt::Other(t))),
            };
        }
    }

    /// Whether the cursor (at `CREATE`) starts `CREATE [OR REPLACE]
    /// FUNCTION|PROCEDURE` with no `OptTemp`. Peeks only.
    fn at_nested_routine(&self) -> bool {
        let head = self.create_head();
        head.persistence.is_none()
            && matches!(head.object, Some(PgToken::Function | PgToken::Procedure))
    }

    /// After a body statement that `start` began: keep it, close the
    /// levels a nested routine opened, and take the `;` that must follow.
    #[inline(never)]
    fn end_body_stmt(
        &mut self,
        stmt: Result<Box<Node>>,
        start: BodyStmt<'a>,
        stmts: &mut Vec<Node>,
    ) -> Result<()> {
        stmts.push(*stmt?);
        if let BodyStmt::Routine { .. } = start {
            self.depth -= ATOMIC_LEVELS;
        }
        self.expect_token(TokenKind::Semicolon).map(|_| ())
    }

    /// One `stmt` of a body that is not a nested routine, the cursor at its
    /// first token `t`, boxed.
    #[inline(never)]
    fn read_body_stmt(&mut self, t: &'a Token) -> Result<Box<Node>> {
        match keyword_id(Some(t)) {
            Some(PgToken::Return) => self.parse_body_return().map(Box::new),
            _ => self.parse_stmt(t).map(Box::new),
        }
    }

    /// `ReturnStmt: RETURN a_expr` (gram.y 8721) in a `BEGIN ATOMIC`
    /// body, the cursor at `RETURN`: only the body's `;` may follow it.
    /// `END` and `BEGIN` cannot go on with an `a_expr` (`END` closes only
    /// a `CASE`, inside its `c_expr`), so they are syntax errors (the
    /// oracle: `RETURN 1 END`); any other token is
    /// [`Parser::expr_follow_error`]'s.
    #[inline(never)]
    fn parse_body_return(&mut self) -> Result<Node> {
        self.bump();
        let returnval = self.parse_expr()?;
        let next = self.peek();
        if !next.is_some_and(|t| t.kind == TokenKind::Semicolon) {
            return Err(match keyword_id(next) {
                Some(PgToken::EndP | PgToken::BeginP) => self.syntax(next),
                _ => self.expr_follow_error(next),
            });
        }
        Ok(return_node(returnval))
    }
}

/// How [`Parser::parse_atomic_body`] reads the statement at the cursor.
#[derive(Clone, Copy)]
enum BodyStmt<'a> {
    /// The rest of a `CREATE [OR REPLACE] FUNCTION|PROCEDURE`, at the
    /// object keyword ([`Parser::read_create_function`]).
    Routine { replace: bool },
    /// [`Parser::read_body_stmt`], at this first token.
    Other(&'a Token),
}

/// A `ReturnStmt` node of `returnval`.
fn return_node(returnval: Box<Node>) -> Node {
    Node {
        node: Some(node::Node::ReturnStmt(Box::new(ReturnStmt {
            returnval: Some(returnval),
        }))),
    }
}

/// A `CreateFunctionStmt` node.
fn function_node(stmt: Box<CreateFunctionStmt>) -> Node {
    Node {
        node: Some(node::Node::CreateFunctionStmt(stmt)),
    }
}

/// [`function_node`], boxed, in its own frame.
#[inline(never)]
fn boxed_function_node(stmt: Box<CreateFunctionStmt>) -> Box<Node> {
    Box::new(function_node(stmt))
}

/// A `BEGIN ATOMIC` body's `sql_body`: `list_make1` of the statement
/// list, which is a `NULL` item when it is empty (gram.y 8736).
#[inline(never)]
fn atomic_body_node(stmts: Vec<Node>) -> Box<Node> {
    let body = if stmts.is_empty() {
        Node { node: None }
    } else {
        list_node(stmts)
    };
    Box::new(list_node(vec![body]))
}
