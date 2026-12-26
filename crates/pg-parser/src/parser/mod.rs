//! PostgreSQL 17 SQL parser entry points.
//!
//! [`parse`] returns [`ParseResult`], whose `protobuf` field is the
//! `pg_query.proto` tree, as `pg_query::parse` returns it. The grammar is being rebuilt on these types one
//! slice at a time. Today (the seed grammar: M2a-8, M2a-9, M2b-13) it parses:
//!
//! - `SELECT [target [, target]*]`, where a target is `*` (a `ColumnRef`
//!   with one `A_Star`, M2c-9) or an expression with an optional
//!   `AS alias` (`ColLabel`: a name or any keyword) or bare `alias`
//!   (`BareColLabel`: a name or a `BARE_LABEL` keyword);
//! - an expression is one of:
//!   - a constant (an `AConst`): a number (`ival` if it fits `i32`, else
//!     `fval` with the source text), a string (`sval`: `'...'`, `E'...'`,
//!     `$$...$$`, or `U&'...'` with an optional `UESCAPE`), a bit string
//!     (`bsval`: `B'...'`, `X'...'`), `TRUE` or `FALSE` (`boolval`), or
//!     `NULL` (`isnull`);
//!   - a name (a `ColumnRef` with one `String` field): a `ColId`, so also
//!     an unreserved or col_name keyword (M2c-8);
//!   - `DEFAULT` (a `SetToDefault`);
//!   - a parameter `$n` (a `ParamRef`);
//!   - an expression in parentheses. Parentheses make no `Node`, as in
//!     PostgreSQL: the value keeps its own location, the target the location
//!     of its first token (the outermost `(`);
//!   - a name, a `$n` or an expression in parentheses, then an
//!     indirection list (M2c-9): `.name` (any keyword), `.*` (last only),
//!     `[i]` and `[lower:upper]` with either bound left out. A name keeps
//!     the `.name` parts before its first subscript as `ColumnRef` fields
//!     (`a.b.c`, `a.*`); the rest, and any list after a `$n` or a `)`, is
//!     an `A_Indirection` of `String`, `A_Star` and `A_Indices` nodes;
//!   - any of these, then one or more casts `::type` (a `TypeCast`, M2c-6
//!     and M2c-7): a generic type name (qualified, with type modifiers), the
//!     SQL numeric, bit, character, date, time, interval and JSON types,
//!     `SETOF`, and array bounds. A cast takes no indirection after it
//!     (`(a::t).f` does, in parentheses), and `a::int[]` is an array type;
//!   - `CAST(expression AS type)` (a `TypeCast` at the `CAST` keyword,
//!     M2c-10), then any number of `::type`. It takes no indirection
//!     either: `(CAST(a AS t)).f`, not `CAST(a AS t).f`;
//!   - a typed literal (M2c-11), a `TypeCast` at location -1 of a string
//!     (or, with libpg_query's patch 01, a `$n`): a type name then the
//!     value (`text 'x'`, `a.b $1`, `a.b(1, 'y') 'x'`, `int 'x'`,
//!     `char(3) 'x'`, `timestamp with time zone 'x'`), `INTERVAL 'x'` with
//!     its fields after the value (`INTERVAL '1' DAY TO SECOND(3)`) or
//!     `INTERVAL(p) 'x'`, and `N'x'`; then any number of `::type`, and no
//!     indirection. A name and `(arguments)` with no string or `$n` after
//!     the `)` is a function call (M2e-2, `parser/func.rs`);
//!   - the special expressions of M2e: function calls with their
//!     decorations (`parser/func.rs`, `parser/sort.rs`), `CASE`, the
//!     COALESCE family and the SQL value functions (`parser/special.rs`),
//!     the SQL-syntax functions (`parser/sqlfunc.rs`), `ARRAY[...]`, rows
//!     and `OVERLAPS` (`parser/array_row.rs`), subqueries of a seed
//!     `SELECT` (`parser/sublink.rs`), the XML functions (`parser/xml.rs`)
//!     and the SQL/JSON functions and `IS JSON` (`parser/json.rs`);
//!   - any of these joined by every operator form of gram.y's `a_expr`
//!     (M2d: the binary, prefix and postfix operators, `OPERATOR(...)`,
//!     `AND`, `OR`, `NOT`, the `IS` forms, `LIKE`, `ILIKE`, `SIMILAR TO`,
//!     `BETWEEN`, `IN`, `ANY`/`SOME`/`ALL`, `COLLATE`, `AT TIME ZONE`), with
//!     gram.y's precedence and associativity (`parser/operators.rs`); a
//!     prefix minus over a number folds into the constant (`doNegate`:
//!     `-1` is ival -1 at the minus);
//! - a name (and an alias) is an identifier that is not a keyword
//!   (downcased), a `"..."` name, or a `U&"..."` name, each cut to 63 bytes
//!   as PostgreSQL cuts it, or a keyword, whose value is its `kwlist.h`
//!   name (lowercase). Which keywords a name takes is decided only by
//!   the predicates of `parser/names.rs`, so an `_LA` token is never a name;
//! - any number of statements separated by `;`, with PostgreSQL's exact
//!   `stmt_location` / `stmt_len`;
//! - every other statement goes to the router of `parser/ddl/` (M4a), which
//!   builds the utility, security, catalog object, table and routine
//!   statements (its module docs list each family's files); a statement
//!   that holds a `SELECT` (views, `CREATE TABLE AS`, DML) is Wave 2.
//!
//! Token values come from the crate's `values` decoders, which mirror
//! `scan.l`; the grammar reads the token stream that `base_yylex` makes
//! (comments seen by its lookahead, then dropped).
//!
//! Input is rejected with [`Error::Syntax`] only where the oracle shows that
//! PostgreSQL rejects it. Anything else outside this grammar is
//! [`Error::Unsupported`] at the first token that could not be handled: a
//! SELECT clause (`SELECT a FROM t`, at `FROM`), a window
//! (`SELECT f(a) OVER ()`, at `OVER`), a subquery that is no seed `SELECT`
//! (`SELECT (VALUES (1))`, at `VALUES`), each M3.
//!
//! Every recursive descent goes through one depth guard, which bounds it by
//! [`ParserOptions::max_depth`], so hostile nesting is
//! [`Error::RecursionLimit`], never a stack overflow.

mod array_row;
mod ddl;
mod expr;
mod func;
mod indirection;
mod json;
mod names;
mod operators;
mod sort;
mod special;
mod sqlfunc;
mod sublink;
mod typename;
mod xml;

use self::expr::{ends_expression, Class};
use self::indirection::is_star;
use self::names::{is_bare_col_label, is_col_label};
use crate::error::{Error, Result};
use crate::lexer::{tokenize_with_comments, Token, TokenKind};
use crate::lookahead;
use crate::protobuf::{
    self, node, AStar, ColumnRef, LimitOption, Node, RawStmt, ResTarget, SelectStmt, SetOperation,
    Token as PgToken,
};
use crate::values::{escapes, strings, unicode};
use crate::PG_VERSION_NUM;

/// What [`parse`] returns: the shape of `pg_query::ParseResult` (6.1.1).
///
/// [`protobuf`](Self::protobuf) is the `pg_query.proto` tree, equal to
/// `pg_query::parse(sql)?.protobuf`, so `parse(sql)?.protobuf.stmts` reads
/// the same as with pg_query. Render it back to SQL with
/// [`deparse`](Self::deparse) (Unsupported until Milestone 6).
///
/// The struct is `#[non_exhaustive]`: fields such as pg_query's table and
/// function lists are added later without a breaking change. So code outside
/// this crate reads the fields but cannot build the struct with a literal:
///
/// ```compile_fail,E0639
/// let _ = pg_parser::ParseResult {
///     protobuf: pg_parser::protobuf::ParseResult::default(),
/// };
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ParseResult {
    /// The `pg_query.proto` parse tree.
    pub protobuf: protobuf::ParseResult,
}

