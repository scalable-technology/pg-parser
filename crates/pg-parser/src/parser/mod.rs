//! PostgreSQL 17 SQL parser entry points.
//!
//! [`parse`] returns [`ParseResult`], whose `protobuf` field is the
//! `pg_query.proto` tree, as `pg_query::parse` returns it. The parser covers
//! PostgreSQL 17.4 SQL (queries, DML, DDL, and utility statements), including:
//!
//! - `SELECT [target [, target]*]`, where a target is `*` (a `ColumnRef`
//!   with one `A_Star`, M2c-9) or an expression with an optional
//!   `AS alias` (`ColLabel`: a name or any keyword) or bare `alias`
//!   (`BareColLabel`: a name or a `BARE_LABEL` keyword). SELECT also takes
//!   set operations, ORDER BY, LIMIT, OFFSET, FETCH and row locks;
//! - named windows and OVER specifications, including frames;
//! - WITH, INSERT, UPDATE, DELETE and MERGE, including RETURNING;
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
//!     and `OVERLAPS` (`parser/array_row.rs`), SELECT subqueries
//!     (`parser/sublink.rs`), the XML functions (`parser/xml.rs`)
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
mod cte;
mod ddl;
mod dml;
mod expr;
mod from;
mod func;
mod indirection;
mod json;
mod json_table;
mod merge;
mod names;
mod operators;
mod select;
mod sort;
mod special;
mod sqlfunc;
mod sublink;
mod typename;
mod window;
mod xml;
mod xmltable;

use self::select::SELECT_CLAUSES;
use crate::error::{Error, Result};
use crate::lexer::{tokenize_with_comments, Token, TokenKind};
use crate::lookahead;
use crate::nodes::Context;
use crate::protobuf::{self, Node, RawStmt, Token as PgToken};
use crate::values::{escapes, strings, unicode};
use crate::PG_VERSION_NUM;

/// What [`parse`] returns: the shape of `pg_query::ParseResult` (6.1.1).
///
/// [`protobuf`](Self::protobuf) is the `pg_query.proto` tree, equal to
/// `pg_query::parse(sql)?.protobuf`, so `parse(sql)?.protobuf.stmts` reads
/// the same as with pg_query. When the `deparse` feature is enabled (the
/// default), render it back to SQL with `ParseResult::deparse`.
///
/// Use [`ParseResult::new`] to wrap an existing tree. Code outside this crate
/// cannot build the non-exhaustive struct with a literal:
///
/// ```compile_fail,E0639
/// let _ = pg_parser::ParseResult {
///     protobuf: pg_parser::protobuf::ParseResult::default(),
/// };
/// ```
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct ParseResult {
    /// The `pg_query.proto` parse tree.
    pub protobuf: protobuf::ParseResult,
}

