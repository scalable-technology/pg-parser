-- M2c-8: keywords used as names in the seed grammar. Column references take
-- ColId (IDENT, unreserved and col_name keywords), `AS` aliases take
-- ColLabel (every keyword), bare aliases take BareColLabel (IDENT and the
-- BARE_LABEL keywords). A keyword name's value is its kwlist.h name
-- (lowercase), whatever its case in the SQL. Every unit must be equal.

-- Column references: unreserved and col_name keywords, any case, next to
-- quoted and U& names.
SELECT abort;
SELECT ABORT, Abort, "ABORT", "abort";
SELECT name, nulls, format, without, uescape, at, operator;
SELECT int, coalesce, between, time, row, values, exists, national, char;
SELECT interval, setof, xmlelement, json_object, grouping, treat, trim;
SELECT U&"!0061bort" UESCAPE '!', U&"abort", abort;
SELECT (abort), ((INT)), ( ( coalesce ) );

-- A keyword column reference, then an alias.
SELECT abort AS a, int i, coalesce AS from, between abort;
SELECT abort abort, nulls nulls, format AS format;
SELECT (abort) AS select, (int) left;
SELECT time zone, interval year1, char c;

-- AS ColLabel: every category, and the keywords the lookahead may rewrite
-- (not rewritten here).
SELECT 1 AS abort, 2 AS int, 3 AS left, 4 AS from, 5 AS select;
SELECT 1 AS AS, 2 AS isnull, 3 AS notnull, 4 AS with, 5 AS without;
SELECT 1 AS nulls, 2 AS format, 3 AS not, 4 AS default, 5 AS true;
SELECT 1 AS precision, 2 AS varying, 3 AS day, 4 AS overlaps;
SELECT 1 AS ABORT, 2 AS Select, 3 AS "Select", 4 AS U&"!0061" UESCAPE '!';

-- BareColLabel: the BARE_LABEL keywords of every category.
SELECT 1 abort, 2 between, 3 left, 4 not, 5 default, 6 true, 7 null;
SELECT 1 uescape, 2 nulls, 3 format, 4 name, 5 INT, 6 Coalesce;
SELECT 1 all, 2 distinct, 3 select, 4 table, 5 case, 6 end;
SELECT 'x' abort, $1 between, (1) left, a not, abort uescape;

-- Bare labels that could also continue an expression (AND, OR, IS, ...):
-- a label only when the target ends right after them.
SELECT 1 and, 2 or, 3 is, 4 at, 5 collate, 6 in, 7 like;
SELECT 1 ilike, 2 similar, 3 operator, 4 between;
SELECT a and;
SELECT (a) or;

-- Casts, then a keyword alias.
SELECT 'x'::int abort, 'y'::abort AS from, NULL::double precision and;
SELECT 'x'::a.b nulls, 'x'::bit AS bit, 'x'::char(1)[] between;

-- Keyword names inside type modifiers.
SELECT 1::a(abort, INT, (coalesce));

-- DEFAULT is an expression of its own (SetToDefault).
SELECT default;
SELECT DEFAULT, (default), default::int, DEFAULT AS d, default x;
SELECT default abort, default AS from, ((DEFAULT)) left;

-- The comment blocks the UESCAPE clause, so UESCAPE is a bare label.
SELECT U&'x' /* c */ UESCAPE;
SELECT U&'x' -- c
  UESCAPE, 1;
