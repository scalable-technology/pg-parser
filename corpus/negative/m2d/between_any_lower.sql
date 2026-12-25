-- M2d-7: b_expr has no subquery_Op: the error is at ANY.
SELECT a BETWEEN b = ANY (c) AND d
