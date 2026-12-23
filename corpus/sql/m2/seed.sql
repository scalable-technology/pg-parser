-- M2a-8 seed grammar: SELECT of small decimal integers and bare names,
-- AS and bare aliases, multiple statements; M2a-9 adds parentheses.
-- Every unit must be equal.
SELECT 1;
SELECT 0;
select 7;
SeLeCt 42 ;
SELECT 2147483647;
SELECT 007;
SELECT 00000000000000000002147483647;
SELECT
;
SELECT;
;;  ;
SELECT a;
SELECT ABC;
SELECT MixedCase, lower_case, UPPER_CASE;
SELECT _x, x1, a$b, z_9$;
SELECT 1, 2, 3;
SELECT 1,2,3;
SELECT a , b , c;
SELECT 1 AS one;
SELECT 1 one;
SELECT 1 AS One, 2 Two, 3 AS THREE;
SELECT a AS b;
SELECT a b;
SELECT Col AS Alias, Col2 Alias2;
SELECT 0 AS z, 2147483647 AS max_int, x AS y, p q;
  /* leading block comment */  SELECT 1   -- trailing line comment
;
-- line comment before a statement
SELECT a
  ,b
  ,  3 AS c ;
/* nested /* block */ comment */ SELECT x /* between */ AS /* tokens */ y;
SELECT abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijk;
SELECT ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJK AS abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijk;
SELECT 1 abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijk;
	SELECT	1	AS	tab	;
-- M2a-9: parenthesized expressions (no Node of their own).
SELECT (1);
SELECT ((1)) AS x, (a);
SELECT (a) b, ( ( 7 ) ) AS c;
SELECT (2147483647) AS max_int, (007), ((Abc)) Def;
SELECT ( /* inside */ 1 -- line
  ), (((((((((((x)))))))))));
SELECT(1),(a)b;
SELECT 1; SELECT 2; SELECT a AS b;
SELECT 3
