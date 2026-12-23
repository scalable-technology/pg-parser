-- Negative syntax cases: BOTH libpg_query and pg-parser MUST reject these (fail-closed)
SELECT FROM;
CREATE TABLE (id INT);
INSERT INTO t VALUES (1,);
SELECT 'unterminated;
SELECT /* unclosed /* nested */;
