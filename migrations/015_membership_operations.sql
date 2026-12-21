-- Preserve replay protection even when an administrator removes a license.
-- The digest binds the operation to its request without duplicating the email.
CREATE TABLE membership_operations (
    operation_id VARCHAR(128) PRIMARY KEY,
    request_digest BYTEA NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_auth_keys_membership_email ON authentication_keys (lower(btrim(email)))
    WHERE email IS NOT NULL;
