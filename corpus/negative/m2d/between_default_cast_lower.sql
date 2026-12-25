-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- before a cast in the lower bound, at DEFAULT.
SELECT 1 BETWEEN DEFAULT::int AND 2
