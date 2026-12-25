-- M2d-7: NOT BETWEEN is %nonassoc with itself: the error is at the second NOT.
SELECT a NOT BETWEEN b AND c NOT BETWEEN d AND e
