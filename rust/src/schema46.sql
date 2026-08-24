-- shNAS canonical schema 46. Canonical production schema after migration convergence.
-- Runtime initialization seeds schema_migrations and feature_flags separately.

CREATE TABLE activity(id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT,path TEXT,detail TEXT,created INTEGER);

CREATE TABLE audit_log(id INTEGER PRIMARY KEY AUTOINCREMENT,actor_id TEXT,action TEXT NOT NULL,path TEXT NOT NULL DEFAULT '',detail TEXT NOT NULL DEFAULT '',created INTEGER NOT NULL);

CREATE TABLE backup_envelopes(id TEXT PRIMARY KEY,backup_id TEXT NOT NULL,key_version INTEGER NOT NULL REFERENCES backup_keys(version),algorithm TEXT NOT NULL CHECK(algorithm='AES-256-GCM'),nonce BLOB NOT NULL CHECK(length(nonce)=12),tag BLOB NOT NULL CHECK(length(tag)=16),created INTEGER NOT NULL);

CREATE TABLE backup_keys(version INTEGER PRIMARY KEY,state TEXT NOT NULL CHECK(state IN ('active','retired')),kek_reference TEXT NOT NULL UNIQUE,created INTEGER NOT NULL,retired INTEGER);

CREATE TABLE backup_runs(id TEXT PRIMARY KEY,schedule_id TEXT REFERENCES backup_schedules(id) ON DELETE CASCADE,scope TEXT NOT NULL,target TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed')),detail TEXT,started INTEGER NOT NULL,finished INTEGER);

CREATE TABLE backup_schedules(id TEXT PRIMARY KEY,scope TEXT NOT NULL,target TEXT NOT NULL,interval_seconds INTEGER NOT NULL CHECK(interval_seconds>=3600),keep_count INTEGER NOT NULL CHECK(keep_count>=1),enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),last_run INTEGER NOT NULL DEFAULT 0,last_state TEXT,next_run INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,created_by TEXT REFERENCES users(id));

CREATE TABLE dav_locks(token TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),path TEXT NOT NULL,etag TEXT NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL);

CREATE TABLE dav_passwords(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),verifier TEXT NOT NULL,created INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);

CREATE TABLE devices(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),label TEXT NOT NULL,created INTEGER NOT NULL,last_seen INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);

CREATE TABLE encrypted_vault_folders(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,name TEXT NOT NULL CHECK(length(name)>0 AND length(name)<=255),salt BLOB NOT NULL,iterations INTEGER NOT NULL,check_nonce BLOB NOT NULL,check_ciphertext BLOB NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL, crypto_version INTEGER NOT NULL DEFAULT 1 CHECK(crypto_version IN (1,2)), key_nonce BLOB, key_ciphertext BLOB);

CREATE TABLE encrypted_vault_items(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,name_nonce BLOB NOT NULL,name_ciphertext BLOB NOT NULL,plaintext_size INTEGER NOT NULL CHECK(plaintext_size>=0),chunk_size INTEGER NOT NULL CHECK(chunk_size>0),chunk_count INTEGER NOT NULL CHECK(chunk_count>0),ciphertext_size INTEGER NOT NULL DEFAULT 0 CHECK(ciphertext_size>=0),storage TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('uploading','complete')),reservation_id TEXT,created INTEGER NOT NULL,updated INTEGER NOT NULL,expires INTEGER NOT NULL, vault_id TEXT, thumbnail_ciphertext_size INTEGER NOT NULL DEFAULT 0 CHECK(thumbnail_ciphertext_size>=0));

CREATE TABLE encrypted_vaults(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,salt BLOB NOT NULL,iterations INTEGER NOT NULL,check_nonce BLOB NOT NULL,check_ciphertext BLOB NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE favorites(path TEXT PRIMARY KEY, created INTEGER);

CREATE TABLE feature_flags(name TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)));

CREATE TABLE file_metadata(owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,tags TEXT NOT NULL DEFAULT '[]',favorite INTEGER NOT NULL DEFAULT 0,accessed INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(owner_id,scope,path));

