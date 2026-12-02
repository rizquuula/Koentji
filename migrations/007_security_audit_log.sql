-- Security history is part of the mutation transaction. Unlike the optional
-- dashboard audit_log and ClickHouse analytics, a failed insert here prevents
-- the corresponding security change from committing. Existing rows are not
-- copied, and historical credentials are not deleted by this migration.
CREATE TABLE IF NOT EXISTS public.security_audit_log (
    id             BIGSERIAL PRIMARY KEY,
    event_type     VARCHAR(64) NOT NULL,
    aggregate_id   INTEGER NOT NULL,
    actor          VARCHAR(255) NOT NULL,
    actor_source   VARCHAR(32) NOT NULL,
    database_role  NAME NOT NULL,
    payload        JSONB NOT NULL,
    occurred_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

-- No foreign key: removal of the key must preserve its security history.
CREATE INDEX IF NOT EXISTS idx_security_audit_log_aggregate
    ON public.security_audit_log (aggregate_id, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_security_audit_log_occurred_at
    ON public.security_audit_log (occurred_at DESC);

CREATE OR REPLACE FUNCTION public.audit_authentication_key_security()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_name text;
    event_actor text;
    actor_field text;
    changed_fields text[] := ARRAY[]::text[];
    key_id integer;
BEGIN
    IF TG_OP = 'INSERT' THEN
        event_name := 'KeyIssued';
        event_actor := NULLIF(NEW.created_by, '');
        actor_field := 'created_by';
        key_id := NEW.id;
        changed_fields := ARRAY['created'];
    ELSIF TG_OP = 'DELETE' THEN
        event_name := 'KeyRemoved';
        -- updated_by describes a previous operation, not this deletion.
        event_actor := current_user::text;
        actor_field := 'database_role';
        key_id := OLD.id;
        changed_fields := ARRAY['removed'];
    ELSE
        key_id := NEW.id;
        IF NEW.key IS DISTINCT FROM OLD.key THEN
            changed_fields := array_append(changed_fields, 'credential');
        END IF;
        IF NEW.device_id IS DISTINCT FROM OLD.device_id THEN
            changed_fields := array_append(changed_fields, 'device_binding');
        END IF;
        IF NEW.subscription IS DISTINCT FROM OLD.subscription
           OR NEW.subscription_type_id IS DISTINCT FROM OLD.subscription_type_id THEN
            changed_fields := array_append(changed_fields, 'subscription');
        END IF;
        IF NEW.rate_limit_daily IS DISTINCT FROM OLD.rate_limit_daily
           OR NEW.rate_limit_interval_id IS DISTINCT FROM OLD.rate_limit_interval_id THEN
            changed_fields := array_append(changed_fields, 'quota_policy');
        END IF;
        IF NEW.expired_at IS DISTINCT FROM OLD.expired_at THEN
            changed_fields := array_append(changed_fields, 'expiry');
        END IF;
        IF NEW.deleted_at IS DISTINCT FROM OLD.deleted_at THEN
            changed_fields := array_append(changed_fields, 'revocation');
        END IF;
        -- The repository sets this only inside the explicit reset transaction.
        -- Normal consumes and elapsed-window resets do not produce audit spam.
        IF current_setting('koentji.security_operation', true) = 'rate_limit_reset' THEN
            changed_fields := array_append(changed_fields, 'quota_reset');
        END IF;

        IF cardinality(changed_fields) = 0 THEN
            RETURN NEW;
        END IF;

        event_name := 'KeySecurityChanged';
        -- Authentication can bind a previously unclaimed key without changing
        -- updated_by. Never attribute that write to a historical admin value.
        IF NEW.updated_by IS DISTINCT FROM OLD.updated_by
           OR current_setting('koentji.security_operation', true) = 'rate_limit_reset' THEN
            event_actor := NULLIF(NEW.updated_by, '');
            actor_field := 'updated_by';
        ELSE
            event_actor := NULL;
            actor_field := 'database_role';
        END IF;
        IF OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL THEN
            event_name := 'KeyRevoked';
            event_actor := NULLIF(NEW.deleted_by, '');
            actor_field := 'deleted_by';
        ELSIF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
            event_name := 'KeyUnrevoked';
        END IF;
    END IF;

    IF event_actor IS NULL THEN
        event_actor := current_user::text;
        actor_field := 'database_role';
    END IF;

    -- This allowlist intentionally contains no row snapshot, raw credential,
    -- device identifier, username, email, or arbitrary request contents. Actor
    -- metadata is supplied by the application; database_role records the
    -- executing database role independently and does not imply end-user MFA.
    INSERT INTO public.security_audit_log
        (event_type, aggregate_id, actor, actor_source, database_role, payload)
    VALUES
        (event_name, key_id, event_actor, actor_field, current_user,
         jsonb_build_object('changed_fields', to_jsonb(changed_fields)));

    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS authentication_key_security_audit ON public.authentication_keys;
CREATE TRIGGER authentication_key_security_audit
AFTER INSERT OR UPDATE OR DELETE ON public.authentication_keys
FOR EACH ROW EXECUTE FUNCTION public.audit_authentication_key_security();
