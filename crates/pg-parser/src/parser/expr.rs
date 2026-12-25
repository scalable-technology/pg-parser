//! Expressions: atoms, constants, parentheses, and what may follow an
//! expression.

use super::indirection::is_star;
use super::names::{is_col_id, is_type_func_name_keyword};
use super::{internal, is_keyword, offset_i32, sconst_value, Parser};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, BitString, Boolean, ColumnRef, Float, Integer, Node, ParamRef,
    SetToDefault, String as PgString, Token as PgToken,
};
use crate::values::numbers::{self, ConstValue};

/// The `AConst` value of a decoded number or bit string.
fn const_val(value: ConstValue) -> a_const::Val {
    match value {
        ConstValue::Integer(ival) => a_const::Val::Ival(Integer { ival }),
        ConstValue::Float(fval) => a_const::Val::Fval(Float { fval }),
        ConstValue::BitString(bsval) => a_const::Val::Bsval(BitString { bsval }),
    }
}

/// The gram.y token a lexer token is, for the checks of what may follow an
/// expression. Lexer kinds that `base_yylex` hands the grammar as the same
/// token are one class, so a rule proven for one holds for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    /// `ICONST` or `FCONST`.
    Number,
    /// `BCONST` or `XCONST`.
    BitString,
    /// `SCONST`: `'...'`, `E'...'`, a dollar-quoted string, or `U&'...'`.
    String,
    /// `PARAM`: `$n`.
    Param,
    /// `IDENT`: a name that is not a keyword, `"..."`, or `U&"..."`. A
    /// keyword is [`Class::Other`] even where it is a name: whether one may
    /// follow an expression depends on the keyword (parser/mod.rs).
    Name,
    /// Anything else.
    Other,
}

pub(super) fn class(token: &Token) -> Class {
    match token.kind {
        TokenKind::IntegerLiteral | TokenKind::FloatLiteral => Class::Number,
        TokenKind::BitStringLiteral | TokenKind::HexStringLiteral => Class::BitString,
        TokenKind::StringLiteral
        | TokenKind::EscapeStringLiteral
        | TokenKind::DollarQuotedString
        | TokenKind::UnicodeStringLiteral => Class::String,
        TokenKind::Param(_) => Class::Param,
        TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent => Class::Name,
        _ => Class::Other,
    }
}

/// Whether the oracle rejects `token` right after a complete expression
/// (`SELECT e <token>`, `SELECT (e <token>)`) or after an alias. Proven for
/// each class with `dump-ast` (corpus/negative/m2, m2b and m2c):
/// - a number or bit string: always (`SELECT 'a' 1`, `SELECT a B'1'`,
///   `SELECT abort 1`);
/// - a name: always inside parentheses (`SELECT (a "b")`,
///   `SELECT (abort b)`) and after an alias (`SELECT 1 "a" b`,
///   `SELECT 1 abort b`); right after a target it is the alias;
/// - a string or `$n`: always. After a `func_name` it is a typed literal,
///   which [`Parser::parse_expr`] reads before the expression ends
///   (parser/typename.rs, M2c-11). So one that is left after an expression
///   follows something that is no `func_name`: a constant, a cast, a
///   subscript or `*`, a col_name keyword alone (`SELECT 'a' 'b'`,
///   `SELECT a::t 'x'`, `SELECT a[1] 'x'`, `SELECT a.* $1`,
///   `SELECT coalesce 'x'`), or a typed literal (`SELECT a 'x' 'y'`).
///
/// A keyword is [`Class::Other`], never rejected here: the alias rules in
/// parser/mod.rs decide what a keyword after an expression is.
///
/// `DOT_DOT` (`..`) too: gram.y declares it and uses it in no rule ("DOT_DOT
/// is unused in the core SQL grammar, and so will always provoke parse
/// errors"), so it is a syntax error wherever it is (`SELECT a..b`,
/// `SELECT 1..2`, `SELECT (a..b)`).
pub(super) fn ends_expression(token: &Token) -> bool {
    match class(token) {
        Class::Number | Class::BitString | Class::Name | Class::String | Class::Param => true,
        Class::Other => token.kind == TokenKind::DotDot,
    }
}

