//! V2-1a: deparse of PG17 table, index, view, schema, sequence, type,
//! domain, extension, tablespace, collation and text-search DDL, and the
//! generic DROP, RENAME, OWNER TO, SET SCHEMA and DEPENDS ON statements.
//!
//! Every check is a structural round trip: PG17 parses the fixture, the
//! tree is converted and deparsed, PG17 parses the result, and the two
//! trees must be equal but for source positions. `pg_query::deparse` is
//! never the expected result.
//!
//! - fixtures for each statement and clause;
//! - hand-built invalid trees, each rejected with `Unsupported`;
//! - deep expressions and statements on a 256 KiB thread;
//! - a sweep of every in-scope statement in `corpus/`, and, with
//!   `PG17_REGRESS_DIR` naming the stripped PostgreSQL 17.4 regress SQL,
//!   of that suite too: zero failures.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use pg_parser::protobuf::{self as p, node::Node as N};
use pg_parser::Error;
use pg_parser_oracle::{compare_deparse_trees, convert::from_oracle, diff_deparse_tree};
use pg_query::protobuf as oracle;

fn deparse_roundtrip(sql: &str) {
    let original = pg_query::parse(sql).unwrap_or_else(|e| panic!("fixture {sql:?}: {e}"));
    let tree: p::ParseResult = from_oracle(&original.protobuf);
    let rendered = pg_parser::deparse(&tree).unwrap_or_else(|e| panic!("{sql:?}: {e}"));
    let reparsed =
        pg_query::parse(&rendered).unwrap_or_else(|e| panic!("{sql:?} rendered {rendered:?}: {e}"));
    compare_deparse_trees(&reparsed.protobuf, &original.protobuf)
        .unwrap_or_else(|error| panic!("{sql} rendered as {rendered}: {error}"));
}

fn roundtrip_all(cases: &[&str]) {
    for sql in cases {
        deparse_roundtrip(sql);
    }
}

/// The statement kinds in V2-1a's scope, named independently of the
/// deparser's own dispatch.
fn in_scope(node: &oracle::node::Node) -> Option<&'static str> {
    use oracle::node::Node as O;
    use oracle::ObjectType as T;
    Some(match node {
        O::DropStmt(_) => "DropStmt",
        O::RenameStmt(_) => "RenameStmt",
        O::AlterOwnerStmt(_) => "AlterOwnerStmt",
        O::AlterObjectSchemaStmt(_) => "AlterObjectSchemaStmt",
        O::AlterObjectDependsStmt(_) => "AlterObjectDependsStmt",
        O::AlterExtensionContentsStmt(_) => "AlterExtensionContentsStmt",
        O::CreateStmt(_) => "CreateStmt",
        O::CreateForeignTableStmt(_) => "CreateForeignTableStmt",
        O::AlterTableStmt(_) => "AlterTableStmt",
        O::AlterTableMoveAllStmt(_) => "AlterTableMoveAllStmt",
        O::IndexStmt(_) => "IndexStmt",
        O::ViewStmt(_) => "ViewStmt",
        O::CreateTableAsStmt(_) => "CreateTableAsStmt",
        O::RefreshMatViewStmt(_) => "RefreshMatViewStmt",
        O::CreateSchemaStmt(_) => "CreateSchemaStmt",
        O::CreateSeqStmt(_) => "CreateSeqStmt",
        O::AlterSeqStmt(_) => "AlterSeqStmt",
        O::CompositeTypeStmt(_) => "CompositeTypeStmt",
        O::CreateEnumStmt(_) => "CreateEnumStmt",
        O::AlterEnumStmt(_) => "AlterEnumStmt",
        O::CreateRangeStmt(_) => "CreateRangeStmt",
        O::CreateDomainStmt(_) => "CreateDomainStmt",
        O::AlterDomainStmt(_) => "AlterDomainStmt",
        O::DefineStmt(d)
            if !matches!(
                T::try_from(d.kind),
                Ok(T::ObjectAggregate | T::ObjectOperator)
            ) =>
        {
            "DefineStmt"
        }
        O::AlterTsdictionaryStmt(_) => "AlterTSDictionaryStmt",
        O::AlterTsconfigurationStmt(_) => "AlterTSConfigurationStmt",
        O::AlterCollationStmt(_) => "AlterCollationStmt",
        O::CreateExtensionStmt(_) => "CreateExtensionStmt",
        O::AlterExtensionStmt(_) => "AlterExtensionStmt",
        O::CreateTableSpaceStmt(_) => "CreateTableSpaceStmt",
        O::AlterTableSpaceOptionsStmt(_) => "AlterTableSpaceOptionsStmt",
        O::DropTableSpaceStmt(_) => "DropTableSpaceStmt",
        O::CreateAmStmt(_) => "CreateAmStmt",
        O::CreateConversionStmt(_) => "CreateConversionStmt",
        _ => return None,
    })
}

/// Round-trip counts per statement kind; failures are keyed by kind and
/// error class. SQL and detail stay in memory unless diagnostics are on.
#[derive(Default)]
struct Sweep {
    statements: BTreeMap<&'static str, (usize, usize)>,
    failures: BTreeMap<String, usize>,
    /// CREATE SCHEMA with CREATE TRIGGER or GRANT elements.
    other_slice: usize,
    diagnostics: bool,
}

impl Sweep {
    fn tree(&mut self, tree: &oracle::ParseResult) {
        for raw in &tree.stmts {
            let Some(kind) = raw
                .stmt
                .as_ref()
                .and_then(|stmt| stmt.node.as_ref())
                .and_then(in_scope)
            else {
                continue;
            };
            let unit = oracle::ParseResult {
                version: tree.version,
                stmts: vec![oracle::RawStmt {
                    stmt: raw.stmt.clone(),
                    ..oracle::RawStmt::default()
                }],
            };
            // CREATE TRIGGER and GRANT schema elements are another slice's
            // renderers: until both land, such a schema may only fail closed.
            if let Some(oracle::node::Node::CreateSchemaStmt(schema)) =
                raw.stmt.as_ref().and_then(|stmt| stmt.node.as_ref())
            {
                if schema.schema_elts.iter().any(|e| {
                    matches!(
                        e.node,
                        Some(
                            oracle::node::Node::CreateTrigStmt(_)
                                | oracle::node::Node::GrantStmt(_)
                        )
                    )
                }) {
                    let result = diff_deparse_tree(&unit);
                    assert!(
                        result.is_ok()
                            || result.as_ref().is_err_and(|e| e.starts_with(
                                "pg_parser::deparse failed: unsupported PostgreSQL syntax"
                            )),
                        "a CREATE SCHEMA with another slice's elements did not fail closed"
                    );
                    self.other_slice += 1;
                    continue;
                }
            }
            let entry = self.statements.entry(kind).or_default();
            entry.0 += 1;
            match diff_deparse_tree(&unit) {
                Ok(()) => entry.1 += 1,
                Err(error) => {
                    let class = error
                        .split_once(": ")
                        .map_or(error.as_str(), |(class, _)| class);
                    let class = if let Some(rest) = error.strip_prefix(
                        "pg_parser::deparse failed: unsupported PostgreSQL syntax at byte 0: ",
                    ) {
                        format!("unsupported {rest}")
                    } else if let Some(rest) = error.strip_prefix("deparse tree mismatch at ") {
                        format!("mismatch at {}", rest.split_once(':').map_or(rest, |x| x.0))
                    } else {
                        class.to_owned()
                    };
                    if self.diagnostics {
                        let native = from_oracle(&unit);
                        eprintln!(
                            "{kind}: {error}\n  rendered: {}",
                            pg_parser::deparse(&native)
                                .unwrap_or_default()
                                .chars()
                                .take(600)
                                .collect::<String>()
                        );
                    }
                    *self.failures.entry(format!("{kind}: {class}")).or_default() += 1;
                }
            }
        }
    }

    fn text(&mut self, text: &str) {
        let parse = |sql: &str, sweep: &mut Self| {
            if sql.contains('\0') {
                return;
            }
            if let Ok(parsed) = pg_query::parse(sql) {
                sweep.tree(&parsed.protobuf);
            }
        };
        match pg_query::split_with_parser(text) {
            Ok(units) if !units.is_empty() => {
                for unit in units {
                    parse(unit, self);
                }
            }
            _ => {
                if let Ok(units) = pg_query::split_with_scanner(text) {
                    for unit in units {
                        parse(unit, self);
                    }
                }
            }
        }
    }

    fn report(&self, name: &str) -> (usize, usize) {
        let (total, passed) = self
            .statements
            .values()
            .fold((0, 0), |(t, p), (kt, kp)| (t + kt, p + kp));
        eprintln!(
            "deparse_ddl[{name}]: {passed}/{total} round trips; {} CREATE SCHEMA with \
             trigger or grant elements (Ok or Unsupported)",
            self.other_slice
        );
        for (kind, (t, p)) in &self.statements {
            eprintln!("  {kind}: {p}/{t}");
        }
        for (class, n) in &self.failures {
            eprintln!("  FAIL {class}: {n}");
        }
        (total, passed)
    }
}

fn sql_files(root: &Path) -> Vec<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).expect("inspect corpus path");
        if metadata.is_dir() {
            for entry in fs::read_dir(&path).expect("read corpus directory") {
                pending.push(entry.expect("read corpus entry").path());
            }
        } else if metadata.is_file() && path.extension().is_some_and(|ext| ext == "sql") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// Sweep every `.sql` file under `root` on a 256 MiB stack.
fn sweep(root: PathBuf, name: &'static str) -> (usize, usize) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn_scoped(scope, move || {
                let mut sweep = Sweep {
                    diagnostics: std::env::var_os("PG_PARSER_DEPARSE_DIAGNOSTICS").is_some(),
                    ..Sweep::default()
                };
                for path in sql_files(&root) {
                    // A few regress files are not UTF-8 (the encoding tests).
                    if let Ok(text) = fs::read_to_string(&path) {
                        sweep.text(&text);
                    }
                }
                sweep.report(name)
            })
            .expect("start sweep thread")
            .join()
            .expect("sweep thread failed")
    })
}

#[test]
fn corpus_ddl_statements_roundtrip() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let (total, passed) = sweep(root, "corpus");
    assert!(total > 0, "no in-scope corpus statements");
    assert_eq!(passed, total, "corpus DDL deparse failures");
}

#[test]
fn regress_ddl_statements_roundtrip() {
    let Some(dir) = std::env::var_os("PG17_REGRESS_DIR").map(PathBuf::from) else {
        eprintln!("PG17_REGRESS_DIR is unset: skipped");
        return;
    };
    let (total, passed) = sweep(dir, "regress");
    assert!(total > 0, "no in-scope regress statements");
    assert_eq!(passed, total, "regress DDL deparse failures");
}

