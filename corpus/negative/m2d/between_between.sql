-- M2d-7: BETWEEN is %nonassoc: the second BETWEEN is the error.
SELECT a BETWEEN b AND c BETWEEN d AND e