// Keywords at the start of an expression (M2c-12).
//
// **How each rule below is proven.** gram.y is LALR(1) with `%expect 0`, and
// a Bison LR parser has the *correct prefix property*: it never shifts a
// token that no valid input could have there (default reductions may delay
// the error, never move it past a token). So when the oracle reports
// "syntax error at or near" token X, no valid input starts with the tokens
// up to and including X, whatever follows. One oracle case per keyword and
// context therefore proves the verdict for every follow token; the follow
// sweep (`crates/pg-parser-oracle/tests/keyword_follow.rs`) confirms each
// rule over every keyword, every context below and about 30 follow tokens.
//
// The contexts where `parse_atom` reads the first token of an expression
// are: a target after `SELECT` or after `,`; after `(`; a subscript's bound
// after `[` or `:`; `CAST(`; a type modifier after `(` or `,`; and a typed
// literal's (or a function call's) argument after `(`, `,`, `=>` or `:=`.
// A rule here holds in all of them, and after a prefix or binary operator
// (M2d-1), where gram.y also expects an `a_expr`: the one exception,
// `ANY`, `SOME` or `ALL` after a binary operator (`a + ANY (...)` is
// `subquery_Op sub_type`), is read in parser/operators.rs before
// `parse_operand` is called.

/// Reserved keywords that start nothing in any context `parse_atom` is
/// called in: none is in FIRST(`a_expr`), none starts a clause after
/// `SELECT`, a subquery after `(` or an argument form (`ALL`, `DISTINCT`,
/// `VARIADIC`), and none is a name there (reserved keywords are only
/// `ColLabel`s, which follow `AS` or `.`). The oracle reports each at the
/// keyword in every context (`SELECT and`, `SELECT 1, check`,
/// `SELECT (end`, `SELECT f(in`, `SELECT a[1:then`, `SELECT CAST(using`,
/// `SELECT 1::t(only`, `SELECT f(a => some`). `AS` is in the list of
/// `parse_atom` itself.
const NEVER_STARTS: [PgToken; 37] = [
    PgToken::Analyse,
    PgToken::Analyze,
    PgToken::And,
    PgToken::Any,
    PgToken::Asc,
    PgToken::Asymmetric,
    PgToken::Both,
    PgToken::Check,
    PgToken::Collate,
    PgToken::Column,
    PgToken::Constraint,
    PgToken::Create,
    PgToken::Deferrable,
    PgToken::Desc,
    PgToken::Do,
    PgToken::Else,
    PgToken::EndP,
    PgToken::Foreign,
    PgToken::Grant,
    PgToken::InP,
    PgToken::Initially,
    PgToken::LateralP,
    PgToken::Leading,
    PgToken::On,
    PgToken::Only,
    PgToken::Or,
    PgToken::Placing,
    PgToken::Primary,
    PgToken::References,
    PgToken::Returning,
    PgToken::Some,
    PgToken::Symmetric,
    PgToken::Then,
    PgToken::To,
    PgToken::Trailing,
    PgToken::Using,
    PgToken::When,
];

/// The SQL value functions of `func_expr_common_subexpr`: a whole
/// `func_expr` alone (`CURRENT_TIME`, `CURRENT_TIMESTAMP`, `LOCALTIME` and
/// `LOCALTIMESTAMP` also with `'(' Iconst ')'`). Not built yet (M2e).
const SQL_VALUE_FUNCTIONS: [PgToken; 12] = [
    PgToken::CurrentCatalog,
    PgToken::CurrentDate,
    PgToken::CurrentRole,
    PgToken::CurrentSchema,
    PgToken::CurrentTime,
    PgToken::CurrentTimestamp,
    PgToken::CurrentUser,
    PgToken::Localtime,
    PgToken::Localtimestamp,
    PgToken::SessionUser,
    PgToken::SystemUser,
    PgToken::User,
];

/// The M2e module that reads a c_expr start ([`c_expr_start`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CExpr {
    /// parser/special.rs: CASE, COALESCE, NULLIF, GREATEST, LEAST,
    /// GROUPING, MERGE_ACTION, COLLATION FOR, the SQL value functions.
    Special,
    /// parser/sqlfunc.rs: EXTRACT, NORMALIZE, OVERLAY, POSITION, SUBSTRING,
    /// TREAT, TRIM.
    SqlFunc,
    /// parser/array_row.rs: `ARRAY [`, `ROW (`.
    ArrayRow,
    /// parser/sublink.rs: `(SELECT`, `EXISTS (`, `ARRAY (`.
    Sublink,
    /// parser/xml.rs: the XML functions.
    Xml,
    /// parser/json.rs: the SQL/JSON constructors, functions and aggregates.
    Json,
}

