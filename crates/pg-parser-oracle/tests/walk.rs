//! The generated `push_children` walker visits every node of a tree.
//!
//! One **node** is one message value reachable from a statement's `RawStmt`,
//! the `RawStmt` included: a message held in a `Node` (`SelectStmt`,
//! `AExpr`, ...), in a typed field (`RangeVar`, `TypeName`, `Alias`, ...), or
//! in `AConst`'s value (`Integer`, `String`, ...). The `Node` wrapper is not a
//! node, and neither is a scalar or an enum.
//!
//! The independent count is over the serde JSON of pg_query's own tree
//! (prost types, so no pg-parser code is involved): every JSON object is one
//! node, except a `Node` wrapper (exactly one key, `node`) and a oneof's
//! value (exactly one key, an UpperCamel variant name such as `SelectStmt`
//! or `Ival`). The walk runs over the same tree converted to pg-parser's
//! types, so it covers every statement the oracle accepts, whatever part of
//! the grammar pg-parser has built.
//!
//! By default only the in-repo `corpus/` runs. The Tier 2/3 sweep over the
//! private sibling checkouts (everydb, everyschema, jsml) is `#[ignore]`d,
//! so CI and public checkouts stay green; run it with `-- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};

use pg_parser::{protobuf, push_children, NodeEnum, NodeRef};
use pg_parser_oracle::convert::from_oracle;
use serde_json::Value;

/// Serializing and converting a deep tree recurse; give them room.
const BIG_STACK: usize = 256 * 1024 * 1024;

fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(BIG_STACK)
            .spawn_scoped(scope, f)
            .expect("spawn test thread")
            .join()
            .expect("test thread panicked")
    })
}

/// Nodes in a serde JSON tree (see the module docs). Iterative.
fn json_count(root: &Value) -> usize {
    let mut count = 0;
    let mut work = vec![root];
    while let Some(value) = work.pop() {
        match value {
            Value::Object(map) => {
                let wrapper = map.len() == 1
                    && map
                        .keys()
                        .all(|k| k == "node" || k.starts_with(|c: char| c.is_ascii_uppercase()));
                if !wrapper {
                    count += 1;
                }
                work.extend(map.values());
            }
            Value::Array(items) => work.extend(items),
            _ => {}
        }
    }
    count
}

/// Nodes visited by an iterative walk from each statement's `RawStmt`.
fn walk_count(tree: &protobuf::ParseResult) -> usize {
    let mut stack: Vec<NodeRef> = tree.stmts.iter().map(|s| s.to_ref()).collect();
    let mut count = 0;
    while let Some(node) = stack.pop() {
        count += 1;
        push_children(node, &mut stack);
    }
    count
}

/// One accepted unit: its three counts.
struct Counts {
    oracle_json: usize,
    native_json: usize,
    walk: usize,
}

/// Parse `unit` with pg_query; `None` if it rejects it.
fn counts(unit: &str) -> Option<Counts> {
    on_big_stack(|| {
        let tree = pg_query::parse(unit).ok()?.protobuf;
        let native: protobuf::ParseResult = from_oracle(&tree);
        Some(Counts {
            oracle_json: json_count(&serde_json::to_value(&tree.stmts).unwrap()),
            native_json: json_count(&serde_json::to_value(&native.stmts).unwrap()),
            walk: walk_count(&native),
        })
    })
}

/// Units of a block, as `check --mode parse` cuts them; if the oracle's
/// parser rejects the block, its scanner's statements, so the valid
/// statements of a file with one bad statement are still walked.
fn units(block: &str) -> Vec<&str> {
    match pg_query::split_with_parser(block) {
        Ok(stmts) if !stmts.is_empty() => stmts,
        _ => match pg_query::split_with_scanner(block) {
            Ok(stmts) if !stmts.is_empty() => stmts,
            _ => vec![block],
        },
    }
}

#[derive(Default, Debug)]
struct Sweep {
    blocks: usize,
    trees: usize,
    rejected: Vec<String>,
    nodes: usize,
    mismatches: Vec<String>,
}

