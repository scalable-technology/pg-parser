-- M2e review fix: a U& identifier (with or without UESCAPE) in every M2e
-- place that reads a name. gram.y's param_name is a type_function_name,
-- which takes IDENT, so a U& identifier is a param_name too. Every unit is
-- accepted by the oracle and parses to the same tree.
SELECT f(U&"q" => a);
SELECT f(U&"q" := a);
SELECT f(U&"a!0062" UESCAPE '!' => a);
SELECT f(b, U&"q" => a);
SELECT f(U&"q" => a, U&"r" => U&"s");
SELECT f(VARIADIC U&"q" => a);
SELECT f(U&"q" => a) FILTER (WHERE true);
SELECT f(U&"q" => a ORDER BY b);
SELECT U&"f"(U&"q" => a), s.U&"f"(U&"q" := a);
SELECT int4(U&"q" => a), f(U&"q" => a)::int;
SELECT f(U&"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" => 1);
SELECT substring(U&"q" => a), substring(b, U&"q" => a);
SELECT substring(a, U&"q" := b, c);
SELECT overlay(U&"q" => a), overlay(a, U&"q" => b);
SELECT json_object(U&"q" => a);
SELECT a BETWEEN f(U&"q" => b) AND c;
-- The other names M2e reads: each was equal before this fix.
SELECT f("q" => a), U&"q"(x => a);
SELECT xmlelement(NAME U&"e"), xmlelement(NAME U&"e!0062" UESCAPE '!', 'x');
SELECT xmlpi(NAME U&"p"), xmlpi(NAME U&"p", 'x');
SELECT xmlelement(NAME e, xmlattributes(a AS U&"x", U&"b"));
SELECT xmlforest(a AS U&"x", U&"b", c AS U&"y!0062" UESCAPE '!');
SELECT json_exists(a, '$' PASSING 1 AS U&"x");
SELECT json_value(a, '$' PASSING 1 AS U&"x", 2 AS U&"y!0062" UESCAPE '!');
SELECT json_query(a, '$' PASSING 1 AS U&"x");
SELECT json_object(U&"k" : 1), json_object(U&"k" VALUE 1), json_objectagg(U&"k" : 1);
SELECT extract(U&"year" FROM a), extract(U&"y!0065ar" UESCAPE '!' FROM a);
SELECT trim(U&"a" FROM b), trim(BOTH U&"a" FROM b), position(U&"a" IN b);
SELECT xmlexists('x' PASSING BY REF U&"a");
SELECT f(a ORDER BY b USING OPERATOR(U&"s".<));
