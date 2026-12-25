-- M2e-11: JSON_EXISTS takes no ON EMPTY: at EMPTY.
SELECT json_exists(a, '$' NULL ON EMPTY)
