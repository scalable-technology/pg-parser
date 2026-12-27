//! M3c-5: `JSON_TABLE` in FROM (parser/json_table.rs), against the oracle.
//!
//! - Exact tree parity for every column kind (`FOR ORDINALITY`, a regular
//!   column with `FORMAT JSON`, `PATH`, the wrapper, the quotes and `ON
//!   EMPTY` / `ON ERROR`, `EXISTS`, `NESTED [PATH] ... COLUMNS (...)`), the
//!   context item, the path and its name, `PASSING`, `ON ERROR`, `LATERAL`
//!   and the alias, in every statement that takes a FROM item.
//! - Each rejection is the oracle's: the same message, at the byte the
//!   marker `¦` names in the case (the marker is cut out before parsing).
//!   PostgreSQL 17 has no `PLAN` clause: it is a syntax error.
//! - The 256 KiB stack checks ([`common::stack::check_frame`]) of `NESTED`
//!   columns in one another, and of subqueries through the context item,
//!   a PASSING value and a `DEFAULT` behavior.
//! - The two mutants this slice must catch: NESTED columns attached to the
//!   parent ([`nested_columns_belong_to_their_nested_column`]) and the
//!   NESTED level's `enter()` removed ([`each_nested_column_opens_a_level`]:
//!   NESTED lists are read on the heap, so without the level the height
//!   bound stops the input at another column, and no stack check sees it).

mod common;

use common::stack::{self, Frame, Shape};
use pg_parser::parser::parse_with_options;
use pg_parser::protobuf::{node, JsonTable, JsonTableColumnType, Node};
use pg_parser::{Error, ParserOptions};
use pg_parser_oracle::{classify, Outcome};

/// The marker of the byte a rejection is at.
const AT: char = '¦';

/// Both parsers accept `sql` with the same tree.
fn accepts(sql: &str) {
    let oracle = pg_query::parse(sql).map(|r| r.protobuf);
    let pure = pg_parser::parse(sql).map(|r| r.protobuf);
    assert!(oracle.is_ok(), "the oracle rejects {sql}: {oracle:?}");
    assert_eq!(
        classify(sql, &oracle, &pure),
        Outcome::Equal,
        "{sql}: {:?}",
        pure.as_ref().err()
    );
}

/// Whether both parsers reject `marked` (with [`AT`] cut out) with the
/// same message, pg-parser at the marker's byte; else what differs.
fn rejection(marked: &str) -> Result<(), String> {
    let offset = marked
        .find(AT)
        .ok_or_else(|| format!("no marker in {marked}"))?;
    let sql = marked.replacen(AT, "", 1);
    let message = match pg_query::parse(&sql) {
        Err(pg_query::Error::Parse(message)) => message,
        other => return Err(format!("{marked}: the oracle must reject it: {other:?}")),
    };
    let pure = pg_parser::parse(&sql).map(|_| ());
    let want = Err(Error::Syntax { message, offset });
    if pure == want {
        Ok(())
    } else {
        Err(format!(
            "{marked}:\n  pg-parser {pure:?}\n  want      {want:?}"
        ))
    }
}

