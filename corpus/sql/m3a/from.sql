-- M3a-2: FROM items: relations, aliases, TABLESAMPLE, subqueries, LATERAL.
-- Every unit is accepted by the oracle and parses to the same tree.
SELECT * FROM t;
SELECT a FROM t;
SELECT FROM t;
SELECT a, b FROM t, u, v;
SELECT * FROM s.t, c.s.t, "Q"."R";
SELECT * FROM t *, s.t * x, ONLY t, ONLY s.t, ONLY (t), ONLY (c.s.t) AS y;
SELECT * FROM t x, t AS y, t z (a), t AS w (a, b, c);
SELECT * FROM abort, abort abort, coalesce, time zone, xmltable, json_table;
SELECT * FROM t TABLESAMPLE system (1);
SELECT * FROM t TABLESAMPLE bernoulli (a + 1, 2) REPEATABLE (b);
SELECT * FROM t x TABLESAMPLE s.system (1), t AS y (a) TABLESAMPLE left (1);
SELECT * FROM ONLY t TABLESAMPLE system.x.y ((SELECT 1));
SELECT * FROM (SELECT 1);
SELECT * FROM (SELECT 1) s, (SELECT a FROM t) AS u (b);
SELECT * FROM ((SELECT 1)) s, (((SELECT * FROM t)));
SELECT * FROM LATERAL (SELECT 1), t, LATERAL (SELECT a FROM t) x (y);
SELECT * FROM LATERAL ((SELECT 1)) s;
SELECT * FROM (SELECT * FROM (SELECT * FROM t) a) b;
SELECT * FROM (SELECT) s, (SELECT FROM t) u;
SELECT (SELECT a FROM t), (SELECT FROM t);
SELECT a IN (SELECT b FROM t), a = ANY (SELECT b FROM t x);
SELECT EXISTS (SELECT 1 FROM t), ARRAY(SELECT a FROM t);
SELECT json_array(SELECT a FROM t);
SELECT json_array(SELECT a FROM t RETURNING text);
SELECT json_array(SELECT a FROM t FORMAT JSON);
SELECT (SELECT a FROM t, (SELECT b FROM u) v);
SELECT * FROM t; SELECT * FROM u x;
SELECT 1 AS a FROM t;
SELECT * FROM user_t, "user";
-- M3a-2 with M3a-1: FROM is a clause of the simple_select, after INTO and
-- before WHERE, GROUP BY and HAVING, in a statement and in every subquery.
SELECT a INTO x FROM t;
SELECT a INTO TEMP x FROM t WHERE b GROUP BY a HAVING c;
SELECT DISTINCT a FROM t, u WHERE b;
SELECT DISTINCT ON (a) a FROM t x (y) GROUP BY ROLLUP (a), ();
SELECT ALL FROM t;
SELECT ALL a FROM t WHERE b;
SELECT 1 and FROM t;
SELECT 1 is FROM t WHERE b;
SELECT 1 between FROM t WHERE b;
SELECT * FROM t WHERE a GROUP BY b HAVING c;
SELECT * FROM t x WHERE x.a AND b;
SELECT * FROM t TABLESAMPLE system (1) WHERE a;
SELECT * FROM (SELECT a FROM t WHERE b GROUP BY a HAVING c) s WHERE d;
SELECT * FROM LATERAL (SELECT 1 and FROM t WHERE b) s;
SELECT (SELECT a FROM t WHERE b), EXISTS (SELECT 1 FROM t GROUP BY a);
SELECT a IN (SELECT b FROM t HAVING c), ARRAY(SELECT 1 or FROM t);
SELECT json_array(SELECT a FROM t WHERE b RETURNING text);
SELECT json_array(SELECT 1 and FROM t);
SELECT * FROM t TABLESAMPLE system ((SELECT a FROM u WHERE b));
SELECT * FROM t WHERE a IN (SELECT b FROM u WHERE c);
-- The statements row from-only-parens moved here (M3a-4 took its place).
SELECT * FROM ONLY (t) AS x (a, b), ONLY (s.t) AS abort (c, d);
