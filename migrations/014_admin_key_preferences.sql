CREATE TABLE admin_key_preferences (
    admin_username TEXT PRIMARY KEY,
    hide_revoked BOOLEAN NOT NULL DEFAULT FALSE
);