/// Configuration options for [`parse_with_options`].
#[derive(Debug, Clone, Copy)]
pub struct ParserOptions {
    /// The deepest nesting the parser descends into before it fails cleanly
    /// with [`Error::RecursionLimit`] (default 256).
    ///
    /// The unit is one nesting level, each opened by one of:
    /// - a `(` that opens a parenthesized expression, a `CAST`, or the
    ///   type modifiers of a cast or a typed literal; a `[` that opens a
    ///   subscript;
    /// - a prefix operator (`+`, `-`, `NOT`, an `Op`, `OPERATOR(...)`),
    ///   open until its operand ends (M2d);
    /// - the `(` of a function call, of its `WITHIN GROUP` and of its
    ///   `FILTER` (M2e-2, M2e-3);
    /// - a `CASE` keyword, and the `(` of COALESCE, GREATEST, LEAST,
    ///   NULLIF, GROUPING and COLLATION FOR (M2e-4, M2e-5);
    /// - the `(` of a SQL-syntax function (EXTRACT, SUBSTRING, TRIM,
    ///   POSITION, OVERLAY, NORMALIZE, TREAT) and of a type's modifiers in
    ///   it (M2e-6);
    /// - each `[` of an `ARRAY[...]` (an inner `[` too) and the `(` of a
    ///   row, `ROW(...)` or `(a, b)` (M2e-7);
    /// - the `(` of a subquery (M2e-8);
    /// - the `(` of an XML function (M2e-9) and of a SQL/JSON function,
    ///   and of a `RETURNING` type's modifiers (M2e-10, M2e-11).
    ///
    /// Three forms open two levels, because one level of them costs more
    /// stack than `max_depth` levels allow on 256 KiB (decision D-c): `IN`
    /// and `ANY`/`SOME`/`ALL` over a subquery (`a IN (SELECT ...)`, its `(`
    /// opens one more level), and `json_array(SELECT ...)` (its `(`). And
    /// `((SELECT ...))` is two levels because it is two `(`. An expression
    /// not inside parentheses is at level 0, so `SELECT` with exactly
    /// `max_depth` nested parentheses parses, and one more is
    /// `RecursionLimit` at the `(` past the bound. A level is released when
    /// it closes, so siblings do not add up. The same bound holds the height
    /// of the expression tree, which casts and indirection grow without a
    /// bracket of their own (`a::b::c`; `a[a[1]]` is four nodes high in two
    /// brackets): `max_depth` casts nested in one another parse, and one more
    /// is `RecursionLimit` at its `::`; an `A_Indirection` higher than the
    /// bound is `RecursionLimit` at its first `.` or `[`. Operators grow it
    /// too: an `A_Expr` is one node higher than its tallest operand, so
    /// `1 + 1 + ...` with `max_depth` operators parses, and one more is
    /// `RecursionLimit` at that operator, though PostgreSQL accepts it. This
    /// bound is on the parser's own recursion, not on PostgreSQL's tree depth
    /// (parentheses make no tree node), so input PostgreSQL accepts can be
    /// rejected here: always as a rejection, never a different tree.
    pub max_depth: usize,
}

impl Default for ParserOptions {
    fn default() -> Self {
        Self { max_depth: 256 }
    }
}

/// Parse PostgreSQL 17 SQL into a [`ParseResult`] using default options.
///
/// Its [`protobuf`](ParseResult::protobuf) tree has the shape and values of
/// `pg_query::parse(sql)?.protobuf`.
/// Input with only whitespace, comments and `;` is the empty tree. See the
/// [module docs](self) for the grammar built so far.
///
/// # Errors
///
/// - [`Error::Syntax`] or [`Error::Unterminated`]: the input is not valid
///   SQL. The whole input is lexed first, so a bad token anywhere fails here.
///   Input longer than `0x3ffffffd` bytes (PostgreSQL's `MaxAllocSize - 2`)
///   is a syntax error, as in PostgreSQL. That bound is below `i32::MAX`,
///   so every `i32` location in the tree is in range.
/// - [`Error::Unsupported`]: the input holds a statement that pg-parser cannot
///   parse yet. Treat it as a rejection; it says nothing about validity.
/// - [`Error::RecursionLimit`]: the input nests deeper than
///   [`ParserOptions::max_depth`]. A rejection, even where PostgreSQL would
///   accept the input.
///
/// ```
/// use pg_parser::{parse, protobuf, Error};
///
/// assert_eq!(
///     parse("-- only a comment\n;").map(|r| r.protobuf),
///     Ok(protobuf::ParseResult { version: 170004, stmts: vec![] })
/// );
/// assert_eq!(parse("SELECT 1, a AS b").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert_eq!(parse("SELECT 'x', $1, NULL").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert!(matches!(parse("SELECT 1 1"), Err(Error::Syntax { offset: 9, .. })));
/// assert_eq!(parse("SELECT 'x'::varchar(3)[]").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert_eq!(parse("SELECT text 'x', INTERVAL '1' DAY, a $1").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert_eq!(parse("SELECT f(1), CASE WHEN a THEN 1 END").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert!(matches!(parse("SELECT f(1) OVER ()"), Err(Error::Unsupported { offset: 12, .. })));
/// assert!(matches!(parse("SELECT a FROM t"), Err(Error::Unsupported { offset: 9, .. })));
/// assert!(matches!(parse("SELECT 'x"), Err(Error::Unterminated { .. })));
/// let deep = format!("SELECT {}1{}", "(".repeat(300), ")".repeat(300));
/// assert!(matches!(parse(&deep), Err(Error::RecursionLimit { limit: 256, .. })));
/// ```
pub fn parse(sql: &str) -> Result<ParseResult> {
    parse_with_options(sql, ParserOptions::default())
}

/// Parse PostgreSQL 17 SQL with explicit [`ParserOptions`]. See [`parse`].
pub fn parse_with_options(sql: &str, opts: ParserOptions) -> Result<ParseResult> {
    crate::input::reject_nul(sql)?;
    crate::input::reject_oversized(sql)?;
    let base = base_tokens(sql)?;
    let stmts = Parser {
        sql,
        tokens: &base.tokens,
        unicode: &base.unicode,
        pos: 0,
        depth: 0,
        max_depth: opts.max_depth,
        height: 0,
        subquery: None,
        c_expr_at: None,
        json_query: None,
        last_operand: (usize::MAX, usize::MAX),
        last_cast: usize::MAX,
    }
    .parse_stmtmulti()?;
    Ok(ParseResult {
        protobuf: protobuf::ParseResult {
            version: PG_VERSION_NUM as i32,
            stmts,
        },
    })
}

/// The tokens `base_yylex` (parser.c) hands the grammar, and the values of
/// its `U&` tokens.
struct BaseTokens {
    /// The core scanner's tokens after the `_LA` rewrites, without comments
    /// and without the `UESCAPE` clauses that `U&` tokens took.
    tokens: Vec<Token>,
    /// The decoded value of each `U&'...'` and `U&"..."` token, as
    /// `(index in tokens, value)`, in index order.
    unicode: Vec<(usize, String)>,
}

/// `base_yylex` over the whole input, as parser.c runs it:
/// 1. lex with comments kept. libpg_query's patch 04 makes comments core
///    scanner tokens, so the one-token peek of steps 2 and 3 sees them, and
///    a comment blocks a rewrite or a `UESCAPE` clause: libpg_query rejects
///    `SELECT 1 NOT /* c */ IN (1)` and `SELECT U&'x' /* c */ UESCAPE '!'`;
/// 2. the `_LA` rewrites ([`lookahead::apply`]);
/// 3. each `U&` token takes the `UESCAPE` clause right after it, if any
///    ([`lookahead::unicode_escape`]), and is decoded ([`unicode`]);
/// 4. drop the comments: the grammar never reads them.
///
/// `base_yylex` decodes a `U&` token when the grammar reads it, and the
/// grammar reads every token unless an earlier one is a syntax error. So a
/// bad `U&` token anywhere means PostgreSQL rejects the input, and its error
/// is a syntax error here, like a lexer error.
fn base_tokens(sql: &str) -> Result<BaseTokens> {
    let mut core = tokenize_with_comments(sql)?;
    lookahead::apply(&mut core);
    let mut tokens = Vec::with_capacity(core.len());
    let mut unicode = Vec::new();
    let mut at = 0;
    while let Some(token) = core.get(at) {
        let mut next = at + 1;
        match token.kind {
            TokenKind::SqlComment | TokenKind::CComment => {
                at = next;
                continue;
            }
            TokenKind::UnicodeStringLiteral | TokenKind::UnicodeQuotedIdent => {
                let clause = lookahead::unicode_escape(&core, at, |t| sconst_value(sql, t))?;
                let (text, start) = (token.text(sql), token.span.start);
                let value = if token.kind == TokenKind::UnicodeStringLiteral {
                    unicode::usconst(text, clause.escape, start)?
                } else {
                    unicode::uident(text, clause.escape, start)?
                };
                unicode.push((tokens.len(), value));
                next += clause.consumed;
            }
            _ => {}
        }
        tokens.push(token.clone());
        at = next;
    }
    Ok(BaseTokens { tokens, unicode })
}

/// The value of an `SCONST` token that the scanner makes itself: `'...'`,
/// `E'...'` or a dollar-quoted string. (`U&'...'` becomes an `SCONST` only
/// in [`base_tokens`].)
fn sconst_value(sql: &str, token: &Token) -> Result<String> {
    let (text, start) = (token.text(sql), token.span.start);
    match token.kind {
        TokenKind::StringLiteral => strings::string_literal(text, start),
        TokenKind::EscapeStringLiteral => escapes::escape_string(text, start),
        TokenKind::DollarQuotedString => strings::dollar_quoted_string(text, start),
        _ => Err(internal(
            start,
            "a string value of a token that is not a string",
        )),
    }
}

/// A broken invariant of this parser, never a verdict on the SQL: it fails
/// closed as Unsupported.
#[cold]
fn internal(offset: usize, what: &str) -> Error {
    Error::Unsupported {
        feature: format!("internal: {what}"),
        offset,
    }
}

/// A byte offset as the tree's `i32`. In range once `input::reject_oversized`
/// passed; checked again so no cast can wrap.
fn offset_i32(offset: usize) -> Result<i32> {
    i32::try_from(offset).map_err(|_| Error::Syntax {
        message: "byte offset exceeds PostgreSQL's i32 offset range".into(),
        offset,
    })
}

