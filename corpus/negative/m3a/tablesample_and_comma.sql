-- M3a-2: AND in a TABLESAMPLE argument is the operator: a syntax error at the comma.
SELECT * FROM t TABLESAMPLE system (a and, b)
