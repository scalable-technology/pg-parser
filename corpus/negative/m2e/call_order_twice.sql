-- M2e-3: one ORDER BY per call.
SELECT f(a ORDER BY a ORDER BY b);
