-- M2d-8: a BETWEEN in an IN element needs its AND.
SELECT a IN (b BETWEEN c, d)