impl ParseResult {
    /// Wrap an existing raw parse tree.
    ///
    /// The second argument accepts the stderr string used by pg_query 6.1.1.
    /// This wrapper keeps only the tree.
    ///
    /// ```
    /// let tree = pg_parser::parse("SELECT 1")?.protobuf;
    /// let result = pg_parser::ParseResult::new(tree, String::new());
    /// assert_eq!(result.protobuf.stmts.len(), 1);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn new(protobuf: protobuf::ParseResult, _stderr: String) -> Self {
        Self { protobuf }
    }

    /// Return the distinct table names reported by pg_query 6.1.1, in sorted order.
    ///
    /// The reference walk visits a subset of the tree and skips names matching a
    /// common table expression it has already visited.
    ///
    /// ```
    /// let result = pg_parser::parse("SELECT * FROM public.items")?;
    /// assert_eq!(result.tables(), ["public.items"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn tables(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).tables(None)
    }

    /// Return the distinct tables read in the reference walker’s SELECT context, in sorted order.
    ///
    /// ```
    /// let result = pg_parser::parse("UPDATE dst SET x = src.x FROM src")?;
    /// assert_eq!(result.select_tables(), ["src"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn select_tables(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).tables(Some(Context::Select))
    }

    /// Return the distinct tables modified by DML, in sorted order.
    ///
    /// ```
    /// let result = pg_parser::parse("UPDATE dst SET x = src.x FROM src")?;
    /// assert_eq!(result.dml_tables(), ["dst"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn dml_tables(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).tables(Some(Context::DML))
    }

    /// Return the distinct tables reported in a DDL context, in sorted order.
    ///
    /// ```
    /// let result = pg_parser::parse("DROP TABLE public.items")?;
    /// assert_eq!(result.ddl_tables(), ["public.items"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn ddl_tables(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).tables(Some(Context::DDL))
    }

    /// Return the distinct common table expression names, in sorted order.
    ///
    /// ```
    /// let result = pg_parser::parse("WITH src AS (SELECT 1) SELECT * FROM src")?;
    /// assert_eq!(result.cte_names(), ["src"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn cte_names(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).ctes()
    }

    /// Return the distinct function names reported by pg_query 6.1.1, in sorted order.
    ///
    /// The reference walk visits a subset of the tree.
    ///
    /// ```
    /// let result = pg_parser::parse("SELECT util.f(1)")?;
    /// assert_eq!(result.functions(), ["util.f"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn functions(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).functions(None)
    }

    /// Return the distinct function names from calls, in sorted order.
    ///
    /// ```
    /// let result = pg_parser::parse("CALL util.f(1)")?;
    /// assert_eq!(result.call_functions(), ["util.f"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn call_functions(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).functions(Some(Context::Call))
    }

    /// Return the distinct function names from DDL, in sorted order.
    ///
    /// The reference uses the first part of a qualified DDL function name.
    ///
    /// ```
    /// let result = pg_parser::parse("DROP FUNCTION util.f()")?;
    /// assert_eq!(result.ddl_functions(), ["util"]);
    /// # Ok::<(), pg_parser::Error>(())
    /// ```
    pub fn ddl_functions(&self) -> Vec<String> {
        crate::compat::references(&self.protobuf).functions(Some(Context::DDL))
    }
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
    /// - the `(` of a subquery (M2e-8) or CTE body (M3b);
    /// - the `(` of `DISTINCT ON`, `ROLLUP`, `CUBE` and `GROUPING SETS`
    ///   (M3a-1);
    /// - the `(` of an XML function (M2e-9) and of a SQL/JSON function,
    ///   and of a `RETURNING` type's modifiers (M2e-10, M2e-11).
    ///
    /// Some forms open extra levels, because one level of them costs more
    /// stack than `max_depth` levels allow on 256 KiB (decision D-c): `IN`
    /// and `ANY`/`SOME`/`ALL` over a subquery (`a IN (SELECT ...)`, its `(`
    /// opens one more level), `json_array(SELECT ...)`, and scalar
    /// subqueries. CTE bodies and nested DML statements charge extra levels
    /// for their statement frames. And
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
/// assert!(parse("SELECT f(1) OVER ()").is_ok());
/// assert_eq!(parse("SELECT a FROM s.t AS x, (SELECT 1) y").map(|r| r.protobuf.stmts.len()), Ok(1));
/// assert!(parse("SELECT a FROM t WINDOW w AS ()").is_ok());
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
    let mut stmts = Vec::new();
    Parser::new(sql, &base, opts.max_depth).stmtmulti(|stmt, stmt_location, stmt_len| {
        stmts.push(RawStmt {
            stmt: Some(Box::new(stmt)),
            stmt_location,
            stmt_len,
        });
    })?;
    Ok(ParseResult {
        protobuf: protobuf::ParseResult {
            version: PG_VERSION_NUM as i32,
            stmts,
        },
    })
}

