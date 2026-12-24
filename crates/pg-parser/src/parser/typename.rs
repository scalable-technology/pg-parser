//! Type names (`gram.y`'s `Typename`) and the postfix cast
//! `a_expr TYPECAST Typename`.
//!
//! Built here (vendored `third_party/postgresql/gram.y`, REL_17_4; the
//! libpg_query patches do not touch these rules):
//!
//! - `GenericType`: `type_function_name [attrs] [opt_type_modifiers]`, a
//!   qualified name with `(expr_list)` modifiers (`a.b(1, $1)`);
//! - `Numeric`: `INT`, `INTEGER`, `SMALLINT`, `BIGINT`, `REAL`,
//!   `FLOAT [(p)]`, `DOUBLE PRECISION`, `DECIMAL`, `DEC`, `NUMERIC` (each of
//!   the last three with `opt_type_modifiers`), `BOOLEAN`;
//! - `Bit`: `BIT [VARYING] [(expr_list)]`;
//! - `Character`: `CHARACTER`, `CHAR`, `NATIONAL CHARACTER`,
//!   `NATIONAL CHAR` and `NCHAR`, each `[VARYING]`, and `VARCHAR`, each
//!   `[(Iconst)]`;
//! - `opt_array_bounds` (`[]`, `[n]`, repeated), `ARRAY` and `ARRAY[n]`.
//!
//! Not built yet, so Unsupported at their first token: `ConstDatetime`
//! (`TIME`, `TIMESTAMP`), `ConstInterval` (`INTERVAL`), `JsonType` (`JSON`)
//! and `SETOF`.
//!
//! **Which keywords start a type.** Every token that can start a `Typename`
//! is IDENT, an `unreserved_keyword` or a `type_func_name_keyword`
//! (`GenericType`), or one of the col_name keywords that the rules above,
//! `ConstDatetime`, `ConstInterval`, `JsonType` and `SETOF` name. Any other
//! token is a syntax error at that token. The keyword sweep
//! (`crates/pg-parser-oracle/tests/keyword_contexts.rs`, `SELECT 'x'::kw`)
//! checks this for all 491 keywords against the oracle. An `_LA` token is
//! never a name ([`is_type_function_name`] and [`is_col_label`] reject it):
//! the oracle rejects `SELECT 1::nulls first` and `SELECT 1::a.with time`.

use super::expr::ends_expression;
use super::names::{is_col_label, is_type_function_name};
use super::{is_keyword, offset_i32, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, Integer, Node, String as PgString, Token as PgToken, TypeCast, TypeName,
};
use crate::values::ident;
use crate::values::numbers::{self, ConstValue};

/// A `String` node.
fn string_node(sval: String) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval })),
    }
}

/// `makeIntConst(ival, location)`: an integer `AConst`.
fn int_const(ival: i32, location: i32) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        })),
    }
}

/// `makeTypeNameFromNameList(names)` with `typmods` and `location`.
/// (`makeTypeName` is the one-name case; both set `typemod` to -1.)
fn type_name(names: Vec<Node>, typmods: Vec<Node>, location: i32) -> Box<TypeName> {
    Box::new(TypeName {
        names,
        typmods,
        typemod: -1,
        location,
        ..TypeName::default()
    })
}

/// `SystemTypeName(name)`: the name qualified by `pg_catalog`.
fn system_type_name(name: &str, typmods: Vec<Node>, location: i32) -> Box<TypeName> {
    type_name(
        vec![string_node("pg_catalog".into()), string_node(name.into())],
        typmods,
        location,
    )
}

/// `makeTypeCast(arg, type_name, location)`. Never inlined: the `Node` it
/// builds is 584 bytes, and this frame must not sit on the recursion.
#[inline(never)]
fn type_cast(arg: Box<Node>, type_name: TypeName, location: i32) -> Box<Node> {
    Box::new(Node {
        node: Some(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(arg),
            type_name: Some(type_name),
            location,
        }))),
    })
}

