-- Existing registry rows deliberately start fenced and without a pepper
-- identity. The guarded loader may initialize an empty v3 database, but must
-- not silently adopt existing enrollments whose pepper cannot be established.
-- Deploy with v3 disabled until every serving pod understands this guard;
-- binaries predating it do not acquire the registry lock.
ALTER TABLE auth_v3_manifest_epoch
    ADD COLUMN pepper_version VARCHAR(64),
    ADD COLUMN pepper_commitment BYTEA,
    ADD COLUMN issuance_enabled BOOLEAN NOT NULL DEFAULT false,
    ADD CONSTRAINT auth_v3_runtime_pepper_identity CHECK (
        (pepper_version IS NULL AND pepper_commitment IS NULL)
        OR (pepper_version IS NOT NULL AND pepper_commitment IS NOT NULL
            AND length(pepper_version) BETWEEN 1 AND 64
            AND pepper_version ~ '^[A-Za-z0-9_-]+$'
            AND octet_length(pepper_commitment) = 32)
    );

-- Pepper rotation needs a separately reviewed verifier migration/keyring.
-- Changing either its version or value here would strand enrolled rows.
CREATE OR REPLACE FUNCTION guard_auth_v3_runtime_pepper() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF OLD.pepper_commitment IS NOT NULL AND
       ROW(OLD.pepper_version, OLD.pepper_commitment) IS DISTINCT FROM
       ROW(NEW.pepper_version, NEW.pepper_commitment) THEN
        RAISE EXCEPTION 'V3 pepper rotation requires a reviewed verifier migration';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER auth_v3_runtime_pepper_immutable
BEFORE UPDATE ON auth_v3_manifest_epoch
FOR EACH ROW EXECUTE FUNCTION guard_auth_v3_runtime_pepper();
