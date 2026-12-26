-- M2e-11: ON EMPTY comes before ON ERROR: at NULL.
SELECT json_value(a, '$' ERROR ON ERROR NULL ON EMPTY)
