-- M2e-3: func_expr's action: multiple ORDER BY clauses.
SELECT f(a ORDER BY a) WITHIN GROUP (ORDER BY b);
