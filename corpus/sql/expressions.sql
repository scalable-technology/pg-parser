-- M2e-13: one unit per M2e form family, each in a few operator contexts
-- (the BETWEEN lower bound among them, a b_expr), and a few that mix the
-- lanes. Each tree must equal the oracle's.

-- Calls and their decorations (parser/func.rs, parser/sort.rs).
SELECT f(a) + g(b, c) * s.h() BETWEEN f(*) AND count(*) FILTER (WHERE a > 1);
SELECT a BETWEEN f(x => 1, y := 2) AND f(VARIADIC b) OR f(a, VARIADIC ARRAY[1, 2]);
SELECT - f(DISTINCT a ORDER BY b DESC NULLS LAST, c USING <) IS NULL;
SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a) FILTER (WHERE b) < 2 AND NOT f(ALL a);
SELECT f(DISTINCT x ORDER BY substring(y from 1)) FILTER (WHERE exists (SELECT 1));

-- CASE (parser/special.rs).
SELECT CASE WHEN a THEN 1 ELSE 2 END + CASE b WHEN 1 THEN c END BETWEEN CASE WHEN d THEN 3 END AND 4;
SELECT CASE WHEN a IS JSON THEN json_object('k' : coalesce(b, 1)) END;
SELECT a = ANY (ARRAY[CASE a WHEN 1 THEN 2 END]) IS NOT TRUE;

-- The COALESCE family and the value functions (parser/special.rs).
SELECT coalesce(a, b) || nullif(c, d) LIKE greatest(1, 2)::text ESCAPE least(e, f);
SELECT a BETWEEN coalesce(b, 1) AND grouping(c, d) + collation for (e);
SELECT current_date - current_timestamp(2) < localtime AND current_user = session_user;
SELECT a BETWEEN current_time(1) AND localtimestamp OR current_catalog IS NULL OR current_schema IS NOT NULL OR system_user = user;

-- The SQL-syntax functions (parser/sqlfunc.rs).
SELECT extract(year from a) + position('x' in b) BETWEEN overlay(c placing 'y' from 1 for 2)::int AND 9;
SELECT substring(a from 1 for 2) || trim(both 'x' from b) || trim(leading from c) || normalize(d, nfkc);
SELECT a BETWEEN substring(b similar c escape '#') AND treat(d as numeric(10, 2)) IS DISTINCT FROM substring(e, 1);
SELECT trim(trailing 'a' from c, 'b') = trim(d) AND NOT overlay(e placing f from 2) IS NULL;

-- Arrays and rows, OVERLAPS (parser/array_row.rs).
SELECT ARRAY[1, 2] || ARRAY[[3], [4]] = ARRAY[]::int[] OR ROW(a, b) < ROW(c, d);
SELECT ARRAY[ROW(1, xmlelement(name a))];
SELECT a BETWEEN (ARRAY[1, 2])[1] AND 3 AND (b, c) IN ((1, 2), (3, 4));
SELECT (a, b) OVERLAPS (c, d) AND ROW(e, 1) OVERLAPS ROW(f, 2) OR ROW() IS NULL;

-- SubLinks (parser/sublink.rs).
SELECT (SELECT 1) + (SELECT a)[1] BETWEEN - EXISTS (SELECT 1) AND ARRAY(SELECT 2);
SELECT a IN (SELECT 1) AND b NOT IN (SELECT 2) OR c = ANY (SELECT 3) OR d < ALL ((SELECT 4));
SELECT a BETWEEN (SELECT 1) AND json_value(b, '$');
SELECT a LIKE ANY (SELECT 'x') AND EXISTS (SELECT *) IS TRUE;

-- XML (parser/xml.rs).
SELECT xmlconcat(a, b) IS DOCUMENT AND xmlelement(name x, xmlattributes(c AS d), e) IS NOT NULL;
SELECT a BETWEEN xmlparse(document b) AND xmlroot(c, version '1.0', standalone yes)::text;
SELECT xmlforest(a, b AS c) || xmlpi(name x, 'y') || xmlserialize(content d as text indent);
SELECT xmlexists('//x' passing by ref a) AND NOT xmlexists(b passing c by value);

-- The JSON constructors (parser/json.rs).
SELECT json_object('a' : 1, 'b' VALUE 2 ABSENT ON NULL WITH UNIQUE KEYS RETURNING jsonb) || json_array(1, 2 NULL ON NULL);
SELECT a BETWEEN json_array(SELECT 1) AND json_scalar(b) OR json_object() IS NULL;
SELECT json_objectagg(k : v) FILTER (WHERE a) || json_arrayagg(v ORDER BY k ABSENT ON NULL) = json_parse('{}');
SELECT json_serialize(a RETURNING bytea) = json(b WITH UNIQUE KEYS)::bytea;

-- The JSON query functions (parser/json.rs).
SELECT json_value(a, '$.x' RETURNING int DEFAULT 0 ON EMPTY ERROR ON ERROR) + 1 BETWEEN json_value(b, '$') AND 9;
SELECT json_query(a, '$' PASSING b AS x WITH WRAPPER OMIT QUOTES) || json_exists(c, '$.y' FALSE ON ERROR)::text;
SELECT NOT json_exists(a, '$') AND json_query(b FORMAT JSON, '$' RETURNING jsonb EMPTY ARRAY ON EMPTY) IS NOT NULL;

-- IS [NOT] JSON (parser/json.rs).
SELECT a IS JSON AND b IS NOT JSON OBJECT WITH UNIQUE KEYS OR c IS JSON ARRAY IS TRUE;
SELECT a BETWEEN (b IS JSON) AND c IS JSON SCALAR;
SELECT json_array(a) IS JSON ARRAY AND coalesce(b, c) IS NOT JSON VALUE;