#[test]
fn create_table_columns_and_constraints_roundtrip() {
    roundtrip_all(&[
        "CREATE TABLE t (a int)",
        "CREATE TABLE t ()",
        "CREATE TABLE t (a int) WITHOUT OIDS",
        r#"CREATE TEMP TABLE IF NOT EXISTS s.t (a int NOT NULL DEFAULT 1 + 2, b text COLLATE "C" CHECK (b <> '') NO INHERIT, c int UNIQUE NULLS NOT DISTINCT WITH (fillfactor = 70) USING INDEX TABLESPACE ts)"#,
        "CREATE LOCAL TEMPORARY TABLE t (a int NULL, b int CONSTRAINT k PRIMARY KEY)",
        "CREATE UNLOGGED TABLE t (a int REFERENCES u (x) MATCH FULL ON DELETE SET NULL (a) ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, b int REFERENCES u MATCH SIMPLE ON UPDATE RESTRICT ON DELETE SET DEFAULT NOT DEFERRABLE INITIALLY IMMEDIATE)",
        "CREATE TABLE t (a int GENERATED ALWAYS AS IDENTITY (START WITH 10 INCREMENT BY 5 CACHE 2 NO CYCLE SEQUENCE NAME s.q), b int GENERATED BY DEFAULT AS IDENTITY, c int GENERATED ALWAYS AS (a * 2) STORED)",
        "CREATE TABLE t (d text STORAGE EXTERNAL COMPRESSION pglz, e text STORAGE DEFAULT COMPRESSION DEFAULT, f text OPTIONS (a 'b') COLLATE pg_catalog.\"default\")",
        "CREATE TABLE t (a int DEFAULT -1, b timestamptz DEFAULT now() NOT NULL, c int DEFAULT (1) NOT NULL, d bool DEFAULT (a IS NULL), e text DEFAULT 'x' COLLATE \"C\", f int DEFAULT 2::int CHECK (f > 0))",
        "CREATE TABLE t (a int[] DEFAULT '{}', b int ARRAY[3], c pg_catalog.int8 NULL, d double precision, e interval hour to minute, f numeric(10, 2), g varchar(3)[][])",
        "CREATE TABLE t (LIKE u INCLUDING ALL EXCLUDING COMMENTS EXCLUDING STORAGE, LIKE v INCLUDING DEFAULTS INCLUDING INDEXES EXCLUDING DEFAULTS, LIKE w, LIKE x INCLUDING ALL, LIKE y INCLUDING COMMENTS INCLUDING COMPRESSION INCLUDING CONSTRAINTS INCLUDING DEFAULTS INCLUDING GENERATED INCLUDING IDENTITY INCLUDING INDEXES INCLUDING STATISTICS INCLUDING STORAGE)",
        "CREATE TABLE t (a int, b int, c int, CONSTRAINT pk PRIMARY KEY (a, b) INCLUDE (c) WITH (fillfactor = 50) USING INDEX TABLESPACE x DEFERRABLE, UNIQUE NULLS DISTINCT (a), UNIQUE NULLS NOT DISTINCT (b) DEFERRABLE INITIALLY DEFERRED, CHECK (a > b) NOT VALID NO INHERIT, CONSTRAINT fk FOREIGN KEY (a, b) REFERENCES u (x, y) ON DELETE CASCADE NOT VALID)",
        "CREATE TABLE t (a int, b int, EXCLUDE USING gist (a WITH &&, (b + 1) WITH OPERATOR(pg_catalog.=), lower(c) text_ops DESC NULLS FIRST WITH =) INCLUDE (b) WITH (fillfactor = 10) USING INDEX TABLESPACE ts WHERE (a > 0) DEFERRABLE)",
        "CREATE TABLE t (a int, EXCLUDE (a WITH =))",
        "CREATE TABLE t (FOREIGN KEY (a) REFERENCES u ON DELETE SET DEFAULT (a, b) ON UPDATE SET NULL)",
        r#"CREATE TABLE "Select" ("from" int, "a b" text, action int, "int" int, "x""y" int, comment text)"#,
        "CREATE TABLE c.s.t (a int)",
    ]);
}

#[test]
fn create_table_tails_partitions_and_typed_tables_roundtrip() {
    roundtrip_all(&[
        r#"CREATE TABLE t (a int, b text) INHERITS (p, s.q) PARTITION BY RANGE (a, (a + 1), lower(b) COLLATE "C" text_ops, b public.opc) USING heap WITH (fillfactor = 10, toast.autovacuum_enabled = false, x, y.z) ON COMMIT DELETE ROWS TABLESPACE ts"#,
        "CREATE TABLE t (a int) PARTITION BY LIST (a)",
        "CREATE TEMP TABLE t (a int) ON COMMIT PRESERVE ROWS",
        "CREATE TEMP TABLE t (a int) ON COMMIT DROP",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (MINVALUE, 1) TO (10, MAXVALUE)",
        "CREATE TABLE p2 PARTITION OF p (a NOT NULL, b WITH OPTIONS DEFAULT 1, CONSTRAINT c CHECK (a > 0)) FOR VALUES IN (1, 2, NULL) PARTITION BY HASH (a)",
        "CREATE TABLE p3 PARTITION OF s.p FOR VALUES WITH (MODULUS 4, REMAINDER 1) USING heap TABLESPACE t",
        "CREATE TABLE IF NOT EXISTS p4 PARTITION OF p DEFAULT",
        "CREATE TABLE p5 PARTITION OF p FOR VALUES IN ('a' || 'b', (SELECT 1))",
        "CREATE TABLE t OF typ (a WITH OPTIONS NOT NULL, PRIMARY KEY (a))",
        "CREATE TABLE IF NOT EXISTS t OF s.typ",
        "CREATE FOREIGN TABLE ft (a int OPTIONS (column_name 'x') NOT NULL, b text) INHERITS (p) SERVER srv OPTIONS (schema_name 'public', \"set\" 'x', \"drop\" 'y')",
        "CREATE FOREIGN TABLE IF NOT EXISTS ft PARTITION OF p FOR VALUES IN (1) SERVER srv",
        "CREATE FOREIGN TABLE ft PARTITION OF p (a DEFAULT 1) DEFAULT SERVER srv OPTIONS (a '')",
        "CREATE FOREIGN TABLE ft () SERVER srv",
    ]);
}

#[test]
fn alter_table_commands_roundtrip() {
    roundtrip_all(&[
        "ALTER TABLE ONLY t ADD COLUMN a int, ADD IF NOT EXISTS b text DEFAULT 'x', DROP COLUMN IF EXISTS c CASCADE, DROP d RESTRICT",
        "ALTER TABLE IF EXISTS t* ALTER COLUMN a SET DEFAULT now(), ALTER a DROP DEFAULT, ALTER a SET NOT NULL, ALTER a DROP NOT NULL",
        "ALTER TABLE t ALTER COLUMN a SET EXPRESSION AS (b + 1), ALTER a DROP EXPRESSION, ALTER a DROP EXPRESSION IF EXISTS",
        "ALTER TABLE t ALTER a SET STATISTICS 100, ALTER b SET STATISTICS DEFAULT, ALTER b SET STATISTICS -1",
        "ALTER INDEX i ALTER COLUMN 1 SET STATISTICS 50",
        "ALTER TABLE t ALTER a SET (n_distinct = -1, n_distinct_inherited = 0.5), ALTER a RESET (n_distinct), ALTER a SET STORAGE PLAIN, ALTER a SET COMPRESSION lz4, ALTER a SET STORAGE DEFAULT, ALTER a SET COMPRESSION DEFAULT",
        "ALTER TABLE t ALTER a ADD GENERATED ALWAYS AS IDENTITY (START 1), ALTER b ADD GENERATED BY DEFAULT AS IDENTITY",
        "ALTER TABLE t ALTER b SET GENERATED BY DEFAULT SET INCREMENT BY 2 RESTART WITH 5 RESTART SET MAXVALUE 9 SET NO CYCLE, ALTER c SET GENERATED ALWAYS",
        "ALTER TABLE t ALTER c DROP IDENTITY IF EXISTS, ALTER d DROP IDENTITY",
        r#"ALTER TABLE t ALTER COLUMN a SET DATA TYPE bigint COLLATE "C" USING a::bigint, ALTER b TYPE text"#,
        "ALTER FOREIGN TABLE IF EXISTS ONLY ft ALTER a OPTIONS (ADD x 'y', SET z 'w', DROP q), OPTIONS (SET a 'b', \"add\" 'c'), ADD COLUMN c int OPTIONS (o 'p')",
        "ALTER TABLE t ADD CONSTRAINT c CHECK (a > 0) NOT VALID, ADD PRIMARY KEY USING INDEX i, ADD CONSTRAINT u UNIQUE USING INDEX j DEFERRABLE INITIALLY DEFERRED, VALIDATE CONSTRAINT c",
        "ALTER TABLE t DROP CONSTRAINT IF EXISTS d CASCADE, DROP CONSTRAINT e, ALTER CONSTRAINT f DEFERRABLE INITIALLY IMMEDIATE, ALTER CONSTRAINT g NOT DEFERRABLE, ALTER CONSTRAINT h INITIALLY DEFERRED, ALTER CONSTRAINT k",
        "ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES u (b) NOT VALID, ADD EXCLUDE USING gist (a WITH &&)",
        "ALTER TABLE t SET WITHOUT OIDS, CLUSTER ON i, SET WITHOUT CLUSTER, SET LOGGED, SET UNLOGGED, ENABLE TRIGGER x, ENABLE ALWAYS TRIGGER y, ENABLE REPLICA TRIGGER z, ENABLE TRIGGER ALL, ENABLE TRIGGER USER, DISABLE TRIGGER x, DISABLE TRIGGER ALL, DISABLE TRIGGER USER",
        "ALTER TABLE t ENABLE RULE r, ENABLE ALWAYS RULE r, ENABLE REPLICA RULE r, DISABLE RULE r, INHERIT p, NO INHERIT s.p, OF typ, NOT OF, OWNER TO CURRENT_USER, SET ACCESS METHOD heap, SET ACCESS METHOD DEFAULT, SET TABLESPACE ts",
        "ALTER TABLE t SET (fillfactor = 40), RESET (fillfactor, toast.x), REPLICA IDENTITY FULL, REPLICA IDENTITY NOTHING, REPLICA IDENTITY DEFAULT, REPLICA IDENTITY USING INDEX i, ENABLE ROW LEVEL SECURITY, DISABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY, NO FORCE ROW LEVEL SECURITY",
        "ALTER TABLE t OWNER TO PUBLIC",
        "ALTER TABLE t OWNER TO SESSION_USER",
        r#"ALTER TABLE t OWNER TO "Role""#,
        "ALTER TABLE t ATTACH PARTITION p FOR VALUES IN (1)",
        "ALTER TABLE t ATTACH PARTITION s.p DEFAULT",
        "ALTER TABLE IF EXISTS t DETACH PARTITION p CONCURRENTLY",
        "ALTER TABLE t DETACH PARTITION p",
        "ALTER TABLE t DETACH PARTITION p FINALIZE",
        "ALTER INDEX i ATTACH PARTITION s.j",
        "ALTER SEQUENCE s OWNER TO x",
        "ALTER SEQUENCE IF EXISTS s SET LOGGED",
        "ALTER VIEW v ALTER COLUMN a SET DEFAULT 1",
        "ALTER VIEW IF EXISTS v SET (security_barrier)",
        "ALTER MATERIALIZED VIEW IF EXISTS m SET TABLESPACE t",
        "ALTER MATERIALIZED VIEW m CLUSTER ON i",
        "ALTER INDEX IF EXISTS i SET (fillfactor = 10)",
        r#"ALTER TYPE c ADD ATTRIBUTE a int COLLATE "C" CASCADE, DROP ATTRIBUTE IF EXISTS b, ALTER ATTRIBUTE c SET DATA TYPE text RESTRICT, DROP ATTRIBUTE d CASCADE"#,
        "ALTER TYPE s.c ALTER ATTRIBUTE a TYPE int",
        "ALTER TABLE ALL IN TABLESPACE a OWNED BY x, CURRENT_ROLE SET TABLESPACE b NOWAIT",
        "ALTER INDEX ALL IN TABLESPACE a SET TABLESPACE b",
        "ALTER MATERIALIZED VIEW ALL IN TABLESPACE a OWNED BY PUBLIC SET TABLESPACE b",
    ]);
}

