//! PG17 CreatePublicationStmt, AlterPublicationStmt, and publication-list
//! preprocessing (gram.y's PublicationObjSpec and preprocess_pubobj_list).
//! DROP PUBLICATION remains in schema_obj_drop.rs.

use crate::error::Result;
use crate::lexer::TokenKind;
use crate::parser::{offset_i32, Parser};
use crate::protobuf::{
    node, AlterPublicationAction as Action, AlterPublicationStmt, CreatePublicationStmt, Node,
    ObjectType, PublicationObjSpec, PublicationObjSpecType as Kind, PublicationTable, Token as T,
};

use super::super::common::{is_op, keyword_id, node_of, AlterForms, AlterTarget};

impl Parser<'_> {
    /// CREATE PUBLICATION at PUBLICATION. Options use gram.y's definition,
    /// including unknown option names: their validation is execution's job.
    pub(super) fn parse_create_publication(&mut self) -> Result<Node> {
        self.expect_kw(T::Publication)?;
        let mut stmt = Box::<CreatePublicationStmt>::default();
        stmt.pubname = self.parse_col_id()?;
        if self.eat_keyword(T::For) {
            if self.eat_keyword(T::All) {
                self.expect_kw(T::Tables)?;
                stmt.for_all_tables = true;
            } else {
                stmt.pubobjects = self.parse_publication_objects()?;
            }
        }
        stmt.options = self.parse_opt_definition()?;
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreatePublicationStmt(*stmt)))
    }

    /// ALTER PUBLICATION after PUBLICATION. SET followed by '(' is an
    /// options change; otherwise SET, ADD and DROP take publication objects.
    pub(super) fn parse_alter_publication(&mut self) -> Result<Node> {
        let mut stmt = Box::<AlterPublicationStmt>::default();
        stmt.pubname = self.parse_col_id()?;
        // C's zero-initialized action is AP_AddObjects, even for options.
        stmt.action = Action::ApAddObjects.into();
        match keyword_id(self.peek()) {
            Some(T::Rename | T::Owner) => {
                return self.parse_alter_forms(
                    ObjectType::ObjectPublication,
                    AlterTarget::Name(stmt.pubname),
                    AlterForms {
                        rename: true,
                        owner: true,
                        set_schema: false,
                        only: true,
                    },
                );
            }
            Some(T::Set)
                if self
                    .peek_nth(1)
                    .is_some_and(|t| t.kind == TokenKind::LParen) =>
            {
                self.bump();
                stmt.options = self.parse_definition()?;
            }
            Some(T::AddP | T::Set | T::Drop) => {
                stmt.action = match keyword_id(self.peek()) {
                    Some(T::Set) => Action::ApSetObjects,
                    Some(T::Drop) => Action::ApDropObjects,
                    _ => Action::ApAddObjects,
                }
                .into();
                self.bump();
                stmt.pubobjects = self.parse_publication_objects()?;
            }
            _ => return Err(self.syntax(self.peek())),
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::AlterPublicationStmt(*stmt)))
    }

    /// pub_obj_list with preprocess_pubobj_list's state. A bare name inherits
    /// TABLE or TABLES IN SCHEMA from the last explicit prefix. The two schema
    /// kinds also switch according to whether the item names CURRENT_SCHEMA.
    fn parse_publication_objects(&mut self) -> Result<Vec<Node>> {
        let mut objects = Vec::new();
        let mut previous = Kind::PublicationobjContinuation;
        loop {
            let first = self.peek();
            let mut object = self.parse_publication_object()?;
            let mut kind = object.pubobjtype();
            if kind == Kind::PublicationobjContinuation {
                if previous == Kind::PublicationobjContinuation {
                    return Err(self.syntax(first));
                }
                kind = previous;
            }
            match kind {
                Kind::PublicationobjTable => {
                    if object.pubtable.is_none() {
                        if object.name.is_empty() {
                            return Err(self.syntax(first));
                        }
                        // A bare continuation's RangeVar has makeRangeVar's
                        // defaults, including inh=true and its name's location.
                        object.pubtable = Some(Box::new(PublicationTable {
                            relation: Some(crate::protobuf::RangeVar {
                                relname: std::mem::take(&mut object.name),
                                inh: true,
                                relpersistence: "p".into(),
                                location: object.location,
                                ..Default::default()
                            }),
                            ..Default::default()
                        }));
                    }
                }
                Kind::PublicationobjTablesInSchema | Kind::PublicationobjTablesInCurSchema => {
                    // A qualified name, ONLY, '*', columns or a filter forces
                    // a PublicationTable, which cannot be a schema object.
                    if object.pubtable.is_some() {
                        return Err(self.syntax(first));
                    }
                    kind = if object.name.is_empty() {
                        Kind::PublicationobjTablesInCurSchema
                    } else {
                        Kind::PublicationobjTablesInSchema
                    };
                }
                _ => return Err(self.syntax(first)),
            }
            previous = kind;
            object.pubobjtype = kind.into();
            objects.push(node_of(node::Node::PublicationObjSpec(object)));
            if !self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                return Ok(objects);
            }
            self.bump();
        }
    }

    /// PublicationObjSpec before preprocessing. Explicit TABLE and extended
    /// relation_expr forms have location=0; other continuations name their
    /// first token. Only TABLES followed by IN selects the schema production.
    fn parse_publication_object(&mut self) -> Result<Box<PublicationObjSpec>> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let mut object = Box::<PublicationObjSpec>::default();
        if self.at_keyword(T::Tables) && keyword_id(self.peek_nth(1)) == Some(T::InP) {
            self.pos += 2;
            self.expect_kw(T::Schema)?;
            object.location = self.peek().map_or(Ok(0), |t| offset_i32(t.span.start))?;
            if self.eat_keyword(T::CurrentSchema) {
                object.pubobjtype = Kind::PublicationobjTablesInCurSchema.into();
            } else {
                object.pubobjtype = Kind::PublicationobjTablesInSchema.into();
                object.name = self.parse_col_id()?;
            }
            return Ok(object);
        }
        let explicit = self.eat_keyword(T::Table);
        object.pubobjtype = if explicit {
            Kind::PublicationobjTable
        } else {
            Kind::PublicationobjContinuation
        }
        .into();
        if !explicit && self.eat_keyword(T::CurrentSchema) {
            object.location = offset_i32(first.span.start)?;
            return Ok(object);
        }
        let relation = self.parse_relation_expr()?;
        let extended = keyword_id(Some(first)) == Some(T::Only)
            || is_op(self.sql, self.tokens.get(self.pos.saturating_sub(1)), "*");
        if !explicit && !extended {
            object.location = offset_i32(first.span.start)?;
        }
        let mut table = Box::<PublicationTable>::default();
        table.columns = self.parse_opt_column_list()?;
        if self.eat_keyword(T::Where) {
            table.where_clause = Some(self.parse_paren_a_expr()?);
        }
        if explicit
            || extended
            || !relation.schemaname.is_empty()
            || !relation.catalogname.is_empty()
            || !table.columns.is_empty()
            || table.where_clause.is_some()
        {
            table.relation = Some(relation);
            object.pubtable = Some(table);
        } else {
            object.name = relation.relname;
        }
        Ok(object)
    }
}
