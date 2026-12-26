//! Sequence options (gram.y `SeqOptList`, `SeqOptElem`, 4887 to 4945),
//! shared by `CREATE SEQUENCE` / `ALTER SEQUENCE` (schema_obj.rs) and
//! identity columns (table.rs: `GENERATED ... AS IDENTITY (seq_opts)`,
//! `ALTER COLUMN ... SET seq_opt`).
//!
//! Each element is a `DefElem` at its first keyword, as `makeDefElem`
//! builds it. The oracle (`CREATE SEQUENCE s AS int CACHE 1 CYCLE NO
//! CYCLE INCREMENT BY 2 MAXVALUE 4 NO MAXVALUE MINVALUE -5 NO MINVALUE
//! OWNED BY a.b START WITH 6 RESTART RESTART WITH 9 SEQUENCE NAME x.y
//! LOGGED UNLOGGED`): `as` (a `TypeName`), `cache`, `increment`,
//! `maxvalue`, `minvalue`, `start`, `restart` (a `NumericOnly`: `Integer`
//! or `Float`), `cycle` (a `Boolean`), `owned_by` and `sequence_name` (a
//! `List` of `String`s); `NO MAXVALUE`, `NO MINVALUE`, `RESTART`,
//! `LOGGED` and `UNLOGGED` have no argument.

// The sequence statements (schema_obj.rs) and identity columns (table.rs)
// call these; until then only the tests do.
#![cfg_attr(not(test), allow(dead_code))]

use super::super::{is_keyword, offset_i32, Parser};
use super::common::{def_elem_node, is_op, keyword_id, list_node, make_def_elem};
use crate::error::Result;
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{node, Boolean, Node, Token as PgToken, TypeName};

/// Whether `token` starts a `SeqOptElem`: `AS`, `CACHE`, `CYCLE`, `NO`,
/// `INCREMENT`, `LOGGED`, `MAXVALUE`, `MINVALUE`, `OWNED`, `SEQUENCE`,
/// `START`, `RESTART` or `UNLOGGED`.
pub(in crate::parser) fn starts_seq_opt_elem(token: Option<&Token>) -> bool {
    matches!(
        keyword_id(token),
        Some(
            PgToken::As
                | PgToken::Cache
                | PgToken::Cycle
                | PgToken::No
                | PgToken::Increment
                | PgToken::Logged
                | PgToken::Maxvalue
                | PgToken::Minvalue
                | PgToken::Owned
                | PgToken::Sequence
                | PgToken::Start
                | PgToken::Restart
                | PgToken::Unlogged
        )
    )
}

/// A `Boolean` node (`makeBoolean`).
fn boolean_node(boolval: bool) -> Node {
    Node {
        node: Some(node::Node::Boolean(Boolean { boolval })),
    }
}

