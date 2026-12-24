-- M2c-11: typed literals (AexprConst): `func_name Sconst`,
-- `func_name '(' func_arg_list ')' Sconst`, `ConstTypename Sconst`,
-- `ConstInterval Sconst opt_interval`, `ConstInterval '(' Iconst ')' Sconst`,
-- `N'...'`, and libpg_query patch 01's PARAM form of each. Each is a
-- TypeCast at location -1 over the string (or ParamRef) at its own token,
-- with the TypeName at the type's first token. Every unit must be equal.

-- The forms the task names.
SELECT text 'x', a.b 'x', "t" 'x', varchar(10) 'x', numeric(10,2) '1';
SELECT INT '1', BIT '1', CHAR(3) 'x', TIMESTAMP WITH TIME ZONE 'x';
SELECT INTERVAL '1' DAY, INTERVAL '1' HOUR TO SECOND(3), INTERVAL(2) '1';
SELECT N'x', a $1;

-- func_name: type_function_name (IDENT, quoted, U&, unreserved and
-- type_func_name keywords) or ColId with `.attr_name` parts.
SELECT "Text" 'x', U&"t" 'x', U&"d!0061t" UESCAPE '!' 'x', abort 'x';
SELECT nulls 'x', without 'x', format 'x', double 'x', left 'x', collation 'x';
SELECT current_schema 'x', isnull 'x', verbose 'x';
SELECT a.b.c 'x', a.b.c.d 'x', "a".b 'x', int.b 'x', coalesce.b 'x', interval.a 'x';
SELECT a.select 'x', a."from" 'x', national.x 'y', abort.abort 'x';

-- Every string spelling.
SELECT a E'x\n', a $$x$$, a $q$x$q$, a U&'x', a U&'!0061' UESCAPE '!', a 'it''s';
SELECT a 'x'
'y', int 'x'
'y';

-- func_name '(' func_arg_list ')' Sconst: typmods are a_exprs.
SELECT a(1) 'x', a.b(1, 2) 'x', a(b) 'x', a('y') 'x', a($1) 'x', a(1.5) 'x';
SELECT a(NULL, true, B'1', X'f') 'x', a.b.c(1) 'x', double(1) 'x', left(1) 'x';
SELECT a((1)) 'x', a(b[1]) 'x', a(b.c) 'x', a($1[1:2]) 'x', a(1::int) 'x';
SELECT a.int(1) 'x', interval.a(1) 'x', int.a(1) 'x', current_schema(1) 'x';
SELECT "a"(1) 'x', U&"a"(1) 'x', a(DEFAULT) 'x';

-- ConstTypename: Numeric.
SELECT int 'x', integer 'x', smallint 'x', bigint 'x', real 'x', boolean 'x';
SELECT float 'x', float(1) 'x', float(24) 'x', float(25) 'x', float(53) 'x';
SELECT double precision 'x', decimal 'x', dec 'x', numeric 'x';
SELECT decimal(1) 'x', dec(1, 2) 'x', numeric(a) 'x', numeric(1::int, $1) 'x';

-- ConstTypename: ConstBit (BIT with no length has no typmods here).
SELECT bit 'x', bit varying 'x', bit(3) 'x', bit varying(3) 'x', bit(a, 1) 'x';

-- ConstTypename: ConstCharacter (no length means no typmods here).
SELECT char 'x', character 'x', varchar 'x', nchar 'x', char varying 'x';
SELECT character varying 'x', nchar varying 'x', national char 'x';
SELECT national character 'x', national char varying 'x', national character varying 'x';
SELECT char(3) 'x', character(3) 'x', varchar(3) 'x', nchar(3) 'x';
SELECT char varying(3) 'x', national character varying(3) 'x', national char(2) 'x';

-- ConstTypename: ConstDatetime and JsonType.
SELECT time 'x', time(3) 'x', time with time zone 'x', time without time zone 'x';
SELECT time(3) with time zone 'x', time(3) without time zone 'x';
SELECT timestamp 'x', timestamp(6) 'x', timestamp with time zone 'x';
SELECT timestamp without time zone 'x', timestamp(0) with time zone 'x';
SELECT timestamp(3) without time zone 'x', json 'x';

