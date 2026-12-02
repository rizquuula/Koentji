-- Additive server-side v3 state. Legacy rows remain available until an
-- explicit v3 enrollment atomically raises that individual row's floor.
CREATE TABLE IF NOT EXISTS auth_v3_license_state (
    license_id INTEGER PRIMARY KEY REFERENCES authentication_keys(id) ON DELETE CASCADE,
    public_id VARCHAR(64) NOT NULL UNIQUE,
    credential_verifier BYTEA NOT NULL CHECK (octet_length(credential_verifier) = 32),
    verifier_version VARCHAR(64) NOT NULL,
    protocol_floor SMALLINT NOT NULL DEFAULT 3 CHECK (protocol_floor = 3),
    authorization_epoch BIGINT NOT NULL DEFAULT 1 CHECK (authorization_epoch > 0)
);
CREATE INDEX IF NOT EXISTS auth_v3_verifier ON auth_v3_license_state(verifier_version, credential_verifier);

CREATE TABLE IF NOT EXISTS auth_v3_installations (
    id VARCHAR(64) PRIMARY KEY,
    license_id INTEGER NOT NULL REFERENCES authentication_keys(id) ON DELETE CASCADE,
    signing_jwk JSONB NOT NULL,
    encryption_jwk JSONB NOT NULL,
    signing_thumbprint VARCHAR(64) NOT NULL,
    encryption_thumbprint VARCHAR(64) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    revoked_at TIMESTAMPTZ,
    CHECK (signing_thumbprint <> encryption_thumbprint)
);

CREATE UNIQUE INDEX IF NOT EXISTS auth_v3_one_active_installation ON auth_v3_installations(license_id) WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS auth_v3_challenges (
    id VARCHAR(64) PRIMARY KEY,
    product VARCHAR(64) NOT NULL,
    operation VARCHAR(16) NOT NULL CHECK (operation IN ('activate','recover','auth')),
    client_nonce VARCHAR(64) NOT NULL,
    encryption_kid VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_request VARCHAR(64),
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '60 seconds')
);
CREATE INDEX IF NOT EXISTS auth_v3_challenge_expiry ON auth_v3_challenges(expires_at);

CREATE TABLE IF NOT EXISTS auth_v3_results (
    license_id INTEGER NOT NULL REFERENCES authentication_keys(id) ON DELETE CASCADE,
    request_id VARCHAR(64) NOT NULL,
    payload_hash BYTEA NOT NULL CHECK (octet_length(payload_hash) = 32),
    operation VARCHAR(16) NOT NULL,
    response TEXT NOT NULL CHECK (octet_length(response) <= 32768),
    http_status SMALLINT NOT NULL CHECK (http_status IN (200,401)),
    issued_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    retain_until TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (license_id, request_id)
);
CREATE INDEX IF NOT EXISTS auth_v3_result_retention ON auth_v3_results(retain_until);

CREATE TABLE IF NOT EXISTS auth_v3_limits (
    scope VARCHAR(128) PRIMARY KEY,
    starts_at TIMESTAMPTZ NOT NULL,
    attempts INTEGER NOT NULL CHECK (attempts > 0)
);
CREATE INDEX IF NOT EXISTS auth_v3_limit_expiry ON auth_v3_limits(starts_at);

CREATE OR REPLACE FUNCTION advance_auth_v3_epoch() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    -- The credential verifier is peppered by the application provider. A
    -- generic legacy UPDATE cannot rotate it consistently with v3 state.
    IF OLD.key IS DISTINCT FROM NEW.key AND EXISTS (
        SELECT 1 FROM public.auth_v3_license_state WHERE license_id=NEW.id
    ) THEN
        RAISE EXCEPTION 'V3 credential rotation requires the v3 control plane';
    END IF;
    IF ROW(OLD.key,OLD.device_id,OLD.subscription,OLD.subscription_type_id,
           OLD.rate_limit_daily,OLD.rate_limit_interval_id,OLD.expired_at,OLD.deleted_at)
       IS DISTINCT FROM
       ROW(NEW.key,NEW.device_id,NEW.subscription,NEW.subscription_type_id,
           NEW.rate_limit_daily,NEW.rate_limit_interval_id,NEW.expired_at,NEW.deleted_at)
       OR current_setting('koentji.security_operation',true) = 'rate_limit_reset'
    THEN
        UPDATE public.auth_v3_license_state
        SET authorization_epoch=authorization_epoch+1 WHERE license_id=NEW.id;
        IF OLD.key IS DISTINCT FROM NEW.key OR OLD.device_id IS DISTINCT FROM NEW.device_id THEN
            UPDATE public.auth_v3_installations SET revoked_at=COALESCE(revoked_at,clock_timestamp())
            WHERE license_id=NEW.id;
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS authentication_keys_v3_epoch ON authentication_keys;
CREATE TRIGGER authentication_keys_v3_epoch AFTER UPDATE ON authentication_keys
FOR EACH ROW EXECUTE FUNCTION advance_auth_v3_epoch();
