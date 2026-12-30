//! V2-1b: deparse routine, security and utility statements, checked by a
//! structural round trip through the PG17 oracle (`pg_query::parse` of the
//! rendered SQL must give the original tree). The pure parser takes no part.
//!
//! - hand fixtures for every statement kind in scope;
//! - a sweep of every in-scope statement of the in-repo corpus and, with
//!   `PG17_REGRESS_DIR` naming the stripped REL_17_4 regress SQL, of the
//!   PostgreSQL 17.4 regression suite: zero mismatches, zero panics;
//! - nesting shapes on a 256 KiB thread: `Ok` within the depth limit and
//!   `RecursionLimit` past it;
//! - hand-made invalid trees that must fail closed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use pg_parser::protobuf::{self as p, node::Node as N};
use pg_parser_oracle::{convert::from_oracle, diff_deparse_tree};
use pg_query::protobuf as o;

/// The statement kinds in scope, by their oracle node name. A DefineStmt is
/// in scope only for an aggregate or an operator.
fn kind(node: &o::node::Node) -> Option<&'static str> {
    use o::node::Node as O;
    macro_rules! kinds {
        ($($name:ident),* $(,)?) => {
            match node {
                O::DefineStmt(stmt)
                    if stmt.kind == o::ObjectType::ObjectAggregate as i32
                        || stmt.kind == o::ObjectType::ObjectOperator as i32 =>
                {
                    Some("DefineStmt")
                }
                $(O::$name(_) => Some(stringify!($name)),)*
                _ => None,
            }
        };
    }
    kinds!(
        CreateFunctionStmt,
        AlterFunctionStmt,
        CreateTrigStmt,
        CreateEventTrigStmt,
        AlterEventTrigStmt,
        RuleStmt,
        CreateCastStmt,
        CreateTransformStmt,
        CreatePlangStmt,
        CreateOpClassStmt,
        CreateOpFamilyStmt,
        AlterOpFamilyStmt,
        AlterOperatorStmt,
        CreatePolicyStmt,
        AlterPolicyStmt,
        GrantStmt,
        GrantRoleStmt,
        AlterDefaultPrivilegesStmt,
        CreateRoleStmt,
        AlterRoleStmt,
        AlterRoleSetStmt,
        DropRoleStmt,
        ReassignOwnedStmt,
        DropOwnedStmt,
        SecLabelStmt,
        TransactionStmt,
        VariableSetStmt,
        VariableShowStmt,
        DiscardStmt,
        ConstraintsSetStmt,
        AlterSystemStmt,
        ExplainStmt,
        CopyStmt,
        DoStmt,
        CallStmt,
        CommentStmt,
        TruncateStmt,
        LockStmt,
        VacuumStmt,
        ReindexStmt,
        ClusterStmt,
        DeclareCursorStmt,
        FetchStmt,
        ClosePortalStmt,
        PrepareStmt,
        ExecuteStmt,
        DeallocateStmt,
        ListenStmt,
        UnlistenStmt,
        NotifyStmt,
        LoadStmt,
        CheckPointStmt,
        CreatedbStmt,
        AlterDatabaseStmt,
        AlterDatabaseSetStmt,
        DropdbStmt,
        AlterDatabaseRefreshCollStmt,
        CreateFdwStmt,
        AlterFdwStmt,
        CreateForeignServerStmt,
        AlterForeignServerStmt,
        CreateUserMappingStmt,
        AlterUserMappingStmt,
        DropUserMappingStmt,
        ImportForeignSchemaStmt,
        CreatePublicationStmt,
        AlterPublicationStmt,
        CreateSubscriptionStmt,
        AlterSubscriptionStmt,
        DropSubscriptionStmt,
        CreateStatsStmt,
        AlterStatsStmt,
    )
}

/// Every kind above, which the hand fixtures must each cover.
const KINDS: usize = 73;

const IN_SCOPE: &[&str] = &[
    "DefineStmt",
    "CreateFunctionStmt",
    "AlterFunctionStmt",
    "CreateTrigStmt",
    "CreateEventTrigStmt",
    "AlterEventTrigStmt",
    "RuleStmt",
    "CreateCastStmt",
    "CreateTransformStmt",
    "CreatePlangStmt",
    "CreateOpClassStmt",
    "CreateOpFamilyStmt",
    "AlterOpFamilyStmt",
    "AlterOperatorStmt",
    "CreatePolicyStmt",
    "AlterPolicyStmt",
    "GrantStmt",
    "GrantRoleStmt",
    "AlterDefaultPrivilegesStmt",
    "CreateRoleStmt",
    "AlterRoleStmt",
    "AlterRoleSetStmt",
    "DropRoleStmt",
    "ReassignOwnedStmt",
    "DropOwnedStmt",
    "SecLabelStmt",
    "TransactionStmt",
    "VariableSetStmt",
    "VariableShowStmt",
    "DiscardStmt",
    "ConstraintsSetStmt",
    "AlterSystemStmt",
    "ExplainStmt",
    "CopyStmt",
    "DoStmt",
    "CallStmt",
    "CommentStmt",
    "TruncateStmt",
    "LockStmt",
    "VacuumStmt",
    "ReindexStmt",
    "ClusterStmt",
    "DeclareCursorStmt",
    "FetchStmt",
    "ClosePortalStmt",
    "PrepareStmt",
    "ExecuteStmt",
    "DeallocateStmt",
    "ListenStmt",
    "UnlistenStmt",
    "NotifyStmt",
    "LoadStmt",
    "CheckPointStmt",
    "CreatedbStmt",
    "AlterDatabaseStmt",
    "AlterDatabaseSetStmt",
    "DropdbStmt",
    "AlterDatabaseRefreshCollStmt",
    "CreateFdwStmt",
    "AlterFdwStmt",
    "CreateForeignServerStmt",
    "AlterForeignServerStmt",
    "CreateUserMappingStmt",
    "AlterUserMappingStmt",
    "DropUserMappingStmt",
    "ImportForeignSchemaStmt",
    "CreatePublicationStmt",
    "AlterPublicationStmt",
    "CreateSubscriptionStmt",
    "AlterSubscriptionStmt",
    "DropSubscriptionStmt",
    "CreateStatsStmt",
    "AlterStatsStmt",
];

fn roundtrip(sql: &str) {
    let original = pg_query::parse(sql).unwrap_or_else(|e| panic!("fixture {sql:?}: {e}"));
    for stmt in &original.protobuf.stmts {
        let node = stmt.stmt.as_ref().and_then(|n| n.node.as_ref());
        assert!(node.and_then(kind).is_some(), "fixture out of scope: {sql}");
    }
    diff_deparse_tree(&original.protobuf).unwrap_or_else(|e| {
        let rendered = pg_parser::deparse(&from_oracle(&original.protobuf));
        panic!("{sql}\nrendered {rendered:?}\n{e}")
    });
}

