//! `CREATE INDEX` (gram.y `IndexStmt`, 8093): `CREATE [UNIQUE] INDEX
//! [CONCURRENTLY] [[IF NOT EXISTS] name] ON relation_expr [USING name]
//! '(' index_params ')' [INCLUDE '(' index_params ')'] [NULLS [NOT]
//! DISTINCT] [WITH reloptions] [TABLESPACE name] [WHERE a_expr]`.
//!
//! The oracle (`CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS i ON ONLY
//! a.t USING gin (a COLLATE "C" text_ops (x=1) DESC NULLS LAST, (a + 1),
//! lower(b)) INCLUDE (c, d) NULLS NOT DISTINCT WITH (fillfactor = 70)
//! TABLESPACE ts WHERE a > 1`): `access_method` is `btree` with no
//! `USING`; `nulls_not_distinct` only for `NULLS NOT DISTINCT`; every
//! `IndexElem` has `ordering` `SORTBY_DEFAULT` and `nulls_ordering`
//! `SORTBY_NULLS_DEFAULT` unless given.
//!
//! **An `index_elem`** (gram.y 8189) is a `ColId`, a `func_expr_windowless`
//! or `'(' a_expr ')'`, then `index_elem_options`: `[COLLATE any_name]`,
//! an operator class `[any_name [reloptions]]`, `[ASC|DESC]`, `[NULLS_LA
//! FIRST|LAST]`. A `func_expr_windowless` is a call or one of the
//! `func_expr_common_subexpr` forms, and nothing after it is part of it:
//! the oracle reads `f(x) filter` as the call with the operator class
//! `filter`, `f(x) filter (where = 1)` with its options, and rejects
//! `f(x) FILTER (WHERE a)` at `a`, `f(x) OVER ()` at `)` and `f(x)::int`
//! at `::`. So the call is read on the tokens up to its own `)` only
//! ([`Parser::parse_windowless_call`]): the expression parser never sees
//! what follows it.

use super::super::super::names::{is_col_id, is_type_function_name};
use super::super::super::Parser;
use super::super::common::keyword_id;
use super::super::common::node_of;
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{node, IndexElem, IndexStmt, Node, SortByDir, SortByNulls, Token as PgToken};

/// The `col_name_keyword`s that start a `json_aggregate_func` (gram.y
/// 17030) before a `(`, the third branch of `func_expr_windowless` (gram.y
/// 15630). Without the `filter_clause` and `over_clause` that `func_expr`
/// adds after it, so the call is read on the tokens up to its own `)` like
/// the others ([`Parser::parse_windowless_call`]). Before anything else
/// each is a `ColId`.
const JSON_AGGREGATE: [PgToken; 2] = [PgToken::JsonArrayagg, PgToken::JsonObjectagg];

/// The `col_name_keyword`s that start a `func_expr_common_subexpr` before
/// a `(` (gram.y 15640 to 16035). Before anything else each is a `ColId`.
const COMMON_SUBEXPR_COL_NAME: [PgToken; 28] = [
    PgToken::Coalesce,
    PgToken::Extract,
    PgToken::Greatest,
    PgToken::Least,
    PgToken::Nullif,
    PgToken::Normalize,
    PgToken::Overlay,
    PgToken::Position,
    PgToken::Substring,
    PgToken::Treat,
    PgToken::Trim,
    PgToken::Xmlconcat,
    PgToken::Xmlelement,
    PgToken::Xmlexists,
    PgToken::Xmlforest,
    PgToken::Xmlparse,
    PgToken::Xmlpi,
    PgToken::Xmlroot,
    PgToken::Xmlserialize,
    PgToken::JsonObject,
    PgToken::JsonArray,
    PgToken::Json,
    PgToken::JsonScalar,
    PgToken::JsonSerialize,
    PgToken::MergeAction,
    PgToken::JsonQuery,
    PgToken::JsonExists,
    PgToken::JsonValue,
];

/// The reserved and type_func_name keywords that are a
/// `func_expr_common_subexpr` alone (the SQL value functions; the
/// `CURRENT_TIME`-like ones also take `'(' Iconst ')'`) or with a `(`
/// (`CAST`).
const COMMON_SUBEXPR_RESERVED: [PgToken; 13] = [
    PgToken::CurrentDate,
    PgToken::CurrentTime,
    PgToken::CurrentTimestamp,
    PgToken::Localtime,
    PgToken::Localtimestamp,
    PgToken::CurrentRole,
    PgToken::CurrentUser,
    PgToken::SessionUser,
    PgToken::SystemUser,
    PgToken::User,
    PgToken::CurrentCatalog,
    PgToken::CurrentSchema,
    PgToken::Cast,
];

