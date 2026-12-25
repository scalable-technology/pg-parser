//! SQL-syntax functions: the `func_expr_common_subexpr` forms
//! (third_party/postgresql/gram.y line 15639) whose arguments have SQL
//! syntax, each a `FuncCall` (`COERCE_SQL_SYNTAX`, or `COERCE_EXPLICIT_CALL`
//! for the plain-argument forms): `EXTRACT (extract_list)` (line 15716;
//! `extract_list`, `extract_arg`, lines 16595 and 16605), `NORMALIZE`
//! (lines 15723 and 15730; `unicode_normal_form`, line 16616), `OVERLAY`
//! (lines 15737 and 15744; `overlay_list`, line 16624), `POSITION`
//! (line 15755; `position_list`, line 16638), `SUBSTRING` (lines 15769 and
//! 15779; `substr_list`, line 16659), `TREAT (a_expr AS Typename)`
//! (line 15790) and `TRIM` (lines 15806 to 15830; `trim_list`, line 16703).
//!
//! Lane: M2e-6. parser/expr.rs routes each start here
//! ([`Parser::parse_c_expr`]): the col_name keyword before `(` (alone each
//! is a column: `SELECT extract`, `SELECT trim.a`).
//!
//! **The trees**, as the oracle dumps them. Each is a `FuncCall` at its
//! keyword; "SQL" is `pg_catalog.<name>` with `COERCE_SQL_SYNTAX`:
//! - `EXTRACT(arg FROM a)`: SQL `extract(arg, a)`, the `extract_arg` a
//!   string constant at its token (an IDENT's name, `YEAR` ... `SECOND` the
//!   keyword's, a `Sconst`'s value), or patch 01's `PARAM FROM a_expr`, a
//!   `ParamRef` (`extract($1 from a)`);
//! - `NORMALIZE(a [, form])`: SQL `normalize(a [, 'NFC'])`, the form an
//!   upper-case string constant at its keyword;
//! - `OVERLAY(a PLACING b FROM c [FOR d])`: SQL `overlay(a, b, c [, d])`;
//! - `POSITION(b1 IN b2)`: SQL `position(b2, b1)`, each a `b_expr`
//!   ([`Parser::parse_b_expr`]);
//! - `SUBSTRING(a FROM b FOR c)` and `(a FOR c FROM b)`: SQL
//!   `substring(a, b, c)`; `(a FROM b)`: `(a, b)`; `(a FOR c)`:
//!   `(a, 1, c::pg_catalog.int4)`, the constant and the cast at -1;
//!   `(a SIMILAR b ESCAPE c)`: `(a, b, c)`;
//! - `TREAT(a AS Typename)`: `pg_catalog.<last name of the type>(a)`,
//!   `COERCE_EXPLICIT_CALL` (the modifiers and bounds are read and dropped:
//!   `treat(a as varchar(3)[])` is `pg_catalog.varchar(a)`);
//! - `TRIM([BOTH|LEADING|TRAILING] ...)`: SQL `btrim`, `ltrim`, `rtrim`
//!   (`btrim` with no direction) over `trim_list`: `a FROM list` is
//!   `(list..., a)`, `FROM list` and `list` are `(list...)`;
//! - `OVERLAY(func_arg_list_opt)` and `SUBSTRING(func_arg_list_opt)`, the
//!   plain call: the unqualified name, `COERCE_EXPLICIT_CALL`, positional
//!   and named (`param_name => a_expr`) arguments, `()` allowed. The token
//!   after the first argument decides: `PLACING`, `FROM`, `FOR` or
//!   `SIMILAR` (with no `TO`, [`Parser::parse_substr_expr`]) the SQL form,
//!   `,` or `)` the call.
//!
//! **What may follow.** Each is a `func_expr` with no indirection: `.`,
//! `[` and `(` after it are the oracle's syntax error (`extract(year from
//! a)[1]`, `trim(a).b`); `OVER` and `FILTER` after it too (only a
//! `func_application` takes them), which what follows a target or an
//! operand decides. `::` casts it, and an operator, a BETWEEN lower bound
//! (a `b_expr`) included, takes it.
//!
//! **Depth, height and stack.** The `(` of a form opens one nesting level
//! ([`Parser::enter`]), closed at its `)`, and so does the `(` of TREAT's
//! type modifiers. Heights: the `FuncCall` is one higher than its tallest
//! child; an argument's height is its `a_expr`'s, a `NamedArgExpr` one
//! higher, the `FOR`-only cast one higher than its operand, a constant or
//! a `ParamRef` 0 (`substring()` is a leaf). TREAT's dropped type adds
//! nothing. Past `max_depth` RecursionLimit at the form's `(`. One level
//! is this module's loop frame ([`Parser::parse_sql_syntax_func`]) and one
//! [`Parser::parse_expr`] (or [`Parser::parse_b_expr`],
//! [`Parser::parse_substr_expr`]), with the state on the heap and the
//! nodes built in frames off the recursion, as a CASE level is
//! (parser/special.rs). Measured (debug, aarch64, 256 KiB, depth bound
//! lifted, `tests::deepest_sqlfunc_nesting_on_a_small_stack`): 736 bytes a
//! level for each form nested in an `a_expr` or `b_expr` argument (356
//! levels: OVERLAY, POSITION's both operands, EXTRACT, NORMALIZE, TREAT,
//! SIMILAR, the plain and the named call), 742 for SUBSTRING's FROM and
//! TRIM (353), 759 for SUBSTRING's FOR-only cast (345; two nodes a level),
//! parentheses 695 (377): under 1000, so each form opens one level (D-c),
//! and `max_depth` levels of each fit (the tests at the end).
//!
//! **The b_expr and SIMILAR readers** are parser/operators.rs's loop with
//! another start: POSITION's operands with the BETWEEN lower bound's
//! `b_expr` rules ([`Parser::parse_b_expr`]), ending at any token no
//! `b_expr` operator takes, and SUBSTRING's first `a_expr` ending before a
//! `SIMILAR` with no `TO` when nothing is pending
//! ([`Parser::parse_substr_expr`]).

use super::expr::{ends_expression, starts_no_expression};
use super::names::is_type_function_name;
use super::{internal, is_keyword, offset_i32, sconst_value, Parser, SELECT_CLAUSES};
use crate::error::{Error, Result};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    a_const, node, AConst, CoercionForm, FuncCall, Integer, Node, ParamRef, String as PgString,
    Token as PgToken, TypeCast, TypeName,
};

/// A SQL-syntax function of `func_expr_common_subexpr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Extract,
    Normalize,
    Overlay,
    Position,
    Substring,
    Treat,
    Trim,
}

impl Form {
    fn of(id: PgToken) -> Option<Self> {
        Some(match id {
            PgToken::Extract => Form::Extract,
            PgToken::Normalize => Form::Normalize,
            PgToken::Overlay => Form::Overlay,
            PgToken::Position => Form::Position,
            PgToken::Substring => Form::Substring,
            PgToken::Treat => Form::Treat,
            PgToken::Trim => Form::Trim,
            _ => return None,
        })
    }

    /// The name of the function the SQL form calls (TRIM's with no
    /// direction).
    fn name(self) -> &'static str {
        match self {
            Form::Extract => "extract",
            Form::Normalize => "normalize",
            Form::Overlay => "overlay",
            Form::Position => "position",
            Form::Substring => "substring",
            Form::Treat => "treat",
            Form::Trim => "btrim",
        }
    }
}