/// A cursor over the tokens [`base_tokens`] gives.
struct Parser<'a> {
    sql: &'a str,
    tokens: &'a [Token],
    /// [`BaseTokens::unicode`].
    unicode: &'a [(usize, String)],
    pos: usize,
    /// Nesting levels open now (see [`Parser::enter`]).
    depth: usize,
    /// [`ParserOptions::max_depth`].
    max_depth: usize,
    /// The height of the expression [`Parser::parse_expr`] returned last:
    /// how many `Node`s nest below its top one (0 for a constant, a name or
    /// `$n`; a cast is one more than its operand or its deepest type
    /// modifier; an `A_Indirection` one more than its operand or its highest
    /// `A_Indices`, which is one more than its highest bound). Parentheses,
    /// a `ColumnRef`'s fields and `.name` / `.*` elements add nothing.
    height: usize,
    /// Where the target list being read is (M2e-8): `None` in a top-level
    /// statement; in a subquery (parser/sublink.rs) the nesting depth
    /// ([`Parser::depth`]) its target expressions start at, inside its `(`.
    /// The rules after a target that name the end of the statement there
    /// take the subquery's `)` instead ([`Parser::ends_target_list`]).
    subquery: Option<usize>,
    /// Where an XMLEXISTS operand is read (M2e-9, parser/xml.rs): the
    /// nesting depth ([`Parser::depth`]) it starts at. It is a `c_expr`,
    /// which no `::` follows, so a `::` at that depth ends it
    /// ([`Parser::read_casts`]); one inside a bracket of it is deeper.
    c_expr_at: Option<usize>,
    /// The depth the target list of a `JSON_ARRAY(SELECT ...)` starts at
    /// (parser/json.rs, M2e-10), while it is read: there gram.y's
    /// `select_no_parens` is followed by `json_format_clause_opt` and
    /// `json_returning_clause_opt`, so `FORMAT_LA` and `RETURNING` end its
    /// target list as its `)` does ([`Parser::closes_subquery`]).
    json_query: Option<usize>,
    /// The token indexes where the operand that parser/operators.rs's loop
    /// pushed last starts and ends: with [`Parser::last_cast`], how
    /// parser/json.rs tells in O(1) whether the `a_expr` just parsed is one
    /// `c_expr` (a `k VALUE v` key, M2e-10, [`Parser::key_is_c_expr`]).
    last_operand: (usize, usize),
    /// The token index right after the `:: Typename` cast that ended last
    /// (parser/typename.rs, [`Parser::finish_cast`]; not a `CAST(...)`).
    last_cast: usize,
}

/// The target list [`Parser::read_targets`] is reading. On the heap: in a
/// subquery the frame that holds it is on the recursion.
struct Targets {
    list: Vec<Node>,
    /// The byte offset of the target whose expression is being read: its
    /// `ResTarget`'s location.
    location: i32,
    /// The height of the tallest target value read so far.
    tallest: usize,
    /// The list ended.
    done: bool,
    /// The error that ended the list, once one happened.
    error: Option<Error>,
}

