-- M2e-5: COALESCE, NULLIF, GREATEST, LEAST, GROUPING, COLLATION FOR,
-- MERGE_ACTION and the SQL value functions (gram.y func_expr_common_subexpr
-- and c_expr's GROUPING). Every unit must be equal to the oracle.
SELECT coalesce(a, 1), coalesce(a), COALESCE(a, b, c, d);
SELECT nullif(a, 1), NULLIF(a + 1, b * 2);
SELECT greatest(a), greatest(a, b, 1), least(a), LEAST(a, b, 'x');
SELECT grouping(a), grouping(a, b, c), GROUPING(a + 1);
SELECT collation for (a), COLLATION FOR ('x' COLLATE "C");
SELECT merge_action(), merge_action()::text;
SELECT current_date, current_time, current_timestamp, localtime, localtimestamp;
SELECT current_time(3), current_timestamp(0), localtime(6), localtimestamp(2);
SELECT current_time (3), current_time(0x10), current_time(1_0), current_time(100);
SELECT localtimestamp(2147483647);
SELECT current_role, current_user, session_user, system_user, user;
SELECT current_catalog, current_schema;
-- current_schema is a type_function_name too: a call and a typed literal.
SELECT current_schema(), current_schema(1), current_schema 'x', current_schema $1;
-- Nested, and in each other's arguments.
SELECT coalesce(nullif(a, 1), greatest(b, least(c, d)), coalesce(e));
SELECT nullif(nullif(a, 1), 1), greatest(1, greatest(1, a));
SELECT collation for (collation for (a));
SELECT coalesce(CASE WHEN a THEN b END, ARRAY[1], ROW(1, 2), (1, 2), f(a));
SELECT coalesce(DEFAULT, a), nullif(DEFAULT, 1);
-- A c_expr: an operand of every operator, a BETWEEN lower bound, a cast.
SELECT a BETWEEN coalesce(b) AND c, a BETWEEN nullif(b, 1) AND c;
SELECT a BETWEEN b + greatest(1) AND c, a BETWEEN - least(1) AND c;
SELECT a BETWEEN grouping(b) AND c, a BETWEEN collation for (b) AND c;
SELECT a BETWEEN merge_action() AND c, a BETWEEN current_time(3) AND c;
SELECT a BETWEEN user AND system_user, a NOT BETWEEN SYMMETRIC current_date AND localtime;
SELECT a BETWEEN b IS DISTINCT FROM current_date AND c;
SELECT coalesce(a)::int, current_time(3)::text[], - coalesce(a) * nullif(b, c);
SELECT coalesce(a) IS NULL, current_date IS NOT NULL, user = current_user;
SELECT coalesce(a) COLLATE "C", current_timestamp AT TIME ZONE 'UTC';
SELECT (coalesce(a))[1], (current_date).a, (greatest(a, b)).c;
SELECT coalesce(a) AS x, current_date y, user z;
SELECT a IN (coalesce(b), current_date), a = ANY (ARRAY[nullif(b, 1)]);
SELECT 1::numeric(coalesce(1)), f(coalesce(a), current_user);
-- A col_name keyword with no ( is a column.
SELECT coalesce, nullif.a, greatest.b.c, grouping, merge_action, coalesce.f(1);