/// The `(stmt_location, stmt_len)` of each `RawStmt` that [`parse`] returns
/// for `sql`, with the same errors, for `split_with_parser`.
///
/// Each statement is parsed in full, so it is checked exactly as [`parse`]
/// checks it, and then dropped before the next one is read: at most one
/// statement's tree is in memory, not the whole script's.
pub(crate) fn parse_stmt_spans(sql: &str) -> Result<Vec<(i32, i32)>> {
    crate::input::reject_nul(sql)?;
    crate::input::reject_oversized(sql)?;
    let base = base_tokens(sql)?;
    let mut spans = Vec::new();
    Parser::new(sql, &base, ParserOptions::default().max_depth).stmtmulti(
        |stmt, stmt_location, stmt_len| {
            drop(stmt);
            spans.push((stmt_location, stmt_len));
        },
    )?;
    Ok(spans)
}

/// Validate a PL/pgSQL expression (`RAW_PARSE_PLPGSQL_EXPR`, PG17
/// `gram.y:17397`): `opt_distinct_clause opt_target_list from_clause
/// where_clause group_clause having_clause window_clause opt_sort_clause
/// opt_select_limit opt_for_locking_clause`.
///
/// Unlike top-level `SELECT`, this rejects `INTO`, set operations
/// (`UNION`/`INTERSECT`/`EXCEPT`), and `FOR <lock>` before
/// `LIMIT`/`OFFSET`/`FETCH`.
#[cfg(feature = "plpgsql")]
pub(crate) fn parse_plpgsql_expr(sql: &str) -> Result<()> {
    let wrapped = format!("SELECT {sql}");
    crate::input::reject_nul(&wrapped)?;
    crate::input::reject_oversized(&wrapped)?;
    let base = base_tokens(&wrapped)?;
    Parser::new(&wrapped, &base, ParserOptions::default().max_depth).parse_plpgsql_expr_body()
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
    let mut tokens = tokenize_with_comments(sql)?;
    lookahead::apply(&mut tokens);
    let mut unicode = Vec::new();
    // Steps 3 and 4 compact `tokens` in place, with no second Vec. The token
    // read at `at` moves down to `kept`, and `kept <= at`, so every slot in
    // `kept..at` is a dropped comment or a taken `UESCAPE` clause; the
    // `UESCAPE` peek reads only from `at` on, which nothing has moved yet.
    let mut kept = 0;
    let mut at = 0;
    while let Some(token) = tokens.get(at) {
        let mut next = at + 1;
        match token.kind {
            TokenKind::SqlComment | TokenKind::CComment => {
                at = next;
                continue;
            }
            TokenKind::UnicodeStringLiteral | TokenKind::UnicodeQuotedIdent => {
                let clause = lookahead::unicode_escape(&tokens, at, |t| sconst_value(sql, t))?;
                let (text, start) = (token.text(sql), token.span.start);
                let value = if token.kind == TokenKind::UnicodeStringLiteral {
                    unicode::usconst(text, clause.escape, start)?
                } else {
                    unicode::uident(text, clause.escape, start)?
                };
                unicode.push((kept, value));
                next += clause.consumed;
            }
            _ => {}
        }
        tokens.swap(kept, at);
        kept += 1;
        at = next;
    }
    tokens.truncate(kept);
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
    /// Depth of the INSERT source whose SELECT may end at ON or RETURNING.
    insert_source: Option<usize>,
    /// Depth of a view or CTAS query that can end at a WITH suffix.
    query_with_suffix: Option<usize>,
    /// Estimated bytes added by copying multi-column assignment sources.
    assignment_copies: usize,
    /// The token indexes where the operand that parser/operators.rs's loop
    /// pushed last starts and ends: with [`Parser::last_cast`], how
    /// the parser tells in O(1) whether an expression is one `c_expr`
    /// (for instance a JSON key or an OFFSET before ROWS).
    last_operand: (usize, usize),
    /// The token index right after the `:: Typename` cast that ended last
    /// (parser/typename.rs, [`Parser::finish_cast`]; not a `CAST(...)`).
    last_cast: usize,
    /// The token index a FROM function table's `func_expr_windowless`
    /// starts at, while parser/from.rs reads it (M3a-4): the call or
    /// SQL/JSON aggregate that starts there ends at its `)`, with no
    /// typed-literal value, WITHIN GROUP, FILTER or OVER after it
    /// (parser/typename.rs, parser/func.rs, parser/json.rs). There each of
    /// those is an alias or a syntax error (the oracle: `FROM f() over (w)`
    /// is the alias `over (w)`, `FROM f(1) 'x'` a syntax error at `'x'`).
    windowless: Option<usize>,
}