#[test]
fn indexes_views_and_create_table_as_roundtrip() {
    roundtrip_all(&[
        r#"CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS i ON ONLY s.t USING btree (a COLLATE "C" text_pattern_ops DESC NULLS LAST, (lower(b)), c opc (x = 1) ASC NULLS FIRST, (d + 1) DESC) INCLUDE (d, e) NULLS NOT DISTINCT WITH (fillfactor = 70, deduplicate_items = off) TABLESPACE ts WHERE a > 0"#,
        "CREATE INDEX ON t (a)",
        "CREATE INDEX i ON t USING gin (a jsonb_path_ops)",
        "CREATE UNIQUE INDEX ON t (a) NULLS DISTINCT",
        "CREATE INDEX i ON t (a) WHERE a IS NOT NULL AND b",
        "CREATE OR REPLACE TEMP VIEW v (a, b) WITH (security_barrier = true, check_option = local) AS SELECT 1, 2 WITH LOCAL CHECK OPTION",
        "CREATE VIEW v AS SELECT * FROM t WITH CHECK OPTION",
        "CREATE VIEW s.v AS VALUES (1) WITH CASCADED CHECK OPTION",
        "CREATE VIEW v AS (SELECT 1) UNION SELECT 2",
        "CREATE VIEW v AS WITH q AS (SELECT 1) SELECT * FROM q",
        "CREATE RECURSIVE VIEW v (n) AS VALUES (1) UNION ALL SELECT n + 1 FROM v WHERE n < 10",
        "CREATE OR REPLACE RECURSIVE VIEW s.v (n, m) AS SELECT 1, 2",
        "CREATE TEMP TABLE IF NOT EXISTS t (a, b) USING heap WITH (fillfactor = 10) ON COMMIT DROP TABLESPACE ts AS SELECT 1, 2 WITH NO DATA",
        "CREATE TABLE t AS EXECUTE p (1, 'x') WITH DATA",
        "CREATE TABLE IF NOT EXISTS t AS EXECUTE p",
        "CREATE UNLOGGED MATERIALIZED VIEW IF NOT EXISTS m (a) USING heap WITH (fillfactor = 10) TABLESPACE ts AS SELECT 1 WITH NO DATA",
        "CREATE MATERIALIZED VIEW m AS SELECT * FROM t",
        "CREATE TABLE t AS TABLE u",
        "CREATE TABLE t AS (SELECT 1) UNION SELECT 2 WITH NO DATA",
        "CREATE TABLE t AS VALUES (1)",
        "REFRESH MATERIALIZED VIEW CONCURRENTLY s.m WITH NO DATA",
        "REFRESH MATERIALIZED VIEW m WITH DATA",
    ]);
}

#[test]
fn schemas_sequences_and_types_roundtrip() {
    roundtrip_all(&[
        "CREATE SCHEMA s",
        "CREATE SCHEMA IF NOT EXISTS s AUTHORIZATION r",
        "CREATE SCHEMA AUTHORIZATION CURRENT_USER",
        "CREATE SCHEMA IF NOT EXISTS AUTHORIZATION public",
        "CREATE SCHEMA s CREATE TABLE t (a int) CREATE VIEW v AS SELECT * FROM t CREATE INDEX ON t (a) CREATE SEQUENCE q",
        "CREATE SCHEMA AUTHORIZATION r CREATE TABLE t (a int DEFAULT 1) CREATE TEMP VIEW v AS SELECT 1 WITH CHECK OPTION",
        "CREATE SEQUENCE s",
        "CREATE TEMP SEQUENCE IF NOT EXISTS s AS smallint INCREMENT 2 MINVALUE -10 NO MAXVALUE START 1 CACHE 5 CYCLE OWNED BY t.a",
        "CREATE UNLOGGED SEQUENCE s MAXVALUE 9223372036854775807 NO MINVALUE NO CYCLE OWNED BY NONE",
        "CREATE SEQUENCE s START WITH -1.5 INCREMENT BY +3 MINVALUE -2147483647 MAXVALUE -2147483648 LOGGED",
        "ALTER SEQUENCE IF EXISTS s RESTART WITH 1.5 RESTART LOGGED UNLOGGED SEQUENCE NAME x.y AS bigint",
        "ALTER SEQUENCE s OWNED BY s.t.a",
        r#"CREATE TYPE c AS (a int, b text COLLATE "C")"#,
        "CREATE TYPE s.c AS ()",
        "CREATE TYPE e AS ENUM ('a', 'b''c', '')",
        "CREATE TYPE e AS ENUM ()",
        "ALTER TYPE e ADD VALUE IF NOT EXISTS 'x' BEFORE 'a'",
        "ALTER TYPE s.e ADD VALUE 'y' AFTER 'b'",
        "ALTER TYPE e ADD VALUE 'z'",
        "ALTER TYPE e ADD VALUE ''",
        "ALTER TYPE e RENAME VALUE 'a' TO 'b'",
        "ALTER TYPE e RENAME VALUE 'a' TO ''",
        r#"CREATE TYPE r AS RANGE (subtype = float8, subtype_diff = float8mi, collation = "C")"#,
        "CREATE TYPE shell",
        "CREATE TYPE s.box2 (input = box2_in, output = box2_out, internallength = 16, passedbyvalue, alignment = double, storage = plain, category = 'G', default = 'x', element = int4, delimiter = ',', like = pg_catalog.int8, preferred = true, typmod_in = s.f)",
        "CREATE TYPE t (internallength = variable, input = i, output = o, analyze = NONE, x = OPERATOR(pg_catalog.+), y = -1.5, z = int[], w = SETOF int, v = t.c%TYPE)",
        r#"CREATE DOMAIN d AS int COLLATE "C" DEFAULT 1 CONSTRAINT c CHECK (VALUE > 0) NOT NULL NULL"#,
        "CREATE DOMAIN s.d int[]",
        "CREATE DOMAIN d AS text CHECK (VALUE <> '') CHECK (length(VALUE) < 9) NO INHERIT",
        "ALTER DOMAIN d SET DEFAULT 5",
        "ALTER DOMAIN d DROP DEFAULT",
        "ALTER DOMAIN d SET NOT NULL",
        "ALTER DOMAIN d DROP NOT NULL",
        "ALTER DOMAIN d ADD CONSTRAINT c CHECK (VALUE > 1) NOT VALID",
        "ALTER DOMAIN d ADD CHECK (VALUE > 1) NO INHERIT",
        "ALTER DOMAIN d ADD NOT NULL",
        "ALTER DOMAIN d ADD CONSTRAINT nn NOT NULL NO INHERIT",
        "ALTER DOMAIN d DROP CONSTRAINT IF EXISTS c CASCADE",
        "ALTER DOMAIN d DROP CONSTRAINT c",
        "ALTER DOMAIN d VALIDATE CONSTRAINT c",
    ]);
}

#[test]
fn collations_text_search_extensions_and_tablespaces_roundtrip() {
    roundtrip_all(&[
        "CREATE COLLATION IF NOT EXISTS c (locale = 'en_US', provider = icu, deterministic = false)",
        r#"CREATE COLLATION c FROM "C""#,
        r#"CREATE COLLATION IF NOT EXISTS s.c FROM pg_catalog."default""#,
        "CREATE COLLATION c (from = x)",
        "ALTER COLLATION s.c REFRESH VERSION",
        "CREATE TEXT SEARCH PARSER p (start = prsd_start, gettoken = prsd_nexttoken, end = prsd_end, lextypes = prsd_lextype)",
        "CREATE TEXT SEARCH DICTIONARY s.d (template = simple, stopwords = english)",
        "CREATE TEXT SEARCH TEMPLATE t (lexize = dsimple_lexize)",
        "CREATE TEXT SEARCH CONFIGURATION c (copy = english)",
        "ALTER TEXT SEARCH DICTIONARY d (stopwords = 'x', accept)",
        "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word, asciiword WITH simple, s.english_stem",
        "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR word WITH simple",
        "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING REPLACE a WITH b",
        "ALTER TEXT SEARCH CONFIGURATION c ALTER MAPPING FOR word REPLACE a WITH s.b",
        "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING IF EXISTS FOR word, url",
        "ALTER TEXT SEARCH CONFIGURATION s.c DROP MAPPING FOR word",
        "CREATE EXTENSION IF NOT EXISTS e WITH SCHEMA s VERSION '1.0' CASCADE",
        "CREATE EXTENSION e VERSION v1",
        "CREATE EXTENSION \"uuid-ossp\"",
        "ALTER EXTENSION e UPDATE",
        "ALTER EXTENSION e UPDATE TO '2.0'",
        "CREATE TABLESPACE ts OWNER CURRENT_USER LOCATION '/tmp/x' WITH (seq_page_cost = 1.5)",
        "CREATE TABLESPACE ts LOCATION ''",
        "ALTER TABLESPACE ts SET (random_page_cost = 2)",
        "ALTER TABLESPACE ts RESET (random_page_cost, seq_page_cost)",
        "DROP TABLESPACE IF EXISTS ts",
        "DROP TABLESPACE ts",
        "CREATE ACCESS METHOD am TYPE INDEX HANDLER s.h",
        "CREATE ACCESS METHOD am TYPE TABLE HANDLER h",
        "CREATE DEFAULT CONVERSION s.c FOR 'LATIN1' TO 'UTF8' FROM s.f",
        "CREATE CONVERSION c FOR 'LATIN1' TO 'UTF8' FROM f",
    ]);
}

#[test]
fn drop_every_object_type_roundtrips() {
    roundtrip_all(&[
        "DROP TABLE IF EXISTS a, s.b, c.s.d CASCADE",
        "DROP SEQUENCE s RESTRICT",
        "DROP VIEW v",
        "DROP MATERIALIZED VIEW m",
        "DROP INDEX i",
        "DROP INDEX CONCURRENTLY IF EXISTS i",
        "DROP INDEX CONCURRENTLY i CASCADE",
        "DROP FOREIGN TABLE f",
        "DROP COLLATION c",
        "DROP CONVERSION c",
        "DROP STATISTICS s",
        "DROP TEXT SEARCH PARSER p",
        "DROP TEXT SEARCH DICTIONARY d",
        "DROP TEXT SEARCH TEMPLATE t",
        "DROP TEXT SEARCH CONFIGURATION c",
        "DROP ACCESS METHOD a",
        "DROP EVENT TRIGGER e",
        "DROP EXTENSION IF EXISTS a, b CASCADE",
        "DROP FOREIGN DATA WRAPPER w",
        "DROP PROCEDURAL LANGUAGE l",
        "DROP PUBLICATION p",
        "DROP SCHEMA a, b",
        "DROP SERVER s",
        "DROP POLICY IF EXISTS p ON s.t CASCADE",
        "DROP RULE r ON t",
        "DROP TRIGGER tr ON c.s.t",
        "DROP TYPE IF EXISTS a, int[], s.b, varchar(3) CASCADE",
        "DROP DOMAIN d",
        "DROP FUNCTION f, g(), h(IN a int, OUT b text, VARIADIC c int[]), s.i(INOUT x int), j(t.a%TYPE), k(\"out\" int)",
        "DROP FUNCTION \"left\"(int), \"left\"",
        "DROP PROCEDURE IF EXISTS p(int)",
        "DROP ROUTINE r",
        r#"DROP AGGREGATE a(*), b(int), c(ORDER BY int), d(int ORDER BY text), e(VARIADIC "any" ORDER BY VARIADIC "any"), s.f(IN x int)"#,
        "DROP OPERATOR + (int, int), s.- (NONE, int), ~ (int, NONE), public.@@ (text, text)",
        "DROP OPERATOR IF EXISTS <> (int, int) CASCADE",
        "DROP OPERATOR CLASS c USING btree",
        "DROP OPERATOR FAMILY IF EXISTS s.f USING hash CASCADE",
        "DROP CAST IF EXISTS (int AS text)",
        "DROP CAST (s.t AS int[]) CASCADE",
        "DROP TRANSFORM FOR int LANGUAGE sql",
        "DROP TRANSFORM IF EXISTS FOR s.t LANGUAGE plpgsql RESTRICT",
    ]);
}

