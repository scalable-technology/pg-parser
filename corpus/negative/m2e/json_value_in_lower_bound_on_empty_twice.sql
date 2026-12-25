-- M2e-11: the same rejection in a BETWEEN lower bound: at the second EMPTY.
SELECT a BETWEEN json_value(b, '$' DEFAULT 1 ON EMPTY DEFAULT 2 ON EMPTY) AND c