/// Every case of `cases` is a [`rejection`]; all failures are reported.
fn rejects_all(cases: impl IntoIterator<Item = String>) {
    let failures: Vec<String> = cases
        .into_iter()
        .filter_map(|marked| rejection(&marked).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn json_table(columns: &str) -> String {
    format!("SELECT * FROM json_table(j, '$' COLUMNS ({columns}))")
}

/// The context item, the path and its name, PASSING and ON ERROR.
#[test]
fn table_clauses_match_the_oracle() {
    for sql in [
        "SELECT * FROM json_table(j, '$' COLUMNS (a int))",
        "SELECT * FROM JSON_TABLE (j, '$' COLUMNS (a int)) AS jt",
        "SELECT * FROM json_table(j format json, '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j FORMAT JSON ENCODING utf8, '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j format json encoding UTF16, '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j format json encoding utf32, '$' COLUMNS (a int))",
        "SELECT * FROM json_table(t.j -> 'a', '$' COLUMNS (a int))",
        "SELECT * FROM json_table('{}'::jsonb, '$' COLUMNS (a int))",
        "SELECT * FROM json_table($1, '$' COLUMNS (a int))",
        "SELECT * FROM json_table((SELECT j FROM t), '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j '$', '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$.a[*]' AS p COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' AS \"P\" COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' as columns COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' as nested COLUMNS (a int))",
        "SELECT * FROM json_table(j, ('$') COLUMNS (a int))",
        "SELECT * FROM json_table(j, (('$')) AS p COLUMNS (a int))",
        "SELECT * FROM json_table(j, E'$\\n' COLUMNS (a int))",
        "SELECT * FROM json_table(j, $$$.a$$ COLUMNS (a int))",
        "SELECT * FROM json_table(j, U&'\\0024' UESCAPE '!' COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$'\n'.a' COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' PASSING 1 AS x COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' PASSING 1 AS x, b FORMAT JSON AS y COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' passing 1 as select, 2 as \"X\" COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' AS p PASSING a + 1 AS x COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) ERROR ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) EMPTY ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) EMPTY ARRAY ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) EMPTY OBJECT ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) NULL ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) TRUE ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) FALSE ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) UNKNOWN ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) DEFAULT 1 ON ERROR)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int) DEFAULT (SELECT 1) + a ON ERROR)",
    ] {
        accepts(sql);
    }
}

/// Every column kind, each clause of each, and the keywords that may
/// name a column.
#[test]
fn column_kinds_match_the_oracle() {
    for columns in [
        "o FOR ORDINALITY",
        "a for ordinality, b for ordinality",
        "\"X\" for ordinality",
        "a int",
        "a int PATH '$.a'",
        "a text PATH E'$.\\x61'",
        "a int path U&'\\0024' UESCAPE '!'",
        "a int WITH WRAPPER",
        "a int WITH ARRAY WRAPPER",
        "a int WITH CONDITIONAL WRAPPER",
        "a int WITH CONDITIONAL ARRAY WRAPPER",
        "a int WITH UNCONDITIONAL WRAPPER",
        "a int WITH UNCONDITIONAL ARRAY WRAPPER",
        "a int WITHOUT WRAPPER",
        "a int WITHOUT ARRAY WRAPPER",
        "a int KEEP QUOTES",
        "a int KEEP QUOTES ON SCALAR STRING",
        "a int OMIT QUOTES",
        "a int OMIT QUOTES ON SCALAR STRING",
        "a int NULL ON EMPTY",
        "a int ERROR ON ERROR",
        "a int EMPTY ON EMPTY",
        "a int empty array on empty empty object on error",
        "a int unknown on error",
        "a int default 1 on empty default 2 on error",
        "a int default a + 1 on empty",
        "a int default default on error",
        "a int path '$' with wrapper keep quotes null on empty error on error",
        "a int without wrapper omit quotes on scalar string",
        "a int FORMAT JSON",
        "a jsonb format json path '$'",
        "a int format json encoding utf16 path '$' with wrapper",
        "a text FORMAT JSON ENCODING UTF8 KEEP QUOTES DEFAULT '1' ON EMPTY",
        "e int EXISTS",
        "e int exists path '$.a'",
        "e bool exists path '$.a' error on error",
        "e int exists error on error",
        "e int exists true on error",
        "e int exists unknown on error",
        "e int exists empty on error",
        "e int exists default 1 on error",
        "NESTED '$' COLUMNS (a int)",
        "NESTED PATH '$[*]' COLUMNS (a int, b for ordinality)",
        "nested path '$' as n COLUMNS (a int)",
        "nested path '$' as columns columns (a int)",
        "nested E'$' columns (a int)",
        "nested $$x$$ columns (a int)",
        "nested U&'x' columns (a int)",
        "nested path U&'x' UESCAPE '!' columns (a int)",
        "a int, nested path '$' columns (b int, nested '$' columns (c for ordinality))",
        "nested '$' columns (a int), nested '$.b' as q columns (b int exists)",
        "nested '$' columns (o for ordinality, a int path '$' default 1 on error, \
         e int exists, f json format json, nested '$' as z columns (g text))",
        "nested int",
        "nested nested",
        "path int",
        "a path",
        "a path path '$'",
        "exists int",
        "ordinality int",
        "columns int, json_table int, format int, error int",
        "a int[] path '$'",
        "a int[3][] path '$'",
        "a int array path '$'",
        "a int array[3] path '$'",
        "a setof int path '$'",
        "a varchar(10) path '$'",
        "a numeric(10, 2)",
        "a t(1 + 1, (SELECT 1))",
        "a interval day to second path '$'",
        "a interval(3)",
        "a timestamp(3) with time zone path '$'",
        "a time without time zone",
        "a double precision path '$'",
        "a bit varying(3)",
        "a national character varying(2)",
        "a s.t path '$'",
        "a json format json",
    ] {
        accepts(&json_table(columns));
    }
}

/// `LATERAL`, the alias, joins, and JSON_TABLE in each statement and
/// context that takes a FROM item.
#[test]
fn from_items_match_the_oracle() {
    for sql in [
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) x",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) AS x (b)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) x (b, c)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) nested",
        "SELECT * FROM LATERAL json_table(j, '$' COLUMNS (a int))",
        "SELECT * FROM LATERAL json_table(j, '$' COLUMNS (a int)) AS x (y)",
        "SELECT * FROM t, LATERAL json_table(t.j, '$' COLUMNS (a int)) x",
        "SELECT * FROM t JOIN json_table(t.j, '$' COLUMNS (a int)) x ON true",
        "SELECT * FROM t JOIN LATERAL json_table(t.j, '$' COLUMNS (a int)) x ON true",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) x CROSS JOIN t",
        "SELECT * FROM (json_table(j, '$' COLUMNS (a int)) x JOIN t ON true)",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) x, json_table(x.a, '$' COLUMNS (b int)) y",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int)) WHERE true",
        "SELECT (SELECT a FROM json_table(j, '$' COLUMNS (a int)))",
        "SELECT * FROM (SELECT * FROM json_table(j, '$' COLUMNS (a int))) s",
        "SELECT * FROM json_table((SELECT j FROM json_table(k, '$' COLUMNS (j int))), '$' COLUMNS (a int))",
        "WITH w AS (SELECT * FROM json_table(j, '$' COLUMNS (a int))) SELECT 1",
        "SELECT 1 UNION SELECT a FROM json_table(j, '$' COLUMNS (a int))",
        "DELETE FROM t USING json_table(j, '$' COLUMNS (a int)) x",
        "UPDATE t SET a = 1 FROM json_table(j, '$' COLUMNS (a int)) x",
        "MERGE INTO t USING json_table(j, '$' COLUMNS (a int)) x ON true WHEN MATCHED THEN DELETE",
        "MERGE INTO t USING LATERAL json_table(j, '$' COLUMNS (a int)) x ON true WHEN MATCHED THEN DELETE",
    ] {
        accepts(sql);
    }
}