/// An expression of a form: what it is, so where it goes and what may
/// follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    /// SUBSTRING's or OVERLAY's first `a_expr`: the token after it picks the
    /// alternative.
    First,
    /// An argument of the plain call after a `,` (or a named first one).
    Arg,
    /// SUBSTRING's `a_expr` after `FROM`, after `FOR`.
    From,
    For,
    /// SUBSTRING's `a_expr` after `SIMILAR`, after `ESCAPE`.
    Similar,
    Escape,
    /// OVERLAY's `a_expr` after `PLACING`, then after its `FROM` and `FOR`.
    Placing,
    PlacingFrom,
    PlacingFor,
    /// POSITION's `b_expr` before `IN`, after it.
    Needle,
    Haystack,
    /// EXTRACT's `a_expr` after `FROM`.
    Source,
    /// NORMALIZE's `a_expr`.
    Normalize,
    /// TREAT's `a_expr`, and a type modifier of its type.
    Treat,
    Typmod,
    /// TRIM's first `a_expr` (no `FROM` before it), and an `expr_list`
    /// element after it or after `FROM`.
    TrimFirst,
    TrimList,
}

/// Which expression reader an item takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// [`Parser::parse_expr`].
    AExpr,
    /// [`Parser::parse_b_expr`]: POSITION's operands.
    BExpr,
    /// [`Parser::parse_substr_expr`]: SUBSTRING's first `a_expr`.
    Substr,
}

/// Where [`Parser::read_sqlfunc`] is: before the next token to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Right after the form's `(`.
    Open,
    /// Right after an item of this kind.
    After(Item),
    /// After TREAT's whole type: `)`.
    Typed,
}

/// The form [`Parser::parse_sql_syntax_func`] is reading. On the heap: the
/// frame that holds it is on the recursion.
struct SqlFunc {
    form: Form,
    /// The byte offset of the keyword: the node's location.
    at: usize,
    /// The `(` token: where its RecursionLimit is.
    open: usize,
    phase: Phase,
    /// The item the caller parses next ([`Parser::sqlfunc_step`]).
    item: Item,
    /// The `param_name` token of the next argument of the plain call.
    name_at: Option<usize>,
    /// The plain call (`COERCE_EXPLICIT_CALL`, the unqualified name).
    plain: bool,
    /// The name of the function called (TRIM's direction, TREAT's type).
    func: String,
    args: Vec<Node>,
    /// SUBSTRING's `FROM` and `FOR` operands.
    from: Option<Node>,
    to: Option<Node>,
    /// The height of SUBSTRING's `FOR` operand.
    to_height: usize,
    /// TRIM's `a_expr` before `FROM` (`trim_list: a_expr FROM expr_list`).
    trailing: Option<Node>,
    /// TREAT's type while its modifiers are read.
    type_name: Option<Box<TypeName>>,
    /// The height of the tallest child, if there is one.
    tallest: Option<usize>,
    /// The `)` was read.
    done: bool,
    /// The error that ended the form, if any.
    error: Option<Error>,
}

impl SqlFunc {
    fn read(&self) -> Read {
        match (self.item, self.form) {
            (Item::Needle | Item::Haystack, _) => Read::BExpr,
            (Item::First, Form::Substring) => Read::Substr,
            _ => Read::AExpr,
        }
    }

    fn grow(&mut self, height: usize) {
        self.tallest = Some(self.tallest.map_or(height, |t| t.max(height)));
    }
}

/// The operator keywords that are `BARE_LABEL`s, which the expression
/// reader leaves where a target's label may be ([`Parser::label_error`]).
const LABEL_OPERATORS: [PgToken; 7] = [
    PgToken::And,
    PgToken::Or,
    PgToken::Is,
    PgToken::Like,
    PgToken::Ilike,
    PgToken::Similar,
    PgToken::Between,
];

/// A `String` node.
fn string(sval: &str) -> Node {
    Node {
        node: Some(node::Node::String(PgString {
            sval: sval.to_owned(),
        })),
    }
}

/// `makeStringConst(sval, location)`.
fn string_const(sval: String, location: i32) -> Node {
    Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Sval(PgString { sval })),
        })),
    }
}

/// SUBSTRING's `a_expr FOR a_expr` arguments: `makeIntConst(1, -1)` and
/// `makeTypeCast(arg, SystemTypeName("int4"), -1)`.
#[inline(never)]
fn for_only(arg: Node) -> [Node; 2] {
    let one = Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location: -1,
            val: Some(a_const::Val::Ival(Integer { ival: 1 })),
        })),
    };
    let cast = Node {
        node: Some(node::Node::TypeCast(Box::new(TypeCast {
            arg: Some(Box::new(arg)),
            type_name: Some(TypeName {
                names: vec![string("pg_catalog"), string("int4")],
                typemod: -1,
                location: -1,
                ..TypeName::default()
            }),
            location: -1,
        }))),
    };
    [one, cast]
}

/// The node of the whole form `f`, as gram.y's action makes it. Never
/// inlined: a `Node` is 584 bytes, and this frame is never on the
/// recursion.
#[inline(never)]
fn sqlfunc_node(f: &mut SqlFunc) -> Result<Box<Node>> {
    let location = offset_i32(f.at)?;
    let mut args = std::mem::take(&mut f.args);
    match f.form {
        Form::Position => args.reverse(),
        Form::Trim => args.extend(f.trailing.take()),
        Form::Substring => match (f.from.take(), f.to.take()) {
            (Some(from), to) => {
                args.push(from);
                args.extend(to);
            }
            (None, Some(to)) => args.extend(for_only(to)),
            (None, None) => {}
        },
        _ => {}
    }
    let (funcname, funcformat) = if f.plain {
        (
            vec![string(f.form.name())],
            CoercionForm::CoerceExplicitCall,
        )
    } else if f.form == Form::Treat {
        (
            vec![string("pg_catalog"), string(&f.func)],
            CoercionForm::CoerceExplicitCall,
        )
    } else {
        (
            vec![string("pg_catalog"), string(&f.func)],
            CoercionForm::CoerceSqlSyntax,
        )
    };
    Ok(Box::new(Node {
        node: Some(node::Node::FuncCall(Box::new(FuncCall {
            funcname,
            args,
            funcformat: funcformat.into(),
            location,
            ..FuncCall::default()
        }))),
    }))
}

