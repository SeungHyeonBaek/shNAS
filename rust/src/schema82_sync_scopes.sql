-- Preserve the v1 table's home-only constraint. An st2 credential requires an
-- explicit scope row, and its HMAC authenticates both the version and scope.
CREATE TABLE sync_token_scopes (
    token_id TEXT PRIMARY KEY REFERENCES sync_tokens(id) ON DELETE CASCADE,
    protocol_version INTEGER NOT NULL DEFAULT 2 CHECK(protocol_version = 2),
    scope TEXT NOT NULL CHECK (
        scope IN ('home', 'shared') OR
        (substr(scope, 1, 5) = 'team:' AND length(scope) BETWEEN 6 AND 69
         AND substr(scope, 6) NOT GLOB '*[^A-Za-z0-9_-]*')
    )
);

ALTER TABLE sync_device_enrollments ADD COLUMN protocol_version INTEGER NOT NULL DEFAULT 1 CHECK(protocol_version IN (1, 2));
ALTER TABLE sync_device_enrollments ADD COLUMN scope TEXT NOT NULL DEFAULT 'home' CHECK (
    scope IN ('home', 'shared') OR
    (substr(scope, 1, 5) = 'team:' AND length(scope) BETWEEN 6 AND 69
     AND substr(scope, 6) NOT GLOB '*[^A-Za-z0-9_-]*')
);
ALTER TABLE sync_device_enrollments ADD COLUMN approval_session_id TEXT;
ALTER TABLE sync_device_enrollments ADD COLUMN approval_seal BLOB CHECK(approval_seal IS NULL OR length(approval_seal)=32);
