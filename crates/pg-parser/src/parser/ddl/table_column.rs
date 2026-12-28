//! Table elements (M4a-4): `TableElementList`, `TypedTableElementList`,
//! `columnDef`, `columnOptions`, `TableLikeClause`, `ColQualList`
//! (`ColConstraint`, `ConstraintAttr`, `COLLATE`), `TableConstraint`
//! (`ConstraintElem`, `EXCLUDE` and its `index_elem`s included),
//! `ConstraintAttributeSpec`, the foreign-key clauses, and the generic
//! `OPTIONS` lists (gram.y 3727 to 4575, 5392 to 5459, 6098, 8206). The
//! trees are the oracle's (`pg-parser-oracle dump-ast`).
//!
//! Every list here is a loop. The only recursion is the expression
//! parser's (`CHECK`, `DEFAULT`, `GENERATED ... AS (...)`, an `EXCLUDE`
//! element and its `WHERE`, a partition key), and `any_operator`'s
//! schema names, each of which bounds its own nesting.

use super::super::super::names::{is_col_id, is_col_label};
use super::super::super::{is_keyword, offset_i32, Parser};
use super::super::common::{
    def_elem_node, keyword_id, list_node, make_def_elem, make_def_elem_extended, node_of,
    starts_col_constraint, string_node, CasTakes,
};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, CollateClause, ColumnDef, ConstrType, Constraint, DefElemAction, IndexElem, Node,
    SortByDir, SortByNulls, TableLikeClause, Token as PgToken,
};

/// `CREATE_TABLE_LIKE_ALL` (`PG_INT32_MAX`).
const LIKE_ALL: u32 = 0x7FFF_FFFF;

/// The `ConstraintAttributeSpec` flags a table `CHECK` takes (`NOT VALID`,
/// `NO INHERIT`).
const CHECK_TAKES: CasTakes = CasTakes {
    what: "CHECK",
    deferrable: false,
    not_valid: true,
    no_inherit: true,
};

/// The flags a table `FOREIGN KEY` takes (`DEFERRABLE`, `INITIALLY ...`,
/// `NOT VALID`).
const FOREIGN_KEY_TAKES: CasTakes = CasTakes {
    what: "FOREIGN KEY",
    deferrable: true,
    not_valid: true,
    no_inherit: false,
};

/// The flags a table `UNIQUE`, `PRIMARY KEY` or `EXCLUDE` (`what`) takes
/// (`DEFERRABLE`, `INITIALLY ...`).
fn index_takes(what: &'static str) -> CasTakes {
    CasTakes {
        what,
        deferrable: true,
        not_valid: false,
        no_inherit: false,
    }
}

/// A `Constraint` of `contype` at `location`, every other field empty
/// (`makeNode`), built on the heap: a reader fills it in place, so the
/// 600-byte struct is no local of a frame under an expression
/// (parser/ddl/mod.rs, "Stack").
pub(in crate::parser) fn constraint(contype: ConstrType, location: i32) -> Box<Constraint> {
    let mut c: Box<Constraint> = Box::default();
    c.contype = contype.into();
    c.location = location;
    c
}

/// The levels an `EXCLUDE` charges from its `(` to its end, for the
/// statement readers its expressions nest under (`CREATE TABLE` or `ALTER
/// TABLE`, the constraint, the body, the element). Measured (aarch64
/// macOS, debug, 2026-12-28) with `JSON_SCALAR`, the heaviest operand per
/// level (about 845 bytes): an element's expression fits 239 levels on the
/// 224 KiB canary, and its `WHERE` 242, so 21 levels keep 4 to spare at
/// `max_depth`.
const EXCLUDE_LEVELS: usize = 21;

/// The levels an `EXCLUDE`'s `opt_definition` charges on top of
/// [`EXCLUDE_LEVELS`]: `def_arg`'s `func_type` reader chain
/// (parser/ddl/common.rs) holds about 11 KiB under a type modifier
/// (`WITH (x = t(...))` fits 225 levels on the canary).
const DEFINITION_LEVELS: usize = 14;

/// The levels an element's operator class options (`a o(x = t(...))`)
/// charge on top of [`EXCLUDE_LEVELS`]: `reloptions`, then the same
/// `def_arg` chain, about 14 KiB (222 levels on the canary; Codex review
/// of W3-j: 252 to 255 levels overflowed 256 KiB before this charge).
const OPCLASS_OPTIONS_LEVELS: usize = 17;

/// A `Constraint` as a `Node`.
pub(in crate::parser) fn constraint_node(c: Box<Constraint>) -> Node {
    node_of(node::Node::Constraint(c))
}

