//! Function signatures (M4a-0): `func_args`, `func_arg`,
//! `func_args_with_defaults` and `function_with_argtypes` (gram.y 8323 to
//! 8520), for `GRANT ... ON FUNCTION`, `DROP`/`COMMENT`/`ALTER ... OWNER`
//! of a function, and `CREATE FUNCTION`. `aggr_args` is not built: its
//! callers are Unsupported at it.
//!
//! The trees are the oracle's (`DROP FUNCTION f(...)`, `dump-ast`): a
//! `FunctionParameter` per argument, with `mode` `FUNC_PARAM_DEFAULT`
//! when no `arg_class` is given, and an `ObjectWithArgs` whose `objargs`
//! are the argument types of every parameter that is not `OUT` or
//! `TABLE` (`extractArgTypes`, gram.y 18785).

use super::super::names::{is_col_id, is_type_function_name};
use super::super::Parser;
use super::common::{is_op, keyword_id, starts_func_type, string_node, type_name_node};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, FunctionParameter, FunctionParameterMode, Node, ObjectWithArgs, Token as PgToken,
};

/// A `FunctionParameter` node.
pub(in crate::parser) fn function_parameter_node(param: FunctionParameter) -> Node {
    Node {
        node: Some(node::Node::FunctionParameter(Box::new(param))),
    }
}

/// An `ObjectWithArgs` node.
pub(in crate::parser) fn object_with_args_node(object: ObjectWithArgs) -> Node {
    Node {
        node: Some(node::Node::ObjectWithArgs(object)),
    }
}

/// Whether `token` starts an `arg_class` (gram.y 8459): `IN`, `OUT`,
/// `INOUT` or `VARIADIC`.
fn is_arg_class(token: Option<&Token>) -> bool {
    matches!(
        keyword_id(token),
        Some(PgToken::InP | PgToken::OutP | PgToken::Inout | PgToken::Variadic)
    )
}

impl<'a> Parser<'a> {
    /// `func_args: '(' func_args_list ')' | '(' ')'` (gram.y 8323):
    /// `FunctionParameter` nodes. After each `func_arg` only `,` or `)`
    /// may follow (the oracle: `DROP FUNCTION f(a int = 1)` at `=`,
    /// `f(a int default 1)` at `default`, `f(int int)` at the second
    /// `int`, `f(a, )` at `)`).
    pub(in crate::parser) fn parse_func_args(&mut self) -> Result<Vec<Node>> {
        self.read_func_args(false)
    }

    /// `func_args_with_defaults` (gram.y 8384): as
    /// [`Parser::parse_func_args`], each `func_arg_with_default` (gram.y
    /// 8504) a `func_arg` then optionally `DEFAULT a_expr` or `'=' a_expr`,
    /// its `defexpr`. After the expression only `,` or `)` may follow
    /// ([`Parser::expr_follow_error`] for anything else).
    pub(in crate::parser) fn parse_func_args_with_defaults(&mut self) -> Result<Vec<Node>> {
        self.read_func_args(true)
    }

