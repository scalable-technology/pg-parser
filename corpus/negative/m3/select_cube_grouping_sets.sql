-- M3a-1: rejected by the oracle; pg-parser gives its syntax error.
SELECT a GROUP BY CUBE (GROUPING SETS (a))
