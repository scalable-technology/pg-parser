//! `DROP` of the objects the router sends to schema_obj.rs: `DropStmt`
//! (gram.y 6815), `DropTableSpaceStmt` (5085), `DropSubscriptionStmt`
//! (10838) and `DropdbStmt` (11402).
//!
//! The oracle's `objects` (`DROP TABLE a.b, c`, `DROP SCHEMA a, b`, `DROP
//! TYPE int[], setof a.b`): a `List` of `String`s per `any_name` for
//! `object_type_any_name`, a `String` per `name` for `drop_type_name`, a
//! `TypeName` per `Typename` for `TYPE` and `DOMAIN`. `behavior` is
//! `DROP_RESTRICT` unless `CASCADE`.

use super::super::super::Parser;
use super::super::common::{def_elem_node, keyword_id, make_def_elem, type_name_node};
use super::stmt_node;
use crate::error::Result;
use crate::lexer::TokenKind;
use crate::protobuf::{
    node, DropStmt, DropSubscriptionStmt, DropTableSpaceStmt, DropdbStmt, Node, ObjectType,
    Token as PgToken,
};

/// How a `DropStmt` names its objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// `any_name_list`: a `List` of `String`s per object.
    AnyName,
    /// `name_list`: a `String` per object.
    Name,
    /// `type_name_list`: a `TypeName` per object.
    Type,
}

