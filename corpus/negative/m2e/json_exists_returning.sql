-- M2e-11: JSON_EXISTS takes no RETURNING (json_on_error_clause_opt only): at RETURNING.
SELECT json_exists(a, '$' RETURNING int)