impl Sweep {
    fn block(&mut self, origin: &str, block: &str) {
        self.blocks += 1;
        for (i, unit) in units(block).into_iter().enumerate() {
            let Some(c) = counts(unit) else {
                self.rejected.push(format!("{origin} unit {i}"));
                continue;
            };
            self.trees += 1;
            self.nodes += c.oracle_json;
            if c.oracle_json != c.walk || c.native_json != c.walk {
                self.mismatches.push(format!(
                    "{origin} unit {i}: oracle json={} native json={} walk={}: {unit:.120}",
                    c.oracle_json, c.native_json, c.walk
                ));
            }
        }
    }

    fn file(&mut self, path: &Path) {
        let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let origin = path.display().to_string();
        if path.extension().is_some_and(|e| e == "slt") {
            for block in pg_parser_oracle::slt::extract_slt(&text) {
                self.block(&format!("{origin}:{}", block.line), &block.sql);
            }
        } else {
            self.block(&origin, &text);
        }
    }

    fn assert_clean(&self, name: &str) {
        eprintln!(
            "walk[{name}]: blocks={} trees={} rejected={} nodes={} mismatches={}",
            self.blocks,
            self.trees,
            self.rejected.len(),
            self.nodes,
            self.mismatches.len()
        );
        assert!(
            self.mismatches.is_empty(),
            "{} mismatches, first: {:#?}",
            self.mismatches.len(),
            &self.mismatches[..self.mismatches.len().min(10)]
        );
    }
}

/// Files under `dir` with extension `ext`, sorted; skips build output.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut work = vec![dir.to_path_buf()];
    while let Some(dir) = work.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if !name.starts_with('.') && name != "node_modules" && !name.starts_with("target") {
                    work.push(path);
                }
            } else if path.extension().is_some_and(|e| e == ext) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn walk_visits_every_node_of_the_in_repo_corpus() {
    let mut sweep = Sweep::default();
    for path in files(&repo_root().join("corpus"), "sql") {
        sweep.file(&path);
    }
    sweep.assert_clean("corpus");
    // A vacuous pass (no corpus found, or every unit rejected) is a failure.
    assert!(sweep.trees >= 60, "{sweep:?}");
    assert!(sweep.nodes >= 700, "{sweep:?}");
}

