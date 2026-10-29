-- Ransomware guard state and incidents; see ransomware.rs.
CREATE TABLE ransomware_state(
  id INTEGER PRIMARY KEY CHECK (id=1),
  checkpoint_seq INTEGER NOT NULL
);
CREATE TABLE ransomware_incidents(
  id TEXT PRIMARY KEY,
  namespace TEXT NOT NULL,
  actor_id TEXT NOT NULL DEFAULT '',
  detected INTEGER NOT NULL,
  events INTEGER NOT NULL,
  renames INTEGER NOT NULL,
  suspicious_ext INTEGER NOT NULL,
  high_entropy INTEGER NOT NULL,
  snapshot_id TEXT,
  state TEXT NOT NULL CHECK (state IN ('open','dismissed')),
  detail TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX ransomware_incidents_scope_idx ON ransomware_incidents(namespace,actor_id,detected);

