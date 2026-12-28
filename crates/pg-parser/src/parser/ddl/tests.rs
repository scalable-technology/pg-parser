//! Unit tests of the shared DDL helpers on the oracle's trees.
//!
//! pg-parser cannot depend on pg_query, so each expected tree is written
//! by hand from `pg-parser-oracle dump-ast` of the whole statement named
//! in the test (a statement no family builds yet), and the helper runs on
//! that same statement text with the cursor past its leading keywords, so
//! every location is the oracle's. crates/pg-parser-oracle/tests/
//! ddl_foundation.rs compares the statements this foundation builds whole
//! (`SET`, `RESET`, `DISCARD`) with the oracle itself.

use super::super::{base_tokens, Parser};
use super::common::{CreateHead, NumericValue};
use crate::error::{Error, Result};
use crate::protobuf::{
    node, DefElem, DefElemAction, DropBehavior, Float, FunctionParameter, FunctionParameterMode,
    Integer, List, Node, ObjectWithArgs, RangeVar, RoleSpec, RoleSpecType, String as PgString,
    Token as PgToken, TypeName,
};

/// Run `f` on a parser over `sql` with the cursor `skip` tokens in, and
/// return its result and the text of the token at the cursor after it
/// (`None` at the end of input).
fn run<T>(
    sql: &str,
    skip: usize,
    f: impl FnOnce(&mut Parser<'_>) -> Result<T>,
) -> (Result<T>, Option<String>) {
    let base = base_tokens(sql).expect("the test SQL lexes");
    let mut parser = Parser {
        sql,
        tokens: &base.tokens,
        unicode: &base.unicode,
        pos: skip,
        depth: 0,
        max_depth: 256,
        height: 0,
        subquery: None,
        c_expr_at: None,
        json_query: None,
        insert_source: None,
        query_with_suffix: None,
        assignment_copies: 0,
        last_operand: (usize::MAX, usize::MAX),
        last_cast: usize::MAX,
        windowless: None,
    };
    let result = f(&mut parser);
    let rest = parser.peek().map(|t| t.text(sql).to_owned());
    (result, rest)
}

/// [`run`] that must succeed and read to the end of input.
fn whole<T: std::fmt::Debug>(
    sql: &str,
    skip: usize,
    f: impl FnOnce(&mut Parser<'_>) -> Result<T>,
) -> T {
    let (result, rest) = run(sql, skip, f);
    assert_eq!(rest, None, "{sql:?}: the helper must read to the end");
    result.unwrap_or_else(|e| panic!("{sql:?}: {e}"))
}

/// [`run`] that must be a syntax error at byte `offset`.
fn syntax_at<T: std::fmt::Debug>(
    sql: &str,
    skip: usize,
    offset: usize,
    f: impl FnOnce(&mut Parser<'_>) -> Result<T>,
) {
    let (result, _) = run(sql, skip, f);
    assert!(
        matches!(&result, Err(Error::Syntax { offset: o, .. }) if *o == offset),
        "{sql:?}: must be Syntax at {offset}: {result:?}"
    );
}

fn s(sval: &str) -> Node {
    Node {
        node: Some(node::Node::String(PgString { sval: sval.into() })),
    }
}

fn strings(names: &[&str]) -> Vec<Node> {
    names.iter().map(|n| s(n)).collect()
}

fn list(items: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::List(List { items })),
    }
}

fn int_node(ival: i32) -> Node {
    Node {
        node: Some(node::Node::Integer(Integer { ival })),
    }
}

fn float_node(fval: &str) -> Node {
    Node {
        node: Some(node::Node::Float(Float { fval: fval.into() })),
    }
}

fn range_var(cat: &str, schema: &str, rel: &str, inh: bool, location: i32) -> Node {
    Node {
        node: Some(node::Node::RangeVar(RangeVar {
            catalogname: cat.into(),
            schemaname: schema.into(),
            relname: rel.into(),
            inh,
            relpersistence: "p".into(),
            alias: None,
            location,
        })),
    }
}

fn type_name(names: &[&str], location: i32) -> TypeName {
    TypeName {
        names: strings(names),
        typemod: -1,
        location,
        ..TypeName::default()
    }
}

fn int4(location: i32) -> TypeName {
    type_name(&["pg_catalog", "int4"], location)
}

fn tn(type_name: TypeName) -> Node {
    Node {
        node: Some(node::Node::TypeName(type_name)),
    }
}

fn def(ns: &str, name: &str, arg: Option<Node>, location: i32) -> Node {
    Node {
        node: Some(node::Node::DefElem(Box::new(DefElem {
            defnamespace: ns.into(),
            defname: name.into(),
            arg: arg.map(Box::new),
            defaction: DefElemAction::DefelemUnspec.into(),
            location,
        }))),
    }
}

fn role(roletype: RoleSpecType, name: &str, location: i32) -> Node {
    Node {
        node: Some(node::Node::RoleSpec(RoleSpec {
            roletype: roletype.into(),
            rolename: name.into(),
            location,
        })),
    }
}

fn param(name: &str, arg_type: TypeName, mode: FunctionParameterMode) -> Node {
    Node {
        node: Some(node::Node::FunctionParameter(Box::new(FunctionParameter {
            name: name.into(),
            arg_type: Some(arg_type),
            mode: mode.into(),
            defexpr: None,
        }))),
    }
}

fn owa(names: &[&str], objargs: Vec<TypeName>, objfuncargs: Vec<Node>) -> Node {
    Node {
        node: Some(node::Node::ObjectWithArgs(ObjectWithArgs {
            objname: strings(names),
            objargs: objargs.into_iter().map(tn).collect(),
            objfuncargs,
            args_unspecified: false,
        })),
    }
}

fn owa_unspecified(names: &[&str]) -> Node {
    Node {
        node: Some(node::Node::ObjectWithArgs(ObjectWithArgs {
            objname: strings(names),
            args_unspecified: true,
            ..ObjectWithArgs::default()
        })),
    }
}

// ---- RangeVar ----------------------------------------------------------

/// `relation_expr_list`, from `TRUNCATE` (the oracle's TruncateStmt).
#[test]
fn relation_exprs_match_the_oracle_dump() {
    let sql = "TRUNCATE a, b.c, d.e.f, ONLY g, ONLY (h), i *, j.k *, ONLY (l.m)";
    assert_eq!(
        whole(sql, 1, |p| p.parse_relation_expr_list()),
        vec![
            range_var("", "", "a", true, 9),
            range_var("", "b", "c", true, 12),
            range_var("d", "e", "f", true, 17),
            range_var("", "", "g", false, 29),
            range_var("", "", "h", false, 38),
            range_var("", "", "i", true, 42),
            range_var("", "j", "k", true, 47),
            range_var("", "l", "m", false, 60),
        ]
    );
    assert_eq!(
        whole("TRUNCATE a.select", 1, |p| p.parse_relation_expr_list()),
        vec![range_var("", "a", "select", true, 9)]
    );
    assert_eq!(
        whole("TRUNCATE \"A\".\"B\"", 1, |p| p.parse_qualified_name_list()),
        vec![range_var("", "A", "B", true, 9)]
    );
    // `ONLY a *`: the oracle rejects at `*`, which is left for the caller.
    let (result, rest) = run("TRUNCATE ONLY a *", 1, |p| p.parse_relation_expr());
    assert!(result.is_ok());
    assert_eq!(rest.as_deref(), Some("*"));
}

/// `qualified_name` rejections: too many names (the action's error at the
/// first name), `.*`, a subscript, a reserved first name, `.` then no name.
#[test]
fn qualified_name_errors_match_the_oracle() {
    let (result, _) = run("TRUNCATE a.b.c.d", 1, |p| p.parse_qualified_name());
    assert_eq!(
        result,
        Err(Error::Syntax {
            message: "improper qualified name (too many dotted names): a.b.c.d".into(),
            offset: 9,
        })
    );
    syntax_at("TRUNCATE a[1]", 1, 10, |p| p.parse_qualified_name());
    syntax_at("TRUNCATE a.*", 1, 11, |p| p.parse_qualified_name());
    syntax_at("TRUNCATE select.a", 1, 9, |p| p.parse_qualified_name());
    syntax_at("TRUNCATE a.", 1, 11, |p| p.parse_qualified_name());
    syntax_at("TRUNCATE ONLY (a, b)", 1, 16, |p| p.parse_relation_expr());
}

/// `any_name_list` (DropStmt objects, the oracle's `DROP TABLE a, b.c` and
/// `DROP TABLE a.b.c.d`: no length check) and `name_list`.
#[test]
fn any_names_match_the_oracle_dump() {
    assert_eq!(
        whole("DROP TABLE a, b.c", 2, |p| p.parse_any_name_list()),
        vec![list(strings(&["a"])), list(strings(&["b", "c"]))]
    );
    assert_eq!(
        whole("DROP TABLE a.b.c.d", 2, |p| p.parse_any_name_list()),
        vec![list(strings(&["a", "b", "c", "d"]))]
    );
    assert_eq!(
        whole("x a, \"B\", int", 1, |p| p.parse_name_list()),
        strings(&["a", "B", "int"])
    );
    syntax_at("DROP TABLE select", 2, 11, |p| p.parse_any_name_list());
}

// ---- RoleSpec ----------------------------------------------------------

/// `role_list`, from the oracle's GrantRoleStmt: every `roletype`, and
/// `public` by value (`"public"` too), `"PUBLIC"` a plain role.
#[test]
fn role_specs_match_the_oracle_dump() {
    use RoleSpecType::*;
    let sql = "GRANT a TO public, \"public\", PUBLIC, \"PUBLIC\", current_user, current_role, session_user, \"current_user\", x, \"Ab\", int, trim, authorization";
    assert_eq!(
        whole(sql, 3, |p| p.parse_role_list()),
        vec![
            role(RolespecPublic, "", 11),
            role(RolespecPublic, "", 19),
            role(RolespecPublic, "", 29),
            role(RolespecCstring, "PUBLIC", 37),
            role(RolespecCurrentUser, "", 47),
            role(RolespecCurrentRole, "", 61),
            role(RolespecSessionUser, "", 75),
            role(RolespecCstring, "current_user", 89),
            role(RolespecCstring, "x", 105),
            role(RolespecCstring, "Ab", 108),
            role(RolespecCstring, "int", 114),
            role(RolespecCstring, "trim", 119),
            role(RolespecCstring, "authorization", 125),
        ]
    );
    assert_eq!(
        whole("GRANT a TO \"NONE\"", 3, |p| p.parse_role_list()),
        vec![role(RolespecCstring, "NONE", 11)]
    );
}

/// `none` in any spelling but `"NONE"` is RoleSpec's error; reserved
/// words are syntax errors; `RoleId` rejects every special role.
#[test]
fn role_spec_errors_match_the_oracle() {
    for sql in ["GRANT a TO none", "GRANT a TO \"none\"", "GRANT a TO NONE"] {
        let (result, _) = run(sql, 3, |p| p.parse_role_spec());
        assert_eq!(
            result,
            Err(Error::Syntax {
                message: "role name \"none\" is reserved".into(),
                offset: 11,
            }),
            "{sql:?}"
        );
    }
    for sql in [
        "GRANT a TO select",
        "GRANT a TO user",
        "GRANT a TO current_catalog",
        "GRANT a TO 'x'",
    ] {
        syntax_at(sql, 3, 11, |p| p.parse_role_spec());
    }
    for (sql, message) in [
        ("CREATE ROLE public", "role name \"public\" is reserved"),
        ("CREATE ROLE \"public\"", "role name \"public\" is reserved"),
        (
            "CREATE ROLE current_user",
            "CURRENT_USER cannot be used as a role name here",
        ),
        (
            "CREATE ROLE current_role",
            "CURRENT_ROLE cannot be used as a role name here",
        ),
        (
            "CREATE ROLE session_user",
            "SESSION_USER cannot be used as a role name here",
        ),
        ("CREATE ROLE none", "role name \"none\" is reserved"),
    ] {
        let (result, _) = run(sql, 2, |p| p.parse_role_id());
        assert_eq!(
            result,
            Err(Error::Syntax {
                message: message.into(),
                offset: 12,
            }),
            "{sql:?}"
        );
    }
    assert_eq!(
        whole("CREATE ROLE \"Public\"", 2, |p| p.parse_role_id()),
        "Public"
    );
}

// ---- constants ---------------------------------------------------------

/// `NumericOnly` values and locations as the oracle prints them in
/// `SET a TO ...` (`A_Const` at the sign) and in reloptions (`Integer`,
/// `Float`).
#[test]
fn numeric_only_matches_the_oracle_dump() {
    for (sql, value, location) in [
        ("x -1", NumericValue::Integer(-1), 2),
        ("x + 1", NumericValue::Integer(1), 2),
        ("x -1.5", NumericValue::Float("-1.5".into()), 2),
        ("x +1.5", NumericValue::Float("1.5".into()), 2),
        (
            "x -2147483648",
            NumericValue::Float("-2147483648".into()),
            2,
        ),
        ("x 2147483648", NumericValue::Float("2147483648".into()), 2),
        ("x -0x10", NumericValue::Integer(-16), 2),
        ("x 1_000", NumericValue::Integer(1000), 2),
        ("x -.5e-3", NumericValue::Float("-.5e-3".into()), 2),
    ] {
        assert_eq!(
            whole(sql, 1, |p| p.parse_numeric_only()),
            (value, location),
            "{sql:?}"
        );
    }
    assert_eq!(
        whole("x 1, -2, 3.5", 1, |p| p.parse_numeric_only_list()),
        vec![int_node(1), int_node(-2), float_node("3.5")]
    );
    syntax_at("x -x", 1, 3, |p| p.parse_numeric_only());
    syntax_at("x - -1", 1, 4, |p| p.parse_numeric_only());
    syntax_at("x 'a'", 1, 2, |p| p.parse_numeric_only());
}

/// `Iconst`, `SignedIconst`, `Sconst`.
#[test]
fn iconst_sconst_values() {
    assert_eq!(whole("x 42", 1, |p| p.parse_iconst_value()), (42, 2));
    assert_eq!(whole("x - 42", 1, |p| p.parse_signed_iconst()), (-42, 2));
    assert_eq!(whole("x +7", 1, |p| p.parse_signed_iconst()), (7, 2));
    syntax_at("x 2147483648", 1, 2, |p| p.parse_iconst_value());
    syntax_at("x -1.5", 1, 3, |p| p.parse_signed_iconst());
    syntax_at("x '1'", 1, 2, |p| p.parse_iconst_value());
    assert_eq!(
        whole("x E'a\\n'", 1, |p| p.parse_sconst()),
        ("a\n".to_owned(), 2)
    );
    assert_eq!(
        whole("x U&'!0041' UESCAPE '!'", 1, |p| p.parse_sconst()),
        ("A".to_owned(), 2)
    );
    assert_eq!(
        whole("x $q$y$q$", 1, |p| p.parse_sconst()),
        ("y".to_owned(), 2)
    );
    syntax_at("x a", 1, 2, |p| p.parse_sconst());
}

// ---- DefElem lists -----------------------------------------------------

/// `reloptions` and every `def_arg` class, from the oracle's
/// `ALTER TABLE a SET (...)` (AT_SetRelOptions).
#[test]
fn reloptions_match_the_oracle_dump() {
    let sql = "ALTER TABLE a SET (fillfactor=10, autovacuum_enabled, toast.x = 'y', ns.k, a = 1.5, b = -1, c = int, d = select, e = +, f = none, g = OPERATOR(pg_catalog.+), h = timestamp with time zone, i = a.b)";
    assert_eq!(
        whole(sql, 4, |p| p.parse_reloptions()),
        vec![
            def("", "fillfactor", Some(int_node(10)), 19),
            def("", "autovacuum_enabled", None, 34),
            def("toast", "x", Some(s("y")), 54),
            def("ns", "k", None, 69),
            def("", "a", Some(float_node("1.5")), 75),
            def("", "b", Some(int_node(-1)), 84),
            def("", "c", Some(tn(int4(96))), 92),
            def("", "d", Some(s("select")), 101),
            def("", "e", Some(list(strings(&["+"]))), 113),
            def("", "f", Some(s("none")), 120),
            def("", "g", Some(list(strings(&["pg_catalog", "+"]))), 130),
            def(
                "",
                "h",
                Some(tn(type_name(&["pg_catalog", "timestamptz"], 162))),
                158
            ),
            def("", "i", Some(tn(type_name(&["a", "b"], 192))), 188),
        ]
    );
    let mut int_array = int4(23);
    int_array.array_bounds = vec![int_node(-1)];
    let mut setof_int = int4(40);
    setof_int.setof = true;
    let mut setof_pct = type_name(&["a", "b"], 77);
    setof_pct.setof = true;
    setof_pct.pct_type = true;
    let sql = "ALTER TABLE a SET (m = int[], n = setof int, o = double precision, p = setof a.b%type, q = - 1.5, r = + 2, s = OPERATOR(a.b.+), t = ~~)";
    assert_eq!(
        whole(sql, 4, |p| p.parse_reloptions()),
        vec![
            def("", "m", Some(tn(int_array)), 19),
            def("", "n", Some(tn(setof_int)), 30),
            def(
                "",
                "o",
                Some(tn(type_name(&["pg_catalog", "float8"], 49))),
                45
            ),
            def("", "p", Some(tn(setof_pct)), 67),
            def("", "q", Some(float_node("-1.5")), 87),
            def("", "r", Some(int_node(2)), 98),
            def("", "s", Some(list(strings(&["a", "b", "+"]))), 107),
            def("", "t", Some(list(strings(&["~~"]))), 128),
        ]
    );
    let mut varchar = type_name(&["pg_catalog", "varchar"], 23);
    varchar.typmods = vec![Node {
        node: Some(node::Node::AConst(crate::protobuf::AConst {
            isnull: false,
            location: 31,
            val: Some(crate::protobuf::a_const::Val::Ival(Integer { ival: 3 })),
        })),
    }];
    assert_eq!(
        whole("ALTER TABLE a SET (a = varchar(3))", 4, |p| p
            .parse_reloptions()),
        vec![def("", "a", Some(tn(varchar)), 19)]
    );
    let mut pct = type_name(&["a", "b"], 23);
    pct.pct_type = true;
    assert_eq!(
        whole("ALTER TABLE a SET (a = a.b%type)", 4, |p| p
            .parse_reloptions()),
        vec![def("", "a", Some(tn(pct)), 19)]
    );
    let mut int_array = int4(42);
    int_array.array_bounds = vec![int_node(-1)];
    assert_eq!(
        whole(
            "ALTER TABLE a SET (k = true, l = off, m = int[], n = !=)",
            4,
            |p| p.parse_reloptions()
        ),
        vec![
            def("", "k", Some(s("true")), 19),
            def("", "l", Some(tn(type_name(&["off"], 33))), 29),
            def("", "m", Some(tn(int_array)), 38),
            def("", "n", Some(list(strings(&["<>"]))), 49),
        ]
    );
    assert_eq!(
        whole(
            "ALTER TABLE a SET (select = 1, from.to = 2, a = null)",
            4,
            |p| p.parse_reloptions()
        ),
        vec![
            def("", "select", Some(int_node(1)), 19),
            def("from", "to", Some(int_node(2)), 31),
            def("", "a", Some(s("null")), 44),
        ]
    );
}

/// Reloption inputs the oracle rejects, each at the token it names.
#[test]
fn reloption_errors_match_the_oracle() {
    for (sql, offset) in [
        ("ALTER TABLE a SET ()", 19),
        ("ALTER TABLE a SET (a.b.c = 1)", 22),
        ("ALTER TABLE a SET (a = $1)", 23),
        ("ALTER TABLE a SET (a = b'1')", 23),
        ("ALTER TABLE a SET (a = -x)", 24),
        ("ALTER TABLE a SET (a = 'a' 'b')", 27),
        ("ALTER TABLE a SET (a = 1 2)", 25),
        ("ALTER TABLE a SET (a = a%type)", 24),
        ("ALTER TABLE a SET (a = OPERATOR(+) 1)", 35),
        ("ALTER TABLE a SET (a = 1", 24),
    ] {
        syntax_at(sql, 4, offset, |p| p.parse_reloptions());
    }
}

/// `definition`, from the oracle's DefineStmt (`CREATE TYPE t (...)`); a
/// namespace is reloptions' only (the oracle rejects `a.b = 1` here at the
/// `.`); `opt_reloptions` reads only `WITH (`.
#[test]
fn definition_matches_the_oracle_dump() {
    let sql = "CREATE TYPE t (input = f, output = g, internallength = 16, passedbyvalue)";
    assert_eq!(
        whole(sql, 3, |p| p.parse_definition()),
        vec![
            def("", "input", Some(tn(type_name(&["f"], 23))), 15),
            def("", "output", Some(tn(type_name(&["g"], 35))), 26),
            def("", "internallength", Some(int_node(16)), 38),
            def("", "passedbyvalue", None, 59),
        ]
    );
    syntax_at("CREATE TYPE t (a.b = 1)", 3, 16, |p| p.parse_definition());
    assert_eq!(
        whole("x WITH (a)", 1, |p| p.parse_opt_reloptions()),
        vec![def("", "a", None, 8)]
    );
    let (result, rest) = run("x WITH a", 1, |p| p.parse_opt_reloptions());
    assert_eq!(result, Ok(Vec::new()));
    assert_eq!(rest.as_deref(), Some("WITH"));
}

// ---- function signatures -----------------------------------------------

/// `function_with_argtypes_list`, from the oracle's DropStmt
/// (`DROP FUNCTION ...`): every `arg_class`, names, `objargs` without the
/// `OUT` parameters.
#[test]
fn function_signatures_match_the_oracle_dump() {
    use FunctionParameterMode::*;
    let sql = "DROP FUNCTION g(), h(int, out text, inout a, in b int, variadic int[], c in int, d out int, in out int, e inout text)";
    let mut int_array = int4(64);
    int_array.array_bounds = vec![int_node(-1)];
    assert_eq!(
        whole(sql, 2, |p| p.parse_function_with_argtypes_list()),
        vec![
            owa(&["g"], vec![], vec![]),
            owa(
                &["h"],
                vec![
                    int4(21),
                    type_name(&["a"], 42),
                    int4(50),
                    int_array.clone(),
                    int4(76),
                    int4(99),
                    type_name(&["text"], 112),
                ],
                vec![
                    param("", int4(21), FuncParamDefault),
                    param("", type_name(&["text"], 30), FuncParamOut),
                    param("", type_name(&["a"], 42), FuncParamInout),
                    param("b", int4(50), FuncParamIn),
                    param("", int_array, FuncParamVariadic),
                    param("c", int4(76), FuncParamIn),
                    param("d", int4(87), FuncParamOut),
                    param("", int4(99), FuncParamInout),
                    param("e", type_name(&["text"], 112), FuncParamInout),
                ],
            ),
        ]
    );
    let sql = "DROP FUNCTION a.b.c(int), \"F\"(double precision), f(a), f(a b), f(a.b), f(in a.b)";
    assert_eq!(
        whole(sql, 2, |p| p.parse_function_with_argtypes_list()),
        vec![
            owa(
                &["a", "b", "c"],
                vec![int4(20)],
                vec![param("", int4(20), FuncParamDefault)]
            ),
            owa(
                &["F"],
                vec![type_name(&["pg_catalog", "float8"], 30)],
                vec![param(
                    "",
                    type_name(&["pg_catalog", "float8"], 30),
                    FuncParamDefault
                )]
            ),
            owa(
                &["f"],
                vec![type_name(&["a"], 51)],
                vec![param("", type_name(&["a"], 51), FuncParamDefault)]
            ),
            owa(
                &["f"],
                vec![type_name(&["b"], 59)],
                vec![param("a", type_name(&["b"], 59), FuncParamDefault)]
            ),
            owa(
                &["f"],
                vec![type_name(&["a", "b"], 65)],
                vec![param("", type_name(&["a", "b"], 65), FuncParamDefault)]
            ),
            owa(
                &["f"],
                vec![type_name(&["a", "b"], 76)],
                vec![param("", type_name(&["a", "b"], 76), FuncParamIn)]
            ),
        ]
    );
    let mut pct = type_name(&["a", "b"], 16);
    pct.pct_type = true;
    let mut setof_pct = type_name(&["a", "b"], 35);
    setof_pct.pct_type = true;
    setof_pct.setof = true;
    let mut named_setof_pct = type_name(&["a", "b"], 56);
    named_setof_pct.pct_type = true;
    named_setof_pct.setof = true;
    let mut out_pct = type_name(&["a", "b"], 73);
    out_pct.pct_type = true;
    let sql = "DROP FUNCTION f(a.b%type), f(setof a.b%type), f(x setof a.b%type), f(out a.b%type)";
    assert_eq!(
        whole(sql, 2, |p| p.parse_function_with_argtypes_list()),
        vec![
            owa(
                &["f"],
                vec![pct.clone()],
                vec![param("", pct, FuncParamDefault)]
            ),
            owa(
                &["f"],
                vec![setof_pct.clone()],
                vec![param("", setof_pct, FuncParamDefault)]
            ),
            owa(
                &["f"],
                vec![named_setof_pct.clone()],
                vec![param("x", named_setof_pct, FuncParamDefault)]
            ),
            owa(&["f"], vec![], vec![param("", out_pct, FuncParamOut)]),
        ]
    );
    for (sql, expected) in [
        (
            "DROP FUNCTION f(a in out int)",
            owa(
                &["f"],
                vec![int4(25)],
                vec![param("a", int4(25), FuncParamInout)],
            ),
        ),
        (
            "DROP FUNCTION f(variadic a int)",
            owa(
                &["f"],
                vec![int4(27)],
                vec![param("a", int4(27), FuncParamVariadic)],
            ),
        ),
        (
            "DROP FUNCTION f(a variadic int)",
            owa(
                &["f"],
                vec![int4(27)],
                vec![param("a", int4(27), FuncParamVariadic)],
            ),
        ),
        (
            "DROP FUNCTION f(double int)",
            owa(
                &["f"],
                vec![int4(23)],
                vec![param("double", int4(23), FuncParamDefault)],
            ),
        ),
        (
            "DROP FUNCTION f(authorization int)",
            owa(
                &["f"],
                vec![int4(30)],
                vec![param("authorization", int4(30), FuncParamDefault)],
            ),
        ),
        (
            "DROP FUNCTION left(int)",
            owa(
                &["left"],
                vec![int4(19)],
                vec![param("", int4(19), FuncParamDefault)],
            ),
        ),
        (
            "DROP FUNCTION int.x(int)",
            owa(
                &["int", "x"],
                vec![int4(20)],
                vec![param("", int4(20), FuncParamDefault)],
            ),
        ),
        (
            "DROP FUNCTION f(json)",
            owa(
                &["f"],
                vec![type_name(&["pg_catalog", "json"], 16)],
                vec![param(
                    "",
                    type_name(&["pg_catalog", "json"], 16),
                    FuncParamDefault,
                )],
            ),
        ),
        (
            "DROP FUNCTION authorization",
            owa_unspecified(&["authorization"]),
        ),
        ("DROP FUNCTION int", owa_unspecified(&["int"])),
        ("DROP FUNCTION left", owa_unspecified(&["left"])),
        ("DROP FUNCTION a.b", owa_unspecified(&["a", "b"])),
    ] {
        assert_eq!(
            whole(sql, 2, |p| p.parse_function_with_argtypes_list()),
            vec![expected],
            "{sql:?}"
        );
    }
}

/// Function signatures the oracle rejects, each at the token it names.
#[test]
fn function_signature_errors_match_the_oracle() {
    for (sql, offset) in [
        ("DROP FUNCTION f(a%type)", 17),
        ("DROP FUNCTION f(a int = 1)", 22),
        ("DROP FUNCTION f(a int default 1)", 22),
        ("DROP FUNCTION f(*)", 16),
        ("DROP FUNCTION f(out)", 19),
        ("DROP FUNCTION f(in)", 18),
        ("DROP FUNCTION f(a in)", 20),
        ("DROP FUNCTION f(inout)", 21),
        ("DROP FUNCTION f(in in int)", 19),
        ("DROP FUNCTION f(int int)", 20),
        ("DROP FUNCTION f(double precision precision)", 33),
        ("DROP FUNCTION f(a, )", 19),
        ("DROP FUNCTION f(,)", 16),
        ("DROP FUNCTION f(table)", 16),
        ("DROP FUNCTION f(a.b c)", 20),
        ("DROP FUNCTION int(int)", 17),
        ("DROP FUNCTION coalesce(int)", 22),
        ("DROP FUNCTION left.x", 18),
        ("DROP FUNCTION f[1]", 15),
        ("DROP FUNCTION f.*", 16),
        ("DROP FUNCTION select", 14),
    ] {
        syntax_at(sql, 2, offset, |p| p.parse_function_with_argtypes_list());
    }
}

/// `func_args_with_defaults`, from the oracle's CreateFunctionStmt: `=`
/// and `DEFAULT` set `defexpr`; after the expression only `,` or `)`.
#[test]
fn func_args_with_defaults_match_the_oracle_dump() {
    use crate::protobuf::{a_const, AConst};
    let aconst = |val, location| {
        Some(Box::new(Node {
            node: Some(node::Node::AConst(AConst {
                isnull: false,
                location,
                val: Some(val),
            })),
        }))
    };
    let sql = "CREATE FUNCTION f(a int = 1, b text DEFAULT 'x', c int)";
    let with_default = |name: &str, arg_type, defexpr| Node {
        node: Some(node::Node::FunctionParameter(Box::new(FunctionParameter {
            name: name.into(),
            arg_type: Some(arg_type),
            mode: FunctionParameterMode::FuncParamDefault.into(),
            defexpr,
        }))),
    };
    assert_eq!(
        whole(sql, 3, |p| p.parse_func_args_with_defaults()),
        vec![
            with_default(
                "a",
                int4(20),
                aconst(a_const::Val::Ival(Integer { ival: 1 }), 26)
            ),
            with_default(
                "b",
                type_name(&["text"], 31),
                aconst(a_const::Val::Sval(PgString { sval: "x".into() }), 44)
            ),
            with_default("c", int4(51), None),
        ]
    );
    assert_eq!(
        whole("CREATE FUNCTION f()", 3, |p| p
            .parse_func_args_with_defaults()),
        vec![]
    );
    syntax_at("CREATE FUNCTION f(a int = 1 2)", 3, 28, |p| {
        p.parse_func_args_with_defaults()
    });
    // `b and` before `,`: parse_expr leaves the AND (a target's label
    // rule); in DDL it is the oracle's syntax error.
    syntax_at("CREATE FUNCTION f(a int = b and, c int)", 3, 28, |p| {
        p.parse_func_args_with_defaults()
    });
    syntax_at("CREATE FUNCTION f(a int =)", 3, 25, |p| {
        p.parse_func_args_with_defaults()
    });
}

// ---- heads and small clauses ---------------------------------------------

/// `CREATE [OR REPLACE] [OptTemp]`: what the head holds, and the cursor
/// at the object keyword after [`Parser::read_create_head`].
#[test]
fn create_heads_read_or_replace_and_opt_temp() {
    use PgToken as T;
    for (sql, or_replace, persistence, object, next, rest) in [
        ("CREATE TABLE t", false, None, Some(T::Table), None, "TABLE"),
        (
            "CREATE OR REPLACE FUNCTION f",
            true,
            None,
            Some(T::Function),
            None,
            "FUNCTION",
        ),
        (
            "CREATE TEMP TABLE t",
            false,
            Some("t"),
            Some(T::Table),
            None,
            "TABLE",
        ),
        (
            "CREATE LOCAL TEMPORARY TABLE t",
            false,
            Some("t"),
            Some(T::Table),
            None,
            "TABLE",
        ),
        (
            "CREATE GLOBAL TEMP SEQUENCE s",
            false,
            Some("t"),
            Some(T::Sequence),
            None,
            "SEQUENCE",
        ),
        (
            "CREATE UNLOGGED TABLE t",
            false,
            Some("u"),
            Some(T::Table),
            None,
            "TABLE",
        ),
        (
            "CREATE OR REPLACE TEMP VIEW v",
            true,
            Some("t"),
            Some(T::View),
            None,
            "VIEW",
        ),
        (
            "CREATE FOREIGN TABLE t",
            false,
            None,
            Some(T::Foreign),
            Some(T::Table),
            "FOREIGN",
        ),
        ("CREATE OR x", false, None, Some(T::Or), None, "OR"),
        ("CREATE LOCAL x", false, None, Some(T::Local), None, "LOCAL"),
    ] {
        let (head, at) = run(sql, 0, |p| Ok(p.read_create_head()));
        let head: CreateHead = head.expect("a head");
        assert_eq!(
            (head.or_replace, head.persistence, head.object, head.next),
            (or_replace, persistence, object, next),
            "{sql:?}"
        );
        assert_eq!(at.as_deref(), Some(rest), "{sql:?}");
    }
}

#[test]
fn optional_clauses() {
    assert_eq!(
        whole("x CASCADE", 1, |p| Ok(p.parse_opt_drop_behavior())),
        DropBehavior::DropCascade
    );
    assert_eq!(
        whole("x RESTRICT", 1, |p| Ok(p.parse_opt_drop_behavior())),
        DropBehavior::DropRestrict
    );
    assert_eq!(
        whole("x", 1, |p| Ok(p.parse_opt_drop_behavior())),
        DropBehavior::DropRestrict
    );
    // The oracle: `DROP TABLE IF EXISTS if` and `DROP TABLE if`.
    assert!(whole("DROP TABLE IF EXISTS", 2, |p| Ok(
        p.parse_opt_if_exists()
    )));
    let (exists, rest) = run("DROP TABLE if", 2, |p| Ok(p.parse_opt_if_exists()));
    assert_eq!((exists, rest.as_deref()), (Ok(false), Some("if")));
    // `CREATE TABLE IF NOT EXISTS t ()`, `CREATE TABLE if ()`, and the
    // oracle's error in `CREATE TABLE if not t ()` at `t`.
    assert!(whole("CREATE TABLE IF NOT EXISTS", 2, |p| p
        .parse_opt_if_not_exists()));
    let (exists, rest) = run("CREATE TABLE if ()", 2, |p| p.parse_opt_if_not_exists());
    assert_eq!((exists, rest.as_deref()), (Ok(false), Some("if")));
    syntax_at("CREATE TABLE if not t ()", 2, 20, |p| {
        p.parse_opt_if_not_exists()
    });
    assert!(whole("x WITH", 1, |p| Ok(p.parse_opt_with())));
    assert!(!whole("x", 1, |p| Ok(p.parse_opt_with())));
}

/// `'(' a_expr ')'` and the follow rule of [`Parser::expr_follow_error`].
#[test]
fn paren_a_expr_and_its_follow_errors() {
    let (result, rest) = run("CHECK (1) x", 1, |p| p.parse_paren_a_expr());
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(rest.as_deref(), Some("x"));
    syntax_at("CHECK (1 2)", 1, 9, |p| p.parse_paren_a_expr());
    syntax_at("CHECK (a and, b)", 1, 9, |p| p.parse_paren_a_expr());
    // No rule takes a `,` after the expression (the oracle: `CHECK (a,
    // b)`, `CREATE POLICY p ON t USING (a, b)`, `WHEN (x, y)`).
    syntax_at("CHECK (a, b)", 1, 8, |p| p.parse_paren_a_expr());
    syntax_at("CHECK (a", 1, 8, |p| p.parse_paren_a_expr());
    syntax_at("CHECK 1", 1, 6, |p| p.parse_paren_a_expr());
    let (result, _) = run("CHECK (a b)", 1, |p| p.parse_paren_a_expr());
    assert!(matches!(
        result,
        Err(Error::Syntax { .. } | Error::Unsupported { .. })
    ));
}

// ---- depth on a small stack ------------------------------------------------

/// The stack the depth tests run on (parser/mod.rs's rule): 256 KiB.
const SMALL_STACK: usize = 256 * 1024;

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(f)
        .expect("spawn small-stack thread")
        .join()
        .expect("small-stack thread panicked")
}

