//! `CreateSchemaStmt`, `OptSchemaEltList` and `schema_stmt` (gram.y 1526–1607).

use crate::error::{Error, Result};
use crate::lexer::TokenKind;
use crate::parser::ddl::common::{keyword_id, node_of, CreateHead};
use crate::parser::ddl::seqopt::starts_seq_opt_elem;
use crate::parser::Parser;
use crate::protobuf::{node, CreateSchemaStmt, CreateSeqStmt, Node, Token as T};

impl Parser<'_> {
    /// At SCHEMA, after CREATE. An omitted name requires AUTHORIZATION.
    pub(super) fn parse_create_schema(&mut self) -> Result<Node> {
        self.bump();
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let schemaname = if self.at_keyword(T::Authorization) {
            String::new()
        } else {
            self.parse_col_id()?
        };
        let authrole = if self.eat_keyword(T::Authorization) {
            Some(self.parse_role_spec()?)
        } else {
            None
        };
        let first_element = self.peek().map(|t| t.span.start);
        let mut schema_elts = Vec::new();
        while self.at_schema_element_start() {
            schema_elts.push(self.parse_schema_element()?);
        }
        // gram.y performs this action only after reading every schema_stmt.
        // An incomplete inner statement must report its own error first.
        if if_not_exists && !schema_elts.is_empty() {
            return Err(Error::Syntax {
                message: "CREATE SCHEMA IF NOT EXISTS cannot include schema elements".into(),
                offset: first_element.unwrap_or(self.sql.len()),
            });
        }
        self.finish_stmt()?;
        Ok(node_of(node::Node::CreateSchemaStmt(CreateSchemaStmt {
            schemaname,
            authrole,
            schema_elts,
            if_not_exists,
        })))
    }

    pub(in crate::parser::ddl) fn at_schema_element_start(&self) -> bool {
        matches!(keyword_id(self.peek()), Some(T::Create | T::Grant))
    }

    /// Dispatch the six grammar productions, rather than general statements.
    /// In particular CreateStmt excludes CTAS and foreign tables, and
    /// GrantStmt excludes GrantRoleStmt even though both begin with GRANT.
    #[inline(never)]
    fn parse_schema_element(&mut self) -> Result<Node> {
        if self.at_keyword(T::Grant) {
            return self.parse_grant_stmt_inner(true);
        }
        let first = self.peek().ok_or_else(|| self.syntax(None))?;
        let head = self.read_create_head();
        match head.object {
            Some(T::Table) if !head.or_replace => {
                self.parse_create_table_inner(head.persistence.unwrap_or("p"))
            }
            Some(T::View | T::Recursive) => self.parse_schema_view(head),
            Some(T::Sequence) if !head.or_replace => self.parse_schema_sequence(head),
            Some(T::Index | T::Unique) if !head.or_replace && head.persistence.is_none() => {
                self.parse_index_stmt_inner()
            }
            Some(T::Trigger | T::Constraint) if head.persistence.is_none() => {
                self.parse_create_trigger_inner(first, head.or_replace)
            }
            _ => Err(self.syntax(self.peek())),
        }
    }

    /// `CreateSeqStmt` with an optional SeqOptList and no finish_stmt.
    fn parse_schema_sequence(&mut self, head: CreateHead) -> Result<Node> {
        self.expect_kw(T::Sequence)?;
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let mut sequence = self.parse_qualified_name()?;
        sequence.relpersistence = head.persistence.unwrap_or("p").into();
        let options = if starts_seq_opt_elem(self.peek()) {
            self.parse_seq_opt_list()?
        } else {
            Vec::new()
        };
        Ok(node_of(node::Node::CreateSeqStmt(CreateSeqStmt {
            sequence: Some(sequence),
            options,
            if_not_exists,
            ..CreateSeqStmt::default()
        })))
    }

    /// The query reader normally ends at EOF/semicolon or WITH CHECK OPTION.
    /// Give it a token window ending before the next schema_stmt. Original
    /// token indices, source offsets and decoded Unicode names stay intact.
    #[inline(never)]
    fn parse_schema_view(&mut self, head: CreateHead) -> Result<Node> {
        let tokens = self.tokens;
        let end = self.schema_view_end();
        self.tokens = &tokens[..end];
        let stmt = self.parse_create_view(head.persistence.unwrap_or("p"), head.or_replace);
        self.tokens = tokens;
        stmt
    }

    /// CREATE and GRANT are reserved AS_LABEL keywords, so at query level
    /// they can occur only after AS or '.', or start the next schema_stmt.
    /// Parentheses and brackets keep nested queries and expressions intact.
    /// Each view scans only its own tokens, so chained views stay linear.
    fn schema_view_end(&self) -> usize {
        let mut nesting = 0usize;
        let mut name = false;
        for (i, token) in self.tokens.iter().enumerate().skip(self.pos) {
            if nesting == 0 {
                if token.kind == TokenKind::Semicolon {
                    return i;
                }
                if name {
                    name = false;
                } else if matches!(keyword_id(Some(token)), Some(T::Create | T::Grant)) {
                    return i;
                } else {
                    name = token.kind == TokenKind::Dot || keyword_id(Some(token)) == Some(T::As);
                }
            }
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket => nesting += 1,
                TokenKind::RParen | TokenKind::RBracket => nesting = nesting.saturating_sub(1),
                _ => {}
            }
        }
        self.tokens.len()
    }
}
