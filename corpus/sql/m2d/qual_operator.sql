-- M2d-3: OPERATOR(...) as a binary and a prefix operator. It shares Op's
-- precedence (`%left Op OPERATOR`): below `+`, above LIKE and the
-- comparisons. Its name is any_operator: an operator with schema parts.
SELECT a OPERATOR(+) b;
SELECT a OPERATOR(pg_catalog.+) b;
SELECT a OPERATOR(s.t.||) b;
SELECT OPERATOR(-) a;
SELECT OPERATOR(pg_catalog.-) 1;
SELECT OPERATOR(pg_catalog.~) a;
SELECT a OPERATOR(pg_catalog.+) b OPERATOR(pg_catalog.+) c;
SELECT a OPERATOR(pg_catalog.+) b + c;
SELECT a + b OPERATOR(pg_catalog.+) c;
SELECT a OPERATOR(pg_catalog.+) b * c;
SELECT a || b OPERATOR(pg_catalog.||) c;
SELECT a OPERATOR(pg_catalog.=) b = c;
SELECT a = b OPERATOR(pg_catalog.+) c;
SELECT a OPERATOR(pg_catalog.~~) b LIKE c;
SELECT a OPERATOR(pg_catalog.+) b AND c;
SELECT OPERATOR(pg_catalog.-) a + b;
SELECT a + OPERATOR(pg_catalog.-) b;
SELECT OPERATOR(pg_catalog.-) OPERATOR(pg_catalog.-) a;
SELECT OPERATOR(pg_catalog.-) - a;
SELECT - OPERATOR(pg_catalog.-) a;
SELECT NOT OPERATOR(pg_catalog.-) a;
SELECT OPERATOR(pg_catalog.-) (a + b);
SELECT a OPERATOR(pg_catalog.+) b IS NULL;
SELECT a OPERATOR(pg_catalog.@>) b::int[];
SELECT a OPERATOR(pg_catalog.<) ALL (b);
SELECT OPERATOR(pg_catalog.-) a COLLATE "C";
