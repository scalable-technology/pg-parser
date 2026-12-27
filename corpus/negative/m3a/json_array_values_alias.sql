-- M3a-4: a VALUES query in JSON_ARRAY takes no alias: a syntax error at x.
SELECT json_array(VALUES (1) x)