/// The `SelectStmt` of a seed `SELECT`: its target list, nothing else.
#[inline(never)]
fn select_stmt(target_list: Vec<Node>) -> Node {
    let select = SelectStmt {
        target_list,
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    };
    Node {
        node: Some(node::Node::SelectStmt(Box::new(select))),
    }
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    /// Open one nesting level at `token`, or fail with
    /// [`Error::RecursionLimit`] if `max_depth` levels are open already.
    /// Every recursive call is made between `enter` and [`Parser::leave`].
    /// An error ends the whole parse, so only the success path must leave.
    fn enter(&mut self, token: &Token) -> Result<()> {
        if self.depth >= self.max_depth {
            return Err(self.recursion_limit(token));
        }
        self.depth += 1;
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn recursion_limit(&self, token: &Token) -> Error {
        Error::RecursionLimit {
            limit: self.max_depth,
            offset: token.span.start,
        }
    }

    /// Close the level the matching [`Parser::enter`] opened.
    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// The statement list, as gram.y's `stmtmulti` builds it:
    /// - the first statement starts at 0, each later one right after the `;`
    ///   before it (`@2 + 1`), so its text includes leading space and comments;
    /// - the first `;` after a statement sets its `stmt_len` (`updateRawStmtEnd`
    ///   ignores later ones), and the last statement keeps 0 if no `;` follows;
    /// - empty statements make no `RawStmt`.
    fn parse_stmtmulti(&mut self) -> Result<Vec<RawStmt>> {
        let mut stmts: Vec<RawStmt> = Vec::new();
        let mut stmt_location = 0usize;
        while let Some(token) = self.peek() {
            if token.kind == TokenKind::Semicolon {
                if let Some(last) = stmts.last_mut() {
                    if last.stmt_len == 0 {
                        last.stmt_len = offset_i32(token.span.start)? - last.stmt_location;
                    }
                }
                stmt_location = token.span.end;
                self.bump();
                continue;
            }
            let stmt = self.parse_stmt(token)?;
            stmts.push(RawStmt {
                stmt: Some(Box::new(stmt)),
                stmt_location: offset_i32(stmt_location)?,
                stmt_len: 0,
            });
        }
        Ok(stmts)
    }

    /// One statement starting at `token`. On success the cursor is at the `;`
    /// that ends it, or at the end of input. Every statement but `SELECT`
    /// goes to the router of parser/ddl/mod.rs (M4a).
    fn parse_stmt(&mut self, token: &'a Token) -> Result<Node> {
        if is_keyword(token, PgToken::Select) {
            self.bump();
            return self.parse_select();
        }
        self.parse_ddl_stmt(token)
    }

    /// `SELECT [target [, target]*]`, after the `SELECT` keyword, in a
    /// top-level statement. An empty target list is valid PostgreSQL
    /// (`SELECT;`).
    fn parse_select(&mut self) -> Result<Node> {
        let mut targets = self.read_targets();
        if let Some(e) = targets.error.take() {
            return Err(e);
        }
        Ok(select_stmt(std::mem::take(&mut targets.list)))
    }

    /// The target list after `SELECT` (the cursor), up to the token that
    /// ends it ([`Parser::ends_target_list`]): the end of input or `;` in a
    /// top-level statement, the `)` of a subquery (M2e-8,
    /// [`Parser::subquery`]). An error waits in [`Targets::error`].
    ///
    /// Each target is `expr [[AS] alias]` as a `ResTarget`, or `*`.
    /// `target_el: a_expr AS ColLabel | a_expr BareColLabel | a_expr`: after
    /// `AS` any keyword is a label ([`is_col_label`]); without `AS` only a
    /// `BARE_LABEL` keyword is ([`Parser::is_bare_label`]). A target is
    /// complete when it has a label or is `*`: nothing may continue it
    /// ([`Parser::after_target`]).
    ///
    /// **Stack.** In a subquery this frame is on the recursion (a subquery
    /// in a target of a subquery, parser/sublink.rs), so it holds only a
    /// `Box` of the state and one value, as [`Parser::parse_expr`] does; the
    /// work is in [`Parser::target_step`] and [`Parser::push_target`],
    /// which are never on the recursion.
    #[inline(never)]
    pub(super) fn read_targets(&mut self) -> Box<Targets> {
        let mut targets = self.start_targets();
        while self.target_step(&mut targets) {
            let val = self.parse_expr();
            self.push_target(&mut targets, val);
        }
        targets
    }

    /// The state of [`Parser::read_targets`]: done at once if the list is
    /// empty (`SELECT;`, `(SELECT)`).
    #[inline(never)]
    fn start_targets(&self) -> Box<Targets> {
        Box::new(Targets {
            list: Vec::new(),
            location: 0,
            tallest: 0,
            done: self.ends_target_list(self.peek()),
            error: None,
        })
    }

    /// Read on to the next target's expression (true: the caller parses
    /// it), reading each `*` target whole on the way; false once the list
    /// ended or an error waits.
    #[inline(never)]
    fn target_step(&mut self, targets: &mut Targets) -> bool {
        while !targets.done && targets.error.is_none() {
            match self.target_start(targets) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(e) => targets.error = Some(e),
            }
        }
        false
    }

    /// The start of the next target: `*`, read whole with the token after
    /// it (false), or an expression's first token, which
    /// [`Parser::target_start_error`] checks (true).
    fn target_start(&mut self, targets: &mut Targets) -> Result<bool> {
        let Some(token) = self.peek() else {
            // PostgreSQL: `SELECT 1,` is a syntax error at end of input.
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        if is_star(self.sql, token) {
            self.bump();
            let target = self.parse_star_target(location)?;
            targets.list.push(target);
            self.after_target_el(targets, true)?;
            return Ok(false);
        }
        if let Some(e) = self.target_start_error(token, targets.list.is_empty()) {
            return Err(e);
        }
        targets.location = location;
        Ok(true)
    }

    /// Add the target whose value [`Parser::parse_expr`] returned, or keep
    /// its error.
    #[inline(never)]
    fn push_target(&mut self, targets: &mut Targets, val: Result<Box<Node>>) {
        let result = match val {
            Ok(val) => self.finish_target(targets, val),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            targets.error = Some(e);
        }
    }

    /// The target's alias after its value `val` (just parsed, so
    /// [`Parser::height`] is its height), its `ResTarget`, then the token
    /// after it.
    fn finish_target(&mut self, targets: &mut Targets, val: Box<Node>) -> Result<()> {
        targets.tallest = targets.tallest.max(self.height);
        let name = match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                match self.peek() {
                    Some(alias) if is_col_label(&alias.kind) => Some(self.take_name(alias)?),
                    // Every gram.y rule with `a_expr AS` or `b_expr AS` outside
                    // parentheses is target_el's `AS ColLabel`, so anything
                    // else is a syntax error. The oracle: `SELECT 1 AS ,`,
                    // `AS;`, `AS 2`, `AS 'x'`, `AS $1`, `AS +`, `AS (`,
                    // `AS nulls first` (`NULLS_LA`), and `SELECT 1 AS` at the
                    // end of input; in a subquery `(SELECT 1 AS)` at the `)`.
                    alias => return Err(self.syntax(alias)),
                }
            }
            Some(t) if self.is_bare_label(t) => Some(self.take_name(t)?),
            _ => None,
        };
        let complete = name.is_some();
        let target = ResTarget {
            name: name.unwrap_or_default(),
            indirection: Vec::new(),
            val: Some(val),
            location: targets.location,
        };
        targets.list.push(Node {
            node: Some(node::Node::ResTarget(Box::new(target))),
        });
        self.after_target_el(targets, complete)
    }

    /// The token after a whole target: `,` (the next target follows), the
    /// end of the list ([`Parser::ends_target_list`]), or the error
    /// [`Parser::after_target`] names; the end of input in a subquery is the
    /// oracle's syntax error (`SELECT (SELECT 1`).
    fn after_target_el(&mut self, targets: &mut Targets, complete: bool) -> Result<()> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Comma => {
                self.bump();
                Ok(())
            }
            t if self.ends_target_list(t) => {
                targets.done = true;
                Ok(())
            }
            Some(t) => Err(self.after_target(t, complete)),
            None => Err(self.syntax(None)),
        }
    }

    /// Whether `token` ends the target list: in a top-level statement the
    /// end of input or `;`, in a subquery its `)` (M2e-8).
    fn ends_target_list(&self, token: Option<&Token>) -> bool {
        match self.subquery {
            None => token.is_none_or(|t| t.kind == TokenKind::Semicolon),
            Some(_) => token.is_some_and(|t| self.closes_subquery(t)),
        }
    }

    /// Whether `token` ends the target list of the subquery being read
    /// ([`Parser::subquery`]): its `)`; in the `select_no_parens` of
    /// `JSON_ARRAY(SELECT ...)` (M2e-10, [`Parser::json_query`]) also
    /// `FORMAT_LA` and `RETURNING`, which gram.y lets follow it there (the
    /// oracle: `json_array(select 1 format json)`,
    /// `json_array(select 1 returning text)`, and the target named `and`
    /// in `json_array(select 1 and returning text)`). `false` outside a
    /// subquery.
    pub(super) fn closes_subquery(&self, token: &Token) -> bool {
        self.subquery.is_some()
            && (token.kind == TokenKind::RParen
                || (self.json_query.is_some()
                    && self.json_query == self.subquery
                    && (is_keyword(token, PgToken::FormatLa)
                        || is_keyword(token, PgToken::Returning))))
    }

    /// The error for a keyword at the start of a target that no target
    /// takes there, if `token` is one. `first`: right after `SELECT`.
    /// (Keywords that start nothing anywhere are [`Parser::parse_atom`]'s.)
    /// Each is proven by the correct prefix property (parser/expr.rs): the
    /// oracle's error is at the token named, so no follow token changes it.
    ///
    /// After `SELECT`, `simple_select` reads `opt_all_clause` or
    /// `distinct_clause`, then `opt_target_list`, then `into_clause`,
    /// `from_clause`, `where_clause`, `group_clause`, `having_clause`,
    /// `window_clause`, and `select_no_parens` then a set operation,
    /// `ORDER BY`, `LIMIT`, `OFFSET`, `FETCH` or `FOR` ([`SELECT_CLAUSES`]).
    /// So with an empty target list:
    /// - `SELECT`, `TABLE`, `WITH`, `WITH_LA` and `VARIADIC` start nothing
    ///   (a subquery needs `(` first; `VARIADIC` is only an argument's), a
    ///   syntax error at the keyword (`SELECT select`, `SELECT with time`,
    ///   `SELECT variadic a`); after `,` also;
    /// - a clause keyword or `DISTINCT` takes at least one more token, so
    ///   the end of input or `;` right after it is a syntax error there
    ///   (`SELECT from`, `SELECT where;`, `SELECT distinct`; `SELECT all`
    ///   is valid), and in a subquery its `)` (`SELECT (SELECT from)`,
    ///   `(SELECT distinct)`; `(SELECT all)` is valid);
    /// - one of them or `ALL` followed by `.` is a syntax error at the `.`:
    ///   none of the clauses, target lists or set operations starts with
    ///   `.` (`SELECT from.a`, `SELECT all.a`);
    /// - `FROM`, `GROUP`, `ORDER`, `INTO`, `FETCH`, `FOR`, `WINDOW`,
    ///   `UNION`, `INTERSECT` and `EXCEPT` followed by a constant or `$n`:
    ///   what follows each starts with a name, a keyword or `(` (a
    ///   `from_list`, `BY`, an `into_clause`'s table name, `FIRST`/`NEXT`,
    ///   a locking strength, a window name, a `select_clause` or
    ///   `ALL`/`DISTINCT`), so a syntax error at the constant
    ///   (`SELECT from 'x'`, `SELECT union 1`). `WHERE`, `HAVING`, `LIMIT`,
    ///   `OFFSET`, `ALL` and `DISTINCT` take an expression, so a constant
    ///   is valid there (M3).
    ///
    /// After `,` a target must follow, so every clause keyword, `ALL` and
    /// `DISTINCT` is a syntax error at the keyword (`SELECT 1, from t`,
    /// `SELECT 1, all`).
    ///
    /// Each rule holds in a subquery too (M2e-8): the same clauses follow
    /// its `SELECT`, and the oracle gives each error at the same token
    /// (`SELECT (SELECT select)`, `(SELECT variadic a)`,
    /// `(SELECT from.a)`, `(SELECT from 1)`, `(SELECT 1, from)`,
    /// `(SELECT 1, all)`).
    fn target_start_error(&self, token: &Token, first: bool) -> Option<Error> {
        let TokenKind::Keyword { token: id, .. } = token.kind else {
            return None;
        };
        if matches!(
            id,
            PgToken::Select | PgToken::Table | PgToken::With | PgToken::WithLa | PgToken::Variadic
        ) {
            return Some(self.syntax(Some(token)));
        }
        let clause = SELECT_CLAUSES.contains(&id);
        if !first {
            return (clause || matches!(id, PgToken::All | PgToken::Distinct))
                .then(|| self.syntax(Some(token)));
        }
        let next = self.tokens.get(self.pos + 1);
        let needs_more = clause || id == PgToken::Distinct;
        let bad = match next {
            None => needs_more,
            Some(t) if t.kind == TokenKind::Semicolon => needs_more,
            Some(t) if self.closes_subquery(t) => needs_more,
            Some(t) if t.kind == TokenKind::Dot => needs_more || id == PgToken::All,
            Some(t) => {
                clause
                    && !matches!(
                        id,
                        PgToken::Where | PgToken::Having | PgToken::Limit | PgToken::Offset
                    )
                    && matches!(
                        expr::class(t),
                        Class::Number | Class::BitString | Class::String | Class::Param
                    )
            }
        };
        bad.then(|| self.syntax(next))
    }

    /// `target_el: '*'`, after the `*` at `location`: a `ResTarget` over a `ColumnRef` whose
    /// one field is an `A_Star`, both at the `*`.
    ///
    /// The `*` is a whole target: gram.y reduces it at once, so only what may
    /// follow a target list can follow it, `,` or `;` or the end, a `)` that
    /// closes a subquery, or a keyword that starts a clause (`FROM t`). The
    /// oracle rejects every other token (`SELECT * a`, `* "a"`, `* 1`,
    /// `* 'x'`, `* $1`, `* B'1'`, `* (`, `* )`, `* [`, `* .`, `* ::`,
    /// `* *`, `* +`, `* -`, `* ]`) and `AS` (`SELECT * AS a`: no alias).
    /// Other keywords are what [`Parser::after_target`] says of a complete
    /// target: nothing continues a `*`.
    fn parse_star_target(&mut self, location: i32) -> Result<Node> {
        match self.peek() {
            None => {}
            Some(t) if matches!(t.kind, TokenKind::Comma | TokenKind::Semicolon) => {}
            // The `)` of a subquery (`SELECT (SELECT *)`); the end and `;`
            // there are [`Parser::after_target_el`]'s errors.
            Some(t) if self.closes_subquery(t) => {}
            Some(t) if is_keyword(t, PgToken::As) => return Err(self.syntax(Some(t))),
            Some(t) if matches!(t.kind, TokenKind::Keyword { .. }) => {
                return Err(self.after_target(t, true))
            }
            Some(t) => return Err(self.syntax(Some(t))),
        }
        let star = ColumnRef {
            fields: vec![Node {
                node: Some(node::Node::AStar(AStar {})),
            }],
            location,
        };
        let target = ResTarget {
            name: String::new(),
            indirection: Vec::new(),
            val: Some(Box::new(Node {
                node: Some(node::Node::ColumnRef(star)),
            })),
            location,
        };
        Ok(Node {
            node: Some(node::Node::ResTarget(Box::new(target))),
        })
    }

    /// Whether `token`, right after a target's expression, is its bare
    /// alias (`a_expr BareColLabel`).
    ///
    /// A `BARE_LABEL` keyword that gram.y also lets follow an `a_expr`
    /// inside it (`a_expr AND a_expr`, `OR`, `IS ...`, `AT TIME ZONE`,
    /// `BETWEEN`, `COLLATE`, `IN`, `LIKE`, `ILIKE`, `SIMILAR TO`, and
    /// `OPERATOR(...)` in `qual_Op` / `subquery_Op`) is the alias only when
    /// the target ends right after it (`SELECT 1 and, 2`): none of those
    /// rules ends at the keyword, so the parser reduces it to a label. With
    /// anything else after it, it may continue the expression
    /// (`SELECT 1 and b`, `SELECT 1 in (1)`), which is not built yet. In a
    /// subquery its `)` ends the target too: the oracle names the target
    /// `and` in `SELECT (SELECT 1 and)` (M2e-8). The
    /// other keywords that follow an expression in gram.y are not
    /// `BARE_LABEL` (`ISNULL`, `NOTNULL`, `OVERLAPS`, `FROM`, ...) or come
    /// only inside parentheses (`FROM`, `FOR`, `PLACING`, `USING`, ...).
    fn is_bare_label(&self, token: &Token) -> bool {
        if !is_bare_col_label(&token.kind) {
            return false;
        }
        if !continues_expression(token) {
            return true;
        }
        self.tokens.get(self.pos + 1).is_none_or(|next| {
            matches!(next.kind, TokenKind::Comma | TokenKind::Semicolon)
                || self.closes_subquery(next)
        })
    }

    /// A token after a whole target that is not `,`, `;` or the end. The oracle
    /// rejects:
    /// - `)` with no `(` open (`SELECT 1)`, `SELECT 1 a)`, `SELECT (1))`);
    /// - what [`ends_expression`] names (`SELECT 1 1`, `SELECT 1 a b`,
    ///   `SELECT 'a' 'b'`, `SELECT 1 a 'x'`, `SELECT 1 abort b`,
    ///   `SELECT a 'x' 'y'`, `SELECT coalesce 'x'`);
    /// - `NULLS_LA` (`SELECT 1 nulls first`): gram.y has it only in
    ///   `opt_nulls_order`, after a sort key, never after a target;
    /// - `]` (`SELECT a]`): it closes only a `[`, and none is open;
    /// - a clause keyword ([`SELECT_CLAUSES`]) at the end of the statement
    ///   (`SELECT 1 from`, `SELECT a from;`, `SELECT 1 where`,
    ///   `SELECT a group;`): each takes at least one more token
    ///   (`FROM from_list`, never empty; `WHERE a_expr`, `GROUP BY`,
    ///   `UNION select_clause`, `LIMIT select_limit_value`, `FOR UPDATE`,
    ///   ...). Every other `FROM` after an expression is inside
    ///   parentheses (`EXTRACT(a FROM b)`) or after `IS DISTINCT`;
    /// - when the target is `complete` (it has a label, or is `*`), any
    ///   token but a clause keyword (`SELECT 1 abort abort`,
    ///   `SELECT 1 AS a not`, `SELECT * isnull`, `SELECT 1 a + 1`): a
    ///   `target_el` ends at its label or `*`, and what may follow a
    ///   `target_list` in a `SELECT` statement is `,`, `;`, the end, or a
    ///   clause;
    /// - a keyword of [`NEVER_AFTER_TARGET`].
    ///
    /// Anything else may be valid (an operator, `FROM t`, `ISNULL`, ...),
    /// so it is Unsupported.
    ///
    /// **In a subquery** (M2e-8) its `)` ends the list and never gets here
    /// ([`Parser::ends_target_list`]); `;` does, and is the oracle's syntax
    /// error at it (`SELECT (SELECT 1;)`, `(SELECT *;`). Every rule above
    /// holds there as it is, `)` taking the place of the end of the
    /// statement after a clause keyword (the oracle: `SELECT (SELECT 1
    /// from)` and `(SELECT 1 union)` at the `)`, `(SELECT 1 a b)` at `b`,
    /// `(SELECT 1 2)`, `(SELECT 1])`, `(SELECT 1 nulls first)`,
    /// `(SELECT 1 AS a not)`, `(SELECT * isnull)`, and every keyword of
    /// [`NEVER_AFTER_TARGET`]: `(SELECT 1 with)`, `on`, `returning`,
    /// `create`, `grant`, `day`, `over`, `overlaps`): what follows a target
    /// list inside `select_with_parens` is what follows one in a statement,
    /// with `)` for the statement's end.
    fn after_target(&self, token: &Token, complete: bool) -> Error {
        if matches!(
            token.kind,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::Semicolon
        ) || ends_expression(token)
            || is_keyword(token, PgToken::NullsLa)
        {
            return self.syntax(Some(token));
        }
        let id = match token.kind {
            TokenKind::Keyword { token: id, .. } => Some(id),
            _ => None,
        };
        if id.is_some_and(|id| SELECT_CLAUSES.contains(&id)) {
            return match self.tokens.get(self.pos + 1) {
                None => self.syntax(None),
                Some(next) if next.kind == TokenKind::Semicolon => self.syntax(Some(next)),
                Some(next) if self.closes_subquery(next) => self.syntax(Some(next)),
                Some(_) => self.unsupported(token, "token after a target"),
            };
        }
        if complete || id.is_some_and(|id| NEVER_AFTER_TARGET.contains(&id)) {
            return self.syntax(Some(token));
        }
        self.unsupported(token, "token after a target")
    }

    /// PostgreSQL's message for a token it cannot shift, or for end of input.
    fn syntax(&self, token: Option<&Token>) -> Error {
        match token {
            Some(t) => Error::Syntax {
                message: format!("syntax error at or near \"{}\"", t.text(self.sql)),
                offset: t.span.start,
            },
            None => Error::Syntax {
                message: "syntax error at end of input".into(),
                offset: self.sql.len(),
            },
        }
    }

    fn unsupported(&self, token: &Token, context: &str) -> Error {
        Error::Unsupported {
            feature: format!(
                "{context} starting with '{}' (not in the seed grammar yet)",
                token.text(self.sql)
            ),
            offset: token.span.start,
        }
    }
}

