-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- after IS DISTINCT FROM in the lower bound, at DEFAULT.
SELECT 1 BETWEEN 0 IS DISTINCT FROM DEFAULT AND 2