/// The syntax errors of the JSON_TABLE rules, `PLAN` among them.
#[test]
fn syntax_errors_are_the_oracle_errors() {
    rejects_all(
        [
            "SELECT * FROM json_table(¦, '$' COLUMNS (a int))",
            "SELECT * FROM json_table(j¦)",
            "SELECT * FROM json_table(j, '$'¦)",
            "SELECT * FROM json_table(j, '$' COLUMNS ¦a int)",
            "SELECT * FROM json_table(j, '$' COLUMNS (¦))",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int,¦))",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)¦",
            "SELECT * FROM json_table(j, '$' COLUMNS (a¦",
            "SELECT * FROM json_table(j, '$' ¦PLAN (p) COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) ¦PLAN (p))",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) ¦PLAN DEFAULT (OUTER))",
            "SELECT * FROM json_table(j, '$' AS p COLUMNS (a int) ¦plan (p outer q))",
            "SELECT * FROM json_table(j, '$' as ¦select COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' ¦'a' COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' passing 1 ¦COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' passing 1 as ¦'x' COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' PASSING ¦)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) null on ¦empty)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) error on ¦empty error on error)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) error on error ¦error on error)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) error¦)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) error on¦)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) ¦with wrapper)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int) default 1 and ¦on error)",
            "SELECT * FROM json_table(j '$' ¦COLUMNS (a int))",
            "SELECT * FROM json_table(j AND¦, '$' COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' ¦NOT COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' IS ¦COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' operator ¦COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' ¦x COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' columns ¦columns (a int))",
            "SELECT * FROM json_table(j, '$' passing 1 and ¦as x COLUMNS (a int))",
            "SELECT * FROM json_table(j, '$' passing 1 as x ¦and COLUMNS (a int))",
            "SELECT * FROM json_table(j ¦format COLUMNS, '$' COLUMNS (a int))",
            "SELECT * FROM json_table(j format json ¦'$' COLUMNS (a int))",
        ]
        .map(String::from),
    );
}

