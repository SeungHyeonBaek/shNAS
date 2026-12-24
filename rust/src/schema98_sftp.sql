CREATE TABLE sftp_logins(
    owner_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    password TEXT NOT NULL,
    keep_deleted INTEGER NOT NULL DEFAULT 1 CHECK(keep_deleted IN (0,1)),
    created INTEGER NOT NULL
);
INSERT OR IGNORE INTO feature_flags(name,enabled) VALUES('sftp',0);