impl Parser<'_> {
    /// The SQL-syntax function at the cursor: `EXTRACT`, `NORMALIZE`,
    /// `OVERLAY`, `POSITION`, `SUBSTRING`, `TREAT` or `TRIM`, before `(`,
    /// then zero or more `:: Typename`. The node is [`sqlfunc_node`]'s (see
    /// the module docs).
    ///
    /// **Errors** (the oracle, each a syntax error at the token): where a
    /// keyword, an `extract_arg`, a `unicode_normal_form`, `,` or `)` of
    /// the form is expected, any other token (`extract(a)` and
    /// `trim(both)` at the `)`, `extract(name from a)` at `name`,
    /// `normalize(a, xyz)` at `xyz`); where an expression is expected, a
    /// token that starts none ([`starts_no_expression`], and `ALL`,
    /// `DISTINCT`, `VARIADIC`, `ORDER`: `substring(variadic a)`); after an
    /// expression what [`Parser::sqlfunc_arg_error`] names.
    ///
    /// **Depth and stack.** See the module docs: one level is this frame
    /// and one expression reader; the work is in [`Parser::open_sqlfunc`],
    /// [`Parser::sqlfunc_step`], [`Parser::push_sqlfunc_item`] and
    /// [`Parser::finish_sqlfunc`], which are never on the recursion.
    #[inline(never)]
    pub(super) fn parse_sql_syntax_func(&mut self) -> Result<Box<Node>> {
        let mut f = self.open_sqlfunc();
        while self.sqlfunc_step(&mut f) {
            let item = match f.read() {
                Read::AExpr => self.parse_expr(),
                Read::BExpr => self.parse_b_expr(),
                Read::Substr => self.parse_substr_expr(),
            };
            self.push_sqlfunc_item(&mut f, item);
        }
        self.finish_sqlfunc(&mut f)
    }

    /// The form's keyword at the cursor: move past it and its `(` (which
    /// parser/expr.rs routes here only before), open the level, and make
    /// the state.
    #[inline(never)]
    fn open_sqlfunc(&mut self) -> Box<SqlFunc> {
        let mut f = Box::new(SqlFunc {
            form: Form::Extract,
            at: self.sql.len(),
            open: self.sql.len(),
            phase: Phase::Open,
            item: Item::First,
            name_at: None,
            plain: false,
            func: String::new(),
            args: Vec::new(),
            from: None,
            to: None,
            to_height: 0,
            trailing: None,
            type_name: None,
            tallest: None,
            done: false,
            error: None,
        });
        if let Err(e) = self.open_sqlfunc_form(&mut f) {
            f.error = Some(e);
        }
        f
    }

    /// [`Parser::open_sqlfunc`], with `?`.
    fn open_sqlfunc_form(&mut self, f: &mut SqlFunc) -> Result<()> {
        let keyword = self.peek();
        let form = match keyword.map(|t| &t.kind) {
            Some(&TokenKind::Keyword { token: id, .. }) => Form::of(id),
            _ => None,
        };
        let (Some(keyword), Some(form)) = (keyword, form) else {
            return Err(internal(
                self.sql.len(),
                "no SQL-syntax function at the cursor",
            ));
        };
        f.form = form;
        f.func = form.name().to_owned();
        f.at = keyword.span.start;
        self.bump();
        let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) else {
            return Err(internal(f.at, "SQL-syntax function without '('"));
        };
        f.open = open.span.start;
        self.enter(open)?;
        self.bump();
        Ok(())
    }

    /// Whether [`Parser::parse_sql_syntax_func`] parses the next item:
    /// false once the `)` was read or an error waits.
    #[inline(never)]
    fn sqlfunc_step(&mut self, f: &mut SqlFunc) -> bool {
        if f.done || f.error.is_some() {
            return false;
        }
        match self.read_sqlfunc(f) {
            Ok(more) => more,
            Err(e) => {
                f.error = Some(e);
                false
            }
        }
    }

    /// Read on from [`SqlFunc::phase`] up to the next item (`true`: the
    /// caller parses it, [`SqlFunc::item`]) or through the form's `)`
    /// (`false`).
    fn read_sqlfunc(&mut self, f: &mut SqlFunc) -> Result<bool> {
        let next = self.peek();
        let at = |id: PgToken| next.is_some_and(|t| is_keyword(t, id));
        let comma = next.is_some_and(|t| t.kind == TokenKind::Comma);
        match f.phase {
            Phase::Open => match f.form {
                Form::Extract => {
                    let arg = self.extract_arg()?;
                    f.args.push(arg);
                    f.grow(0);
                    self.expect_sqlfunc_keyword(PgToken::From)?;
                    self.sqlfunc_item(f, Item::Source)
                }
                Form::Normalize => self.sqlfunc_item(f, Item::Normalize),
                Form::Position => self.sqlfunc_item(f, Item::Needle),
                Form::Treat => self.sqlfunc_item(f, Item::Treat),
                Form::Overlay | Form::Substring => {
                    if self.close_sqlfunc(f) {
                        f.plain = true;
                        return Ok(false);
                    }
                    if self.take_call_param_name(f) {
                        f.plain = true;
                        return self.sqlfunc_item(f, Item::Arg);
                    }
                    self.sqlfunc_item(f, Item::First)
                }
                Form::Trim => {
                    let func = if at(PgToken::Both) {
                        Some("btrim")
                    } else if at(PgToken::Leading) {
                        Some("ltrim")
                    } else if at(PgToken::Trailing) {
                        Some("rtrim")
                    } else {
                        None
                    };
                    if let Some(func) = func {
                        func.clone_into(&mut f.func);
                        self.bump();
                    }
                    if self.peek().is_some_and(|t| is_keyword(t, PgToken::From)) {
                        self.bump();
                        return self.sqlfunc_item(f, Item::TrimList);
                    }
                    self.sqlfunc_item(f, Item::TrimFirst)
                }
            },
            Phase::After(Item::First) => {
                let item = match f.form {
                    Form::Overlay if at(PgToken::Placing) => Some(Item::Placing),
                    Form::Substring if at(PgToken::From) => Some(Item::From),
                    Form::Substring if at(PgToken::For) => Some(Item::For),
                    // Only a SIMILAR with no TO ends the first a_expr
                    // (parser/operators.rs, `substr_similar`).
                    Form::Substring if at(PgToken::Similar) => Some(Item::Similar),
                    _ => None,
                };
                if let Some(item) = item {
                    self.bump();
                    return self.sqlfunc_item(f, item);
                }
                f.plain = true;
                self.call_arg_end(f)
            }
            Phase::After(Item::Arg) => self.call_arg_end(f),
            Phase::After(Item::From) if f.to.is_none() && at(PgToken::For) => {
                self.bump();
                self.sqlfunc_item(f, Item::For)
            }
            Phase::After(Item::For) if f.from.is_none() && at(PgToken::From) => {
                self.bump();
                self.sqlfunc_item(f, Item::From)
            }
            Phase::After(Item::Similar) => {
                if !at(PgToken::Escape) {
                    return Err(self.sqlfunc_arg_error(next));
                }
                self.bump();
                self.sqlfunc_item(f, Item::Escape)
            }
            Phase::After(Item::Placing) => {
                if !at(PgToken::From) {
                    return Err(self.sqlfunc_arg_error(next));
                }
                self.bump();
                self.sqlfunc_item(f, Item::PlacingFrom)
            }
            Phase::After(Item::PlacingFrom) if at(PgToken::For) => {
                self.bump();
                self.sqlfunc_item(f, Item::PlacingFor)
            }
            Phase::After(Item::Needle) => {
                // The b_expr ended at a token no b_expr operator takes
                // (parser/operators.rs, `parse_b_expr`): only IN may come.
                if !at(PgToken::InP) {
                    return Err(self.b_expr_error(next));
                }
                self.bump();
                self.sqlfunc_item(f, Item::Haystack)
            }
            Phase::After(Item::Haystack) => {
                if self.close_sqlfunc(f) {
                    return Ok(false);
                }
                Err(self.b_expr_error(next))
            }
            Phase::After(Item::Normalize) if comma => {
                self.bump();
                let token = self.peek();
                let form = match token.map(|t| &t.kind) {
                    Some(TokenKind::Keyword { token: id, .. }) => match id {
                        PgToken::Nfc => Some("NFC"),
                        PgToken::Nfd => Some("NFD"),
                        PgToken::Nfkc => Some("NFKC"),
                        PgToken::Nfkd => Some("NFKD"),
                        _ => None,
                    },
                    _ => None,
                };
                let (Some(token), Some(form)) = (token, form) else {
                    return Err(self.syntax(token));
                };
                f.args
                    .push(string_const(form.to_owned(), offset_i32(token.span.start)?));
                self.bump();
                f.phase = Phase::Typed;
                self.read_sqlfunc(f)
            }
            Phase::After(Item::Treat) => {
                if !at(PgToken::As) {
                    return Err(self.sqlfunc_arg_error(next));
                }
                self.bump();
                let (type_name, modifiers) = self.parse_type_name()?;
                match self.peek() {
                    Some(open) if modifiers && open.kind == TokenKind::LParen => {
                        self.enter(open)?;
                        self.bump();
                        f.type_name = Some(type_name);
                        self.sqlfunc_item(f, Item::Typmod)
                    }
                    _ => self.finish_treat_type(f, &type_name),
                }
            }
            Phase::After(Item::Typmod) => match next {
                Some(t) if t.kind == TokenKind::Comma => {
                    self.bump();
                    self.sqlfunc_item(f, Item::Typmod)
                }
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    self.leave();
                    let Some(type_name) = f.type_name.take() else {
                        return Err(internal(t.span.start, "a type modifier lost its type"));
                    };
                    self.finish_treat_type(f, &type_name)
                }
                // A type's modifiers are an `expr_list`: no `ORDER BY`.
                Some(t) if is_keyword(t, PgToken::Order) => Err(self.syntax(Some(t))),
                t => Err(self.after_type_modifier(t, false)),
            },
            Phase::Typed => {
                if self.close_sqlfunc(f) {
                    return Ok(false);
                }
                Err(self.syntax(next))
            }
            Phase::After(Item::TrimFirst) if at(PgToken::From) => {
                // `trim_list: a_expr FROM expr_list`: the a_expr goes last.
                f.trailing = f.args.pop();
                self.bump();
                self.sqlfunc_item(f, Item::TrimList)
            }
            Phase::After(Item::TrimFirst | Item::TrimList) if comma => {
                self.bump();
                self.sqlfunc_item(f, Item::TrimList)
            }
            // The last item of a form: its `)`.
            Phase::After(_) => {
                if self.close_sqlfunc(f) {
                    return Ok(false);
                }
                Err(self.sqlfunc_arg_error(next))
            }
        }
    }

    /// EXTRACT's `extract_arg` (or patch 01's `PARAM`) at the cursor, past
    /// it: IDENT, `YEAR` ... `SECOND` and a `Sconst` are a string constant
    /// at the token (the name's value, the keyword's, the string's), `$n` a
    /// `ParamRef`; any other token is a syntax error at it (the oracle:
    /// `extract(name from a)`, `extract(1 from a)`, `extract(b'1' from a)`).
    fn extract_arg(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let value = match token.kind {
            TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent => {
                self.name_value(token)?
            }
            TokenKind::Keyword {
                token:
                    PgToken::YearP
                    | PgToken::MonthP
                    | PgToken::DayP
                    | PgToken::HourP
                    | PgToken::MinuteP
                    | PgToken::SecondP,
                ..
            } => self.name_value(token)?,
            TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::DollarQuotedString => sconst_value(self.sql, token)?,
            TokenKind::UnicodeStringLiteral => self.unicode_value(token)?,
            TokenKind::Param(number) => {
                self.bump();
                return Ok(Node {
                    node: Some(node::Node::ParamRef(ParamRef { number, location })),
                });
            }
            _ => return Err(self.syntax(Some(token))),
        };
        self.bump();
        Ok(string_const(value, location))
    }

    /// TREAT's type `type_name`, whose modifiers (if any) are read: its
    /// array bounds, then the form's `)` ([`Phase::Typed`]). The call is
    /// named after the type's last name (`strVal(llast($5->names))`).
    fn finish_treat_type(&mut self, f: &mut SqlFunc, type_name: &TypeName) -> Result<bool> {
        self.parse_array_bounds()?;
        let last = type_name.names.last().and_then(|n| match &n.node {
            Some(node::Node::String(s)) => Some(s.sval.clone()),
            _ => None,
        });
        let Some(last) = last else {
            return Err(internal(f.at, "a type with no name"));
        };
        f.func = last;
        f.phase = Phase::Typed;
        self.read_sqlfunc(f)
    }

    /// After an argument of the plain call: `,` and the next one (named if
    /// a `param_name =>` starts it), or the `)`; else the error.
    fn call_arg_end(&mut self, f: &mut SqlFunc) -> Result<bool> {
        if self.close_sqlfunc(f) {
            return Ok(false);
        }
        let next = self.peek();
        if !next.is_some_and(|t| t.kind == TokenKind::Comma) {
            return Err(self.sqlfunc_arg_error(next));
        }
        self.bump();
        self.take_call_param_name(f);
        self.sqlfunc_item(f, Item::Arg)
    }

    /// `param_name =>` or `param_name :=` at the cursor (`func_arg_expr`,
    /// the plain call's): move past both and keep the name's token index.
    fn take_call_param_name(&mut self, f: &mut SqlFunc) -> bool {
        let (Some(name), Some(arrow)) = (self.peek(), self.tokens.get(self.pos + 1)) else {
            return false;
        };
        if !is_type_function_name(&name.kind)
            || !matches!(arrow.kind, TokenKind::ColonEq | TokenKind::EqualsGt)
        {
            return false;
        }
        f.name_at = Some(self.pos);
        self.pos += 2;
        true
    }

    /// The next item is `item`: a syntax error at a token that starts no
    /// expression, else `true` (the caller parses it).
    fn sqlfunc_item(&mut self, f: &mut SqlFunc, item: Item) -> Result<bool> {
        let next = self.peek();
        if starts_no_expression(next) {
            return Err(self.syntax(next));
        }
        self.expect_expression_start()?;
        f.item = item;
        Ok(true)
    }

    /// The keyword `id` at the cursor, past it; else a syntax error at the
    /// token.
    fn expect_sqlfunc_keyword(&mut self, id: PgToken) -> Result<()> {
        match self.peek() {
            Some(t) if is_keyword(t, id) => {
                self.bump();
                Ok(())
            }
            t => Err(self.syntax(t)),
        }
    }

    /// The form's `)` if it is at the cursor: past it, the level closed,
    /// and `true`.
    fn close_sqlfunc(&mut self, f: &mut SqlFunc) -> bool {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            return false;
        }
        self.bump();
        self.leave();
        f.done = true;
        true
    }

    /// The error at `token`, after an `a_expr` of a form, where nothing the
    /// form takes is. The `a_expr`'s reader ended there, so no operator
    /// built continues it, and every form keyword the grammar has there was
    /// taken. A syntax error at the token (the oracle): the end; `,`, `)`,
    /// `;`, `]`, `.`, `=>` and `:=` (`overlay(a placing b)`, `trim(a =>
    /// 1)`); what [`ends_expression`] names (`trim(a b)`); a keyword
    /// (`substring(a, b from c)`, `overlay(a placing b for c)`, `trim(a
    /// escape b)`): every keyword that may continue an `a_expr` is read by
    /// it (an operator, `IS`, `LIKE`, `ESCAPE` after a pattern, ...); and
    /// `(`, which no `a_expr` takes, unless a keyword is before it: a
    /// keyword that starts no form here (`null(k)`, `between(k)`) reads as
    /// the column it is and leaves its `(` here, which is Unsupported
    /// (fail-closed; the oracle rejects most of them). Anything else may go on with the `a_expr` in
    /// grammar not built: Unsupported.
    #[cold]
    #[inline(never)]
    fn sqlfunc_arg_error(&self, token: Option<&Token>) -> Error {
        let Some(t) = token else {
            return self.syntax(None);
        };
        if let Some(e) = self.label_error(t, LABEL_OPERATORS.as_slice()) {
            return e;
        }
        let before = self.pos.checked_sub(1).and_then(|i| self.tokens.get(i));
        let after_keyword = before.is_some_and(|b| matches!(b.kind, TokenKind::Keyword { .. }));
        let syntax = matches!(
            t.kind,
            TokenKind::Comma
                | TokenKind::RParen
                | TokenKind::Semicolon
                | TokenKind::RBracket
                | TokenKind::Dot
                | TokenKind::EqualsGt
                | TokenKind::ColonEq
                | TokenKind::Keyword { .. }
        ) || ends_expression(t)
            || (t.kind == TokenKind::LParen && !after_keyword);
        if syntax {
            self.syntax(Some(t))
        } else {
            self.unsupported(t, "token in a SQL-syntax function")
        }
    }

    /// The error at `token`, after a POSITION `b_expr`, where no `IN` (or
    /// `)`) is: a syntax error at it, as at any token no `b_expr` operator
    /// takes (`position(a and b in c)`, `position(a in b in c)`); after an
    /// `IS` that ended it as a label, at the token after it
    /// ([`Parser::label_error`]: `position(a is, b)`).
    #[cold]
    #[inline(never)]
    fn b_expr_error(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t) => self
                .label_error(t, &[PgToken::Is])
                .unwrap_or_else(|| self.syntax(Some(t))),
            None => self.syntax(None),
        }
    }

    /// The error after an operator keyword `token` (one of `keywords`)
    /// that the expression reader left as a target's bare label: its rule
    /// (parser/operators.rs, `label_follows`) ends the expression at the
    /// keyword when the token after it is the end, `;`, `,` or a clause
    /// keyword. In a form no label is, so the keyword is the operator, and
    /// the oracle's syntax error is at that next token, which starts no
    /// operand (`substring(a and, b)` at the `,`, `substring(a is from b)`
    /// at FROM).
    fn label_error(&self, token: &Token, keywords: &[PgToken]) -> Option<Error> {
        if !keywords.iter().any(|&id| is_keyword(token, id)) {
            return None;
        }
        let after = self.tokens.get(self.pos + 1);
        let ends = after.is_none_or(|t| {
            matches!(t.kind, TokenKind::Semicolon | TokenKind::Comma)
                || matches!(t.kind, TokenKind::Keyword { token: id, .. } if SELECT_CLAUSES.contains(&id))
        });
        ends.then(|| self.syntax(after))
    }

    /// Add the item the reader returned (its height is [`Parser::height`])
    /// where it goes, or keep the error.
    #[inline(never)]
    fn push_sqlfunc_item(&mut self, f: &mut SqlFunc, item: Result<Box<Node>>) {
        let item = match item {
            Ok(item) => item,
            Err(e) => {
                f.error = Some(e);
                return;
            }
        };
        let mut height = self.height;
        match f.item {
            Item::Arg => match f.name_at.take() {
                Some(name_at) => match self.named_arg(name_at, item) {
                    Ok(named) => {
                        f.args.push(*named);
                        height += 1;
                    }
                    Err(e) => {
                        f.error = Some(e);
                        return;
                    }
                },
                None => f.args.push(*item),
            },
            Item::From => f.from = Some(*item),
            Item::For => {
                f.to = Some(*item);
                f.to_height = height;
            }
            Item::Typmod => match f.type_name.as_mut() {
                // Read for its errors and its depth; the call drops it.
                Some(type_name) => {
                    type_name.typmods.push(*item);
                    f.phase = Phase::After(Item::Typmod);
                    return;
                }
                None => {
                    f.error = Some(internal(f.at, "a type modifier with no type"));
                    return;
                }
            },
            _ => f.args.push(*item),
        }
        f.grow(height);
        f.phase = Phase::After(f.item);
    }

    /// The whole form once its `)` was read, or the error that ended it:
    /// the node, one higher than its tallest child, and what follows it
    /// ([`Parser::after_sqlfunc`]).
    #[inline(never)]
    fn finish_sqlfunc(&mut self, f: &mut SqlFunc) -> Result<Box<Node>> {
        if let Some(e) = f.error.take() {
            return Err(e);
        }
        // `substring(a FOR b)`: the cast over `b` is one higher.
        if f.form == Form::Substring && f.from.is_none() && f.to.is_some() {
            f.grow(f.to_height + 1);
        }
        let height = f.tallest.map_or(0, |t| t + 1);
        if height > self.max_depth {
            return Err(Error::RecursionLimit {
                limit: self.max_depth,
                offset: f.open,
            });
        }
        let node = sqlfunc_node(f)?;
        self.height = height;
        self.after_sqlfunc(node)
    }

    /// After a whole form (`node`, its height in [`Parser::height`]): `.`,
    /// `[` and `(` are the oracle's syntax error at them (no indirection,
    /// and no `a_expr` takes `(` there); then the `::` casts
    /// ([`Parser::parse_typecasts`]).
    fn after_sqlfunc(&mut self, node: Box<Node>) -> Result<Box<Node>> {
        if let Some(next) = self.peek() {
            if matches!(
                next.kind,
                TokenKind::Dot | TokenKind::LBracket | TokenKind::LParen
            ) {
                return Err(self.syntax(Some(next)));
            }
        }
        self.parse_typecasts(node)
    }
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::parser::{parse, parse_with_options, ParserOptions};
    use crate::protobuf::{a_const, node, Node};

    /// A compact text of `node`: a call `name(args) format@at` (`sql` for
    /// `COERCE_SQL_SYNTAX`, `call` for `COERCE_EXPLICIT_CALL`), a cast
    /// `arg::type@at`, a named argument `name=>arg@at`, an `A_Expr`
    /// `(l op r)@at`, a column `name@at`, `$n@at`, a constant its value
    /// `@at`.
    fn shape(node: &Node) -> String {
        let list = |nodes: &[Node]| nodes.iter().map(shape).collect::<Vec<_>>().join(", ");
        let opt = |n: &Option<Box<Node>>| n.as_deref().map_or("-".to_owned(), shape);
        match &node.node {
            Some(node::Node::FuncCall(f)) => format!(
                "{}({}) {}@{}",
                f.funcname.iter().map(shape).collect::<Vec<_>>().join("."),
                list(&f.args),
                match f.funcformat() {
                    crate::protobuf::CoercionForm::CoerceSqlSyntax => "sql",
                    crate::protobuf::CoercionForm::CoerceExplicitCall => "call",
                    _ => "other",
                },
                f.location
            ),
            Some(node::Node::TypeCast(c)) => {
                let t = c.type_name.as_ref().expect("a type");
                let names: Vec<String> = t.names.iter().map(shape).collect();
                format!(
                    "{}::{}({})@{}@{}",
                    opt(&c.arg),
                    names.join("."),
                    t.typemod,
                    t.location,
                    c.location
                )
            }
            Some(node::Node::NamedArgExpr(n)) => {
                format!("{}=>{}@{}", n.name, opt(&n.arg), n.location)
            }
            Some(node::Node::AExpr(e)) => format!(
                "({} {} {})@{}",
                opt(&e.lexpr),
                list(&e.name),
                opt(&e.rexpr),
                e.location
            ),
            Some(node::Node::ColumnRef(c)) => format!("{}@{}", list(&c.fields), c.location),
            Some(node::Node::ParamRef(p)) => format!("${}@{}", p.number, p.location),
            Some(node::Node::String(s)) => s.sval.clone(),
            Some(node::Node::AConst(c)) => {
                let val = match &c.val {
                    None => "null".to_owned(),
                    Some(a_const::Val::Ival(i)) => i.ival.to_string(),
                    Some(a_const::Val::Sval(s)) => format!("'{}'", s.sval),
                    Some(other) => format!("{other:?}"),
                };
                format!("{val}@{}", c.location)
            }
            Some(other) => format!("{other:?}"),
            None => "None".to_owned(),
        }
    }

    /// The first target's value.
    fn target(sql: &str) -> Node {
        let tree = parse(sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
        let stmt = tree.protobuf.stmts.into_iter().next().expect("a statement");
        let Some(node::Node::SelectStmt(select)) = stmt.stmt.and_then(|s| s.node) else {
            panic!("{sql}: no SELECT");
        };
        let Some(node::Node::ResTarget(target)) =
            select.target_list.into_iter().next().and_then(|t| t.node)
        else {
            panic!("{sql}: no target");
        };
        *target.val.expect("a value")
    }

    /// Each gram.y alternative, as the oracle dumps it (`dump-ast`,
    /// pg_query 6.1.1): the argument order of each action, the constants
    /// it adds, the name and the coercion form.
    #[test]
    fn sqlfunc_trees_match_the_oracle_dump() {
        let cases = [
            // EXTRACT, each extract_arg kind, and patch 01's PARAM.
            (
                "SELECT extract(year from a)",
                "pg_catalog.extract('year'@15, a@25) sql@7",
            ),
            (
                "SELECT extract(MONTH from a)",
                "pg_catalog.extract('month'@15, a@26) sql@7",
            ),
            (
                "SELECT extract(day from a)",
                "pg_catalog.extract('day'@15, a@24) sql@7",
            ),
            (
                "SELECT extract(hour from a)",
                "pg_catalog.extract('hour'@15, a@25) sql@7",
            ),
            (
                "SELECT extract(minute from a)",
                "pg_catalog.extract('minute'@15, a@27) sql@7",
            ),
            (
                "SELECT extract(second from a)",
                "pg_catalog.extract('second'@15, a@27) sql@7",
            ),
            (
                "SELECT extract(EPOCH from a)",
                "pg_catalog.extract('epoch'@15, a@26) sql@7",
            ),
            (
                "SELECT extract(\"EPoch\" from a)",
                "pg_catalog.extract('EPoch'@15, a@28) sql@7",
            ),
            (
                "SELECT extract(U&\"x\" from a)",
                "pg_catalog.extract('x'@15, a@26) sql@7",
            ),
            (
                "SELECT extract('x' from a)",
                "pg_catalog.extract('x'@15, a@24) sql@7",
            ),
            (
                "SELECT extract(E'x' from a)",
                "pg_catalog.extract('x'@15, a@25) sql@7",
            ),
            (
                "SELECT extract(U&'x' from a)",
                "pg_catalog.extract('x'@15, a@26) sql@7",
            ),
            (
                "SELECT extract($$x$$ from a)",
                "pg_catalog.extract('x'@15, a@26) sql@7",
            ),
            (
                "SELECT extract($1 from a)",
                "pg_catalog.extract($1@15, a@23) sql@7",
            ),
            // NORMALIZE.
            ("SELECT normalize(a)", "pg_catalog.normalize(a@17) sql@7"),
            (
                "SELECT normalize(a, nfc)",
                "pg_catalog.normalize(a@17, 'NFC'@20) sql@7",
            ),
            (
                "SELECT normalize(a, NFD)",
                "pg_catalog.normalize(a@17, 'NFD'@20) sql@7",
            ),
            (
                "SELECT normalize(a, nfkc)",
                "pg_catalog.normalize(a@17, 'NFKC'@20) sql@7",
            ),
            (
                "SELECT normalize(a, nfkd)",
                "pg_catalog.normalize(a@17, 'NFKD'@20) sql@7",
            ),
            // OVERLAY: overlay_list and the plain call.
            (
                "SELECT overlay(a placing b from c for d)",
                "pg_catalog.overlay(a@15, b@25, c@32, d@38) sql@7",
            ),
            (
                "SELECT overlay(a placing b from c)",
                "pg_catalog.overlay(a@15, b@25, c@32) sql@7",
            ),
            ("SELECT overlay(a, b)", "overlay(a@15, b@18) call@7"),
            ("SELECT overlay()", "overlay() call@7"),
            ("SELECT overlay(a)", "overlay(a@15) call@7"),
            (
                "SELECT overlay(a => b, c := d)",
                "overlay(a=>b@20@15, c=>d@28@23) call@7",
            ),
            // POSITION: the arguments reversed, each a b_expr.
            (
                "SELECT position(a in b)",
                "pg_catalog.position(b@21, a@16) sql@7",
            ),
            (
                "SELECT position(a + b in c || d)",
                "pg_catalog.position((c@25 || d@30)@27, (a@16 + b@20)@18) sql@7",
            ),
            // SUBSTRING: every substr_list alternative and the plain call.
            (
                "SELECT substring(a from b for c)",
                "pg_catalog.substring(a@17, b@24, c@30) sql@7",
            ),
            (
                "SELECT substring(a for b from c)",
                "pg_catalog.substring(a@17, c@30, b@23) sql@7",
            ),
            (
                "SELECT substring(a from b)",
                "pg_catalog.substring(a@17, b@24) sql@7",
            ),
            (
                "SELECT substring(a for b)",
                "pg_catalog.substring(a@17, 1@-1, b@23::pg_catalog.int4(-1)@-1@-1) sql@7",
            ),
            (
                "SELECT substring(a similar b escape c)",
                "pg_catalog.substring(a@17, b@27, c@36) sql@7",
            ),
            (
                "SELECT substring(a || b similar c escape d)",
                "pg_catalog.substring((a@17 || b@22)@19, c@32, d@41) sql@7",
            ),
            ("SELECT substring(a, b)", "substring(a@17, b@20) call@7"),
            ("SELECT substring()", "substring() call@7"),
            ("SELECT substring(a => b)", "substring(a=>b@22@17) call@7"),
            // TREAT: the call is named after the type's last name.
            ("SELECT treat(a as int)", "pg_catalog.int4(a@13) call@7"),
            ("SELECT treat(a as foo.bar)", "pg_catalog.bar(a@13) call@7"),
            (
                "SELECT treat(a as varchar(3)[])",
                "pg_catalog.varchar(a@13) call@7",
            ),
            (
                "SELECT treat(a as setof int)",
                "pg_catalog.int4(a@13) call@7",
            ),
            (
                "SELECT treat(a as double precision)",
                "pg_catalog.float8(a@13) call@7",
            ),
            (
                "SELECT treat(a as timestamp with time zone)",
                "pg_catalog.timestamptz(a@13) call@7",
            ),
            (
                "SELECT treat(a as \"char\")",
                "pg_catalog.char(a@13) call@7",
            ),
            (
                "SELECT treat(a as interval day)",
                "pg_catalog.interval(a@13) call@7",
            ),
            (
                "SELECT treat(a as bit varying(3))",
                "pg_catalog.varbit(a@13) call@7",
            ),
            (
                "SELECT treat(a as int array[3])",
                "pg_catalog.int4(a@13) call@7",
            ),
            // TRIM: each direction, each trim_list alternative.
            (
                "SELECT trim(both 'x' from a)",
                "pg_catalog.btrim(a@26, 'x'@17) sql@7",
            ),
            (
                "SELECT trim(leading 'x' from a, b)",
                "pg_catalog.ltrim(a@29, b@32, 'x'@20) sql@7",
            ),
            (
                "SELECT trim(trailing 'x' from a)",
                "pg_catalog.rtrim(a@30, 'x'@21) sql@7",
            ),
            ("SELECT trim(both from a)", "pg_catalog.btrim(a@22) sql@7"),
            ("SELECT trim(leading a)", "pg_catalog.ltrim(a@20) sql@7"),
            (
                "SELECT trim(trailing a, b)",
                "pg_catalog.rtrim(a@21, b@24) sql@7",
            ),
            (
                "SELECT trim(a from b, c)",
                "pg_catalog.btrim(b@19, c@22, a@12) sql@7",
            ),
            (
                "SELECT trim(from a, b)",
                "pg_catalog.btrim(a@17, b@20) sql@7",
            ),
            ("SELECT trim(a)", "pg_catalog.btrim(a@12) sql@7"),
            ("SELECT trim(a, b)", "pg_catalog.btrim(a@12, b@15) sql@7"),
        ];
        for (sql, want) in cases {
            assert_eq!(shape(&target(sql)), want, "{sql}");
        }
    }

    /// Each form is a `c_expr`: in a BETWEEN lower bound (a `b_expr`), under
    /// each kind of M2d form, and cast. POSITION's operands are `b_expr`s:
    /// what a lower bound takes, they take. The keywords alone stay
    /// columns.
    #[test]
    fn sqlfunc_forms_are_c_exprs() {
        for sql in [
            "SELECT a BETWEEN extract(year from b) AND c",
            "SELECT a BETWEEN normalize(b) AND c",
            "SELECT a BETWEEN overlay(b placing c from 1) AND d",
            "SELECT a BETWEEN position(b in c) AND d",
            "SELECT a BETWEEN - position(b in c) AND d",
            "SELECT a BETWEEN b + position(b in c) AND d",
            "SELECT a BETWEEN b IS DISTINCT FROM position(b in c) AND d",
            "SELECT a BETWEEN substring(b from c) AND d",
            "SELECT a BETWEEN substring() AND c",
            "SELECT a BETWEEN treat(b as int) AND c",
            "SELECT a BETWEEN trim(b) AND c",
            "SELECT position(a in b) + 1, - position(a in b), position(a in b) IS NULL",
            "SELECT position(a in b) LIKE c, position(a in b) IN (1), NOT position(a in b)",
            "SELECT position(a in b) AND c, a = ANY (position(b in c)), position(a in b) COLLATE \"C\"",
            "SELECT position(a in b)::int, extract(year from a)::text::int",
            "SELECT position(a is distinct from b in c), position(a is document in b)",
            "SELECT position((a in (b)) in c), position(a in (b)), position(- a in + b)",
            "SELECT position(a operator(pg_catalog.||) b in c)",
            "SELECT position(position(a in b) in position(c in d))",
            "SELECT substring(a similar b like c escape d escape e)",
            "SELECT substring(a similar b similar to c escape d escape e)",
            "SELECT substring(- a similar b escape c)",
            "SELECT substring(a similar to b, c)",
            "SELECT trim(a similar to b)",
        ] {
            assert!(parse(sql).is_ok(), "{sql}: {:?}", parse(sql));
        }
        for sql in [
            "SELECT extract",
            "SELECT trim",
            "SELECT substring.a",
            "SELECT trim.a",
            "SELECT position, overlay, treat, normalize",
        ] {
            assert!(
                matches!(target(sql).node, Some(node::Node::ColumnRef(_))),
                "{sql}"
            );
        }
    }

    /// Each rejection the oracle gives, at its token: `^` marks it in the
    /// SQL (and is cut out), `None` is the end of input.
    #[test]
    fn invalid_sqlfunc_is_a_syntax_error_at_the_oracle_token() {
        let cases: &[(&str, Option<&str>)] = &[
            ("SELECT extract(a^)", Some(")")),
            ("SELECT trim(both^)", Some(")")),
            ("SELECT position(a^)", Some(")")),
            ("SELECT overlay(a placing b^)", Some(")")),
            ("SELECT substring(a similar b^)", Some(")")),
            ("SELECT treat(a^)", Some(")")),
            ("SELECT normalize(a, ^xyz)", Some("xyz")),
            ("SELECT extract(^name from a)", Some("name")),
            ("SELECT extract(^zone from a)", Some("zone")),
            ("SELECT extract(year from a^, b)", Some(",")),
            ("SELECT extract(^1 from a)", Some("1")),
            ("SELECT extract(year^)", Some(")")),
            ("SELECT extract(year from^)", Some(")")),
            ("SELECT extract(^)", Some(")")),
            ("SELECT extract(year from a)^[1]", Some("[")),
            ("SELECT extract(year from a)^.b", Some(".")),
            ("SELECT extract(^b'1' from a)", Some("b'1'")),
            ("SELECT extract($1^[1] from a)", Some("[")),
            ("SELECT extract(year from a ^for b)", Some("for")),
            ("SELECT trim(^)", Some(")")),
            ("SELECT trim(a ^=> 1)", Some("=>")),
            ("SELECT trim(both from^)", Some(")")),
            ("SELECT trim(a from^)", Some(")")),
            ("SELECT trim(a,^)", Some(")")),
            ("SELECT trim(both ^both a)", Some("both")),
            ("SELECT trim(a from b ^from c)", Some("from")),
            ("SELECT trim(^variadic a)", Some("variadic")),
            ("SELECT trim(a ^order by b)", Some("order")),
            ("SELECT trim(a ^escape b)", Some("escape")),
            ("SELECT trim(a)^(1)", Some("(")),
            ("SELECT trim(leading^)", Some(")")),
            ("SELECT trim(trailing from^)", Some(")")),
            ("SELECT substring(a from b for c ^for d)", Some("for")),
            ("SELECT substring(a from b ^from c)", Some("from")),
            ("SELECT substring(a, b ^from c)", Some("from")),
            ("SELECT substring(^variadic a)", Some("variadic")),
            ("SELECT substring(a ^order by b)", Some("order")),
            ("SELECT substring(^distinct a)", Some("distinct")),
            ("SELECT substring(^all a)", Some("all")),
            ("SELECT substring(^*)", Some("*")),
            ("SELECT substring(a < b similar ^c escape d)", Some("c")),
            ("SELECT substring(a not similar ^b escape c)", Some("b")),
            (
                "SELECT substring(a similar to b ^similar c escape d)",
                Some("similar"),
            ),
            (
                "SELECT substring(a similar b similar to c escape d^)",
                Some(")"),
            ),
            ("SELECT substring(a similar b escape^)", Some(")")),
            ("SELECT substring(a => b ^from c)", Some("from")),
            ("SELECT overlay(a placing b ^for c)", Some("for")),
            (
                "SELECT overlay(a placing b from c for d ^for e)",
                Some("for"),
            ),
            ("SELECT overlay(a ^from b)", Some("from")),
            ("SELECT overlay(a placing b from c^,)", Some(",")),
            ("SELECT overlay(a => b ^placing c)", Some("placing")),
            ("SELECT position(^)", Some(")")),
            ("SELECT position(a^, b)", Some(",")),
            ("SELECT position(a in b ^in c)", Some("in")),
            ("SELECT position(^not a in b)", Some("not")),
            ("SELECT position(a ^and b in c)", Some("and")),
            ("SELECT position(a in b ^and c)", Some("and")),
            ("SELECT position(a is ^null in b)", Some("null")),
            ("SELECT position(a ^between b and c in d)", Some("between")),
            ("SELECT position(a ^like b in c)", Some("like")),
            ("SELECT position(a ^collate \"C\" in b)", Some("collate")),
            ("SELECT position(a in b ^collate \"C\")", Some("collate")),
            ("SELECT position(a in b is ^null)", Some("null")),
            ("SELECT position(^default in b)", Some("default")),
            ("SELECT position(a in ^default)", Some("default")),
            ("SELECT position(a = ^any(b) in c)", Some("any")),
            ("SELECT position(a operator ^in b)", Some("in")),
            ("SELECT position(a in b", None),
            ("SELECT normalize(a, ^'nfc')", Some("'nfc'")),
            ("SELECT normalize(a, nfc^, b)", Some(",")),
            ("SELECT normalize(^)", Some(")")),
            ("SELECT normalize(a,^)", Some(")")),
            ("SELECT normalize(a ^=> b)", Some("=>")),
            ("SELECT normalize(a, ^b)", Some("b")),
            ("SELECT treat(a as^)", Some(")")),
            ("SELECT treat(a as int^, b)", Some(",")),
            ("SELECT treat(a as int ^b)", Some("b")),
            ("SELECT treat(a as t(1 ^order by 2))", Some("order")),
            ("SELECT treat(a as t(^))", Some(")")),
            ("SELECT treat(a as setof ^setof int)", Some("setof")),
            ("SELECT substring(a from b)::", None),
            // An operator keyword before what ends a target is no label.
            ("SELECT position(a is^, b)", Some(",")),
            ("SELECT substring(a and^, b)", Some(",")),
            ("SELECT substring(a is ^from b)", Some("from")),
            ("SELECT overlay(a similar^, b)", Some(",")),
            ("SELECT trim(a, b like^, c)", Some(",")),
            ("SELECT substring(a similar^, b)", Some(",")),
        ];
        for &(marked, text) in cases {
            let at = marked.find('^').unwrap_or(marked.len());
            let sql = marked.replacen('^', "", 1);
            let error = match text {
                Some(text) => Error::Syntax {
                    message: format!("syntax error at or near \"{text}\""),
                    offset: at,
                },
                None => Error::Syntax {
                    message: "syntax error at end of input".into(),
                    offset: sql.len(),
                },
            };
            assert_eq!(parse(&sql).map(|_| ()), Err(error), "{sql}");
        }
    }

    /// `SELECT` and `levels` nesting levels of `shape` ([`SHAPES`]).
    fn nested(shape: &str, levels: usize) -> String {
        let nest = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
        };
        let body = match shape {
            "parens" => nest("(", "1", ")"),
            "substrings" => nest("substring(", "a", " from 1)"),
            "similars" => nest("substring(", "a", " similar 'x' escape '#')"),
            "substring-calls" => nest("substring(", "a", ", 1)"),
            "substring-fors" => nest("substring(a for ", "b", ")"),
            "named" => nest("substring(x => ", "a", ")"),
            "trims" => nest("trim(both ", "a", " from x)"),
            "trim-lists" => nest("trim(", "a", ")"),
            "overlays" => nest("overlay(", "a", " placing b from 1)"),
            "positions" => nest("position(", "a", " in b)"),
            "positions-in" => nest("position(a in ", "b", ")"),
            "extracts" => nest("extract(year from ", "a", ")"),
            "normalizes" => nest("normalize(", "a", ", nfc)"),
            "treats" => nest("treat(", "a", " as int)"),
            "treat-typmods" => nest("treat(a as t(", "1", "))"),
            other => panic!("shape {other:?}"),
        };
        format!("SELECT {body}")
    }

    /// The nesting shapes of the stack tests, each with what one level
    /// costs of `max_depth`: a level of `substring-fors` is two nodes (the
    /// call over the `FOR`-only cast), of `named` two (the call over a
    /// `NamedArgExpr`), of `treat-typmods` two nesting levels (the form's
    /// `(` and its type modifiers' `(`) and one node, the call (the type is
    /// dropped); any other one level and one node.
    const SHAPES: [(&str, usize); 15] = [
        ("parens", 1),
        ("substrings", 1),
        ("similars", 1),
        ("substring-calls", 1),
        ("substring-fors", 2),
        ("named", 2),
        ("trims", 1),
        ("trim-lists", 1),
        ("overlays", 1),
        ("positions", 1),
        ("positions-in", 1),
        ("extracts", 1),
        ("normalizes", 1),
        ("treats", 1),
        ("treat-typmods", 2),
    ];

    /// The bound in small: at `max_depth` 2 to 8 each shape parses at its
    /// bound and one more level is RecursionLimit.
    #[test]
    fn nested_sqlfunc_is_bounded_by_height_and_depth() {
        for max_depth in 2..=8 {
            let opts = ParserOptions { max_depth };
            for (shape, per_level) in SHAPES {
                let n = max_depth / per_level;
                let ok = nested(shape, n);
                assert!(
                    parse_with_options(&ok, opts).is_ok(),
                    "{shape} x{n} at {max_depth}: {:?}",
                    parse_with_options(&ok, opts)
                );
                let over = nested(shape, n + 1);
                assert!(
                    matches!(
                        parse_with_options(&over, opts),
                        Err(Error::RecursionLimit { limit, .. }) if limit == max_depth
                    ),
                    "{shape} x{} at {max_depth}: {:?}",
                    n + 1,
                    parse_with_options(&over, opts)
                );
            }
        }
        // The form's `(` is the level, and the height bound is at it.
        let limit =
            |sql: &str, max_depth| parse_with_options(sql, ParserOptions { max_depth }).map(|_| ());
        assert_eq!(
            limit("SELECT trim(a)", 0),
            Err(Error::RecursionLimit {
                limit: 0,
                offset: 11
            })
        );
        assert_eq!(limit("SELECT substring()", 1), Ok(()));
        assert_eq!(limit("SELECT extract(year from a)", 1), Ok(()));
        assert_eq!(
            limit("SELECT substring(a for b)", 1),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 16
            })
        );
        assert_eq!(limit("SELECT substring(a for b)", 2), Ok(()));
        assert_eq!(
            limit("SELECT overlay(a => b)", 1),
            Err(Error::RecursionLimit {
                limit: 1,
                offset: 14
            })
        );
        assert_eq!(limit("SELECT overlay(a => b)", 2), Ok(()));
        // TREAT's type adds no height: its modifiers are dropped.
        assert_eq!(limit("SELECT treat(a as t(1 + 1))", 2), Ok(()));
    }

    /// The thread stack of the depth tests (parser/mod.rs, typename.rs).
    const SMALL_STACK: usize = 256 * 1024;

    /// The variable that makes [`stack_probe_child`] parse one case.
    const STACK_CASE: &str = "PG_PARSER_SQLFUNC_STACK_CASE";

    /// Every shape at `max_depth` (256) and one past it, in tree nodes and
    /// levels ([`SHAPES`]), and at 10^5 levels, parses and drops on a
    /// [`SMALL_STACK`] debug thread: `Ok` at the bound, RecursionLimit past
    /// it, never a stack overflow (in a child process, so an overflow
    /// fails the test instead of aborting the run).
    #[test]
    fn deep_sqlfunc_fails_closed_on_a_small_stack() {
        let max = ParserOptions::default().max_depth;
        for (shape, per_level) in SHAPES {
            let n = max / per_level;
            for levels in [n, n + 1, 100_000] {
                let outcome = outcome_in_child(shape, levels, max)
                    .unwrap_or_else(|| panic!("{shape} x{levels}: the child overflowed its stack"));
                if levels == n {
                    assert_eq!(outcome, "Ok", "{shape} x{levels}");
                } else {
                    assert!(
                        outcome.starts_with("RecursionLimit { limit: 256,"),
                        "{shape} x{levels}: {outcome}"
                    );
                }
            }
        }
    }

    /// The child side of [`outcome_in_child`]: with [`STACK_CASE`] set to
    /// `"<shape> <levels> <max_depth>"`, parse that case and drop its
    /// result on a [`SMALL_STACK`] thread and print the outcome. Without it
    /// (a normal test run) it does nothing.
    #[test]
    fn stack_probe_child() {
        let Ok(case) = std::env::var(STACK_CASE) else {
            return;
        };
        let fields: Vec<&str> = case.split(' ').collect();
        let [shape, levels, max_depth] = fields.as_slice() else {
            panic!("case {case:?}");
        };
        let sql = nested(shape, levels.parse().expect("levels"));
        let max_depth: usize = max_depth.parse().expect("max_depth");
        let outcome = std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(
                move || match parse_with_options(&sql, ParserOptions { max_depth }) {
                    Ok(_) => "Ok".to_owned(),
                    Err(e) => format!("{e:?}"),
                },
            )
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked");
        println!("OUTCOME {outcome}");
    }

    /// Run one case in a child process (this test binary, running only
    /// [`stack_probe_child`]): `Some` outcome, or `None` if the child died,
    /// which is a stack overflow.
    fn outcome_in_child(shape: &str, levels: usize, max_depth: usize) -> Option<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "parser::sqlfunc::tests::stack_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STACK_CASE, format!("{shape} {levels} {max_depth}"))
            .output()
            .expect("run the child test");
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| line.split_once("OUTCOME ").map(|(_, o)| o.to_owned()))
    }

    /// The deepest nesting of each shape that parses and drops on a
    /// [`SMALL_STACK`] thread with the depth bound lifted, bisected, one
    /// child process per probe. A measurement, not a check: run it with
    /// `cargo test -p pg-parser --lib sqlfunc::tests::deepest -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; prints the deepest nesting per shape"]
    fn deepest_sqlfunc_nesting_on_a_small_stack() {
        for (shape, _) in SHAPES {
            let (mut ok, mut dead) = (1, 16_384);
            while dead - ok > 1 {
                let mid = (ok + dead) / 2;
                match outcome_in_child(shape, mid, usize::MAX).as_deref() {
                    Some("Ok") => ok = mid,
                    None => dead = mid,
                    Some(other) => panic!("{shape} x{mid}: {other}"),
                }
            }
            let bytes = SMALL_STACK / ok;
            println!("DEEPEST {shape} {ok} levels ({bytes} bytes a level at most)");
        }
    }
}