/// The keywords that start a clause after a `SELECT` target list:
/// `into_clause`, `from_clause`, `where_clause`, `group_clause`,
/// `having_clause`, `window_clause` (`simple_select`), a set operation
/// (`UNION`, `INTERSECT`, `EXCEPT`), and `opt_sort_clause`, `select_limit`
/// (`LIMIT`, `OFFSET`, `FETCH`) and `for_locking_clause`
/// (`select_no_parens`).
const SELECT_CLAUSES: [PgToken; 14] = [
    PgToken::Into,
    PgToken::From,
    PgToken::Where,
    PgToken::GroupP,
    PgToken::Having,
    PgToken::Window,
    PgToken::Union,
    PgToken::Intersect,
    PgToken::Except,
    PgToken::Order,
    PgToken::Limit,
    PgToken::Offset,
    PgToken::Fetch,
    PgToken::For,
];

/// Keywords that follow no target expression pg-parser builds, so a
/// syntax error at the keyword whatever comes after it
/// ([`Parser::after_target`]; the correct prefix property, parser/expr.rs).
/// None is a `BareColLabel` or a clause keyword, and in gram.y each follows
/// only what a target here never ends in:
/// - `ARRAY`: a `SimpleTypename` with no bounds (a cast reads it);
/// - `CHAR`, `CHARACTER`: `NATIONAL`, first in a type (read as one);
/// - `PRECISION`: `DOUBLE`, likewise; `VARYING`: `BIT`, `CHAR`,
///   `CHARACTER`, `NCHAR` (`opt_varying`, read with the type);
/// - `YEAR`, `MONTH`, `DAY`, `HOUR`, `MINUTE`, `SECOND`, `TO`: `INTERVAL`
///   and its string (`opt_interval`, read with the type or literal), or
///   inside parentheses (`EXTRACT`, `SUBSTRING`, `OVERLAY`);
/// - `WITH_LA`, `WITHOUT_LA`: `opt_timezone`, after `TIME` or `TIMESTAMP`
///   (read with the type); `WITH_LA ORDINALITY` after a `FROM` function,
///   and `WITH_LA cte_list` at a statement's start;
/// - `FORMAT_LA`: `json_format_clause`, inside a JSON function's
///   parentheses, and `utility_option_name`;
/// - `FILTER`, `OVER`, `WITHIN`: a `func_application` (`func_expr`'s
///   `within_group_clause`, `filter_clause` and `over_clause`):
///   parser/func.rs reads each right after a call's `)` (M2e-3; `OVER`
///   is Unsupported there, a window is M3), so here none follows a call;
/// - `OVERLAPS`: a `row` (`ROW (...)` or `(a, b)`). Unreachable here:
///   parser/operators.rs reads it after every operand (M2e-7), and it is
///   the oracle's syntax error there unless the operand is a row;
/// - `WITH`, `ON`, `CREATE`, `GRANT`, `RETURNING`: other statements and
///   clauses only (`DISTINCT ON`, `JOIN ... ON`, `WITH CHECK OPTION`).
///
/// The oracle: `SELECT 1 day`, `SELECT 1::interval(1) year`,
/// `SELECT 1::interval month to day`, `SELECT 1::time with`,
/// `SELECT 1::int with time zone`, `SELECT 1 without time`,
/// `SELECT 1 format json`, `SELECT varchar varying 'x'`,
/// `SELECT interval(2) '1' day`, and the follow sweep.
const NEVER_AFTER_TARGET: [PgToken; 25] = [
    PgToken::Array,
    PgToken::CharP,
    PgToken::Character,
    PgToken::Create,
    PgToken::DayP,
    PgToken::Filter,
    PgToken::Grant,
    PgToken::HourP,
    PgToken::MinuteP,
    PgToken::MonthP,
    PgToken::On,
    PgToken::Over,
    PgToken::Overlaps,
    PgToken::Precision,
    PgToken::Returning,
    PgToken::SecondP,
    PgToken::To,
    PgToken::Varying,
    PgToken::With,
    PgToken::Within,
    PgToken::Without,
    PgToken::YearP,
    PgToken::WithLa,
    PgToken::WithoutLa,
    PgToken::FormatLa,
];