/// One fixture for each RenameStmt production of PG17 gram.y.
const RENAME_FIXTURES: &[&str] = &[
    "ALTER AGGREGATE a(int) RENAME TO b",
    "ALTER COLLATION c RENAME TO d",
    "ALTER CONVERSION c RENAME TO d",
    "ALTER DATABASE d RENAME TO e",
    "ALTER DOMAIN d RENAME TO e",
    "ALTER DOMAIN s.d RENAME CONSTRAINT a TO b",
    "ALTER FOREIGN DATA WRAPPER w RENAME TO x",
    "ALTER FUNCTION f(int) RENAME TO g",
    "ALTER GROUP g RENAME TO h",
    "ALTER LANGUAGE l RENAME TO m",
    "ALTER OPERATOR CLASS c USING btree RENAME TO d",
    "ALTER OPERATOR FAMILY s.f USING gist RENAME TO g",
    "ALTER POLICY IF EXISTS p ON t RENAME TO q",
    "ALTER POLICY p ON s.t RENAME TO q",
    "ALTER PROCEDURE p RENAME TO q",
    "ALTER PUBLICATION p RENAME TO q",
    "ALTER ROUTINE r() RENAME TO s",
    "ALTER SCHEMA s RENAME TO t",
    "ALTER SERVER s RENAME TO t",
    "ALTER SUBSCRIPTION s RENAME TO t",
    "ALTER TABLE IF EXISTS ONLY t RENAME TO u",
    "ALTER TABLE t RENAME TO u",
    "ALTER SEQUENCE IF EXISTS s RENAME TO t",
    "ALTER VIEW v RENAME TO w",
    "ALTER MATERIALIZED VIEW IF EXISTS m RENAME TO n",
    "ALTER INDEX i RENAME TO j",
    "ALTER INDEX IF EXISTS i RENAME TO j",
    "ALTER FOREIGN TABLE IF EXISTS f RENAME TO g",
    "ALTER TABLE t RENAME COLUMN a TO b",
    "ALTER TABLE IF EXISTS ONLY t RENAME a TO b",
    "ALTER VIEW v RENAME COLUMN a TO b",
    "ALTER VIEW IF EXISTS v RENAME a TO b",
    "ALTER MATERIALIZED VIEW m RENAME a TO b",
    "ALTER FOREIGN TABLE f RENAME COLUMN a TO b",
    "ALTER TABLE t RENAME CONSTRAINT a TO b",
    "ALTER TABLE IF EXISTS t RENAME CONSTRAINT a TO b",
    "ALTER RULE r ON t RENAME TO s",
    "ALTER TRIGGER tr ON s.t RENAME TO u",
    "ALTER EVENT TRIGGER e RENAME TO f",
    "ALTER ROLE r RENAME TO s",
    "ALTER USER u RENAME TO \"current_user\"",
    "ALTER TABLESPACE t RENAME TO u",
    "ALTER STATISTICS s RENAME TO t",
    "ALTER TEXT SEARCH PARSER p RENAME TO q",
    "ALTER TEXT SEARCH DICTIONARY d RENAME TO e",
    "ALTER TEXT SEARCH TEMPLATE t RENAME TO u",
    "ALTER TEXT SEARCH CONFIGURATION c RENAME TO d",
    "ALTER TYPE t RENAME TO u",
    "ALTER TYPE s.t RENAME ATTRIBUTE a TO b CASCADE",
    "ALTER TYPE t RENAME ATTRIBUTE a TO b",
];

#[test]
fn rename_every_object_type_roundtrips() {
    roundtrip_all(RENAME_FIXTURES);
}

/// Every RenameStmt fixture, and an operator signature (gram.y has no
/// ALTER OPERATOR ... RENAME TO), with `rename_type` set to each
/// ObjectType: each tree either fails closed or round-trips exactly.
#[test]
fn rename_of_an_object_type_gram_y_cannot_rename_fails_closed() {
    let mut trees: Vec<oracle::ParseResult> = RENAME_FIXTURES
        .iter()
        .map(|sql| pg_query::parse(sql).expect("fixture").protobuf)
        .collect();
    // ALTER OPERATOR + (int, int) RENAME TO g, as RenameStmt would hold it.
    let mut operator = pg_query::parse("ALTER FUNCTION f(int) RENAME TO g")
        .expect("fixture")
        .protobuf;
    let owner = pg_query::parse("ALTER OPERATOR + (int, int) OWNER TO r")
        .expect("fixture")
        .protobuf;
    let Some(oracle::node::Node::AlterOwnerStmt(owner)) =
        &owner.stmts[0].stmt.as_ref().unwrap().node
    else {
        panic!("OWNER TO fixture")
    };
    let Some(oracle::node::Node::RenameStmt(rename)) =
        operator.stmts[0].stmt.as_mut().unwrap().node.as_mut()
    else {
        panic!("RENAME fixture")
    };
    rename.rename_type = oracle::ObjectType::ObjectOperator as i32;
    rename.object.clone_from(&owner.object);
    let result = diff_deparse_tree(&operator);
    assert!(
        matches!(&result, Err(e) if e.starts_with("pg_parser::deparse failed: unsupported")),
        "ALTER OPERATOR RENAME: {result:?}"
    );
    trees.push(operator);

    let mut checked = 0;
    for tree in &trees {
        for kind in (0..).map_while(|k| oracle::ObjectType::try_from(k).ok().map(|_| k)) {
            let mut mutated = tree.clone();
            let Some(oracle::node::Node::RenameStmt(rename)) =
                mutated.stmts[0].stmt.as_mut().unwrap().node.as_mut()
            else {
                panic!("RENAME fixture")
            };
            rename.rename_type = kind;
            match diff_deparse_tree(&mutated) {
                Ok(()) => {}
                Err(e) if e.starts_with("pg_parser::deparse failed: unsupported") => {}
                Err(e) => panic!("{mutated:?} failed open: {e}"),
            }
            checked += 1;
        }
    }
    assert!(checked > RENAME_FIXTURES.len() * 50, "{checked} trees");
}

/// DEFAULT b_expr cannot be a bare DEFAULT (an a_expr only), so the
/// column and domain forms group it; SET DEFAULT takes a_expr.
#[test]
fn default_of_a_bare_default_roundtrips() {
    roundtrip_all(&[
        "CREATE TABLE t (a int DEFAULT (DEFAULT))",
        "CREATE TABLE t (a int DEFAULT (DEFAULT) NOT NULL, b int DEFAULT -(DEFAULT))",
        "CREATE TABLE t OF ty (a WITH OPTIONS DEFAULT (DEFAULT))",
        "CREATE TABLE p PARTITION OF t (a DEFAULT (DEFAULT)) DEFAULT",
        "CREATE FOREIGN TABLE t (a int DEFAULT (DEFAULT)) SERVER s",
        "ALTER TABLE t ADD COLUMN b int DEFAULT (DEFAULT)",
        "ALTER TABLE t ALTER COLUMN a SET DEFAULT (DEFAULT)",
        "ALTER TABLE t ALTER COLUMN a SET DEFAULT DEFAULT",
        "CREATE DOMAIN d AS int DEFAULT (DEFAULT)",
        "CREATE DOMAIN d AS int NOT NULL DEFAULT (DEFAULT) CHECK (VALUE > 0)",
        "ALTER DOMAIN d SET DEFAULT (DEFAULT)",
        "ALTER DOMAIN d SET DEFAULT DEFAULT",
        "CREATE SCHEMA s CREATE TABLE t (a int DEFAULT (DEFAULT))",
    ]);
}

#[test]
fn owner_schema_and_dependency_statements_roundtrip() {
    roundtrip_all(&[
        "ALTER AGGREGATE a(*) OWNER TO r",
        "ALTER COLLATION c OWNER TO CURRENT_ROLE",
        "ALTER CONVERSION c OWNER TO SESSION_USER",
        "ALTER DATABASE d OWNER TO r",
        "ALTER DOMAIN d OWNER TO r",
        "ALTER FUNCTION f OWNER TO r",
        "ALTER LANGUAGE l OWNER TO r",
        "ALTER LARGE OBJECT 123 OWNER TO r",
        "ALTER LARGE OBJECT 4294967295 OWNER TO r",
        "ALTER OPERATOR = (int, int) OWNER TO r",
        "ALTER OPERATOR CLASS c USING btree OWNER TO r",
        "ALTER OPERATOR FAMILY f USING btree OWNER TO r",
        "ALTER PROCEDURE p OWNER TO r",
        "ALTER ROUTINE r OWNER TO r",
        "ALTER SCHEMA s OWNER TO r",
        "ALTER TYPE t OWNER TO r",
        "ALTER TABLESPACE t OWNER TO r",
        "ALTER STATISTICS s OWNER TO r",
        "ALTER TEXT SEARCH DICTIONARY d OWNER TO r",
        "ALTER TEXT SEARCH CONFIGURATION c OWNER TO r",
        "ALTER FOREIGN DATA WRAPPER w OWNER TO r",
        "ALTER SERVER s OWNER TO r",
        "ALTER EVENT TRIGGER e OWNER TO r",
        "ALTER PUBLICATION p OWNER TO r",
        "ALTER SUBSCRIPTION s OWNER TO r",
        "ALTER AGGREGATE a(int) SET SCHEMA s",
        "ALTER COLLATION c SET SCHEMA s",
        "ALTER CONVERSION c SET SCHEMA s",
        "ALTER DOMAIN d SET SCHEMA s",
        "ALTER EXTENSION e SET SCHEMA s",
        "ALTER FUNCTION f(int) SET SCHEMA s",
        "ALTER OPERATOR - (NONE, int) SET SCHEMA s",
        "ALTER OPERATOR CLASS c USING btree SET SCHEMA s",
        "ALTER OPERATOR FAMILY f USING btree SET SCHEMA s",
        "ALTER PROCEDURE p SET SCHEMA s",
        "ALTER ROUTINE r SET SCHEMA s",
        "ALTER TABLE IF EXISTS ONLY t SET SCHEMA s",
        "ALTER TABLE t SET SCHEMA s",
        "ALTER STATISTICS st SET SCHEMA s",
        "ALTER TEXT SEARCH PARSER p SET SCHEMA s",
        "ALTER TEXT SEARCH DICTIONARY d SET SCHEMA s",
        "ALTER TEXT SEARCH TEMPLATE t SET SCHEMA s",
        "ALTER TEXT SEARCH CONFIGURATION c SET SCHEMA s",
        "ALTER SEQUENCE IF EXISTS q SET SCHEMA s",
        "ALTER VIEW v SET SCHEMA s",
        "ALTER MATERIALIZED VIEW IF EXISTS m SET SCHEMA s",
        "ALTER FOREIGN TABLE IF EXISTS f SET SCHEMA s",
        "ALTER TYPE t SET SCHEMA s",
        "ALTER FUNCTION f(int) DEPENDS ON EXTENSION e",
        "ALTER PROCEDURE p NO DEPENDS ON EXTENSION e",
        "ALTER ROUTINE r DEPENDS ON EXTENSION e",
        "ALTER TRIGGER t ON s.u NO DEPENDS ON EXTENSION e",
        "ALTER MATERIALIZED VIEW m DEPENDS ON EXTENSION e",
        "ALTER INDEX i NO DEPENDS ON EXTENSION e",
    ]);
}

#[test]
fn extension_members_of_every_type_roundtrip() {
    roundtrip_all(&[
        "ALTER EXTENSION e ADD TABLE s.t",
        "ALTER EXTENSION e DROP FUNCTION f(int, OUT text)",
        "ALTER EXTENSION e ADD AGGREGATE a(*)",
        "ALTER EXTENSION e ADD AGGREGATE a(int ORDER BY text)",
        "ALTER EXTENSION e ADD CAST (int AS text)",
        "ALTER EXTENSION e ADD DOMAIN d",
        "ALTER EXTENSION e ADD OPERATOR + (int, NONE)",
        "ALTER EXTENSION e ADD OPERATOR CLASS c USING btree",
        "ALTER EXTENSION e DROP OPERATOR FAMILY f USING hash",
        "ALTER EXTENSION e ADD PROCEDURE p()",
        "ALTER EXTENSION e ADD ROUTINE r",
        "ALTER EXTENSION e ADD TRANSFORM FOR int LANGUAGE plpgsql",
        "ALTER EXTENSION e ADD TYPE int[]",
        "ALTER EXTENSION e ADD SCHEMA s",
        "ALTER EXTENSION e ADD ACCESS METHOD am",
        "ALTER EXTENSION e ADD EVENT TRIGGER et",
        "ALTER EXTENSION e ADD FOREIGN DATA WRAPPER w",
        "ALTER EXTENSION e ADD SERVER srv",
        "ALTER EXTENSION e ADD LANGUAGE l",
        "ALTER EXTENSION e ADD PUBLICATION p",
        "ALTER EXTENSION e ADD DATABASE d",
        "ALTER EXTENSION e ADD ROLE r",
        "ALTER EXTENSION e ADD SUBSCRIPTION s",
        "ALTER EXTENSION e ADD TABLESPACE t",
        "ALTER EXTENSION e ADD EXTENSION x",
        "ALTER EXTENSION e ADD TEXT SEARCH PARSER p",
        "ALTER EXTENSION e ADD TEXT SEARCH CONFIGURATION c",
        "ALTER EXTENSION e ADD MATERIALIZED VIEW m",
        "ALTER EXTENSION e ADD FOREIGN TABLE f",
        "ALTER EXTENSION e ADD STATISTICS st",
        "ALTER EXTENSION e ADD SEQUENCE q",
        "ALTER EXTENSION e ADD VIEW v",
        "ALTER EXTENSION e ADD INDEX i",
        "ALTER EXTENSION e ADD COLLATION c",
        "ALTER EXTENSION e ADD CONVERSION c",
    ]);
}