/// The syntax errors of the column rules.
#[test]
fn column_errors_are_the_oracle_errors() {
    rejects_all(
        [
            "nested path ¦int",
            "nested path¦)",
            "nested path ¦1 COLUMNS (a int)",
            "nested path '$'¦)",
            "nested path '$' COLUMNS (¦)",
            "nested 'a' ¦'b' COLUMNS (a int)",
            "nested path '$' as ¦select COLUMNS (a int)",
            "nested ¦b'01' COLUMNS (a int)",
            "nested ¦x'01' COLUMNS (a int)",
            "nested path '$' COLUMNS ¦a int",
            "nested path '$' ¦PLAN COLUMNS (a int)",
            "a int exists error on ¦empty",
            "a int exists ¦with wrapper",
            "a int exists ¦keep quotes",
            "a int exists ¦format json",
            "a int format json ¦exists",
            "a ¦exists",
            "a ¦exists path '$'",
            "a int keep quotes ¦with wrapper",
            "a int path '$' ¦path '$'",
            "a int with wrapper ¦path '$'",
            "a int error on error ¦null on empty",
            "a int path ¦1",
            "a int path ¦N'x'",
            "a int path '$' ¦as n",
            "a for ordinality ¦path '$'",
            "¦for for ordinality",
            "¦select int",
            "a int ¦not null",
            "a int ¦collate \"C\"",
            "a int default 1¦",
            "a json path '$' ¦format json",
            "a int ¦format",
            "a int format json ¦json",
            "a int with ¦quotes",
            "a int keep¦",
            "a int default 1 and ¦on error",
            "a int default 1 ¦with wrapper",
            "a int null on empty null on ¦empty",
            "a ¦",
            "a int, ¦",
            "a int ¦a int",
        ]
        .map(|marked| {
            let (before, after) = marked.split_once(AT).unwrap_or((marked, ""));
            format!("SELECT * FROM json_table(j, '$' COLUMNS ({before}{AT}{after}))")
        }),
    );
}

/// Where JSON_TABLE is no FROM item, and what may not follow one.
#[test]
fn from_item_errors_are_the_oracle_errors() {
    rejects_all(
        [
            "SELECT * FROM ROWS FROM (json_table¦(j, '$' COLUMNS (a int)))",
            "SELECT * FROM ROWS FROM (f(), json_table¦(j, '$' COLUMNS (a int)))",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) ¦TABLESAMPLE system (1)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) ¦WITH ORDINALITY",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) AS x (a ¦int)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) AS ¦(a int)",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) AS ¦select",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) x ¦y",
            "SELECT * FROM json_table(j, '$' COLUMNS (a int)) left¦",
            "SELECT * FROM (json_table(j, '$' COLUMNS (a int))¦)",
            "SELECT * FROM LATERAL (¦json_table(j, '$' COLUMNS (a int)))",
            "SELECT * FROM LATERAL json_table¦",
            "SELECT * FROM t JOIN json_table(j, '$' COLUMNS (a int)) x¦",
        ]
        .map(String::from),
    );
}

