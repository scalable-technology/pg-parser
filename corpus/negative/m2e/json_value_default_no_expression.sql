-- M2e-11: DEFAULT takes an a_expr: at ON.
SELECT json_value(a, '$' DEFAULT ON ERROR)