#[test]
fn several_ddl_statements_deparse_together() {
    deparse_roundtrip("CREATE TABLE t (a int); CREATE INDEX ON t (a); SELECT 1; DROP TABLE t");
}

fn native(sql: &str) -> p::ParseResult {
    from_oracle(&pg_query::parse(sql).expect("valid PG17 fixture").protobuf)
}

fn root(tree: &mut p::ParseResult) -> &mut N {
    tree.stmts[0]
        .stmt
        .as_mut()
        .and_then(|stmt| stmt.node.as_mut())
        .expect("fixture statement")
}

fn node_of(node: N) -> p::Node {
    p::Node { node: Some(node) }
}

fn statement_node(sql: &str) -> p::Node {
    *native(sql).stmts.remove(0).stmt.expect("fixture statement")
}

/// The fixture round-trips, and with `mutate` applied it is rejected
/// with Unsupported, so the mutation is what fails closed.
fn rejects(sql: &str, mutate: impl FnOnce(&mut N)) {
    deparse_roundtrip(sql);
    let mut tree = native(sql);
    mutate(root(&mut tree));
    let result = pg_parser::deparse(&tree);
    assert!(
        matches!(result, Err(Error::Unsupported { .. })),
        "{sql}: a mutated tree was rendered as {result:?}"
    );
}

macro_rules! reject {
    ($sql:expr, $variant:ident, |$s:ident| $body:expr) => {
        rejects($sql, |node| {
            let N::$variant($s) = node else {
                panic!("fixture kind for {}", $sql)
            };
            $body;
        })
    };
}

fn cmd(s: &mut p::AlterTableStmt) -> &mut p::AlterTableCmd {
    let Some(N::AlterTableCmd(c)) = s.cmds[0].node.as_mut() else {
        panic!("ALTER TABLE subcommand")
    };
    c
}

fn element(s: &mut p::CreateStmt, i: usize) -> &mut N {
    s.table_elts[i].node.as_mut().expect("table element")
}

fn column(s: &mut p::CreateStmt) -> &mut p::ColumnDef {
    let N::ColumnDef(c) = element(s, 0) else {
        panic!("column")
    };
    c
}

fn column_constraint(s: &mut p::CreateStmt) -> &mut p::Constraint {
    let Some(N::Constraint(c)) = column(s).constraints[0].node.as_mut() else {
        panic!("column constraint")
    };
    c
}

fn signature(s: &mut p::DropStmt) -> &mut p::ObjectWithArgs {
    let Some(N::ObjectWithArgs(o)) = s.objects[0].node.as_mut() else {
        panic!("signature")
    };
    o
}

fn parameter(o: &mut p::ObjectWithArgs) -> &mut p::FunctionParameter {
    let Some(N::FunctionParameter(f)) = o.objfuncargs[0].node.as_mut() else {
        panic!("parameter")
    };
    f
}

fn option(defs: &mut [p::Node]) -> &mut p::DefElem {
    let Some(N::DefElem(d)) = defs[0].node.as_mut() else {
        panic!("option")
    };
    d
}

fn integer(ival: i32) -> p::Node {
    node_of(N::Integer(p::Integer { ival }))
}

fn integer_constant(ival: i32) -> p::Node {
    node_of(N::AConst(p::AConst {
        val: Some(p::a_const::Val::Ival(p::Integer { ival })),
        ..p::AConst::default()
    }))
}

fn boolean(boolval: bool) -> p::Node {
    node_of(N::Boolean(p::Boolean { boolval }))
}

/// A signature's type modifiers are expr_list, so they may be any raw
/// expression, and objargs holds a copy of each non-OUT parameter type.
#[test]
fn signature_type_modifiers_may_be_expressions() {
    roundtrip_all(&[
        "DROP FUNCTION f(mytype(1 + 2))",
        "DROP FUNCTION f(int, OUT text, s.mytype(a.b, $1, -1, (SELECT 1)) [])",
        "DROP PROCEDURE p(IN x numeric(1 + 2, 3 * 4))",
        "DROP ROUTINE r(mytype(f(x) COLLATE \"C\"))",
        "ALTER FUNCTION f(mytype(1 + 2)) OWNER TO x",
        "ALTER FUNCTION f(mytype(1 + 2), OUT int) RENAME TO g",
        "ALTER FUNCTION f(mytype(NOT true)) SET SCHEMA s",
        "ALTER FUNCTION f(mytype(1 + 2)) DEPENDS ON EXTENSION e",
        "ALTER AGGREGATE a(mytype(1 + 2) ORDER BY mytype(a || b)) RENAME TO b",
        "DROP AGGREGATE a(mytype(CASE WHEN x THEN 1 END))",
        "ALTER EXTENSION e ADD FUNCTION f(mytype(1 + 2))",
    ]);
    // The copy in objargs differs only inside its expression modifier.
    reject!("DROP FUNCTION f(mytype(1 + 2))", DropStmt, |s| {
        let Some(N::TypeName(t)) = signature(s).objargs[0].node.as_mut() else {
            panic!()
        };
        let Some(N::AExpr(e)) = t.typmods[0].node.as_mut() else {
            panic!()
        };
        e.rexpr = Some(Box::new(integer_constant(3)));
    });
    reject!("DROP FUNCTION f(mytype(1 + 2))", DropStmt, |s| {
        let Some(N::TypeName(t)) = signature(s).objargs[0].node.as_mut() else {
            panic!()
        };
        t.typmods.push(integer_constant(3));
    });
}

#[test]
fn invalid_generic_statement_trees_fail_closed() {
    reject!("DROP TABLE t", DropStmt, |s| s.remove_type = 999);
    reject!("DROP TABLE t", DropStmt, |s| s.remove_type =
        p::ObjectType::ObjectDatabase as i32);
    reject!("DROP TABLE t", DropStmt, |s| s.behavior = 0);
    reject!("DROP TABLE t", DropStmt, |s| s.concurrent = true);
    reject!("DROP TABLE t", DropStmt, |s| s.objects.clear());
    reject!("DROP TABLE t", DropStmt, |s| s.objects[0] =
        node_of(N::String(p::String { sval: "t".into() })));
    reject!("DROP SCHEMA s", DropStmt, |s| s.objects[0] =
        node_of(N::List(p::List::default())));
    reject!("DROP TRIGGER tr ON t", DropStmt, |s| s
        .objects
        .push(s.objects[0].clone()));
    reject!("DROP TRIGGER tr ON t", DropStmt, |s| {
        let Some(N::List(l)) = s.objects[0].node.as_mut() else {
            panic!()
        };
        l.items.truncate(1);
    });
    reject!("DROP FUNCTION f(int)", DropStmt, |s| signature(s)
        .objargs
        .clear());
    reject!("DROP FUNCTION f(int)", DropStmt, |s| {
        let Some(N::TypeName(t)) = signature(s).objargs[0].node.as_mut() else {
            panic!()
        };
        t.names.pop();
    });
    reject!("DROP FUNCTION f(int)", DropStmt, |s| signature(s)
        .args_unspecified =
        true);
    reject!("DROP FUNCTION f(int)", DropStmt, |s| parameter(
        signature(s)
    )
    .mode = 999);
    reject!("DROP FUNCTION f(int)", DropStmt, |s| {
        parameter(signature(s)).defexpr = Some(Box::new(integer(1)))
    });
    reject!("DROP AGGREGATE a(int)", DropStmt, |s| {
        let o = signature(s);
        parameter(o).mode = p::FunctionParameterMode::FuncParamOut as i32;
        o.objargs.clear();
    });
    reject!("DROP AGGREGATE a(*)", DropStmt, |s| signature(s)
        .args_unspecified =
        true);
    reject!("DROP OPERATOR + (int, int)", DropStmt, |s| {
        signature(s).objargs = vec![p::Node::default(), p::Node::default()]
    });
    reject!("DROP OPERATOR + (int, int)", DropStmt, |s| {
        let o = signature(s);
        o.objname = vec![node_of(N::String(p::String { sval: "!=".into() }))];
    });
    reject!("ALTER TABLE t RENAME TO u", RenameStmt, |s| s
        .relation_type =
        p::ObjectType::ObjectTable as i32);
    reject!("ALTER TABLE t RENAME TO u", RenameStmt, |s| s.behavior =
        p::DropBehavior::DropCascade as i32);
    reject!("ALTER TABLE t RENAME TO u", RenameStmt, |s| s.rename_type =
        999);
    reject!("ALTER TABLE t RENAME TO u", RenameStmt, |s| s
        .newname
        .clear());
    reject!("ALTER SCHEMA s RENAME TO t", RenameStmt, |s| s.missing_ok =
        true);
    reject!("ALTER ROLE r RENAME TO s", RenameStmt, |s| s.newname =
        "public".into());
    reject!("ALTER INDEX i RENAME TO j", RenameStmt, |s| {
        s.relation.as_mut().unwrap().inh = false
    });
    reject!("ALTER TYPE t RENAME ATTRIBUTE a TO b", RenameStmt, |s| {
        s.relation.as_mut().unwrap().inh = true
    });
    reject!("ALTER TABLE t OWNER TO r", AlterTableStmt, |s| {
        cmd(s).newowner.as_mut().unwrap().rolename = "public".into()
    });
    reject!("ALTER TABLE t OWNER TO r", AlterTableStmt, |s| {
        cmd(s).newowner.as_mut().unwrap().roletype = 999
    });
    reject!("ALTER TABLE t OWNER TO CURRENT_USER", AlterTableStmt, |s| {
        cmd(s).newowner.as_mut().unwrap().rolename = "x".into()
    });
    reject!("ALTER SCHEMA s OWNER TO r", AlterOwnerStmt, |s| s
        .object_type =
        p::ObjectType::ObjectTable as i32);
    reject!("ALTER SCHEMA s OWNER TO r", AlterOwnerStmt, |s| s
        .newowner =
        None);
    reject!("ALTER TABLE t SET SCHEMA s", AlterObjectSchemaStmt, |s| s
        .object =
        Some(Box::new(integer(1))));
    reject!("ALTER TYPE t SET SCHEMA s", AlterObjectSchemaStmt, |s| s
        .missing_ok =
        true);
    reject!(
        "ALTER INDEX i DEPENDS ON EXTENSION e",
        AlterObjectDependsStmt,
        |s| s.extname = None
    );
    reject!(
        "ALTER EXTENSION e ADD TABLE t",
        AlterExtensionContentsStmt,
        |s| s.action = 0
    );
    reject!(
        "ALTER EXTENSION e ADD TABLE t",
        AlterExtensionContentsStmt,
        |s| s.objtype = p::ObjectType::ObjectPolicy as i32
    );
}

