-- Old legacy calls did not distinguish v1 from v2. Leave those rows unknown.
ALTER TABLE authentication_keys
    ADD COLUMN last_auth_version SMALLINT CHECK (last_auth_version IN (1, 2, 3));
