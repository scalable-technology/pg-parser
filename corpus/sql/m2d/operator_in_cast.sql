-- M2c review: the oracle rejects this (`OPERATOR '('` is qual_Op, M2d).
-- pg-parser: Unsupported at OPERATOR, never a typed literal.
SELECT CAST(operator(1) 'x' AS int)
