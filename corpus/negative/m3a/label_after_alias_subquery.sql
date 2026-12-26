-- M3a-2: no table_ref takes a label: a syntax error at and.
SELECT (SELECT a FROM t x and)
