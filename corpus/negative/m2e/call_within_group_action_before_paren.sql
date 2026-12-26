-- M2e-3: the action runs before the '(' is read.
SELECT f(DISTINCT a) WITHIN GROUP (ORDER BY b)(1);