const ROUTINES: &[&str] = &[
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    "CREATE OR REPLACE FUNCTION s.f(IN a int, OUT b text, INOUT c int DEFAULT 1, VARIADIC d int[] = '{}') LANGUAGE plpgsql IMMUTABLE STRICT SECURITY DEFINER LEAKPROOF PARALLEL SAFE COST 10 ROWS 5 SUPPORT s.supp SET search_path TO a, b SET work_mem = 64 RESET ALL AS $$ begin end $$",
    "CREATE FUNCTION f(a int) RETURNS SETOF int STABLE CALLED ON NULL INPUT SECURITY INVOKER NOT LEAKPROOF EXTERNAL SECURITY DEFINER AS 'obj', 'sym' LANGUAGE c WINDOW",
    "CREATE FUNCTION f(int) RETURNS TABLE (a int, b text) VOLATILE RETURNS NULL ON NULL INPUT LANGUAGE sql AS 'x'",
    "CREATE FUNCTION f(int) RETURNS TABLE (a numeric(10, 2)) LANGUAGE sql AS 'x'",
    "CREATE FUNCTION f(a t.c%TYPE) RETURNS SETOF t.c%TYPE TRANSFORM FOR TYPE int, FOR TYPE text LANGUAGE sql SET x FROM CURRENT AS 'x'",
    "CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql RETURN a + 1",
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END",
    "CREATE FUNCTION f() RETURNS void LANGUAGE sql BEGIN ATOMIC END",
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC INSERT INTO t VALUES (1); RETURN 1; END",
    "CREATE PROCEDURE p(a int, INOUT b int) LANGUAGE sql BEGIN ATOMIC UPDATE t SET x = a; END",
    "CREATE OR REPLACE PROCEDURE p() LANGUAGE plpgsql SET TIME ZONE 'UTC' SET TRANSACTION SNAPSHOT 'x' AS $$ begin end $$",
    "CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC COMMIT; ROLLBACK AND CHAIN; SAVEPOINT s; END",
    "ALTER FUNCTION f(int) IMMUTABLE STRICT COST 1 RESTRICT",
    "ALTER PROCEDURE p SECURITY DEFINER SET a TO DEFAULT RESET b",
    "ALTER ROUTINE r(text, VARIADIC int[]) PARALLEL RESTRICTED ROWS 7",
    "CREATE TRIGGER t BEFORE INSERT OR UPDATE OF a, b OR DELETE ON s.tab FOR EACH ROW WHEN (new.a > 1) EXECUTE FUNCTION f(1, 'x', y, 2.5)",
    "CREATE OR REPLACE TRIGGER t AFTER TRUNCATE ON tab FOR EACH STATEMENT EXECUTE PROCEDURE f()",
    "CREATE TRIGGER t INSTEAD OF UPDATE ON v FOR EACH ROW EXECUTE FUNCTION f()",
    "CREATE TRIGGER t AFTER INSERT ON tab REFERENCING NEW TABLE AS n OLD TABLE AS o FOR EACH STATEMENT EXECUTE FUNCTION f()",
    "CREATE CONSTRAINT TRIGGER t AFTER UPDATE ON tab FROM other DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION f()",
    "CREATE CONSTRAINT TRIGGER t AFTER DELETE ON tab NOT DEFERRABLE FOR EACH ROW EXECUTE FUNCTION f()",
    "CREATE EVENT TRIGGER e ON ddl_command_start WHEN tag IN ('CREATE TABLE', 'DROP TABLE') AND x IN ('y') EXECUTE FUNCTION f()",
    "CREATE EVENT TRIGGER e ON sql_drop EXECUTE PROCEDURE f()",
    "ALTER EVENT TRIGGER e ENABLE",
    "ALTER EVENT TRIGGER e ENABLE REPLICA",
    "ALTER EVENT TRIGGER e ENABLE ALWAYS",
    "ALTER EVENT TRIGGER e DISABLE",
    "CREATE RULE r AS ON SELECT TO t DO INSTEAD SELECT * FROM u",
    "CREATE OR REPLACE RULE r AS ON INSERT TO t WHERE new.a > 1 DO ALSO (INSERT INTO log VALUES (new.a); NOTIFY t; DELETE FROM x WHERE y = new.a)",
    "CREATE RULE r AS ON UPDATE TO t DO INSTEAD NOTHING",
    "CREATE RULE r AS ON DELETE TO t DO UPDATE u SET a = old.a",
    "CREATE CAST (int AS text) WITH FUNCTION f(int) AS ASSIGNMENT",
    "CREATE CAST (s.t AS u) WITHOUT FUNCTION AS IMPLICIT",
    "CREATE CAST (a AS b) WITH INOUT",
    "CREATE TRANSFORM FOR int LANGUAGE plpgsql (FROM SQL WITH FUNCTION f(internal), TO SQL WITH FUNCTION g(internal))",
    "CREATE OR REPLACE TRANSFORM FOR t LANGUAGE l (TO SQL WITH FUNCTION g(internal), FROM SQL WITH FUNCTION f(internal))",
    "CREATE TRANSFORM FOR t LANGUAGE l (TO SQL WITH FUNCTION g)",
    "CREATE LANGUAGE l HANDLER h",
    "CREATE OR REPLACE TRUSTED PROCEDURAL LANGUAGE l HANDLER s.h INLINE s.i VALIDATOR v",
    "CREATE OPERATOR CLASS c DEFAULT FOR TYPE int USING btree FAMILY f AS OPERATOR 1 <, OPERATOR 2 s.< (int, int) FOR ORDER BY s.fam, FUNCTION 1 f(int, int), FUNCTION 2 (int, int) g(internal), STORAGE text",
    "CREATE OPERATOR CLASS s.c FOR TYPE t USING gist AS OPERATOR 3 && FOR SEARCH, FUNCTION 1 f",
    "CREATE OPERATOR FAMILY s.f USING hash",
    "ALTER OPERATOR FAMILY f USING btree ADD OPERATOR 1 < (int, bigint), FUNCTION 1 (int, bigint) cmp(int, bigint)",
    "ALTER OPERATOR FAMILY f USING btree DROP OPERATOR 1 (int, bigint), FUNCTION 1 (int, bigint)",
    "ALTER OPERATOR === (int, int) SET (RESTRICT = eqsel, JOIN = NONE, COMMUTATOR = OPERATOR(s.===), HASHES, MERGES = false)",
    "ALTER OPERATOR s.@@ (NONE, int) SET (restrict = NONE)",
    "CREATE AGGREGATE a(*) (sfunc = f, stype = int)",
    "CREATE OR REPLACE AGGREGATE s.a(int, VARIADIC text[]) (sfunc = f, stype = int, initcond = '0', parallel = safe, sortop = OPERATOR(>), msfunc = m, finalfunc_modify = read_only)",
    "CREATE AGGREGATE a(ORDER BY int) (sfunc = f, stype = int, hypothetical)",
    "CREATE AGGREGATE a(float8 ORDER BY int, text) (sfunc = f, stype = int)",
    "CREATE AGGREGATE a(VARIADIC \"any\" ORDER BY VARIADIC \"any\") (sfunc = f, stype = int)",
    "CREATE AGGREGATE a (basetype = int, sfunc = f, stype = int, initcond = 0, \"sortop\" = >)",
    "CREATE OPERATOR === (procedure = f, leftarg = int, rightarg = int, commutator = ===, negator = OPERATOR(s.!~), restrict = eqsel, hashes)",
    "CREATE OPERATOR s.@@ (function = f, rightarg = text)",
];

const SECURITY: &[&str] = &[
    "CREATE POLICY p ON t",
    "CREATE POLICY p ON s.t AS RESTRICTIVE FOR SELECT TO a, CURRENT_USER, PUBLIC USING (owner = current_user)",
    "CREATE POLICY p ON t AS PERMISSIVE FOR INSERT TO SESSION_USER WITH CHECK (a > 0)",
    "CREATE POLICY p ON t FOR UPDATE USING (true) WITH CHECK (false)",
    "CREATE POLICY p ON t FOR DELETE TO CURRENT_ROLE USING (a IN (SELECT b FROM u))",
    "ALTER POLICY p ON t TO a, b USING (x) WITH CHECK (y)",
    "ALTER POLICY p ON t USING (x)",
    "GRANT SELECT, INSERT (a, b), UPDATE, REFERENCES (c), TRUNCATE, TRIGGER, MAINTAIN ON t, s.u TO a, GROUP b, PUBLIC WITH GRANT OPTION GRANTED BY CURRENT_USER",
    "GRANT ALL ON TABLE t TO a",
    "GRANT ALL PRIVILEGES (a, b) ON t TO a",
    "GRANT USAGE ON SEQUENCE s TO a",
    "GRANT USAGE ON FOREIGN DATA WRAPPER w, x TO a",
    "GRANT USAGE ON FOREIGN SERVER s TO a",
    "GRANT EXECUTE ON FUNCTION f(int, text), g TO a",
    "GRANT EXECUTE ON PROCEDURE p() TO a",
    "GRANT EXECUTE ON ROUTINE r(OUT int, IN text) TO a",
    "GRANT CREATE, CONNECT, TEMPORARY, TEMP ON DATABASE d TO a",
    "GRANT USAGE ON DOMAIN s.d TO a",
    "GRANT USAGE ON LANGUAGE plpgsql TO a",
    "GRANT SELECT, UPDATE ON LARGE OBJECT 1, 2.5 TO a",
    "GRANT SET, ALTER SYSTEM ON PARAMETER work_mem, a.b, \"x.y\" TO a",
    "GRANT CREATE, USAGE ON SCHEMA s, t TO a",
    "GRANT CREATE ON TABLESPACE ts TO a",
    "GRANT USAGE ON TYPE s.t TO a",
    "GRANT SELECT ON ALL TABLES IN SCHEMA s, t TO a",
    "GRANT USAGE ON ALL SEQUENCES IN SCHEMA s TO a",
    "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA s TO a",
    "GRANT EXECUTE ON ALL PROCEDURES IN SCHEMA s TO a",
    "GRANT EXECUTE ON ALL ROUTINES IN SCHEMA s TO a",
    "REVOKE SELECT ON t FROM a",
    "REVOKE GRANT OPTION FOR ALL ON t FROM a, b GRANTED BY c CASCADE",
    "REVOKE ALL ON SCHEMA s FROM PUBLIC RESTRICT",
    "GRANT a, b TO c, d",
    "GRANT a TO b WITH ADMIN OPTION, INHERIT TRUE, SET FALSE GRANTED BY CURRENT_ROLE",
    "REVOKE a FROM b",
    "REVOKE ADMIN OPTION FOR a FROM b GRANTED BY c CASCADE",
    "REVOKE INHERIT OPTION FOR a FROM b",
    "ALTER DEFAULT PRIVILEGES IN SCHEMA s, t FOR ROLE a, b GRANT SELECT ON TABLES TO c WITH GRANT OPTION",
    "ALTER DEFAULT PRIVILEGES FOR USER a REVOKE GRANT OPTION FOR EXECUTE ON FUNCTIONS FROM b CASCADE",
    "ALTER DEFAULT PRIVILEGES REVOKE ALL ON SEQUENCES FROM a",
    "ALTER DEFAULT PRIVILEGES GRANT USAGE ON TYPES TO a",
    "ALTER DEFAULT PRIVILEGES GRANT USAGE ON SCHEMAS TO a",
    "ALTER DEFAULT PRIVILEGES GRANT EXECUTE ON ROUTINES TO a",
    "CREATE ROLE r",
    "CREATE ROLE r WITH SUPERUSER NOCREATEDB CREATEROLE NOINHERIT LOGIN NOREPLICATION BYPASSRLS CONNECTION LIMIT -1 PASSWORD 'x' VALID UNTIL 'infinity' IN ROLE a, b IN GROUP c ROLE d ADMIN e USER f SYSID 5",
    "CREATE USER u ENCRYPTED PASSWORD 'x' NOSUPERUSER CREATEDB INHERIT NOLOGIN REPLICATION NOBYPASSRLS NOCREATEROLE",
    "CREATE GROUP g PASSWORD NULL",
    "CREATE ROLE \"current_user\"",
    "ALTER ROLE r WITH NOLOGIN CONNECTION LIMIT 3",
    "ALTER USER CURRENT_USER PASSWORD NULL",
    "ALTER ROLE SESSION_USER",
    "ALTER GROUP g ADD USER a, b",
    "ALTER GROUP g DROP USER a",
    "ALTER ROLE r SET search_path TO a, b",
    "ALTER ROLE ALL IN DATABASE d RESET ALL",
    "ALTER USER CURRENT_ROLE IN DATABASE d SET x FROM CURRENT",
    "ALTER ROLE r SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
    "ALTER ROLE r RESET timezone",
    "DROP ROLE a, b",
    "DROP USER IF EXISTS a",
    "DROP GROUP g",
    "REASSIGN OWNED BY a, CURRENT_USER TO b",
    "DROP OWNED BY a",
    "DROP OWNED BY a, b CASCADE",
    "SECURITY LABEL ON TABLE t IS 'x'",
    "SECURITY LABEL FOR selinux ON COLUMN t.c IS NULL",
    "SECURITY LABEL FOR 'p' ON ROLE r IS 'l'",
    "SECURITY LABEL ON SCHEMA s IS 'l'",
    "SECURITY LABEL ON TYPE int IS 'l'",
    "SECURITY LABEL ON DOMAIN d IS 'l'",
    "SECURITY LABEL ON AGGREGATE a(*) IS 'l'",
    "SECURITY LABEL ON FUNCTION f(int) IS 'l'",
    "SECURITY LABEL ON PROCEDURE p IS 'l'",
    "SECURITY LABEL ON ROUTINE r() IS 'l'",
    "SECURITY LABEL ON LARGE OBJECT 5 IS 'l'",
    "SECURITY LABEL ON MATERIALIZED VIEW m IS 'l'",
    "SECURITY LABEL ON EVENT TRIGGER e IS 'l'",
];

