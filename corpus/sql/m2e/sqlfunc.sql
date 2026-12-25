-- M2e-6: the SQL-syntax functions of func_expr_common_subexpr (EXTRACT,
-- NORMALIZE, OVERLAY, POSITION, SUBSTRING, TREAT, TRIM), each alternative.
-- Every unit is accepted by the oracle and parses to the same tree.
SELECT extract(year from a);
SELECT extract(month from a), extract(day from a), extract(hour from a), extract(minute from a), extract(second from a);
SELECT extract(epoch from a), extract("EPoch" from a), extract(U&"x" from a);
SELECT extract('x' from a), extract(E'x' from a), extract(U&'x' from a), extract($$x$$ from a), extract($1 from a);
SELECT normalize(a), normalize(a, nfc), normalize(a, NFD), normalize(a, nfkc), normalize(a, nfkd);
SELECT overlay(a placing b from c for d), overlay(a placing b from c), overlay(a, b), overlay(), overlay(a => b), overlay(a, b := c);
SELECT position(a in b), position(a + b in c || d), position(a is distinct from b in c), position(a is document in b), position((a in (b)) in c), position(a in (b));
SELECT substring(a from b for c), substring(a for b from c), substring(a from b), substring(a for b), substring(a similar b escape c);
SELECT substring(a, b), substring(), substring(a => b), substring(a || b similar c escape d), substring(a similar b like c escape d escape e);
SELECT substring(a similar b similar to c escape d escape e), substring(- a similar b escape c);
SELECT treat(a as int), treat(a as foo.bar), treat(a as int[]), treat(a as varchar(3)), treat(a as setof int), treat(a as double precision);
SELECT treat(a as timestamp with time zone), treat(a as "char"), treat(a as interval day), treat(a as bit varying(3)), treat(a as a.b.c.d), treat(a as int array[3]);
SELECT trim(both 'x' from a), trim(both from a), trim(leading a), trim(trailing a, b), trim(a from b, c), trim(from a, b), trim(a);
SELECT a BETWEEN position(b in c) AND d, a BETWEEN substring(b from c) AND d, a BETWEEN trim(b) AND c, a BETWEEN substring() AND c;
SELECT extract(year from a)::int, position(a in b)::int, trim(a)::text::int;
SELECT extract, trim, substring, position;
SELECT trim.a, position.b;
SELECT position(position(a in b) in position(c in d));
SELECT substring(substring(a from 1) from 1), trim(both trim(a) from x), overlay(overlay(a placing b from 1) placing c from 2);
SELECT substring(a from b for c) + 1, - trim(a), position(a in b) is null, extract(year from a) between 1 and 2;