CREATE TABLE "folder_grants"(folder_id TEXT NOT NULL REFERENCES team_folders(id) ON DELETE CASCADE,subject_kind TEXT NOT NULL CHECK(subject_kind IN ('user','group')),subject_id TEXT NOT NULL,access TEXT NOT NULL CHECK(access IN ('read','write','manage')),granted INTEGER NOT NULL,PRIMARY KEY(folder_id,subject_kind,subject_id));

CREATE TABLE group_members(group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,added INTEGER NOT NULL,PRIMARY KEY(group_id,user_id));

CREATE TABLE groups(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE COLLATE NOCASE,created INTEGER NOT NULL, owner_id TEXT REFERENCES users(id));

CREATE TABLE guest_file_credentials(path TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),verifier TEXT NOT NULL,created INTEGER NOT NULL);

CREATE TABLE legacy_migration_entries(path TEXT PRIMARY KEY, status TEXT NOT NULL, target TEXT, updated INTEGER NOT NULL);

CREATE TABLE media_assets(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,kind TEXT NOT NULL CHECK(kind IN ('photo','video')),size INTEGER NOT NULL,modified INTEGER NOT NULL,created INTEGER NOT NULL,UNIQUE(owner_id,scope,path));

CREATE TABLE media_index_outbox(upload_id TEXT PRIMARY KEY REFERENCES upload_sessions(id) ON DELETE CASCADE,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running')),attempts INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0,last_error TEXT,created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE mutation_journal(id TEXT PRIMARY KEY,actor_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,operation TEXT NOT NULL CHECK(operation IN ('rename','move')),source_path TEXT NOT NULL,target_path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL, source_device INTEGER, source_inode INTEGER, source_mode INTEGER, source_ctime_ns INTEGER, source_size INTEGER, source_sha256 TEXT);

CREATE TABLE notification_config(user_id TEXT PRIMARY KEY REFERENCES users(id),enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),destination TEXT NOT NULL DEFAULT '',updated INTEGER NOT NULL, channel TEXT NOT NULL DEFAULT 'webhook' CHECK(channel IN ('webhook','web_push')), public_key TEXT NOT NULL DEFAULT '', destination_env TEXT NOT NULL DEFAULT '');

CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),kind TEXT NOT NULL,payload TEXT NOT NULL,delivery_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL, owner TEXT, lease_expires INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0, lease_fence INTEGER NOT NULL DEFAULT 0, retry_at INTEGER NOT NULL DEFAULT 0, max_attempts INTEGER NOT NULL DEFAULT 3, last_error TEXT);

CREATE TABLE quota_reservations(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),bytes INTEGER NOT NULL CHECK(bytes>=0),created INTEGER NOT NULL, expires INTEGER NOT NULL DEFAULT 0);

CREATE TABLE recovery_codes(user_id TEXT NOT NULL REFERENCES users(id),code_hash TEXT NOT NULL,used INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,PRIMARY KEY(user_id,code_hash));

CREATE TABLE restore_operations(id TEXT PRIMARY KEY,state TEXT NOT NULL CHECK(state IN ('prepared','old_moved','committed','rolled_back')),root TEXT NOT NULL,staged TEXT NOT NULL,old_root TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE restore_requests(id TEXT PRIMARY KEY,target TEXT NOT NULL,snapshot_id TEXT NOT NULL,mode TEXT NOT NULL CHECK(mode IN ('restore','verify')),keyring_env TEXT NOT NULL,kek_env TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),detail TEXT NOT NULL DEFAULT '',owner TEXT,requested_by TEXT REFERENCES users(id),created INTEGER NOT NULL,started INTEGER,finished INTEGER,updated INTEGER NOT NULL);

CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);

CREATE TABLE security_credentials(user_id TEXT PRIMARY KEY REFERENCES users(id),totp_secret BLOB,totp_last_counter INTEGER NOT NULL DEFAULT -1,created INTEGER NOT NULL, pending_totp_secret BLOB, pending_created INTEGER NOT NULL DEFAULT 0, totp_key_version INTEGER, pending_totp_key_version INTEGER);

