-- M3a-1: rejected by the oracle; pg-parser gives its syntax error.
SELECT json_array(select a where b and returning text)
