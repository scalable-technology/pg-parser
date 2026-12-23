-- M2b-13: the seed grammar with every decoded token value: strings,
-- escapes, dollar quotes, U& strings and names, numbers, bit strings,
-- quoted names, $n parameters, TRUE, FALSE and NULL. Every unit must be equal.
SELECT 'abc', '', 'it''s', '''', 'back\slash', 'é€😀', ' -- not a comment ';
SELECT 'a'
'b', 'c'
  
	'd' AS joined, 'x''y'
'''z';
SELECT E'tab\there', E'\x41\101\u0042\U00000043', E'q\'s', e'\\', E'a''b', E'\é';
SELECT E'\b\f\n\r\t\v', E'\7\77\101', E'\x7\x7F\xg', E'\uD83D\uDE00', E'\xe2\x82\xac';
SELECT E'one'
'two', E'\''
'\'';
SELECT $$dollar$$, $tag$ a $$ b $tag$, $$it's$$, $_9$x$_9$, $$$$, $é$ü$é$;
SELECT U&'d\0061t\+000061', u&'\00e9', U&'\D83D\DE00', U&'\\', U&'it''s';
SELECT U&'d!0061t' UESCAPE '!', U&'a!!b' UESCAPE '!' AS u, U&'\0041' UESCAPE '#';
SELECT U&'x#0041' UESCAPE E'#', U&'y#0042' UESCAPE $$#$$, U&'z' uescape 'g';
SELECT U&'\00'
'41', U&'a' 
 '''b';
SELECT 0, 1, 007, 2147483647, 2147483648, 4294967296, 9223372036854775808;
SELECT 1_000, 2_147_483_647, 2_147_483_648, 0x1F, 0X1f, 0x1e5, 0o17, 0O17, 0b101, 0B101;
SELECT 0x_1, 0o_7, 0b_1, 0x7FFF_FFFF, 0x80000000, 0x8000_0000, 0xFFFFFFFF, 0o20000000000;
SELECT 1.5, .5, 1., 1e5, 1E-5, 1.5e+10, 1_000.5_0, 00.10, 0.0, 1_0e1_0;
SELECT B'1010', b'', X'1F', x'abc', B'12', X'G', B'10'
'01', X'a'
  'B';
SELECT TRUE, FALSE, NULL, true AS t, FaLsE f, null AS n, True AS "True";
SELECT $1, $2 AS p, $0, $10, $007, $2147483647, $2147483648, $4294967296;
SELECT $9223372036854775808, $99999999999999999999 q;
SELECT "Quoted", "with space", "a""b", """", "select", "ÉCOLE", ÉCOLE, café, "😀";
SELECT "x" AS "Y", 1 "Z", 2 AS U&"d\0061t", 3 U&"!0041" UESCAPE '!', 4 AS "from";
SELECT U&"d\0061t\+000061", U&"a""b", u&"AbC", U&"\\", U&"#0041#0042" UESCAPE '#' ab;
SELECT AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA, "QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ", éééééééééééééééééééééééééééééééé, "éééééééééééééééééééééééééééééééé";
SELECT U&"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\00e9bcd", U&"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\00e9", 1 AS AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA;
SELECT ('x'), ((TRUE)), ($1) AS p, ("Q"), (U&'\0041'), ((B'1')) b, (1.5);
SELECT 'x' a, $1 b, NULL c, B'1' d, 1.5 e, E'f' f, $$g$$ g, U&'h' h, "i" i;
/* c */ SELECT 'a' /* c */ , -- d
 E'b' AS /* e */ "B";
SELECT 1; SELECT 'two'; SELECT TRUE AS three;
SELECT U&'a' -- the comment ends the literal; no UESCAPE here
, 'b';
