-- PG17 core scanner literals (validation deferred by core_yylex is intentional).
SELECT 'plain', 'a''b', E'\b\f\n\r\t\v\x41\101\u0041\U0001F600\'\\';
SELECT E'\x', E'\q', E'\uD83D\uDE00', E'\xC3\xA9', E'\303\251';
SELECT U&'d\0061t\+000061', U&'d!0061t' UESCAPE '!', U&'\0000';
SELECT U&'abc' UESCAPE '0', U&"d\0061t", U&"d!0061t" UESCAPE '!';
SELECT 'a'
'b', E'a'
'\n', B'10'
'01', X'AF'
'01', U&'a'
'b';
SELECT 'a' -- comments prevent continuation in libpg_query
'b';
SELECT 'a' /* block */
'b', 'a' 'b', B'1''0', X'A''F';
SELECT B'101', b'', B'12', X'deadBEEF', x'', X'G', N'abc', n'a''b';
SELECT $$dollar;quoted$$, $tag$nested $$data$$;$tag$, $é_1$utf8$é_1$;
SELECT "quoted ""name""", "é", U&"a""b", café, 中文, 🙂;
SELECT aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa;
SELECT 0, 2147483647, 2147483648, 00001, 1_000, 1., .5, 1.5, 1e10, 1e-3, 1E+3, 1_2.3_4E+5_6, 1..10;
SELECT 0xFF, 0x_FF, 0X7fff_ffff, 0x80000000, 0o17, 0o_17, 0O17777777777, 0o20000000000, 0b101, 0b_101, 0B1111_0000;
SELECT $1, $12, $1abc, $1_, $4294967296, $9223372036854775808;
SELECT '\', E'\
';
SELECT1; SELECT2;
-- Scanner-only boundaries: a dollar is legal unless a longer junk rule wins.
1$abc 1.2$ 1_000.5$ 1e+3$ 1.2e-3$
$ $foo $é 0x1.2 0x7fff_ffff 0x8000_0000 0b1111111111111111111111111111111 0b10000000000000000000000000000000