-- ConstInterval Sconst opt_interval, with every opt_interval.
SELECT interval 'x', interval 'x' year, interval 'x' month, interval 'x' day;
SELECT interval 'x' hour, interval 'x' minute, interval 'x' second;
SELECT interval 'x' second(3), interval 'x' year to month, interval 'x' day to hour;
SELECT interval 'x' day to minute, interval 'x' day to second, interval 'x' day to second(6);
SELECT interval 'x' hour to minute, interval 'x' hour to second, interval 'x' hour to second(2);
SELECT interval 'x' minute to second, interval 'x' minute to second(0);

-- ConstInterval '(' Iconst ')' Sconst.
SELECT interval(0) 'x', interval(6) 'x', interval (3) 'x';

-- Patch 01: the PARAM form of each.
SELECT a $1, a.b $2, "a" $1, abort $1, left $1, a(1) $1, a.b(1, 2) $3;
SELECT int $1, numeric(10, 2) $1, bit $1, bit varying(3) $1, char $1, char(3) $1;
SELECT national char varying $1, float(3) $1, double precision $1, json $1;
SELECT time $1, time(3) with time zone $1, timestamp without time zone $1;
SELECT interval $1, interval $1 year, interval $1 day to second(3);
SELECT interval $1 hour to second, interval(6) $1, interval $1 second(2);

-- N'...' (NCHAR then a string).
SELECT N'x', n'x', N'', N'it''s', N'a'
'b';

-- Typed literals inside parentheses, subscripts, type modifiers, CAST.
SELECT (a 'x'), ((int 'x')), (N'x'), (interval '1' day), (a(1) 'x');
SELECT b[a 'x'], b[int 'x':interval '1' day], b[:a(1) $1], $1[N'x'];
SELECT 1::t(a 'x'), 1::t(int 'x', a(1) 'y'), 1::numeric(interval '1' day);
SELECT CAST(a 'x' AS int), CAST(int 'x' AS text), CAST(interval '1' year AS t(a 'x'));
SELECT a(a 'x') 'y', a(a(a 'x') 'y') 'z', numeric(int '1') '2', bit(a 'x') 'y';
SELECT a(b(c(1) 'x') 'y', d 'z') 'w', a((b 'x')) 'y', a(CAST(b 'x' AS t)) 'y';
SELECT (text 'x').a, (text 'x')[1], (a(1) 'x').b.c, (interval '1' day)[1:2];

-- A cast after a typed literal, and an alias.
SELECT text 'x'::int, a(1) 'x'::b::c, interval '1' day::text, N'x'::text;
SELECT interval '1' year to month::interval, interval(2) '1'::text, a $1::int;
SELECT a 'x' AS b, a 'x' b, int 'x' AS "c", interval '1' day d, N'x' e;
SELECT a(1) 'x' b, interval(2) '1' AS c, a $1 b, numeric(1) '1' AS d;

-- Many in one statement.
SELECT a 'x', b 'y', c(1) 'z', int 'w', interval 'v' day, N'u', d $1;

-- M2c review: OPERATOR is a func_name everywhere but `OPERATOR '('` at an
-- expression start (that is qual_Op, corpus/sql/m2d/): alone before a
-- string or `$n`, as a part of a qualified name, and as a type.
SELECT operator 'x', OPERATOR 'x', operator $1, operator.a(1) 'x', a.operator(1) 'x';
SELECT 1::operator(54), CAST(1 AS operator(54)), 1::t(operator 'x'), a.b.operator 'x';

-- M2c review: scan.l makes `N'x'` the keyword NCHAR and a string, and
-- NCHAR is a ColLabel, so after a `.` it is an attr_name: `a.N'x'` is the
-- typed literal `a.nchar 'x'`.
SELECT a.N'x', a.b.N'x', a.N'x'::int, f(a.N'x') 'y', a.n'x', a.N'x' AS b;