impl Parser<'_> {
    /// `SeqOptList: SeqOptElem+` at the cursor: one `DefElem` per element,
    /// read until a token that starts no `SeqOptElem`
    /// ([`starts_seq_opt_elem`]). At least one: the first is
    /// [`Parser::parse_seq_opt_elem`]'s, so a token that starts none is a
    /// syntax error there. What may follow the list is the caller's.
    pub(in crate::parser) fn parse_seq_opt_list(&mut self) -> Result<Vec<Node>> {
        let mut list = vec![self.parse_seq_opt_elem()?];
        while starts_seq_opt_elem(self.peek()) {
            list.push(self.parse_seq_opt_elem()?);
        }
        Ok(list)
    }

    /// One `SeqOptElem` (gram.y 4891) at the cursor, as its `DefElem` node
    /// at its first keyword.
    ///
    /// - `NO` takes only `CYCLE`, `MAXVALUE` or `MINVALUE` (the oracle:
    ///   `NO x` at `x`, `NO` at the end);
    /// - `INCREMENT [BY]`, `START [WITH]`, `CACHE`, `MAXVALUE` and
    ///   `MINVALUE` take a `NumericOnly` ([`Parser::parse_numeric_only`]:
    ///   `-0x10` is -16, `99999999999` a `Float`);
    /// - `RESTART` takes `[WITH] NumericOnly` when `WITH` or a number or a
    ///   sign follows it, else nothing (`RESTART WITH` and `RESTART +` at
    ///   the end are syntax errors);
    /// - `OWNED BY` and `SEQUENCE NAME` take an `any_name` (`a.b.c.d`,
    ///   `none`; `a.*` is a syntax error at `*`);
    /// - `AS` takes a `SimpleTypename` ([`Parser::parse_simple_typename`]):
    ///   no `SETOF` and no array bounds (`AS int[]` at `[`).
    ///
    /// A token that starts no `SeqOptElem` is a syntax error at it: every
    /// caller decides its other rules before it calls this.
    pub(in crate::parser) fn parse_seq_opt_elem(&mut self) -> Result<Node> {
        let Some(first) = self.peek() else {
            return Err(self.syntax(None));
        };
        let location = offset_i32(first.span.start)?;
        let Some(id) = keyword_id(Some(first)).filter(|_| starts_seq_opt_elem(Some(first))) else {
            return Err(self.syntax(Some(first)));
        };
        self.bump();
        let (name, arg) = match id {
            PgToken::As => (
                "as",
                Some(super::common::type_name_node(self.parse_simple_typename()?)),
            ),
            PgToken::Cache => ("cache", Some(self.parse_numeric_only()?.0.into_node())),
            PgToken::Cycle => ("cycle", Some(boolean_node(true))),
            PgToken::No => match keyword_id(self.peek()) {
                Some(PgToken::Cycle) => {
                    self.bump();
                    ("cycle", Some(boolean_node(false)))
                }
                Some(PgToken::Maxvalue) => {
                    self.bump();
                    ("maxvalue", None)
                }
                Some(PgToken::Minvalue) => {
                    self.bump();
                    ("minvalue", None)
                }
                _ => return Err(self.syntax(self.peek())),
            },
            PgToken::Increment => {
                self.eat_keyword(PgToken::By);
                ("increment", Some(self.parse_numeric_only()?.0.into_node()))
            }
            PgToken::Logged => ("logged", None),
            PgToken::Unlogged => ("unlogged", None),
            PgToken::Maxvalue => ("maxvalue", Some(self.parse_numeric_only()?.0.into_node())),
            PgToken::Minvalue => ("minvalue", Some(self.parse_numeric_only()?.0.into_node())),
            PgToken::Owned => {
                self.expect_kw(PgToken::By)?;
                ("owned_by", Some(list_node(self.parse_any_name_nodes()?)))
            }
            PgToken::Sequence => {
                self.expect_kw(PgToken::NameP)?;
                (
                    "sequence_name",
                    Some(list_node(self.parse_any_name_nodes()?)),
                )
            }
            PgToken::Start => {
                self.parse_opt_with();
                ("start", Some(self.parse_numeric_only()?.0.into_node()))
            }
            PgToken::Restart => {
                let with = self.parse_opt_with();
                let number = with
                    || self.at_numeric_only()
                    || is_op(self.sql, self.peek(), "+")
                    || is_op(self.sql, self.peek(), "-");
                let arg = if number {
                    Some(self.parse_numeric_only()?.0.into_node())
                } else {
                    None
                };
                ("restart", arg)
            }
            _ => return Err(self.syntax(Some(first))),
        };
        Ok(def_elem_node(make_def_elem(name.into(), arg, location)))
    }

    /// `SimpleTypename` (gram.y 14072) at the cursor with its
    /// `opt_type_modifiers`: the `Typename` of [`Parser::parse_typename`]
    /// with no `SETOF` before it and no array bounds after it (the oracle:
    /// `CREATE SEQUENCE s AS setof int` at `setof`, `AS int[]` at `[`,
    /// `AS int ARRAY` at `ARRAY`, which the caller sees next).
    ///
    /// Not on any recursion: each type modifier is a [`Parser::parse_expr`]
    /// from this frame, inside one nesting level.
    pub(in crate::parser) fn parse_simple_typename(&mut self) -> Result<TypeName> {
        if let Some(t) = self.peek().filter(|t| is_keyword(t, PgToken::Setof)) {
            return Err(self.syntax(Some(t)));
        }
        let (mut type_name, modifiers) = self.parse_simple_type_name()?;
        if let Some(open) = self
            .peek()
            .filter(|t| modifiers && t.kind == TokenKind::LParen)
        {
            self.enter(open)?;
            self.bump();
            loop {
                let item = self.parse_expr()?;
                type_name.typmods.push(*item);
                match self.peek() {
                    Some(t) if t.kind == TokenKind::Comma => self.bump(),
                    Some(t) if t.kind == TokenKind::RParen => {
                        self.bump();
                        break;
                    }
                    Some(t) if is_keyword(t, PgToken::Order) => return Err(self.syntax(Some(t))),
                    t => return Err(self.after_type_modifier(t, false)),
                }
            }
            self.leave();
        }
        Ok(*type_name)
    }
}

#[cfg(test)]
mod tests {
    //! The options on the oracle's trees: each expected `DefElem` is
    //! written from `pg-parser-oracle dump-ast` of the whole `CREATE
    //! SEQUENCE` statement, and the list is read from that same text with
    //! the cursor past `CREATE SEQUENCE s`, so every location is the
    //! oracle's. crates/pg-parser-oracle/tests/ddl_schema_obj.rs compares
    //! the whole statements with the oracle itself.

    use super::super::super::{base_tokens, Parser};
    use crate::error::{Error, Result};
    use crate::protobuf::{
        a_const, node, AConst, Boolean, DefElem, DefElemAction, Float, Integer, List, Node,
        String as PgString, TypeName,
    };

