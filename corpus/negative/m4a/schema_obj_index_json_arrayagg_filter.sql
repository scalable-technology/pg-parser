CREATE INDEX ON t (json_arrayagg(a) filter (where true))
