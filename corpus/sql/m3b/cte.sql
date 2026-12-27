-- WITH_LA at each subquery entry.
WITH time AS (SELECT 1) TABLE time;
WITH recursive AS (SELECT 1) TABLE recursive;
WITH recursive(a) AS (SELECT 1) TABLE recursive;
WITH ordinality(a) AS NOT MATERIALIZED (VALUES (1)) VALUES (2);
SELECT (WITH time AS (SELECT 1) SELECT * FROM time),
       EXISTS (WITH ordinality AS (SELECT 1) SELECT * FROM ordinality),
       ARRAY(WITH time AS (SELECT 1) TABLE time),
       1 IN (WITH time AS (SELECT 1) TABLE time),
       1 = ANY (WITH ordinality AS (SELECT 1) TABLE ordinality)
FROM LATERAL (WITH ordinality AS (SELECT 1) TABLE ordinality) sub;
WITH RECURSIVE r(a, b) AS MATERIALIZED (VALUES (1, 2))
  SEARCH BREADTH FIRST BY a, b SET seq
  CYCLE a, b SET cyclic USING path TABLE r;
WITH RECURSIVE r(a) AS (SELECT 1)
  SEARCH DEPTH FIRST BY a SET seq
  CYCLE a SET mark TO 'yes' DEFAULT 'no' USING path SELECT a FROM r;
WITH r AS (SELECT 1)
  CYCLE a SET mark TO date '2026-01-01' DEFAULT date '2025-01-01' USING path SELECT * FROM r;
WITH x AS (WITH y AS (SELECT 1) TABLE y), z AS ((VALUES (3)))
  (SELECT * FROM x);
(WITH time AS (SELECT 1) SELECT * FROM time);
