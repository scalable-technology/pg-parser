-- M2e-10: json_aggregate_func filter_clause: one FILTER.
SELECT json_objectagg(a : b) FILTER (WHERE c) FILTER (WHERE d)