#[test]
fn invalid_table_trees_fail_closed() {
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| s
        .table_elts
        .push(integer(1)));
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| {
        s.constraints.push(node_of(N::Constraint(Box::default())))
    });
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| s
        .relation
        .as_mut()
        .unwrap()
        .relpersistence =
        "x".into());
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| {
        s.relation.as_mut().unwrap().alias = Some(p::Alias {
            aliasname: "x".into(),
            ..Default::default()
        })
    });
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| s
        .relation
        .as_mut()
        .unwrap()
        .catalogname =
        "c".into());
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| s
        .relation
        .as_mut()
        .unwrap()
        .relname
        .clear());
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| s.oncommit = 0);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .inhcount = 1);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .is_local =
        false);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .cooked_default =
        Some(Box::new(integer(1))));
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .coll_oid = 1);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .type_name =
        None);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .type_name
        .as_mut()
        .unwrap()
        .type_oid = 23);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .type_name
        .as_mut()
        .unwrap()
        .pct_type =
        true);
    reject!("CREATE TABLE t (a int)", CreateStmt, |s| column(s)
        .identity =
        "a".into());
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).cooked_expr = "x".into()
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).contype = 999
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).deferrable = true
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        let c = column_constraint(s);
        c.skip_validation = true;
        c.initially_valid = false;
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).initially_valid = false
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).raw_expr = None
    });
    reject!("CREATE TABLE t (a int CHECK (a > 0))", CreateStmt, |s| {
        column_constraint(s).contype = p::ConstrType::ConstrExclusion as i32
    });
    reject!("CREATE TABLE t (a int DEFERRABLE)", CreateStmt, |s| {
        column_constraint(s).conname = "c".into()
    });
    reject!("CREATE TABLE t (a int REFERENCES u)", CreateStmt, |s| {
        column_constraint(s).fk_matchtype = "p".into()
    });
    reject!("CREATE TABLE t (a int REFERENCES u)", CreateStmt, |s| {
        column_constraint(s).fk_upd_action = "x".into()
    });
    reject!("CREATE TABLE t (a int REFERENCES u)", CreateStmt, |s| {
        column_constraint(s)
            .fk_attrs
            .push(node_of(N::String(p::String { sval: "a".into() })))
    });
    reject!("CREATE TABLE t (a int REFERENCES u)", CreateStmt, |s| {
        column_constraint(s)
            .fk_del_set_cols
            .push(node_of(N::String(p::String { sval: "a".into() })))
    });
    reject!("CREATE TABLE t (a int UNIQUE)", CreateStmt, |s| {
        column_constraint(s).initdeferred = true
    });
    reject!("CREATE TABLE t (a int UNIQUE)", CreateStmt, |s| {
        column_constraint(s).indexname = "i".into()
    });
    reject!("CREATE TABLE t (a int UNIQUE)", CreateStmt, |s| {
        column_constraint(s).old_pktable_oid = 1
    });
    reject!(
        "CREATE TABLE t (a int GENERATED BY DEFAULT AS IDENTITY)",
        CreateStmt,
        |s| { column_constraint(s).generated_when = "x".into() }
    );
    reject!(
        "CREATE TABLE t (a int GENERATED ALWAYS AS (1) STORED)",
        CreateStmt,
        |s| { column_constraint(s).generated_when = "d".into() }
    );
    reject!(
        "CREATE TABLE t (a int, UNIQUE (a) DEFERRABLE)",
        CreateStmt,
        |s| {
            let N::Constraint(c) = element(s, 1) else {
                panic!()
            };
            c.skip_validation = true;
        }
    );
    reject!(
        "CREATE TABLE t (a int, CHECK (a > 0) NOT VALID)",
        CreateStmt,
        |s| {
            let N::Constraint(c) = element(s, 1) else {
                panic!()
            };
            c.initially_valid = true;
        }
    );
    reject!("CREATE TABLE t (LIKE u)", CreateStmt, |s| {
        let N::TableLikeClause(l) = element(s, 0) else {
            panic!()
        };
        l.options = 0x7FFF_0000;
    });
    reject!("CREATE TABLE t (LIKE u)", CreateStmt, |s| {
        let N::TableLikeClause(l) = element(s, 0) else {
            panic!()
        };
        l.relation_oid = 1;
    });
    reject!("CREATE TABLE t OF typ (a NOT NULL)", CreateStmt, |s| s
        .inh_relations
        .push(integer(1)));
    reject!("CREATE TABLE t OF typ (a NOT NULL)", CreateStmt, |s| {
        column(s).storage_name = "plain".into()
    });
    reject!(
        "CREATE TABLE p PARTITION OF t FOR VALUES IN (1)",
        CreateStmt,
        |s| { s.partbound.as_mut().unwrap().strategy = "x".into() }
    );
    reject!(
        "CREATE TABLE p PARTITION OF t FOR VALUES IN (1)",
        CreateStmt,
        |s| { s.partbound.as_mut().unwrap().listdatums.clear() }
    );
    reject!(
        "CREATE TABLE p PARTITION OF t FOR VALUES IN (1)",
        CreateStmt,
        |s| { s.inh_relations.push(s.inh_relations[0].clone()) }
    );
    reject!(
        "CREATE TABLE p PARTITION OF t FOR VALUES WITH (MODULUS 2, REMAINDER 1)",
        CreateStmt,
        |s| { s.partbound.as_mut().unwrap().remainder = -1 }
    );
    reject!(
        "CREATE TABLE t (a int) PARTITION BY LIST (a)",
        CreateStmt,
        |s| s.partspec.as_mut().unwrap().strategy = 0
    );
    reject!(
        "CREATE TABLE t (a int) WITH (fillfactor = 10)",
        CreateStmt,
        |s| { option(&mut s.options).defaction = p::DefElemAction::DefelemDrop as i32 }
    );
    reject!(
        "CREATE TABLE t (a int) WITH (fillfactor = 10)",
        CreateStmt,
        |s| { option(&mut s.options).arg = Some(Box::new(boolean(true))) }
    );
    reject!(
        "CREATE TABLE t (a int) WITH (fillfactor = 10)",
        CreateStmt,
        |s| { option(&mut s.options).arg = Some(Box::new(integer(i32::MIN))) }
    );
    reject!(
        "CREATE FOREIGN TABLE f (a int) SERVER s OPTIONS (a 'b')",
        CreateForeignTableStmt,
        |s| { option(&mut s.options).defaction = p::DefElemAction::DefelemSet as i32 }
    );
    reject!(
        "CREATE FOREIGN TABLE f (a int) SERVER s OPTIONS (a 'b')",
        CreateForeignTableStmt,
        |s| { option(&mut s.options).arg = Some(Box::new(integer(1))) }
    );
    reject!(
        "CREATE FOREIGN TABLE f (a int) SERVER s",
        CreateForeignTableStmt,
        |s| { s.base_stmt.as_mut().unwrap().tablespacename = "ts".into() }
    );
}

#[test]
fn invalid_alter_table_trees_fail_closed() {
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| cmd(
        s
    )
    .subtype =
        p::AlterTableType::AtReAddConstraint as i32);
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| cmd(
        s
    )
    .subtype =
        999);
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| cmd(
        s
    )
    .recurse =
        true);
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| cmd(
        s
    )
    .name =
        "a".into());
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| s
        .cmds
        .clear());
    reject!("ALTER TABLE t ADD COLUMN a int", AlterTableStmt, |s| s
        .objtype =
        p::ObjectType::ObjectSchema as i32);
    reject!("ALTER TABLE t DROP COLUMN a", AlterTableStmt, |s| cmd(s)
        .def =
        Some(Box::new(integer(1))));
    reject!("ALTER TABLE t DROP COLUMN a", AlterTableStmt, |s| cmd(s)
        .num =
        1);
    reject!(
        "ALTER INDEX i ALTER COLUMN 1 SET STATISTICS 5",
        AlterTableStmt,
        |s| cmd(s).num = 40000
    );
    reject!(
        "ALTER TABLE t ALTER a SET STATISTICS 5",
        AlterTableStmt,
        |s| cmd(s).def = Some(Box::new(integer(i32::MIN)))
    );
    reject!("ALTER TABLE t ALTER a TYPE int", AlterTableStmt, |s| {
        let Some(N::ColumnDef(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
            panic!()
        };
        c.is_local = true;
    });
    reject!(
        "ALTER TYPE c ALTER ATTRIBUTE a TYPE int",
        AlterTableStmt,
        |s| {
            let Some(N::ColumnDef(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                panic!()
            };
            c.raw_default = Some(Box::new(integer(1)));
        }
    );
    reject!(
        "ALTER TYPE c ALTER ATTRIBUTE a TYPE int",
        AlterTableStmt,
        |s| s.missing_ok = true
    );
    reject!(
        "ALTER TABLE t ATTACH PARTITION p FOR VALUES IN (1)",
        AlterTableStmt,
        |s| s.cmds.push(s.cmds[0].clone())
    );
    reject!(
        "ALTER TABLE t ATTACH PARTITION p FOR VALUES IN (1)",
        AlterTableStmt,
        |s| { s.objtype = p::ObjectType::ObjectForeignTable as i32 }
    );
    reject!("ALTER INDEX i ATTACH PARTITION j", AlterTableStmt, |s| s
        .missing_ok =
        true);
    reject!(
        "ALTER TABLE t DETACH PARTITION p FINALIZE",
        AlterTableStmt,
        |s| {
            let Some(N::PartitionCmd(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                panic!()
            };
            c.concurrent = true;
        }
    );
    reject!(
        "ALTER TABLE t ALTER CONSTRAINT c DEFERRABLE",
        AlterTableStmt,
        |s| {
            let Some(N::Constraint(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                panic!()
            };
            c.skip_validation = true;
        }
    );
    reject!(
        "ALTER TABLE t ALTER CONSTRAINT c DEFERRABLE",
        AlterTableStmt,
        |s| {
            let Some(N::Constraint(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                panic!()
            };
            c.raw_expr = Some(Box::new(integer(1)));
        }
    );
    reject!("ALTER TABLE t REPLICA IDENTITY FULL", AlterTableStmt, |s| {
        let Some(N::ReplicaIdentityStmt(r)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
            panic!()
        };
        r.name = "i".into();
    });
    reject!(
        "ALTER TABLE t ALTER a SET GENERATED ALWAYS",
        AlterTableStmt,
        |s| {
            let Some(N::List(l)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                panic!()
            };
            option(&mut l.items).arg = Some(Box::new(integer(0)));
        }
    );
    reject!(
        "ALTER TABLE ALL IN TABLESPACE a SET TABLESPACE b",
        AlterTableMoveAllStmt,
        |s| { s.objtype = p::ObjectType::ObjectView as i32 }
    );
}

#[test]
fn invalid_index_view_and_schema_object_trees_fail_closed() {
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| s.index_oid = 1);
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| s.transformed =
        true);
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| s
        .access_method
        .clear());
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| s
        .index_params
        .clear());
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| {
        s.idxname.clear();
        s.if_not_exists = true;
    });
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| {
        let Some(N::IndexElem(e)) = s.index_params[0].node.as_mut() else {
            panic!()
        };
        e.expr = Some(Box::new(integer(1)));
    });
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| {
        let Some(N::IndexElem(e)) = s.index_params[0].node.as_mut() else {
            panic!()
        };
        e.ordering = p::SortByDir::SortbyUsing as i32;
    });
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| {
        let Some(N::IndexElem(e)) = s.index_params[0].node.as_mut() else {
            panic!()
        };
        e.indexcolname = "a".into();
    });
    reject!("CREATE INDEX i ON t (a)", IndexStmt, |s| {
        let Some(N::IndexElem(e)) = s.index_params[0].node.as_mut() else {
            panic!()
        };
        e.opclassopts = vec![node_of(N::DefElem(Box::new(p::DefElem {
            defname: "x".into(),
            defaction: p::DefElemAction::DefelemUnspec as i32,
            ..Default::default()
        })))];
    });
    reject!("CREATE VIEW v AS SELECT 1", ViewStmt, |s| {
        s.query = Some(Box::new(statement_node("INSERT INTO t VALUES (1)")))
    });
    reject!("CREATE VIEW v AS SELECT 1", ViewStmt, |s| s
        .with_check_option =
        999);
    reject!(
        "CREATE MATERIALIZED VIEW m AS SELECT 1",
        CreateTableAsStmt,
        |s| {
            s.into
                .as_mut()
                .unwrap()
                .rel
                .as_mut()
                .unwrap()
                .relpersistence = "t".into()
        }
    );
    reject!(
        "CREATE MATERIALIZED VIEW m AS SELECT 1",
        CreateTableAsStmt,
        |s| { s.into.as_mut().unwrap().on_commit = p::OnCommitAction::OncommitDrop as i32 }
    );
    reject!(
        "CREATE MATERIALIZED VIEW m AS SELECT 1",
        CreateTableAsStmt,
        |s| { s.query = Some(Box::new(statement_node("EXECUTE p"))) }
    );
    reject!("CREATE TABLE t AS SELECT 1", CreateTableAsStmt, |s| s
        .is_select_into =
        true);
    reject!("CREATE TABLE t AS SELECT 1", CreateTableAsStmt, |s| {
        s.into.as_mut().unwrap().view_query = Some(Box::new(statement_node("SELECT 1")))
    });
    reject!(
        "CREATE SCHEMA s CREATE TABLE t (a int)",
        CreateSchemaStmt,
        |s| s.if_not_exists = true
    );
    reject!(
        "CREATE SCHEMA s CREATE TABLE t (a int)",
        CreateSchemaStmt,
        |s| { s.schema_elts.push(statement_node("DROP TABLE t")) }
    );
    reject!(
        "CREATE SCHEMA s CREATE TABLE t (a int)",
        CreateSchemaStmt,
        |s| { s.schema_elts.push(statement_node("CREATE SCHEMA u")) }
    );
    reject!("CREATE SCHEMA s", CreateSchemaStmt, |s| s
        .schemaname
        .clear());
    reject!("CREATE SEQUENCE s INCREMENT 1", CreateSeqStmt, |s| s
        .owner_id =
        1);
    reject!("CREATE SEQUENCE s INCREMENT 1", CreateSeqStmt, |s| s
        .for_identity =
        true);
    reject!("CREATE SEQUENCE s INCREMENT 1", CreateSeqStmt, |s| {
        option(&mut s.options).arg = Some(Box::new(boolean(true)))
    });
    reject!("CREATE SEQUENCE s INCREMENT 1", CreateSeqStmt, |s| {
        option(&mut s.options).defname = "step".into()
    });
    reject!("CREATE SEQUENCE s CYCLE", CreateSeqStmt, |s| option(
        &mut s.options
    )
    .arg =
        Some(Box::new(integer(1))));
    reject!("CREATE SEQUENCE s AS int", CreateSeqStmt, |s| {
        let Some(N::TypeName(t)) = option(&mut s.options).arg.as_mut().unwrap().node.as_mut()
        else {
            panic!()
        };
        t.array_bounds.push(integer(-1));
    });
    reject!("ALTER SEQUENCE s RESTART", AlterSeqStmt, |s| s
        .options
        .clear());
    reject!(
        "ALTER TYPE e ADD VALUE 'x' BEFORE 'y'",
        AlterEnumStmt,
        |s| s.new_val_neighbor.clear()
    );
    reject!("ALTER TYPE e RENAME VALUE 'x' TO 'y'", AlterEnumStmt, |s| {
        s.skip_if_new_val_exists = true
    });
    reject!("CREATE TYPE c AS (a int)", CompositeTypeStmt, |s| s
        .typevar
        .as_mut()
        .unwrap()
        .inh =
        true);
    reject!(
        "CREATE DOMAIN d int CHECK (VALUE > 0)",
        CreateDomainStmt,
        |s| {
            let Some(N::Constraint(c)) = s.constraints[0].node.as_mut() else {
                panic!()
            };
            c.contype = p::ConstrType::ConstrExclusion as i32;
        }
    );
    reject!("ALTER DOMAIN d DROP NOT NULL", AlterDomainStmt, |s| s
        .subtype =
        "Z".into());
    reject!("ALTER DOMAIN d DROP NOT NULL", AlterDomainStmt, |s| s
        .name =
        "c".into());
    reject!("ALTER DOMAIN d ADD NOT NULL", AlterDomainStmt, |s| {
        let Some(N::Constraint(c)) = s.def.as_mut().unwrap().node.as_mut() else {
            panic!()
        };
        c.keys.clear();
    });
    reject!(
        "CREATE TYPE r AS RANGE (subtype = int)",
        CreateRangeStmt,
        |s| option(&mut s.params).arg = Some(Box::new(boolean(false)))
    );
    reject!(
        "CREATE TYPE r AS RANGE (subtype = int)",
        CreateRangeStmt,
        |s| option(&mut s.params).defnamespace = "x".into()
    );
    reject!(
        "CREATE TEXT SEARCH CONFIGURATION c (copy = english)",
        DefineStmt,
        |s| s.replace = true
    );
    reject!(
        "CREATE TEXT SEARCH CONFIGURATION c (copy = english)",
        DefineStmt,
        |s| s.oldstyle = true
    );
    reject!(
        "CREATE TEXT SEARCH CONFIGURATION c (copy = english)",
        DefineStmt,
        |s| s.if_not_exists = true
    );
    reject!(
        "CREATE TEXT SEARCH CONFIGURATION c (copy = english)",
        DefineStmt,
        |s| s.definition.clear()
    );
    reject!(
        "ALTER TEXT SEARCH CONFIGURATION c ADD MAPPING FOR word WITH simple",
        AlterTsconfigurationStmt,
        |s| s.r#override = true
    );
    reject!(
        "ALTER TEXT SEARCH CONFIGURATION c DROP MAPPING FOR word",
        AlterTsconfigurationStmt,
        |s| s.dicts.push(s.tokentype[0].clone())
    );
    reject!("CREATE EXTENSION e CASCADE", CreateExtensionStmt, |s| {
        option(&mut s.options).arg = Some(Box::new(boolean(false)))
    });
    reject!("ALTER EXTENSION e UPDATE TO '2'", AlterExtensionStmt, |s| {
        option(&mut s.options).defname = "schema".into()
    });
    reject!(
        "CREATE ACCESS METHOD a TYPE INDEX HANDLER h",
        CreateAmStmt,
        |s| s.amtype = "x".into()
    );
    reject!(
        "ALTER TABLESPACE t SET (a = 1)",
        AlterTableSpaceOptionsStmt,
        |s| s.options.clear()
    );
    reject!(
        "CREATE TABLESPACE t LOCATION 'x'",
        CreateTableSpaceStmt,
        |s| {
            s.owner = Some(p::RoleSpec {
                roletype: p::RoleSpecType::RolespecCstring as i32,
                rolename: "none".into(),
                location: 0,
            })
        }
    );
}

