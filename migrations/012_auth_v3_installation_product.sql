-- Existing deployments supply the single verified predecessor product as a
-- session option. Keep it as the default for pre-upgrade writers during rollout.
-- A fresh database has no historical product and requires explicit inserts.
DO $$
DECLARE
    legacy_product text := nullif(current_setting('koentji.legacy_product', true), '');
BEGIN
    IF legacy_product IS NULL THEN
        IF EXISTS (SELECT 1 FROM auth_v3_installations)
           OR EXISTS (SELECT 1 FROM auth_v3_manifest_epoch) THEN
            RAISE EXCEPTION 'Migration 012 requires koentji.legacy_product from the verified prior manifest';
        END IF;
        ALTER TABLE auth_v3_installations ADD COLUMN product VARCHAR(64) NOT NULL;
    ELSE
        IF legacy_product COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$' THEN
            RAISE EXCEPTION 'Invalid predecessor product for migration 012';
        END IF;
        EXECUTE format('ALTER TABLE auth_v3_installations ADD COLUMN product VARCHAR(64) NOT NULL DEFAULT %L', legacy_product);
    END IF;
    ALTER TABLE auth_v3_installations ADD CONSTRAINT auth_v3_installation_product_valid
        CHECK (product COLLATE "C" ~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$');
END $$;
