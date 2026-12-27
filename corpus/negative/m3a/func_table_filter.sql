-- M3a-4: FILTER after a function table is an alias: a syntax error at WHERE.
SELECT * FROM f(a) FILTER (WHERE a)
