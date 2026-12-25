-- M2d-6: IS reduces the LIKE, so ESCAPE has no pattern operator left.
SELECT a LIKE b IS NULL ESCAPE c
