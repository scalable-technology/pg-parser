//! PostgreSQL 17 SQL parser entry points.
//!
//! [`parse`] returns [`ParseResult`], whose `protobuf` field is the
//! `pg_query.proto` tree, as `pg_query::parse` returns it. The grammar is being rebuilt on these types one
//! slice at a time. Today (M2a-8, the seed grammar) it parses:
//!
//! - `SELECT [target [, target]*]`, where a target is an expression with an
//!   optional `AS alias` or bare `alias`;
//! - an expression is a decimal integer literal that fits `i32` (an `AConst`
//!   with `ival`), a bare name (a `ColumnRef` with one `String` field), or an
//!   expression in parentheses (M2a-9). Parentheses make no `Node`, as in
//!   PostgreSQL: the value keeps its own location, the target the location
//!   of its first token (the outermost `(`);
//! - a bare name (and an alias) is an unquoted, non-keyword ASCII identifier
//!   of at most 63 bytes, downcased as PostgreSQL downcases ASCII;
//! - any number of statements separated by `;`, with PostgreSQL's exact
//!   `stmt_location` / `stmt_len`.
//!
//! Input is rejected with [`Error::Syntax`] only where the oracle shows that
//! PostgreSQL rejects it. Anything else outside this grammar is
//! [`Error::Unsupported`] at the first token that could not be handled.
//!
//! Every recursive descent goes through one depth guard, which bounds it by
//! [`ParserOptions::max_depth`], so hostile nesting is
//! [`Error::RecursionLimit`], never a stack overflow.

use crate::error::{Error, Result};
use crate::lexer::{tokenize, Token, TokenKind};
use crate::protobuf::{
    self, a_const, node, AConst, ColumnRef, Integer, LimitOption, Node, RawStmt, ResTarget,
    SelectStmt, SetOperation, String as PgString, Token as PgToken,
};
use crate::PG_VERSION_NUM;

/// PostgreSQL truncates a longer identifier (`NAMEDATALEN - 1`); the seed
/// grammar does not, so a longer name is Unsupported.
const MAX_IDENT_BYTES: usize = 63;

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
    /// The unit is one nesting level: today one `(` that opens a
    /// parenthesized expression. An expression not inside parentheses is at
    /// level 0, so `SELECT` with exactly `max_depth` nested parentheses
    /// parses, and one more is `RecursionLimit` at the `(` past the bound.
    /// A level is released when it closes, so siblings do not add up. This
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
///   Input longer than `i32::MAX` bytes is a syntax error: the tree's
///   offsets are `i32`.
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
/// assert!(matches!(parse("SELECT 1 1"), Err(Error::Syntax { offset: 9, .. })));
/// assert!(matches!(parse("SELECT 'x'"), Err(Error::Unsupported { offset: 7, .. })));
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
    let tokens = tokenize(sql)?;
    let stmts = Parser {
        sql,
        tokens: &tokens,
        pos: 0,
        depth: 0,
        max_depth: opts.max_depth,
    }
    .parse_stmtmulti()?;
    Ok(ParseResult {
        protobuf: protobuf::ParseResult {
            version: PG_VERSION_NUM as i32,
            stmts,
        },
    })
}

/// A byte offset as the tree's `i32`. In range once `input::reject_oversized`
/// passed; checked again so no cast can wrap.
fn offset_i32(offset: usize) -> Result<i32> {
    i32::try_from(offset).map_err(|_| Error::Syntax {
        message: "byte offset exceeds PostgreSQL's i32 offset range".into(),
        offset,
    })
}

