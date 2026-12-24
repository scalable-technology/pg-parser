-- M2c review: `OPERATOR '('` at the start of an expression is gram.y's
-- `qual_Op: OPERATOR '(' any_operator ')'`, never a `func_name`:
-- `%left Op OPERATOR` is declared below `%left '(' ')'`, so the parser
-- shifts the `(`. qual_Op is not built yet (M2d), so each unit stays
-- Unsupported at OPERATOR and corpus/parse-unsupported.txt counts it. A
-- parser that reads `operator(...)` as a typed literal changes the count
-- (and gives a different tree here: the oracle makes each an A_Expr).
SELECT operator(t.*) $1;
SELECT OPERATOR(pg_catalog.-) 1;
SELECT operator(+) 'x';
