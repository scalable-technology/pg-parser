-- Comment starts truncate operators; a comment end alone is an operator.
a+-b;
a -- b
;
a/*c*/b;
a*/b;
x+/*c*/y;
@-;
@--x
;
!=-1;
<>-1;
~~* |/ ||/ #- ?| ?& ->> #>> @@ <->;

-- Special punctuation competes with longer operator matches.
:: .. := => <= >= <> !=;
= < > + - * / % ^;
( ) [ ] , ; : . \;
=>> =>+ =>- <=+ >=- <>+;
=>/*c*/x <=/*c*/x >=/*c*/x <>/*c*/x !=/*c*/x;
=>--x
<=--x
>=--x
<>--x
!=--x
;
+-/*c*/x +*/-x @-/*c*/y @--/*hidden*/
x;

-- Only non-SQL operator characters permit trailing plus or minus.
~- !- @- #- ^- &- |- `- ?- %-;
~+ !+ @+ #+ ^+ &+ |+ `+ ?+ %+;
=- =+ *- /+ <>-+- >+-+;
@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@;
<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<<+;
++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++++;

-- Parameters, dollar quotes, and number/qualification punctuation.
$1 $tag$body$tag$ $ $$body$$ $tag $1abc $1_2;
.5 . .. 1..10 a.b.c "x".y;
