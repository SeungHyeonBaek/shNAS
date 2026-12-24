CREATE TABLE nfs_exports(
  namespace TEXT PRIMARY KEY CHECK(namespace='shared' OR namespace GLOB 'team:?*'),
  id TEXT NOT NULL UNIQUE CHECK(length(id)=16),
  name TEXT NOT NULL UNIQUE,
  clients TEXT NOT NULL CHECK(json_valid(clients)),
  write INTEGER NOT NULL DEFAULT 0 CHECK(write IN (0,1)),
  any_port INTEGER NOT NULL DEFAULT 0 CHECK(any_port IN (0,1)),
  created INTEGER NOT NULL,
  updated_by TEXT NOT NULL
) WITHOUT ROWID;
CREATE TRIGGER nfs_exports_team_deleted AFTER DELETE ON team_folders BEGIN
  DELETE FROM nfs_exports WHERE namespace='team:'||old.id;
END;
INSERT OR IGNORE INTO feature_flags(name,enabled) VALUES('nfs',0);
