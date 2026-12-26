//! Table statements (M4a-4): `CREATE [TEMP|UNLOGGED] TABLE` (not `CREATE
//! TABLE ... AS`, which is Wave 2), `CREATE FOREIGN TABLE`, and `ALTER
//! [FOREIGN] TABLE`, `ALTER INDEX`, `ALTER [MATERIALIZED] VIEW`: columns,
//! constraints, identity and generated columns, partitions.
//!
//! Files: this one holds the entry the router calls, `CreateStmt`,
//! `CreateForeignTableStmt` and the partition clauses (`PartitionSpec`,
//! `PartitionBoundSpec`); `table_column.rs` holds `columnDef`,
//! `ColQualList`, `TableConstraint` and their clauses; `table_alter.rs`
//! holds `AlterTableStmt` and the statements that start like it
//! (`RenameStmt`, `AlterObjectSchemaStmt`, `AlterObjectDependsStmt`).
//!
//! **Built** (each tree checked with `pg-parser-oracle dump-ast`):
//! - `CreateStmt` (gram.y 3568): all six forms (plain, `OF type`,
//!   `PARTITION OF parent`, each with `IF NOT EXISTS`), `OptTemp`,
//!   `INHERITS`, `PARTITION BY`, `USING`, `WITH (...)`, `WITHOUT OIDS`,
//!   `ON COMMIT`, `TABLESPACE`;
//! - `CreateForeignTableStmt` (gram.y 5555): all four forms;
//! - every `TableElement`, `TypedTableElement`, `ColConstraint` and
//!   `TableConstraint` but `EXCLUDE`;
//! - `AlterTableStmt` (gram.y 2081) with every `alter_table_cmd`,
//!   `partition_cmd` and `index_partition_cmd`, and the `RenameStmt`,
//!   `AlterObjectSchemaStmt` and `AlterObjectDependsStmt` forms of the
//!   same objects.
//!
//! **Unsupported** (fail closed): `CREATE TABLE ... AS` and `... EXECUTE`
//! (Wave 2: any `CREATE TABLE` whose name is followed by neither `(`, `OF`
//! nor `PARTITION`, or by a `(` list of bare column names); `EXCLUDE`
//! constraints; a `PARTITION BY` element that is a function call
//! (`func_expr_windowless`); `ALTER ... ALL IN TABLESPACE`; and, until
//! parser/ddl/seqopt.rs is built, every sequence option (`GENERATED ...
//! AS IDENTITY (...)`, `ALTER COLUMN ... SET <seq option>`).

#[path = "table_alter.rs"]
mod table_alter;
#[path = "table_column.rs"]
mod table_column;
#[cfg(test)]
#[path = "table_tests.rs"]
mod table_tests;

use super::super::names::{is_col_id, is_non_reserved_word};
use super::super::{is_keyword, offset_i32, Parser};
use super::common::{keyword_id, list_node, range_var_node, string_node};
use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, CreateForeignTableStmt, CreateStmt, Integer, Node, OnCommitAction, PartitionBoundSpec,
    PartitionElem, PartitionSpec, PartitionStrategy, RangeVar, Token as PgToken, TypeName,
};

/// A `Node` of `inner`.
pub(in crate::parser) fn node_of(inner: node::Node) -> Node {
    Node { node: Some(inner) }
}