impl Parser<'_> {
    /// `DROP <object> ...` at the cursor (`DROP`). The object keywords
    /// (gram.y `object_type_any_name`, `drop_type_name`, 6950 to 6990):
    /// `TABLE`, `SEQUENCE`, `VIEW`, `MATERIALIZED VIEW`, `INDEX`, `FOREIGN
    /// TABLE`, `COLLATION`, `CONVERSION`, `STATISTICS`, `TEXT SEARCH
    /// PARSER|DICTIONARY|TEMPLATE|CONFIGURATION` take an `any_name_list`;
    /// `ACCESS METHOD`, `EXTENSION`, `FOREIGN DATA WRAPPER`, `PUBLICATION`,
    /// `SCHEMA`, `SERVER` a `name_list`; `TYPE`, `DOMAIN` a
    /// `type_name_list`. A second keyword that does not follow its first
    /// is a syntax error there (no other `DROP` rule starts so).
    pub(in crate::parser) fn parse_drop(&mut self) -> Result<Node> {
        use ObjectType as O;
        use PgToken as T;
        self.bump();
        let Some(first) = keyword_id(self.peek()) else {
            return Err(self.syntax(self.peek()));
        };
        let second = keyword_id(self.peek_nth(1));
        let (kind, names, len) = match first {
            T::Table => (O::ObjectTable, Names::AnyName, 1),
            T::Sequence => (O::ObjectSequence, Names::AnyName, 1),
            T::View => (O::ObjectView, Names::AnyName, 1),
            T::Index => (O::ObjectIndex, Names::AnyName, 1),
            T::Collation => (O::ObjectCollation, Names::AnyName, 1),
            T::ConversionP => (O::ObjectConversion, Names::AnyName, 1),
            T::Statistics => (O::ObjectStatisticExt, Names::AnyName, 1),
            T::Materialized if second == Some(T::View) => (O::ObjectMatview, Names::AnyName, 2),
            T::Foreign if second == Some(T::Table) => (O::ObjectForeignTable, Names::AnyName, 2),
            T::Foreign if second == Some(T::DataP) => {
                if keyword_id(self.peek_nth(2)) != Some(T::Wrapper) {
                    return Err(self.syntax(self.peek_nth(2)));
                }
                (O::ObjectFdw, Names::Name, 3)
            }
            T::TextP if second == Some(T::Search) => {
                let kind = match keyword_id(self.peek_nth(2)) {
                    Some(T::Parser) => O::ObjectTsparser,
                    Some(T::Dictionary) => O::ObjectTsdictionary,
                    Some(T::Template) => O::ObjectTstemplate,
                    Some(T::Configuration) => O::ObjectTsconfiguration,
                    _ => return Err(self.syntax(self.peek_nth(2))),
                };
                (kind, Names::AnyName, 3)
            }
            T::Access if second == Some(T::Method) => (O::ObjectAccessMethod, Names::Name, 2),
            T::Extension => (O::ObjectExtension, Names::Name, 1),
            T::Publication => (O::ObjectPublication, Names::Name, 1),
            T::Schema => (O::ObjectSchema, Names::Name, 1),
            T::Server => (O::ObjectForeignServer, Names::Name, 1),
            T::TypeP => (O::ObjectType, Names::Type, 1),
            T::DomainP => (O::ObjectDomain, Names::Type, 1),
            T::Subscription => return self.parse_drop_subscription(),
            T::Tablespace => return self.parse_drop_tablespace(),
            T::Database => return self.parse_dropdb(),
            T::Materialized | T::Foreign | T::TextP | T::Access => {
                return Err(self.syntax(self.peek_nth(1)))
            }
            _ => return Err(self.unsupported_here("DROP of this object")),
        };
        self.pos += len;
        let concurrent = kind == O::ObjectIndex && self.eat_keyword(T::Concurrently);
        let missing_ok = self.parse_opt_if_exists();
        let objects = match names {
            Names::AnyName => self.parse_any_name_list()?,
            Names::Name => self.parse_name_list()?,
            Names::Type => {
                let mut list = vec![type_name_node(self.parse_typename()?)];
                while self.peek().is_some_and(|t| t.kind == TokenKind::Comma) {
                    self.bump();
                    list.push(type_name_node(self.parse_typename()?));
                }
                list
            }
        };
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::DropStmt(DropStmt {
            objects,
            remove_type: kind.into(),
            behavior: behavior.into(),
            missing_ok,
            concurrent,
        })))
    }

    /// `DropSubscriptionStmt: DROP SUBSCRIPTION [IF EXISTS] name
    /// opt_drop_behavior` (gram.y 10838), the cursor at `SUBSCRIPTION`.
    fn parse_drop_subscription(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let subname = self.parse_col_id()?;
        let behavior = self.parse_opt_drop_behavior();
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::DropSubscriptionStmt(
            DropSubscriptionStmt {
                subname,
                missing_ok,
                behavior: behavior.into(),
            },
        )))
    }

    /// `DropTableSpaceStmt: DROP TABLESPACE [IF EXISTS] name` (gram.y
    /// 5085), the cursor at `TABLESPACE`. No `CASCADE` or `RESTRICT`.
    fn parse_drop_tablespace(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let tablespacename = self.parse_col_id()?;
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::DropTableSpaceStmt(
            DropTableSpaceStmt {
                tablespacename,
                missing_ok,
            },
        )))
    }

    /// `DropdbStmt: DROP DATABASE [IF EXISTS] name [opt_with '('
    /// drop_option_list ')']` (gram.y 11402), the cursor at `DATABASE`.
    /// `drop_option: FORCE`, a `force` `DefElem` with no argument at it.
    fn parse_dropdb(&mut self) -> Result<Node> {
        self.bump();
        let missing_ok = self.parse_opt_if_exists();
        let dbname = self.parse_col_id()?;
        let mut options = Vec::new();
        let with = self.parse_opt_with();
        if with || self.peek().is_some_and(|t| t.kind == TokenKind::LParen) {
            self.expect_token(TokenKind::LParen)?;
            loop {
                let location = self.expect_kw(PgToken::Force)?;
                options.push(def_elem_node(make_def_elem("force".into(), None, location)));
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => self.bump(),
                    _ => break,
                }
            }
            self.expect_token(TokenKind::RParen)?;
        }
        self.finish_stmt()?;
        Ok(stmt_node(node::Node::DropdbStmt(DropdbStmt {
            dbname,
            missing_ok,
            options,
        })))
    }
}
