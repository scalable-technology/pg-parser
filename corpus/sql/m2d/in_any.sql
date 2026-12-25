-- M2d-8: IN lists, NOT IN, and subquery_Op with ANY, SOME and ALL over an
-- expression. An IN list is an A_Expr of kind IN over a List; NOT IN is
-- `<>` of kind IN; `= SOME` is `= ANY`; `LIKE ANY` uses the operator
-- `~~`. Each element is a whole a_expr, ended by `,` or `)`.
SELECT a IN (1);
SELECT a IN (1, 2, 3);
SELECT a NOT IN (1, 2);
SELECT a IN (b, c + 1, - d);
SELECT a IN (b AND c, NOT d);
SELECT a IN (b IN (c), d);
SELECT a IN ((b), (c));
SELECT a IN (b LIKE c, d BETWEEN e AND f);
SELECT a + 1 IN (b);
SELECT a IN (b) = c;
SELECT a IN (b) IS NULL;
SELECT a IN (b) AND c IN (d);
SELECT NOT a IN (b);
SELECT a IN (b) IN (c);
SELECT a NOT IN (b) NOT IN (c);
SELECT a = ANY (b);
SELECT a = SOME (b);
SELECT a < ALL (b);
SELECT a <> ALL (b);
SELECT a LIKE ANY (b);
SELECT a ILIKE ALL (b);
SELECT a NOT LIKE ANY (b);
SELECT a NOT ILIKE ANY (b);
SELECT a OPERATOR(pg_catalog.=) ANY (b);
SELECT a = ANY (b || c);
SELECT a = ANY (b AND c);
SELECT a = ANY (b) = c;
SELECT a = ANY (b) AND c;
SELECT a + 1 = ANY (b);
SELECT a = ANY (b) IS NULL;
SELECT a = ANY ((b));
SELECT a = ANY (b = ANY (c));
SELECT a IN (1, 2) = ANY (b);
SELECT a IN (b, c) COLLATE "C";
