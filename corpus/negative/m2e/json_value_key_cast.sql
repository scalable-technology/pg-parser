-- M2e-10: c_expr VALUE_P json_value_expr: a cast is an a_expr, no c_expr.
SELECT json_object(a::int VALUE 1)
