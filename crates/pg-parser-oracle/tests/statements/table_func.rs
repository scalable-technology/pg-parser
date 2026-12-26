//! Lane table_func, parser/xmltable.rs (M3c-4) and parser/json_table.rs
//! (M3c-5): XMLTABLE and JSON_TABLE as FROM items. JSON_TABLE's NESTED
//! PATH columns recurse.

use super::Lane::TableFunc;
use super::Slot::{Expr, Name};
use super::{nest, stmt, Statement, ANYWHERE};

pub const ROWS: &[Statement] = &[
    stmt(
        "xmltable",
        TableFunc,
        "SELECT * FROM XMLTABLE ('/r' PASSING {} COLUMNS c int PATH {}, d FOR ORDINALITY) AS x",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "xmltable-namespaces",
        TableFunc,
        "SELECT * FROM XMLTABLE (XMLNAMESPACES ('u' AS n, DEFAULT 'v'), {} PASSING BY REF c COLUMNS e text DEFAULT {} NOT NULL)",
        &[Expr, Expr],
        ANYWHERE,
    ),
    stmt(
        "xmltable-lateral",
        TableFunc,
        "SELECT * FROM t, LATERAL XMLTABLE ('/r' PASSING t.x COLUMNS a int) {}",
        &[Name],
        ANYWHERE,
    ),
    stmt(
        "json-table",
        TableFunc,
        "SELECT * FROM JSON_TABLE ({}, '$' COLUMNS (c int PATH '$.c', d FOR ORDINALITY)) AS jt",
        &[Expr],
        ANYWHERE,
    ),
    stmt(
        "json-table-nested",
        TableFunc,
        "SELECT * FROM JSON_TABLE (a, '$' AS p PASSING {} AS x COLUMNS (NESTED PATH '$[*]' COLUMNS (c int))) jt",
        &[Expr],
        ANYWHERE,
    )
    .nested(nest(
        "json-table-nested-path",
        "SELECT * FROM JSON_TABLE (a, '$' COLUMNS ({}))",
        "NESTED PATH '$' COLUMNS (",
        "c int",
        ")",
        1,
    )),
    stmt(
        "json-table-exists-on-error",
        TableFunc,
        "SELECT * FROM JSON_TABLE ({}, '$' COLUMNS (e int EXISTS PATH '$.e', f json FORMAT JSON PATH '$' WITH WRAPPER) ERROR ON ERROR)",
        &[Expr],
        ANYWHERE,
    ),
];
