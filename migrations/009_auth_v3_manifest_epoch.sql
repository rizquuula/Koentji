-- A server-side high-water mark complements the future client's persisted
-- manifest epoch. Backup restore still requires external reconciliation and
-- an operator issuance fence; this table is not an independent recovery ledger.
CREATE TABLE IF NOT EXISTS auth_v3_manifest_epoch (
    singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK (singleton),
    epoch BIGINT NOT NULL CHECK (epoch > 0),
    manifest_hash BYTEA NOT NULL CHECK (octet_length(manifest_hash) = 32),
    root_thumbprint VARCHAR(64) NOT NULL
);