/// A `ColumnDef` as a `Node`.
pub(in crate::parser) fn column_def_node(c: Box<ColumnDef>) -> Node {
    node_of(node::Node::ColumnDef(c))
}

/// Push an `ExclusionConstraintElem` onto `out`: the two-item `List` of
/// `elem` and the operator's names. Its own frame, so the readers under
/// the element's expression hold no `Node` (parser/ddl/mod.rs, "Stack").
#[inline(never)]
fn push_exclusion(out: &mut Vec<Node>, elem: Box<IndexElem>, operator: Vec<Node>) {
    out.push(list_node(vec![
        node_of(node::Node::IndexElem(elem)),
        list_node(operator),
    ]));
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
    /// an exclusion constraint, else it is a column's name (the oracle:
    /// `CREATE TABLE t (exclude int)`).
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
            self.table_column_def().map(column_def_node)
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
    /// list (`SplitColQualList`). Built in place on the heap
    /// (parser/ddl/mod.rs, "Stack").
    pub(in crate::parser) fn table_column_def(&mut self) -> Result<Box<ColumnDef>> {
        let mut def: Box<ColumnDef> = Box::default();
        def.location = self.cursor_location()?;
        def.colname = self.parse_col_id()?;
        def.type_name = Some(self.parse_typename()?);
        def.storage_name = self.table_opt_storage_like(PgToken::Storage)?;
        def.compression = self.table_opt_storage_like(PgToken::Compression)?;
        def.fdwoptions = self.table_create_generic_options()?;
        def.is_local = true;
        (def.constraints, def.coll_clause) = self.parse_col_qual_list()?;
        Ok(def)
    }

    /// `columnOptions` (gram.y 3794): `ColId ColQualList` or `ColId WITH
    /// OPTIONS ColQualList`, a `ColumnDef` with no type.
    fn table_column_options(&mut self) -> Result<Node> {
        let mut def: Box<ColumnDef> = Box::default();
        def.location = self.cursor_location()?;
        def.colname = self.parse_col_id()?;
        if self.at_keyword(PgToken::With)
            && self
                .peek_nth(1)
                .is_some_and(|t| is_keyword(t, PgToken::Options))
        {
            self.pos += 2;
        }
        def.is_local = true;
        (def.constraints, def.coll_clause) = self.parse_col_qual_list()?;
        Ok(column_def_node(def))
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
            // One boxed `Constraint` per element, one push (module docs:
            // this frame is under a `DEFAULT` or `CHECK` expression).
            let c = match keyword_id(Some(token)) {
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
                    continue;
                }
                Some(PgToken::Constraint) => {
                    self.bump();
                    let conname = self.parse_col_id()?;
                    let mut c = self.table_col_constraint_elem()?;
                    c.conname = conname;
                    c.location = location;
                    c
                }
                Some(PgToken::Deferrable) => {
                    self.bump();
                    constraint(ConstrType::ConstrAttrDeferrable, location)
                }
                Some(PgToken::Initially) => {
                    self.bump();
                    let contype = match keyword_id(self.peek()) {
                        Some(PgToken::Deferred) => ConstrType::ConstrAttrDeferred,
                        Some(PgToken::Immediate) => ConstrType::ConstrAttrImmediate,
                        _ => return Err(self.syntax(self.peek())),
                    };
                    self.bump();
                    constraint(contype, location)
                }
                Some(PgToken::Not)
                    if self
                        .peek_nth(1)
                        .is_some_and(|t| is_keyword(t, PgToken::Deferrable)) =>
                {
                    self.pos += 2;
                    constraint(ConstrType::ConstrAttrNotDeferrable, location)
                }
                _ => self.table_col_constraint_elem()?,
            };
            constraints.push(constraint_node(c));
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
    /// - `DEFAULT b_expr` ([`Parser::parse_default_b_expr`]), then
    ///   [`Parser::default_b_expr_follow`] (`,` and `)` may follow);
    /// - `GENERATED generated_when AS IDENTITY_P
    ///   OptParenthesizedSeqOptList` (parser/ddl/seqopt.rs) and
    ///   `GENERATED generated_when AS '(' a_expr ')' STORED` (only
    ///   `ALWAYS`: the action's error at `generated_when`);
    /// - `REFERENCES qualified_name opt_column_list key_match
    ///   key_actions` (`initially_valid`).
    ///
    /// One boxed `Constraint` per element, filled in place: this frame is
    /// under the `CHECK`, `DEFAULT` or `GENERATED` expression
    /// (parser/ddl/mod.rs, "Stack").
    fn table_col_constraint_elem(&mut self) -> Result<Box<Constraint>> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let id = keyword_id(Some(token));
        let contype = match id {
            Some(PgToken::Not) => ConstrType::ConstrNotnull,
            Some(PgToken::NullP) => ConstrType::ConstrNull,
            Some(PgToken::Unique) => ConstrType::ConstrUnique,
            Some(PgToken::Primary) => ConstrType::ConstrPrimary,
            Some(PgToken::Check) => ConstrType::ConstrCheck,
            Some(PgToken::Default) => ConstrType::ConstrDefault,
            // `GENERATED ... AS IDENTITY` is `CONSTR_IDENTITY` (below).
            Some(PgToken::Generated) => ConstrType::ConstrGenerated,
            Some(PgToken::References) => ConstrType::ConstrForeign,
            _ => return Err(self.syntax(Some(token))),
        };
        self.bump();
        let mut c = constraint(contype, location);
        match id {
            Some(PgToken::Not) => {
                self.expect_kw(PgToken::NullP)?;
            }
            Some(PgToken::Unique) => {
                c.nulls_not_distinct = self.table_opt_unique_null_treatment()?;
                c.options = self.parse_opt_definition()?;
                c.indexspace = self.table_opt_cons_table_space()?;
            }
            Some(PgToken::Primary) => {
                self.expect_kw(PgToken::Key)?;
                c.options = self.parse_opt_definition()?;
                c.indexspace = self.table_opt_cons_table_space()?;
            }
            Some(PgToken::Check) => {
                c.raw_expr = Some(self.parse_paren_a_expr()?);
                if self.eat_keyword(PgToken::No) {
                    self.expect_kw(PgToken::Inherit)?;
                    c.is_no_inherit = true;
                }
                c.initially_valid = true;
            }
            Some(PgToken::Default) => {
                c.raw_expr = Some(self.parse_default_b_expr()?);
                self.default_b_expr_follow(true)?;
            }
            Some(PgToken::Generated) => {
                let (generated_when, when_at) = self.table_generated_when()?;
                self.expect_kw(PgToken::As)?;
                c.generated_when = generated_when.into();
                if self.eat_keyword(PgToken::IdentityP) {
                    c.contype = ConstrType::ConstrIdentity.into();
                    c.options = self.table_opt_parenthesized_seq_opt_list()?;
                    return Ok(c);
                }
                c.raw_expr = Some(self.parse_paren_a_expr()?);
                self.expect_kw(PgToken::Stored)?;
                if generated_when != "a" {
                    return Err(Error::Syntax {
                        message: "for a generated column, GENERATED ALWAYS must be specified"
                            .into(),
                        offset: when_at,
                    });
                }
            }
            Some(PgToken::References) => {
                c.pktable = Some(self.parse_qualified_name()?);
                c.pk_attrs = self.parse_opt_column_list()?;
                self.table_fk_tail(&mut c)?;
                c.initially_valid = true;
            }
            // `NULL_P`: nothing more.
            _ => {}
        }
        Ok(c)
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
                return Ok((action, self.parse_opt_column_list()?));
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
        self.table_constraint_elem().map(constraint_node)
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
    /// - `EXCLUDE access_method_clause '(' ExclusionConstraintList ')'
    ///   opt_c_include opt_definition OptConsTableSpace OptWhereClause
    ///   ConstraintAttributeSpec` (`DEFERRABLE`, `INITIALLY ...`;
    ///   [`Parser::table_exclusion_body`]).
    ///
    /// One boxed `Constraint`, filled in place: this frame is under the
    /// `CHECK` expression (parser/ddl/mod.rs, "Stack").
    fn table_constraint_elem(&mut self) -> Result<Box<Constraint>> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let id = keyword_id(Some(token));
        let (contype, takes) = match id {
            Some(PgToken::Check) => (ConstrType::ConstrCheck, CHECK_TAKES),
            Some(PgToken::Unique) => (ConstrType::ConstrUnique, index_takes("UNIQUE")),
            Some(PgToken::Primary) => (ConstrType::ConstrPrimary, index_takes("PRIMARY KEY")),
            Some(PgToken::Foreign) => (ConstrType::ConstrForeign, FOREIGN_KEY_TAKES),
            Some(PgToken::Exclude) => (ConstrType::ConstrExclusion, index_takes("EXCLUDE")),
            _ => return Err(self.syntax(Some(token))),
        };
        self.bump();
        if matches!(id, Some(PgToken::Primary | PgToken::Foreign)) {
            self.expect_kw(PgToken::Key)?;
        }
        let mut c = constraint(contype, location);
        match id {
            Some(PgToken::Check) => c.raw_expr = Some(self.parse_paren_a_expr()?),
            Some(PgToken::Unique | PgToken::Primary) => {
                if self.at_keyword(PgToken::Using) {
                    c.indexname = self.table_existing_index()?;
                } else {
                    if id == Some(PgToken::Unique) {
                        c.nulls_not_distinct = self.table_opt_unique_null_treatment()?;
                    }
                    self.table_index_constraint_body(&mut c)?;
                }
            }
            Some(PgToken::Exclude) => self.table_exclusion_body(&mut c)?,
            _ => {
                c.fk_attrs = self.parse_column_list()?;
                self.expect_kw(PgToken::References)?;
                c.pktable = Some(self.parse_qualified_name()?);
                c.pk_attrs = self.parse_opt_column_list()?;
                self.table_fk_tail(&mut c)?;
            }
        }
        let cas = self.parse_constraint_attribute_spec()?;
        cas.apply(&mut c, takes)?;
        if matches!(id, Some(PgToken::Check | PgToken::Foreign)) {
            c.initially_valid = !c.skip_validation;
        }
        Ok(c)
    }

    /// `'(' columnList ')' opt_c_include opt_definition OptConsTableSpace`
    /// of a table `UNIQUE` or `PRIMARY KEY` into `c`.
    fn table_index_constraint_body(&mut self, c: &mut Constraint) -> Result<()> {
        c.keys = self.parse_column_list()?;
        if self.eat_keyword(PgToken::Include) {
            c.including = self.parse_column_list()?;
        }
        c.options = self.parse_opt_definition()?;
        c.indexspace = self.table_opt_cons_table_space()?;
        Ok(())
    }

    /// The part of a table `EXCLUDE` between the keyword and its
    /// `ConstraintAttributeSpec` (gram.y 4215) into `c`:
    /// `access_method_clause` (`USING name`, else `btree`, gram.y 8164),
    /// `'(' ExclusionConstraintList ')'`, `opt_c_include`,
    /// `opt_definition`, `OptConsTableSpace` and `OptWhereClause` (`WHERE
    /// '(' a_expr ')'`: the parentheses are the clause's, so `WHERE a > 1`
    /// is the oracle's syntax error at `a`).
    ///
    /// **Stack.** It charges [`EXCLUDE_LEVELS`] at its `(`, and
    /// [`DEFINITION_LEVELS`] more while it reads `WITH (...)`.
    #[inline(never)]
    fn table_exclusion_body(&mut self, c: &mut Constraint) -> Result<()> {
        c.access_method = if self.eat_keyword(PgToken::Using) {
            self.parse_col_id()?
        } else {
            "btree".to_owned()
        };
        let open = self.require_kind(TokenKind::LParen)?;
        self.enter_levels(open, EXCLUDE_LEVELS)?;
        loop {
            self.table_exclusion_elem(&mut c.exclusions)?;
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                t => return Err(self.syntax(t)),
            }
        }
        if self.eat_keyword(PgToken::Include) {
            c.including = self.parse_column_list()?;
        }
        if let Some(with) = self.peek().filter(|t| is_keyword(t, PgToken::With)) {
            self.enter_levels(with, DEFINITION_LEVELS)?;
            c.options = self.parse_opt_definition()?;
            self.depth -= DEFINITION_LEVELS;
        }
        c.indexspace = self.table_opt_cons_table_space()?;
        if self.eat_keyword(PgToken::Where) {
            c.where_clause = Some(self.parse_paren_a_expr()?);
        }
        self.depth -= EXCLUDE_LEVELS;
        Ok(())
    }

    /// `ExclusionConstraintElem` (gram.y 4360) onto `out`: `index_elem
    /// WITH any_operator`, or `index_elem WITH OPERATOR '(' any_operator
    /// ')'`. A two-item `List`: the `IndexElem`, then the operator's `List`
    /// of `String`s (schema names, then the operator). `OPERATOR` before
    /// anything but `(` is a schema name (`WITH operator.=`).
    fn table_exclusion_elem(&mut self, out: &mut Vec<Node>) -> Result<()> {
        let elem = self.table_index_elem()?;
        self.expect_kw(PgToken::With)?;
        let decorated = self.at_keyword(PgToken::Operator)
            && self
                .peek_nth(1)
                .is_some_and(|t| t.kind == TokenKind::LParen);
        let operator = if decorated {
            self.pos += 2;
            let operator = self.parse_any_operator()?;
            self.expect_token(TokenKind::RParen)?;
            operator
        } else {
            self.parse_any_operator()?
        };
        push_exclusion(out, elem, operator);
        Ok(())
    }

    /// `index_elem` (gram.y 8206) at the cursor: a key head
    /// ([`Parser::table_key_head`]), then `index_elem_options` (gram.y
    /// 8174): `opt_collate`, an operator class (`any_name`, with
    /// `reloptions` after it), `opt_asc_desc`, `opt_nulls_order` (the
    /// lexer makes `NULLS` before `FIRST` or `LAST` one `NULLS_LA` token;
    /// any other `nulls` is a `ColId`, so an operator class). The class's
    /// options charge [`OPCLASS_OPTIONS_LEVELS`] at their `(`.
    fn table_index_elem(&mut self) -> Result<Box<IndexElem>> {
        let mut elem = Box::<IndexElem>::default();
        self.table_key_head(&mut elem.name, &mut elem.expr)?;
        if self.eat_keyword(PgToken::Collate) {
            elem.collation = self.parse_any_name_nodes()?;
        }
        if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            elem.opclass = self.parse_any_name_nodes()?;
            if let Some(open) = self.peek().filter(|t| t.kind == TokenKind::LParen) {
                self.enter_levels(open, OPCLASS_OPTIONS_LEVELS)?;
                elem.opclassopts = self.parse_reloptions()?;
                self.depth -= OPCLASS_OPTIONS_LEVELS;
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
        Ok(elem)
    }

    /// The head that an `index_elem` (gram.y 8206) and a `part_elem`
    /// (gram.y 4513) share, at the cursor: the name of a `ColId`, or the
    /// expression of a `func_expr_windowless` or of `'(' a_expr ')'`.
    ///
    /// - `(`: `'(' a_expr ')'`. No `a_expr` starts with `SELECT`, so
    ///   `(SELECT 1)` is the oracle's syntax error at `SELECT`, and
    ///   `((SELECT 1))` a subquery.
    /// - a `func_expr_windowless` start ([`Parser::at_index_function`]: a
    ///   call, `f(`, `s.f(`, `left(`, or a function-like keyword,
    ///   `current_date`, `coalesce(`, `cast(`): one operand read in the
    ///   parser's windowless mode, so no `::` cast, `FILTER`, `OVER` or
    ///   `WITHIN GROUP` goes on with it (what follows is the element's
    ///   options or its error).
    /// - any other `ColId`: a column name (`a`, `coalesce`, `nulls`).
    ///
    /// Any other token starts none of them: a syntax error at it.
    ///
    /// **Stack.** On the recursion: it writes into its caller's boxed
    /// node, so its frame holds no result.
    pub(super) fn table_key_head(
        &mut self,
        name: &mut String,
        expr: &mut Option<Box<Node>>,
    ) -> Result<()> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        if first.kind == TokenKind::LParen {
            if let Some(select) = self
                .peek_nth(1)
                .filter(|t| keyword_id(Some(t)) == Some(PgToken::Select))
            {
                return Err(self.syntax(Some(select)));
            }
            *expr = Some(self.parse_paren_a_expr()?);
        } else if self.at_index_function() {
            *expr = Some(self.table_windowless_function()?);
        } else if is_col_id(&first.kind) {
            *name = self.take_name(first)?;
        } else {
            return Err(self.syntax(Some(first)));
        }
        Ok(())
    }

    /// A `func_expr_windowless` at the cursor: one operand
    /// ([`Parser::parse_operand`]) with [`Parser::c_expr_at`] at this depth
    /// (no `::` cast after it) and [`Parser::windowless`] at its first
    /// token (no typed-literal value, `WITHIN GROUP`, `FILTER` or `OVER`
    /// after it), as `ON CONFLICT` and `CREATE STATISTICS` read theirs.
    ///
    /// **Stack.** On the recursion: it holds the saved fields only.
    #[inline(never)]
    fn table_windowless_function(&mut self) -> Result<Box<Node>> {
        let c_expr_at = self.c_expr_at.replace(self.depth);
        let windowless = self.windowless.replace(self.pos);
        let result = self.parse_operand();
        self.c_expr_at = c_expr_at;
        self.windowless = windowless;
        result
    }

    /// `ExistingIndex: USING INDEX name` (gram.y 4574).
    fn table_existing_index(&mut self) -> Result<String> {
        self.expect_kw(PgToken::Using)?;
        self.expect_kw(PgToken::Index)?;
        self.parse_col_id()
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
        let location = self.cursor_location()?;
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
                let location = self.cursor_location()?;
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
