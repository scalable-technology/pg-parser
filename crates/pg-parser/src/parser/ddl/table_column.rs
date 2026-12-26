//! Table elements (M4a-4): `TableElementList`, `TypedTableElementList`,
//! `columnDef`, `columnOptions`, `TableLikeClause`, `ColQualList`
//! (`ColConstraint`, `ConstraintAttr`, `COLLATE`), `TableConstraint`
//! (`ConstraintElem`), `ConstraintAttributeSpec`, the foreign-key clauses,
//! and the generic `OPTIONS` lists (gram.y 3727 to 4575, 5392 to 5459,
//! 6098). The trees are the oracle's (`pg-parser-oracle dump-ast`).
//!
//! Every list here is a loop. The only recursion is the expression
//! parser's (`CHECK`, `DEFAULT`, `GENERATED ... AS (...)`), which bounds
//! its own nesting.

use super::super::super::expr::ends_expression;
use super::super::super::names::{is_col_id, is_col_label};
use super::super::super::{continues_expression, is_keyword, offset_i32, Parser};
use super::super::common::{
    def_elem_node, keyword_id, make_def_elem, make_def_elem_extended, string_node,
};
use super::node_of;
use crate::error::{Error, Result, Span};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{
    node, CollateClause, ColumnDef, ConstrType, Constraint, DefElemAction, Node, TableLikeClause,
    Token as PgToken,
};

/// `CAS_*` bits of `ConstraintAttributeSpec` (gram.y 6098).
const CAS_NOT_DEFERRABLE: u32 = 1 << 0;
const CAS_DEFERRABLE: u32 = 1 << 1;
const CAS_INITIALLY_IMMEDIATE: u32 = 1 << 2;
const CAS_INITIALLY_DEFERRED: u32 = 1 << 3;
const CAS_NOT_VALID: u32 = 1 << 4;
const CAS_NO_INHERIT: u32 = 1 << 5;

/// `CREATE_TABLE_LIKE_ALL` (`PG_INT32_MAX`).
const LIKE_ALL: u32 = 0x7FFF_FFFF;

/// A `Constraint` of `contype` at `location`, every other field empty
/// (`makeNode`).
pub(in crate::parser) fn constraint(contype: ConstrType, location: i32) -> Constraint {
    Constraint {
        contype: contype.into(),
        location,
        ..Constraint::default()
    }
}

/// A `Constraint` as a `Node`.
pub(in crate::parser) fn constraint_node(c: Constraint) -> Node {
    node_of(node::Node::Constraint(Box::new(c)))
}

/// A `ColumnDef` as a `Node`.
pub(in crate::parser) fn column_def_node(c: ColumnDef) -> Node {
    node_of(node::Node::ColumnDef(Box::new(c)))
}

/// What a `ConstraintAttributeSpec` held: its bits and the location of
/// its first element (`@N`), for `processCASbits`' errors.
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct CasBits {
    bits: u32,
    offset: usize,
}

/// Which flags a constraint takes from its `ConstraintAttributeSpec`
/// (`processCASbits`, gram.y 19273: `NULL` for a flag it does not take).
#[derive(Debug, Clone, Copy)]
pub(in crate::parser) struct CasTakes {
    /// The name in the error (`CHECK`, `UNIQUE`, `PRIMARY KEY`, ...).
    pub(in crate::parser) what: &'static str,
    pub(in crate::parser) deferrable: bool,
    pub(in crate::parser) not_valid: bool,
    pub(in crate::parser) no_inherit: bool,
}

impl CasBits {
    /// `processCASbits(bits, @N, what, ...)` into `c`: each flag it takes
    /// set from the bits (`initdeferred` with `deferrable`), and the
    /// action's error at the spec for a bit it does not take.
    pub(in crate::parser) fn apply(self, c: &mut Constraint, takes: CasTakes) -> Result<()> {
        let error = |verb: &str| Error::Syntax {
            message: format!("{} constraints cannot be marked {verb}", takes.what),
            offset: self.offset,
        };
        if self.bits & (CAS_DEFERRABLE | CAS_INITIALLY_DEFERRED) != 0 {
            if !takes.deferrable {
                return Err(error("DEFERRABLE"));
            }
            c.deferrable = true;
        }
        if self.bits & CAS_INITIALLY_DEFERRED != 0 {
            c.initdeferred = true;
        }
        if self.bits & CAS_NOT_VALID != 0 {
            if !takes.not_valid {
                return Err(error("NOT VALID"));
            }
            c.skip_validation = true;
        }
        if self.bits & CAS_NO_INHERIT != 0 {
            if !takes.no_inherit {
                return Err(error("NO INHERIT"));
            }
            c.is_no_inherit = true;
        }
        Ok(())
    }
}

