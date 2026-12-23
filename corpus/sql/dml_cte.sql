-- DML: INSERT / ON CONFLICT, UPDATE / FROM, DELETE / USING, MERGE (Milestone 3)
INSERT INTO users (id, email, meta)
VALUES ('1', 'a@example.com', '{"v":1}'::jsonb)
ON CONFLICT (id) DO UPDATE
SET email = EXCLUDED.email, meta = users.meta || EXCLUDED.meta
RETURNING id, email;

UPDATE items i
SET price = s.new_price
FROM staging_prices s
WHERE i.id = s.id AND s.new_price > 0
RETURNING i.id, i.price;

DELETE FROM sessions s
USING expired_users u
WHERE s.user_id = u.id;

MERGE INTO accounts a
USING incoming_tx t ON a.id = t.account_id
WHEN MATCHED AND t.delta = 0 THEN DELETE
WHEN MATCHED THEN UPDATE SET balance = a.balance + t.delta
WHEN NOT MATCHED THEN INSERT (id, balance) VALUES (t.account_id, t.delta);
