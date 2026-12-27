-- M3a-4: a ROWS FROM function takes AS ( only: a syntax error at x.
SELECT * FROM ROWS FROM (f() AS x)
