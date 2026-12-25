-- M2e-10: the null clause comes before RETURNING.
SELECT json_object('a' : 1 RETURNING text NULL ON NULL)
