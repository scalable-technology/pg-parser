-- PostgreSQL 17 lexical edge cases (Milestone 1 differential target)
SELECT 1, 1_000_000, 0xFF_00, 0o755, 0b1010_0101, 3.14e-2, .5;
SELECT 'standard ''escaped'' string', E'line1\nline2\t\\', U&'d\0061t\+000061';
SELECT B'10101', X'deadBEEF';
SELECT $$dollar;quoted$$, $tag$nested $$still inside$$;$tag$::text;
SELECT /* outer /* inner ; comment */ still outer */ "quoted ""ident""" AS "col";
SELECT a+-/*comment*/b, body->'a'->>'b', data @> '{"k":1}'::jsonb, $1, $2;
