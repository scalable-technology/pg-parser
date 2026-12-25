-- M2e-11: json_wrapper_behavior comes before json_quotes_clause_opt: at WITH.
SELECT json_query(a, '$' KEEP QUOTES WITH WRAPPER)