const UTILITY: &[&str] = &[
    "BEGIN",
    "BEGIN WORK ISOLATION LEVEL READ COMMITTED, READ ONLY NOT DEFERRABLE",
    "START TRANSACTION ISOLATION LEVEL REPEATABLE READ READ WRITE, DEFERRABLE",
    "START TRANSACTION ISOLATION LEVEL READ UNCOMMITTED",
    "COMMIT",
    "COMMIT AND CHAIN",
    "END TRANSACTION AND NO CHAIN",
    "ROLLBACK AND CHAIN",
    "ABORT",
    "SAVEPOINT s",
    "RELEASE s",
    "RELEASE SAVEPOINT s",
    "ROLLBACK TO s",
    "ROLLBACK WORK TO SAVEPOINT s",
    "PREPARE TRANSACTION 'g'",
    "COMMIT PREPARED 'g'",
    "ROLLBACK PREPARED ''",
    "SET a = 1",
    "SET LOCAL a.b TO 'x', 2.5, -3, on, true, DEFAULT_x",
    "SET SESSION a TO DEFAULT",
    "SET a FROM CURRENT",
    "SET TIME ZONE 'UTC'",
    "SET TIME ZONE LOCAL",
    "SET TIME ZONE DEFAULT",
    "SET TIME ZONE INTERVAL '+00:00' HOUR TO MINUTE",
    "SET TIME ZONE INTERVAL(3) '1'",
    "SET TIME ZONE INTERVAL '1' HOUR",
    "SET TIME ZONE -7",
    "SET SCHEMA 'public'",
    "SET NAMES 'UTF8'",
    "SET NAMES",
    "SET ROLE r",
    "SET ROLE NONE",
    "SET SESSION AUTHORIZATION 'u'",
    "SET SESSION AUTHORIZATION DEFAULT",
    "SET XML OPTION DOCUMENT",
    "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ ONLY",
    "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
    "SET TRANSACTION SNAPSHOT '00000003-0000001B-1'",
    "SET \"select\" TO 1",
    "SET session TO 1",
    "RESET a",
    "RESET TIME ZONE",
    "RESET TRANSACTION ISOLATION LEVEL",
    "RESET SESSION AUTHORIZATION",
    "RESET ALL",
    "SHOW a.b",
    "SHOW TIME ZONE",
    "SHOW TRANSACTION ISOLATION LEVEL",
    "SHOW SESSION AUTHORIZATION",
    "SHOW ALL",
    "DISCARD ALL",
    "DISCARD PLANS",
    "DISCARD SEQUENCES",
    "DISCARD TEMPORARY",
    "SET CONSTRAINTS ALL DEFERRED",
    "SET CONSTRAINTS s.c, d IMMEDIATE",
    "ALTER SYSTEM SET a = 'x'",
    "ALTER SYSTEM SET a TO DEFAULT",
    "ALTER SYSTEM RESET a",
    "ALTER SYSTEM RESET ALL",
    "EXPLAIN SELECT 1",
    "EXPLAIN ANALYZE VERBOSE SELECT 1",
    "EXPLAIN (ANALYZE true, FORMAT json, costs off, buffers, verbose 1) INSERT INTO t VALUES (1)",
    "EXPLAIN UPDATE t SET a = 1",
    "EXPLAIN DELETE FROM t",
    "EXPLAIN MERGE INTO t USING u ON t.a = u.a WHEN MATCHED THEN DELETE",
    "EXPLAIN DECLARE c CURSOR FOR SELECT 1",
    "EXPLAIN EXECUTE p(1)",
    "COPY t FROM STDIN",
    "COPY s.t (a, b) TO STDOUT",
    "COPY t FROM '/tmp/x' WITH (FORMAT csv, HEADER true, DELIMITER ',', NULL '', FORCE_QUOTE *, FORCE_NOT_NULL (a, b), ON_ERROR ignore, DEFAULT '\\D', freeze, log_verbosity verbose)",
    "COPY t FROM PROGRAM 'cat x' WHERE a > 1",
    "COPY BINARY t TO 'f' USING DELIMITERS '|'",
    "COPY t FROM STDIN WITH CSV HEADER DELIMITER AS ';' NULL 'n' QUOTE '\"' ESCAPE '\\' FORCE NOT NULL a FORCE NULL b ENCODING 'utf8' FREEZE",
    "COPY t TO STDOUT CSV FORCE QUOTE *",
    "COPY (SELECT 1) TO STDOUT",
    "COPY (INSERT INTO t VALUES (1) RETURNING a) TO PROGRAM 'x' (FORMAT text)",
    "DO 'begin end'",
    "DO LANGUAGE plpgsql $$ begin end $$",
    "CALL p()",
    "CALL s.p(1, a => 2, VARIADIC ARRAY[3])",
    "COMMENT ON TABLE s.t IS 'x'",
    "COMMENT ON COLUMN t.c IS NULL",
    "COMMENT ON SEQUENCE s IS 'x'",
    "COMMENT ON VIEW v IS 'x'",
    "COMMENT ON MATERIALIZED VIEW v IS 'x'",
    "COMMENT ON INDEX i IS 'x'",
    "COMMENT ON FOREIGN TABLE f IS 'x'",
    "COMMENT ON COLLATION c IS 'x'",
    "COMMENT ON CONVERSION c IS 'x'",
    "COMMENT ON STATISTICS s IS 'x'",
    "COMMENT ON TEXT SEARCH PARSER p IS 'x'",
    "COMMENT ON TEXT SEARCH DICTIONARY d IS 'x'",
    "COMMENT ON TEXT SEARCH TEMPLATE t IS 'x'",
    "COMMENT ON TEXT SEARCH CONFIGURATION c IS 'x'",
    "COMMENT ON ACCESS METHOD a IS 'x'",
    "COMMENT ON EVENT TRIGGER e IS 'x'",
    "COMMENT ON EXTENSION e IS 'x'",
    "COMMENT ON FOREIGN DATA WRAPPER w IS 'x'",
    "COMMENT ON PROCEDURAL LANGUAGE l IS 'x'",
    "COMMENT ON PUBLICATION p IS 'x'",
    "COMMENT ON SCHEMA s IS 'x'",
    "COMMENT ON SERVER s IS 'x'",
    "COMMENT ON DATABASE d IS 'x'",
    "COMMENT ON ROLE r IS 'x'",
    "COMMENT ON SUBSCRIPTION s IS 'x'",
    "COMMENT ON TABLESPACE t IS 'x'",
    "COMMENT ON TYPE int[] IS 'x'",
    "COMMENT ON DOMAIN d IS 'x'",
    "COMMENT ON AGGREGATE a(*) IS 'x'",
    "COMMENT ON AGGREGATE a(int ORDER BY text) IS 'x'",
    "COMMENT ON FUNCTION f(int, OUT text) IS 'x'",
    "COMMENT ON OPERATOR + (int, int) IS 'x'",
    "COMMENT ON OPERATOR s.- (NONE, int) IS 'x'",
    "COMMENT ON CONSTRAINT c ON s.t IS 'x'",
    "COMMENT ON CONSTRAINT c ON DOMAIN s.d IS 'x'",
    "COMMENT ON POLICY p ON t IS 'x'",
    "COMMENT ON RULE r ON t IS 'x'",
    "COMMENT ON TRIGGER g ON s.t IS 'x'",
    "COMMENT ON PROCEDURE p(int) IS 'x'",
    "COMMENT ON ROUTINE r IS 'x'",
    "COMMENT ON TRANSFORM FOR int LANGUAGE l IS 'x'",
    "COMMENT ON OPERATOR CLASS s.c USING btree IS 'x'",
    "COMMENT ON OPERATOR FAMILY f USING hash IS 'x'",
    "COMMENT ON LARGE OBJECT 42 IS 'x'",
    "COMMENT ON CAST (int AS text) IS 'x'",
    "TRUNCATE t",
    "TRUNCATE TABLE ONLY a, b *, c RESTART IDENTITY CASCADE",
    "TRUNCATE t CONTINUE IDENTITY RESTRICT",
    "LOCK t",
    "LOCK TABLE ONLY a, b IN ACCESS SHARE MODE NOWAIT",
    "LOCK a IN ROW SHARE MODE",
    "LOCK a IN ROW EXCLUSIVE MODE",
    "LOCK a IN SHARE UPDATE EXCLUSIVE MODE",
    "LOCK a IN SHARE MODE",
    "LOCK a IN SHARE ROW EXCLUSIVE MODE",
    "LOCK a IN EXCLUSIVE MODE",
    "VACUUM",
    "VACUUM FULL FREEZE VERBOSE ANALYZE t (a, b), s.u",
    "VACUUM (FULL, PARALLEL 4, INDEX_CLEANUP auto, SKIP_LOCKED false, BUFFER_USAGE_LIMIT '1MB') t",
    "ANALYZE",
    "ANALYSE VERBOSE t (a)",
    "ANALYZE (SKIP_LOCKED, verbose) t, u",
    "REINDEX TABLE t",
    "REINDEX (VERBOSE, TABLESPACE ts) INDEX CONCURRENTLY s.i",
    "REINDEX SCHEMA CONCURRENTLY s",
    "REINDEX SYSTEM",
    "REINDEX DATABASE d",
    "CLUSTER",
    "CLUSTER VERBOSE",
    "CLUSTER t",
    "CLUSTER VERBOSE s.t USING i",
    "CLUSTER i ON t",
    "CLUSTER (VERBOSE) t USING i",
    "CLUSTER (verbose false)",
    "DECLARE c CURSOR FOR SELECT 1",
    "DECLARE c BINARY INSENSITIVE NO SCROLL CURSOR WITH HOLD FOR SELECT 1",
    "DECLARE c ASENSITIVE SCROLL CURSOR WITHOUT HOLD FOR SELECT * FROM t",
    "FETCH c",
    "FETCH FROM c",
    "FETCH NEXT IN c",
    "FETCH PRIOR c",
    "FETCH FIRST c",
    "FETCH LAST c",
    "FETCH ABSOLUTE -2 c",
    "FETCH RELATIVE 3 FROM c",
    "FETCH 5 c",
    "FETCH -5 c",
    "FETCH ALL c",
    "FETCH FORWARD c",
    "FETCH FORWARD 7 c",
    "FETCH FORWARD ALL c",
    "FETCH BACKWARD c",
    "FETCH BACKWARD 2 c",
    "FETCH BACKWARD ALL IN c",
    "MOVE ABSOLUTE 2147483647 c",
    "MOVE BACKWARD -2147483647 c",
    "CLOSE c",
    "CLOSE ALL",
    "PREPARE p AS SELECT 1",
    "PREPARE p (int, text[]) AS INSERT INTO t VALUES ($1, $2)",
    "PREPARE p AS UPDATE t SET a = $1",
    "PREPARE p AS DELETE FROM t",
    "PREPARE p AS MERGE INTO t USING u ON true WHEN MATCHED THEN DO NOTHING",
    "EXECUTE p",
    "EXECUTE p(1, 'x', a + b)",
    "DEALLOCATE p",
    "DEALLOCATE PREPARE p",
    "DEALLOCATE ALL",
    "LISTEN c",
    "UNLISTEN c",
    "UNLISTEN *",
    "NOTIFY c",
    "NOTIFY c, 'payload'",
    "LOAD 'lib'",
    "CHECKPOINT",
    "CREATE DATABASE d",
    "CREATE DATABASE d WITH OWNER = a TEMPLATE template0 ENCODING 'UTF8' LOCATION = DEFAULT TABLESPACE ts CONNECTION LIMIT = 5 is_template = true allow_connections false strategy = wal_log locale_provider = icu oid = 1.5",
    "ALTER DATABASE d WITH CONNECTION LIMIT 1",
    "ALTER DATABASE d ALLOW_CONNECTIONS false",
    "ALTER DATABASE d SET TABLESPACE ts",
    "ALTER DATABASE d SET a TO 'x'",
    "ALTER DATABASE d RESET ALL",
    "ALTER DATABASE d SET TIME ZONE 'UTC'",
    "DROP DATABASE d",
    "DROP DATABASE IF EXISTS d WITH (FORCE)",
    "DROP DATABASE d (FORCE, FORCE)",
    "ALTER DATABASE d REFRESH COLLATION VERSION",
    "CREATE FOREIGN DATA WRAPPER w",
    "CREATE FOREIGN DATA WRAPPER w HANDLER s.h NO VALIDATOR OPTIONS (a 'b', \"select\" 'c')",
    "ALTER FOREIGN DATA WRAPPER w NO HANDLER VALIDATOR v",
    "ALTER FOREIGN DATA WRAPPER w OPTIONS (ADD a 'b', SET c 'd', DROP e, f 'g')",
    "ALTER FOREIGN DATA WRAPPER w HANDLER h OPTIONS (DROP a)",
    "CREATE SERVER s FOREIGN DATA WRAPPER w",
    "CREATE SERVER IF NOT EXISTS s TYPE 't' VERSION '1' FOREIGN DATA WRAPPER w OPTIONS (host 'h')",
    "ALTER SERVER s VERSION '2'",
    "ALTER SERVER s VERSION NULL OPTIONS (SET host 'x')",
    "ALTER SERVER s OPTIONS (DROP host)",
    "CREATE USER MAPPING FOR u SERVER s",
    "CREATE USER MAPPING IF NOT EXISTS FOR USER SERVER s OPTIONS (user 'u', password 'p')",
    "CREATE USER MAPPING FOR PUBLIC SERVER s",
    "ALTER USER MAPPING FOR CURRENT_ROLE SERVER s OPTIONS (SET password 'x')",
    "DROP USER MAPPING FOR u SERVER s",
    "DROP USER MAPPING IF EXISTS FOR SESSION_USER SERVER s",
    "IMPORT FOREIGN SCHEMA r FROM SERVER s INTO l",
    "IMPORT FOREIGN SCHEMA r LIMIT TO (a, b) FROM SERVER s INTO l OPTIONS (x 'y')",
    "IMPORT FOREIGN SCHEMA r EXCEPT (ONLY a) FROM SERVER s INTO l",
    "CREATE PUBLICATION p",
    "CREATE PUBLICATION p FOR ALL TABLES WITH (publish = 'insert, update', publish_via_partition_root = true)",
    "CREATE PUBLICATION p FOR TABLE a, ONLY b (x, y) WHERE (x > 1), s.c *, TABLES IN SCHEMA s, CURRENT_SCHEMA, t",
    "CREATE PUBLICATION p FOR TABLES IN SCHEMA CURRENT_SCHEMA, s, TABLE t",
    "ALTER PUBLICATION p SET (publish = 'insert')",
    "ALTER PUBLICATION p ADD TABLE a, b",
    "ALTER PUBLICATION p SET TABLES IN SCHEMA s",
    "ALTER PUBLICATION p DROP TABLE a WHERE (a = 1)",
    "CREATE SUBSCRIPTION s CONNECTION 'dbname=x' PUBLICATION a, b",
    "CREATE SUBSCRIPTION s CONNECTION 'c' PUBLICATION a WITH (connect = false, slot_name = NONE, enabled, streaming = parallel)",
    "ALTER SUBSCRIPTION s SET (slot_name = 'x')",
    "ALTER SUBSCRIPTION s CONNECTION 'c'",
    "ALTER SUBSCRIPTION s REFRESH PUBLICATION",
    "ALTER SUBSCRIPTION s REFRESH PUBLICATION WITH (copy_data = false)",
    "ALTER SUBSCRIPTION s ADD PUBLICATION a, b WITH (refresh = false)",
    "ALTER SUBSCRIPTION s DROP PUBLICATION a",
    "ALTER SUBSCRIPTION s SET PUBLICATION a",
    "ALTER SUBSCRIPTION s ENABLE",
    "ALTER SUBSCRIPTION s DISABLE",
    "ALTER SUBSCRIPTION s SKIP (lsn = '0/12345')",
    "DROP SUBSCRIPTION s",
    "DROP SUBSCRIPTION IF EXISTS s CASCADE",
    "CREATE STATISTICS s ON a, b FROM t",
    "CREATE STATISTICS IF NOT EXISTS s.st (ndistinct, dependencies) ON a, (b + 1), lower(c) FROM s.t",
    "CREATE STATISTICS ON (a * 2), b FROM t",
    "ALTER STATISTICS s SET STATISTICS 100",
    "ALTER STATISTICS IF EXISTS s.t SET STATISTICS -1",
    "ALTER STATISTICS s SET STATISTICS DEFAULT",
];

