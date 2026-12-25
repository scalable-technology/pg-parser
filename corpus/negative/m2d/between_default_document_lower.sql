-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- before IS DOCUMENT in the lower bound, at DEFAULT.
SELECT 1 BETWEEN DEFAULT IS DOCUMENT AND 2
