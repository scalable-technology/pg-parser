-- M3a-4: ROWS FROM, with column definitions per function, WITH ORDINALITY,
-- aliases and LATERAL. Each unit is accepted by the oracle and parses to the
-- same tree.
SELECT * FROM (SELECT * FROM ROWS FROM (f((SELECT * FROM g()))) x) s;
SELECT * FROM LATERAL rows from (f());
SELECT * FROM LATERAL ROWS FROM (f()) WITH ORDINALITY;
SELECT * FROM LATERAL ROWS FROM (f(a), g(b) AS (c int)) WITH ORDINALITY AS x (y, z, n);
SELECT * FROM rows;
SELECT * FROM ROWS FROM (coalesce(1), current_date, cast(1 as int));
SELECT * FROM ROWS FROM (f() AS (a int), g() AS (b text));
SELECT * FROM ROWS FROM (f(), g() AS (a int)) WITH ORDINALITY AS x (y, z);
SELECT * FROM ROWS FROM (f());
SELECT * FROM ROWS FROM (f()) AS (a int);
SELECT * FROM ROWS FROM (f()) WITH ORDINALITY AS x (a int);
SELECT * FROM ROWS FROM (f()) x (a int);
SELECT * FROM ROWS FROM (json_arrayagg(v));
SELECT * FROM ROWS FROM (json_object('a': 1), json_array(1, 2), json_objectagg(k: v), xmlelement(name a), trim('a'), current_user);
SELECT * FROM ROWS FROM (unnest(a), f(b) AS (x int)) WITH ORDINALITY;
SELECT * FROM rows x;