/// A deeply nested expression in a DDL context (a function argument's
/// `DEFAULT`, a type modifier, a reloption's type) fails closed: Ok at
/// `max_depth`, RecursionLimit past it, never a stack overflow, on a
/// 256 KiB thread in a debug build. A function argument's type charges
/// [`ARG_TYPE_LEVELS`] (parser/ddl/signature.rs), so its modifier's bound
/// is that much lower.
#[test]
fn deep_expressions_in_ddl_fail_closed_on_a_small_stack() {
    use super::signature::ARG_TYPE_LEVELS;
    let nest = |depth: usize| format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
    let typmod_bound = 255 - ARG_TYPE_LEVELS;
    for depth in [typmod_bound, typmod_bound + 1, 255, 256, 257, 100_000] {
        let default = format!("CREATE FUNCTION f(a int DEFAULT {})", nest(depth));
        let typmod = format!("DROP FUNCTION f(a t({}))", nest(depth));
        let reloption = format!("ALTER TABLE a SET (a = t({}))", nest(depth));
        let results = on_small_stack(move || {
            let a = run(&default, 3, |p| p.parse_func_args_with_defaults())
                .0
                .map(|_| ());
            let b = run(&typmod, 2, |p| p.parse_function_with_argtypes_list())
                .0
                .map(|_| ());
            let c = run(&reloption, 4, |p| p.parse_reloptions()).0.map(|_| ());
            [a, b, c]
        });
        for (i, result) in results.iter().enumerate() {
            let bound = if i == 1 { typmod_bound } else { 255 };
            match (depth <= bound, result) {
                (true, Ok(())) => {}
                (false, Err(Error::RecursionLimit { limit: 256, .. })) => {}
                // The DEFAULT opens no level of its own, so 256 still fits.
                (false, Ok(())) if depth == 256 && i == 0 => {}
                _ => panic!("depth {depth}, case {i}: {result:?}"),
            }
        }
    }
}