CREATE TABLE sessions(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),csrf TEXT NOT NULL,expires INTEGER NOT NULL,epoch INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0,restricted INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL, device_id TEXT);

CREATE TABLE settings(name TEXT PRIMARY KEY,value TEXT NOT NULL);

CREATE TABLE share_transfers(id INTEGER PRIMARY KEY AUTOINCREMENT,share_id TEXT NOT NULL REFERENCES shares(id),started INTEGER NOT NULL,completed INTEGER,bytes INTEGER NOT NULL DEFAULT 0 CHECK(bytes>=0),state TEXT NOT NULL CHECK(state IN ('started','completed','failed')), owner_id TEXT REFERENCES users(id), lease_token TEXT, lease_expires INTEGER NOT NULL DEFAULT 0, lease_fence INTEGER NOT NULL DEFAULT 0);

CREATE TABLE shared_expiries(path TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),expires INTEGER NOT NULL,created INTEGER NOT NULL);

CREATE TABLE shared_path_owners(path TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),created INTEGER NOT NULL);

CREATE TABLE shares(id TEXT PRIMARY KEY,path TEXT,expires INTEGER,created INTEGER, owner_id TEXT REFERENCES users(id), scope TEXT NOT NULL DEFAULT 'shared', revoked INTEGER NOT NULL DEFAULT 0, password_verifier TEXT, max_downloads INTEGER NOT NULL DEFAULT 0 CHECK(max_downloads>=0), download_count INTEGER NOT NULL DEFAULT 0 CHECK(download_count>=0), upload_only INTEGER NOT NULL DEFAULT 0 CHECK(upload_only IN (0,1)));

CREATE TABLE signup_requests(id TEXT PRIMARY KEY,username TEXT NOT NULL COLLATE NOCASE,password_verifier TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','approved','rejected')),requested INTEGER NOT NULL,decided INTEGER,decided_by TEXT REFERENCES users(id),user_id TEXT REFERENCES users(id));

CREATE TABLE smart_observations(id INTEGER PRIMARY KEY AUTOINCREMENT,device TEXT NOT NULL,observed INTEGER NOT NULL,payload TEXT NOT NULL,source TEXT NOT NULL CHECK(source='smart-observer'));

CREATE TABLE snapshot_schedules(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,interval_seconds INTEGER NOT NULL CHECK(interval_seconds>=3600),keep_count INTEGER NOT NULL CHECK(keep_count>=1),enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),last_run INTEGER NOT NULL DEFAULT 0,last_state TEXT,next_run INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL);

