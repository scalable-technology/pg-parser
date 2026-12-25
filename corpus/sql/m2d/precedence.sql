-- M2d: the precedence ladder of gram.y's a_expr, lowest to highest:
-- OR, AND, NOT, IS, the comparisons, LIKE/BETWEEN/IN, ESCAPE, Op and
-- OPERATOR, `+ -`, `* / %`, `^`, AT, COLLATE, unary minus, `[`, `::`.
-- Each pair of neighbours appears in both orders, so the tree shows which
-- operator takes the shared operand.
SELECT a OR b AND c;
SELECT a AND b OR c;
SELECT a AND NOT b;
SELECT NOT a AND b;
SELECT NOT a IS NULL;
SELECT a IS NULL AND NOT b;
SELECT a = b IS NULL;
SELECT a IS NULL = b;
SELECT a = b LIKE c;
SELECT a LIKE b = c;
SELECT a < b BETWEEN c AND d;
SELECT a BETWEEN b AND c < d;
SELECT a = b IN (c);
SELECT a IN (b) = c;
SELECT a LIKE b ESCAPE c || d;
SELECT a || b LIKE c ESCAPE d;
SELECT a OPERATOR(pg_catalog.||) b + c;
SELECT a + b OPERATOR(pg_catalog.||) c;
SELECT a || b + c;
SELECT a + b || c;
SELECT a + b * c;
SELECT a * b + c;
SELECT a * b ^ c;
SELECT a ^ b * c;
SELECT a ^ b AT TIME ZONE c;
SELECT a AT TIME ZONE b ^ c;
SELECT a AT TIME ZONE b COLLATE "C";
SELECT a COLLATE "C" AT TIME ZONE b;
SELECT - a COLLATE "C";
SELECT - a AT TIME ZONE b;
SELECT - a ^ b;
SELECT - a[1];
SELECT a[1]::int;
SELECT - a::int;
SELECT a::int[] COLLATE "C";
SELECT a OR b AND c IS NULL = d LIKE e || f + g * h ^ i AT TIME ZONE j COLLATE "C";
SELECT - a::int[1] COLLATE "C" AT TIME ZONE b ^ c * d + e || f LIKE g = h IS NULL AND NOT i OR j;
