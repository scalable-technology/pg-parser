-- M2e-3: call decorations (gram.y func_application, func_arg_expr,
-- func_expr's within_group_clause and filter_clause; sortby). Each tree
-- must equal the oracle's.
-- Named arguments, before and after positional ones.
SELECT f(x := 1);
SELECT f(a => 1, b := 2);
SELECT f(a => 1, 2);
SELECT f(1, a => 2), left(a => 1), f(filter => 1, "A" := 2);
SELECT f(a => DEFAULT, b => a.*, c => (a).b, d => a[1], e => 1::int, g => text 'x');
SELECT a.b(1, c => b 'x'), a(a(b => 1)) 'x';
-- VARIADIC, first or last.
SELECT f(VARIADIC a);
SELECT f(a => 1, VARIADIC b);
SELECT f(VARIADIC a => 1), f(a, VARIADIC b := 1);
SELECT f(VARIADIC a ORDER BY b, c), f(a, VARIADIC b ORDER BY c);
-- DISTINCT and ALL with ORDER BY.
SELECT count(DISTINCT a), f(DISTINCT a, b), f(DISTINCT a => 1, b);
SELECT string_agg(DISTINCT a, ',' ORDER BY b DESC NULLS LAST);
SELECT f(ALL a ORDER BY a), f(DISTINCT a ORDER BY a);
-- ORDER BY: ASC, DESC, USING, NULLS FIRST, NULLS LAST.
SELECT f(a ORDER BY a), f(a ORDER BY a ASC), f(a ORDER BY a DESC);
SELECT f(a ORDER BY a NULLS FIRST, b ASC NULLS LAST, c DESC NULLS FIRST);
SELECT f(a ORDER BY a USING <), f(a ORDER BY a USING !=), f(a ORDER BY a USING <<);
SELECT f(a ORDER BY a USING OPERATOR(pg_catalog.<));
SELECT f(a ORDER BY a USING OPERATOR(a.b.<) NULLS LAST, b USING > NULLS FIRST);
SELECT f(a ORDER BY a.*, DEFAULT, b COLLATE c, c::int DESC, a + 1, f(b ORDER BY c));
SELECT f(a, b ORDER BY a), f(a => 1 ORDER BY b);
-- WITHIN GROUP and FILTER.
SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a);
SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a DESC, b USING <);
SELECT count(*) FILTER (WHERE a > 1);
SELECT count(*) WITHIN GROUP (ORDER BY a), f() WITHIN GROUP (ORDER BY a), f() FILTER (WHERE a);
SELECT f(a) WITHIN GROUP (ORDER BY a USING <) FILTER (WHERE b);
SELECT f(*) WITHIN GROUP (ORDER BY a) FILTER (WHERE b);
SELECT f(a, b ORDER BY c) FILTER (WHERE d AND e IS NULL);
SELECT f(a) FILTER (WHERE f(b) FILTER (WHERE c));
-- As operands, in a BETWEEN lower bound, with casts and labels.
SELECT f(a) FILTER (WHERE x)::int, - f(a => 1), f(VARIADIC a) IS NULL;
SELECT f(a) FILTER (WHERE a) AS x, f(a) WITHIN GROUP (ORDER BY a) x;
SELECT a BETWEEN f(b) FILTER (WHERE c) AND d;
SELECT a BETWEEN p(b) WITHIN GROUP (ORDER BY c) AND f(VARIADIC d);
SELECT a BETWEEN f(b => 1) AND f(c ORDER BY d), a IN (f(a => 1), count(DISTINCT b));
SELECT (f(a) FILTER (WHERE b)).c, (p(1) WITHIN GROUP (ORDER BY a))[1];
