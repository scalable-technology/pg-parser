-- M2e-3: one FILTER per call.
SELECT f(a) FILTER (WHERE a) FILTER (WHERE a);
