-- M2c review: the oracle rejects this (`OPERATOR '('` is qual_Op, M2d).
-- pg-parser: Unsupported at OPERATOR, never a typed literal.
SELECT f(operator(1) 'x') 'y'
