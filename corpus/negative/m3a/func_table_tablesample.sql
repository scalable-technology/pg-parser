-- M3a-4: a function table takes no TABLESAMPLE: a syntax error at it.
SELECT * FROM f() TABLESAMPLE system (1)
