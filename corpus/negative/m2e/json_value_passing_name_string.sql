-- M2e-11: a PASSING name is a ColLabel, no string: at 'x'.
SELECT json_value(a, '$' PASSING b AS 'x')
