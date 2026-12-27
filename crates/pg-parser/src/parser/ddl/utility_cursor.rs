//! PG17 DeclareCursorStmt (gram.y 12605 to 12633).

use crate::error::Result;
use crate::parser::ddl::common::{keyword_id, node_of};
use crate::parser::Parser;
use crate::protobuf::{node, DeclareCursorStmt, Node, Token as PgToken};

// PostgreSQL's parsenodes.h; each value is verified with dump-ast.
const CURSOR_OPT_BINARY: i32 = 0x0001;
const CURSOR_OPT_SCROLL: i32 = 0x0002;
const CURSOR_OPT_NO_SCROLL: i32 = 0x0004;
const CURSOR_OPT_INSENSITIVE: i32 = 0x0008;
const CURSOR_OPT_ASENSITIVE: i32 = 0x0010;
const CURSOR_OPT_HOLD: i32 = 0x0020;
const CURSOR_OPT_FAST_PLAN: i32 = 0x0100;

impl Parser<'_> {
    #[inline(never)]
    pub(super) fn parse_declare_cursor_stmt(&mut self) -> Result<Node> {
        let stmt = self.parse_declare_cursor_inner();
        self.finished(stmt)
    }

    /// Also used by EXPLAIN's ExplainableStmt. Only SelectStmt may follow
    /// FOR; read_query keeps DML outside that slot while allowing DML CTEs.
    #[inline(never)]
    pub(super) fn parse_declare_cursor_inner(&mut self) -> Result<Node> {
        self.expect_kw(PgToken::Declare)?;
        let portalname = self.parse_col_id()?;
        // The raw grammar ORs repeated and conflicting options without
        // rejecting them, and always adds FAST_PLAN.
        let mut options = CURSOR_OPT_FAST_PLAN;
        loop {
            let option = match keyword_id(self.peek()) {
                Some(PgToken::Binary) => CURSOR_OPT_BINARY,
                Some(PgToken::Scroll) => CURSOR_OPT_SCROLL,
                Some(PgToken::No) => CURSOR_OPT_NO_SCROLL,
                Some(PgToken::Insensitive) => CURSOR_OPT_INSENSITIVE,
                Some(PgToken::Asensitive) => CURSOR_OPT_ASENSITIVE,
                _ => break,
            };
            self.bump();
            if option == CURSOR_OPT_NO_SCROLL {
                self.expect_kw(PgToken::Scroll)?;
            }
            options |= option;
        }
        self.expect_kw(PgToken::Cursor)?;
        if self.eat_keyword(PgToken::With) {
            self.expect_kw(PgToken::Hold)?;
            options |= CURSOR_OPT_HOLD;
        } else if self.eat_keyword(PgToken::Without) {
            self.expect_kw(PgToken::Hold)?;
        }
        self.expect_kw(PgToken::For)?;
        let query = self.read_query()?;
        Ok(node_of(node::Node::DeclareCursorStmt(Box::new(
            DeclareCursorStmt {
                portalname,
                options,
                query: Some(query),
            },
        ))))
    }
}