#[test]
fn routines_roundtrip() {
    ROUTINES.iter().copied().for_each(roundtrip);
}

#[test]
fn security_roundtrip() {
    SECURITY.iter().copied().for_each(roundtrip);
}

#[test]
fn utility_roundtrip() {
    UTILITY.iter().copied().for_each(roundtrip);
}

#[test]
fn fixtures_cover_every_kind() {
    let mut seen = std::collections::BTreeSet::new();
    for sql in ROUTINES.iter().chain(SECURITY).chain(UTILITY) {
        for stmt in pg_query::parse(sql).expect("fixture").protobuf.stmts {
            if let Some(name) = stmt.stmt.and_then(|n| n.node).as_ref().and_then(kind) {
                seen.insert(name);
            }
        }
    }
    assert_eq!(seen.len(), KINDS, "kinds covered: {seen:?}");
}

/// Per-kind counts of one sweep: (statements, round trips, deferred).
#[derive(Default)]
struct Sweep {
    kinds: BTreeMap<&'static str, (usize, usize, usize)>,
    /// Routines with a SQL-standard body (RETURN or BEGIN ATOMIC): (seen, round trips).
    bodies: (usize, usize),
    failures: Vec<String>,
    deferred: Vec<String>,
}

/// Whether the tree holds a statement that another slice renders, such as
/// EXPLAIN CREATE TABLE AS (V2-1a). Those fail closed until that slice lands.
fn holds_other_statement(stmt: &o::RawStmt) -> bool {
    let tree = serde_json::to_value(stmt).expect("tree serializes");
    let mut work = vec![&tree];
    while let Some(value) = work.pop() {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    let in_scope = matches!(
                        key.as_str(),
                        "SelectStmt"
                            | "InsertStmt"
                            | "UpdateStmt"
                            | "DeleteStmt"
                            | "MergeStmt"
                            | "ReturnStmt"
                            | "RawStmt"
                    ) || IN_SCOPE.contains(&key.as_str());
                    if key.ends_with("Stmt") && key.starts_with(char::is_uppercase) && !in_scope {
                        return true;
                    }
                    work.push(child);
                }
            }
            serde_json::Value::Array(items) => work.extend(items),
            _ => {}
        }
    }
    false
}

