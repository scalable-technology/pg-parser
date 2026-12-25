-- M2e-11: a BETWEEN lower bound is a b_expr, with no IS JSON.
SELECT a BETWEEN json_query(b, '$') IS JSON AND c
