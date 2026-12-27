-- M3a-4: JSON_ARRAY's query form over VALUES and TABLE (M3a-5 built both),
-- then FORMAT JSON and RETURNING. Each unit is accepted by the oracle and
-- parses to the same tree.
SELECT json_array(VALUES (1));
SELECT json_array(VALUES (1), (2) RETURNING text);
SELECT json_array(VALUES (1) FORMAT JSON);
SELECT json_array(VALUES (1) FORMAT JSON RETURNING jsonb);
SELECT json_array(TABLE t);
SELECT json_array(TABLE t RETURNING text);
SELECT json_array(TABLE t FORMAT JSON RETURNING json FORMAT JSON);
SELECT json_array(TABLE s.t *);
SELECT json_array(TABLE ONLY t);
SELECT json_array(VALUES);
SELECT json_array(values);
SELECT json_array(VALUES ((SELECT 1)));
