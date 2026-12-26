-- M2e review fix: a bad U& escape in a param_name is the lexer's error.
SELECT f(U&"\zzzz" => a);
