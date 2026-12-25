-- M2e-10: JSON_ARRAY(select_no_parens ...) has no null clause: ABSENT/NULL is a label or an error.
SELECT json_array(SELECT 1 NULL ON NULL)