// ---- SET / RESET clauses -----------------------------------------------------

/// `SetResetClause` (`ALTER ROLE a SET b TO 1`, `ALTER ROLE a RESET ALL`:
/// the oracle's AlterRoleSetStmt `setstmt`) and `FunctionSetResetClause`
/// (`CREATE FUNCTION ... SET a FROM CURRENT`), and a special form.
#[test]
fn set_reset_clauses_match_the_oracle_dump() {
    use crate::protobuf::{a_const, AConst, VariableSetKind, VariableSetStmt};
    let set = |kind: VariableSetKind, name: &str, args| VariableSetStmt {
        kind: kind.into(),
        name: name.into(),
        args,
        is_local: false,
    };
    let one = Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location: 22,
            val: Some(a_const::Val::Ival(Integer { ival: 1 })),
        })),
    };
    assert_eq!(
        whole("ALTER ROLE a SET b TO 1", 3, |p| p.parse_set_reset_clause()),
        set(VariableSetKind::VarSetValue, "b", vec![one])
    );
    assert_eq!(
        whole("ALTER ROLE a RESET ALL", 3, |p| p.parse_set_reset_clause()),
        set(VariableSetKind::VarResetAll, "", vec![])
    );
    assert_eq!(
        whole("x SET a FROM CURRENT", 1, |p| p
            .parse_function_set_reset_clause()),
        set(VariableSetKind::VarSetCurrent, "a", vec![])
    );
    assert_eq!(
        whole("x RESET TIME ZONE", 1, |p| p
            .parse_function_set_reset_clause()),
        set(VariableSetKind::VarReset, "timezone", vec![])
    );
    // A special form (M4a-1, parser/ddl/utility.rs): the oracle's
    // `timezone` with the string at 27.
    let utc = Node {
        node: Some(node::Node::AConst(AConst {
            isnull: false,
            location: 27,
            val: Some(a_const::Val::Sval(PgString { sval: "UTC".into() })),
        })),
    };
    assert_eq!(
        whole("ALTER ROLE a SET TIME ZONE 'UTC'", 3, |p| p
            .parse_set_reset_clause()),
        set(VariableSetKind::VarSetValue, "timezone", vec![utc])
    );
    syntax_at("x SET 1", 1, 6, |p| p.parse_set_reset_clause());
    syntax_at("x a", 1, 2, |p| p.parse_set_reset_clause());
}

/// `NonReservedWord`, `NonReservedWord_or_Sconst`, the statement end.
#[test]
fn small_name_helpers() {
    assert_eq!(
        whole("x authorization", 1, |p| p.parse_non_reserved_word()),
        "authorization"
    );
    assert_eq!(
        whole("x 'Q'", 1, |p| p.parse_non_reserved_word_or_sconst()),
        "Q"
    );
    assert_eq!(
        whole("x \"Q\"", 1, |p| p.parse_non_reserved_word_or_sconst()),
        "Q"
    );
    syntax_at("x select", 1, 2, |p| p.parse_non_reserved_word());
    assert!(whole("x", 1, |p| Ok(p.at_stmt_end())));
    assert_eq!(run("x ;", 1, |p| Ok(p.at_stmt_end())).0, Ok(true));
    assert_eq!(run("x y", 1, |p| Ok(p.at_stmt_end())).0, Ok(false));
}
