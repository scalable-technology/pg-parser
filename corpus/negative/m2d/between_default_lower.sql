-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- the lower bound rejects it at DEFAULT.
SELECT 1 BETWEEN DEFAULT AND 2
