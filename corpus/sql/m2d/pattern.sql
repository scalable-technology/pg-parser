-- M2d-6: LIKE, ILIKE, SIMILAR TO, their NOT forms and ESCAPE. LIKE is
-- nonassociative, below Op and `+`, above the comparisons. ESCAPE turns
-- the pattern into a FuncCall: like_escape for LIKE and ILIKE,
-- pg_catalog.similar_to_escape for SIMILAR TO (which also has the
-- one-argument call with no ESCAPE).
SELECT a LIKE b;
SELECT a ILIKE b;
SELECT a NOT LIKE b;
SELECT a NOT ILIKE b;
SELECT a SIMILAR TO b;
SELECT a NOT SIMILAR TO b;
SELECT a LIKE b ESCAPE c;
SELECT a ILIKE b ESCAPE c;
SELECT a NOT LIKE b ESCAPE c;
SELECT a NOT ILIKE b ESCAPE c;
SELECT a SIMILAR TO b ESCAPE c;
SELECT a NOT SIMILAR TO b ESCAPE c;
SELECT a LIKE 'x%';
SELECT a LIKE 'x!%' ESCAPE '!';
SELECT a LIKE b || '%';
SELECT a || b LIKE c;
SELECT a + 1 LIKE b;
SELECT a LIKE b + 1;
SELECT a LIKE b = c;
SELECT a = b LIKE c;
SELECT a LIKE b AND c LIKE d;
SELECT NOT a LIKE b;
SELECT a LIKE b IS TRUE;
SELECT (a LIKE b) LIKE c;
SELECT a LIKE (b LIKE c);
SELECT a LIKE b || c ESCAPE d;
SELECT a LIKE b ESCAPE c || d;
SELECT a LIKE b ESCAPE c COLLATE "C";
SELECT a LIKE b COLLATE "C";
SELECT a LIKE b::text;
SELECT a LIKE - b;
SELECT a LIKE NOT b;
SELECT a LIKE NOT b ESCAPE c;
SELECT a LIKE b ESCAPE (c LIKE d ESCAPE e);
-- LIKE and BETWEEN share one nonassociative level, so `a NOT LIKE b
-- BETWEEN c AND d` and `a LIKE b AND c ESCAPE d` are syntax errors; in
-- parentheses they are whole.
SELECT (a NOT LIKE b) BETWEEN c AND d;
SELECT a LIKE (b AND c) ESCAPE d;