/// Which module reads the c_expr that `tokens` (from the cursor on) start,
/// if an M2e module owns it (M2e-0). Each start is the keyword (and the
/// token after it) that only its gram.y rule has there:
///
/// - `CASE` and the SQL value functions ([`SQL_VALUE_FUNCTIONS`]) with any
///   token after them, and `COLLATION FOR`: reserved or type_func_name
///   keywords, no `ColId`;
/// - `ARRAY`: `ARRAY (` is a subquery, any other `ARRAY` an `array_expr`
///   (or the syntax error [`Parser::expression_start_error`] proves);
/// - the col_name keywords of a c_expr or `func_expr_common_subexpr` form
///   (`ROW`, `EXISTS`, `GROUPING`, `COALESCE`, `EXTRACT`, `XMLELEMENT`,
///   `JSON_OBJECT`, ...) only before `(`: without it each is a column
///   reference (`SELECT row`, `SELECT coalesce`);
/// - `(` before `SELECT`, `TABLE`, `WITH` (not `WITH_LA`, which only
///   `WITH TIME ZONE` and `WITH ORDINALITY` make), or `VALUES (`: a
///   `select_with_parens`. `VALUES` with no `(` after it is a column
///   reference (the oracle: `SELECT (values.a)`).
///
/// A typed literal is read before this is asked
/// ([`Parser::parse_operand`]), so `CURRENT_SCHEMA 'x'` and
/// `COLLATION (1)` (a `func_name`) never get here.
fn c_expr_start(tokens: &[Token]) -> Option<CExpr> {
    let mut rest = tokens.iter();
    let token = rest.next()?;
    let next = rest.next();
    let paren = next.is_some_and(|t| t.kind == TokenKind::LParen);
    if token.kind == TokenKind::LParen {
        let TokenKind::Keyword { token: id, .. } = next?.kind else {
            return None;
        };
        let after = rest.next();
        let subquery = matches!(id, PgToken::Select | PgToken::Table | PgToken::With)
            || (id == PgToken::Values && after.is_some_and(|t| t.kind == TokenKind::LParen));
        return subquery.then_some(CExpr::Sublink);
    }
    let TokenKind::Keyword { token: id, .. } = token.kind else {
        return None;
    };
    if id == PgToken::Case || SQL_VALUE_FUNCTIONS.contains(&id) {
        return Some(CExpr::Special);
    }
    match id {
        PgToken::Collation if next.is_some_and(|t| is_keyword(t, PgToken::For)) => {
            Some(CExpr::Special)
        }
        PgToken::Array if paren => Some(CExpr::Sublink),
        PgToken::Array => Some(CExpr::ArrayRow),
        _ if !paren => None,
        PgToken::Coalesce
        | PgToken::Nullif
        | PgToken::Greatest
        | PgToken::Least
        | PgToken::Grouping
        | PgToken::MergeAction => Some(CExpr::Special),
        PgToken::Extract
        | PgToken::Normalize
        | PgToken::Overlay
        | PgToken::Position
        | PgToken::Substring
        | PgToken::Treat
        | PgToken::Trim => Some(CExpr::SqlFunc),
        PgToken::Row => Some(CExpr::ArrayRow),
        PgToken::Exists => Some(CExpr::Sublink),
        PgToken::Xmlconcat
        | PgToken::Xmlelement
        | PgToken::Xmlexists
        | PgToken::Xmlforest
        | PgToken::Xmlparse
        | PgToken::Xmlpi
        | PgToken::Xmlroot
        | PgToken::Xmlserialize => Some(CExpr::Xml),
        PgToken::Json
        | PgToken::JsonArray
        | PgToken::JsonArrayagg
        | PgToken::JsonExists
        | PgToken::JsonObject
        | PgToken::JsonObjectagg
        | PgToken::JsonQuery
        | PgToken::JsonScalar
        | PgToken::JsonSerialize
        | PgToken::JsonValue => Some(CExpr::Json),
        _ => None,
    }
}

/// Tokens that start no `a_expr` and are no `WHEN`: the end of input, `;`,
/// `,`, `)`, `]`, `.` and `::`. FIRST(`a_expr`) holds names, keywords,
/// constants, `PARAM`, `(` and prefix operators only; each of these tokens
/// closes or continues something, and none opens an expression.
fn starts_no_expression(token: Option<&Token>) -> bool {
    token.is_none_or(|t| {
        matches!(
            t.kind,
            TokenKind::Semicolon
                | TokenKind::Comma
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Dot
                | TokenKind::Typecast
        )
    })
}