impl Sweep {
    fn statement(&mut self, sql: &str, stmt: &o::RawStmt, version: i32) {
        let Some(name) = stmt
            .stmt
            .as_ref()
            .and_then(|n| n.node.as_ref())
            .and_then(kind)
        else {
            return;
        };
        let tree = o::ParseResult {
            version,
            stmts: vec![stmt.clone()],
        };
        let body = matches!(
            stmt.stmt.as_ref().and_then(|n| n.node.as_ref()),
            Some(o::node::Node::CreateFunctionStmt(f)) if f.sql_body.is_some()
        );
        self.bodies.0 += usize::from(body);
        let entry = self.kinds.entry(name).or_default();
        entry.0 += 1;
        match diff_deparse_tree(&tree) {
            Ok(()) => {
                entry.1 += 1;
                self.bodies.1 += usize::from(body);
            }
            Err(error)
                if error.starts_with("pg_parser::deparse failed: unsupported")
                    && holds_other_statement(stmt) =>
            {
                entry.2 += 1;
                self.deferred
                    .push(format!("{name}: {error}\n  {}", sql.trim()));
            }
            Err(error) => self
                .failures
                .push(format!("{name}: {error}\n  {}", sql.trim())),
        }
    }

    /// Split like the regress files need: whole-file parser split first;
    /// else scanner units, with a BEGIN ATOMIC unit extended until it parses.
    fn text(&mut self, text: &str) {
        let units: Vec<&str> = match pg_query::split_with_parser(text) {
            Ok(units) => units,
            Err(_) => pg_query::split_with_scanner(text).unwrap_or_default(),
        };
        let offset = |unit: &str| unit.as_ptr() as usize - text.as_ptr() as usize;
        let mut index = 0;
        while index < units.len() {
            let start = offset(units[index]);
            let mut end = start + units[index].len();
            let mut parsed = pg_query::parse(&text[start..end]);
            if parsed.is_err() && text[start..end].to_ascii_lowercase().contains("atomic") {
                for (next, unit) in units.iter().enumerate().skip(index + 1).take(63) {
                    end = offset(unit) + unit.len();
                    if let Ok(tree) = pg_query::parse(&text[start..end]) {
                        parsed = Ok(tree);
                        index = next;
                        break;
                    }
                }
            }
            if let Ok(tree) = parsed {
                for stmt in &tree.protobuf.stmts {
                    self.statement(&text[start..end], stmt, tree.protobuf.version);
                }
            }
            index += 1;
        }
    }

    fn files(&mut self, root: &Path, skip: &[&str]) -> usize {
        let mut pending = vec![root.to_path_buf()];
        let mut files = Vec::new();
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                if skip.iter().any(|name| path.ends_with(name)) {
                    continue;
                }
                for entry in fs::read_dir(&path).expect("read corpus directory") {
                    pending.push(entry.expect("corpus entry").path());
                }
            } else if path.extension().is_some_and(|ext| ext == "sql") {
                files.push(path);
            }
        }
        files.sort();
        for file in &files {
            // A few regress files are not UTF-8 (the encoding tests).
            if let Ok(text) = fs::read_to_string(file) {
                self.text(&text);
            }
        }
        files.len()
    }

    fn report(&self, name: &str) -> usize {
        let (total, passed, deferred) = self
            .kinds
            .values()
            .fold((0, 0, 0), |(t, p, d), (kt, kp, kd)| {
                (t + kt, p + kp, d + kd)
            });
        eprintln!(
            "deparse_ddl_rsu[{name}]: {passed}/{total} statements round-trip, \
             {deferred} deferred (hold another slice's statement), {} kinds",
            self.kinds.len()
        );
        eprintln!(
            "  routines with a RETURN or BEGIN ATOMIC body: {}/{}",
            self.bodies.1, self.bodies.0
        );
        for (kind, (total, passed, deferred)) in &self.kinds {
            eprintln!("  {kind}: {passed}/{total} (deferred {deferred})");
        }
        if std::env::var_os("PG_PARSER_DEPARSE_DEFERRED").is_some() {
            for deferred in &self.deferred {
                eprintln!("DEFERRED {deferred}");
            }
        }
        for failure in self.failures.iter().take(40) {
            eprintln!("FAIL {failure}");
        }
        assert!(
            self.failures.is_empty(),
            "{} failures in {name}",
            self.failures.len()
        );
        assert_eq!(
            deferred, 0,
            "{deferred} deferred statements remain in {name}"
        );
        total
    }
}

fn on_big_stack(f: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(256 * 1024 * 1024)
            .spawn_scoped(scope, f)
            .expect("start sweep thread")
            .join()
            .expect("sweep thread panicked")
    });
}

#[test]
fn corpus_statements_roundtrip() {
    on_big_stack(|| {
        let mut sweep = Sweep::default();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
        assert!(sweep.files(&root, &["negative"]) > 0);
        assert!(sweep.report("corpus") > 0);
    });
}

/// Every in-scope statement of the PostgreSQL 17.4 regression suite, when
/// `PG17_REGRESS_DIR` names the output of `scripts/fetch-pg17-regress.sh
/// strip` (the files are not in this repository).
#[test]
fn regress_statements_roundtrip() {
    let Some(dir) = std::env::var_os("PG17_REGRESS_DIR").map(PathBuf::from) else {
        eprintln!("PG17_REGRESS_DIR is unset: skipped");
        return;
    };
    on_big_stack(move || {
        let mut sweep = Sweep::default();
        assert!(sweep.files(&dir, &[]) > 0);
        assert!(sweep.report("regress") > 0);
    });
}

const LIMIT: usize = 1024;

fn native(sql: &str) -> p::ParseResult {
    from_oracle(&pg_query::parse(sql).expect("fixture").protobuf)
}

fn root(tree: &mut p::ParseResult) -> &mut N {
    tree.stmts[0]
        .stmt
        .as_deref_mut()
        .and_then(|n| n.node.as_mut())
        .expect("statement")
}

