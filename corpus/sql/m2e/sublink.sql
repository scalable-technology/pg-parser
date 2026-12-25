-- M2e-8: subqueries in expressions over the seed SELECT (a target list).
-- Every unit is accepted by the oracle and parses to the same tree.
SELECT (SELECT 1), (SELECT), (SELECT *), (SELECT 1, a AS b, c d);
SELECT ((SELECT 1)), (((SELECT 1))), ((SELECT 1) + 1), (((SELECT 1)) + 1);
SELECT (SELECT 1) + 1, - (SELECT 1), (SELECT (SELECT 1)), (SELECT ((SELECT 1)));
SELECT (SELECT a)[1], (SELECT a).f, (SELECT a).*, (SELECT 1)[1]::int, ((SELECT 1))[1];
SELECT (SELECT 1)::int, (SELECT 1) x, (SELECT 1) AS y;
SELECT EXISTS (SELECT 1), EXISTS ((SELECT 1)), EXISTS (SELECT 1)::int, NOT EXISTS (SELECT);
SELECT ARRAY(SELECT 1), ARRAY((SELECT a)), ARRAY(SELECT 1)::int[];
SELECT a IN (SELECT 1), a NOT IN (SELECT 1), a IN ((SELECT 1)), a IN (((SELECT 1)));
SELECT a IN ((SELECT 1), 2), a IN ((SELECT 1) + 1), a IN ((SELECT 1)[1]);
SELECT a = ANY (SELECT 1), a < ALL (SELECT 1), a <> SOME (SELECT 1), a = ANY ((SELECT 1));
SELECT a = ANY ((SELECT 1)::int[]), a LIKE ANY (SELECT 'x'), a NOT ILIKE ALL (SELECT 'x');
SELECT a OPERATOR(pg_catalog.=) SOME (SELECT 1), a IN (SELECT 1)::int, a IN (SELECT 1) = b;
SELECT a IN (SELECT 1) IN (SELECT 2), a < ALL (SELECT 1) < 2, a = ANY (SELECT 1) = ANY (SELECT 2);
SELECT a IN (SELECT 1, 2), a = ANY (SELECT 1, 2), NOT a IN (SELECT 1);
SELECT a BETWEEN (SELECT 1) AND c, a BETWEEN EXISTS (SELECT 1) AND c, a BETWEEN ARRAY(SELECT 1) AND c;
SELECT a BETWEEN (SELECT 1)[1] AND (SELECT 2), a BETWEEN - EXISTS (SELECT 1) AND c;
SELECT f((SELECT 1)), f(EXISTS (SELECT 1)), f(a IN (SELECT 1));
SELECT CASE WHEN EXISTS (SELECT 1) THEN (SELECT 2) ELSE a IN (SELECT 3) END;
SELECT (SELECT 1) IS NULL, (SELECT 1) COLLATE "C", EXISTS (SELECT 1) AND EXISTS (SELECT 2);
-- The after-target rules inside a subquery.
SELECT (SELECT 1 and), (SELECT 1 is), (SELECT 1 like), (SELECT 1 between), (SELECT 1 in);
SELECT (SELECT 1 collate), (SELECT 1 at), (SELECT 1 or), (SELECT a < b and), (SELECT NOT a and);
SELECT (SELECT 1 escape), (SELECT a = b escape), (SELECT 1 operator), (SELECT a || b operator);
SELECT (SELECT 1 similar), (SELECT 1 ilike), (SELECT 1 and, 2), (SELECT 1 abort);
SELECT (SELECT * , a), (SELECT a.*), (SELECT (1, 2)), (SELECT ARRAY[1]), (SELECT ROW(1));
