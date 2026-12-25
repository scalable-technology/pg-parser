-- M2e-3: a BETWEEN lower bound (b_expr) has no IS JSON.
SELECT a BETWEEN f(b) FILTER (WHERE c) IS NOT JSON AND d;