fn node(kind: N) -> p::Node {
    p::Node { node: Some(kind) }
}

fn statement(kind: N) -> p::ParseResult {
    p::ParseResult {
        version: 170004,
        stmts: vec![p::RawStmt {
            stmt: Some(Box::new(node(kind))),
            ..p::RawStmt::default()
        }],
    }
}

/// `NOT NOT ... NULL`: an expression `depth` edges deep.
fn expression(depth: usize) -> p::Node {
    let mut expr = node(N::AConst(p::AConst {
        isnull: true,
        ..p::AConst::default()
    }));
    for _ in 0..depth {
        expr = node(N::BoolExpr(Box::new(p::BoolExpr {
            boolop: p::BoolExprType::NotExpr as i32,
            args: vec![expr],
            ..p::BoolExpr::default()
        })));
    }
    expr
}

/// The statement node of `sql`.
fn statement_of(sql: &str) -> N {
    let mut tree = native(sql);
    std::mem::replace(root(&mut tree), N::List(p::List::default()))
}

/// `stmt` as the only BEGIN ATOMIC statement of `levels` nested routines:
/// `stmt` is `levels` edges deep.
fn in_atomic(stmt: N, levels: usize) -> p::ParseResult {
    let N::CreateFunctionStmt(empty) =
        statement_of("CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC END")
    else {
        panic!("procedure fixture");
    };
    let mut stmt = stmt;
    for _ in 0..levels {
        let body = node(N::List(p::List {
            items: vec![node(N::List(p::List {
                items: vec![node(stmt)],
            }))],
        }));
        stmt = N::CreateFunctionStmt(Box::new(p::CreateFunctionStmt {
            sql_body: Some(Box::new(body)),
            ..(*empty).clone()
        }));
    }
    statement(stmt)
}

/// `depth` routines, each the only statement of the BEGIN ATOMIC body of
/// the one before: the innermost is `depth` edges deep.
fn nested_atomic(depth: usize) -> p::ParseResult {
    in_atomic(
        statement_of("CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC END"),
        depth,
    )
}

/// `CREATE POLICY ... USING (expr)` with the expression `depth - 1` deep.
fn deep_policy(depth: usize) -> p::ParseResult {
    let mut tree = native("CREATE POLICY p ON t USING (true)");
    let N::CreatePolicyStmt(policy) = root(&mut tree) else {
        panic!("policy fixture");
    };
    policy.qual = Some(Box::new(expression(depth - 1)));
    tree
}

/// `EXPLAIN DECLARE c CURSOR FOR SELECT expr`, the expression ending
/// `depth` edges below the EXPLAIN.
fn deep_explain(depth: usize) -> p::ParseResult {
    let mut tree = native("EXPLAIN (COSTS OFF) DECLARE c CURSOR FOR SELECT NULL");
    let N::ExplainStmt(explain) = root(&mut tree) else {
        panic!("explain fixture");
    };
    let Some(N::DeclareCursorStmt(cursor)) =
        explain.query.as_deref_mut().and_then(|n| n.node.as_mut())
    else {
        panic!("cursor fixture");
    };
    let Some(N::SelectStmt(select)) = cursor.query.as_deref_mut().and_then(|n| n.node.as_mut())
    else {
        panic!("select fixture");
    };
    let Some(N::ResTarget(target)) = select.target_list[0].node.as_mut() else {
        panic!("target fixture");
    };
    // EXPLAIN -> DECLARE -> SELECT -> target -> expression is 4 edges.
    target.val = Some(Box::new(expression(depth - 4)));
    tree
}

/// `COMMENT ON FUNCTION f(numeric(expr))`: the deep type modifier is also
/// rendered to text to compare `objargs` with the parameters.
fn deep_signature(depth: usize) -> p::ParseResult {
    let mut tree = native("COMMENT ON FUNCTION f(numeric(1)) IS 'x'");
    let N::CommentStmt(comment) = root(&mut tree) else {
        panic!("comment fixture");
    };
    let Some(N::ObjectWithArgs(func)) = comment.object.as_deref_mut().and_then(|n| n.node.as_mut())
    else {
        panic!("function fixture");
    };
    let Some(N::TypeName(arg)) = func.objargs[0].node.as_mut() else {
        panic!("argument fixture");
    };
    // The parameter renders inline: COMMENT -> TypeName -> typmod is 2 edges.
    arg.typmods[0] = expression(depth - 2);
    let Some(N::FunctionParameter(param)) = func.objfuncargs[0].node.as_mut() else {
        panic!("parameter fixture");
    };
    param.arg_type.as_mut().expect("parameter type").typmods[0] = expression(depth - 2);
    tree
}

/// `SET TIME ZONE INTERVAL ...` in nested routines. The cast and its type
/// render inline, so SET -> string (or precision) is 1 edge.
fn deep_zone(sql: &str, depth: usize) -> p::ParseResult {
    in_atomic(statement_of(sql), depth - 1)
}

fn deep_zone_fields(depth: usize) -> p::ParseResult {
    deep_zone("SET TIME ZONE INTERVAL '1' HOUR", depth)
}

fn deep_zone_precision(depth: usize) -> p::ParseResult {
    deep_zone("SET TIME ZONE INTERVAL(3) '1'", depth)
}

#[test]
fn nesting_shapes_on_a_256_kib_thread() {
    type Shape = fn(usize) -> p::ParseResult;
    let shapes: [(&str, Shape); 6] = [
        ("BEGIN ATOMIC", nested_atomic),
        ("CREATE POLICY", deep_policy),
        ("EXPLAIN", deep_explain),
        ("signature", deep_signature),
        ("TIME ZONE INTERVAL fields", deep_zone_fields),
        ("TIME ZONE INTERVAL precision", deep_zone_precision),
    ];
    for (name, shape) in shapes {
        // Build and drop the trees outside the small-stack thread.
        let trees = [shape(256), shape(LIMIT), shape(LIMIT + 1)];
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    let [shallow, within, beyond] = trees.each_ref().map(pg_parser::deparse);
                    assert!(shallow.is_ok(), "{name}: 256 edges: {shallow:?}");
                    assert!(within.is_ok(), "{name}: the limit is inclusive: {within:?}");
                    assert!(
                        matches!(
                            beyond,
                            Err(pg_parser::Error::RecursionLimit { limit: LIMIT, .. })
                        ),
                        "{name}: past the limit: {beyond:?}"
                    );
                })
                .expect("start 256 KiB probe")
                .join()
                .expect("256 KiB probe completes");
        });
    }
}

#[test]
fn nested_atomic_bodies_roundtrip() {
    // The oracle's own decoder limits nesting, so check a shallow chain.
    let sql = "CREATE FUNCTION a() RETURNS int LANGUAGE sql BEGIN ATOMIC \
               CREATE FUNCTION b() RETURNS int LANGUAGE sql BEGIN ATOMIC \
               CREATE FUNCTION c() RETURNS int LANGUAGE sql RETURN 1; END; END";
    roundtrip(sql);
    roundtrip("EXPLAIN (ANALYZE) EXECUTE p((SELECT (SELECT 1)))");
}

fn assert_fails_closed(sql: &str, mutate: impl FnOnce(&mut N)) {
    let mut tree = native(sql);
    assert!(pg_parser::deparse(&tree).is_ok(), "fixture renders: {sql}");
    mutate(root(&mut tree));
    let result = pg_parser::deparse(&tree);
    assert!(
        matches!(result, Err(pg_parser::Error::Unsupported { .. })),
        "{sql}: mutated tree rendered {result:?}"
    );
}

macro_rules! fails {
    ($sql:expr, $variant:ident($stmt:ident) => $body:expr) => {
        assert_fails_closed($sql, |n| {
            let N::$variant($stmt) = n else {
                panic!("fixture kind: {}", $sql)
            };
            $body;
        })
    };
}

fn type_name(name: &str) -> p::TypeName {
    p::TypeName {
        names: vec![node(N::String(p::String { sval: name.into() }))],
        typemod: -1,
        ..p::TypeName::default()
    }
}