/// The variable that makes [`ddl_stack_child`] run one `shape:depth` case.
const STACK_CHILD: &str = "PG_PARSER_DDL_DEPARSE_STACK_CHILD";
const LIMIT: usize = 1024;

/// `depth` NOTs around NULL.
fn deep_expression(depth: usize) -> p::Node {
    let mut expr = N::AConst(p::AConst {
        isnull: true,
        ..p::AConst::default()
    });
    for _ in 0..depth {
        expr = N::BoolExpr(Box::new(p::BoolExpr {
            boolop: p::BoolExprType::NotExpr as i32,
            args: vec![node_of(expr)],
            ..p::BoolExpr::default()
        }));
    }
    node_of(expr)
}

/// `depth` UNIONs nested in their left branch.
fn deep_select(depth: usize) -> p::Node {
    let empty = || p::SelectStmt {
        op: p::SetOperation::SetopNone as i32,
        limit_option: p::LimitOption::Default as i32,
        ..p::SelectStmt::default()
    };
    let mut query = empty();
    for _ in 0..depth {
        query = p::SelectStmt {
            op: p::SetOperation::SetopUnion as i32,
            larg: Some(Box::new(query)),
            rarg: Some(Box::new(empty())),
            ..empty()
        };
    }
    node_of(N::SelectStmt(Box::new(query)))
}

/// A change to a fixture's root statement.
type Mutation<'a> = Box<dyn FnOnce(&mut N) + 'a>;

/// A DDL tree with a `depth`-deep part in the named slot.
fn deep_tree(shape: &str, depth: usize) -> p::ParseResult {
    let expression = || Some(Box::new(deep_expression(depth)));
    let (sql, mutate): (&str, Mutation<'_>) = match shape {
        "check" => (
            "CREATE TABLE t (a int CHECK (NULL))",
            Box::new(|n| {
                let N::CreateStmt(s) = n else { panic!() };
                column_constraint(s).raw_expr = expression();
            }),
        ),
        "default" => (
            "ALTER TABLE t ADD COLUMN a int DEFAULT NULL",
            Box::new(|n| {
                let N::AlterTableStmt(s) = n else { panic!() };
                let Some(N::ColumnDef(c)) = cmd(s).def.as_mut().unwrap().node.as_mut() else {
                    panic!()
                };
                let Some(N::Constraint(k)) = c.constraints[0].node.as_mut() else {
                    panic!()
                };
                k.raw_expr = expression();
            }),
        ),
        "index_where" => (
            "CREATE INDEX i ON t (a) WHERE NULL",
            Box::new(|n| {
                let N::IndexStmt(s) = n else { panic!() };
                s.where_clause = expression();
            }),
        ),
        "index_expression" => (
            "CREATE INDEX i ON t ((NULL))",
            Box::new(|n| {
                let N::IndexStmt(s) = n else { panic!() };
                let Some(N::IndexElem(e)) = s.index_params[0].node.as_mut() else {
                    panic!()
                };
                e.expr = expression();
            }),
        ),
        "partition_bound" => (
            "CREATE TABLE p PARTITION OF t FOR VALUES IN (NULL)",
            Box::new(|n| {
                let N::CreateStmt(s) = n else { panic!() };
                s.partbound.as_mut().unwrap().listdatums[0] = deep_expression(depth);
            }),
        ),
        "view_union" => (
            "CREATE VIEW v AS SELECT",
            Box::new(|n| {
                let N::ViewStmt(s) = n else { panic!() };
                s.query = Some(Box::new(deep_select(depth)));
            }),
        ),
        "schema_view" => (
            "CREATE SCHEMA s CREATE VIEW v AS SELECT",
            Box::new(|n| {
                let N::CreateSchemaStmt(s) = n else { panic!() };
                let Some(N::ViewStmt(v)) = s.schema_elts[0].node.as_mut() else {
                    panic!()
                };
                v.query = Some(Box::new(deep_select(depth)));
            }),
        ),
        "create_table_as" => (
            "CREATE TABLE t AS SELECT",
            Box::new(|n| {
                let N::CreateTableAsStmt(s) = n else { panic!() };
                s.query = Some(Box::new(deep_select(depth)));
            }),
        ),
        // Hostile: a deep tree where a signature's type names must be
        // Strings. Comparing the two signature lists must not walk it.
        "signature_names" => (
            "DROP FUNCTION f(int)",
            Box::new(|n| {
                let N::DropStmt(s) = n else { panic!() };
                let o = signature(s);
                let Some(N::TypeName(listed)) = o.objargs[0].node.as_mut() else {
                    panic!()
                };
                listed.names = vec![deep_expression(depth)];
                parameter(o).arg_type.as_mut().unwrap().names = vec![deep_expression(depth)];
            }),
        ),
        // Hostile: deep type modifiers, the same in both signature lists or
        // differing only after the deep one. The comparison must not
        // recurse, and fails closed on a difference.
        "signature_typmods" | "signature_typmods_differ" => (
            "DROP FUNCTION f(mytype(1))",
            Box::new(move |n| {
                let N::DropStmt(s) = n else { panic!() };
                let o = signature(s);
                let Some(N::TypeName(listed)) = o.objargs[0].node.as_mut() else {
                    panic!()
                };
                let last = if shape == "signature_typmods" { 1 } else { 2 };
                listed.typmods = vec![deep_expression(depth), integer_constant(last)];
                parameter(o).arg_type.as_mut().unwrap().typmods =
                    vec![deep_expression(depth), integer_constant(1)];
            }),
        ),
        _ => panic!("unknown stack shape {shape}"),
    };
    let mut tree = native(sql);
    mutate(root(&mut tree));
    tree
}

const SHAPES: [&str; 11] = [
    "check",
    "default",
    "index_where",
    "index_expression",
    "partition_bound",
    "view_union",
    "schema_view",
    "create_table_as",
    "signature_names",
    "signature_typmods",
    "signature_typmods_differ",
];