/// An `IndexElem` node.
fn index_elem_node(elem: IndexElem) -> Node {
    node_of(node::Node::IndexElem(Box::new(elem)))
}

impl Parser<'_> {
    /// `IndexStmt` (gram.y 8093) after `CREATE` (the cursor at `UNIQUE` or
    /// `INDEX`; the caller checked the `CREATE` head).
    pub(in crate::parser) fn parse_index_stmt(&mut self) -> Result<Node> {
        let stmt = self.parse_index_stmt_inner();
        self.finished(stmt)
    }

    /// `IndexStmt` without consuming a schema element that follows it.
    pub(in crate::parser::ddl) fn parse_index_stmt_inner(&mut self) -> Result<Node> {
        let unique = self.eat_keyword(PgToken::Unique);
        self.expect_kw(PgToken::Index)?;
        let concurrent = self.eat_keyword(PgToken::Concurrently);
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let idxname = if if_not_exists || !self.at_keyword(PgToken::On) {
            self.parse_col_id()?
        } else {
            String::new()
        };
        self.expect_kw(PgToken::On)?;
        let relation = self.parse_relation_expr()?;
        let access_method = if self.eat_keyword(PgToken::Using) {
            self.parse_col_id()?
        } else {
            "btree".into()
        };
        let index_params = self.parse_index_params()?;
        let index_including_params = if self.eat_keyword(PgToken::Include) {
            self.parse_index_params()?
        } else {
            Vec::new()
        };
        let mut nulls_not_distinct = false;
        if self.eat_keyword(PgToken::NullsP) {
            nulls_not_distinct = self.eat_keyword(PgToken::Not);
            self.expect_kw(PgToken::Distinct)?;
        }
        let options = self.parse_opt_reloptions()?;
        let table_space = if self.eat_keyword(PgToken::Tablespace) {
            self.parse_col_id()?
        } else {
            String::new()
        };
        let where_clause = if self.eat_keyword(PgToken::Where) {
            let expr = self.parse_expr()?;
            if !self.at_stmt_end() && !self.at_schema_element_start() {
                return Err(self.expr_follow_error(self.peek()));
            }
            Some(expr)
        } else {
            None
        };
        Ok(node_of(node::Node::IndexStmt(Box::new(IndexStmt {
            idxname,
            relation: Some(relation),
            access_method,
            table_space,
            index_params,
            index_including_params,
            options,
            where_clause,
            unique,
            nulls_not_distinct,
            concurrent,
            if_not_exists,
            ..IndexStmt::default()
        }))))
    }

    /// `'(' index_elem {',' index_elem} ')'` (gram.y `index_params`,
    /// `index_including_params`).
    fn parse_index_params(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            list.push(index_elem_node(self.parse_index_elem()?));
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                t => return Err(self.syntax(t)),
            }
        }
    }

    /// One `index_elem` (gram.y 8189) at the cursor, with its options.
    ///
    /// The start decides the form:
    /// - `(`: `'(' a_expr ')'` ([`Parser::parse_paren_a_expr`]);
    /// - a `func_name` then `(` (`f(`, `a.b(`): a call;
    /// - a `func_expr_common_subexpr` keyword: a col_name one before `(`
    ///   (`coalesce(`, `extract(`), `COLLATION FOR (`, a SQL value
    ///   function (`current_date`, `current_time(2)`) or `CAST (`;
    /// - a `json_aggregate_func`: `JSON_ARRAYAGG (` or `JSON_OBJECTAGG (`,
    ///   with no `FILTER` or `OVER` ([`JSON_AGGREGATE`]);
    /// - any other `ColId`: a column name (`a`, `coalesce`, `nulls`).
    ///
    /// Any other keyword is Unsupported; any other token (a number, a
    /// string, an operator, `$1`) starts none of them, so a syntax error.
    fn parse_index_elem(&mut self) -> Result<IndexElem> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let id = keyword_id(Some(first));
        let next = self.peek_nth(1);
        let next_open = next.is_some_and(|t| t.kind == TokenKind::LParen);
        let mut elem = IndexElem::default();
        if first.kind == TokenKind::LParen {
            // No `a_expr` starts with `SELECT`: `((SELECT 1))` is a
            // subquery, `(SELECT 1)` the oracle's syntax error at `SELECT`.
            if let Some(select) = next.filter(|t| keyword_id(Some(t)) == Some(PgToken::Select)) {
                return Err(self.syntax(Some(select)));
            }
            elem.expr = Some(self.parse_paren_a_expr()?);
        } else if id == Some(PgToken::Operator) && next_open {
            return Err(
                self.unsupported(first, "index expression calling a function named operator")
            );
        } else if let Some(end) = self.func_name_end().filter(|&end| {
            self.tokens
                .get(end)
                .is_some_and(|t| t.kind == TokenKind::LParen)
        }) {
            elem.expr = Some(self.parse_windowless_call(end)?);
        } else if id
            .is_some_and(|id| COMMON_SUBEXPR_COL_NAME.contains(&id) || JSON_AGGREGATE.contains(&id))
            && next_open
        {
            elem.expr = Some(self.parse_windowless_call(self.pos + 1)?);
        } else if id == Some(PgToken::Collation)
            && keyword_id(next) == Some(PgToken::For)
            && self
                .peek_nth(2)
                .is_some_and(|t| t.kind == TokenKind::LParen)
        {
            elem.expr = Some(self.parse_windowless_call(self.pos + 2)?);
        } else if id.is_some_and(|id| COMMON_SUBEXPR_RESERVED.contains(&id)) {
            if next_open {
                elem.expr = Some(self.parse_windowless_call(self.pos + 1)?);
            } else {
                elem.expr = Some(self.parse_windowless_tokens(self.pos + 1)?);
            }
        } else if is_col_id(&first.kind) {
            elem.name = self.take_name(first)?;
        } else if matches!(first.kind, TokenKind::Keyword { .. })
            || is_type_function_name(&first.kind)
        {
            return Err(self.unsupported(first, "index expression"));
        } else {
            return Err(self.syntax(Some(first)));
        }
        self.parse_index_elem_options(&mut elem)?;
        Ok(elem)
    }

    /// A `func_expr_windowless` whose `(` is the token at index `open`:
    /// read on the tokens up to its matching `)`
    /// ([`Parser::parse_windowless_tokens`]). An unmatched `(` is a syntax
    /// error at the end of input: every `(` of gram.y has its `)`.
    fn parse_windowless_call(&mut self, open: usize) -> Result<Box<Node>> {
        let mut depth = 0usize;
        let mut at = open;
        while let Some(t) = self.tokens.get(at) {
            match t.kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return self.parse_windowless_tokens(at + 1);
                    }
                }
                _ => {}
            }
            at += 1;
        }
        Err(self.syntax(None))
    }

    /// The operand at the cursor ([`Parser::parse_operand`]), read with the
    /// tokens cut at index `end`, so that it ends exactly there: nothing
    /// after a `func_expr_windowless` belongs to it (module docs). It must
    /// read every token up to `end`, else Unsupported. A syntax error at
    /// the cut end of input is an artifact of the cut, so Unsupported too.
    fn parse_windowless_tokens(&mut self, end: usize) -> Result<Box<Node>> {
        let all = self.tokens;
        let Some(cut) = all.get(..end) else {
            return Err(self.syntax(None));
        };
        let at = self.peek().map_or(self.sql.len(), |t| t.span.start);
        self.tokens = cut;
        let operand = self.parse_operand();
        let pos = self.pos;
        self.tokens = all;
        match operand {
            Ok(expr) if pos == end => Ok(expr),
            Ok(_) => Err(Error::Unsupported {
                feature: "index expression that ends inside its call".into(),
                offset: at,
            }),
            Err(Error::Syntax { offset, .. }) if offset == self.sql.len() && end < all.len() => {
                Err(Error::Unsupported {
                    feature: "index expression".into(),
                    offset: at,
                })
            }
            Err(e) => Err(e),
        }
    }

    /// `index_elem_options` (gram.y 8162): `opt_collate` (`COLLATE
    /// any_name`), the operator class (`any_name`, and `reloptions` after
    /// it), `opt_asc_desc`, `opt_nulls_order` (`NULLS_LA FIRST|LAST`: the
    /// lookahead makes `NULLS` before `FIRST` or `LAST` one token; any
    /// other `nulls` is a `ColId`, so an operator class).
    fn parse_index_elem_options(&mut self, elem: &mut IndexElem) -> Result<()> {
        if self.eat_keyword(PgToken::Collate) {
            elem.collation = self.parse_any_name_nodes()?;
        }
        if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            elem.opclass = self.parse_any_name_nodes()?;
            if self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
                elem.opclassopts = self.parse_reloptions()?;
            }
        }
        elem.ordering = if self.eat_keyword(PgToken::Asc) {
            SortByDir::SortbyAsc
        } else if self.eat_keyword(PgToken::Desc) {
            SortByDir::SortbyDesc
        } else {
            SortByDir::SortbyDefault
        }
        .into();
        elem.nulls_ordering = if self.eat_keyword(PgToken::NullsLa) {
            match keyword_id(self.peek()) {
                Some(PgToken::FirstP) => {
                    self.bump();
                    SortByNulls::SortbyNullsFirst
                }
                Some(PgToken::LastP) => {
                    self.bump();
                    SortByNulls::SortbyNullsLast
                }
                _ => return Err(self.syntax(self.peek())),
            }
        } else {
            SortByNulls::SortbyNullsDefault
        }
        .into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! Depth: each expression in an index (its `WHERE`, a `(...)` element,
    //! a call's arguments) and a sequence's type modifiers are read by the
    //! bounded expression parser, so deep nesting is a clean
    //! `RecursionLimit` on a small stack (debug build), never an overflow.

    use crate::{parse, Error};

    /// The stack of parser/mod.rs's depth tests: twice what `max_depth`
    /// nested parentheses need in a debug build.
    const SMALL_STACK: usize = 256 * 1024;

    fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(f)
            .expect("spawn small-stack thread")
            .join()
            .expect("small-stack thread panicked")
    }

    fn nested(open: &str, inner: &str, close: &str, n: usize) -> String {
        format!("{}{inner}{}", open.repeat(n), close.repeat(n))
    }

    #[test]
    fn deep_index_and_sequence_expressions_are_bounded_on_a_small_stack() {
        for n in [10, 255, 300, 100_000] {
            for sql in [
                format!("CREATE INDEX ON t (a) WHERE {}", nested("(", "a", ")", n)),
                format!("CREATE INDEX ON t ({})", nested("(", "a", ")", n)),
                format!("CREATE INDEX ON t ({})", nested("f(", "a", ")", n)),
                format!("CREATE INDEX ON t (coalesce({}))", nested("(", "a", ")", n)),
                format!("CREATE INDEX ON t (a) WHERE {}", nested("- ", "a", "", n)),
                format!("CREATE SEQUENCE s AS numeric({})", nested("(", "1", ")", n)),
                // `ALTER SEQUENCE ... alter_table_cmds`, through the table
                // slice's command reader.
                format!(
                    "ALTER SEQUENCE s ALTER a SET DEFAULT {}",
                    nested("(", "a + 1", ")", n)
                ),
                format!(
                    "ALTER SEQUENCE s ADD a int DEFAULT {}",
                    nested("(", "1", ")", n)
                ),
                // A domain's `DEFAULT b_expr` that ends at the end of input
                // or at `COLLATE` is read twice (common.rs,
                // `parse_default_b_expr`): both bounded.
                format!("CREATE DOMAIN d int DEFAULT {}", nested("(", "1", ")", n)),
                format!(
                    "CREATE DOMAIN d text DEFAULT {} COLLATE \"C\" NOT NULL",
                    nested("(", "a + 1", ")", n)
                ),
                format!(
                    "CREATE DOMAIN d int CHECK {}",
                    nested("(", "VALUE > 0", ")", n)
                ),
            ] {
                let result = on_small_stack(move || parse(&sql).map(|r| r.protobuf.stmts.len()));
                assert!(
                    matches!(
                        result,
                        Ok(1) | Err(Error::RecursionLimit { limit: 256, .. })
                    ),
                    "depth {n}: {result:?}"
                );
                if n >= 300 {
                    assert!(
                        matches!(result, Err(Error::RecursionLimit { .. })),
                        "depth {n}: {result:?}"
                    );
                }
            }
        }
    }
}