    fn read_func_args(&mut self, defaults: bool) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut args = Vec::new();
        if self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            self.bump();
            return Ok(args);
        }
        loop {
            let mut param = self.parse_func_arg()?;
            let mut after_expr = false;
            if defaults && (self.at_keyword(PgToken::Default) || is_op(self.sql, self.peek(), "="))
            {
                self.bump();
                param.defexpr = Some(self.parse_expr()?);
                after_expr = true;
            }
            args.push(function_parameter_node(param));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(args);
                }
                t if after_expr => return Err(self.expr_follow_error(t)),
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// `arg_class` (gram.y 8459) at the cursor, if one is: `IN`, `OUT`,
    /// `INOUT`, `IN OUT` (`INOUT`) or `VARIADIC`.
    fn read_arg_class(&mut self) -> Option<FunctionParameterMode> {
        let mode = match keyword_id(self.peek())? {
            PgToken::InP => {
                if keyword_id(self.peek_nth(1)) == Some(PgToken::OutP) {
                    self.bump();
                    FunctionParameterMode::FuncParamInout
                } else {
                    FunctionParameterMode::FuncParamIn
                }
            }
            PgToken::OutP => FunctionParameterMode::FuncParamOut,
            PgToken::Inout => FunctionParameterMode::FuncParamInout,
            PgToken::Variadic => FunctionParameterMode::FuncParamVariadic,
            _ => return None,
        };
        self.bump();
        Some(mode)
    }

    /// `func_arg` (gram.y 8405): `arg_class param_name func_type`,
    /// `param_name arg_class func_type`, `param_name func_type`,
    /// `arg_class func_type` or `func_type`, a `FunctionParameter` with no
    /// default.
    ///
    /// `param_name` is a `type_function_name` (gram.y 8469), which can
    /// also start the `func_type`. LALR(1) reads it as the name exactly
    /// when the token after it can start a `func_type`
    /// ([`starts_func_type`]), or, with no `arg_class` before it, starts
    /// one. The oracle: `f(double int)` names `double`, `f(double
    /// precision)` is the type; `f(a b.c)` names `a`, `f(a.b c)` is the
    /// syntax error at `c`; `f(a in out int)` is `a` `INOUT`; `f(in)`,
    /// `f(a in)`, `f(out)` and `f(inout)` are syntax errors at the `)`,
    /// `f(in in int)` at the second `in`.
    pub(in crate::parser) fn parse_func_arg(&mut self) -> Result<FunctionParameter> {
        let mut mode = self.read_arg_class();
        let mut name = String::new();
        if let Some(t) = self.peek() {
            let next = self.peek_nth(1);
            let name_follows =
                next.is_some_and(starts_func_type) || (mode.is_none() && is_arg_class(next));
            if is_type_function_name(&t.kind) && name_follows {
                name = self.take_name(t)?;
                if mode.is_none() {
                    mode = self.read_arg_class();
                }
            }
        }
        let arg_type = self.parse_func_type()?;
        Ok(FunctionParameter {
            name,
            arg_type: Some(arg_type),
            mode: mode
                .unwrap_or(FunctionParameterMode::FuncParamDefault)
                .into(),
            defexpr: None,
        })
    }

    /// `function_with_argtypes` (gram.y 8338): `func_name func_args`, or a
    /// name alone (`type_func_name_keyword`, `ColId`, `ColId
    /// indirection`) with `args_unspecified`. `func_name` is a
    /// `type_function_name` or a `ColId` with `.attr_name` parts
    /// (`check_func_name` rejects `.*` and subscripts: the oracle,
    /// `DROP FUNCTION f.*` and `f[1]`). So a col_name keyword alone takes
    /// no `(` (`int(int)` is a syntax error at the `(`), and `a.b.c(int)`
    /// does.
    pub(in crate::parser) fn parse_function_with_argtypes(&mut self) -> Result<ObjectWithArgs> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        // `type_function_name` holds every `type_func_name_keyword`.
        let type_func = is_type_function_name(&first.kind);
        if !type_func && !is_col_id(&first.kind) {
            return Err(self.syntax(Some(first)));
        }
        let objname = match self.func_name_end() {
            Some(_) => self.parse_func_name()?,
            // A col_name keyword alone (a `ColId`, no `func_name`), or a
            // `type_func_name_keyword` before a `.` (no `ColId`).
            None => vec![string_node(self.take_name(first)?)],
        };
        let dotted = objname.len() > 1;
        if self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            // `func_name` took every `.attr_name`: a `.` left is a
            // `type_func_name_keyword`'s (no indirection: the error is at
            // the `.`) or one before a token that is no `attr_name`.
            let at = if is_col_id(&first.kind) {
                self.peek_nth(1)
            } else {
                self.peek()
            };
            return Err(self.syntax(at));
        }
        match self.peek() {
            Some(t) if t.kind == TokenKind::LBracket => Err(self.syntax(Some(t))),
            Some(t) if t.kind == TokenKind::LParen => {
                if !(type_func || dotted) {
                    return Err(self.syntax(Some(t)));
                }
                let objfuncargs = self.parse_func_args()?;
                let objargs = extract_arg_types(&objfuncargs);
                Ok(ObjectWithArgs {
                    objname,
                    objargs,
                    objfuncargs,
                    args_unspecified: false,
                })
            }
            _ => Ok(ObjectWithArgs {
                objname,
                objargs: Vec::new(),
                objfuncargs: Vec::new(),
                args_unspecified: true,
            }),
        }
    }

    /// `func_name: type_function_name | ColId indirection` (gram.y 17178),
    /// for `function_with_argtypes`, `CREATE FUNCTION` and a trigger's
    /// `EXECUTE FUNCTION`: its `String` nodes ([`Parser::func_name_end`]:
    /// `check_func_name` takes only `.attr_name` parts, so a `.*` or `[`
    /// after the name is left for the caller, which needs `(` there). A
    /// col_name keyword alone is no `func_name`: the syntax error is at the
    /// token after it (the oracle, `CREATE FUNCTION int()` at the `(`); any
    /// other token that starts none, at it.
    pub(in crate::parser) fn parse_func_name(&mut self) -> Result<Vec<Node>> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let Some(end) = self.func_name_end() else {
            let at = if is_col_id(&first.kind) {
                self.peek_nth(1)
            } else {
                Some(first)
            };
            return Err(self.syntax(at));
        };
        let mut names = Vec::new();
        let mut at = self.pos;
        while at < end {
            if let Some(t) = self.tokens.get(at) {
                names.push(string_node(self.name_value(t)?));
            }
            at += 2;
        }
        self.pos = end;
        Ok(names)
    }

    /// `function_with_argtypes_list` (gram.y 8332): `ObjectWithArgs` nodes.
    pub(in crate::parser) fn parse_function_with_argtypes_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![object_with_args_node(self.parse_function_with_argtypes()?)];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
            self.bump();
            list.push(object_with_args_node(self.parse_function_with_argtypes()?));
        }
        Ok(list)
    }
}

/// `extractArgTypes` (gram.y 18785): the `argType` of every parameter
/// whose mode is not `OUT` or `TABLE`, as `TypeName` nodes.
pub(in crate::parser) fn extract_arg_types(params: &[Node]) -> Vec<Node> {
    params
        .iter()
        .filter_map(|p| match &p.node {
            Some(node::Node::FunctionParameter(param))
                if param.mode != i32::from(FunctionParameterMode::FuncParamOut)
                    && param.mode != i32::from(FunctionParameterMode::FuncParamTable) =>
            {
                param.arg_type.clone().map(type_name_node)
            }
            _ => None,
        })
        .collect()
}
