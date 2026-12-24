CREATE TABLE office_sessions(
  key TEXT PRIMARY KEY,
  namespace TEXT NOT NULL,
  path TEXT NOT NULL,
  digest TEXT NOT NULL,
  updated INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX office_sessions_file ON office_sessions(namespace,path);