/// The in-repo corpus is thin today (mostly the seed grammar), so these
/// statements reach many more messages and field shapes: typed fields, lists
/// of typed messages, oneofs, DDL, DML, JSON and MERGE. Every one must be
/// accepted by the oracle, so none is silently skipped.
const BROAD: &[&str] = &[
    "SELECT DISTINCT ON (a) a, b AS c, count(*) FILTER (WHERE d > 0) OVER w FROM s.t AS x (p, q) \
     LEFT JOIN u USING (id) WHERE a IN (1, 2) AND b IS NOT NULL GROUP BY ROLLUP (a, b) \
     HAVING sum(b) > 1 WINDOW w AS (PARTITION BY a ORDER BY b ROWS 2 PRECEDING) \
     ORDER BY 1 DESC NULLS LAST LIMIT 10 OFFSET 2 FOR UPDATE OF x SKIP LOCKED",
    "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r WHERE n < 5) \
     SEARCH DEPTH FIRST BY n SET ord CYCLE n SET is_cycle USING path SELECT * FROM r",
    "SELECT CASE WHEN a THEN 'x'::text ELSE E'y\\n' END, (ARRAY[1, 2])[1:2], (1, 'a')::rec, \
     $1, b'101', x'ff', 1.5e3, true, NULL, a COLLATE \"C\", -a, NOT a, a BETWEEN 1 AND 2, \
     COALESCE(a, b), GREATEST(a, b), NULLIF(a, b), a IS DISTINCT FROM b, \
     EXISTS (SELECT 1), a = ANY (SELECT 1), ROW(1, 2) < ROW(3, 4), CURRENT_DATE, \
     xmlelement(name foo, xmlattributes(1 AS bar)), a.b[1].c, t.*",
    "SELECT * FROM generate_series(1, 3) WITH ORDINALITY AS g(i, o), LATERAL (SELECT i) s, \
     t TABLESAMPLE SYSTEM (10) REPEATABLE (1), \
     XMLTABLE('/r' PASSING x COLUMNS a int PATH 'a' DEFAULT 1 NOT NULL), \
     ROWS FROM (f(1), g(2) AS (a int))",
    "SELECT json_object('a': 1 RETURNING jsonb), json_array(1, 2), \
     json_arrayagg(a ORDER BY a), json_objectagg(k: v), a IS JSON OBJECT, \
     JSON_VALUE(j, '$.a' PASSING 1 AS x RETURNING int DEFAULT 0 ON EMPTY ERROR ON ERROR), \
     JSON_QUERY(j, '$' WITH WRAPPER), JSON_EXISTS(j, '$.a'), json(t), json_scalar(1), \
     json_serialize(j RETURNING text), json_array(SELECT 1)",
    "SELECT * FROM JSON_TABLE(j, '$[*]' AS p COLUMNS (id FOR ORDINALITY, a int PATH '$.a', \
     NESTED PATH '$.b[*]' COLUMNS (b text PATH '$')))",
    "INSERT INTO t AS x (a, b) OVERRIDING SYSTEM VALUE VALUES (1, DEFAULT), (2, 3) \
     ON CONFLICT (a) WHERE b > 0 DO UPDATE SET b = excluded.b, (c, d) = (1, 2) WHERE x.a > 0 \
     RETURNING *",
    "UPDATE t SET a = 1 FROM u WHERE t.id = u.id RETURNING a",
    "UPDATE t SET a = 1 WHERE CURRENT OF c",
    "DELETE FROM ONLY t USING u WHERE t.id = u.id RETURNING t.*",
    "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED AND s.x THEN UPDATE SET a = s.a \
     WHEN NOT MATCHED BY SOURCE THEN DELETE WHEN NOT MATCHED THEN INSERT (a) VALUES (s.a) \
     RETURNING merge_action(), t.*",
    "CREATE TABLE IF NOT EXISTS s.t (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
     a text COLLATE \"C\" NOT NULL DEFAULT 'x' CHECK (a <> ''), b int REFERENCES u (id) \
     ON DELETE CASCADE, c numeric(10, 2)[] GENERATED ALWAYS AS (b * 2) STORED, \
     LIKE v INCLUDING ALL, EXCLUDE USING gist (a WITH =), UNIQUE NULLS NOT DISTINCT (b)) \
     PARTITION BY RANGE (id) WITH (fillfactor = 70) TABLESPACE ts",
    "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (1) TO (MAXVALUE)",
    "ALTER TABLE t ADD COLUMN d int, ALTER COLUMN a TYPE varchar(10) USING a::varchar, \
     DROP CONSTRAINT c, ENABLE ROW LEVEL SECURITY",
    "ALTER TABLE p ATTACH PARTITION p2 FOR VALUES IN (1, 2)",
    "CREATE UNIQUE INDEX CONCURRENTLY i ON t USING btree (lower(a) DESC, b) INCLUDE (c) \
     WHERE b > 0",
    "CREATE POLICY p ON t AS RESTRICTIVE FOR SELECT TO r, CURRENT_USER USING (a = current_user) \
     WITH CHECK (true)",
    "GRANT SELECT (a, b), UPDATE ON TABLE t TO r WITH GRANT OPTION",
    "ALTER DEFAULT PRIVILEGES IN SCHEMA s GRANT EXECUTE ON FUNCTIONS TO r",
    "CREATE OR REPLACE FUNCTION f(a int, OUT b text, VARIADIC c int[] DEFAULT '{}') \
     RETURNS SETOF record LANGUAGE sql STABLE SECURITY DEFINER SET search_path = s \
     AS $$ SELECT 1 $$",
    "CREATE FUNCTION g(int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT $1; END",
    "CREATE TRIGGER tr AFTER INSERT OR UPDATE OF a ON t REFERENCING NEW TABLE AS n \
     FOR EACH ROW WHEN (NEW.a > 0) EXECUTE FUNCTION f()",
    "CREATE VIEW v WITH (security_barrier) AS SELECT 1 WITH CHECK OPTION",
    "CREATE MATERIALIZED VIEW mv AS SELECT 1 WITH NO DATA",
    "CREATE DOMAIN d AS int CONSTRAINT pos CHECK (VALUE > 0)",
    "CREATE TYPE e AS ENUM ('a', 'b')",
    "CREATE TYPE c AS (a int, b text)",
    "CREATE SEQUENCE sq START 1 INCREMENT 2 OWNED BY t.id",
    "CREATE EXTENSION IF NOT EXISTS x WITH SCHEMA s",
    "CREATE SCHEMA s AUTHORIZATION r CREATE TABLE t (a int)",
    "CREATE STATISTICS st (dependencies) ON a, b FROM t",
    "CREATE PUBLICATION pub FOR TABLE t (a) WHERE (a > 0), TABLES IN SCHEMA s",
    "CREATE RULE r AS ON INSERT TO t DO INSTEAD NOTHING",
    "CREATE CAST (int AS text) WITH FUNCTION f(int) AS IMPLICIT",
    "CREATE OPERATOR CLASS oc FOR TYPE int USING btree AS OPERATOR 1 <, FUNCTION 1 f(int, int)",
    "CREATE AGGREGATE ag(int) (SFUNC = f, STYPE = int)",
    "COMMENT ON COLUMN t.a IS 'x'",
    "SECURITY LABEL ON TABLE t IS 'x'",
    "ALTER TABLE t RENAME COLUMN a TO b",
    "ALTER FUNCTION f(int) OWNER TO r",
    "DROP TABLE IF EXISTS a, b CASCADE",
    "TRUNCATE t, u RESTART IDENTITY",
    "COPY t (a) FROM STDIN WITH (FORMAT csv)",
    "COPY (SELECT 1) TO STDOUT",
    "EXPLAIN (ANALYZE, FORMAT json) SELECT 1",
    "PREPARE q(int) AS SELECT $1",
    "EXECUTE q(1)",
    "DECLARE cur CURSOR WITH HOLD FOR SELECT 1",
    "FETCH FORWARD 2 FROM cur",
    "SET LOCAL search_path TO a, b",
    "BEGIN ISOLATION LEVEL SERIALIZABLE",
    "LOCK TABLE t IN ACCESS EXCLUSIVE MODE",
    "VACUUM (VERBOSE) t (a)",
    "CALL p(1, b => 2)",
    "DO $$ BEGIN END $$",
    "REINDEX TABLE t",
    "ALTER ROLE r SET search_path = s",
    "CREATE ROLE r WITH LOGIN PASSWORD 'x' IN ROLE g",
    "LISTEN c",
    "NOTIFY c, 'x'",
    "CREATE FOREIGN TABLE ft (a int) SERVER srv OPTIONS (table_name 't')",
    "IMPORT FOREIGN SCHEMA s LIMIT TO (t) FROM SERVER srv INTO l",
    "CREATE EVENT TRIGGER et ON ddl_command_start EXECUTE FUNCTION f()",
    "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word WITH simple",
    "CREATE TABLE ct AS SELECT 1 AS a WITH DATA",
    "SELECT a FROM t GROUP BY GROUPING SETS ((a), CUBE (b), ())",
];

