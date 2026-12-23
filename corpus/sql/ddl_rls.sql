-- DDL, RLS policies, grants, triggers, schemas, roles (Milestone 4)
CREATE SCHEMA IF NOT EXISTS app AUTHORIZATION app_owner;

CREATE TABLE app.documents (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    org_id UUID NOT NULL,
    title TEXT NOT NULL CHECK (length(title) > 0),
    body JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_documents_org_body ON app.documents USING gin (body);
ALTER TABLE app.documents ENABLE ROW LEVEL SECURITY;

CREATE POLICY documents_org_isolation ON app.documents
    FOR ALL
    TO app_user
    USING (org_id = current_setting('app.org_id', true)::uuid)
    WITH CHECK (org_id = current_setting('app.org_id', true)::uuid);

GRANT SELECT, INSERT, UPDATE ON app.documents TO app_user;
