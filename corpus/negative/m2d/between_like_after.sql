-- M2d-7: LIKE is on BETWEEN's %nonassoc row: the error is at LIKE.
SELECT a BETWEEN b AND c LIKE d
