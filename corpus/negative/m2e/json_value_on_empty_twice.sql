-- M2e-11: a second ON EMPTY: at its EMPTY.
SELECT json_value(a, '$' NULL ON EMPTY NULL ON EMPTY)
