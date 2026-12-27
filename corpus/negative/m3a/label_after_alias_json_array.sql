-- M3a-2: no table_ref takes a label in JSON_ARRAY(SELECT ...): a syntax error at and.
SELECT json_array(SELECT a FROM t x and RETURNING text)