/// A cursor over the comment-free tokens of one input.
struct Parser<'a> {
    sql: &'a str,
    tokens: &'a [Token],
    pos: usize,
    /// Nesting levels open now (see [`Parser::enter`]).
    depth: usize,
    /// [`ParserOptions::max_depth`].
    max_depth: usize,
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
    /// that ends it, or at the end of input.
    fn parse_stmt(&mut self, token: &'a Token) -> Result<Node> {
        if is_keyword(token, PgToken::Select) {
            self.bump();
            return self.parse_select();
        }
        Err(self.unsupported(token, "statement"))
    }

    /// `SELECT [target [, target]*]`, after the `SELECT` keyword. An empty
    /// target list is valid PostgreSQL (`SELECT;`).
    fn parse_select(&mut self) -> Result<Node> {
        let mut target_list = Vec::new();
        if !self.at_stmt_end() {
            loop {
                let (target, has_alias) = self.parse_target()?;
                target_list.push(target);
                match self.peek() {
                    None => break,
                    Some(t) if t.kind == TokenKind::Semicolon => break,
                    Some(t) if t.kind == TokenKind::Comma => self.bump(),
                    Some(t) => return Err(self.after_target(t, has_alias)),
                }
            }
        }
        let select = SelectStmt {
            target_list,
            limit_option: LimitOption::Default.into(),
            op: SetOperation::SetopNone.into(),
            ..SelectStmt::default()
        };
        Ok(Node {
            node: Some(node::Node::SelectStmt(Box::new(select))),
        })
    }

    /// `expr [[AS] alias]` as a `ResTarget`, and whether it has an alias.
    fn parse_target(&mut self) -> Result<(Node, bool)> {
        let Some(token) = self.peek() else {
            // PostgreSQL: `SELECT 1,` is a syntax error at end of input.
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let val = self.parse_expr()?;

        let name = match self.peek() {
            Some(t) if is_keyword(t, PgToken::As) => {
                self.bump();
                match self.peek() {
                    Some(alias) => match self.bare_name(alias) {
                        Some(name) => {
                            self.bump();
                            Some(name)
                        }
                        // PostgreSQL: `SELECT 1 AS ,`, `SELECT 1 AS;`, `SELECT 1 AS 2`.
                        None if matches!(alias.kind, TokenKind::Comma | TokenKind::Semicolon)
                            || self.seed_integer(alias).is_some() =>
                        {
                            return Err(self.syntax(Some(alias)));
                        }
                        None => return Err(self.unsupported(alias, "alias after AS")),
                    },
                    // PostgreSQL: `SELECT 1 AS` is a syntax error at end of input.
                    None => return Err(self.syntax(None)),
                }
            }
            Some(t) => match self.bare_name(t) {
                Some(name) => {
                    self.bump();
                    Some(name)
                }
                None => None,
            },
            None => None,
        };
        let has_alias = name.is_some();
        let target = ResTarget {
            name: name.unwrap_or_default(),
            indirection: Vec::new(),
            val: Some(val),
            location,
        };
        Ok((
            Node {
                node: Some(node::Node::ResTarget(Box::new(target))),
            },
            has_alias,
        ))
    }

    /// `integer | name | '(' expr ')'`. Parentheses make no `Node`.
    ///
    /// The recursion (this and [`Parser::parse_paren_expr`]) passes only a
    /// `Box`: a `Node` is 584 bytes, and a debug frame holding a few of them
    /// costs kilobytes of stack per level. The `Node` is built in
    /// [`Parser::parse_atom`], a frame that is never part of the recursion.
    fn parse_expr(&mut self) -> Result<Box<Node>> {
        match self.peek() {
            Some(open) if open.kind == TokenKind::LParen => self.parse_paren_expr(open),
            token => self.parse_atom(token),
        }
    }

    /// An expression that is not parenthesized, at `token`.
    ///
    /// At the start of an expression the oracle rejects `,` (`SELECT ,1`,
    /// `SELECT (,1)`), `;` (`SELECT 1,;`, `SELECT (;`), `)` (`SELECT )`,
    /// `SELECT ()`) and the end of input (`SELECT 1,`, `SELECT (`).
    #[inline(never)]
    fn parse_atom(&mut self, token: Option<&Token>) -> Result<Box<Node>> {
        let Some(token) = token else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let node = if let Some(ival) = self.seed_integer(token) {
            node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(a_const::Val::Ival(Integer { ival })),
            })
        } else if let Some(sval) = self.bare_name(token) {
            node::Node::ColumnRef(ColumnRef {
                fields: vec![Node {
                    node: Some(node::Node::String(PgString { sval })),
                }],
                location,
            })
        } else if matches!(
            token.kind,
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::RParen
        ) {
            return Err(self.syntax(Some(token)));
        } else {
            return Err(self.unsupported(token, "expression"));
        };
        self.bump();
        Ok(Box::new(Node { node: Some(node) }))
    }

    /// `'(' expr ')'`, at the `(` token `open`, one nesting level deeper.
    ///
    /// After the inner expression the oracle rejects an integer or a name
    /// (`SELECT (1 2)`, `SELECT (1 a)`, `SELECT (a b)`, `SELECT ((1) 2)`), `;`
    /// (`SELECT (1;`) and the end of input (`SELECT (1`). Anything else may
    /// be valid (`,` makes a row, an operator, `.`, ...), so it is Unsupported.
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
    #[inline(never)]
    fn close_paren(&mut self, inner: Box<Node>) -> Result<Box<Node>> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::RParen => {
                self.bump();
                Ok(inner)
            }
            Some(t)
                if t.kind == TokenKind::Semicolon
                    || self.seed_integer(t).is_some()
                    || self.bare_name(t).is_some() =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token inside parentheses")),
            None => Err(self.syntax(None)),
        }
    }

    /// A token after a whole target that is not `,`, `;` or the end. The oracle
    /// rejects an integer there (`SELECT 1 1`, `SELECT a 1`, `SELECT 1 a 2`),
    /// a name after an alias (`SELECT 1 a b`, `SELECT 1 AS a b`) and `)` with
    /// no `(` open (`SELECT 1)`, `SELECT 1 a)`, `SELECT (1))`). Anything else
    /// may be valid (an operator, `FROM`, `::`, ...), so it is Unsupported.
    fn after_target(&self, token: &Token, has_alias: bool) -> Error {
        if token.kind == TokenKind::RParen
            || self.seed_integer(token).is_some()
            || (has_alias && self.bare_name(token).is_some())
        {
            self.syntax(Some(token))
        } else {
            self.unsupported(token, "token after a target")
        }
    }

    fn at_stmt_end(&self) -> bool {
        self.peek().is_none_or(|t| t.kind == TokenKind::Semicolon)
    }

    /// A decimal integer literal (digits only) that fits `i32`, so PostgreSQL
    /// makes it an `Integer` (leading zeros included: `007` is 7). Hex, octal,
    /// binary, underscores and overflow (a `Float`) are not the seed grammar.
    fn seed_integer(&self, token: &Token) -> Option<i32> {
        if token.kind != TokenKind::IntegerLiteral {
            return None;
        }
        let text = token.text(self.sql);
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.bytes().try_fold(0i32, |n, b| {
            n.checked_mul(10)?.checked_add(i32::from(b - b'0'))
        })
    }

    /// An unquoted, non-keyword, ASCII identifier of at most 63 bytes,
    /// downcased the way PostgreSQL downcases ASCII.
    fn bare_name(&self, token: &Token) -> Option<String> {
        if token.kind != TokenKind::Ident {
            return None;
        }
        let text = token.text(self.sql);
        if text.is_empty() || text.len() > MAX_IDENT_BYTES || !text.is_ascii() {
            return None;
        }
        Some(text.to_ascii_lowercase())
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

/// A keyword is matched by its token id, never by its text.
fn is_keyword(token: &Token, id: PgToken) -> bool {
    matches!(token.kind, TokenKind::Keyword { token, .. } if token == id)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Outside the seed grammar, input that PostgreSQL may accept is
    /// Unsupported (never Syntax, never Ok) at the first token not handled.
    #[test]
    fn outside_the_seed_grammar_is_unsupported() {
        let name64 = "a".repeat(64);
        for (sql, offset) in [
            ("SELEC 2", 0),
            ("1", 0),
            ("( ;", 0),
            ("\"N\"'x'", 0),
            ("; ; select null, TRUE, False", 11),
            ("VALUES (1)", 0),
            ("SELECT 'x'", 7),
            ("SELECT 1 AS one, 'hi'", 17),
            ("SELECT \"Quoted\"", 7),
            ("SELECT *", 7),
            ("SELECT 1 + 2", 9),
            ("SELECT a.b", 8),
            ("SELECT a::int", 8),
            ("SELECT a FROM t", 9),
            ("SELECT 1 AS AS", 12),
            ("SELECT 1 AS a AS b", 14),
            ("SELECT 1 AS \"A\"", 12),
            ("SELECT 1 from", 9),
            ("SELECT 2147483648", 7),
            ("SELECT 1_000", 7),
            ("SELECT 0x1F", 7),
            ("SELECT 1.5", 7),
            ("SELECT café", 7),
            (&format!("SELECT {name64}"), 7),
            (&format!("SELECT 1 AS {name64}"), 12),
            (&format!("SELECT 1 {name64}"), 9),
            ("SELECT (1, 2)", 9),
            ("SELECT (a).b", 10),
            ("SELECT (1 AS a)", 10),
            ("SELECT (1)(2)", 10),
            ("SELECT ('x')", 8),
            ("SELECT (SELECT 1)", 8),
            ("SELECT (1 + 2)", 10),
            ("SELECT -1", 7),
            ("SELECT $1", 7),
            ("SELECT 1; SELECT 'x'; SELECT 1 1", 17),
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
