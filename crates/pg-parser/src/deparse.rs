//! Canonical PostgreSQL 17 SQL deparser (built in Milestone 6).

use crate::error::{Error, Result};
use crate::protobuf::ParseResult;

/// Render a parse tree back into canonical PostgreSQL SQL, like
/// `pg_query::deparse`.
///
/// # Errors
///
/// Always [`Error::Unsupported`] until the deparser is built in Milestone 6.
pub fn deparse(protobuf: &ParseResult) -> Result<String> {
    let _ = protobuf;
    Err(Error::Unsupported {
        feature: "deparse (built in Milestone 6)".into(),
        offset: 0,
    })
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
        for tree in [empty, ParseResult::default(), select] {
            let result = deparse(&tree);
            assert!(
                matches!(result, Err(Error::Unsupported { offset: 0, .. })),
                "deparse must be Unsupported until M6: {result:?}"
            );
        }
    }
}
