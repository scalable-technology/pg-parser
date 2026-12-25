-- M2e-2: function calls (gram.y func_application): no arguments, positional
-- a_expr arguments, '*' and ALL; the func_name a type_function_name, a
-- quoted name or a qualified ColId. Each tree must equal the oracle's.
SELECT f(1);
SELECT a.b(1);
SELECT f();
SELECT f(*);
SELECT f(a, b + 1);
SELECT a.b.f(1);
SELECT left(a, 1);
SELECT "F"(1);
SELECT count(*);
SELECT f(ALL a);
SELECT f(ALL a, b);
SELECT int.f(1), a.select(1), coalesce.f(1);
SELECT current_schema(), collation(1), authorization(1), double(1);
SELECT f(a.*, DEFAULT, (a).b, a[1], 1::int, text 'x');
SELECT f(f(1), count(*), g(), h(ALL 1));
SELECT f(1)::int, count(*)::int[], - f(1), f(1) IS NULL, f(1) COLLATE c;
SELECT 1 + f(1) * g() || h(a);
SELECT a BETWEEN f(1) AND g(2), a IN (f(1), g()), a = ANY (f(1));
SELECT a BETWEEN b IS DISTINCT FROM f(1) AND c, a BETWEEN - f(1) AND c;
SELECT f(a AND b, NOT c, a BETWEEN b AND c, a IS NULL);
SELECT (f(1)).a, (count(*))[1];
SELECT f(1) AS filter, f(1) x, count(*) AS over;
-- A string or $n after the ')' makes a typed literal, as before.
SELECT f(1) 'x', a.b(1) $1, a(a(1)) 'x';