CREATE TABLE snapshots(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,label TEXT NOT NULL,storage TEXT NOT NULL UNIQUE,files INTEGER NOT NULL DEFAULT 0,bytes INTEGER NOT NULL DEFAULT 0,state TEXT NOT NULL CHECK(state IN ('creating','ready','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE team_folders(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE COLLATE NOCASE,storage TEXT NOT NULL UNIQUE,created INTEGER NOT NULL,created_by TEXT REFERENCES users(id), quota_bytes INTEGER NOT NULL DEFAULT 0 CHECK(quota_bytes>=0));

CREATE TABLE trash(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,storage TEXT NOT NULL,size INTEGER NOT NULL,created INTEGER NOT NULL);

CREATE TABLE trash_file_metadata(trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,path TEXT NOT NULL,tags TEXT NOT NULL,favorite INTEGER NOT NULL,accessed INTEGER NOT NULL,PRIMARY KEY(trash_id,path));

CREATE TABLE trash_journal(id TEXT PRIMARY KEY,actor_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,operation TEXT NOT NULL CHECK(operation IN ('move','restore','purge')),trash_id TEXT NOT NULL,source_path TEXT NOT NULL,target_path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE trash_media_assets(trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,id TEXT NOT NULL,path TEXT NOT NULL,kind TEXT NOT NULL,size INTEGER NOT NULL,modified INTEGER NOT NULL,created INTEGER NOT NULL,PRIMARY KEY(trash_id,path));

CREATE TABLE upload_publications(upload_id TEXT PRIMARY KEY REFERENCES upload_sessions(id) ON DELETE CASCADE,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,target_path TEXT NOT NULL,source_device INTEGER NOT NULL,source_inode INTEGER NOT NULL,artifact_bytes INTEGER NOT NULL,artifact_sha256 TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL);

CREATE TABLE upload_sessions(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,name TEXT NOT NULL,total_bytes INTEGER NOT NULL CHECK(total_bytes>=0),received_bytes INTEGER NOT NULL DEFAULT 0 CHECK(received_bytes>=0),state TEXT NOT NULL CHECK(state IN ('created','uploading','complete','expired','revoked')),expires INTEGER NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,reservation_id TEXT,idempotency_key TEXT,approved INTEGER NOT NULL DEFAULT 1 CHECK(approved IN (0,1)), lease_token TEXT, lease_expires INTEGER NOT NULL DEFAULT 0, quota_owner_id TEXT REFERENCES users(id), generation INTEGER NOT NULL DEFAULT 0, finalizing INTEGER NOT NULL DEFAULT 0 CHECK(finalizing IN (0,1)), final_path TEXT, lease_fence INTEGER NOT NULL DEFAULT 0, artifact_sha256 TEXT, artifact_bytes INTEGER, retain_seconds INTEGER NOT NULL DEFAULT 0 CHECK(retain_seconds>=0), guest_file_verifier TEXT, part_size INTEGER NOT NULL DEFAULT 0 CHECK(part_size>=0));

CREATE TABLE user_usage(user_id TEXT PRIMARY KEY REFERENCES users(id),bytes INTEGER NOT NULL DEFAULT 0,calculated INTEGER NOT NULL);

CREATE TABLE users(id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE COLLATE NOCASE, role TEXT NOT NULL CHECK(role IN ('admin','user')), password_verifier TEXT NOT NULL, quota_bytes INTEGER NOT NULL CHECK(quota_bytes>=0), state TEXT NOT NULL CHECK(state IN ('active','disabled','password_change_required','retired')), must_change_password INTEGER NOT NULL DEFAULT 0, session_epoch INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL, password_changed INTEGER NOT NULL DEFAULT 0, last_seen INTEGER NOT NULL DEFAULT 0, display_name TEXT NOT NULL DEFAULT '', email TEXT NOT NULL DEFAULT '', timezone TEXT NOT NULL DEFAULT '', locale TEXT NOT NULL DEFAULT '', guest INTEGER NOT NULL DEFAULT 0 CHECK(guest IN (0,1)), privacy_mode INTEGER NOT NULL DEFAULT 0 CHECK(privacy_mode IN (0,1)));

CREATE TABLE versions(id TEXT PRIMARY KEY,path TEXT,storage TEXT,size INTEGER,created INTEGER, owner_id TEXT REFERENCES users(id), scope TEXT NOT NULL DEFAULT 'shared', original_name TEXT);

CREATE TABLE worker_jobs(id TEXT PRIMARY KEY,worker TEXT NOT NULL CHECK(worker IN ('backup','media','archive_dedup')),state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),payload TEXT NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL,lease_fence INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0,max_attempts INTEGER NOT NULL DEFAULT 3,last_error TEXT,delivery_key TEXT,submitter_id TEXT REFERENCES users(id),result TEXT);

CREATE INDEX audit_log_created_idx ON audit_log(created,id);

CREATE INDEX backup_runs_schedule_idx ON backup_runs(schedule_id,started);

CREATE INDEX backup_schedules_due_idx ON backup_schedules(enabled,next_run);

CREATE INDEX encrypted_vault_folders_owner_idx ON encrypted_vault_folders(user_id,updated,id);

CREATE UNIQUE INDEX encrypted_vault_folders_owner_name_idx ON encrypted_vault_folders(user_id,name COLLATE NOCASE);

CREATE INDEX encrypted_vault_items_owner_idx ON encrypted_vault_items(user_id,state,created);

CREATE INDEX encrypted_vault_items_vault_idx ON encrypted_vault_items(vault_id,state,created);

-- Secure-folder pages are ordered by the latest metadata update. Keep the
-- tenant and vault columns in the same index so a paged listing does not scan
-- the whole vault and sort it in a temporary B-tree.
CREATE INDEX encrypted_vault_items_listing_idx ON encrypted_vault_items(user_id,vault_id,state,updated DESC,id DESC);

CREATE INDEX encrypted_vault_items_owner_updated_idx ON encrypted_vault_items(user_id,state,updated DESC,id DESC);

CREATE INDEX file_metadata_owner_scope_path_idx ON file_metadata(owner_id,scope,path);

CREATE INDEX folder_grants_subject_idx ON folder_grants(subject_kind,subject_id);

CREATE INDEX group_members_user_idx ON group_members(user_id);

CREATE INDEX guest_file_credentials_owner_idx ON guest_file_credentials(owner_id,path);

CREATE INDEX media_assets_gallery_idx ON media_assets(owner_id,scope,created DESC,id DESC);

CREATE INDEX media_index_outbox_retry_idx ON media_index_outbox(state,retry_at,created);

CREATE INDEX mutation_journal_state_idx ON mutation_journal(state,created);

CREATE INDEX notification_events_owner_idx ON notification_events(owner_id,state,created);

CREATE INDEX notification_events_worker_idx ON notification_events(state,retry_at,created);

CREATE INDEX quota_reservations_user_idx ON quota_reservations(user_id);

CREATE INDEX restore_requests_state_idx ON restore_requests(state,created);

CREATE INDEX sessions_user_idx ON sessions(user_id);

CREATE UNIQUE INDEX sessions_active_device_idx ON sessions(user_id,device_id)
WHERE revoked=0 AND device_id IS NOT NULL AND device_id<>'';

CREATE INDEX share_transfers_lease_idx ON share_transfers(state,lease_expires);

CREATE INDEX share_transfers_share_idx ON share_transfers(share_id,state);

CREATE INDEX shared_expiries_due_idx ON shared_expiries(expires);

CREATE INDEX shared_path_owners_owner_idx ON shared_path_owners(owner_id,path);

CREATE INDEX shares_owner_scope_idx ON shares(owner_id,scope,created);

CREATE UNIQUE INDEX signup_requests_pending_idx ON signup_requests(username) WHERE state='pending';

CREATE INDEX signup_requests_state_idx ON signup_requests(state,requested);

CREATE INDEX snapshot_schedules_due_idx ON snapshot_schedules(enabled,next_run);

CREATE UNIQUE INDEX snapshot_schedules_scope_idx ON snapshot_schedules(owner_id,scope);

CREATE INDEX snapshots_owner_idx ON snapshots(owner_id,scope,created);

CREATE INDEX trash_journal_state_idx ON trash_journal(state,created);

CREATE INDEX trash_owner_scope_idx ON trash(owner_id,scope,created);

CREATE INDEX upload_publications_state_idx ON upload_publications(state,created);

CREATE UNIQUE INDEX upload_sessions_active_destination_idx ON upload_sessions(owner_id,scope,path,name) WHERE state IN ('created','uploading');

CREATE UNIQUE INDEX upload_sessions_idempotency_idx ON upload_sessions(owner_id,idempotency_key) WHERE idempotency_key IS NOT NULL;

CREATE INDEX upload_sessions_lease_idx ON upload_sessions(state,lease_expires);

CREATE INDEX versions_owner_scope_path_idx ON versions(owner_id,scope,path,created);

CREATE UNIQUE INDEX worker_jobs_delivery_key_idx ON worker_jobs(delivery_key) WHERE delivery_key IS NOT NULL;

CREATE INDEX worker_jobs_lease_idx ON worker_jobs(worker,state,lease_expires);

CREATE INDEX worker_jobs_submitter_idx ON worker_jobs(submitter_id,worker,created);
