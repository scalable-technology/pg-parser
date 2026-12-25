-- M2d-1: the comparison operators are nonassociative (`a < b < c` is a
-- syntax error); they bind looser than Op and `+`, tighter than IS, and
-- `!=` is the operator `<>`.
SELECT a < b;
SELECT a > b;
SELECT a = b;
SELECT a <= b;
SELECT a >= b;
SELECT a <> b;
SELECT a != b;
SELECT a + 1 < b * 2;
SELECT a < b + 1;
SELECT a = - b;
SELECT - a = b;
SELECT (a < b) < c;
SELECT a < (b < c);
SELECT (a = b) = (c = d);
SELECT a = b AND c <> d;
SELECT a <= b OR c >= d;
SELECT NOT a = b;
SELECT a = b IS TRUE;
SELECT a = b IS NULL;
SELECT a IS NULL = b;
SELECT a = b::int;
SELECT a::int = b;
SELECT a = b COLLATE "C";
SELECT a COLLATE "C" < b;
SELECT 1 < 2, 3 > 4, 5 = 6;
