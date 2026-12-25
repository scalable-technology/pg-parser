-- M2d-1/M2d-2: the math operators, generic Op and prefix operators, with
-- their precedence against each neighbour (gram.y: `+ -` < `* / %` < `^`
-- < AT < COLLATE < UMINUS < `[` < `::`). Every unit is accepted by the
-- oracle and parses to the same tree.
-- Unary minus folds into a numeric constant (doNegate): `- 1` is the
-- AConst -1, `- - 1` is 1 under one minus, `- 1.5` is the AConst -1.5.
SELECT - 1;
SELECT - - 1;
SELECT -1.5;
SELECT - 2147483648;
SELECT - 9223372036854775808;
SELECT -a;
SELECT + 1;
SELECT + a;
SELECT - + 1;
SELECT + - 1;
-- Left associative `+ -`, `* / %` and `^`.
SELECT 1 + 2 + 3;
SELECT 1 - 2 - 3;
SELECT 1 + 2 - 3 + 4;
SELECT 1 * 2 / 3 % 4;
SELECT 2 ^ 3 ^ 2;
-- `+` against `*`, `*` against `^`, both orders.
SELECT 1 + 2 * 3;
SELECT 1 * 2 + 3;
SELECT 1 - 2 / 3;
SELECT 1 % 2 - 3;
SELECT 2 * 3 ^ 4;
SELECT 2 ^ 3 * 4;
SELECT (1 + 2) * 3;
SELECT 1 * (2 + 3);
-- UMINUS binds tighter than `^` and `*`.
SELECT - 2 ^ 2;
SELECT -a ^ 2;
SELECT 2 ^ - 2;
SELECT a * - b;
SELECT - a * b;
SELECT a - - b;
SELECT a + - 1;
-- `::` binds tighter than unary minus: the cast is under the minus.
SELECT - a::int;
SELECT -1::int;
SELECT (- 1)::int;
SELECT - a[1];
SELECT - a.b;
SELECT 1::int + 2::int * 3::int;
-- Generic operators (`Op`): below `+`, left associative among themselves.
SELECT a || b;
SELECT a || b || c;
SELECT a || b + c;
SELECT a + b || c;
SELECT a ->> 'k';
SELECT a -> 'k' ->> 'j';
SELECT a @> b;
SELECT a <@ b AND c;
SELECT a ~ b;
SELECT a !~ b;
SELECT a ~* 'x';
SELECT a # b;
SELECT a & b | c;
SELECT a << 2;
SELECT a >> 2;
SELECT a ## b;
SELECT a ?| b;
-- Prefix generic operators.
SELECT ~ a;
SELECT ~ ~ a;
SELECT ~ - a;
SELECT - ~ a;
SELECT ~ a + b;
SELECT a + ~ b;
SELECT ~ a || b;
SELECT a || ~ b;
SELECT @ a;
SELECT !! a;
SELECT |/ 25;
SELECT ||/ 27;
-- Op against comparison: Op binds tighter.
SELECT a || b = c;
SELECT a = b || c;
SELECT a ~ b < c;
