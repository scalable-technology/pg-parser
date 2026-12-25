-- M2c review: the oracle rejects this (`OPERATOR '('` is qual_Op, M2d).
-- pg-parser (M2d-3): the same syntax error inside `any_operator`, never a
-- typed literal.
SELECT 1::t(operator(1) 'x')
