-- M2d-8: after a + ANY (b) the pending = is nonassoc with the next =.
SELECT x = a + ANY (b) = c
