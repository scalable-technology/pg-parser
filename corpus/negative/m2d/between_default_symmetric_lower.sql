-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- after NOT BETWEEN SYMMETRIC, at DEFAULT.
SELECT 1 NOT BETWEEN SYMMETRIC DEFAULT AND 2