/// Whether `token` starts a `ColConstraint` (gram.y 3859): `CONSTRAINT`,
/// a `ColConstraintElem` (`NOT`, `NULL`, `UNIQUE`, `PRIMARY`, `CHECK`,
/// `DEFAULT`, `GENERATED`, `REFERENCES`), a `ConstraintAttr`
/// (`DEFERRABLE`, `INITIALLY`; `NOT` above) or `COLLATE`.
fn starts_col_constraint(token: &Token) -> bool {
    matches!(
        keyword_id(Some(token)),
        Some(
            PgToken::Constraint
                | PgToken::Not
                | PgToken::NullP
                | PgToken::Unique
                | PgToken::Primary
                | PgToken::Check
                | PgToken::Default
                | PgToken::Generated
                | PgToken::References
                | PgToken::Deferrable
                | PgToken::Initially
                | PgToken::Collate
        )
    )
}

impl Parser<'_> {
    // ---- element lists -------------------------------------------------

    /// `'(' OptTableElementList ')'` (gram.y 3727) at the cursor (`(`):
    /// `TableElement`s (gram.y 3759) separated by `,`, maybe none.
    pub(in crate::parser) fn table_element_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        if self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            self.bump();
            return Ok(list);
        }
        loop {
            list.push(self.table_element(false)?);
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

    /// `OptTypedTableElementList: '(' TypedTableElementList ')' | EMPTY`
    /// (gram.y 3732): `columnOptions` and `TableConstraint`s, at least one
    /// inside the parentheses.
    pub(in crate::parser) fn table_opt_typed_table_element_list(&mut self) -> Result<Vec<Node>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(Vec::new());
        }
        self.bump();
        let mut list = Vec::new();
        loop {
            list.push(self.table_element(true)?);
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

    /// One `TableElement` (gram.y 3759: `columnDef`, `TableLikeClause`,
    /// `TableConstraint`) or, when `typed`, one `TypedTableElement`
    /// (gram.y 3765: `columnOptions`, `TableConstraint`).
    ///
    /// `EXCLUDE` is an unreserved keyword: before `(` or `USING` it starts
    /// an exclusion constraint (Unsupported), else it is a column's name
    /// (the oracle: `CREATE TABLE t (exclude int)`).
    fn table_element(&mut self, typed: bool) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if self.table_at_constraint() {
            return self.table_constraint();
        }
        if !typed && is_keyword(token, PgToken::Like) {
            return self.table_like_clause();
        }
        if !is_col_id(&token.kind) {
            return Err(self.syntax(Some(token)));
        }
        if typed {
            self.table_column_options()
        } else {
            Ok(column_def_node(self.table_column_def()?))
        }
    }

    /// Whether a `TableConstraint` starts at the cursor: `CONSTRAINT`,
    /// `CHECK`, `UNIQUE`, `PRIMARY`, `FOREIGN`, or `EXCLUDE` before `(` or
    /// `USING`.
    pub(in crate::parser) fn table_at_constraint(&self) -> bool {
        match keyword_id(self.peek()) {
            Some(
                PgToken::Constraint
                | PgToken::Check
                | PgToken::Unique
                | PgToken::Primary
                | PgToken::Foreign,
            ) => true,
            Some(PgToken::Exclude) => self
                .peek_nth(1)
                .is_some_and(|t| t.kind == TokenKind::LParen || is_keyword(t, PgToken::Using)),
            _ => false,
        }
    }

    /// `TableLikeClause: LIKE qualified_name TableLikeOptionList` (gram.y
    /// 4081): the options as bits, `INCLUDING` setting and `EXCLUDING`
    /// clearing (`ALL` is `PG_INT32_MAX`), left to right.
    fn table_like_clause(&mut self) -> Result<Node> {
        self.bump();
        let relation = self.parse_qualified_name()?;
        let mut options: u32 = 0;
        loop {
            let including = match keyword_id(self.peek()) {
                Some(PgToken::Including) => true,
                Some(PgToken::Excluding) => false,
                _ => break,
            };
            self.bump();
            let bit = match keyword_id(self.peek()) {
                Some(PgToken::Comments) => 1 << 0,
                Some(PgToken::Compression) => 1 << 1,
                Some(PgToken::Constraints) => 1 << 2,
                Some(PgToken::Defaults) => 1 << 3,
                Some(PgToken::Generated) => 1 << 4,
                Some(PgToken::IdentityP) => 1 << 5,
                Some(PgToken::Indexes) => 1 << 6,
                Some(PgToken::Statistics) => 1 << 7,
                Some(PgToken::Storage) => 1 << 8,
                Some(PgToken::All) => LIKE_ALL,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            if including {
                options |= bit;
            } else {
                options &= !bit;
            }
        }
        Ok(node_of(node::Node::TableLikeClause(TableLikeClause {
            relation: Some(relation),
            options,
            relation_oid: 0,
        })))
    }

    // ---- columns -------------------------------------------------------

    /// `columnDef` (gram.y 3770): `ColId Typename opt_column_storage
    /// opt_column_compression create_generic_options ColQualList`, at the
    /// name; `is_local` true, the `COLLATE` clause out of the constraint
    /// list (`SplitColQualList`).
    pub(in crate::parser) fn table_column_def(&mut self) -> Result<ColumnDef> {
        let location = self.table_cursor_location()?;
        let colname = self.parse_col_id()?;
        let type_name = self.parse_typename()?;
        let storage_name = self.table_opt_storage_like(PgToken::Storage)?;
        let compression = self.table_opt_storage_like(PgToken::Compression)?;
        let fdwoptions = self.table_create_generic_options()?;
        let (constraints, coll_clause) = self.parse_col_qual_list()?;
        Ok(ColumnDef {
            colname,
            type_name: Some(type_name),
            compression,
            storage_name,
            is_local: true,
            fdwoptions,
            constraints,
            coll_clause,
            location,
            ..ColumnDef::default()
        })
    }

    /// `columnOptions` (gram.y 3794): `ColId ColQualList` or `ColId WITH
    /// OPTIONS ColQualList`, a `ColumnDef` with no type.
    fn table_column_options(&mut self) -> Result<Node> {
        let location = self.table_cursor_location()?;
        let colname = self.parse_col_id()?;
        if self.at_keyword(PgToken::With)
            && self
                .peek_nth(1)
                .is_some_and(|t| is_keyword(t, PgToken::Options))
        {
            self.pos += 2;
        }
        let (constraints, coll_clause) = self.parse_col_qual_list()?;
        Ok(column_def_node(ColumnDef {
            colname,
            is_local: true,
            constraints,
            coll_clause,
            location,
            ..ColumnDef::default()
        }))
    }

    /// `opt_column_storage` / `opt_column_compression` (gram.y 3834,
    /// 3849): `keyword ColId` or `keyword DEFAULT` (`default`), else
    /// nothing.
    fn table_opt_storage_like(&mut self, keyword: PgToken) -> Result<String> {
        if !self.eat_keyword(keyword) {
            return Ok(String::new());
        }
        self.table_storage_name()
    }

    /// The `ColId | DEFAULT` after `STORAGE` or `COMPRESSION`.
    pub(in crate::parser) fn table_storage_name(&mut self) -> Result<String> {
        if self.eat_keyword(PgToken::Default) {
            return Ok("default".into());
        }
        self.parse_col_id()
    }

    /// `ColQualList` (gram.y 3854): `ColConstraint`s until a token that
    /// starts none. Returns the `Constraint` nodes and the one `COLLATE`
    /// clause (`SplitColQualList`: a second is the action's error at it).
    pub(in crate::parser) fn parse_col_qual_list(
        &mut self,
    ) -> Result<(Vec<Node>, Option<Box<CollateClause>>)> {
        let mut constraints = Vec::new();
        let mut collate: Option<Box<CollateClause>> = None;
        while let Some(token) = self.peek().filter(|t| starts_col_constraint(t)) {
            let location = offset_i32(token.span.start)?;
            match keyword_id(Some(token)) {
                Some(PgToken::Collate) => {
                    self.bump();
                    let collname = self.parse_any_name_nodes()?;
                    if collate.is_some() {
                        return Err(Error::Syntax {
                            message: "multiple COLLATE clauses not allowed".into(),
                            offset: token.span.start,
                        });
                    }
                    collate = Some(Box::new(CollateClause {
                        arg: None,
                        collname,
                        location,
                    }));
                }
                Some(PgToken::Constraint) => {
                    self.bump();
                    let conname = self.parse_col_id()?;
                    let mut c = self.table_col_constraint_elem()?;
                    c.conname = conname;
                    c.location = location;
                    constraints.push(constraint_node(c));
                }
                Some(PgToken::Deferrable) => {
                    self.bump();
                    constraints.push(constraint_node(constraint(
                        ConstrType::ConstrAttrDeferrable,
                        location,
                    )));
                }
                Some(PgToken::Initially) => {
                    self.bump();
                    let contype = match keyword_id(self.peek()) {
                        Some(PgToken::Deferred) => ConstrType::ConstrAttrDeferred,
                        Some(PgToken::Immediate) => ConstrType::ConstrAttrImmediate,
                        _ => return Err(self.syntax(self.peek())),
                    };
                    self.bump();
                    constraints.push(constraint_node(constraint(contype, location)));
                }
                Some(PgToken::Not)
                    if self
                        .peek_nth(1)
                        .is_some_and(|t| is_keyword(t, PgToken::Deferrable)) =>
                {
                    self.pos += 2;
                    constraints.push(constraint_node(constraint(
                        ConstrType::ConstrAttrNotDeferrable,
                        location,
                    )));
                }
                _ => {
                    let c = self.table_col_constraint_elem()?;
                    constraints.push(constraint_node(c));
                }
            }
        }
        Ok((constraints, collate))
    }

    /// `ColConstraintElem` (gram.y 3901) at the cursor, at its first
    /// keyword:
    /// - `NOT NULL_P`, `NULL_P`;
    /// - `UNIQUE opt_unique_null_treatment opt_definition
    ///   OptConsTableSpace`, `PRIMARY KEY opt_definition
    ///   OptConsTableSpace`;
    /// - `CHECK '(' a_expr ')' opt_no_inherit` (`initially_valid`);
    /// - `DEFAULT b_expr` ([`Parser::parse_b_expr`]): the tokens that may
    ///   follow it are checked here ([`Parser::table_after_default`]);
    /// - `GENERATED generated_when AS IDENTITY_P
    ///   OptParenthesizedSeqOptList` (parser/ddl/seqopt.rs) and
    ///   `GENERATED generated_when AS '(' a_expr ')' STORED` (only
    ///   `ALWAYS`: the action's error at `generated_when`);
    /// - `REFERENCES qualified_name opt_column_list key_match
    ///   key_actions` (`initially_valid`).
    fn table_col_constraint_elem(&mut self) -> Result<Constraint> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        match keyword_id(Some(token)) {
            Some(PgToken::Not) => {
                self.bump();
                self.expect_kw(PgToken::NullP)?;
                Ok(constraint(ConstrType::ConstrNotnull, location))
            }
            Some(PgToken::NullP) => {
                self.bump();
                Ok(constraint(ConstrType::ConstrNull, location))
            }
            Some(PgToken::Unique) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrUnique, location);
                c.nulls_not_distinct = self.table_opt_unique_null_treatment()?;
                c.options = self.table_opt_definition()?;
                c.indexspace = self.table_opt_cons_table_space()?;
                Ok(c)
            }
            Some(PgToken::Primary) => {
                self.bump();
                self.expect_kw(PgToken::Key)?;
                let mut c = constraint(ConstrType::ConstrPrimary, location);
                c.options = self.table_opt_definition()?;
                c.indexspace = self.table_opt_cons_table_space()?;
                Ok(c)
            }
            Some(PgToken::Check) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrCheck, location);
                c.raw_expr = Some(Box::new(self.parse_paren_a_expr()?));
                if self.eat_keyword(PgToken::No) {
                    self.expect_kw(PgToken::Inherit)?;
                    c.is_no_inherit = true;
                }
                c.initially_valid = true;
                Ok(c)
            }
            Some(PgToken::Default) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrDefault, location);
                c.raw_expr = Some(self.table_default_b_expr()?);
                self.table_after_default()?;
                Ok(c)
            }
            Some(PgToken::Generated) => {
                self.bump();
                let (generated_when, when_at) = self.table_generated_when()?;
                self.expect_kw(PgToken::As)?;
                if self.eat_keyword(PgToken::IdentityP) {
                    let mut c = constraint(ConstrType::ConstrIdentity, location);
                    c.generated_when = generated_when.into();
                    c.options = self.table_opt_parenthesized_seq_opt_list()?;
                    return Ok(c);
                }
                let mut c = constraint(ConstrType::ConstrGenerated, location);
                c.generated_when = generated_when.into();
                c.raw_expr = Some(Box::new(self.parse_paren_a_expr()?));
                self.expect_kw(PgToken::Stored)?;
                if generated_when != "a" {
                    return Err(Error::Syntax {
                        message: "for a generated column, GENERATED ALWAYS must be specified"
                            .into(),
                        offset: when_at,
                    });
                }
                Ok(c)
            }
            Some(PgToken::References) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrForeign, location);
                c.pktable = Some(self.parse_qualified_name()?);
                c.pk_attrs = self.table_opt_column_list()?;
                self.table_fk_tail(&mut c)?;
                c.initially_valid = true;
                Ok(c)
            }
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// A column's `DEFAULT b_expr` (gram.y 3967) at the cursor.
    ///
    /// [`Parser::parse_b_expr`] was built for POSITION's operands, where a
    /// `b_expr` is always followed by `IN` or `)`: it rejects the end of
    /// input and `COLLATE` right after the `b_expr` (both a syntax error
    /// there). After a `DEFAULT` both legitimately end it (`ALTER TABLE t
    /// ADD a int DEFAULT 1` at the end of a unit, `DEFAULT 'x' COLLATE
    /// "C"`, where `COLLATE` is the next `ColQual`). So when it fails with
    /// a syntax error at the end of input or at a `COLLATE` token, the
    /// `b_expr` is read again from the same start over a copy of just its
    /// tokens with a `,` (which ends a `b_expr` cleanly) in place of what
    /// ended it: valid only if that whole copy is one `b_expr`. Each token
    /// is copied at most once per `DEFAULT`, so the work stays linear.
    /// (A private workaround: the shared `parse_b_expr` needs a mode for
    /// this, reported for parser/operators.rs.)
    fn table_default_b_expr(&mut self) -> Result<Box<Node>> {
        let (start, depth) = (self.pos, self.depth);
        let first = self.parse_b_expr();
        let Err(Error::Syntax { offset, .. }) = &first else {
            return first;
        };
        let offset = *offset;
        let end = if offset == self.sql.len() {
            self.tokens.len()
        } else {
            match self.tokens.binary_search_by_key(&offset, |t| t.span.start) {
                Ok(i)
                    if self
                        .tokens
                        .get(i)
                        .is_some_and(|t| is_keyword(t, PgToken::Collate)) =>
                {
                    i
                }
                _ => return first,
            }
        };
        if end <= start {
            return first;
        }
        let Some(body) = self.tokens.get(start..end) else {
            return first;
        };
        let mut tokens = body.to_vec();
        tokens.push(Token {
            kind: TokenKind::Comma,
            span: self
                .tokens
                .get(end)
                .map_or(Span::new(offset, offset), |t| t.span),
        });
        // The decoded `U&` values of just these tokens (the list is in
        // token order), re-indexed from the copy's start: a binary search,
        // never a scan of every `U&` token in the input.
        let from = self.unicode.partition_point(|(i, _)| *i < start);
        let to = self.unicode.partition_point(|(i, _)| *i < end);
        let unicode: Vec<(usize, String)> = self
            .unicode
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .map(|(i, value)| (i - start, value.clone()))
            .collect();
        let mut sub = Parser {
            sql: self.sql,
            tokens: &tokens,
            unicode: &unicode,
            pos: 0,
            depth,
            max_depth: self.max_depth,
            height: 0,
            subquery: None,
            c_expr_at: None,
            json_query: None,
            last_operand: (usize::MAX, usize::MAX),
            last_cast: usize::MAX,
        };
        let expr = match sub.parse_b_expr() {
            Ok(expr) => expr,
            Err(Error::Syntax { offset: o, .. }) if o == offset => return first,
            Err(e) => return Err(e),
        };
        if sub.pos + 1 != tokens.len() {
            return Err(match self.tokens.get(start + sub.pos) {
                Some(at) => self.unsupported(at, "column DEFAULT"),
                None => self.syntax(None),
            });
        }
        // The failed first read left its levels open (an error ends a
        // parse); this one closed them all.
        self.pos = end;
        self.depth = depth;
        self.height = sub.height;
        Ok(expr)
    }

    /// The token after a column's `DEFAULT b_expr`: a `ColConstraint`,
    /// `,`, `)`, `;` or the end may follow (the callers check which).
    /// Else a syntax error where the oracle rejects after any `b_expr`
    /// (what [`ends_expression`] names, an `a_expr`-only keyword such as
    /// `AND`, `IS` or `AT`, and `NOT_LA`, which only starts `NOT LIKE`,
    /// `NOT IN` and their kin: `b_expr` has neither boolean operators nor
    /// `IS [NOT] NULL` nor `AT TIME ZONE`), and Unsupported for any other
    /// token (it may go on with an expression not built yet).
    fn table_after_default(&self) -> Result<()> {
        match self.peek() {
            None => Ok(()),
            Some(t)
                if starts_col_constraint(t)
                    || matches!(
                        t.kind,
                        TokenKind::Comma | TokenKind::RParen | TokenKind::Semicolon
                    ) =>
            {
                Ok(())
            }
            Some(t)
                if ends_expression(t)
                    || continues_expression(t)
                    || is_keyword(t, PgToken::NotLa) =>
            {
                Err(self.syntax(Some(t)))
            }
            Some(t) => Err(self.unsupported(t, "token after a column DEFAULT")),
        }
    }

    /// `generated_when: ALWAYS | BY DEFAULT` (gram.y 4025): `a` or `d`
    /// (`ATTRIBUTE_IDENTITY_ALWAYS`, `..._BY_DEFAULT`), and its offset.
    pub(in crate::parser) fn table_generated_when(&mut self) -> Result<(&'static str, usize)> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if self.eat_keyword(PgToken::Always) {
            return Ok(("a", token.span.start));
        }
        self.expect_kw(PgToken::By)?;
        self.expect_kw(PgToken::Default)?;
        Ok(("d", token.span.start))
    }

    /// `OptParenthesizedSeqOptList: '(' SeqOptList ')' | EMPTY` (gram.y
    /// 4883). The `SeqOptList` is parser/ddl/seqopt.rs's.
    pub(in crate::parser) fn table_opt_parenthesized_seq_opt_list(&mut self) -> Result<Vec<Node>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(Vec::new());
        }
        self.bump();
        let list = self.parse_seq_opt_list()?;
        self.expect_token(TokenKind::RParen)?;
        Ok(list)
    }

    /// `opt_unique_null_treatment` (gram.y 4019): `NULLS_P DISTINCT`,
    /// `NULLS_P NOT DISTINCT` or nothing; whether the nulls are NOT
    /// distinct (`nulls_not_distinct`).
    fn table_opt_unique_null_treatment(&mut self) -> Result<bool> {
        if !self.eat_keyword(PgToken::NullsP) {
            return Ok(false);
        }
        let not = self.eat_keyword(PgToken::Not);
        self.expect_kw(PgToken::Distinct)?;
        Ok(not)
    }

    /// `opt_definition: WITH definition | EMPTY` (gram.y 8777).
    fn table_opt_definition(&mut self) -> Result<Vec<Node>> {
        if self.eat_keyword(PgToken::With) {
            return self.parse_definition();
        }
        Ok(Vec::new())
    }

    /// `OptConsTableSpace: USING INDEX TABLESPACE name | EMPTY` (gram.y
    /// 4570).
    fn table_opt_cons_table_space(&mut self) -> Result<String> {
        if !self.at_keyword(PgToken::Using) {
            return Ok(String::new());
        }
        self.bump();
        self.expect_kw(PgToken::Index)?;
        self.expect_kw(PgToken::Tablespace)?;
        self.parse_col_id()
    }

    /// `opt_column_list: '(' columnList ')' | EMPTY` (gram.y 4312):
    /// `String` nodes.
    fn table_opt_column_list(&mut self) -> Result<Vec<Node>> {
        if !self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            return Ok(Vec::new());
        }
        self.table_column_list()
    }

    /// `'(' columnList ')'` (gram.y 4317): `String` nodes.
    fn table_column_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let list = self.parse_name_list()?;
        self.expect_token(TokenKind::RParen)?;
        Ok(list)
    }

    /// `key_match key_actions` (gram.y 4339, 4376) into `c`:
    /// `fk_matchtype` `f` or `s` (`MATCH PARTIAL` is the action's error at
    /// `MATCH`, as no `MATCH`), then at most one `ON UPDATE key_action`
    /// and one `ON DELETE key_action`, in either order (`NO ACTION`
    /// where absent). A column list after `ON UPDATE SET NULL` or `SET
    /// DEFAULT` is the action's error at that `ON`.
    fn table_fk_tail(&mut self, c: &mut Constraint) -> Result<()> {
        c.fk_matchtype = "s".into();
        if let Some(m) = self.peek().filter(|t| is_keyword(t, PgToken::Match)) {
            self.bump();
            match keyword_id(self.peek()) {
                Some(PgToken::Full) => c.fk_matchtype = "f".into(),
                Some(PgToken::Simple) => {}
                Some(PgToken::Partial) => {
                    return Err(Error::Syntax {
                        message: "MATCH PARTIAL not yet implemented".into(),
                        offset: m.span.start,
                    })
                }
                _ => return Err(self.syntax(self.peek())),
            }
            self.bump();
        }
        c.fk_upd_action = "a".into();
        c.fk_del_action = "a".into();
        let (mut update, mut delete) = (false, false);
        while let Some(on) = self.peek().filter(|t| is_keyword(t, PgToken::On)) {
            self.bump();
            let is_update = match keyword_id(self.peek()) {
                Some(PgToken::Update) if !update => true,
                Some(PgToken::DeleteP) if !delete => false,
                _ => return Err(self.syntax(self.peek())),
            };
            self.bump();
            let (action, cols) = self.table_key_action()?;
            if is_update {
                if !cols.is_empty() {
                    let which = if action == "n" {
                        "SET NULL"
                    } else {
                        "SET DEFAULT"
                    };
                    return Err(Error::Syntax {
                        message: format!(
                            "a column list with {which} is only supported for ON DELETE actions"
                        ),
                        offset: on.span.start,
                    });
                }
                update = true;
                c.fk_upd_action = action.into();
            } else {
                delete = true;
                c.fk_del_action = action.into();
                c.fk_del_set_cols = cols;
            }
        }
        Ok(())
    }

    /// `key_action` (gram.y 4428): `NO ACTION` `a`, `RESTRICT` `r`,
    /// `CASCADE` `c`, `SET NULL_P opt_column_list` `n`, `SET DEFAULT
    /// opt_column_list` `d`; and the columns.
    fn table_key_action(&mut self) -> Result<(&'static str, Vec<Node>)> {
        let action = match keyword_id(self.peek()) {
            Some(PgToken::No) => {
                self.bump();
                self.expect_kw(PgToken::Action)?;
                return Ok(("a", Vec::new()));
            }
            Some(PgToken::Restrict) => "r",
            Some(PgToken::Cascade) => "c",
            Some(PgToken::Set) => {
                self.bump();
                let action = match keyword_id(self.peek()) {
                    Some(PgToken::NullP) => "n",
                    Some(PgToken::Default) => "d",
                    _ => return Err(self.syntax(self.peek())),
                };
                self.bump();
                return Ok((action, self.table_opt_column_list()?));
            }
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        Ok((action, Vec::new()))
    }

    // ---- table constraints ---------------------------------------------

    /// `TableConstraint: CONSTRAINT name ConstraintElem | ConstraintElem`
    /// (gram.y 4117), at the `CONSTRAINT` when named.
    pub(in crate::parser) fn table_constraint(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if is_keyword(token, PgToken::Constraint) {
            self.bump();
            let conname = self.parse_col_id()?;
            let mut c = self.table_constraint_elem()?;
            c.conname = conname;
            c.location = offset_i32(token.span.start)?;
            return Ok(constraint_node(c));
        }
        Ok(constraint_node(self.table_constraint_elem()?))
    }

    /// `ConstraintElem` (gram.y 4129) at the cursor, at its first keyword:
    /// - `CHECK '(' a_expr ')' ConstraintAttributeSpec` (`NOT VALID`, `NO
    ///   INHERIT`; `initially_valid` unless `NOT VALID`);
    /// - `UNIQUE opt_unique_null_treatment '(' columnList ')'
    ///   opt_c_include opt_definition OptConsTableSpace
    ///   ConstraintAttributeSpec`, `UNIQUE ExistingIndex
    ///   ConstraintAttributeSpec`, and the two `PRIMARY KEY` forms
    ///   (`DEFERRABLE`, `INITIALLY ...`);
    /// - `FOREIGN KEY '(' columnList ')' REFERENCES qualified_name
    ///   opt_column_list key_match key_actions ConstraintAttributeSpec`
    ///   (`DEFERRABLE`, `INITIALLY ...`, `NOT VALID`);
    /// - `EXCLUDE ...`: Unsupported.
    fn table_constraint_elem(&mut self) -> Result<Constraint> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let index_takes = |what| CasTakes {
            what,
            deferrable: true,
            not_valid: false,
            no_inherit: false,
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Check) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrCheck, location);
                c.raw_expr = Some(Box::new(self.parse_paren_a_expr()?));
                let cas = self.table_constraint_attribute_spec()?;
                cas.apply(
                    &mut c,
                    CasTakes {
                        what: "CHECK",
                        deferrable: false,
                        not_valid: true,
                        no_inherit: true,
                    },
                )?;
                c.initially_valid = !c.skip_validation;
                Ok(c)
            }
            Some(PgToken::Unique) => {
                self.bump();
                let mut c = constraint(ConstrType::ConstrUnique, location);
                if self.at_keyword(PgToken::Using) {
                    c.indexname = self.table_existing_index()?;
                } else {
                    c.nulls_not_distinct = self.table_opt_unique_null_treatment()?;
                    self.table_index_constraint_body(&mut c)?;
                }
                let cas = self.table_constraint_attribute_spec()?;
                cas.apply(&mut c, index_takes("UNIQUE"))?;
                Ok(c)
            }
            Some(PgToken::Primary) => {
                self.bump();
                self.expect_kw(PgToken::Key)?;
                let mut c = constraint(ConstrType::ConstrPrimary, location);
                if self.at_keyword(PgToken::Using) {
                    c.indexname = self.table_existing_index()?;
                } else {
                    self.table_index_constraint_body(&mut c)?;
                }
                let cas = self.table_constraint_attribute_spec()?;
                cas.apply(&mut c, index_takes("PRIMARY KEY"))?;
                Ok(c)
            }
            Some(PgToken::Foreign) => {
                self.bump();
                self.expect_kw(PgToken::Key)?;
                let mut c = constraint(ConstrType::ConstrForeign, location);
                c.fk_attrs = self.table_column_list()?;
                self.expect_kw(PgToken::References)?;
                c.pktable = Some(self.parse_qualified_name()?);
                c.pk_attrs = self.table_opt_column_list()?;
                self.table_fk_tail(&mut c)?;
                let cas = self.table_constraint_attribute_spec()?;
                cas.apply(
                    &mut c,
                    CasTakes {
                        what: "FOREIGN KEY",
                        deferrable: true,
                        not_valid: true,
                        no_inherit: false,
                    },
                )?;
                c.initially_valid = !c.skip_validation;
                Ok(c)
            }
            Some(PgToken::Exclude) => Err(self.unsupported(token, "EXCLUDE constraint")),
            _ => Err(self.syntax(Some(token))),
        }
    }

    /// `'(' columnList ')' opt_c_include opt_definition OptConsTableSpace`
    /// of a table `UNIQUE` or `PRIMARY KEY` into `c`.
    fn table_index_constraint_body(&mut self, c: &mut Constraint) -> Result<()> {
        c.keys = self.table_column_list()?;
        if self.eat_keyword(PgToken::Include) {
            c.including = self.table_column_list()?;
        }
        c.options = self.table_opt_definition()?;
        c.indexspace = self.table_opt_cons_table_space()?;
        Ok(())
    }

    /// `ExistingIndex: USING INDEX name` (gram.y 4574).
    fn table_existing_index(&mut self) -> Result<String> {
        self.expect_kw(PgToken::Using)?;
        self.expect_kw(PgToken::Index)?;
        self.parse_col_id()
    }

    /// `ConstraintAttributeSpec` (gram.y 6098): `ConstraintAttributeElem`s
    /// (`NOT DEFERRABLE`, `DEFERRABLE`, `INITIALLY IMMEDIATE`, `INITIALLY
    /// DEFERRED`, `NOT VALID`, `NO INHERIT`) until a token that starts
    /// none, each checked against the bits before it (the action's errors
    /// at the element: `INITIALLY DEFERRED` with `NOT DEFERRABLE`, and the
    /// conflicting pairs). `NO` and `NOT` must go on with their second
    /// keyword.
    pub(in crate::parser) fn table_constraint_attribute_spec(&mut self) -> Result<CasBits> {
        let offset = self.peek().map_or(self.sql.len(), |t| t.span.start);
        let mut bits = 0;
        while let Some(token) = self.peek() {
            let next = keyword_id(self.peek_nth(1));
            let bit = match keyword_id(Some(token)) {
                Some(PgToken::Deferrable) => CAS_DEFERRABLE,
                Some(PgToken::Not) => match next {
                    Some(PgToken::Deferrable) => CAS_NOT_DEFERRABLE,
                    Some(PgToken::Valid) => CAS_NOT_VALID,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                Some(PgToken::Initially) => match next {
                    Some(PgToken::Immediate) => CAS_INITIALLY_IMMEDIATE,
                    Some(PgToken::Deferred) => CAS_INITIALLY_DEFERRED,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                Some(PgToken::No) => match next {
                    Some(PgToken::Inherit) => CAS_NO_INHERIT,
                    _ => return Err(self.syntax(self.peek_nth(1))),
                },
                _ => break,
            };
            self.pos += if bit == CAS_DEFERRABLE { 1 } else { 2 };
            let spec = bits | bit;
            let both = |a: u32, b: u32| spec & (a | b) == (a | b);
            let message = if both(CAS_NOT_DEFERRABLE, CAS_INITIALLY_DEFERRED) {
                Some("constraint declared INITIALLY DEFERRED must be DEFERRABLE")
            } else if both(CAS_NOT_DEFERRABLE, CAS_DEFERRABLE)
                || both(CAS_INITIALLY_IMMEDIATE, CAS_INITIALLY_DEFERRED)
            {
                Some("conflicting constraint properties")
            } else {
                None
            };
            if let Some(message) = message {
                return Err(Error::Syntax {
                    message: message.into(),
                    offset: token.span.start,
                });
            }
            bits = spec;
        }
        Ok(CasBits { bits, offset })
    }

    // ---- generic options -----------------------------------------------

    /// `create_generic_options: OPTIONS '(' generic_option_list ')' |
    /// EMPTY` (gram.y 5392), `generic_option_elem: ColLabel Sconst`: a
    /// `DefElem` of a `String` at its name.
    pub(in crate::parser) fn table_create_generic_options(&mut self) -> Result<Vec<Node>> {
        if !self.eat_keyword(PgToken::Options) {
            return Ok(Vec::new());
        }
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            list.push(def_elem_node(self.table_generic_option_elem()?));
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

    /// `generic_option_elem: generic_option_name generic_option_arg`
    /// (gram.y 5445): `ColLabel Sconst`.
    fn table_generic_option_elem(&mut self) -> Result<crate::protobuf::DefElem> {
        let location = self.table_cursor_location()?;
        let name = self.parse_col_label()?;
        let (value, _) = self.parse_sconst()?;
        Ok(make_def_elem(name, Some(string_node(value)), location))
    }

    /// `alter_generic_options: OPTIONS '(' alter_generic_option_list ')'`
    /// (gram.y 5409) after `OPTIONS`: each element a `generic_option_elem`
    /// (`DEFELEM_UNSPEC`), `SET` or `ADD_P` and one (`DEFELEM_SET`,
    /// `DEFELEM_ADD`, at the name), or `DROP generic_option_name`
    /// (`DEFELEM_DROP`, no value, at the name). `SET`, `ADD` and `DROP`
    /// are `ColLabel`s too: before a string each is the option's name
    /// (the oracle: `OPTIONS (set 'x', drop 'z')`).
    pub(in crate::parser) fn table_alter_generic_options(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            let action = match keyword_id(self.peek()) {
                _ if self.peek_nth(1).is_some_and(|t| !is_col_label(&t.kind)) => {
                    DefElemAction::DefelemUnspec
                }
                Some(PgToken::Set) => DefElemAction::DefelemSet,
                Some(PgToken::AddP) => DefElemAction::DefelemAdd,
                Some(PgToken::Drop) => DefElemAction::DefelemDrop,
                _ => DefElemAction::DefelemUnspec,
            };
            if action != DefElemAction::DefelemUnspec {
                self.bump();
            }
            let elem = if action == DefElemAction::DefelemDrop {
                let location = self.table_cursor_location()?;
                let name = self.parse_col_label()?;
                make_def_elem_extended(String::new(), name, None, action, location)
            } else {
                let mut elem = self.table_generic_option_elem()?;
                elem.defaction = action.into();
                elem
            };
            list.push(def_elem_node(elem));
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
}
