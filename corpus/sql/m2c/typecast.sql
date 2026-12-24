-- M2c-10: `CAST '(' a_expr AS Typename ')'` (func_expr_common_subexpr), a
-- TypeCast at the CAST keyword, and how `::` combines with indirection.
-- Every unit must be equal.

-- Every type family of M2c-6 and M2c-7.
SELECT CAST(1 AS int), CAST(1 AS integer), CAST(1 AS smallint), CAST(1 AS bigint);
SELECT CAST(1 AS real), CAST(1 AS float), CAST(1 AS float(3)), CAST(1 AS float(53));
SELECT CAST(1 AS double precision), CAST(1 AS boolean), CAST(1 AS double);
SELECT CAST(1 AS decimal), CAST(1 AS dec(3)), CAST(1 AS numeric(10, 2));
SELECT CAST(1 AS bit), CAST(1 AS bit(3)), CAST(1 AS bit varying), CAST(1 AS bit varying(3));
SELECT CAST(1 AS char), CAST(1 AS character(2)), CAST(1 AS varchar), CAST(1 AS varchar(3));
SELECT CAST(1 AS char varying(3)), CAST(1 AS nchar), CAST(1 AS national character varying(4));
SELECT CAST(1 AS time), CAST(1 AS time(3)), CAST(1 AS time with time zone);
SELECT CAST(1 AS time(3) without time zone), CAST(1 AS timestamp), CAST(1 AS timestamp(6) with time zone);
SELECT CAST(1 AS interval), CAST(1 AS interval(3)), CAST(1 AS interval year);
SELECT CAST(1 AS interval year to month), CAST(1 AS interval day to second(3));
SELECT CAST(1 AS interval hour to minute), CAST(1 AS interval second(2));
SELECT CAST(1 AS json), CAST(1 AS SETOF int), CAST(1 AS setof a.b(1)[]);

-- Generic, qualified and quoted names, type modifiers, keyword names.
SELECT CAST(1 AS text), CAST(1 AS pg_catalog.int4), CAST(1 AS a.b.c(1, $1)[]);
SELECT CAST(1 AS "Int"), CAST(1 AS "cast"), CAST(1 AS U&"t"), CAST(1 AS a.select);
SELECT CAST(1 AS abort), CAST(1 AS nulls), CAST(1 AS left), CAST(1 AS a(b, 'x', 1.5));

-- Array bounds.
SELECT CAST(1 AS int[]), CAST(1 AS int[3]), CAST(1 AS int[3][4]), CAST(1 AS int[][]);
SELECT CAST(1 AS int ARRAY), CAST(1 AS int ARRAY[3]), CAST(1 AS setof text[]);
SELECT CAST(1 AS national char varying(3) ARRAY[2]), CAST(1 AS interval day[]);

-- Operands: constants, names, params, parens, subscripts, indirection.
SELECT CAST('x' AS text), CAST(E'x' AS text), CAST($$x$$ AS text), CAST(U&'x' AS text);
SELECT CAST(B'1' AS bit), CAST(X'1F' AS bit), CAST(1.5 AS numeric), CAST(2147483648 AS int8);
SELECT CAST(true AS int), CAST(false AS int), CAST(null AS int), CAST(default AS int);
SELECT CAST(a AS int), CAST(a.b AS int), CAST(a.* AS int), CAST(a.b.* AS int);
SELECT CAST($1 AS int), CAST($1[1] AS int), CAST($1.a AS int), CAST(a[1].b AS int);
SELECT CAST((1) AS int), CAST(((1)) AS int), CAST((a).b AS int), CAST(a[1:2] AS int[]);
SELECT CAST(1::int AS text), CAST(1::int::text AS int), CAST((1::int) AS text);
SELECT CAST(abort AS int), CAST(nulls AS int), CAST(int AS int);

-- Nested CASTs, CAST in type modifiers and subscripts, `::` after CAST.
SELECT CAST(CAST(1 AS int) AS text), CAST(CAST(CAST(1 AS a) AS b) AS c);
SELECT CAST((CAST(1 AS a)) AS b), (CAST(1 AS int)), ((CAST(1 AS int)));
SELECT CAST(1 AS a(CAST(2 AS int))), CAST(1 AS a(CAST(1 AS b(CAST(1 AS c)))));
SELECT 1::a(CAST(1 AS int)), a[CAST(1 AS int)], a[CAST(1 AS int):CAST(2 AS int)];
SELECT CAST(a[CAST(1 AS int)] AS b), CAST(1 AS int)::text, CAST(1 AS int)::text[];
SELECT CAST(1 AS int)::int[1], CAST(1 AS t)::u.f, CAST(1 AS int) ::text::a(1);
SELECT (CAST(1 AS t)).f, (CAST(1 AS t))[1], (CAST(1 AS t)).*, (CAST(1 AS t))[1:2].a;

-- Spelling: case, spacing, comments.
SELECT cast(1 as int), CAST (1 AS int), CAST( 1 AS int ), CAST/*c*/(1/*c*/AS/*c*/int);

-- Aliases after a CAST.
SELECT CAST(1 AS int) a, CAST(1 AS int) AS b, CAST(1 AS int) "c", CAST(1 AS int) cast;
SELECT CAST(1 AS int) AS cast, CAST(1 AS int)AS x, CAST(1 AS int) abort;

-- `::` with indirection (M2c-9): the list comes first, a whole cast takes none.
SELECT (a::t).f, (a::t)[1], (a::t).*, (a::t)[1:2], ((a::t)).f;
SELECT a::int[], a::int[3], a[1]::t, a[1:2]::t[], a.b[1]::t, $1[1]::t;
SELECT (x)::t, ((x))::t, (x).y::t, (x)[1]::t, a::t::u[], a::t[]::u;
SELECT (a::t::u).f, ((a)::t).f, (a[1]::t)[2], (a.b::t).c.d;
