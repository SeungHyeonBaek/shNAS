-- A login with keys alone has an empty password in sftp_logins.
CREATE TABLE sftp_keys(
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL,
    key TEXT NOT NULL,
    name TEXT NOT NULL,
    created INTEGER NOT NULL,
    PRIMARY KEY(owner_id, sha256)
) WITHOUT ROWID;