#[test]
fn walk_visits_every_node_of_broad_statements() {
    let mut sweep = Sweep::default();
    for (i, sql) in BROAD.iter().enumerate() {
        sweep.block(&format!("BROAD[{i}]"), sql);
    }
    sweep.assert_clean("broad");
    assert!(
        sweep.rejected.is_empty(),
        "invalid SQL: {:?}",
        sweep.rejected
    );
    assert_eq!(sweep.trees, BROAD.len());
}

/// Tier 2/3: private sibling checkouts next to the repo root (or under
/// `PG_PARSER_CORPUS_ROOT`). Never copied into this repo. A missing one is
/// skipped with a note; at least one must exist.
#[test]
#[ignore = "needs private sibling checkouts; run with -- --ignored"]
fn walk_visits_every_node_of_the_tier_2_and_3_corpora() {
    let root = std::env::var_os("PG_PARSER_CORPUS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join(".."));
    let sources = [
        ("everyschema", root.join("everyschema/src/model.sql"), "sql"),
        ("jsml", root.join("jsml"), "sql"),
        (
            "everydb-slt",
            root.join("everydb/crates/everydb-core/tests/slt"),
            "slt",
        ),
    ];
    let mut found = 0;
    for (name, path, ext) in sources {
        let paths = if path.is_file() {
            vec![path.clone()]
        } else {
            files(&path, ext)
        };
        if paths.is_empty() {
            eprintln!("walk[{name}]: skipped, nothing at {}", path.display());
            continue;
        }
        found += 1;
        let mut sweep = Sweep::default();
        for p in &paths {
            sweep.file(p);
        }
        sweep.assert_clean(name);
    }
    assert!(found > 0, "no Tier 2/3 corpus under {}", root.display());
}

fn int(ival: i32) -> protobuf::Node {
    protobuf::Node {
        node: Some(NodeEnum::AConst(protobuf::AConst {
            val: Some(protobuf::a_const::Val::Ival(protobuf::Integer { ival })),
            ..Default::default()
        })),
    }
}

/// A hand-built tree with one of each field shape: a `Node` field, a `Node`
/// list (with an unset `Node`, which has no child), typed fields boxed and
/// not, and `AConst`'s oneof. Counted by hand, so it fails even if the JSON
/// rule and the walker were wrong in the same way.
#[test]
fn walk_counts_a_hand_built_tree() {
    let select = protobuf::SelectStmt {
        target_list: vec![int(1), protobuf::Node { node: None }],
        where_clause: Some(Box::new(int(2))),
        into_clause: Some(Box::new(protobuf::IntoClause {
            rel: Some(protobuf::RangeVar {
                relname: "t".into(),
                alias: Some(protobuf::Alias {
                    aliasname: "a".into(),
                    colnames: vec![int(3)],
                }),
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..Default::default()
    };
    let tree = protobuf::ParseResult {
        version: 170004,
        stmts: vec![protobuf::RawStmt {
            stmt: Some(Box::new(protobuf::Node {
                node: Some(NodeEnum::SelectStmt(Box::new(select))),
            })),
            ..Default::default()
        }],
    };
    // RawStmt, SelectStmt, 3 x (AConst, Integer), IntoClause, RangeVar, Alias.
    assert_eq!(walk_count(&tree), 2 + 3 * 2 + 3);
    assert_eq!(
        json_count(&serde_json::to_value(&tree.stmts).unwrap()),
        walk_count(&tree)
    );
}

/// `ParserOptions::max_depth` levels of `1 + (1 + (...))`, built without
/// recursion: each level is a `Node` holding an `AExpr` whose `rexpr` is the
/// next level.
fn deep_tree(depth: usize) -> protobuf::Node {
    let mut node = int(1);
    for _ in 0..depth {
        node = protobuf::Node {
            node: Some(NodeEnum::AExpr(Box::new(protobuf::AExpr {
                lexpr: Some(Box::new(int(1))),
                rexpr: Some(Box::new(node)),
                ..Default::default()
            }))),
        };
    }
    node
}

/// A `max_depth`-deep tree is walked and dropped on a 256 KiB thread. The
/// walk is iterative; the drop is the compiler's recursive drop glue, so this
/// also bounds the stack that dropping a tree of that depth takes.
#[test]
fn walk_and_drop_a_max_depth_tree_on_a_small_stack() {
    let depth = pg_parser::ParserOptions::default().max_depth;
    assert_eq!(depth, 256);
    let visited = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let root = deep_tree(depth);
            let mut stack = vec![root.node.as_ref().unwrap().to_ref()];
            let mut visited = 0;
            while let Some(node) = stack.pop() {
                visited += 1;
                push_children(node, &mut stack);
            }
            drop(root);
            visited
        })
        .expect("spawn")
        .join()
        .expect("walk or drop overflowed");
    // Each level: AExpr, plus its lexpr AConst and Integer; then the last AConst
    // and Integer.
    assert_eq!(visited, depth * 3 + 2);
}
