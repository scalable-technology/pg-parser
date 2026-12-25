-- M2d-4: AND, OR and NOT. A run of the same operator flattens into one
-- BoolExpr: `a AND b AND c` and `(a AND b) AND c` are one AND over three
-- args (makeAndExpr merges a left AND), but `a AND (b AND c)` is an AND
-- over an AND. OR is below AND, NOT is between AND and IS.
SELECT a AND b;
SELECT a OR b;
SELECT NOT a;
SELECT a AND b AND c;
SELECT a OR b OR c OR d;
SELECT (a AND b) AND c;
SELECT a AND (b AND c);
SELECT (a OR b) OR c;
SELECT a OR (b OR c);
SELECT ((a AND b) AND c) AND d;
SELECT a AND b OR c;
SELECT a OR b AND c;
SELECT a AND b OR c AND d;
SELECT a OR b AND c OR d;
SELECT (a OR b) AND c;
SELECT a AND (b OR c);
SELECT NOT a AND b;
SELECT a AND NOT b;
SELECT NOT a OR NOT b;
SELECT NOT NOT a;
SELECT NOT (a AND b);
SELECT NOT (NOT a);
SELECT NOT a = b;
SELECT NOT a IS NULL;
SELECT NOT a + 1;
SELECT a AND - b;
SELECT - a AND b;
SELECT a AND b IS TRUE;
SELECT a IS TRUE AND b IS FALSE;
SELECT a = 1 AND b = 2 OR c = 3;
SELECT true AND false;
SELECT NOT true;
SELECT a AND b, c OR d;
