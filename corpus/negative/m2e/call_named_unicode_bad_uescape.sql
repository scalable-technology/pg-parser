-- M2e review fix: a bad UESCAPE character on a param_name.
SELECT f(U&"q" UESCAPE '+' => a);
