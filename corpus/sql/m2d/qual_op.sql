-- M2c review: `OPERATOR '('` at the start of an expression is gram.y's
-- `qual_Op: OPERATOR '(' any_operator ')'`, never a `func_name`:
-- `%left Op OPERATOR` is declared below `%left '(' ')'`, so the parser
-- shifts the `(`. Each unit is a prefix qual_Op (M2d-3): the oracle makes
-- each an A_Expr (`t.*` over $1, `pg_catalog.-` over 1, `+` over 'x'). A
-- parser that reads `operator(...)` as a typed literal gives a different
-- tree here.
SELECT operator(t.*) $1;
SELECT OPERATOR(pg_catalog.-) 1;
SELECT operator(+) 'x';
