-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- after a binary operator in the lower bound, at DEFAULT.
SELECT 1 BETWEEN 0 + DEFAULT AND 2
