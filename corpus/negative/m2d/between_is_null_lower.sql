-- M2d-7: b_expr has only IS [NOT] DISTINCT FROM and IS [NOT] DOCUMENT: the error is at NULL.
SELECT a BETWEEN b IS NULL AND c