/// The child side: build the tree on a large stack, deparse it on a
/// 256 KiB stack, and drop it on the large one. Does nothing unless
/// [`STACK_CHILD`] is set.
#[test]
fn ddl_stack_child() {
    let Some(case) = std::env::var_os(STACK_CHILD) else {
        return;
    };
    let case = case.into_string().expect("UTF-8 case");
    let (shape, depth) = case.split_once(':').expect("shape:depth");
    let (shape, depth): (String, usize) = (shape.to_owned(), depth.parse().expect("depth"));
    let outcome = std::thread::Builder::new()
        .stack_size(1024 * 1024 * 1024)
        .spawn(move || {
            let tree = deep_tree(&shape, depth);
            let outcome = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(256 * 1024)
                    .spawn_scoped(scope, || match pg_parser::deparse(&tree) {
                        Ok(sql) if !sql.is_empty() => "Ok".to_owned(),
                        Ok(_) => "empty".to_owned(),
                        Err(Error::RecursionLimit { limit, .. }) if limit == LIMIT => {
                            "RecursionLimit".to_owned()
                        }
                        Err(Error::Unsupported { .. }) => "Unsupported".to_owned(),
                        Err(error) => format!("{error:?}"),
                    })
                    .expect("start the 256 KiB thread")
                    .join()
                    .expect("the 256 KiB thread panicked")
            });
            drop(tree);
            outcome
        })
        .expect("start the builder thread")
        .join()
        .expect("the builder thread panicked");
    println!("OUTCOME {outcome}");
}

fn outcome_in_child(shape: &str, depth: usize) -> String {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "ddl_stack_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STACK_CHILD, format!("{shape}:{depth}"))
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{shape} at depth {depth} died on a 256 KiB stack ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
        .lines()
        .find_map(|line| line.split_once("OUTCOME ").map(|(_, outcome)| outcome))
        .unwrap_or_else(|| panic!("{shape}:{depth}: no outcome in {stdout}"))
        .to_owned()
}

#[test]
fn deep_ddl_trees_deparse_or_hit_the_limit_on_a_256_kib_stack() {
    std::thread::scope(|scope| {
        let probes: Vec<_> = SHAPES
            .iter()
            .flat_map(|&shape| [900, 1100, 100_000].map(move |depth| (shape, depth)))
            .map(|(shape, depth)| {
                scope.spawn(move || (shape, depth, outcome_in_child(shape, depth)))
            })
            .collect();
        for probe in probes {
            let (shape, depth, outcome) = probe.join().expect("probe thread");
            let expected = match (shape, depth) {
                ("signature_names", _) | ("signature_typmods_differ", 900) => "Unsupported",
                (_, 900) => "Ok",
                _ => "RecursionLimit",
            };
            assert_eq!(outcome, expected, "{shape} at depth {depth}");
        }
    });
}

/// Every identifier position V2-1a renders, with `{k}` a quoted identifier.
const KEYWORD_POSITIONS: &[&str] = &[
    "CREATE TABLE {k} ({k} int, b {k}, CONSTRAINT {k} CHECK (true))",
    "CREATE TABLE t ({k} int NOT NULL, {k}2 int)",
    "CREATE TABLE t (a int, {k} int)",
    "CREATE TABLE t (a int CONSTRAINT {k} NOT NULL)",
    "CREATE TABLE t ({k} int STORAGE {k} COMPRESSION {k} OPTIONS ({k} 'x') COLLATE {k})",
    "CREATE TABLE t (LIKE {k}.{k}, FOREIGN KEY ({k}) REFERENCES {k} ({k}) ON DELETE SET NULL ({k}), UNIQUE ({k}) INCLUDE ({k}) USING INDEX TABLESPACE {k}, PRIMARY KEY USING INDEX {k})",
    "CREATE TABLE t (a int, EXCLUDE USING {k} ({k} {k} WITH =))",
    "CREATE TABLE t ({k} int) INHERITS ({k}) PARTITION BY LIST ({k} COLLATE {k} {k}) USING {k} WITH ({k} = {k}, {k}.{k}) TABLESPACE {k}",
    "CREATE TABLE t OF {k} ({k} WITH OPTIONS NOT NULL)",
    "CREATE TABLE {k} PARTITION OF {k} ({k} NOT NULL) DEFAULT",
    "CREATE FOREIGN TABLE t ({k} int) SERVER {k} OPTIONS ({k} 'x')",
    "ALTER FOREIGN TABLE t OPTIONS ({k} 'x', {k} 'y'), ALTER a OPTIONS ({k} 'z')",
    "CREATE INDEX {k} ON {k} USING {k} ({k} COLLATE {k} {k} ({k} = 1), ({k})) INCLUDE ({k}) TABLESPACE {k}",
    "CREATE VIEW {k} ({k}) AS SELECT 1",
    "CREATE TABLE {k} ({k}) AS EXECUTE {k}",
    "CREATE MATERIALIZED VIEW {k} ({k}) USING {k} TABLESPACE {k} AS SELECT 1",
    "REFRESH MATERIALIZED VIEW {k}",
    "ALTER TABLE {k} ADD COLUMN {k} int, DROP COLUMN {k}, ALTER COLUMN {k} SET DEFAULT 1, ALTER {k} TYPE {k} USING 1, ALTER {k} SET STORAGE {k}, ALTER {k} SET COMPRESSION {k}",
    "ALTER TABLE {k} ALTER {k} SET ({k} = 1), ALTER {k} OPTIONS (SET {k} 'x', DROP {k}), OPTIONS (ADD {k} 'y')",
    "ALTER TABLE t ADD CONSTRAINT {k} CHECK (true), VALIDATE CONSTRAINT {k}, DROP CONSTRAINT {k}, ALTER CONSTRAINT {k} DEFERRABLE, CLUSTER ON {k}, SET TABLESPACE {k}, SET ACCESS METHOD {k}",
    "ALTER TABLE t ENABLE TRIGGER {k}, DISABLE RULE {k}, INHERIT {k}, OF {k}, REPLICA IDENTITY USING INDEX {k}, OWNER TO {k}",
    "ALTER TABLE t ALTER {k} ADD GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME {k}.{k} OWNED BY {k}.{k})",
    "ALTER TABLE t ATTACH PARTITION {k} DEFAULT",
    "ALTER TYPE {k} ADD ATTRIBUTE {k} {k}, ALTER ATTRIBUTE {k} TYPE int, DROP ATTRIBUTE {k}",
    "ALTER TABLE ALL IN TABLESPACE {k} OWNED BY {k} SET TABLESPACE {k}",
    "CREATE SCHEMA {k} AUTHORIZATION {k}",
    "CREATE SEQUENCE {k} AS {k} OWNED BY {k}.{k}",
    "CREATE TYPE {k} AS ({k} {k} COLLATE {k})",
    "CREATE TYPE {k} AS ENUM ('a')",
    "CREATE TYPE {k} AS RANGE ({k} = {k})",
    "CREATE TYPE {k} ({k} = {k})",
    "CREATE DOMAIN {k} AS {k} COLLATE {k} CONSTRAINT {k} CHECK (true)",
    "ALTER DOMAIN {k} DROP CONSTRAINT {k}",
    "CREATE COLLATION {k} FROM {k}",
    "CREATE COLLATION {k} ({k} = 'x')",
    "CREATE TEXT SEARCH DICTIONARY {k} ({k} = {k})",
    "ALTER TEXT SEARCH CONFIGURATION {k} ADD MAPPING FOR {k} WITH {k}",
    "ALTER TEXT SEARCH CONFIGURATION {k} ALTER MAPPING FOR {k} REPLACE {k} WITH {k}",
    "CREATE EXTENSION {k} SCHEMA {k}",
    "ALTER EXTENSION {k} ADD SCHEMA {k}",
    "ALTER EXTENSION {k} DROP TABLE {k}",
    "CREATE TABLESPACE {k} OWNER {k} LOCATION 'x' WITH ({k} = 1)",
    "CREATE ACCESS METHOD {k} TYPE INDEX HANDLER {k}",
    "CREATE CONVERSION {k} FOR 'a' TO 'b' FROM {k}",
    "DROP TABLE {k}, {k}.{k}",
    "DROP SCHEMA {k}",
    "DROP TYPE {k}",
    "DROP TRIGGER {k} ON {k}",
    "DROP OPERATOR CLASS {k} USING {k}",
    "DROP CAST ({k} AS {k})",
    "DROP TRANSFORM FOR {k} LANGUAGE {k}",
    "DROP FUNCTION {k}({k} {k}, IN {k} {k}, {k})",
    "DROP FUNCTION {k}",
    "DROP FUNCTION f({k} int, {k} text[], OUT {k} int, {k} double precision)",
    "DROP AGGREGATE f({k} int ORDER BY {k} text)",
    "DROP AGGREGATE {k}({k} {k})",
    "DROP OPERATOR {k}.+ ({k}, NONE)",
    "ALTER TABLE {k} RENAME {k} TO {k}",
    "ALTER TABLE t RENAME CONSTRAINT {k} TO {k}",
    "ALTER POLICY {k} ON {k} RENAME TO {k}",
    "ALTER SCHEMA {k} RENAME TO {k}",
    "ALTER ROLE {k} RENAME TO {k}",
    "ALTER TYPE {k} RENAME ATTRIBUTE {k} TO {k}",
    "ALTER FUNCTION {k}() OWNER TO {k}",
    "ALTER TABLE {k} SET SCHEMA {k}",
    "ALTER TRIGGER {k} ON {k} DEPENDS ON EXTENSION {k}",
];

/// Each keyword of kwlist.h, as a quoted identifier, in each position:
/// whenever PG17 accepts the fixture, the deparse round-trips. The quoted
/// lowercase form keeps the keyword's own spelling, so an unquoted
/// rendering is read as that keyword.
#[test]
fn keywords_as_identifiers_roundtrip_in_every_position() {
    let keywords = common::sweep::kwlist_keywords();
    assert_eq!(keywords.len(), common::sweep::KEYWORD_COUNT);
    let mut accepted = 0;
    let mut failures = Vec::new();
    for (keyword, _) in &keywords {
        let quoted = format!("\"{keyword}\"");
        for template in KEYWORD_POSITIONS {
            let sql = template.replace("{k}", &quoted);
            let Ok(original) = pg_query::parse(&sql) else {
                continue;
            };
            accepted += 1;
            let tree: p::ParseResult = from_oracle(&original.protobuf);
            let outcome = match pg_parser::deparse(&tree) {
                Ok(rendered) => match pg_query::parse(&rendered) {
                    Ok(reparsed) => compare_deparse_trees(&reparsed.protobuf, &original.protobuf)
                        .map_err(|e| format!("{rendered}: {e}")),
                    Err(e) => Err(format!("{rendered}: rejected: {e}")),
                },
                Err(e) => Err(format!("{e}")),
            };
            if let Err(error) = outcome {
                failures.push(format!("{sql}\n    {error}"));
            }
        }
    }
    assert!(
        accepted > keywords.len() * 40,
        "too few accepted fixtures: {accepted}"
    );
    assert!(
        failures.is_empty(),
        "{} of {accepted} keyword fixtures failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn set_to_default_in_b_expr_positions_roundtrips() {
    for sql in [
        "DROP FUNCTION f(mytype(POSITION((DEFAULT) IN x)))",
        "DROP FUNCTION f(mytype(POSITION(x IN (DEFAULT))))",
        "SELECT POSITION((DEFAULT) IN x)",
        "SELECT (DEFAULT) + 1",
        "CREATE TABLE t (a int DEFAULT (DEFAULT))",
        "CREATE DOMAIN d AS int DEFAULT (DEFAULT)",
        "ALTER TABLE t ALTER COLUMN a SET DEFAULT (DEFAULT)",
        "ALTER DOMAIN d SET DEFAULT (DEFAULT)",
    ] {
        let original = pg_query::parse(sql).expect(sql);
        let tree: p::ParseResult = from_oracle(&original.protobuf);
        let rendered = pg_parser::deparse(&tree).unwrap_or_else(|e| panic!("{sql}: {e}"));
        let reparsed = pg_query::parse(&rendered)
            .unwrap_or_else(|e| panic!("{sql} -> {rendered}: rejected: {e}"));
        compare_deparse_trees(&reparsed.protobuf, &original.protobuf)
            .unwrap_or_else(|e| panic!("{sql} -> {rendered}: {e}"));
    }
}