/// Move a boxed `Node` into a list, in a frame of its own (see
/// [`type_cast`]).
#[inline(never)]
fn push_node(list: &mut Vec<Node>, item: Box<Node>) {
    list.push(*item);
}

impl Parser<'_> {
    /// Zero or more `:: Typename` after the operand `arg`, which
    /// [`Parser::parse_expr`] just parsed: `a_expr TYPECAST Typename`, left
    /// associative, so `a::b::c` casts `a::b` to `c`. Each cast is a
    /// `TypeCast` at its `::` token.
    ///
    /// **Depth.** The chain nests one `Node` per cast with no bracket, and a
    /// later cast wraps everything built before it, type modifiers included.
    /// So [`Parser::height`] tracks the height of the tree built so far, and
    /// a cast that would make it more than `max_depth` is
    /// [`Error::RecursionLimit`] at its `::`. The tree stays as shallow as
    /// the bound however long the chain is, so dropping or walking it
    /// cannot overflow the stack. Type modifiers recurse only inside their
    /// `(`, which opens a nesting level ([`Parser::enter`]).
    ///
    /// After a whole cast the oracle rejects `(`, `[`, `.`, `ARRAY` and
    /// `VARYING` (`SELECT 1::int(1)`, `SELECT 1::int ARRAY[3][4]`,
    /// `SELECT 1::int.x`, `SELECT 1::int[3] ARRAY`,
    /// `SELECT 1::bit varying varying`; also inside parentheses and type
    /// modifiers: corpus/negative/m2c). In `gram.y` none of them can follow
    /// an `a_expr`: indirection applies only to a `c_expr`, `opt_array_bounds`
    /// and `ARRAY` follow only a `SimpleTypename` with no bounds, and
    /// `VARYING` is used only by `opt_varying` and is no `BareColLabel`.
    ///
    /// This frame is on the recursion (through the type modifiers), so it
    /// holds as little as it can and uses no `?`, like
    /// [`Parser::parse_paren_expr`]; each cast is finished in
    /// [`Parser::finish_cast`].
    #[inline(never)]
    #[allow(clippy::question_mark)] // see above: no `?` on the recursion
    pub(super) fn parse_typecasts(&mut self, mut arg: Box<Node>) -> Result<Box<Node>> {
        let mut height = self.height;
        loop {
            let cast = match self.peek() {
                Some(cast) if cast.kind == TokenKind::Typecast => cast,
                _ => break,
            };
            self.bump();
            match self.parse_type_name() {
                Ok((type_name, typmods_height)) => {
                    height = height.max(typmods_height) + 1;
                    match self.finish_cast(arg, type_name, cast, height) {
                        Ok(cast) => arg = cast,
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            }
        }
        self.height = height;
        Ok(arg)
    }

    /// The `TypeCast` of `arg` to `type_name` at the `::` token `cast`, whose
    /// tree is `height` high, and the check of the token after it.
    /// `type_name` stays boxed until here, so the frame that called
    /// [`Parser::parse_type_name`] never holds a `TypeName`.
    #[inline(never)]
    #[allow(clippy::boxed_local)]
    fn finish_cast(
        &self,
        arg: Box<Node>,
        type_name: Box<TypeName>,
        cast: &Token,
        height: usize,
    ) -> Result<Box<Node>> {
        if height > self.max_depth {
            return Err(self.recursion_limit(cast));
        }
        let location = offset_i32(cast.span.start)?;
        match self.peek() {
            Some(next)
                if matches!(
                    next.kind,
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::Dot
                ) || is_keyword(next, PgToken::Array)
                    || is_keyword(next, PgToken::Varying) =>
            {
                Err(self.syntax(Some(next)))
            }
            _ => Ok(type_cast(arg, *type_name, location)),
        }
    }

    /// `Typename` without `SETOF`: `SimpleTypename opt_array_bounds`,
    /// `SimpleTypename ARRAY` or `SimpleTypename ARRAY '[' Iconst ']'`, at
    /// the cursor. Also returns the height of its deepest type modifier
    /// (0 if it has none; see [`Parser::height`]).
    ///
    /// This frame, [`Parser::parse_typecasts`] and
    /// [`Parser::parse_opt_type_modifiers`] are the only ones of this module
    /// on the recursion, so they use no `?`, and the rest of a type name is
    /// parsed in frames that are not live while it recurses.
    #[inline(never)]
    #[allow(clippy::question_mark)] // no `?` on the recursion
    fn parse_type_name(&mut self) -> Result<(Box<TypeName>, usize)> {
        let (type_name, modifiers) = match self.parse_simple_type_name() {
            Ok(head) => head,
            Err(e) => return Err(e),
        };
        if !modifiers {
            return self.finish_type_name(type_name, None, 0);
        }
        match self.parse_opt_type_modifiers() {
            Ok((typmods, height)) => self.finish_type_name(type_name, Some(typmods), height),
            Err(e) => Err(e),
        }
    }

    /// `type_name` with its modifiers (`None` keeps the ones it has) and
    /// its array bounds.
    #[inline(never)]
    fn finish_type_name(
        &mut self,
        mut type_name: Box<TypeName>,
        typmods: Option<Vec<Node>>,
        height: usize,
    ) -> Result<(Box<TypeName>, usize)> {
        if let Some(typmods) = typmods {
            type_name.typmods = typmods;
        }
        type_name.array_bounds = self.parse_array_bounds()?;
        Ok((type_name, height))
    }

    /// `SimpleTypename` at the cursor (see the module docs), up to its
    /// `opt_type_modifiers`, and whether it takes them: `GenericType`,
    /// `DECIMAL`, `DEC`, `NUMERIC`, and `BIT [VARYING]` before a `(`.
    #[inline(never)]
    fn parse_simple_type_name(&mut self) -> Result<(Box<TypeName>, bool)> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(first.span.start)?;
        let token = match first.kind {
            TokenKind::Keyword { token, .. } => token,
            _ if is_type_function_name(&first.kind) => {
                return Ok((self.parse_generic_type(first)?, true))
            }
            _ => return Err(self.syntax(Some(first))),
        };
        let system = |name: &str| system_type_name(name, Vec::new(), location);
        let simple = match token {
            PgToken::IntP | PgToken::Integer => system("int4"),
            PgToken::Smallint => system("int2"),
            PgToken::Bigint => system("int8"),
            PgToken::Real => system("float4"),
            PgToken::BooleanP => system("bool"),
            PgToken::FloatP => {
                self.bump();
                return Ok((self.parse_opt_float(location)?, false));
            }
            // `DOUBLE PRECISION`; `DOUBLE` alone is an unreserved keyword,
            // so a GenericType (`SELECT 1::double(3)` is `[double]`).
            PgToken::DoubleP
                if self
                    .tokens
                    .get(self.pos + 1)
                    .is_some_and(|t| is_keyword(t, PgToken::Precision)) =>
            {
                self.bump();
                system("float8")
            }
            PgToken::DecimalP | PgToken::Dec | PgToken::Numeric => {
                self.bump();
                return Ok((system("numeric"), true));
            }
            PgToken::Bit => {
                self.bump();
                return Ok(self.parse_bit(location));
            }
            PgToken::Character
            | PgToken::CharP
            | PgToken::Varchar
            | PgToken::National
            | PgToken::Nchar => return Ok((self.parse_character(first, location)?, false)),
            PgToken::Time
            | PgToken::Timestamp
            | PgToken::Interval
            | PgToken::Json
            | PgToken::Setof => return Err(self.unsupported(first, "type name")),
            _ if is_type_function_name(&first.kind) => {
                return Ok((self.parse_generic_type(first)?, true))
            }
            _ => return Err(self.syntax(Some(first))),
        };
        self.bump();
        Ok((simple, false))
    }

    /// `GenericType: type_function_name [attrs] opt_type_modifiers` up to
    /// its modifiers, at `first`, the cursor, which [`is_type_function_name`]
    /// accepts. Each later name is an `attr_name` (`ColLabel`: any keyword).
    /// A keyword's value is its `kwlist.h` name, which is its text
    /// downcased.
    fn parse_generic_type(&mut self, first: &Token) -> Result<Box<TypeName>> {
        let location = offset_i32(first.span.start)?;
        let mut names = vec![string_node(self.label_value(first)?)];
        self.bump();
        while let Some(dot) = self.peek() {
            if dot.kind != TokenKind::Dot {
                break;
            }
            self.bump();
            match self.peek() {
                Some(attr) if is_col_label(&attr.kind) => {
                    names.push(string_node(self.label_value(attr)?));
                    self.bump();
                }
                // The oracle: `SELECT 1::a.`, `SELECT 1::a.*`,
                // `SELECT 1::a.with time` (`WITH_LA`).
                attr => return Err(self.syntax(attr)),
            }
        }
        Ok(type_name(names, Vec::new(), location))
    }

    /// The value of a name token that [`is_col_label`] accepts.
    fn label_value(&self, token: &Token) -> Result<String> {
        match token.kind {
            // Keywords are ASCII, shorter than 63 bytes: downcasing the text
            // gives the kwlist.h name the scanner hands the grammar.
            TokenKind::Keyword { .. } => Ok(ident::ident(token.text(self.sql))),
            _ => self.name_value(token),
        }
    }

    /// `opt_type_modifiers: '(' expr_list ')' | EMPTY`, at the cursor, and
    /// the height of the deepest modifier (see [`Parser::height`]). The `(`
    /// opens one nesting level: each modifier is an expression, which may
    /// hold casts with modifiers of their own.
    #[inline(never)]
    #[allow(clippy::question_mark)] // no `?` on the recursion
    fn parse_opt_type_modifiers(&mut self) -> Result<(Vec<Node>, usize)> {
        let open = match self.peek() {
            Some(open) if open.kind == TokenKind::LParen => open,
            _ => return Ok((Vec::new(), 0)),
        };
        if let Err(e) = self.enter(open) {
            return Err(e);
        }
        self.bump();
        let mut typmods = Vec::new();
        let mut height = 0;
        loop {
            let start = self.pos;
            match self.parse_expr() {
                Ok(item) => {
                    height = height.max(self.height);
                    push_node(&mut typmods, item);
                }
                Err(e) => return Err(e),
            }
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                t => return Err(self.after_type_modifier(t, start)),
            }
        }
        self.leave();
        Ok((typmods, height))
    }

    /// The error for `token`, which is not `,` or `)`, after a type modifier
    /// that started at token `start`. The oracle rejects `SELECT 1::a(1;`,
    /// `SELECT 1::a(1`, `SELECT 1::a(1 2)` and `SELECT 1::a.b(c d)`. A
    /// string or `$n` after one bare name is a typed literal
    /// (`SELECT 1::a(b 'x')`), not built yet; so is an operator.
    #[cold]
    #[inline(never)]
    fn after_type_modifier(&self, token: Option<&Token>, start: usize) -> Error {
        match token {
            Some(t)
                if t.kind == TokenKind::Semicolon
                    || ends_expression(t, self.is_bare_name(start)) =>
            {
                self.syntax(Some(t))
            }
            Some(t) => self.unsupported(t, "token in type modifiers"),
            None => self.syntax(None),
        }
    }

    /// `Iconst` at the cursor: an integer literal whose value fits `i32`
    /// (`ICONST`; a larger one is `FCONST`). Anything else is a syntax
    /// error there: the oracle rejects `char(x)`, `char($1)`, `char('1')`,
    /// `char(-1)`, `char(1.5)`, `char(2147483648)`, `int[$1]`.
    /// Also returns the token's byte offset.
    fn parse_iconst(&mut self) -> Result<(i32, usize)> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::IntegerLiteral => {
                match numbers::number(t.text(self.sql)) {
                    ConstValue::Integer(value) => {
                        self.bump();
                        Ok((value, t.span.start))
                    }
                    _ => Err(self.syntax(Some(t))),
                }
            }
            t => Err(self.syntax(t)),
        }
    }

    /// One token of kind `kind` at the cursor, else a syntax error there.
    fn expect(&mut self, kind: TokenKind) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == kind => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// `opt_float` after `FLOAT` (at `location`): float8 with no precision;
    /// with `(p)`, float4 for 1..=24 and float8 for 25..=53. The action
    /// runs once the `)` is read, so `float(0` is a syntax error at the end
    /// and `float(0)` the precision error (both checked with the oracle).
    fn parse_opt_float(&mut self, location: i32) -> Result<Box<TypeName>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(system_type_name("float8", Vec::new(), location));
        }
        self.bump();
        let (precision, at) = self.parse_iconst()?;
        self.expect(TokenKind::RParen)?;
        let message = match precision {
            1..=24 => return Ok(system_type_name("float4", Vec::new(), location)),
            25..=53 => return Ok(system_type_name("float8", Vec::new(), location)),
            ..=0 => "precision for type float must be at least 1 bit",
            _ => "precision for type float must be less than 54 bits",
        };
        Err(Error::Syntax {
            message: message.into(),
            offset: at,
        })
    }

    /// `opt_varying` at the cursor.
    fn parse_opt_varying(&mut self) -> bool {
        let varying = self.peek().is_some_and(|t| is_keyword(t, PgToken::Varying));
        if varying {
            self.bump();
        }
        varying
    }

    /// `Bit` after `BIT` (at `location`): `BitWithLength` takes
    /// `(expr_list)`; `BitWithoutLength` is `bit(1)` (typmod 1 at location
    /// -1) or `varbit` with no typmod.
    /// Also returns whether `(expr_list)` follows.
    fn parse_bit(&mut self, location: i32) -> (Box<TypeName>, bool) {
        let name = if self.parse_opt_varying() {
            "varbit"
        } else {
            "bit"
        };
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return (system_type_name(name, Vec::new(), location), true);
        }
        let typmods = if name == "bit" {
            vec![int_const(1, -1)]
        } else {
            Vec::new()
        };
        (system_type_name(name, typmods, location), false)
    }

    /// `Character` at `first`, the cursor (at `location`): `character`
    /// then `'(' Iconst ')'` (typmod at the `Iconst`) or nothing (bpchar
    /// gets typmod 1 at location -1; varchar none).
    fn parse_character(&mut self, first: &Token, location: i32) -> Result<Box<TypeName>> {
        self.bump();
        let varying = if is_keyword(first, PgToken::Varchar) {
            true
        } else {
            if is_keyword(first, PgToken::National) {
                // The oracle: `SELECT 1::national`, `SELECT 1::national varchar`.
                match self.peek() {
                    Some(t)
                        if is_keyword(t, PgToken::Character) || is_keyword(t, PgToken::CharP) =>
                    {
                        self.bump();
                    }
                    t => return Err(self.syntax(t)),
                }
            }
            self.parse_opt_varying()
        };
        let name = if varying { "varchar" } else { "bpchar" };
        if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.bump();
            let (length, at) = self.parse_iconst()?;
            self.expect(TokenKind::RParen)?;
            let typmod = int_const(length, offset_i32(at)?);
            return Ok(system_type_name(name, vec![typmod], location));
        }
        let typmods = if varying {
            Vec::new()
        } else {
            vec![int_const(1, -1)]
        };
        Ok(system_type_name(name, typmods, location))
    }

    /// `opt_array_bounds` (`[]` is -1, `[n]` is n, any number of them), or
    /// with none of them `ARRAY` (-1) or `ARRAY '[' Iconst ']'`, at the
    /// cursor.
    fn parse_array_bounds(&mut self) -> Result<Vec<Node>> {
        let bound = |ival| Node {
            node: Some(node::Node::Integer(Integer { ival })),
        };
        let mut bounds = Vec::new();
        while self.peek().is_some_and(|t| t.kind == TokenKind::LBracket) {
            self.bump();
            if self.peek().is_some_and(|t| t.kind == TokenKind::RBracket) {
                self.bump();
                bounds.push(bound(-1));
            } else {
                let (n, _) = self.parse_iconst()?;
                self.expect(TokenKind::RBracket)?;
                bounds.push(bound(n));
            }
        }
        if bounds.is_empty() && self.peek().is_some_and(|t| is_keyword(t, PgToken::Array)) {
            self.bump();
            if self.peek().is_some_and(|t| t.kind == TokenKind::LBracket) {
                self.bump();
                let (n, _) = self.parse_iconst()?;
                self.expect(TokenKind::RBracket)?;
                bounds.push(bound(n));
            } else {
                bounds.push(bound(-1));
            }
        }
        Ok(bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{ColumnRef, ResTarget, SelectStmt};

    /// The value of the one target of the one `SELECT` in `sql`.
    fn target_value(sql: &str) -> Result<Node> {
        let tree = parse(sql)?.protobuf;
        let [raw] = tree.stmts.as_slice() else {
            panic!("{sql:?}: one statement");
        };
        let Some(node::Node::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref())
        else {
            panic!("{sql:?}: a SelectStmt");
        };
        let SelectStmt { target_list, .. } = select.as_ref();
        let [Node {
            node: Some(node::Node::ResTarget(target)),
        }] = target_list.as_slice()
        else {
            panic!("{sql:?}: one target");
        };
        let ResTarget { val, .. } = target.as_ref();
        Ok(*val.clone().expect("a target value"))
    }

    fn cast(arg: Node, names: &[&str], typmods: Vec<Node>, bounds: &[i32], at: [i32; 2]) -> Node {
        let mut type_name = type_name(
            names.iter().map(|n| string_node((*n).into())).collect(),
            typmods,
            at[1],
        );
        type_name.array_bounds = bounds
            .iter()
            .map(|&ival| Node {
                node: Some(node::Node::Integer(Integer { ival })),
            })
            .collect();
        *type_cast(Box::new(arg), *type_name, at[0])
    }

    /// The trees `dump-ast` prints for these (pg_query 6.1.1). The oracle
    /// side compares every spelling in corpus/sql/m2c/typename.sql.
    #[test]
    fn cast_trees_match_the_oracle_dump() {
        // CHARACTER without a length: bpchar with typmod 1 at location -1.
        assert_eq!(
            target_value("SELECT 1::char"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "bpchar"],
                vec![int_const(1, -1)],
                &[],
                [8, 10]
            ))
        );
        let column = Node {
            node: Some(node::Node::ColumnRef(ColumnRef {
                fields: vec![string_node("a".into())],
                location: 7,
            })),
        };
        assert_eq!(
            target_value("SELECT a::b.c(1)[]"),
            Ok(cast(
                column,
                &["b", "c"],
                vec![int_const(1, 14)],
                &[-1],
                [8, 10]
            ))
        );
        let inner = cast(
            int_const(1, 7),
            &["pg_catalog", "int4"],
            vec![],
            &[],
            [8, 10],
        );
        assert_eq!(
            target_value("SELECT 1::int::text"),
            Ok(cast(inner, &["text"], vec![], &[], [13, 15]))
        );
        // VARCHAR has no default length; CHAR(n) has its typmod at `n`.
        assert_eq!(
            target_value("SELECT 1::varchar"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varchar"],
                vec![],
                &[],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::national char varying(3) ARRAY[2]"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varchar"],
                vec![int_const(3, 32)],
                &[2],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::bit"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "bit"],
                vec![int_const(1, -1)],
                &[],
                [8, 10]
            ))
        );
        assert_eq!(
            target_value("SELECT 1::bit varying"),
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", "varbit"],
                vec![],
                &[],
                [8, 10]
            ))
        );
    }

    /// FLOAT(p): float4 for p in 1..=24, float8 for 25..=53 and with no p;
    /// 0 and 54 are the two precision errors of opt_float.
    #[test]
    fn float_precision_bounds() {
        let float = |name: &str| {
            Ok(cast(
                int_const(1, 7),
                &["pg_catalog", name],
                vec![],
                &[],
                [8, 10],
            ))
        };
        for (sql, name) in [
            ("SELECT 1::float", "float8"),
            ("SELECT 1::float(1)", "float4"),
            ("SELECT 1::float(24)", "float4"),
            ("SELECT 1::float(25)", "float8"),
            ("SELECT 1::float(53)", "float8"),
            ("SELECT 1::real", "float4"),
            ("SELECT 1::double precision", "float8"),
        ] {
            assert_eq!(target_value(sql), float(name), "{sql}");
        }
        for (sql, message) in [
            (
                "SELECT 1::float(0)",
                "precision for type float must be at least 1 bit",
            ),
            (
                "SELECT 1::float(54)",
                "precision for type float must be less than 54 bits",
            ),
        ] {
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: message.into(),
                    offset: 16
                }),
                "{sql}"
            );
        }
    }

    /// Each one is rejected by the oracle at that byte (corpus/negative/m2c).
    #[test]
    fn invalid_types_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT 1::", 10),
            ("SELECT 1::;", 10),
            ("SELECT 1::1", 10),
            ("SELECT 1::(int)", 10),
            ("SELECT 1::select", 10),
            ("SELECT 1::coalesce", 10),
            ("SELECT 1::national", 18),
            ("SELECT 1::national varchar", 19),
            ("SELECT 1::int(", 13),
            ("SELECT 1::float(0", 17),
            ("SELECT 1::float(1.5)", 16),
            ("SELECT 1::char(2147483648)", 15),
            ("SELECT 1::bit varying varying", 22),
            ("SELECT 1::int varying", 14),
            ("SELECT 1::int[1:2]", 15),
            ("SELECT 1::int ARRAY[]", 20),
            ("SELECT 1::int ARRAY[3][4]", 22),
            ("SELECT 1::int[3] ARRAY", 17),
            ("SELECT 1::a()", 12),
            ("SELECT 1::a(1 2)", 14),
            ("SELECT 1::a.", 12),
            ("SELECT 1::a.*", 12),
            ("SELECT 1::int.x", 13),
            ("SELECT 1::int 2", 14),
            ("SELECT (1::int a)", 15),
            ("SELECT 1::a(1::int(2))", 18),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// The lookahead's `_LA` tokens are no type name and no attribute name,
    /// though they keep their keyword's category: the oracle rejects these
    /// at the keyword, and accepts the same keyword when it is not rewritten.
    #[test]
    fn la_tokens_are_no_type_name() {
        for (sql, offset) in [
            ("SELECT 1::nulls first", 10),
            ("SELECT 1::format json", 10),
            ("SELECT 1::without time", 10),
            ("SELECT 1::a.with time", 12),
            ("SELECT 1::a.nulls first", 12),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
        assert_eq!(
            target_value("SELECT 1::nulls"),
            Ok(cast(int_const(1, 7), &["nulls"], vec![], &[], [8, 10]))
        );
    }

    /// Type syntax that is valid but not built yet, and what may follow a
    /// cast that is not built yet, is Unsupported at its first token.
    #[test]
    fn unbuilt_types_are_unsupported() {
        for (sql, offset) in [
            ("SELECT 1::time", 10),
            ("SELECT 1::timestamp(3)", 10),
            ("SELECT 1::interval", 10),
            ("SELECT 1::json", 10),
            ("SELECT 1::setof int", 10),
            ("SELECT 1::a(b 'x')", 14),
            ("SELECT 1::int + 1", 14),
            ("SELECT 1::double precision precision", 27),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// 1 MiB. Measured (M2c-6, debug build, aarch64 macOS): one level of
    /// type modifiers is four frames (`parse_opt_type_modifiers`,
    /// `parse_expr`, `parse_typecasts`, `parse_type_name`), about 1.6 KiB,
    /// so [`nested_typmods`] at `max_depth` (256) needs between 384 and
    /// 512 KiB; this is about twice the need. A spawned thread's default
    /// stack is 2 MiB.
    const SMALL_STACK: usize = 1024 * 1024;

    fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(f)
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked")
    }

    /// `SELECT 1` and then `casts` chained `::a`.
    fn chained_casts(casts: usize) -> String {
        format!("SELECT 1{}", "::a".repeat(casts))
    }

    /// `SELECT 1::a(1::a(...))`, `levels` type modifier lists deep.
    fn nested_typmods(levels: usize) -> String {
        format!("SELECT {}1{}", "1::a(".repeat(levels), ")".repeat(levels))
    }

    /// `max_depth` chained casts parse; one more is RecursionLimit at its
    /// `::`. 10^5 of them fail the same way on a small stack: the tree never
    /// grows past the bound, so dropping it cannot overflow the stack.
    #[test]
    fn chained_casts_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        let at_bound = on_small_stack(move || parse(&chained_casts(max)).map(|_| ()));
        assert_eq!(at_bound, Ok(()));
        let over = on_small_stack(move || parse(&chained_casts(max + 1)));
        assert_eq!(
            over,
            Err(Error::RecursionLimit {
                limit: max,
                offset: 8 + 3 * max
            })
        );
        let long = on_small_stack(|| parse(&chained_casts(100_000)));
        assert_eq!(
            long,
            Err(Error::RecursionLimit {
                limit: max,
                offset: 8 + 3 * max
            })
        );
        for max_depth in [0, 1, 3] {
            let opts = ParserOptions { max_depth };
            assert!(parse_with_options(&chained_casts(max_depth), opts).is_ok());
            assert!(matches!(
                parse_with_options(&chained_casts(max_depth + 1), opts),
                Err(Error::RecursionLimit { .. })
            ));
        }
    }

    /// Type modifiers open a nesting level at their `(`: `max_depth` levels
    /// parse on a small stack, one more is RecursionLimit at its `(`, and
    /// 10^5 fail the same way.
    #[test]
    fn nested_type_modifiers_are_bounded_by_max_depth() {
        let max = ParserOptions::default().max_depth;
        let at_bound = on_small_stack(move || parse(&nested_typmods(max)).map(|_| ()));
        assert_eq!(at_bound, Ok(()));
        let over = on_small_stack(move || parse(&nested_typmods(max + 1)));
        assert_eq!(
            over,
            Err(Error::RecursionLimit {
                limit: max,
                offset: 7 + 5 * max + 4
            })
        );
        let deep = on_small_stack(|| parse(&nested_typmods(100_000)));
        assert!(
            matches!(deep, Err(Error::RecursionLimit { .. })),
            "{deep:?}"
        );
    }

    /// A later cast wraps the type modifiers of an earlier one, so the tree
    /// can be higher than any bracket nesting: [`nested_typmods`]`(200)`
    /// (200 casts high) then 100 chained casts is 300 casts high, with
    /// brackets only 200 deep. The height bound stops it at the 57th
    /// chained `::` (height 257), which the bracket bound alone would not;
    /// without it such input builds trees whose height grows with the square
    /// of `max_depth`.
    #[test]
    fn casts_over_deep_type_modifiers_are_bounded() {
        let chain_start = 7 + 5 * 200 + 1 + 200;
        let sql = format!("{}{}", nested_typmods(200), "::a".repeat(100));
        assert_eq!(
            on_small_stack(move || parse(&sql)),
            Err(Error::RecursionLimit {
                limit: 256,
                offset: chain_start + 3 * 56
            })
        );
        let sql = format!("{}{}", nested_typmods(200), "::a".repeat(56));
        assert!(on_small_stack(move || parse(&sql)).is_ok());
    }
}
