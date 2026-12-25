-- M2e-7: ARRAY[...], ROW(...), implicit rows and row OVERLAPS row. Every
-- unit is accepted by the oracle and parses to the same tree.
SELECT ARRAY[];
SELECT ARRAY[1, 2];
SELECT ARRAY[[1], [2]];
SELECT ARRAY[[], [[]]];
SELECT ARRAY[[1, 2], [3, 4]], ARRAY[[[1]]];
SELECT ARRAY[ARRAY[1], ARRAY[2]];
SELECT ARRAY[a.*, $1, 'x', DEFAULT, - 1, a + b, a IS NULL, (b)];
SELECT (ARRAY[1])[1], (ARRAY[1, 2])[1:2], (ARRAY[[1]])[1][1];
SELECT ARRAY[1]::int[], ARRAY[]::int[], ARRAY[1]::int[]::text;
SELECT array[1] x, ARRAY[1] AS y;
SELECT ROW(), ROW(1), ROW(1, 2), row(a, b, c);
SELECT ROW(ROW(1), (1, 2)), ROW(DEFAULT), ROW(a.*);
SELECT ROW(1)::t, ROW()::t, ROW(1)::t[], (1, 2)::t;
SELECT (1, 2), (a, b, c), ((1, 2), 3), (1, (2, 3)), (a.*, b);
SELECT (DEFAULT, 1), (1, DEFAULT), ((a), (b));
SELECT row, row x, (1, 2) x, ROW(1) x;
-- Row comparisons and other operators over rows.
SELECT (a, b) < (c, d), ROW(a) = ROW(b), (a, b) <> ROW(c, d);
SELECT (a, b) IS NULL, ROW(a) IS NOT NULL, (a, b) IS DISTINCT FROM (c, d);
SELECT (a, b) IN ((1, 2)), (a, b) IN ((1, 2), (3, 4)), ROW(a) = ANY (b);
SELECT - (1, 2), NOT (a, b), (1, 2) || ARRAY[1], ARRAY[1] || ARRAY[2];
-- In a BETWEEN's lower bound (a b_expr, which takes every c_expr).
SELECT x BETWEEN (1, 2) AND y, x BETWEEN ROW(1) AND y, x BETWEEN ARRAY[1] AND y;
SELECT x BETWEEN ROW() AND y, x BETWEEN ARRAY[] AND y, x BETWEEN ARRAY[[1]] AND y;
SELECT x BETWEEN ROW(DEFAULT) AND y, x BETWEEN (DEFAULT, 1) AND y;
SELECT x BETWEEN b + (1, 2) AND y, x BETWEEN - ARRAY[1] AND y, x BETWEEN ROW(1)::t AND y;
SELECT x BETWEEN y AND (a, b), x NOT BETWEEN (1, 2) AND (3, 4);
-- row OVERLAPS row: a FuncCall overlaps over the four elements. Nothing
-- binds tighter: the rows are whole before and after it.
SELECT (a, b) OVERLAPS (c, d), ROW(a, b) OVERLAPS ROW(c, d);
SELECT (a, b) OVERLAPS ROW(c, d), ROW(a, b) OVERLAPS (c, d);
SELECT x + (a, b) OVERLAPS (c, d) + 1, - (a, b) OVERLAPS (c, d);
SELECT NOT (a, b) OVERLAPS (c, d), (a, b) OVERLAPS (c, d) AND e;
SELECT (a, b) OVERLAPS (c, d) IS NULL, (a, b) OVERLAPS (c, d) COLLATE x;
SELECT (a, b) OVERLAPS (c, d)::int, ROW(a, b) OVERLAPS (c, d)::int::text;
SELECT x BETWEEN y AND (a, b) OVERLAPS (c, d), x IN ((a, b) OVERLAPS (c, d));
SELECT ((a, b) OVERLAPS (c, d)), ((a, b) OVERLAPS (c, d))::int;
SELECT (a, b) OVERLAPS (c, (d, e) OVERLAPS (f, g));
SELECT ((a, b) OVERLAPS (c, d), e) OVERLAPS (f, g);
SELECT a AT TIME ZONE (a, b) OVERLAPS (c, d), (a::t, b[1]) OVERLAPS (c.d, $1);
