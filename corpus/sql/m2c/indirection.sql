-- M2c-9: qualified names and indirection. `columnref: ColId indirection`
-- splits the '.' names before the first subscript into ColumnRef.fields and
-- puts the rest in an A_Indirection; `$n` and a parenthesized expression
-- take `opt_indirection` as an A_Indirection over them; a target `*` is a
-- ColumnRef with one A_Star field. Every unit must be equal.

-- Two- to four-part names, quoted, U& and keyword parts.
SELECT a.b, a.b.c, a.b.c.d;
SELECT "A"."B", "a b".c, U&"!0061" UESCAPE '!'.U&"b", A.B.C;
SELECT abort.a, int.a, nulls.a, format.a, time.zone, char.varchar;
SELECT a.from, a.select, a.left, a.abort, a.nulls, a.with, a.format;
SELECT a.without, a.int, a.default, a.true, a.null, a.as;
SELECT a .b, a. b, a . b . c;

-- '.*' last.
SELECT a.*, a.b.*, a.b.c.*, "a".*;
SELECT *;
SELECT *, a;
SELECT a, *, *;
SELECT *, a.*, b.c.*;

-- Subscripts: constants, params, names, parens and casts inside.
SELECT a[1], a[$1], a[b], a[(1)], a[1::int], a['x'], a[b.c];
SELECT a[b.c[1]], a[(b).c], a[a[a[1]]], a [1], a[ 1 ];
SELECT a[1][2], a[1][2][3], a[2147483648], a[true];
SELECT a[default], a[null], a[$1::int[]], a[(a).b[1]];

-- Slices with omitted bounds.
SELECT a[1:2], a[:2], a[1:], a[:], a[ : ], a[$1:$2], a[b:c];
SELECT a[1:2][3], a[1][2:3], a[:][:], a[(1):(2)];

-- Mixed field selection and subscripts.
SELECT a.b[1].c[2:3].*, a[1].b, a.b.c[1], a[1].*, a.b[1].c.d;
SELECT a[1]::int, a.b::int, a.b[1]::int[], a.*::int, a[1:2]::text;

-- $n with indirection.
SELECT $1[1], $1.f, $1.*, $1[1:2].f, $1.f[1], $2.a.b;

-- A parenthesized expression with indirection.
SELECT (a).b, (a).*, (a)[1], ((a).b).c, (a).b.c, ((a)).b;
SELECT ((a)[1])[2], (a.b).c, (a.*).b, (a.*), (1).a, ('x').a;
SELECT (a::int)[1], (default).a, ($1).b, (a[1]).b[2:3].*;
SELECT (a).b::int, ((a).b)::c.d;

-- Aliases after indirection.
SELECT a.b c, a[1] b, a.* x, t.* AS x, a.b AS c, (a).b c;
SELECT a[1] "b", a[1] abort, a.b abort, a.* abort, $1.f AS g;

-- Inside type modifiers.
SELECT 1::a(b.c), 1::a(b[1]), 1::a((b).c), 1::a($1[1]);