/// A keyword is matched by its token id, never by its text.
fn is_keyword(token: &Token, id: PgToken) -> bool {
    matches!(token.kind, TokenKind::Keyword { token, .. } if token == id)
}

/// The `BARE_LABEL` keywords that gram.y lets follow an `a_expr` inside a
/// larger `a_expr` (see [`Parser::is_bare_label`]).
fn continues_expression(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Keyword {
            token: PgToken::And
                | PgToken::Or
                | PgToken::Is
                | PgToken::At
                | PgToken::Between
                | PgToken::Collate
                | PgToken::InP
                | PgToken::Like
                | PgToken::Ilike
                | PgToken::Similar
                | PgToken::Operator,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::{
        a_const, AConst, BitString, Boolean, ColumnRef, Float, Integer, ParamRef,
        String as PgString,
    };

    /// The `pg_query.proto` tree [`parse`] wraps, so the tree tests below
    /// compare exactly what `pg_query::parse(sql)?.protobuf` holds.
    fn tree(sql: &str) -> Result<protobuf::ParseResult> {
        parse(sql).map(|result| result.protobuf)
    }

    fn tree_with_options(sql: &str, opts: ParserOptions) -> Result<protobuf::ParseResult> {
        parse_with_options(sql, opts).map(|result| result.protobuf)
    }

    fn empty_tree() -> protobuf::ParseResult {
        protobuf::ParseResult {
            version: 170004,
            stmts: vec![],
        }
    }

    /// Input with no statement is the empty tree, exactly what pg_query 6.1.1
    /// returns (pinned on the oracle side by `oracle_parse_of_statement_free_input`).
    #[test]
    fn statement_free_input_is_the_empty_tree() {
        for sql in [
            "",
            ";",
            ";;",
            " \t\r\n",
            "-- c\n",
            "-- c",
            "/* c */",
            "/* a /* nested */ b */",
            " ; /* c */ ; -- d\n ; ",
        ] {
            assert_eq!(tree(sql), Ok(empty_tree()), "parse({sql:?})");
            assert_eq!(
                tree_with_options(sql, ParserOptions::default()),
                Ok(empty_tree()),
                "parse_with_options({sql:?})"
            );
        }
    }

    fn int(ival: i32, location: i32) -> Node {
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Ival(Integer { ival })),
            })),
        }
    }

    fn col(sval: &str, location: i32) -> Node {
        Node {
            node: Some(node::Node::ColumnRef(ColumnRef {
                fields: vec![Node {
                    node: Some(node::Node::String(PgString { sval: sval.into() })),
                }],
                location,
            })),
        }
    }

    fn target(val: Node, name: &str, location: i32) -> Node {
        Node {
            node: Some(node::Node::ResTarget(Box::new(ResTarget {
                name: name.into(),
                indirection: vec![],
                val: Some(Box::new(val)),
                location,
            }))),
        }
    }

    fn select(targets: Vec<Node>, stmt_location: i32, stmt_len: i32) -> RawStmt {
        RawStmt {
            stmt: Some(Box::new(Node {
                node: Some(node::Node::SelectStmt(Box::new(SelectStmt {
                    target_list: targets,
                    limit_option: LimitOption::Default.into(),
                    op: SetOperation::SetopNone.into(),
                    ..SelectStmt::default()
                }))),
            })),
            stmt_location,
            stmt_len,
        }
    }

    /// The exact tree pg_query 6.1.1 prints (`dump-ast`) for this input. The
    /// oracle side compares many more inputs in tests/seed_grammar.rs.
    #[test]
    fn seed_select_tree_matches_the_oracle_dump() {
        let sql = "  SELECT 1, a AS b; /* c */ select x y ;SELECT";
        let expected = protobuf::ParseResult {
            version: 170004,
            stmts: vec![
                select(
                    vec![target(int(1, 9), "", 9), target(col("a", 12), "b", 12)],
                    0,
                    18,
                ),
                select(vec![target(col("x", 35), "y", 35)], 19, 20),
                select(vec![], 40, 0),
            ],
        };
        assert_eq!(tree(sql), Ok(expected));
    }

    /// Values the oracle prints: leading zeros stay an Integer, i32::MAX fits,
    /// names and aliases are downcased, a 63-byte name is kept whole, and only
    /// the first `;` after a statement sets its length.
    #[test]
    fn seed_values_match_the_oracle_dump() {
        let name63 = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijk";
        let upper63 = name63.to_ascii_uppercase();
        for (sql, stmts) in [
            (
                "SELECT 007",
                vec![select(vec![target(int(7, 7), "", 7)], 0, 0)],
            ),
            (
                "SELECT 00000000000000000002147483647",
                vec![select(vec![target(int(i32::MAX, 7), "", 7)], 0, 0)],
            ),
            (
                "SELECT ABC, aBc AS XyZ",
                vec![select(
                    vec![
                        target(col("abc", 7), "", 7),
                        target(col("abc", 12), "xyz", 12),
                    ],
                    0,
                    0,
                )],
            ),
            (
                "SELECT 1;;SELECT 2",
                vec![
                    select(vec![target(int(1, 7), "", 7)], 0, 8),
                    select(vec![target(int(2, 17), "", 17)], 10, 0),
                ],
            ),
            (
                ";SELECT 1",
                vec![select(vec![target(int(1, 8), "", 8)], 1, 0)],
            ),
            ("SELECT ;", vec![select(vec![], 0, 7)]),
            // Parentheses make no Node: the value keeps the inner token's
            // location, the target the outermost '('.
            (
                "SELECT ((1)) AS x, (a)",
                vec![select(
                    vec![target(int(1, 9), "x", 7), target(col("a", 20), "", 19)],
                    0,
                    0,
                )],
            ),
            (
                "SELECT (1) a",
                vec![select(vec![target(int(1, 8), "a", 7)], 0, 0)],
            ),
            (
                "SELECT (a) b, ( ( 7 ) ) AS c",
                vec![select(
                    vec![target(col("a", 8), "b", 7), target(int(7, 18), "c", 14)],
                    0,
                    0,
                )],
            ),
            (
                &format!("SELECT {upper63}"),
                vec![select(vec![target(col(name63, 7), "", 7)], 0, 0)],
            ),
        ] {
            let expected = protobuf::ParseResult {
                version: 170004,
                stmts,
            };
            assert_eq!(tree(sql), Ok(expected), "parse({sql:?})");
        }
    }

    /// Input the oracle rejects inside the seed grammar is a syntax error at
    /// the token PostgreSQL names (or at the end of input).
    #[test]
    fn seed_negatives_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT 1 AS", 11),
            ("SELECT 1 AS;", 11),
            ("SELECT 1 AS , 2", 12),
            ("SELECT 1 AS 2", 12),
            ("SELECT ,1", 7),
            ("SELECT 1,", 9),
            ("SELECT a, ;", 10),
            ("SELECT 1,,2", 9),
            ("SELECT 1 1", 9),
            ("SELECT a 1", 9),
            ("SELECT 1 a b", 11),
            ("SELECT 1 a 2", 11),
            ("SELECT 1 AS a b", 14),
            ("SELECT a, b c d", 14),
            ("SELECT 1; SELECT 2 3;", 19),
            ("SELECT ()", 8),
            ("SELECT (", 8),
            ("SELECT (1", 9),
            ("SELECT ((1)", 11),
            ("SELECT (1))", 10),
            ("SELECT 1)", 8),
            ("SELECT )", 7),
            ("SELECT 1, )", 10),
            ("SELECT 1 a)", 10),
            ("SELECT 1 AS a)", 13),
            ("SELECT (1 2)", 10),
            ("SELECT (1 a)", 10),
            ("SELECT (a b)", 10),
            ("SELECT (a 1)", 10),
            ("SELECT ((1) 2)", 12),
            ("SELECT (1) 2", 11),
            ("SELECT (1) a b", 13),
            ("SELECT (1) AS", 13),
            ("SELECT (,1)", 8),
            ("SELECT (;", 8),
            ("SELECT (1;", 9),
            ("SELECT (1);SELECT (2", 20),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    fn aconst(val: Option<a_const::Val>, location: i32) -> Node {
        Node {
            node: Some(node::Node::AConst(AConst {
                isnull: val.is_none(),
                location,
                val,
            })),
        }
    }

    fn sval(sval: &str) -> Option<a_const::Val> {
        Some(a_const::Val::Sval(PgString { sval: sval.into() }))
    }

    fn fval(fval: &str) -> Option<a_const::Val> {
        Some(a_const::Val::Fval(Float { fval: fval.into() }))
    }

    fn bsval(bsval: &str) -> Option<a_const::Val> {
        Some(a_const::Val::Bsval(BitString {
            bsval: bsval.into(),
        }))
    }

    fn ival(ival: i32) -> Option<a_const::Val> {
        Some(a_const::Val::Ival(Integer { ival }))
    }

    fn boolval(boolval: bool) -> Option<a_const::Val> {
        Some(a_const::Val::Boolval(Boolean { boolval }))
    }

    fn param(number: i32, location: i32) -> Node {
        Node {
            node: Some(node::Node::ParamRef(ParamRef { number, location })),
        }
    }

    /// The byte offset of the first `needle` in `sql`, as a tree location.
    fn at(sql: &str, needle: &str) -> i32 {
        let offset = sql.find(needle).expect("needle is in the SQL");
        i32::try_from(offset).expect("small offset")
    }

    /// One `SELECT` whose targets are `(value, alias, needle)`: each target
    /// and its value start at `needle`.
    fn one_select(
        sql: &str,
        targets: &[(Option<a_const::Val>, &str, &str)],
    ) -> protobuf::ParseResult {
        let targets = targets
            .iter()
            .map(|(val, name, needle)| {
                target(aconst(val.clone(), at(sql, needle)), name, at(sql, needle))
            })
            .collect();
        protobuf::ParseResult {
            version: 170004,
            stmts: vec![select(targets, 0, 0)],
        }
    }

    /// Constants, each value as the oracle prints it (`dump-ast`; the
    /// corpus gate compares many more in corpus/sql/m2b/values.sql).
    #[test]
    fn constant_values_match_the_oracle_dump() {
        let sql = "SELECT 'a''b', E'\\x41\\n', $t$x$$y$t$, U&'d!0061t' UESCAPE '!' AS u, 'p'\n'q'";
        assert_eq!(
            tree(sql),
            Ok(one_select(
                sql,
                &[
                    (sval("a'b"), "", "'a"),
                    (sval("A\n"), "", "E'"),
                    (sval("x$$y"), "", "$t$"),
                    (sval("dat"), "u", "U&"),
                    (sval("pq"), "", "'p'"),
                ]
            ))
        );
        let sql = "SELECT 2147483648, 0x1F, 1_000.5_0, 0x8000_0000, .25, B'12', X'G', b'1'\n'0'";
        assert_eq!(
            tree(sql),
            Ok(one_select(
                sql,
                &[
                    (fval("2147483648"), "", "2147"),
                    (ival(31), "", "0x1F"),
                    (fval("1_000.5_0"), "", "1_000"),
                    (fval("0x8000_0000"), "", "0x8"),
                    (fval(".25"), "", ".25"),
                    (bsval("b12"), "", "B'"),
                    (bsval("xG"), "", "X'"),
                    (bsval("b10"), "", "b'"),
                ]
            ))
        );
        let sql = "SELECT TRUE, false AS f, NULL n";
        assert_eq!(
            tree(sql),
            Ok(one_select(
                sql,
                &[
                    (boolval(true), "", "TRUE"),
                    (boolval(false), "f", "false"),
                    (None, "n", "NULL"),
                ]
            ))
        );
    }

    /// `$n` is a ParamRef with the number scan.l computed: no range check.
    #[test]
    fn params_match_the_oracle_dump() {
        let sql = "SELECT $0, $1 AS a, $2147483648 b, ($4294967296)";
        let expected = protobuf::ParseResult {
            version: 170004,
            stmts: vec![select(
                vec![
                    target(param(0, 7), "", 7),
                    target(param(1, 11), "a", 11),
                    target(param(i32::MIN, 20), "b", 20),
                    target(param(0, 36), "", 35),
                ],
                0,
                0,
            )],
        };
        assert_eq!(tree(sql), Ok(expected));
    }

    /// Quoted names keep their case, `U&` names are decoded and then cut,
    /// unquoted names are downcased (ASCII only) and cut to 63 bytes.
    #[test]
    fn name_values_match_the_oracle_dump() {
        let a64 = "A".repeat(64);
        let a63 = "a".repeat(63);
        let u = format!("U&\"{}\\00e9bcd\"", "a".repeat(60));
        let sql = format!(
            "SELECT \"Quoted\", \"a\"\"b\" \"Y\", ÉCOLE AS U&\"!0041\" UESCAPE '!', {a64}, {u}"
        );
        let cut = format!("{}éb", "a".repeat(60));
        let expected = protobuf::ParseResult {
            version: 170004,
            stmts: vec![select(
                vec![
                    target(col("Quoted", 7), "", 7),
                    target(col("a\"b", 17), "Y", 17),
                    target(col("École", 29), "A", 29),
                    target(col(&a63, at(&sql, &a64)), "", at(&sql, &a64)),
                    target(col(&cut, at(&sql, "U&\"aaa")), "", at(&sql, "U&\"aaa")),
                ],
                0,
                0,
            )],
        };
        assert_eq!(tree(&sql), Ok(expected));
    }

    /// The `UESCAPE` peek runs on the stream with comments, as in
    /// libpg_query (patch 04): a comment before `UESCAPE` leaves it the bare
    /// label "uescape", so a string after it is a syntax error at the
    /// string; a comment after it is the base_yylex error.
    #[test]
    fn comments_block_the_uescape_clause() {
        let sql = "SELECT U&'x' UESCAPE /* c */ '!'";
        assert_eq!(
            parse(sql),
            Err(Error::Syntax {
                message: "UESCAPE must be followed by a simple string literal".into(),
                offset: 21,
            })
        );
        for (sql, offset) in [
            ("SELECT U&'x' /* c */ UESCAPE '!'", 29),
            ("SELECT U&'x' -- ccc\n UESCAPE '!'", 29),
        ] {
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: "syntax error at or near \"'!'\"".into(),
                    offset,
                }),
                "{sql:?}"
            );
        }
        let sql = "SELECT U&'x' /* c */ UESCAPE";
        assert_eq!(
            tree(sql),
            Ok(one_select(sql, &[(sval("x"), "uescape", "U&")]))
        );
        let sql = "SELECT U&'!0041' UESCAPE '!' /* c */ a";
        assert_eq!(tree(sql), Ok(one_select(sql, &[(sval("A"), "a", "U&")])));
    }

    fn set_to_default(location: i32) -> Node {
        Node {
            node: Some(node::Node::SetToDefault(Box::new(
                crate::protobuf::SetToDefault {
                    location,
                    ..Default::default()
                },
            ))),
        }
    }

    /// Keywords as names, as the oracle prints them (`dump-ast`; the corpus
    /// gate compares many more in corpus/sql/m2c/keyword_names.sql): a
    /// ColId keyword is a column reference, any keyword is an `AS` label, a
    /// `BARE_LABEL` keyword is a bare label (AND only when the target ends
    /// right after it), each named by its lowercase kwlist.h name; `DEFAULT`
    /// is a `SetToDefault`.
    #[test]
    fn keyword_names_match_the_oracle_dump() {
        let sql = "SELECT ABORT, Int AS AS, 1 Between, DEFAULT, (default) x, 2 and";
        let expected = protobuf::ParseResult {
            version: 170004,
            stmts: vec![select(
                vec![
                    target(col("abort", 7), "", 7),
                    target(col("int", 14), "as", 14),
                    target(int(1, 25), "between", 25),
                    target(set_to_default(36), "", 36),
                    target(set_to_default(46), "x", 45),
                    target(int(2, 58), "and", 58),
                ],
                0,
                0,
            )],
        };
        assert_eq!(tree(sql), Ok(expected));
    }

    /// Keyword-name inputs the oracle rejects (corpus/negative/m2c), each a
    /// syntax error at the token PostgreSQL names.
    #[test]
    fn keyword_name_negatives_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT nulls first", 7),
            ("SELECT without time zone", 7),
            ("SELECT format json", 7),
            ("SELECT 1::a(format json)", 12),
            ("SELECT (nulls first)", 8),
            ("SELECT a, nulls first", 10),
            ("SELECT 1 nulls first", 9),
            ("SELECT 1 AS nulls first", 12),
            ("SELECT 1 AS +", 12),
            ("SELECT 1 AS (", 12),
            ("SELECT 1 from", 13),
            ("SELECT a from;", 13),
            ("SELECT abort 1", 13),
            ("SELECT 1 abort b", 15),
            ("SELECT abort abort 1", 19),
            ("SELECT 1 not b", 13),
            ("SELECT 1 AS from 'x'", 17),
            ("SELECT (abort b)", 14),
            ("SELECT default 'x'", 15),
            ("SELECT default $1", 15),
            ("SELECT 1::a(abort b)", 18),
            // M2c-12: nothing continues a labeled target or `*`; keywords
            // that start nothing; a clause keyword with nothing after it.
            ("SELECT 1 AS a AS b", 14),
            ("SELECT 1 abort abort", 15),
            ("SELECT * isnull", 9),
            ("SELECT and", 7),
            ("SELECT left", 11),
            ("SELECT left.a", 11),
            ("SELECT from", 11),
            ("SELECT from 'x'", 12),
            ("SELECT 1, from t", 10),
            ("SELECT 1 where", 14),
            ("SELECT 1 day", 9),
            ("SELECT 1 format json", 9),
            ("SELECT (*)", 8),
            ("SELECT a..b", 8),
            ("SELECT a]", 8),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// Values PostgreSQL rejects, in a form the lexer accepts: the decoders
    /// and the base_yylex peek reject them as syntax errors, wherever they
    /// are in the input (each checked with dump-ast; corpus/negative/m2b).
    #[test]
    fn invalid_values_are_syntax_errors() {
        for (sql, offset) in [
            ("SELECT U&'\\0000'", 10),
            ("SELECT U&'\\00G0'", 10),
            ("SELECT U&'\\D800'", 15),
            ("SELECT U&'\\+110000'", 10),
            ("SELECT U&\"\\0000\"", 10),
            ("SELECT U&'!0000' UESCAPE '!'", 10),
            ("SELECT U&'x' UESCAPE 1", 21),
            ("SELECT U&'x' UESCAPE U&'!'", 21),
            ("SELECT U&'x' UESCAPE 'a'", 21),
            ("SELECT U&'x' UESCAPE '!!'", 21),
            ("SELECT U&'x' UESCAPE", 20),
            ("SELECT 1; SELECT U&'\\0000'", 20),
            ("SELECT 'x'::int, U&'\\0000'", 20),
            ("SELECT U&'x' UESCAPE '!' '!'", 25),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Syntax at byte {offset}: {result:?}"
            );
        }
    }

    /// Outside the seed grammar, input that PostgreSQL may accept is
    /// Unsupported (never Syntax, never Ok) at the first token not handled.
    #[test]
    fn outside_the_seed_grammar_is_unsupported() {
        for (sql, offset) in [
            ("SELEC 2", 0),
            ("1", 0),
            ("( ;", 0),
            ("\"N\"'x'", 0),
            ("VALUES (1)", 0),
            ("SELECT * FROM t", 9),
            ("SELECT a.b(c) OVER ()", 14),
            ("SELECT 'x'::text FROM t", 17),
            ("SELECT a FROM t", 9),
            // M2e-7 built `(1, 2)` (an XML call in it was Unsupported until
            // M2e-9).
            ("SELECT (1, 2) FROM t", 14),
            ("SELECT (1 AS a)", 10),
            ("SELECT (1)(2)", 10),
            ("SELECT (SELECT 1 FROM t)", 17),
            ("SELECT (1 + 2) FROM t", 15),
            // A call (M2e-2) and then a FROM clause (it was an XML call in
            // the arguments until M2e-9), and OVER after a call (M3).
            // (`a(b) + 1` is below: two nodes high.)
            ("SELECT a(b) FROM t", 12),
            ("SELECT a(b, c) FROM t", 15),
            ("SELECT a() OVER ()", 11),
            ("SELECT a(b) OVER w", 12),
            // Keywords that start another construct, or may continue the
            // expression, are not built yet.
            // (M2e-5 built `current_date`, which was here, and M2e-9
            // `xmlconcat(a)`, now Unsupported at the FROM after it.)
            ("SELECT xmlconcat(a) FROM t", 20),
            ("SELECT 1 collate \"C\" + f(a) OVER ()", 28),
            ("SELECT 1 abort from t", 15),
        ] {
            for (name, result) in [
                ("parse", parse(sql)),
                (
                    "parse_with_options",
                    parse_with_options(sql, ParserOptions { max_depth: 1 }),
                ),
            ] {
                assert!(
                    matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                    "{name}({sql:?}) must be Unsupported at byte {offset}: {result:?}"
                );
            }
        }
        // Trees two nodes high (an A_Expr over an IN list, a cast or a
        // call), Unsupported at the FROM after them, so at the default
        // max_depth only: at max_depth 1 each is RecursionLimit before the
        // FROM. Until M2e-9 an XML call in them was Unsupported at its `(`
        // first, and M2e-8 built IN over a subquery (two nesting levels).
        for (sql, offset) in [
            ("SELECT 1 in (2), 3 FROM t", 19),
            ("SELECT a::int in (1) FROM t", 21),
            ("SELECT (a).b in (1) FROM t", 20),
            ("SELECT -1 in (2) FROM t", 17),
            ("SELECT a(b) + 1 FROM t", 16),
            ("SELECT 1 not in (b) FROM t", 20),
            ("SELECT 1 in (1) FROM t", 16),
            ("SELECT 1 not in (b, c) FROM t", 23),
            ("SELECT 1; SELECT 'x'::int in (1) FROM t; SELECT 1 1", 33),
        ] {
            let result = parse(sql);
            assert!(
                matches!(&result, Err(Error::Unsupported { offset: o, .. }) if *o == offset),
                "parse({sql:?}) must be Unsupported at byte {offset}: {result:?}"
            );
        }
    }

    /// `SELECT ` and then `depth` nested parentheses around `1`.
    fn nested_parens(depth: usize) -> String {
        format!("SELECT {}1{}", "(".repeat(depth), ")".repeat(depth))
    }

    /// The tree pg_query 6.1.1 gives for [`nested_parens`]: the `1` at byte
    /// `7 + depth`, the target at the outermost '(' (oracle side:
    /// tests/seed_grammar.rs `nested_parens_match_the_oracle`).
    fn nested_parens_tree(depth: usize) -> protobuf::ParseResult {
        let inner = i32::try_from(7 + depth).expect("small depth");
        protobuf::ParseResult {
            version: 170004,
            stmts: vec![select(vec![target(int(1, inner), "", 7)], 0, 0)],
        }
    }

    /// The thread stack the depth tests run on. Measured (M2a-9, debug
    /// build, aarch64 macOS, rustc 1.100): exactly `max_depth` (256) nested
    /// parentheses need between 96 and 128 KiB, about 400 bytes a level, so
    /// this is twice the need.
    const SMALL_STACK: usize = 256 * 1024;

    fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(f)
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked")
    }

    /// 10^5 nested parentheses fail cleanly at the bound on a small stack:
    /// the parser never recurses past `max_depth`, so the stack cannot
    /// overflow. Without the bound this thread overflows its stack and the
    /// test process aborts.
    #[test]
    fn deep_parens_are_a_recursion_limit_on_a_small_stack() {
        let result = on_small_stack(|| parse(&nested_parens(100_000)));
        assert_eq!(
            result,
            Err(Error::RecursionLimit {
                limit: 256,
                offset: 7 + 256
            })
        );
    }

    /// Exactly `max_depth` nested parentheses are the oracle's tree; one
    /// more is RecursionLimit at the '(' past the bound.
    #[test]
    fn parens_exactly_max_depth_deep_parse_and_one_more_does_not() {
        let max = ParserOptions::default().max_depth;
        assert_eq!(max, 256);
        let at_bound = on_small_stack(move || tree(&nested_parens(max)));
        assert_eq!(at_bound, Ok(nested_parens_tree(max)));
        let over = on_small_stack(move || parse(&nested_parens(max + 1)));
        assert_eq!(
            over,
            Err(Error::RecursionLimit {
                limit: max,
                offset: 7 + max
            })
        );
    }

    /// The bound is `ParserOptions::max_depth` paren levels, counted from
    /// the expression's own level, and it is released when a level closes:
    /// siblings and later statements start again at zero.
    #[test]
    fn max_depth_counts_open_paren_levels() {
        for max_depth in [0, 1, 3] {
            let opts = ParserOptions { max_depth };
            assert_eq!(
                tree_with_options(&nested_parens(max_depth), opts),
                Ok(nested_parens_tree(max_depth)),
                "max_depth {max_depth}"
            );
            assert_eq!(
                parse_with_options(&nested_parens(max_depth + 1), opts),
                Err(Error::RecursionLimit {
                    limit: max_depth,
                    offset: 7 + max_depth
                }),
                "max_depth {max_depth}"
            );
        }
        let opts = ParserOptions { max_depth: 2 };
        let siblings = "SELECT ((1)), ((2)) AS b, ((c)); SELECT ((3)), ((4))";
        let both = tree_with_options(siblings, opts).expect("each level closes");
        assert_eq!(both.stmts.len(), 2);
        assert_eq!(parse_with_options(siblings, opts), parse(siblings));
        assert_eq!(
            parse_with_options("SELECT ((1)), (((2)))", opts),
            Err(Error::RecursionLimit {
                limit: 2,
                offset: 16
            })
        );
    }

    /// The whole input is lexed before any statement is looked at, so an
    /// invalid token anywhere stays a lexer error, not Unsupported.
    #[test]
    fn lexer_errors_come_before_unsupported() {
        for sql in [
            "SELECT 'unterminated",
            "SELECT 1; SELECT 'unterminated",
            "/* unterminated",
            "; $$never closed",
            "SELECT 1 \0",
            "\0",
        ] {
            let result = parse(sql);
            assert!(
                matches!(
                    result,
                    Err(Error::Syntax { .. } | Error::Unterminated { .. })
                ),
                "parse({sql:?}) must fail in the lexer: {result:?}"
            );
        }
    }

    /// parse() and parse_with_options() return the wrapper, and its
    /// `protobuf` field is the tree on its own: the shape everydb reads as
    /// `pg_query::parse(sql)?.protobuf.stmts`.
    #[test]
    fn parse_returns_the_wrapper_around_the_tree() {
        let sql = "SELECT 1, a AS b; select x";
        let expected = tree(sql).expect("seed grammar parses");
        assert_eq!(expected.version, 170004);
        assert_eq!(expected.stmts.len(), 2);
        let wrapped = parse(sql).expect("seed grammar parses");
        assert_eq!(wrapped.protobuf.stmts, expected.stmts);
        assert_eq!(
            wrapped,
            ParseResult {
                protobuf: expected.clone()
            }
        );
        assert_eq!(
            parse_with_options(sql, ParserOptions::default()),
            Ok(ParseResult { protobuf: expected })
        );
        assert_eq!(
            parse(""),
            Ok(ParseResult {
                protobuf: empty_tree()
            })
        );
    }
}
