-- M3a-2: A subquery takes no TABLESAMPLE: a syntax error at TABLESAMPLE.
SELECT * FROM (SELECT 1) s TABLESAMPLE system (1)
