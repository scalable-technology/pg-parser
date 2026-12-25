-- M2e-3: one WITHIN GROUP per call.
SELECT f(a) WITHIN GROUP (ORDER BY a) within group (order by b);