impl Parser<'_> {
    /// A table statement at the cursor (its first token, `CREATE` or
    /// `ALTER`): the entry the router calls (parser/ddl/mod.rs).
    pub(in crate::parser) fn parse_table_stmt(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match keyword_id(Some(token)) {
            Some(PgToken::Create) => self.table_create_table(),
            Some(PgToken::Alter) => self.table_alter_table_family(),
            _ => Err(self.unsupported(token, "table statement")),
        }
    }

    /// `CREATE [OR REPLACE] [OptTemp] TABLE ...` or `CREATE ... FOREIGN
    /// TABLE ...` at the cursor (the router saw the object keyword).
    /// Neither takes `OR REPLACE`, and a foreign table takes no `OptTemp`:
    /// the oracle's syntax error at the object keyword (`CREATE OR REPLACE
    /// TABLE t (a int)` at `TABLE`, `CREATE TEMP FOREIGN TABLE` at
    /// `FOREIGN`).
    fn table_create_table(&mut self) -> Result<Node> {
        let head = self.read_create_head();
        let Some(object) = self.peek() else {
            return Err(self.syntax(None));
        };
        let foreign = is_keyword(object, PgToken::Foreign);
        if head.or_replace || (foreign && head.persistence.is_some()) {
            return Err(self.syntax(Some(object)));
        }
        if foreign {
            self.bump();
            self.expect_kw(PgToken::Table)?;
            return self.table_create_foreign_table();
        }
        self.expect_kw(PgToken::Table)?;
        let stmt = self.table_create_stmt(head.persistence.unwrap_or("p"))?;
        Ok(node_of(node::Node::CreateStmt(stmt)))
    }

    /// `CreateStmt` (gram.y 3568) after `CREATE OptTemp TABLE`, with
    /// `persistence` the `relpersistence` of `OptTemp`:
    /// - `[IF NOT EXISTS] qualified_name '(' OptTableElementList ')'
    ///   OptInherit OptPartitionSpec table_access_method_clause OptWith
    ///   OnCommitOption OptTableSpace`;
    /// - `... qualified_name OF any_name OptTypedTableElementList
    ///   OptPartitionSpec ...` (`ofTypename` at the type name);
    /// - `... qualified_name PARTITION OF qualified_name
    ///   OptTypedTableElementList PartitionBoundSpec OptPartitionSpec ...`
    ///   (`inhRelations` the parent, `partbound`).
    ///
    /// `CREATE TABLE ... AS` and `... AS EXECUTE` (`create_as_target`,
    /// gram.y 4625: `qualified_name opt_column_list
    /// table_access_method_clause OptWith OnCommitOption OptTableSpace
    /// AS ...`) are Wave 2: a name followed by anything but `(`, `OF` or
    /// `PARTITION`, or by `(` and a bare column name and `,` or `)` (its
    /// `opt_column_list`; `CREATE TABLE t (a)` is the oracle's error at the
    /// end, which is no `CreateStmt` either), is Unsupported there.
    fn table_create_stmt(&mut self, persistence: &str) -> Result<CreateStmt> {
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let mut relation = self.parse_qualified_name()?;
        relation.relpersistence = persistence.into();
        let mut stmt = CreateStmt {
            if_not_exists,
            ..CreateStmt::default()
        };
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        match token.kind {
            TokenKind::LParen if self.table_at_ctas_column_list() => {
                return Err(self.unsupported(token, "CREATE TABLE AS"));
            }
            TokenKind::LParen => {
                stmt.table_elts = self.table_element_list()?;
                stmt.inh_relations = self.table_opt_inherit()?;
            }
            _ if is_keyword(token, PgToken::Of) => {
                self.bump();
                let location = self.table_cursor_location()?;
                let names = self.parse_any_name_nodes()?;
                stmt.of_typename = Some(type_name_from_names(names, location));
                stmt.table_elts = self.table_opt_typed_table_element_list()?;
            }
            _ if is_keyword(token, PgToken::Partition)
                && self.peek_nth(1).is_some_and(|t| is_keyword(t, PgToken::Of)) =>
            {
                self.pos += 2;
                let parent = self.parse_qualified_name()?;
                stmt.inh_relations = vec![range_var_node(parent)];
                stmt.table_elts = self.table_opt_typed_table_element_list()?;
                stmt.partbound = Some(self.table_partition_bound_spec()?);
            }
            _ => return Err(self.unsupported(token, "CREATE TABLE AS")),
        }
        stmt.relation = Some(relation);
        stmt.partspec = self.table_opt_partition_spec()?;
        stmt.access_method = self.table_access_method_clause()?;
        stmt.options = self.table_opt_with()?;
        stmt.oncommit = self.table_on_commit_option()?.into();
        if self.eat_keyword(PgToken::Tablespace) {
            stmt.tablespacename = self.parse_col_id()?;
        }
        self.finish_stmt()?;
        Ok(stmt)
    }

    /// Whether the cursor (a `(`) starts `create_as_target`'s
    /// `opt_column_list`: a `ColId` then `,` or `)`. No `TableElement` is
    /// a lone name (a `columnDef` has a `Typename`).
    fn table_at_ctas_column_list(&self) -> bool {
        self.peek_nth(1).is_some_and(|t| is_col_id(&t.kind))
            && self
                .peek_nth(2)
                .is_some_and(|t| matches!(t.kind, TokenKind::Comma | TokenKind::RParen))
    }

    /// `CreateForeignTableStmt` (gram.y 5555) after `CREATE FOREIGN
    /// TABLE`: `[IF NOT EXISTS] qualified_name` then `'('
    /// OptTableElementList ')' OptInherit` or `PARTITION OF qualified_name
    /// OptTypedTableElementList PartitionBoundSpec`, then `SERVER name
    /// create_generic_options`. The `CreateStmt` inside is `relpersistence`
    /// `"p"`, `ONCOMMIT_NOOP`.
    fn table_create_foreign_table(&mut self) -> Result<Node> {
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let relation = self.parse_qualified_name()?;
        let mut base = CreateStmt {
            if_not_exists,
            oncommit: OnCommitAction::OncommitNoop.into(),
            ..CreateStmt::default()
        };
        if self.at_keyword(PgToken::Partition) {
            self.bump();
            self.expect_kw(PgToken::Of)?;
            let parent = self.parse_qualified_name()?;
            base.inh_relations = vec![range_var_node(parent)];
            base.table_elts = self.table_opt_typed_table_element_list()?;
            base.partbound = Some(self.table_partition_bound_spec()?);
        } else {
            base.table_elts = self.table_element_list()?;
            base.inh_relations = self.table_opt_inherit()?;
        }
        base.relation = Some(relation);
        self.expect_kw(PgToken::Server)?;
        let servername = self.parse_col_id()?;
        let options = self.table_create_generic_options()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateForeignTableStmt(
            CreateForeignTableStmt {
                base_stmt: Some(base),
                servername,
                options,
            },
        )))
    }

    /// The byte offset of the cursor's token (or the end of input) as a
    /// tree location.
    pub(in crate::parser) fn table_cursor_location(&self) -> Result<i32> {
        offset_i32(self.peek().map_or(self.sql.len(), |t| t.span.start))
    }

    /// `OptInherit: INHERITS '(' qualified_name_list ')' | EMPTY` (gram.y
    /// 4488): `RangeVar` nodes.
    fn table_opt_inherit(&mut self) -> Result<Vec<Node>> {
        if !self.eat_keyword(PgToken::Inherits) {
            return Ok(Vec::new());
        }
        self.expect_token(TokenKind::LParen)?;
        let list = self.parse_qualified_name_list()?;
        self.expect_token(TokenKind::RParen)?;
        Ok(list)
    }

    /// `table_access_method_clause: USING name | EMPTY` (gram.y 4548).
    fn table_access_method_clause(&mut self) -> Result<String> {
        if self.eat_keyword(PgToken::Using) {
            return self.parse_col_id();
        }
        Ok(String::new())
    }

    /// `OptWith: WITH reloptions | WITHOUT OIDS | EMPTY` (gram.y 4554).
    /// `WITH` followed by `TIME` or `ORDINALITY` is `WITH_LA`, which
    /// nothing here takes.
    fn table_opt_with(&mut self) -> Result<Vec<Node>> {
        if self.eat_keyword(PgToken::With) {
            return self.parse_reloptions();
        }
        if self.eat_keyword(PgToken::Without) {
            self.expect_kw(PgToken::Oids)?;
        }
        Ok(Vec::new())
    }

    /// `OnCommitOption` (gram.y 4560): `ON COMMIT DROP`, `ON COMMIT
    /// DELETE_P ROWS`, `ON COMMIT PRESERVE ROWS`, or `ONCOMMIT_NOOP`.
    fn table_on_commit_option(&mut self) -> Result<OnCommitAction> {
        if !self.eat_keyword(PgToken::On) {
            return Ok(OnCommitAction::OncommitNoop);
        }
        self.expect_kw(PgToken::Commit)?;
        let action = match keyword_id(self.peek()) {
            Some(PgToken::Drop) => {
                self.bump();
                return Ok(OnCommitAction::OncommitDrop);
            }
            Some(PgToken::DeleteP) => OnCommitAction::OncommitDeleteRows,
            Some(PgToken::Preserve) => OnCommitAction::OncommitPreserveRows,
            _ => return Err(self.syntax(self.peek())),
        };
        self.bump();
        self.expect_kw(PgToken::Rows)?;
        Ok(action)
    }

    // ---- partitions ----------------------------------------------------

    /// `OptPartitionSpec: PartitionSpec | EMPTY` (gram.y 4493), with
    /// `PartitionSpec: PARTITION BY ColId '(' part_params ')'` (gram.y
    /// 4497) at the `PARTITION`. The strategy is the `ColId`'s value
    /// compared without case (`parsePartitionStrategy`, gram.y 19343: so
    /// `"Range"` is RANGE); any other is the action's error.
    fn table_opt_partition_spec(&mut self) -> Result<Option<PartitionSpec>> {
        let Some(partition) = self.peek().filter(|t| is_keyword(t, PgToken::Partition)) else {
            return Ok(None);
        };
        let location = offset_i32(partition.span.start)?;
        self.bump();
        self.expect_kw(PgToken::By)?;
        let Some(name_token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let name = self.parse_col_id()?;
        let strategy = match name.to_ascii_lowercase().as_str() {
            "list" => PartitionStrategy::List,
            "range" => PartitionStrategy::Range,
            "hash" => PartitionStrategy::Hash,
            _ => {
                return Err(Error::Syntax {
                    message: format!("unrecognized partitioning strategy \"{name}\""),
                    offset: name_token.span.start,
                })
            }
        };
        self.expect_token(TokenKind::LParen)?;
        let mut part_params = Vec::new();
        loop {
            part_params.push(self.table_part_elem()?);
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                t => return Err(self.syntax(t)),
            }
        }
        Ok(Some(PartitionSpec {
            strategy: strategy.into(),
            part_params,
            location,
        }))
    }

    /// `part_elem` (gram.y 4513): `ColId opt_collate opt_qualified_name`
    /// (`name`) or `'(' a_expr ')' opt_collate opt_qualified_name`
    /// (`expr`, at the `(`). The third form, `func_expr_windowless
    /// opt_collate opt_qualified_name`, is Unsupported: a `ColId` followed
    /// by `(` or `.`, and every token that is neither a `ColId` nor `(`
    /// (a function-like keyword such as `left` or `current_date`, or a
    /// syntax error the oracle also gives).
    fn table_part_elem(&mut self) -> Result<Node> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(token.span.start)?;
        let mut elem = PartitionElem {
            location,
            ..PartitionElem::default()
        };
        if token.kind == TokenKind::LParen {
            elem.expr = Some(Box::new(self.parse_paren_a_expr()?));
        } else if is_col_id(&token.kind)
            && !self
                .peek_nth(1)
                .is_some_and(|t| matches!(t.kind, TokenKind::LParen | TokenKind::Dot))
        {
            elem.name = self.take_name(token)?;
        } else {
            return Err(self.unsupported(token, "partition key expression"));
        }
        if self.eat_keyword(PgToken::Collate) {
            elem.collation = self.parse_any_name_nodes()?;
        }
        if self.peek().is_some_and(|t| is_col_id(&t.kind)) {
            elem.opclass = self.parse_any_name_nodes()?;
        }
        Ok(node_of(node::Node::PartitionElem(Box::new(elem))))
    }

    /// `PartitionBoundSpec` (gram.y 3103) at the cursor:
    /// - `FOR VALUES WITH '(' hash_partbound ')'`: strategy `h`, at the
    ///   `WITH`; `hash_partbound_elem: NonReservedWord Iconst`, and the
    ///   action's checks: each name `modulus` or `remainder` (the value,
    ///   so `MODULUS` is one and `"MODULUS"` is not), once each, both
    ///   given;
    /// - `FOR VALUES IN_P '(' expr_list ')'`: strategy `l`, at the `IN`;
    /// - `FOR VALUES FROM '(' expr_list ')' TO '(' expr_list ')'`:
    ///   strategy `r`, at the `FROM` (`MINVALUE` and `MAXVALUE` are column
    ///   references there);
    /// - `DEFAULT`: `is_default`, no strategy, at the `DEFAULT`.
    pub(in crate::parser) fn table_partition_bound_spec(&mut self) -> Result<PartitionBoundSpec> {
        let Some(token) = self.peek() else {
            return Err(self.syntax(None));
        };
        if is_keyword(token, PgToken::Default) {
            self.bump();
            return Ok(PartitionBoundSpec {
                is_default: true,
                location: offset_i32(token.span.start)?,
                ..PartitionBoundSpec::default()
            });
        }
        self.expect_kw(PgToken::For)?;
        self.expect_kw(PgToken::Values)?;
        let Some(kind) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(kind.span.start)?;
        let mut bound = PartitionBoundSpec {
            location,
            ..PartitionBoundSpec::default()
        };
        match keyword_id(Some(kind)) {
            Some(PgToken::With) => {
                self.bump();
                self.table_hash_partbound(&mut bound)?;
            }
            Some(PgToken::InP) => {
                self.bump();
                bound.strategy = "l".into();
                bound.listdatums = self.table_paren_expr_list()?;
            }
            Some(PgToken::From) => {
                self.bump();
                bound.strategy = "r".into();
                bound.lowerdatums = self.table_paren_expr_list()?;
                self.expect_kw(PgToken::To)?;
                bound.upperdatums = self.table_paren_expr_list()?;
            }
            _ => return Err(self.syntax(Some(kind))),
        }
        Ok(bound)
    }

    /// `'(' hash_partbound ')'` (gram.y 3196) and the checks of the HASH
    /// `PartitionBoundSpec` action (gram.y 3104).
    fn table_hash_partbound(&mut self, bound: &mut PartitionBoundSpec) -> Result<()> {
        bound.strategy = "h".into();
        bound.modulus = -1;
        bound.remainder = -1;
        self.expect_token(TokenKind::LParen)?;
        loop {
            let Some(name_token) = self.peek() else {
                return Err(self.syntax(None));
            };
            if !is_non_reserved_word(&name_token.kind) {
                return Err(self.syntax(Some(name_token)));
            }
            let name = self.take_name(name_token)?;
            let (value, _) = self.parse_iconst_value()?;
            let at = name_token.span.start;
            let slot = match name.as_str() {
                "modulus" => &mut bound.modulus,
                "remainder" => &mut bound.remainder,
                _ => {
                    return Err(Error::Syntax {
                        message: format!(
                            "unrecognized hash partition bound specification \"{name}\""
                        ),
                        offset: at,
                    })
                }
            };
            if *slot != -1 {
                return Err(Error::Syntax {
                    message: format!("{name} for hash partition provided more than once"),
                    offset: at,
                });
            }
            *slot = value;
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    break;
                }
                t => return Err(self.syntax(t)),
            }
        }
        let missing = if bound.modulus == -1 {
            Some("modulus")
        } else if bound.remainder == -1 {
            Some("remainder")
        } else {
            None
        };
        match missing {
            Some(name) => Err(Error::Syntax {
                message: format!("{name} for hash partition must be specified"),
                offset: offset_usize(bound.location),
            }),
            None => Ok(()),
        }
    }

    /// `'(' expr_list ')'` at the cursor: one `a_expr` per item. A token
    /// after an item that is neither `,` nor `)` is
    /// [`Parser::expr_follow_error`]'s.
    fn table_paren_expr_list(&mut self) -> Result<Vec<Node>> {
        self.expect_token(TokenKind::LParen)?;
        let mut list = Vec::new();
        loop {
            list.push(*self.parse_expr()?);
            match self.peek() {
                Some(t) if t.kind == TokenKind::Comma => self.bump(),
                Some(t) if t.kind == TokenKind::RParen => {
                    self.bump();
                    return Ok(list);
                }
                t => return Err(self.expr_follow_error(t)),
            }
        }
    }
}

/// A tree location back to a byte offset (for an error at it).
fn offset_usize(location: i32) -> usize {
    usize::try_from(location).unwrap_or_default()
}

/// `makeTypeNameFromNameList(names)` with `location`: `typemod` -1.
pub(in crate::parser) fn type_name_from_names(names: Vec<Node>, location: i32) -> TypeName {
    TypeName {
        names,
        typemod: -1,
        location,
        ..TypeName::default()
    }
}

/// A `RangeVar` as a `Node` (a `def` of `INHERIT parent`).
pub(in crate::parser) fn range_var_def(range_var: RangeVar) -> Node {
    range_var_node(range_var)
}

/// A `List` of `items` as a `Node` (an `AlterTableCmd`'s `def` list).
pub(in crate::parser) fn list_def(items: Vec<Node>) -> Node {
    list_node(items)
}

/// A `String` as a `Node`.
pub(in crate::parser) fn string_def(sval: String) -> Node {
    string_node(sval)
}

/// An `Integer` as a `Node`.
pub(in crate::parser) fn integer_node(ival: i32) -> Node {
    node_of(node::Node::Integer(Integer { ival }))
}
