-- M2d review fix: b_expr has no DEFAULT (a_expr: DEFAULT is no c_expr):
-- after a prefix OPERATOR(-) in the lower bound, at DEFAULT.
SELECT 1 BETWEEN OPERATOR(-) DEFAULT AND 2
