-- Tamper-evident audit chain. One row per sealed audit_log row; see audit_chain.rs.
CREATE TABLE audit_chain(
  audit_id INTEGER PRIMARY KEY,
  actor_digest TEXT NOT NULL,
  mac TEXT NOT NULL CHECK (length(mac)=64)
);
