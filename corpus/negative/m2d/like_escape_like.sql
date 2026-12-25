-- M2d-6: the ESCAPE rule is %prec LIKE, so a LIKE after its escape is %nonassoc.
SELECT a LIKE b ESCAPE c LIKE d