#[test]
fn invalid_routine_trees_fail_closed() {
    let table_fn = "CREATE FUNCTION f() RETURNS TABLE (a int) LANGUAGE sql AS 'x'";
    fails!(table_fn, CreateFunctionStmt(s) => s.return_type = Some(type_name("text")));
    fails!(table_fn, CreateFunctionStmt(s) => s.is_procedure = true);
    fails!(table_fn, CreateFunctionStmt(s) => s.return_type = None);
    let atomic = "CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC COMMIT; END";
    fails!(atomic, CreateFunctionStmt(s) => {
        let Some(N::List(outer)) = s.sql_body.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        let Some(N::List(inner)) = outer.items[0].node.as_mut() else { panic!() };
        inner.items[0] = expression(1);
    });
    fails!(atomic, CreateFunctionStmt(s) => {
        let Some(N::List(outer)) = s.sql_body.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        let Some(N::List(inner)) = outer.items[0].node.as_mut() else { panic!() };
        let Some(N::TransactionStmt(t)) = inner.items[0].node.as_mut() else { panic!() };
        t.kind = p::TransactionStmtKind::TransStmtBegin as i32;
    });
    fails!(atomic, CreateFunctionStmt(s) => {
        let Some(N::List(outer)) = s.sql_body.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        outer.items.push(outer.items[0].clone());
    });
    let param = "CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql RETURN a";
    fails!(param, CreateFunctionStmt(s) => {
        let Some(N::FunctionParameter(p)) = s.parameters[0].node.as_mut() else { panic!() };
        p.mode = 99;
    });
    fails!(param, CreateFunctionStmt(s) => s.options.push(node(N::DefElem(Box::new(p::DefElem {
        defname: "window".into(),
        arg: Some(Box::new(node(N::Boolean(p::Boolean { boolval: false })))),
        defaction: p::DefElemAction::DefelemUnspec as i32,
        ..p::DefElem::default()
    })))));
    fails!("ALTER FUNCTION f() STRICT", AlterFunctionStmt(s) => {
        let Some(N::DefElem(e)) = s.actions[0].node.as_mut() else { panic!() };
        e.defname = "language".into();
    });
    fails!("ALTER FUNCTION f() STRICT", AlterFunctionStmt(s) => {
        let Some(N::DefElem(e)) = s.actions[0].node.as_mut() else { panic!() };
        e.defnamespace = "x".into();
    });
    let comment = "COMMENT ON FUNCTION f(int) IS 'x'";
    fails!(comment, CommentStmt(s) => {
        let Some(N::ObjectWithArgs(f)) = s.object.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        f.objargs[0] = node(N::TypeName(type_name("text")));
    });
    fails!(comment, CommentStmt(s) => {
        let Some(N::ObjectWithArgs(f)) = s.object.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        f.objargs.clear();
    });
    let trigger = "CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW EXECUTE FUNCTION f()";
    fails!(trigger, CreateTrigStmt(s) => s.timing = 3);
    fails!(trigger, CreateTrigStmt(s) => s.events = 0);
    fails!(trigger, CreateTrigStmt(s) => s.events = 1 << 7);
    fails!(trigger, CreateTrigStmt(s) => s.columns = vec![node(N::String(p::String { sval: "a".into() }))]);
    fails!(trigger, CreateTrigStmt(s) => s.deferrable = true);
    let constraint =
        "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON x FOR EACH ROW EXECUTE FUNCTION f()";
    fails!(constraint, CreateTrigStmt(s) => s.replace = true);
    fails!(constraint, CreateTrigStmt(s) => s.initdeferred = true);
    fails!(constraint, CreateTrigStmt(s) => s.row = false);
    let rule = "CREATE RULE r AS ON INSERT TO t DO INSTEAD SELECT 1";
    fails!(rule, RuleStmt(s) => s.actions = native("VACUUM").stmts[0].stmt.as_deref().cloned().into_iter().collect());
    fails!(rule, RuleStmt(s) => s.event = p::CmdType::CmdMerge as i32);
    fails!("CREATE CAST (a AS b) WITH INOUT", CreateCastStmt(s) => s.context = 3);
    fails!("CREATE CAST (a AS b) WITH FUNCTION f(a)", CreateCastStmt(s) => s.inout = true);
    let aggregate = "CREATE AGGREGATE a(int ORDER BY int) (sfunc = f, stype = int)";
    fails!(aggregate, DefineStmt(s) => s.args[1] = node(N::Integer(p::Integer { ival: 3 })));
    fails!(aggregate, DefineStmt(s) => s.if_not_exists = true);
    fails!("CREATE OPERATOR + (function = f)", DefineStmt(s) => s.replace = true);
    fails!("CREATE OPERATOR CLASS c FOR TYPE t USING btree AS STORAGE t", CreateOpClassStmt(s) => {
        let Some(N::CreateOpClassItem(i)) = s.items[0].node.as_mut() else { panic!() };
        i.number = 1;
    });
    fails!("ALTER EVENT TRIGGER e ENABLE", AlterEventTrigStmt(s) => s.tgenabled = "X".into());
}

#[test]
fn invalid_security_trees_fail_closed() {
    let grant = "GRANT SELECT ON t TO a";
    fails!(grant, GrantStmt(s) => {
        let Some(N::RoleSpec(r)) = s.grantees[0].node.as_mut() else { panic!() };
        r.rolename = "public".into();
    });
    fails!(grant, GrantStmt(s) => {
        let Some(N::RoleSpec(r)) = s.grantees[0].node.as_mut() else { panic!() };
        r.roletype = p::RoleSpecType::RolespecPublic as i32;
    });
    fails!(grant, GrantStmt(s) => s.behavior = p::DropBehavior::DropCascade as i32);
    fails!(grant, GrantStmt(s) => s.targtype = p::GrantTargetType::AclTargetDefaults as i32);
    fails!(grant, GrantStmt(s) => s.objtype = p::ObjectType::ObjectIndex as i32);
    fails!("ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO a", AlterDefaultPrivilegesStmt(s) => {
        s.action.as_mut().expect("action").grantor = Some(p::RoleSpec {
            roletype: p::RoleSpecType::RolespecCurrentUser as i32,
            ..p::RoleSpec::default()
        });
    });
    fails!("REVOKE ADMIN OPTION FOR a FROM b", GrantRoleStmt(s) => {
        let Some(N::DefElem(e)) = s.opt[0].node.as_mut() else { panic!() };
        e.arg = Some(Box::new(node(N::Boolean(p::Boolean { boolval: true }))));
    });
    fails!("CREATE ROLE r", CreateRoleStmt(s) => s.role = "none".into());
    fails!("CREATE ROLE r SYSID 1", CreateRoleStmt(s) => s.stmt_type = 9);
    fails!("ALTER ROLE r LOGIN", AlterRoleStmt(s) => s.action = -1);
    fails!("ALTER ROLE r SET a TO 1", AlterRoleSetStmt(s) => s.setstmt.as_mut().expect("set").is_local = true);
    fails!("CREATE POLICY p ON t", CreatePolicyStmt(s) => s.cmd_name = "merge".into());
    fails!("CREATE POLICY p ON t", CreatePolicyStmt(s) => s.roles.clear());
    fails!("DROP OWNED BY a", DropOwnedStmt(s) => s.behavior = 0);
}

#[test]
fn invalid_utility_trees_fail_closed() {
    fails!("EXPLAIN SELECT 1", ExplainStmt(s) => s.query = native("VACUUM").stmts[0].stmt.clone());
    fails!("EXPLAIN SELECT 1", ExplainStmt(s) => s.options = vec![node(N::Integer(p::Integer { ival: 1 }))]);
    fails!("SAVEPOINT s", TransactionStmt(s) => s.chain = true);
    fails!("SAVEPOINT s", TransactionStmt(s) => s.savepoint_name.clear());
    fails!("COMMIT", TransactionStmt(s) => s.gid = "g".into());
    fails!("BEGIN READ ONLY", TransactionStmt(s) => {
        let Some(N::DefElem(e)) = s.options[0].node.as_mut() else { panic!() };
        e.defname = "transaction_mode".into();
    });
    fails!("FETCH 1 c", FetchStmt(s) => s.how_many = i64::from(i32::MIN));
    fails!("FETCH 1 c", FetchStmt(s) => s.how_many = i64::MAX - 1);
    fails!("FETCH 1 c", FetchStmt(s) => s.direction = 9);
    fails!("DECLARE c CURSOR FOR SELECT 1", DeclareCursorStmt(s) => s.options = 0);
    fails!("DECLARE c CURSOR FOR SELECT 1", DeclareCursorStmt(s) => s.options |= 0x0800);
    fails!("DECLARE c CURSOR FOR SELECT 1", DeclareCursorStmt(s) => s.query = native("VALUES (1); NOTIFY x").stmts[1].stmt.clone());
    fails!("SET TRANSACTION READ ONLY", VariableSetStmt(s) => s.name = "TRANSACTION X".into());
    fails!("SET a TO 1", VariableSetStmt(s) => s.args.clear());
    fails!("SET a TO 1", VariableSetStmt(s) => s.args = vec![expression(1)]);
    fails!("RESET ALL", VariableSetStmt(s) => s.name = "x".into());
    fails!("ALTER SYSTEM SET a TO 1", AlterSystemStmt(s) => s.setstmt.as_mut().expect("set").kind = p::VariableSetKind::VarSetCurrent as i32);
    fails!("COPY t FROM STDIN WITH FREEZE", CopyStmt(s) => {
        let Some(N::DefElem(e)) = s.options[0].node.as_mut() else { panic!() };
        e.arg = Some(Box::new(node(N::Boolean(p::Boolean { boolval: false }))));
    });
    fails!("COPY t FROM STDIN WITH CSV HEADER", CopyStmt(s) => {
        let Some(N::DefElem(e)) = s.options[0].node.as_mut() else { panic!() };
        e.arg = Some(Box::new(node(N::String(p::String { sval: "text".into() }))));
    });
    fails!("COPY t TO STDOUT", CopyStmt(s) => s.where_clause = Some(Box::new(expression(1))));
    fails!("COPY t TO STDOUT", CopyStmt(s) => s.query = native("SELECT 1").stmts[0].stmt.clone());
    fails!("LOCK t", LockStmt(s) => s.mode = 9);
    fails!("DISCARD ALL", DiscardStmt(s) => s.target = 9);
    fails!("VACUUM t", VacuumStmt(s) => {
        let Some(N::VacuumRelation(v)) = s.rels[0].node.as_mut() else { panic!() };
        v.oid = 1;
    });
    fails!("REINDEX TABLE t", ReindexStmt(s) => s.name = "x".into());
    fails!("CLUSTER", ClusterStmt(s) => s.indexname = "i".into());
    fails!("CALL p()", CallStmt(s) => s.outargs = vec![expression(1)]);
    fails!("CALL p()", CallStmt(s) => s.funccall.as_mut().expect("call").agg_within_group = true);
    fails!("DEALLOCATE ALL", DeallocateStmt(s) => s.name = "p".into());
    fails!("PREPARE p AS SELECT 1", PrepareStmt(s) => s.query = native("VACUUM").stmts[0].stmt.clone());
    fails!("CREATE STATISTICS s ON a, b FROM t", CreateStatsStmt(s) => s.transformed = true);
    fails!("CREATE STATISTICS s ON a, b FROM t", CreateStatsStmt(s) => {
        let Some(N::StatsElem(e)) = s.exprs[0].node.as_mut() else { panic!() };
        e.expr = Some(Box::new(expression(1)));
    });
    fails!("CREATE PUBLICATION p FOR TABLE t", CreatePublicationStmt(s) => s.for_all_tables = true);
    fails!("CREATE PUBLICATION p FOR TABLE t", CreatePublicationStmt(s) => {
        let Some(N::PublicationObjSpec(o)) = s.pubobjects[0].node.as_mut() else { panic!() };
        o.name = "x".into();
    });
    fails!("ALTER SUBSCRIPTION s ENABLE", AlterSubscriptionStmt(s) => s.conninfo = "c".into());
    fails!("ALTER SERVER s VERSION '1'", AlterForeignServerStmt(s) => s.has_version = false);
    fails!("ALTER FOREIGN DATA WRAPPER w NO HANDLER", AlterFdwStmt(s) => s.func_options.clear());
    fails!("CREATE SERVER s FOREIGN DATA WRAPPER w OPTIONS (a 'b')", CreateForeignServerStmt(s) => {
        let Some(N::DefElem(e)) = s.options[0].node.as_mut() else { panic!() };
        e.defaction = p::DefElemAction::DefelemDrop as i32;
    });
    fails!("COMMENT ON TABLE t IS 'x'", CommentStmt(s) => s.objtype = p::ObjectType::ObjectDefault as i32);
    fails!("SECURITY LABEL ON TABLE t IS 'x'", SecLabelStmt(s) => s.objtype = p::ObjectType::ObjectCast as i32);
}

