-- M3a-4: a column definition takes no constraint: a syntax error at NOT.
SELECT * FROM f() AS (a int NOT NULL)