impl Parser<'_> {
    /// An operand of [`Parser::parse_expr`] (parser/operators.rs): what
    /// binds tighter than every operator built so far.
    ///
    /// (constant | name | `$n` | '(' expr ')'), then the indirection list
    /// of a name, a `$n` or a `)` (parser/indirection.rs) and any number of
    /// `:: Typename` ([`Parser::parse_typecasts`] reads both); or
    /// `CAST '(' expr AS Typename ')'` and any number of `:: Typename`
    /// ([`Parser::parse_cast_expr`]); or a typed literal and any number of
    /// `:: Typename` ([`Parser::parse_typed_literal`]). Parentheses make no
    /// `Node`. Sets [`Parser::height`].
    ///
    /// The recursion ([`Parser::parse_expr`], this, [`Parser::parse_paren_expr`],
    /// [`Parser::parse_cast_expr`], [`Parser::parse_typed_literal`] and the
    /// type modifiers of a cast or a typed literal) passes
    /// only a `Box`: a `Node` is 584 bytes, and a
    /// debug frame holding a few of them costs kilobytes of stack per level.
    /// The `Node` is built in [`Parser::parse_atom`] or after the recursion
    /// returned, in frames that are never part of it.
    pub(super) fn parse_operand(&mut self) -> Result<Box<Node>> {
        let operand = match self.peek() {
            // The inner parse_expr sets the height.
            // `(SELECT` and the other subqueries are [`Parser::parse_c_expr`]'s.
            Some(open) if open.kind == TokenKind::LParen && !self.at_c_expr() => {
                self.parse_paren_expr(open)
            }
            // `CAST '(' a_expr AS Typename ')'` and the casts after it.
            Some(cast) if is_keyword(cast, PgToken::Cast) => return self.parse_cast_expr(),
            // `text 'x'`, `a.b(1) $1`, `INTERVAL '1' DAY`, `N'x'`, ..., and
            // the casts after it (parser/typename.rs).
            _ if self.at_typed_literal() => return self.parse_typed_literal(),
            // CASE, ARRAY, ROW, EXISTS, `(SELECT`, COALESCE, EXTRACT, ...:
            // each in its own module (M2e-0).
            _ if self.at_c_expr() => return self.parse_c_expr(),
            token => {
                self.height = 0;
                self.parse_atom(token)
            }
        };
        match operand {
            Ok(operand) => self.parse_typecasts(operand),
            Err(e) => Err(e),
        }
    }

    /// Whether a c_expr start that an M2e module owns is at the cursor
    /// ([`c_expr_start`]). A `bool`, not the module: this is asked in
    /// [`Parser::parse_operand`], whose frame is on the recursion.
    #[inline(never)]
    fn at_c_expr(&self) -> bool {
        c_expr_start(self.tokens.get(self.pos..).unwrap_or(&[])).is_some()
    }

    /// The c_expr at the cursor ([`Parser::at_c_expr`]), read by the module
    /// that owns its start. The module is found again here, not passed
    /// down, as [`Parser::parse_typed_literal`] finds its kind.
    #[inline(never)]
    fn parse_c_expr(&mut self) -> Result<Box<Node>> {
        match c_expr_start(self.tokens.get(self.pos..).unwrap_or(&[])) {
            Some(CExpr::Special) => self.parse_special_expr(),
            Some(CExpr::SqlFunc) => self.parse_sql_syntax_func(),
            Some(CExpr::ArrayRow) => self.parse_array_or_row(),
            Some(CExpr::Sublink) => self.parse_sublink(),
            Some(CExpr::Xml) => self.parse_xml_expr(),
            Some(CExpr::Json) => self.parse_json_expr(),
            None => Err(internal(
                self.peek().map_or(self.sql.len(), |t| t.span.start),
                "no c_expr start at the cursor",
            )),
        }
    }

    /// The operand at the cursor read as [`Parser::parse_operand`] read it
    /// before M2e-0 (`(` then [`Parser::parse_paren_expr`], else
    /// [`Parser::parse_atom`]; then the casts), for a module entry whose
    /// form is not built yet. So until its slice an entry gives exactly the
    /// result the parser gave for that start before the module existed,
    /// in every context: the start's error from [`Parser::parse_atom`]
    /// (a keyword's, [`Parser::expression_start_error`]), or the column
    /// reference a col_name keyword is, whose `(` the enclosing construct
    /// then reports where it stands (after a target, inside parentheses,
    /// in a BETWEEN bound, ...).
    #[inline(never)]
    pub(super) fn parse_unbuilt_c_expr(&mut self) -> Result<Box<Node>> {
        let operand = match self.peek() {
            Some(open) if open.kind == TokenKind::LParen => self.parse_paren_expr(open),
            token => {
                self.height = 0;
                self.parse_atom(token)
            }
        };
        match operand {
            Ok(operand) => self.parse_typecasts(operand),
            Err(e) => Err(e),
        }
    }

    /// An expression that is not parenthesized, at `token` (the cursor).
    ///
    /// A name is `columnref: ColId` ([`is_col_id`]: IDENT, an unreserved or
    /// a col_name keyword); `DEFAULT` is `a_expr: DEFAULT`, a
    /// `SetToDefault`. Any other token is
    /// [`Parser::expression_start_error`]'s: a syntax error where gram.y
    /// proves one (M2c-12), else Unsupported, since it may start another
    /// construct (a SQL value function, `NOT`, a clause after an empty
    /// target list as in `SELECT FROM t`).
    ///
    /// At the start of an expression the oracle rejects `,` (`SELECT ,1`,
    /// `SELECT (,1)`), `;` (`SELECT 1,;`, `SELECT (;`), `)` (`SELECT )`,
    /// `SELECT ()`), the end of input (`SELECT 1,`, `SELECT (`) and three
    /// `_LA` tokens that gram.y has only after something else, so they start
    /// no expression and no clause after `SELECT`: `NULLS_LA` in
    /// `opt_nulls_order`, after a sort key (`SELECT nulls first`,
    /// `SELECT (nulls first)`); `WITHOUT_LA` in `opt_timezone`, after `TIME`
    /// or `TIMESTAMP` (`SELECT without time zone`); `FORMAT_LA` in
    /// `json_format_clause`, after an expression, and in
    /// `utility_option_name`, inside a utility statement's option list
    /// (`SELECT format json`, `SELECT 1::a(format json)`). `AS` too: it is
    /// reserved, and every gram.y rule has something before it (`SELECT as`,
    /// `SELECT (as)`, `SELECT a[as]`, `SELECT CAST(AS int)`). `NOT_LA` and
    /// `WITH_LA` can start other constructs (`NOT_LA a_expr`, a `WITH`
    /// clause), so they are Unsupported.
    #[inline(never)]
    pub(super) fn parse_atom(&mut self, token: Option<&Token>) -> Result<Box<Node>> {
        let Some(token) = token else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let text = token.text(self.sql);
        let constant = |val| {
            node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(val),
            })
        };
        let string = |sval| constant(a_const::Val::Sval(PgString { sval }));
        let boolean = |boolval| constant(a_const::Val::Boolval(Boolean { boolval }));
        let node = match token.kind {
            // process_integer_literal: ival if it fits int32, else fval.
            TokenKind::IntegerLiteral => constant(const_val(numbers::number(text))),
            // scan.l {numeric} and {real}: always fval, the text verbatim.
            TokenKind::FloatLiteral => constant(const_val(ConstValue::Float(text.to_owned()))),
            TokenKind::BitStringLiteral | TokenKind::HexStringLiteral => {
                constant(const_val(numbers::bit_string(text, token.span.start)?))
            }
            TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString => string(sconst_value(self.sql, token)?),
            TokenKind::UnicodeStringLiteral => string(self.unicode_value(token)?),
            // gram.y `PARAM`: the number scan.l computed, unchecked.
            TokenKind::Param(number) => node::Node::ParamRef(ParamRef { number, location }),
            TokenKind::Keyword {
                token: PgToken::TrueP,
                ..
            } => boolean(true),
            TokenKind::Keyword {
                token: PgToken::FalseP,
                ..
            } => boolean(false),
            TokenKind::Keyword {
                token: PgToken::NullP,
                ..
            } => node::Node::AConst(AConst {
                isnull: true,
                location,
                val: None,
            }),
            TokenKind::Keyword {
                token: PgToken::Default,
                ..
            } => node::Node::SetToDefault(Box::new(SetToDefault {
                location,
                ..SetToDefault::default()
            })),
            TokenKind::Keyword {
                token: PgToken::NullsLa | PgToken::WithoutLa | PgToken::FormatLa | PgToken::As,
                ..
            } => return Err(self.syntax(Some(token))),
            // parser/operators.rs reads every prefix `qual_Op` before the
            // operand, so `OPERATOR '('` never gets here; if it did, it is
            // never a column named `operator`.
            _ if self.at_qual_op() => {
                return Err(internal(token.span.start, "qual_Op at an operand"));
            }
            _ if is_col_id(&token.kind) => node::Node::ColumnRef(ColumnRef {
                fields: vec![Node {
                    node: Some(node::Node::String(PgString {
                        sval: self.name_value(token)?,
                    })),
                }],
                location,
            }),
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::RParen | TokenKind::DotDot => {
                return Err(self.syntax(Some(token)));
            }
            _ => return Err(self.expression_start_error(token)),
        };
        self.bump();
        Ok(Box::new(Node { node: Some(node) }))
    }

    /// Whether `OPERATOR '('` is at the cursor: gram.y's
    /// `qual_Op: OPERATOR '(' any_operator ')'`, which parser/operators.rs
    /// reads (M2d-3), prefix at the start of an expression
    /// (`OPERATOR(pg_catalog.-) 1`) and binary after an operand
    /// (`a OPERATOR(pg_catalog.+) b`).
    ///
    /// It is never a `func_name` there, though OPERATOR is an unreserved
    /// keyword (so a `type_function_name`): after `OPERATOR` with `(` next,
    /// the parser could reduce it to a name or shift the `(` into qual_Op,
    /// and gram.y declares `%left Op OPERATOR` below `%left '(' ')'`, so
    /// the `(` binds tighter and is shifted. The oracle rejects
    /// `SELECT operator(a) 'x'` at the `)` and `SELECT operator(1) $1` at
    /// the `1`, and makes `SELECT operator(t.*) $1` an A_Expr (the prefix
    /// operator `t.*` over `$1`). Every expression pg-parser reads
    /// is an `a_expr`, where qual_Op may start one, so this holds at each
    /// expression start. Elsewhere `OPERATOR '('` is a name: a type
    /// (`1::operator(54)`, no qual_Op after `::`) or a part of one
    /// (`a.operator(1) 'x'`, `operator.a(1) 'x'`), and `operator 'x'` is a
    /// typed literal.
    pub(super) fn at_qual_op(&self) -> bool {
        self.peek()
            .is_some_and(|t| is_keyword(t, PgToken::Operator))
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.kind == TokenKind::LParen)
    }

    /// The error for `token`, at the cursor, which starts no expression
    /// `parse_atom` builds. Each rule is proven in every context
    /// `parse_atom` is called in (see the comment above [`NEVER_STARTS`]):
    ///
    /// - [`NEVER_STARTS`]: a syntax error at the keyword.
    /// - `*`: in FIRST(`a_expr`) no rule has `*`; it is `target_el`'s `*`
    ///   (read before `parse_expr`), `.*` (indirection), and
    ///   `func_name '(' '*' ')'`, whose `*` the typed literal reads before
    ///   its first argument. The oracle: `SELECT (*)`, `SELECT a[*]`,
    ///   `SELECT CAST(* AS int)`, `SELECT 1::t(*)`, `SELECT f(1, *)`.
    /// - A `type_func_name_keyword` (`left`, `is`, `join`, ...; not
    ///   `CURRENT_SCHEMA`, a SQL value function too): no `ColId`, so it can
    ///   only begin `func_name` (`type_function_name`), which only
    ///   `func_application` (`'('`) and `AexprConst` (`Sconst`, `'('`, and
    ///   patch 01's `PARAM`) start with, and `param_name` (`=>`, `:=`) in a
    ///   function argument. Any other token after it is a syntax error at
    ///   that token (`SELECT left`, `SELECT left.a`, `SELECT (is 1)`).
    ///   `COLLATION` also takes `FOR` (`COLLATION FOR '(' a_expr ')'`).
    /// - `ARRAY`: `ARRAY select_with_parens | ARRAY array_expr` (`'['`), so
    ///   anything but `(` or `[` after it (`SELECT array`, `array 'x'`).
    /// - `UNIQUE`: `UNIQUE opt_unique_null_treatment select_with_parens`,
    ///   so anything but `(` or `NULLS` after it (`SELECT unique 'x'`).
    /// - `CASE` and `NOT` (not `NOT_LA`): `CASE` takes `WHEN` or an
    ///   `a_expr`, `NOT` an `a_expr`, so a token in
    ///   [`starts_no_expression`] after either (`SELECT case`,
    ///   `SELECT not.a`, `SELECT (not)`). And `CASE` then one constant,
    ///   `$n` or name (a whole `case_arg` so far, which `WHEN`, an operator
    ///   or more of its own may continue) then the end, `;`, `,` or `)`: a
    ///   `case_expr` ends only at `END`, and none of these continues the
    ///   `case_arg` (`SELECT case 'x'`, `SELECT (case a)`), a syntax error
    ///   at that token.
    /// - A SQL value function ([`SQL_VALUE_FUNCTIONS`]): a whole `func_expr`
    ///   (or `'(' Iconst ')'` first), and `func_expr` takes no indirection,
    ///   so `.` and `[` after it, and a constant or `$n` after it, as after
    ///   any whole expression ([`ends_expression`]): `SELECT current_date.a`,
    ///   `SELECT user[1]`, `SELECT localtime 'x'`.
    ///
    /// Anything else is Unsupported at `token`.
    #[cold]
    #[inline(never)]
    fn expression_start_error(&self, token: &Token) -> Error {
        let next = self.tokens.get(self.pos + 1);
        if is_star(self.sql, token) {
            return self.syntax(Some(token));
        }
        let TokenKind::Keyword { token: id, .. } = token.kind else {
            return self.unsupported(token, "expression");
        };
        if NEVER_STARTS.contains(&id) {
            return self.syntax(Some(token));
        }
        let follows = |ok: &dyn Fn(&Token) -> bool| next.is_some_and(ok);
        let next_is_bad = if SQL_VALUE_FUNCTIONS.contains(&id) {
            next.is_some_and(|t| {
                matches!(t.kind, TokenKind::Dot | TokenKind::LBracket)
                    || matches!(class(t), Class::Number | Class::BitString)
                    // `current_schema 'x'` is a typed literal (it is a
                    // `type_function_name`), read before `parse_atom`.
                    || (id != PgToken::CurrentSchema
                        && matches!(class(t), Class::String | Class::Param))
            })
        } else if is_type_func_name_keyword(&token.kind) {
            !follows(&|t| {
                matches!(class(t), Class::String | Class::Param)
                    || matches!(
                        t.kind,
                        TokenKind::LParen | TokenKind::EqualsGt | TokenKind::ColonEq
                    )
                    || (id == PgToken::Collation && is_keyword(t, PgToken::For))
            })
        } else {
            match id {
                PgToken::Array => {
                    !follows(&|t| matches!(t.kind, TokenKind::LParen | TokenKind::LBracket))
                }
                PgToken::Unique => {
                    !follows(&|t| t.kind == TokenKind::LParen || is_keyword(t, PgToken::NullsP))
                }
                PgToken::Case | PgToken::Not => starts_no_expression(next),
                _ => false,
            }
        };
        if next_is_bad {
            return self.syntax(next);
        }
        if id == PgToken::Case && next.is_some_and(|t| class(t) != Class::Other) {
            let after = self.tokens.get(self.pos + 2);
            if after.is_none_or(|t| {
                matches!(
                    t.kind,
                    TokenKind::Semicolon | TokenKind::Comma | TokenKind::RParen
                )
            }) {
                return self.syntax(after);
            }
        }
        self.unsupported(token, "expression")
    }

    /// `'(' expr ')'`, at the `(` token `open`, one nesting level deeper.
    ///
    /// This frame is on the recursion, so it holds as little as it can (no
    /// `?`, whose temporaries cost stack in a debug build); the checks after
    /// the inner expression are in [`Parser::close_paren`].
    // `?` here makes this debug frame 400 bytes, not 288 (measured, M2a-9).
    #[allow(clippy::question_mark)]
    fn parse_paren_expr(&mut self, open: &Token) -> Result<Box<Node>> {
        if let Err(e) = self.enter(open) {
            return Err(e);
        }
        self.bump();
        let inner = self.parse_expr();
        self.leave();
        match inner {
            Ok(inner) => self.close_paren(inner),
            Err(e) => Err(e),
        }
    }

    /// The `)` after the `inner` expression of [`Parser::parse_paren_expr`].
    ///
    /// After the inner expression the oracle rejects what
    /// [`ends_expression`] names (`SELECT (1 2)`, `SELECT (a b)`,
    /// `SELECT ('a' 'b')`, `SELECT ((a) 'x')`), `;` (`SELECT (1;`), the
    /// end of input (`SELECT (1`) and `]` (`SELECT (a]`): a `]` closes only
    /// a `[` opened after this `(`, and the inner expression closed all of
    /// its own. Anything else may be valid (`,` makes a
    /// row, an operator, ...), so it is Unsupported. (`.` and `[` never get
    /// here: the inner expression's indirection list took them, or rejected
    /// them after a constant, a cast or a typed literal.)
    #[inline(never)]
    fn close_paren(&mut self, inner: Box<Node>) -> Result<Box<Node>> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(inner)
            }
            Some(t)
                if matches!(t.kind, TokenKind::Semicolon | TokenKind::RBracket)
                    || ends_expression(t) =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token inside parentheses")),
            None => Err(self.syntax(None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};

    fn unsupported(context: &str, text: &str, offset: usize) -> Error {
        Error::Unsupported {
            feature: format!("{context} starting with '{text}' (not in the seed grammar yet)"),
            offset,
        }
    }

    fn syntax(text: &str, offset: usize) -> Error {
        Error::Syntax {
            message: format!("syntax error at or near \"{text}\""),
            offset,
        }
    }

    /// Each M2e module's entry (M2e-0) gives exactly the error the parser
    /// gave before the module existed: the same variant, offset and
    /// message, for one or more starts each module owns, in several of the
    /// contexts the start can be in. Written and run green on main
    /// (3883cf4) before the entries existed.
    #[test]
    fn c_expr_entries_keep_the_errors_of_before_m2e() {
        let end = |sql: &str| Error::Syntax {
            message: "syntax error at end of input".into(),
            offset: sql.len(),
        };
        let cases: Vec<(&str, Error)> = vec![
            // special.rs
            (
                "SELECT case when a then 1 end",
                unsupported("expression", "case", 7),
            ),
            ("SELECT case", end("SELECT case")),
            ("SELECT (case a)", syntax(")", 14)),
            (
                "SELECT coalesce(1)",
                unsupported("token after a target", "(", 15),
            ),
            (
                "SELECT (coalesce(1))",
                unsupported("token inside parentheses", "(", 16),
            ),
            (
                "SELECT a BETWEEN coalesce(b) AND c",
                unsupported("token after an operand", "(", 25),
            ),
            (
                "SELECT grouping(a)",
                unsupported("token after a target", "(", 15),
            ),
            (
                "SELECT merge_action()",
                unsupported("token after a target", "(", 19),
            ),
            (
                "SELECT current_date",
                unsupported("expression", "current_date", 7),
            ),
            ("SELECT current_date.a", syntax(".", 19)),
            (
                "SELECT localtime(1)",
                unsupported("expression", "localtime", 7),
            ),
            (
                "SELECT current_schema",
                unsupported("expression", "current_schema", 7),
            ),
            (
                "SELECT collation for (a)",
                unsupported("expression", "collation", 7),
            ),
            // sqlfunc.rs
            (
                "SELECT extract(year from a)",
                unsupported("token after a target", "(", 14),
            ),
            (
                "SELECT 1 + trim(a)",
                unsupported("token after a target", "(", 15),
            ),
            // array_row.rs
            ("SELECT array[1]", unsupported("expression", "array", 7)),
            ("SELECT array 'x'", syntax("'x'", 13)),
            (
                "SELECT row(1)",
                unsupported("token after a target", "(", 10),
            ),
            // sublink.rs
            (
                "SELECT exists (select 1)",
                unsupported("token after a target", "(", 14),
            ),
            (
                "SELECT array(select 1)",
                unsupported("expression", "array", 7),
            ),
            ("SELECT (select 1)", unsupported("expression", "select", 8)),
            (
                "SELECT ((select 1))",
                unsupported("expression", "select", 9),
            ),
            ("SELECT (table t)", unsupported("expression", "table", 8)),
            (
                "SELECT (with a as (select 1) select 1)",
                unsupported("expression", "with", 8),
            ),
            (
                "SELECT (values (1))",
                unsupported("token inside parentheses", "(", 15),
            ),
            // xml.rs
            (
                "SELECT xmlconcat(a)",
                unsupported("token after a target", "(", 16),
            ),
            // json.rs
            (
                "SELECT json_object()",
                unsupported("token after a target", "(", 18),
            ),
            (
                "SELECT json_arrayagg(a)",
                unsupported("token after a target", "(", 20),
            ),
            // func.rs
            // M2e-2 built plain calls; a named argument is M2e-3's.
            ("SELECT f(a => 1)", unsupported("function call", "(", 8)),
            ("SELECT f(b := 1)", unsupported("function call", "(", 8)),
            ("SELECT a.f(b => 1)", unsupported("function call", "(", 10)),
            // sort.rs
            (
                "SELECT f(a ORDER BY b)",
                unsupported("token in type modifiers", "ORDER", 11),
            ),
            (
                "SELECT 1::t(a ORDER BY b)",
                unsupported("token in type modifiers", "ORDER", 14),
            ),
        ];
        for (sql, error) in cases {
            assert_eq!(parse(sql), Err(error), "{sql}");
        }
        // A level opened for a subquery's `(` is still bounded.
        assert_eq!(
            parse_with_options("SELECT ((select 1))", ParserOptions { max_depth: 1 }),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 8
            })
        );
        // What is no c_expr start keeps its tree.
        for sql in [
            "SELECT (values.a)",
            "SELECT row",
            "SELECT coalesce",
            "SELECT current_schema 'x'",
            "SELECT f(1) 'x'",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
    }
}
