-- V3 enrollment preserves legacy authentication for the same eligible row.
-- Retain all v3 identities, verifiers, epochs, installations and replay data.
ALTER TABLE auth_v3_license_state
    DROP CONSTRAINT auth_v3_license_state_protocol_floor_check;
ALTER TABLE auth_v3_license_state ALTER COLUMN protocol_floor SET DEFAULT 1;
UPDATE auth_v3_license_state SET protocol_floor = 1 WHERE protocol_floor <> 1;
ALTER TABLE auth_v3_license_state
    ADD CONSTRAINT auth_v3_license_state_protocol_floor_check CHECK (protocol_floor = 1);

CREATE OR REPLACE FUNCTION advance_auth_v3_epoch() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    -- Credential rotation still requires a synchronized provider verifier.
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
        -- A marked first legacy claim only completes an unclaimed binding.
        -- Every ordinary reassignment still retires the v3 installation.
        -- Normalize an absent setting: SQL NULL must never exempt a write.
        IF OLD.key IS DISTINCT FROM NEW.key OR (
            OLD.device_id IS DISTINCT FROM NEW.device_id AND NOT (
                OLD.device_id = '-' AND NEW.device_id <> '-'
                AND COALESCE(current_setting('koentji.security_operation',true),'') = 'legacy_initial_claim'
            )
        ) THEN
            UPDATE public.auth_v3_installations SET revoked_at=COALESCE(revoked_at,clock_timestamp())
            WHERE license_id=NEW.id;
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