    fn run<T>(sql: &str, f: impl FnOnce(&mut Parser<'_>) -> Result<T>) -> (Result<T>, usize) {
        let base = base_tokens(sql).expect("the test SQL lexes");
        let mut parser = Parser {
            sql,
            tokens: &base.tokens,
            unicode: &base.unicode,
            pos: 3,
            depth: 0,
            max_depth: 256,
            height: 0,
            subquery: None,
            c_expr_at: None,
            json_query: None,
            last_operand: (usize::MAX, usize::MAX),
            last_cast: usize::MAX,
        };
        let result = f(&mut parser);
        (result, parser.pos)
    }

    fn wrap(n: node::Node) -> Node {
        Node { node: Some(n) }
    }

    fn def(name: &str, arg: Option<node::Node>, location: i32) -> Node {
        wrap(node::Node::DefElem(Box::new(DefElem {
            defnamespace: String::new(),
            defname: name.into(),
            arg: arg.map(|a| Box::new(wrap(a))),
            defaction: DefElemAction::DefelemUnspec.into(),
            location,
        })))
    }

    fn int(ival: i32) -> Option<node::Node> {
        Some(node::Node::Integer(Integer { ival }))
    }

    fn float(fval: &str) -> Option<node::Node> {
        Some(node::Node::Float(Float { fval: fval.into() }))
    }

    fn boolean(boolval: bool) -> Option<node::Node> {
        Some(node::Node::Boolean(Boolean { boolval }))
    }

    fn strings(items: &[&str]) -> Vec<Node> {
        items
            .iter()
            .map(|s| wrap(node::Node::String(PgString { sval: (*s).into() })))
            .collect()
    }

    fn names(items: &[&str]) -> Option<node::Node> {
        Some(node::Node::List(List {
            items: strings(items),
        }))
    }

    fn iconst(ival: i32, location: i32) -> Node {
        wrap(node::Node::AConst(AConst {
            isnull: false,
            location,
            val: Some(a_const::Val::Ival(Integer { ival })),
        }))
    }

    #[test]
    fn every_seq_opt_elem_matches_the_oracle_dump() {
        let sql = "CREATE SEQUENCE s AS numeric(3,2) CACHE 1.5 NO CYCLE CYCLE INCREMENT BY -3 \
                   NO MAXVALUE MINVALUE +2 OWNED BY a.b START WITH 6 RESTART RESTART 9 \
                   SEQUENCE NAME x LOGGED UNLOGGED";
        let numeric = TypeName {
            names: strings(&["pg_catalog", "numeric"]),
            typmods: vec![iconst(3, 29), iconst(2, 31)],
            typemod: -1,
            location: 21,
            ..TypeName::default()
        };
        let (list, end) = run(sql, |p| p.parse_seq_opt_list());
        assert_eq!(end, base_tokens(sql).expect("lexes").tokens.len());
        assert_eq!(
            list.expect("the list parses"),
            vec![
                def("as", Some(node::Node::TypeName(numeric)), 18),
                def("cache", float("1.5"), 34),
                def("cycle", boolean(false), 44),
                def("cycle", boolean(true), 53),
                def("increment", int(-3), 59),
                def("maxvalue", None, 75),
                def("minvalue", int(2), 87),
                def("owned_by", names(&["a", "b"]), 99),
                def("start", int(6), 112),
                def("restart", None, 125),
                def("restart", int(9), 133),
                def("sequence_name", names(&["x"]), 143),
                def("logged", None, 159),
                def("unlogged", None, 166),
            ]
        );
    }

    #[test]
    fn restart_with_a_float_and_a_large_integer_match_the_oracle_dump() {
        let sql =
            "CREATE SEQUENCE s RESTART WITH -1.5 NO MINVALUE MAXVALUE 99999999999 INCREMENT 1";
        let (list, _) = run(sql, |p| p.parse_seq_opt_list());
        assert_eq!(
            list.expect("the list parses"),
            vec![
                def("restart", float("-1.5"), 18),
                def("minvalue", None, 36),
                def("maxvalue", float("99999999999"), 48),
                def("increment", int(1), 69),
            ]
        );
    }

    /// The list stops at a token that starts no element, and leaves it.
    #[test]
    fn the_list_stops_before_a_token_that_starts_no_element() {
        let (list, end) = run("CREATE SEQUENCE s CYCLE )", |p| p.parse_seq_opt_list());
        assert_eq!(list.expect("parses").len(), 1);
        assert_eq!(end, 4);
    }

    /// The oracle rejects each of these at the byte named.
    #[test]
    fn bad_elements_are_syntax_errors_where_the_oracle_rejects() {
        for (sql, offset) in [
            ("CREATE SEQUENCE s NO", 20),
            ("CREATE SEQUENCE s NO x", 21),
            ("CREATE SEQUENCE s RESTART WITH", 30),
            ("CREATE SEQUENCE s RESTART +", 27),
            ("CREATE SEQUENCE s AS setof int", 21),
            ("CREATE SEQUENCE s OWNED BY a.*", 29),
            ("CREATE SEQUENCE s OWNED a", 24),
            ("CREATE SEQUENCE s SEQUENCE NAME select", 32),
            ("CREATE SEQUENCE s CACHE x", 24),
            ("CREATE SEQUENCE s x", 18),
        ] {
            let (result, _) = run(sql, |p| p.parse_seq_opt_list());
            assert!(
                matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
                "{sql:?}: must be Syntax at {offset}: {result:?}"
            );
        }
    }
}
