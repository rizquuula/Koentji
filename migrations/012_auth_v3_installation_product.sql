-- All earlier installations belonged to the same pilot. Keep the default
-- for old pilot replicas that omit the column during the rolling upgrade.
-- Product-aware servers always write the verified request product explicitly.
ALTER TABLE auth_v3_installations
    ADD COLUMN product VARCHAR(64) NOT NULL DEFAULT 'retailplay-addon'
    CHECK (product COLLATE "C" ~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$');