impl<'a> Parser<'a> {
    /// A cursor at the first of `base`'s tokens.
    fn new(sql: &'a str, base: &'a BaseTokens, max_depth: usize) -> Self {
        Self {
            sql,
            tokens: &base.tokens,
            unicode: &base.unicode,
            pos: 0,
            depth: 0,
            max_depth,
            height: 0,
            subquery: None,
            c_expr_at: None,
            json_query: None,
            insert_source: None,
            query_with_suffix: None,
            assignment_copies: 0,
            last_operand: (usize::MAX, usize::MAX),
            last_cast: usize::MAX,
            windowless: None,
        }
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    fn eat_keyword(&mut self, id: PgToken) -> bool {
        let present = self.peek().is_some_and(|t| is_keyword(t, id));
        if present {
            self.bump();
        }
        present
    }

    fn require_keyword(&mut self, id: PgToken) -> Result<&'a Token> {
        let token = self.peek();
        token
            .filter(|_| self.eat_keyword(id))
            .ok_or_else(|| self.syntax(token))
    }

    fn eat_kind(&mut self, kind: TokenKind) -> bool {
        let present = self.peek().is_some_and(|t| t.kind == kind);
        if present {
            self.bump();
        }
        present
    }

    fn require_kind(&mut self, kind: TokenKind) -> Result<&'a Token> {
        let token = self.peek();
        token
            .filter(|_| self.eat_kind(kind))
            .ok_or_else(|| self.syntax(token))
    }

    fn checked_height(&self, at: &Token, height: usize) -> Result<usize> {
        if height > self.max_depth {
            return Err(self.recursion_limit(at));
        }
        Ok(height)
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

    /// Charge extra levels where a recursive statement retains more than
    /// one bracket's worth of reader frames.
    fn enter_levels(&mut self, token: &Token, levels: usize) -> Result<()> {
        if levels > self.max_depth.saturating_sub(self.depth) {
            return Err(self.recursion_limit(token));
        }
        self.depth += levels;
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

    /// The statement list, as gram.y's `stmtmulti` builds it, handed to
    /// `each` one statement at a time as `(stmt, stmt_location, stmt_len)`:
    /// - the first statement starts at 0, each later one right after the `;`
    ///   before it (`@2 + 1`), so its text includes leading space and comments;
    /// - the first `;` after a statement sets its `stmt_len` (`updateRawStmtEnd`
    ///   ignores later ones), and the last statement keeps 0 if no `;` follows;
    /// - empty statements make no `RawStmt`.
    ///
    /// The first `;` after a statement is the token the cursor is at when
    /// [`Parser::parse_stmt`] returns, if that is a `;`: any other token
    /// starts the next statement, so no `;` comes before it.
    fn stmtmulti(&mut self, mut each: impl FnMut(Node, i32, i32)) -> Result<()> {
        let mut stmt_location = 0usize;
        while let Some(token) = self.peek() {
            if token.kind == TokenKind::Semicolon {
                stmt_location = token.span.end;
                self.bump();
                continue;
            }
            let stmt = self.parse_stmt(token)?;
            let location = offset_i32(stmt_location)?;
            let len = match self.peek() {
                Some(end) if end.kind == TokenKind::Semicolon => {
                    offset_i32(end.span.start)? - location
                }
                _ => 0,
            };
            each(stmt, location, len);
        }
        Ok(())
    }

    /// One statement starting at `token`. On success the cursor is at the `;`
    /// that ends it, or at the end of input.
    ///
    /// Each statement start goes to the module that reads it:
    /// `SELECT`, `VALUES`, `TABLE`, `WITH`, `WITH_LA` and `(` to
    /// parser/select.rs ([`Parser::parse_select_stmt`]); `INSERT`, `UPDATE`
    /// and `DELETE` to parser/dml.rs ([`Parser::parse_dml_stmt`]); `MERGE`
    /// to parser/merge.rs ([`Parser::parse_merge_stmt`]); every other
    /// statement to parser/ddl/mod.rs ([`Parser::parse_ddl_stmt`]).
    fn parse_stmt(&mut self, token: &'a Token) -> Result<Node> {
        match stmt_start(token) {
            Some(Start::Select) => self.parse_select_stmt(token),
            Some(Start::Dml) => self.parse_dml_stmt(token).map(|stmt| *stmt),
            Some(Start::Merge) => self.parse_merge_stmt(token).map(|stmt| *stmt),
            None => self.parse_ddl_stmt(token),
        }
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

/// The module that reads a statement starting at a token
/// ([`Parser::parse_stmt`]).
enum Start {
    /// parser/select.rs: `SELECT`, `VALUES`, `TABLE`, `WITH`, `WITH_LA`, `(`.
    Select,
    /// parser/dml.rs: `INSERT`, `UPDATE`, `DELETE`.
    Dml,
    /// parser/merge.rs: `MERGE`.
    Merge,
}

/// Which module reads a statement that starts at `token`, if one does.
fn stmt_start(token: &Token) -> Option<Start> {
    match token.kind {
        TokenKind::LParen => Some(Start::Select),
        TokenKind::Keyword { token: id, .. } => match id {
            PgToken::Select
            | PgToken::Values
            | PgToken::Table
            | PgToken::With
            | PgToken::WithLa => Some(Start::Select),
            PgToken::Insert | PgToken::Update | PgToken::DeleteP => Some(Start::Dml),
            PgToken::Merge => Some(Start::Merge),
            _ => None,
        },
        _ => None,
    }
}

/// A keyword is matched by its token id, never by its text.
fn is_keyword(token: &Token, id: PgToken) -> bool {
    matches!(token.kind, TokenKind::Keyword { token, .. } if token == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::{
        a_const, node, AConst, BitString, Boolean, ColumnRef, Float, Integer, LimitOption,
        ParamRef, ResTarget, SelectStmt, SetOperation, String as PgString,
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

    #[test]
    fn non_keyword_statement_starts_are_syntax_errors() {
        for sql in ["SELEC 2", "1", "\"N\"'x'"] {
            let result = parse(sql);
            assert!(
                matches!(result, Err(Error::Syntax { offset: 0, .. })),
                "parse({sql:?}) must be Syntax at byte 0: {result:?}"
            );
        }
    }

    /// Unbuilt statement starts and expression continuations report the
    /// first token the parser did not handle.
    #[test]
    fn outside_the_seed_grammar_is_unsupported() {
        for (sql, offset) in [
            ("CREATE DOMAIN d int UNIQUE", 20),
            ("SELECT (1 AS a)", 10),
            ("SELECT (1)(2)", 10),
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
    /// `protobuf` field is the tree on its own: the shape `pg_query` callers
    /// read as `parse(sql)?.protobuf.stmts`.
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

    /// M3a-0 moved the target list to parser/select.rs and routed each
    /// statement start and clause keyword to its M3 module. Each module's
    /// entry keeps the error the parser gave for that input before (the
    /// variant, the offset and the message), so no input changes its result.
    /// Green on main (6e64376) before the move.
    #[test]
    fn statement_entries_keep_the_errors_of_before_m3() {
        // The clause keywords' syntax errors stay the target list's.
        for (sql, offset) in [("SELECT 1 FROM", 13), ("SELECT 1 window", 15)] {
            assert_eq!(
                parse(sql),
                Err(Error::Syntax {
                    message: "syntax error at end of input".into(),
                    offset,
                }),
                "parse({sql:?})"
            );
        }
    }
}