/// The action's error: the path must be a string constant, at the path's
/// first token, raised when the whole JSON_TABLE is read (a syntax error
/// in it comes first, an error of an inner action too), before its alias.
#[test]
fn a_path_that_is_no_string_constant_is_the_oracle_error() {
    for marked in [
        "SELECT * FROM json_table(j, ¦1 COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦1 COLUMNS (a int)) x y",
        "SELECT * FROM json_table(j, ¦NULL COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦-1 COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦('$')[1] COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦text '$' COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦'$'::text COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦b'01' COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦x'01' COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦$1 COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦'$' || 'a' COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦N'$' COLUMNS (a int))",
        "SELECT * FROM json_table(j, ¦a AS p COLUMNS (a int) ERROR ON ERROR)",
        "SELECT * FROM LATERAL json_table(j, ¦1.5 COLUMNS (a int)) AS x (y)",
        "SELECT * FROM json_table(j, 1 COLUMNS (a int) ¦x y",
        "SELECT * FROM json_table(j, 1 COLUMNS (a int, ¦))",
    ] {
        let offset = marked.find(AT).expect("marker");
        let sql = marked.replacen(AT, "", 1);
        let message = match pg_query::parse(&sql) {
            Err(pg_query::Error::Parse(message)) => message,
            other => panic!("the oracle must reject {sql}: {other:?}"),
        };
        assert_eq!(
            pg_parser::parse(&sql).map(|_| ()),
            Err(Error::Syntax { message, offset }),
            "{marked}"
        );
    }
    // An inner action's error comes first: the encoding of a column's
    // FORMAT JSON, at byte 0 as parser/json.rs raises it.
    for sql in [
        "SELECT * FROM json_table(j, 1 COLUMNS (a int, b int format json encoding foo))",
        "SELECT * FROM json_table(j format json encoding foo, 1 COLUMNS (a int))",
        "SELECT * FROM json_table(j, '$' COLUMNS (a int format json encoding foo path 1))",
    ] {
        let message = match pg_query::parse(sql) {
            Err(pg_query::Error::Parse(message)) => message,
            other => panic!("the oracle must reject {sql}: {other:?}"),
        };
        assert_eq!(message, "unrecognized JSON encoding: foo", "{sql}");
        assert_eq!(
            pg_parser::parse(sql).map(|_| ()),
            Err(Error::Syntax { message, offset: 0 }),
            "{sql}"
        );
    }
}

