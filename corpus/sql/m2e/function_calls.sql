-- M2c-12: function calls are not built yet (M2e). Each unit stays
-- Unsupported, so corpus/parse-unsupported.txt counts them: a parser that
-- accepts a call as a typed literal (or as anything) changes the count.
SELECT f(1);
SELECT a.b(1);
SELECT f();
SELECT f(*);
