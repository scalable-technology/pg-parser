//! Canonical PostgreSQL 17 SQL deparser (built in Milestone 6).

use crate::error::{Error, Result};
use crate::protobuf::{Node, ParseResult};

/// Render a parse tree back into canonical PostgreSQL SQL, like
/// `pg_query::deparse`.
///
/// # Errors
///
/// Always [`Error::Unsupported`] until the deparser is built in Milestone 6.
pub fn deparse(protobuf: &ParseResult) -> Result<String> {
    let _ = protobuf;
    Err(unsupported())
}

/// The error every deparse entry point returns until Milestone 6.
fn unsupported() -> Error {
    Error::Unsupported {
        feature: "deparse (built in Milestone 6)".into(),
        offset: 0,
    }
}

impl crate::parser::ParseResult {
    /// Render the whole tree back into SQL, like
    /// `pg_query::ParseResult::deparse`: the same as
    /// [`deparse`]`(&self.protobuf)`.
    ///
    /// # Errors
    ///
    /// Always [`Error::Unsupported`] until the deparser is built in Milestone 6.
    pub fn deparse(&self) -> Result<String> {
        deparse(&self.protobuf)
    }
}

impl ParseResult {
    /// Render this tree back into SQL, like pg_query's
    /// `protobuf::ParseResult::deparse`: the same as [`deparse`]`(self)`.
    ///
    /// # Errors
    ///
    /// Always [`Error::Unsupported`] until the deparser is built in Milestone 6.
    pub fn deparse(&self) -> Result<String> {
        deparse(self)
    }
}

impl Node {
    /// Render one node back into SQL, like pg_query's
    /// `protobuf::Node::deparse`.
    ///
    /// # Errors
    ///
    /// Always [`Error::Unsupported`] until the deparser is built in Milestone 6.
    pub fn deparse(&self) -> Result<String> {
        // pg_query wraps a copy of the node in a one-statement tree and
        // deparses that. Until M6 there is nothing to render, so skip the copy.
        let _ = self;
        Err(unsupported())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::parse;
    use crate::protobuf::{node, Node, ParseResult, RawStmt, SelectStmt};

    #[test]
    fn deparse_is_unsupported_until_m6() {
        let empty = parse("").expect("empty input parses");
        let select = ParseResult {
            version: 170004,
            stmts: vec![RawStmt {
                stmt: Some(Box::new(Node {
                    node: Some(node::Node::SelectStmt(Box::<SelectStmt>::default())),
                })),
                stmt_location: 0,
                stmt_len: 0,
            }],
        };
        for tree in [empty.protobuf, ParseResult::default(), select] {
            let result = deparse(&tree);
            assert!(
                matches!(result, Err(Error::Unsupported { offset: 0, .. })),
                "deparse must be Unsupported until M6: {result:?}"
            );
        }
    }

    /// The three `deparse(&self)` methods pg_query offers exist, so
    /// `tree.deparse()` compiles for a pg_query caller, and each is
    /// Unsupported until M6, on an empty tree and on a real one.
    #[test]
    fn deparse_methods_are_unsupported_until_m6() {
        for sql in ["", "SELECT 1, a AS b; select x"] {
            let wrapped = parse(sql).expect("seed grammar parses");
            let mut results = vec![
                ("pg_parser::ParseResult::deparse", wrapped.deparse()),
                ("protobuf::ParseResult::deparse", wrapped.protobuf.deparse()),
            ];
            for raw in &wrapped.protobuf.stmts {
                let stmt = raw.stmt.as_deref().expect("every RawStmt holds a stmt");
                results.push(("protobuf::Node::deparse", stmt.deparse()));
            }
            results.push(("protobuf::Node::deparse", Node::default().deparse()));
            assert_eq!(
                results.len(),
                2 + wrapped.protobuf.stmts.len() + 1,
                "{sql:?}"
            );
            for (name, result) in results {
                assert!(
                    matches!(&result, Err(Error::Unsupported { offset: 0, .. })),
                    "{name} must be Unsupported until M6 on {sql:?}: {result:?}"
                );
            }
        }
    }
}
