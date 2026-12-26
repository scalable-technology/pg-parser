-- M2e-3: a BETWEEN lower bound (b_expr) has no IS JSON.
SELECT a BETWEEN p(b) WITHIN GROUP (ORDER BY c) IS JSON AND d;
