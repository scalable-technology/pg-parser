-- M2d-7: SYMMETRIC is reserved, so no bound: the error is at the second one.
SELECT a BETWEEN SYMMETRIC SYMMETRIC b AND c