#[test]
fn only_statements_render_at_top_level() {
    let tree = statement(N::ReturnStmt(Box::new(p::ReturnStmt {
        returnval: Some(Box::new(expression(1))),
    })));
    assert!(matches!(
        pg_parser::deparse(&tree),
        Err(pg_parser::Error::Unsupported { .. })
    ));
    // A bare non-statement node (Integer) must never render at top level.
    let non_stmt = statement(N::Integer(p::Integer { ival: 1 }));
    assert!(matches!(
        pg_parser::deparse(&non_stmt),
        Err(pg_parser::Error::Unsupported { .. })
    ));
}

#[test]
fn scope_list_matches_kinds() {
    assert_eq!(IN_SCOPE.len(), KINDS);
}

#[test]
fn grant_role_options_quote_with_lookahead_words() {
    // Unquoted, WITH ORDINALITY and WITH TIME lex as WITH_LA.
    roundtrip("GRANT r TO x WITH \"ordinality\" TRUE");
    roundtrip("GRANT r TO x WITH \"time\" TRUE");
    roundtrip("GRANT r TO x WITH \"time\" OPTION, \"ordinality\" FALSE");
    roundtrip("GRANT r TO x WITH \"TIME\" TRUE, ADMIN OPTION");
}

#[test]
fn dotted_names_keep_dots_inside_parts() {
    let long = "c".repeat(60);
    let (a62, b63) = ("a".repeat(62), "b".repeat(63));
    for sql in [
        "SET \"a..b\".c = 1".to_string(),
        "SET \"a..b\" = 1".to_string(),
        "GRANT SET ON PARAMETER \"a..b\".c, \"x.\".\".y\" TO r".to_string(),
        // Too long for one identifier: split at dots, keeping `a..b` whole.
        format!("SET \"a..b\".{long} = 1"),
        format!("SET LOCAL \"a..b\".{long} TO DEFAULT"),
        format!("RESET \"a..b\".{long}"),
        format!("SHOW \"a..b\".{long}"),
        format!("ALTER SYSTEM SET \"a..b\".{long} = 1"),
        format!("ALTER ROLE r SET \"a..b\".{long} FROM CURRENT"),
        format!("GRANT SET ON PARAMETER \"a..b\".{long} TO r"),
        // The longest first part leaves `.bbb...` (64 bytes) unsplittable.
        format!("SET {a62}.\".\".{b63} = 1"),
        format!("GRANT SET ON PARAMETER {a62}.\".\".{b63} TO r"),
    ] {
        roundtrip(&sql);
    }
    // gram.y never joins an empty part or one past NAMEDATALEN - 1 bytes.
    let set = "SET a TO 1";
    fails!(set, VariableSetStmt(s) => s.name.clear());
    fails!(set, VariableSetStmt(s) => s.name = "a".repeat(64));
    fails!(set, VariableSetStmt(s) => s.name = format!("{b63}."));
    fails!(set, VariableSetStmt(s) => s.name = format!("{b63}.{}", "d".repeat(64)));
    fails!("GRANT SET ON PARAMETER a TO r", GrantStmt(s) => {
        s.objects[0] = node(N::String(p::String { sval: String::new() }));
    });
}

fn pct_type() -> p::TypeName {
    p::TypeName {
        names: ["t", "c"]
            .map(|name| node(N::String(p::String { sval: name.into() })))
            .into(),
        pct_type: true,
        typemod: -1,
        ..p::TypeName::default()
    }
}

#[test]
fn pct_type_only_in_function_types() {
    // func_type and def_arg take %TYPE.
    roundtrip("CREATE FUNCTION f(a t.c%TYPE) RETURNS TABLE (b t.c%TYPE) LANGUAGE sql AS 'x'");
    roundtrip("CREATE AGGREGATE a(t.c%TYPE) (sfunc = f, stype = t.c%TYPE)");
    roundtrip("ALTER OPERATOR + (int, int) SET (restrict = t.c%TYPE)");
    // Typename does not.
    let prepare = "PREPARE p (int) AS SELECT 1";
    fails!(prepare, PrepareStmt(s) => s.argtypes[0] = node(N::TypeName(pct_type())));
    fails!("CREATE CAST (a AS b) WITH INOUT", CreateCastStmt(s) => s.sourcetype = Some(pct_type()));
    fails!("CREATE CAST (a AS b) WITH INOUT", CreateCastStmt(s) => s.targettype = Some(pct_type()));
    fails!("CREATE TRANSFORM FOR int LANGUAGE l (FROM SQL WITH FUNCTION f(internal))", CreateTransformStmt(s) => s.type_name = Some(pct_type()));
    fails!("COMMENT ON TYPE int IS 'x'", CommentStmt(s) => s.object = Some(Box::new(node(N::TypeName(pct_type())))));
    fails!("COMMENT ON OPERATOR + (int, int) IS 'x'", CommentStmt(s) => {
        let Some(N::ObjectWithArgs(o)) = s.object.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        o.objargs[0] = node(N::TypeName(pct_type()));
    });
    fails!("CREATE OPERATOR CLASS c FOR TYPE t USING btree AS STORAGE t", CreateOpClassStmt(s) => s.datatype = Some(pct_type()));
    fails!("CREATE OPERATOR CLASS c FOR TYPE t USING btree AS STORAGE t", CreateOpClassStmt(s) => {
        let Some(N::CreateOpClassItem(i)) = s.items[0].node.as_mut() else { panic!() };
        i.storedtype = Some(pct_type());
    });
    fails!("CREATE FUNCTION f() RETURNS int TRANSFORM FOR TYPE int LANGUAGE sql AS 'x'", CreateFunctionStmt(s) => {
        let transform = s.options.iter_mut().find_map(|o| match o.node.as_mut() {
            Some(N::DefElem(e)) if e.defname == "transform" => Some(e),
            _ => None,
        }).expect("transform option");
        let Some(N::List(types)) = transform.arg.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        types.items[0] = node(N::TypeName(pct_type()));
    });
}

#[test]
fn begin_atomic_rejects_an_empty_statement_list() {
    // gram.y spells an empty body as an absent inner node.
    roundtrip("CREATE FUNCTION f() RETURNS void BEGIN ATOMIC END");
    fails!("CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC END", CreateFunctionStmt(s) => {
        let Some(N::List(outer)) = s.sql_body.as_deref_mut().and_then(|n| n.node.as_mut()) else { panic!() };
        outer.items[0] = node(N::List(p::List::default()));
    });
}
