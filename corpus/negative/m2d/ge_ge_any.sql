-- M2d-2: the %nonassoc error comes before the subquery_Op over ANY.
SELECT a >= b >= ANY (c)
