-- M4a-2: row level security policies (gram.y 5786 to 5866, RenameStmt 9398,
-- DropStmt 6855).
CREATE POLICY p ON t;
CREATE POLICY p ON s.t USING (true);
CREATE POLICY p ON c.s.t AS PERMISSIVE;
CREATE POLICY p ON t AS RESTRICTIVE FOR SELECT TO a USING (owner = current_user);
CREATE POLICY p ON t AS "permissive" FOR ALL;
CREATE POLICY p ON t FOR INSERT TO a, b WITH CHECK (a > 0);
CREATE POLICY p ON t FOR UPDATE TO PUBLIC USING (a = 1) WITH CHECK (b = 2);
CREATE POLICY p ON t FOR DELETE TO current_user, session_user, current_role USING (NOT deleted);
CREATE POLICY "Org Isolation" ON app.documents
    FOR ALL
    TO app_user
    USING (org_id = current_setting('app.org_id', true)::uuid)
    WITH CHECK (org_id = current_setting('app.org_id', true)::uuid);
CREATE POLICY p ON t USING ((a AND b) OR (c IS NULL));
CREATE POLICY p ON t USING (a IN (1, 2, 3) AND b BETWEEN 1 AND 2);
CREATE POLICY p ON t USING (coalesce(a, b) LIKE 'x%' ESCAPE '!');
CREATE POLICY p ON t WITH CHECK (CASE WHEN a THEN b ELSE c END);
CREATE POLICY p ON t USING ($1 = a);
CREATE POLICY if ON t;
CREATE POLICY "select" ON "T";
ALTER POLICY p ON t;
ALTER POLICY p ON t TO a;
ALTER POLICY p ON s.t TO a, PUBLIC USING (a) WITH CHECK (b);
ALTER POLICY p ON t USING (x = 1);
ALTER POLICY p ON t WITH CHECK (x = 1);
ALTER POLICY p ON t RENAME TO q;
ALTER POLICY IF EXISTS p ON s.t RENAME TO q;
ALTER POLICY if ON t RENAME TO q;
DROP POLICY p ON t;
DROP POLICY p ON s.t CASCADE;
DROP POLICY IF EXISTS p ON a.b.c.d RESTRICT;
DROP POLICY if ON t;