/// The statement's JSON_TABLE (its first FROM item).
fn table_of(sql: &str) -> JsonTable {
    let tree = pg_parser::parse(sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    let stmt = tree.protobuf.stmts[0]
        .stmt
        .as_ref()
        .and_then(|s| s.node.as_ref());
    let Some(node::Node::SelectStmt(select)) = stmt else {
        panic!("{sql}: no SELECT");
    };
    match select.from_clause[0].node.as_ref() {
        Some(node::Node::JsonTable(table)) => (**table).clone(),
        other => panic!("{sql}: no JSON_TABLE: {other:?}"),
    }
}

/// Each column's name, or `nested[...]` with its own columns: the shape
/// of the column tree.
fn column_shape(columns: &[Node]) -> String {
    columns
        .iter()
        .map(|c| match c.node.as_ref() {
            Some(node::Node::JsonTableColumn(c))
                if c.coltype() == JsonTableColumnType::JtcNested =>
            {
                format!("nested[{}]", column_shape(&c.columns))
            }
            Some(node::Node::JsonTableColumn(c)) => c.name.clone(),
            other => panic!("no JsonTableColumn: {other:?}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Mutant 1 (NESTED columns attached to the parent): a NESTED column holds
/// its own columns, and the columns after it are its parent's.
#[test]
fn nested_columns_belong_to_their_nested_column() {
    let sql = json_table(
        "a int, NESTED PATH '$.b' COLUMNS (b int, NESTED '$.c' AS q COLUMNS (c int, d int), e int), f int",
    );
    accepts(&sql);
    let table = table_of(&sql);
    assert_eq!(
        column_shape(&table.columns),
        "a, nested[b, nested[c, d], e], f"
    );
}

/// The NESTED keyword at the `n`th NESTED column (1-based) of `sql`.
fn nth_nested(sql: &str, n: usize) -> usize {
    sql.match_indices("NESTED")
        .nth(n - 1)
        .map(|(i, _)| i)
        .unwrap_or_else(|| panic!("no NESTED {n} in {sql}"))
}

/// `n` NESTED columns in one another, around `a int`.
fn nested(n: usize) -> String {
    json_table(&format!(
        "{}a int{}",
        "NESTED PATH '$' COLUMNS (".repeat(n),
        ")".repeat(n)
    ))
}

/// Mutant 2 (the NESTED level's `enter()` removed): JSON_TABLE's `(` opens
/// one nesting level and each NESTED column one more, at its keyword, so
/// `max_depth - 1` NESTED columns parse and the next one is
/// RecursionLimit at its NESTED; without the level the error is the
/// height bound's, at another token.
#[test]
fn each_nested_column_opens_a_level() {
    for max_depth in [2, 3, 5, 8] {
        let opts = ParserOptions { max_depth };
        let fits = nested(max_depth - 1);
        assert!(
            parse_with_options(&fits, opts).is_ok(),
            "max_depth {max_depth}: {fits}: {:?}",
            parse_with_options(&fits, opts)
        );
        for n in [max_depth, max_depth + 1, 4 * max_depth] {
            let deep = nested(n);
            assert_eq!(
                parse_with_options(&deep, opts).map(|_| ()),
                Err(Error::RecursionLimit {
                    limit: max_depth,
                    offset: nth_nested(&deep, max_depth),
                }),
                "max_depth {max_depth}, {n} levels"
            );
        }
    }
    // The bound is the same with the default options: 255 NESTED columns
    // in JSON_TABLE's level parse, 256 do not.
    let max = ParserOptions::default().max_depth;
    accepts(&nested(3));
    assert!(pg_parser::parse(&nested(max - 1)).is_ok());
    assert_eq!(
        pg_parser::parse(&nested(max)).map(|_| ()),
        Err(Error::RecursionLimit {
            limit: max,
            offset: nth_nested(&nested(max), max),
        })
    );
}

/// The child side of the stack checker ([`stack::child_main`]) and of the
/// probe ([`probe_main`]): does nothing in a normal run.
#[test]
fn stack_child() {
    stack::child_main();
    probe_main();
}

const fn shape(
    name: &'static str,
    open: &'static str,
    close: &'static str,
    levels: usize,
) -> Shape {
    Shape {
        name,
        open,
        close,
        levels,
        flat: false,
    }
}

/// NESTED columns in one another (with and without PATH, with a path name
/// and a column before the inner one), one nesting level each.
const NESTED_FRAME: Frame = Frame {
    outer: "SELECT * FROM json_table(j, '$' COLUMNS ({}))",
    base: "a int",
};

const NESTED_SHAPES: [Shape; 3] = [
    shape("nested-path", "NESTED PATH '$' COLUMNS (", ")", 1),
    shape("nested", "NESTED '$' COLUMNS (", ")", 1),
    shape(
        "nested-as",
        "NESTED PATH '$.a' AS p COLUMNS (o FOR ORDINALITY, ",
        ", b int EXISTS)",
        1,
    ),
];

/// A subquery through each expression slot of JSON_TABLE: the context
/// item, a PASSING value, a column's `DEFAULT` and the table's `DEFAULT
/// ... ON ERROR`. A scalar subquery is two levels (parser/sublink.rs,
/// D-c) and JSON_TABLE's `(` one.
const SUBQUERY_FRAME: Frame = Frame {
    outer: "SELECT {}",
    base: "1",
};

const SUBQUERY_SHAPES: [Shape; 4] = [
    shape(
        "context",
        "(SELECT * FROM json_table(",
        ", '$' COLUMNS (a int)))",
        3,
    ),
    shape(
        "passing",
        "(SELECT * FROM json_table(j, '$' PASSING ",
        " AS x COLUMNS (a int)))",
        3,
    ),
    shape(
        "column-default",
        "(SELECT * FROM json_table(j, '$' COLUMNS (a int DEFAULT ",
        " ON EMPTY)))",
        3,
    ),
    shape(
        "on-error",
        "(SELECT * FROM json_table(j, '$' COLUMNS (a int) DEFAULT ",
        " ON ERROR))",
        3,
    ),
];

fn check(frame: &Frame, shapes: &[Shape]) {
    let report = stack::check_frame("stack_child", frame, shapes, &[]);
    assert!(report.failures.is_empty(), "{}", report.failures.join("\n"));
    println!("{}: {report:?}", stack::mix_name(shapes));
    let mixes = stack::mixes(shapes.len()).len();
    // Every mix is RecursionLimit at 10^5 repeats: none is flat.
    assert_eq!(report.limited[2], mixes, "{report:?}");
}

/// NESTED columns at `max_depth`, past it and at 10^5, each parsed and
/// dropped on a 256 KiB stack in a child process.
#[test]
fn nested_columns_on_a_small_stack() {
    for sql in [1, 2, 3].map(|n| stack::nest_sql(&NESTED_FRAME, &NESTED_SHAPES, n)) {
        accepts(&sql);
    }
    check(&NESTED_FRAME, &NESTED_SHAPES);
}

/// Subqueries through JSON_TABLE's expressions, the same way.
#[test]
fn subqueries_through_json_table_on_a_small_stack() {
    for shape in SUBQUERY_SHAPES {
        accepts(&stack::nest_sql(&SUBQUERY_FRAME, &[shape], 2));
    }
    check(&SUBQUERY_FRAME, &SUBQUERY_SHAPES);
}

/// The variable that makes [`probe_main`] read one case from its stdin.
const PROBE_CHILD: &str = "PG_PARSER_JSON_TABLE_PROBE";

/// The probe's child side: with [`PROBE_CHILD`] set, parse stdin on a
/// [`stack::SMALL_STACK`] thread with the depth bound lifted, drop the
/// tree there, and print `PROBE Ok` (a stack overflow kills the process).
fn probe_main() {
    if std::env::var_os(PROBE_CHILD).is_none() {
        return;
    }
    let mut sql = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut sql).expect("read the case");
    let outcome = std::thread::Builder::new()
        .stack_size(stack::SMALL_STACK)
        .spawn(move || {
            let opts = ParserOptions {
                max_depth: usize::MAX,
            };
            match parse_with_options(&sql, opts) {
                Ok(_) => "Ok".to_owned(),
                Err(e) => format!("{e:?}"),
            }
        })
        .expect("spawn the small-stack thread")
        .join()
        .expect("the small-stack thread panicked");
    println!("PROBE {outcome}");
}

/// Whether `sql` parses and drops in a probe child; `None` if the child
/// died (a stack overflow).
fn probe(sql: &str) -> Option<String> {
    use std::io::Write as _;
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "stack_child", "--nocapture", "--test-threads=1"])
        .env(PROBE_CHILD, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("run the probe child");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(sql.as_bytes())
        .expect("write the case");
    let out = child.wait_with_output().expect("wait for the child");
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        l.split_once("PROBE ")
            .map(|(_, outcome)| outcome.to_owned())
    })
}

/// The deepest nesting of each shape that parses and drops on a 256 KiB
/// debug stack with the depth bound lifted, bisected, one child process a
/// probe, and the bytes a repeat costs. A measurement, not a check: run it
/// with `cargo test -p pg-parser-oracle --test json_table deepest --
/// --ignored --nocapture`.
#[test]
#[ignore = "a measurement; prints the deepest nesting per shape"]
fn deepest_json_table_nesting_on_a_small_stack() {
    let cases = NESTED_SHAPES
        .iter()
        .map(|s| (NESTED_FRAME, *s))
        .chain(SUBQUERY_SHAPES.iter().map(|s| (SUBQUERY_FRAME, *s)));
    for (frame, shape) in cases {
        let (mut ok, mut dead) = (1, 16_384);
        while dead - ok > 1 {
            let mid = (ok + dead) / 2;
            match probe(&stack::nest_sql(&frame, &[shape], mid)).as_deref() {
                Some("Ok") => ok = mid,
                None => dead = mid,
                Some(other) => panic!("{} x{mid}: {other}", shape.name),
            }
        }
        println!(
            "DEEPEST {} {ok} repeats ({} bytes a repeat, {} a level)",
            shape.name,
            stack::SMALL_STACK / ok,
            stack::SMALL_STACK / ok / shape.levels
        );
    }
}
