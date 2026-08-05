#!/usr/bin/env python3
"""Small, self-contained myNAS server.  v1 is deliberately Shared-only; v2 is principal scoped."""
import base64, ctypes, errno, fcntl, hashlib, hmac, http.cookies, io, json, mimetypes, os, re, secrets, shutil, sqlite3, stat, tempfile, time, urllib.parse, uuid, zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath

ROOT=Path(os.environ.get('NAS_ROOT','./data')).resolve(); HOST=os.environ.get('NAS_HOST','0.0.0.0'); PORT=int(os.environ.get('NAS_PORT','8080'))
MAX_UPLOAD=int(os.environ.get('NAS_MAX_UPLOAD',str(10*1024**3))); SESSION_TTL=int(os.environ.get('NAS_SESSION_TTL','43200')); STATIC=Path(__file__).with_name('web')
DB=Path(os.environ.get('NAS_DB',str(ROOT/'.mynas.db'))); SECRET=os.environ.get('NAS_SECRET','dev-secret-change-me').encode(); FAILED={}; FAILED_LOCK=__import__('threading').Lock()
SHARE_FAILED={}; SHARE_FAILED_LOCK=__import__('threading').Lock(); SHARE_RATE_LIMIT=int(os.environ.get('NAS_SHARE_RATE_LIMIT','5')); SHARE_FAILED_MAX_KEYS=max(1,int(os.environ.get('NAS_SHARE_RATE_MAX_KEYS','10000')))
LEGACY_USER=os.environ.get('NAS_USER','admin'); LEGACY_PASSWORD=os.environ.get('NAS_PASSWORD','change-me'); BOOTSTRAP_TOKEN=os.environ.get('NAS_BOOTSTRAP_TOKEN','')
RATE_WINDOW=int(os.environ.get('NAS_LOGIN_RATE_WINDOW','300')); RATE_LIMIT=int(os.environ.get('NAS_LOGIN_RATE_LIMIT','5')); FAILED_MAX_KEYS=max(1,int(os.environ.get('NAS_LOGIN_RATE_MAX_KEYS','10000')))
os.umask(0o007)
MUTATION_LOCK=__import__('threading').RLock()

def safe_path(raw='', root=None):
 raw=urllib.parse.unquote(str(raw)); p=PurePosixPath(raw.replace('\\','/')); root=(root or ROOT).resolve()
 if p.is_absolute() or '..' in p.parts or '\0' in raw: raise ValueError('잘못된 경로입니다')
 target=root.joinpath(*p.parts).resolve()
 if target!=root and root not in target.parents: raise ValueError('저장소 밖의 경로입니다')
 return target

def rel(p, root=None): return p.resolve().relative_to((root or ROOT).resolve()).as_posix()
def valid_name(n):
 if not n or n in ('.','..') or any(x in n for x in ('/','\\','\0')): raise ValueError('잘못된 이름입니다')
 return n
def valid_username(username):
 if not isinstance(username,str) or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,63}',username): raise ValueError('invalid-username')
 return username

def pbkdf2(password, salt=None):
 salt=salt or secrets.token_bytes(16); rounds=310000
 digest=hashlib.pbkdf2_hmac('sha256',password.encode(),salt,rounds)
 return 'pbkdf2_sha256$%d$%s$%s'%(rounds,base64.b64encode(salt).decode(),base64.b64encode(digest).decode())
def verify_password(password, verifier):
 try:
  algo, rounds, salt, digest=verifier.split('$'); got=hashlib.pbkdf2_hmac('sha256',password.encode(),base64.b64decode(salt),int(rounds)); return algo=='pbkdf2_sha256' and hmac.compare_digest(got,base64.b64decode(digest))
 except (ValueError,TypeError): return False

def _db_migrations():
 DB.parent.mkdir(parents=True,exist_ok=True); c=sqlite3.connect(DB, timeout=15); c.row_factory=sqlite3.Row; c.execute('PRAGMA foreign_keys=ON'); c.execute('PRAGMA journal_mode=WAL')
 c.execute('CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)')
 c.execute('CREATE TABLE IF NOT EXISTS favorites(path TEXT PRIMARY KEY, created INTEGER)'); c.execute('CREATE TABLE IF NOT EXISTS shares(id TEXT PRIMARY KEY,path TEXT,expires INTEGER,created INTEGER)'); c.execute('CREATE TABLE IF NOT EXISTS activity(id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT,path TEXT,detail TEXT,created INTEGER)'); c.execute('CREATE TABLE IF NOT EXISTS versions(id TEXT PRIMARY KEY,path TEXT,storage TEXT,size INTEGER,created INTEGER)')
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=1').fetchone():
  c.executescript('''CREATE TABLE users(id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE COLLATE NOCASE, role TEXT NOT NULL CHECK(role IN ('admin','user')), password_verifier TEXT NOT NULL, quota_bytes INTEGER NOT NULL CHECK(quota_bytes>=0), state TEXT NOT NULL CHECK(state IN ('active','disabled','password_change_required','retired')), must_change_password INTEGER NOT NULL DEFAULT 0, session_epoch INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL); CREATE TABLE sessions(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),csrf TEXT NOT NULL,expires INTEGER NOT NULL,epoch INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0,restricted INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL); CREATE INDEX sessions_user_idx ON sessions(user_id); CREATE TABLE user_usage(user_id TEXT PRIMARY KEY REFERENCES users(id),bytes INTEGER NOT NULL DEFAULT 0,calculated INTEGER NOT NULL);''')
  c.execute('INSERT INTO schema_migrations VALUES(1,?)',(int(time.time()),)); c.commit()
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=2').fetchone():
  c.executescript('''CREATE TABLE quota_reservations(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),bytes INTEGER NOT NULL CHECK(bytes>=0),created INTEGER NOT NULL); CREATE INDEX quota_reservations_user_idx ON quota_reservations(user_id); CREATE TABLE legacy_migration_entries(path TEXT PRIMARY KEY, status TEXT NOT NULL, target TEXT, updated INTEGER NOT NULL);''')
  c.execute('INSERT INTO schema_migrations VALUES(2,?)',(int(time.time()),)); c.commit()
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=3').fetchone():
  c.execute('ALTER TABLE quota_reservations ADD COLUMN expires INTEGER NOT NULL DEFAULT 0')
  c.execute('INSERT INTO schema_migrations VALUES(3,?)',(int(time.time()),)); c.commit()
 def apply_migration(version, statements):
  c.execute('BEGIN IMMEDIATE')
  try:
   if c.execute('SELECT 1 FROM schema_migrations WHERE version=?',(version,)).fetchone():
    c.rollback(); return
   for statement in statements: c.execute(statement)
   c.execute('INSERT INTO schema_migrations VALUES(?,?)',(version,int(time.time())))
   c.commit()
  except Exception:
   c.rollback(); raise
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=4').fetchone():
  legacy_rows=c.execute('SELECT (SELECT count(*) FROM shares)+(SELECT count(*) FROM versions)').fetchone()[0]
  legacy_owner=None
  legacy_adoption=None
  if legacy_rows:
   principals=c.execute('SELECT id FROM users ORDER BY created,id').fetchall()
   # Old installations can have legacy rows but no v1 principal. Adopt them
   # before adding ownership columns; share/version identifiers remain untouched.
   if not principals:
    valid_username(LEGACY_USER)
    legacy_owner=str(uuid.uuid4()); now=int(time.time())
    legacy_adoption=(legacy_owner,LEGACY_USER,'admin',pbkdf2(LEGACY_PASSWORD),int(os.environ.get('NAS_DEFAULT_QUOTA_BYTES',str(100*1024**3))),'password_change_required',1,0,now)
    principals=[{'id':legacy_owner}]
   if len(principals)!=1: raise RuntimeError('legacy-ownership-ambiguous')
   legacy_owner=principals[0]['id']
  statements=["ALTER TABLE shares ADD COLUMN owner_id TEXT REFERENCES users(id)","ALTER TABLE shares ADD COLUMN scope TEXT NOT NULL DEFAULT 'shared'","ALTER TABLE shares ADD COLUMN revoked INTEGER NOT NULL DEFAULT 0","ALTER TABLE versions ADD COLUMN owner_id TEXT REFERENCES users(id)","ALTER TABLE versions ADD COLUMN scope TEXT NOT NULL DEFAULT 'shared'","ALTER TABLE versions ADD COLUMN original_name TEXT","CREATE TABLE trash(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,storage TEXT NOT NULL,size INTEGER NOT NULL,created INTEGER NOT NULL)","CREATE INDEX trash_owner_scope_idx ON trash(owner_id,scope,created)","CREATE INDEX versions_owner_scope_path_idx ON versions(owner_id,scope,path,created)","CREATE INDEX shares_owner_scope_idx ON shares(owner_id,scope,created)"]
  if legacy_owner:
   statements.extend([("UPDATE shares SET owner_id=?,scope='shared',revoked=0 WHERE owner_id IS NULL",(legacy_owner,)),("UPDATE versions SET owner_id=?,scope='shared' WHERE owner_id IS NULL",(legacy_owner,))])
  c.execute('BEGIN IMMEDIATE')
  try:
   if legacy_adoption: c.execute('INSERT INTO users VALUES(?,?,?,?,?,?,?,?,?)',legacy_adoption)
   for statement in statements:
    if isinstance(statement,tuple): c.execute(*statement)
    else: c.execute(statement)
   c.execute('INSERT INTO schema_migrations VALUES(4,?)',(int(time.time()),)); c.commit()
  except Exception:
   c.rollback(); raise
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=5').fetchone():
  apply_migration(5,["CREATE TABLE restore_operations(id TEXT PRIMARY KEY,state TEXT NOT NULL CHECK(state IN ('prepared','old_moved','committed','rolled_back')),root TEXT NOT NULL,staged TEXT NOT NULL,old_root TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL)","CREATE TABLE backup_keys(version INTEGER PRIMARY KEY,state TEXT NOT NULL CHECK(state IN ('active','retired')),kek_reference TEXT NOT NULL UNIQUE,created INTEGER NOT NULL,retired INTEGER)","CREATE TABLE backup_envelopes(id TEXT PRIMARY KEY,backup_id TEXT NOT NULL,key_version INTEGER NOT NULL REFERENCES backup_keys(version),algorithm TEXT NOT NULL CHECK(algorithm='AES-256-GCM'),nonce BLOB NOT NULL CHECK(length(nonce)=12),tag BLOB NOT NULL CHECK(length(tag)=16),created INTEGER NOT NULL)","CREATE TABLE worker_jobs(id TEXT PRIMARY KEY,worker TEXT NOT NULL CHECK(worker IN ('backup','media','cleanup','smart_ingest')),state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),payload TEXT NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL)","CREATE INDEX worker_jobs_lease_idx ON worker_jobs(worker,state,lease_expires)","CREATE TABLE smart_observations(id INTEGER PRIMARY KEY AUTOINCREMENT,device TEXT NOT NULL,observed INTEGER NOT NULL,payload TEXT NOT NULL,source TEXT NOT NULL CHECK(source='smart-observer'))","CREATE TABLE upload_sessions(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,name TEXT NOT NULL,total_bytes INTEGER NOT NULL CHECK(total_bytes>=0),received_bytes INTEGER NOT NULL DEFAULT 0 CHECK(received_bytes>=0),state TEXT NOT NULL CHECK(state IN ('created','uploading','complete','expired','revoked')),expires INTEGER NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,UNIQUE(owner_id,scope,path,name,state))","CREATE TABLE share_transfers(id INTEGER PRIMARY KEY AUTOINCREMENT,share_id TEXT NOT NULL REFERENCES shares(id),started INTEGER NOT NULL,completed INTEGER,bytes INTEGER NOT NULL DEFAULT 0 CHECK(bytes>=0),state TEXT NOT NULL CHECK(state IN ('started','completed','failed')))","CREATE INDEX share_transfers_share_idx ON share_transfers(share_id,state)","CREATE TABLE dav_passwords(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),verifier TEXT NOT NULL,created INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0)","CREATE TABLE dav_locks(token TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),path TEXT NOT NULL,etag TEXT NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL)","CREATE TABLE feature_flags(name TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)))","INSERT INTO feature_flags(name,enabled) VALUES ('backup',0),('restore',0),('media',0),('smart_ingest',0),('webdav',0),('resumable_upload',0),('dedupe',0)"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=6').fetchone():
  apply_migration(6,["CREATE TABLE security_credentials(user_id TEXT PRIMARY KEY REFERENCES users(id),totp_secret BLOB,totp_last_counter INTEGER NOT NULL DEFAULT -1,created INTEGER NOT NULL)","CREATE TABLE recovery_codes(user_id TEXT NOT NULL REFERENCES users(id),code_hash TEXT NOT NULL,used INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,PRIMARY KEY(user_id,code_hash))","CREATE TABLE devices(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id),label TEXT NOT NULL,created INTEGER NOT NULL,last_seen INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0)","ALTER TABLE sessions ADD COLUMN device_id TEXT","CREATE TABLE file_metadata(owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,tags TEXT NOT NULL DEFAULT '[]',favorite INTEGER NOT NULL DEFAULT 0,accessed INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(owner_id,scope,path))","CREATE TABLE audit_log(id INTEGER PRIMARY KEY AUTOINCREMENT,actor_id TEXT,action TEXT NOT NULL,path TEXT NOT NULL DEFAULT '',detail TEXT NOT NULL DEFAULT '',created INTEGER NOT NULL)","CREATE INDEX audit_log_created_idx ON audit_log(created,id)"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=7').fetchone():
  apply_migration(7,["CREATE TABLE media_assets(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,kind TEXT NOT NULL CHECK(kind IN ('photo','video')),size INTEGER NOT NULL,modified INTEGER NOT NULL,created INTEGER NOT NULL,UNIQUE(owner_id,scope,path))","CREATE INDEX media_assets_gallery_idx ON media_assets(owner_id,scope,created DESC,id DESC)","ALTER TABLE upload_sessions ADD COLUMN reservation_id TEXT","ALTER TABLE upload_sessions ADD COLUMN idempotency_key TEXT","CREATE UNIQUE INDEX upload_sessions_idempotency_idx ON upload_sessions(owner_id,idempotency_key) WHERE idempotency_key IS NOT NULL"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=8').fetchone():
  apply_migration(8,["ALTER TABLE shares ADD COLUMN password_verifier TEXT","ALTER TABLE shares ADD COLUMN max_downloads INTEGER NOT NULL DEFAULT 0 CHECK(max_downloads>=0)","ALTER TABLE shares ADD COLUMN download_count INTEGER NOT NULL DEFAULT 0 CHECK(download_count>=0)","ALTER TABLE shares ADD COLUMN upload_only INTEGER NOT NULL DEFAULT 0 CHECK(upload_only IN (0,1))","ALTER TABLE upload_sessions ADD COLUMN approved INTEGER NOT NULL DEFAULT 1 CHECK(approved IN (0,1))"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=9').fetchone():
  apply_migration(9,["ALTER TABLE worker_jobs ADD COLUMN lease_fence INTEGER NOT NULL DEFAULT 0","ALTER TABLE worker_jobs ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0","ALTER TABLE worker_jobs ADD COLUMN max_attempts INTEGER NOT NULL DEFAULT 3","ALTER TABLE worker_jobs ADD COLUMN last_error TEXT","ALTER TABLE worker_jobs ADD COLUMN delivery_key TEXT","CREATE UNIQUE INDEX worker_jobs_delivery_key_idx ON worker_jobs(delivery_key) WHERE delivery_key IS NOT NULL","ALTER TABLE upload_sessions RENAME TO upload_sessions_legacy","CREATE TABLE upload_sessions(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,name TEXT NOT NULL,total_bytes INTEGER NOT NULL CHECK(total_bytes>=0),received_bytes INTEGER NOT NULL DEFAULT 0 CHECK(received_bytes>=0),state TEXT NOT NULL CHECK(state IN ('created','uploading','complete','expired','revoked')),expires INTEGER NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,reservation_id TEXT,idempotency_key TEXT,approved INTEGER NOT NULL DEFAULT 1 CHECK(approved IN (0,1)))","INSERT INTO upload_sessions SELECT id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,approved FROM upload_sessions_legacy","DROP TABLE upload_sessions_legacy","CREATE UNIQUE INDEX upload_sessions_active_destination_idx ON upload_sessions(owner_id,scope,path,name) WHERE state IN ('created','uploading')","CREATE UNIQUE INDEX upload_sessions_idempotency_idx ON upload_sessions(owner_id,idempotency_key) WHERE idempotency_key IS NOT NULL"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=10').fetchone():
  apply_migration(10,["ALTER TABLE security_credentials ADD COLUMN pending_totp_secret BLOB","ALTER TABLE security_credentials ADD COLUMN pending_created INTEGER NOT NULL DEFAULT 0"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=11').fetchone():
  apply_migration(11,["ALTER TABLE upload_sessions ADD COLUMN lease_token TEXT","ALTER TABLE upload_sessions ADD COLUMN lease_expires INTEGER NOT NULL DEFAULT 0","CREATE INDEX upload_sessions_lease_idx ON upload_sessions(state,lease_expires)"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=12').fetchone():
  apply_migration(12,[
   "ALTER TABLE upload_sessions ADD COLUMN quota_owner_id TEXT REFERENCES users(id)",
   "ALTER TABLE upload_sessions ADD COLUMN generation INTEGER NOT NULL DEFAULT 0",
   "ALTER TABLE upload_sessions ADD COLUMN finalizing INTEGER NOT NULL DEFAULT 0 CHECK(finalizing IN (0,1))",
   "CREATE TABLE notification_config(user_id TEXT PRIMARY KEY REFERENCES users(id),enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),destination TEXT NOT NULL DEFAULT '',updated INTEGER NOT NULL)",
   "CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),kind TEXT NOT NULL,payload TEXT NOT NULL,delivery_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('queued','sent','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "ALTER TABLE share_transfers ADD COLUMN owner_id TEXT REFERENCES users(id)",
   "ALTER TABLE share_transfers ADD COLUMN lease_token TEXT",
   "ALTER TABLE share_transfers ADD COLUMN lease_expires INTEGER NOT NULL DEFAULT 0",
   "UPDATE upload_sessions SET quota_owner_id=owner_id WHERE quota_owner_id IS NULL",
   "UPDATE share_transfers SET owner_id=(SELECT owner_id FROM shares WHERE shares.id=share_transfers.share_id) WHERE owner_id IS NULL",
   "CREATE INDEX notification_events_owner_idx ON notification_events(owner_id,state,created)",
   "CREATE INDEX share_transfers_lease_idx ON share_transfers(state,lease_expires)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=13').fetchone():
  apply_migration(13,["ALTER TABLE notification_config ADD COLUMN channel TEXT NOT NULL DEFAULT 'webhook' CHECK(channel IN ('webhook','web_push'))","ALTER TABLE notification_config ADD COLUMN public_key TEXT NOT NULL DEFAULT ''"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=14').fetchone():
  apply_migration(14,["ALTER TABLE worker_jobs ADD COLUMN submitter_id TEXT REFERENCES users(id)","ALTER TABLE worker_jobs ADD COLUMN result TEXT","CREATE INDEX worker_jobs_submitter_idx ON worker_jobs(submitter_id,worker,created)","ALTER TABLE upload_sessions ADD COLUMN final_path TEXT"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=15').fetchone():
  apply_migration(15,["ALTER TABLE upload_sessions ADD COLUMN lease_fence INTEGER NOT NULL DEFAULT 0","ALTER TABLE share_transfers ADD COLUMN lease_fence INTEGER NOT NULL DEFAULT 0"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=16').fetchone():
  apply_migration(16,[
   "ALTER TABLE worker_jobs RENAME TO worker_jobs_legacy",
   "CREATE TABLE worker_jobs(id TEXT PRIMARY KEY,worker TEXT NOT NULL CHECK(worker IN ('backup','media','archive_dedup')),state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),payload TEXT NOT NULL,owner TEXT,lease_expires INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL,lease_fence INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0,max_attempts INTEGER NOT NULL DEFAULT 3,last_error TEXT,delivery_key TEXT,submitter_id TEXT REFERENCES users(id),result TEXT)",
   "INSERT INTO worker_jobs(id,worker,state,payload,owner,lease_expires,attempts,created,updated,lease_fence,retry_at,max_attempts,last_error,delivery_key,submitter_id,result) SELECT id,CASE worker WHEN 'cleanup' THEN 'archive_dedup' WHEN 'smart_ingest' THEN 'archive_dedup' ELSE worker END,state,payload,owner,lease_expires,attempts,created,updated,lease_fence,retry_at,max_attempts,last_error,delivery_key,submitter_id,result FROM worker_jobs_legacy",
   "DROP TABLE worker_jobs_legacy",
   "CREATE INDEX worker_jobs_lease_idx ON worker_jobs(worker,state,lease_expires)",
   "CREATE UNIQUE INDEX worker_jobs_delivery_key_idx ON worker_jobs(delivery_key) WHERE delivery_key IS NOT NULL",
   "CREATE INDEX worker_jobs_submitter_idx ON worker_jobs(submitter_id,worker,created)",
   "ALTER TABLE notification_events RENAME TO notification_events_legacy",
   "CREATE TABLE notification_events(id TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),kind TEXT NOT NULL,payload TEXT NOT NULL,delivery_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) SELECT id,owner_id,kind,payload,delivery_key,state,created,updated FROM notification_events_legacy",
   "DROP TABLE notification_events_legacy",
   "CREATE INDEX notification_events_owner_idx ON notification_events(owner_id,state,created)",
   "ALTER TABLE notification_config ADD COLUMN destination_env TEXT NOT NULL DEFAULT ''",
   "UPDATE notification_config SET enabled=0,destination='',public_key='',destination_env=''"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=17').fetchone():
  statements=["CREATE INDEX file_metadata_owner_scope_path_idx ON file_metadata(owner_id,scope,path)"] if c.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='file_metadata'").fetchone() else []
  apply_migration(17,statements)
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=18').fetchone():
  apply_migration(18,["ALTER TABLE upload_sessions ADD COLUMN artifact_sha256 TEXT","ALTER TABLE upload_sessions ADD COLUMN artifact_bytes INTEGER"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=19').fetchone():
  apply_migration(19,["CREATE TABLE mutation_journal(id TEXT PRIMARY KEY,actor_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,operation TEXT NOT NULL CHECK(operation IN ('rename','move')),source_path TEXT NOT NULL,target_path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)","CREATE INDEX mutation_journal_state_idx ON mutation_journal(state,created)"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=20').fetchone():
  notification_info={row['name']:row for row in c.execute("PRAGMA table_info(notification_events)")}
  notification_table=c.execute("SELECT sql FROM sqlite_master WHERE type='table' AND name='notification_events'").fetchone()
  if not notification_table or "state TEXT NOT NULL CHECK(state IN ('queued','running','sent','failed'))" not in notification_table['sql']:
   raise RuntimeError('notification-schema-incompatible')
  notification_index=c.execute("SELECT 1 FROM sqlite_master WHERE type='index' AND name='notification_events_worker_idx'").fetchone()
  if notification_index and tuple(row['name'] for row in c.execute("PRAGMA index_info(notification_events_worker_idx)"))!=('state','retry_at','created'):
   raise RuntimeError('notification-schema-incompatible')
  notification_leases=(
   ("owner","TEXT",0,None),
   ("lease_expires","INTEGER NOT NULL DEFAULT 0",1,"0"),
   ("attempts","INTEGER NOT NULL DEFAULT 0",1,"0"),
   ("lease_fence","INTEGER NOT NULL DEFAULT 0",1,"0"),
   ("retry_at","INTEGER NOT NULL DEFAULT 0",1,"0"),
   ("max_attempts","INTEGER NOT NULL DEFAULT 3",1,"3"),
   ("last_error","TEXT",0,None)
  )
  for name,declaration,notnull,default in notification_leases:
   existing=notification_info.get(name)
   if existing and (existing['type'].upper()!=declaration.split()[0] or existing['notnull']!=notnull or existing['dflt_value']!=default):
    raise RuntimeError('notification-schema-incompatible')
  statements=["ALTER TABLE notification_events ADD COLUMN %s %s"%(name,declaration) for name,declaration,_,_ in notification_leases if name not in notification_info]
  statements.append("CREATE INDEX IF NOT EXISTS notification_events_worker_idx ON notification_events(state,retry_at,created)")
  apply_migration(20,statements)
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=21').fetchone():
  apply_migration(21,[
   "ALTER TABLE security_credentials ADD COLUMN totp_key_version INTEGER",
   "ALTER TABLE security_credentials ADD COLUMN pending_totp_key_version INTEGER"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=22').fetchone():
  apply_migration(22,[
   "CREATE TABLE trash_file_metadata(trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,path TEXT NOT NULL,tags TEXT NOT NULL,favorite INTEGER NOT NULL,accessed INTEGER NOT NULL,PRIMARY KEY(trash_id,path))",
   "CREATE TABLE trash_media_assets(trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,id TEXT NOT NULL,path TEXT NOT NULL,kind TEXT NOT NULL,size INTEGER NOT NULL,modified INTEGER NOT NULL,created INTEGER NOT NULL,PRIMARY KEY(trash_id,path))"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=23').fetchone():
  apply_migration(23,[
   "ALTER TABLE mutation_journal ADD COLUMN source_device INTEGER",
   "ALTER TABLE mutation_journal ADD COLUMN source_inode INTEGER",
   "ALTER TABLE mutation_journal ADD COLUMN source_mode INTEGER"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=24').fetchone():
  apply_migration(24,[
   "ALTER TABLE mutation_journal ADD COLUMN source_ctime_ns INTEGER",
   "ALTER TABLE mutation_journal ADD COLUMN source_size INTEGER"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=25').fetchone():
  apply_migration(25,["ALTER TABLE mutation_journal ADD COLUMN source_sha256 TEXT"])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=26').fetchone():
  apply_migration(26,[
   "CREATE TABLE upload_publications(upload_id TEXT PRIMARY KEY REFERENCES upload_sessions(id) ON DELETE CASCADE,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,target_path TEXT NOT NULL,source_device INTEGER NOT NULL,source_inode INTEGER NOT NULL,artifact_bytes INTEGER NOT NULL,artifact_sha256 TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE INDEX upload_publications_state_idx ON upload_publications(state,created)",
   "CREATE TABLE media_index_outbox(upload_id TEXT PRIMARY KEY REFERENCES upload_sessions(id) ON DELETE CASCADE,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running')),attempts INTEGER NOT NULL DEFAULT 0,retry_at INTEGER NOT NULL DEFAULT 0,last_error TEXT,created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE INDEX media_index_outbox_retry_idx ON media_index_outbox(state,retry_at,created)"
  ])
 migrate_mutation_identities(c)
 rewrap_totp_credentials(c)
 return c
def _db():
 DB.parent.mkdir(parents=True,exist_ok=True)
 lock_fd=os.open(str(DB)+'.migration.lock',os.O_RDWR|os.O_CREAT,0o660)
 try:
  fcntl.flock(lock_fd,fcntl.LOCK_EX)
  return _db_migrations()
 finally:
  fcntl.flock(lock_fd,fcntl.LOCK_UN)
  os.close(lock_fd)
def db():
 with MUTATION_LOCK: return _db()

def shared_root(): return ROOT/'shared'
def home_root(uid): return ROOT/'homes'/uid
def descriptor_identity(fd):
 s=os.fstat(fd)
 if not stat.S_ISREG(s.st_mode): raise ValueError('regular-file-required')
 h=hashlib.sha256(); size=0; offset=0
 while True:
  chunk=os.pread(fd,1024*1024,offset)
  if not chunk: break
  size+=len(chunk); offset+=len(chunk); h.update(chunk)
 return size,h.hexdigest(),s
def artifact_identity(path):
 fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW)
 try:
  size,digest,_=descriptor_identity(fd); return size,digest
 finally: os.close(fd)
def open_descriptor_relative(root, relative):
 if not isinstance(relative,str) or not relative or PurePosixPath(relative).is_absolute(): raise ValueError('invalid-relative-descriptor')
 parts=PurePosixPath(relative).parts
 if any(part in ('','.','..') for part in parts): raise ValueError('descriptor-outside-root')
 flags=os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW; parent=os.open(root,flags)
 try:
  for component in parts[:-1]:
   child=os.open(component,flags,dir_fd=parent); os.close(parent); parent=child
  return os.open(parts[-1],os.O_RDONLY|os.O_NOFOLLOW,dir_fd=parent)
 finally: os.close(parent)
def renameat_noreplace(source_parent_fd, source_name, target_parent_fd, target_name):
 try: fn=getattr(ctypes.CDLL(None,use_errno=True),'renameat2',None)
 except OSError: fn=None
 if fn is None: raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',target_name)
 fn.argtypes=(ctypes.c_int,ctypes.c_char_p,ctypes.c_int,ctypes.c_char_p,ctypes.c_uint); fn.restype=ctypes.c_int
 if fn(source_parent_fd,os.fsencode(source_name),target_parent_fd,os.fsencode(target_name),1)==0:return
 error=ctypes.get_errno()
 if error==errno.EEXIST: raise FileExistsError(target_name)
 if error in (errno.ENOSYS,errno.EINVAL,errno.EOPNOTSUPP): raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',target_name)
 raise OSError(error,os.strerror(error),target_name)
def link_fd_noreplace(fd, target_parent_fd, target_name):
 try:fn=getattr(ctypes.CDLL(None,use_errno=True),'linkat',None)
 except OSError:fn=None
 if fn is None:raise OSError(errno.ENOTSUP,'descriptor-link-unsupported',target_name)
 fn.argtypes=(ctypes.c_int,ctypes.c_char_p,ctypes.c_int,ctypes.c_char_p,ctypes.c_int); fn.restype=ctypes.c_int
 if fn(-100,os.fsencode('/proc/self/fd/'+str(fd)),target_parent_fd,os.fsencode(target_name),0x400)==0:return
 error=ctypes.get_errno()
 if error==errno.EEXIST:raise FileExistsError(target_name)
 raise OSError(error,os.strerror(error),target_name)
def retain_upload_source(source):
 parent=os.open(source.parent,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW)
 fd=None; retained_name=None
 try:
  fd=os.open(source.name,os.O_RDONLY|os.O_NOFOLLOW,dir_fd=parent)
  size,digest,bound=descriptor_identity(fd)
  for _ in range(128):
   retained_name='.'+source.name+'.retained-'+secrets.token_hex(8)
   try:
    link_fd_noreplace(fd,parent,retained_name)
    break
   except FileExistsError:continue
  else:raise OSError(errno.EEXIST,'upload-retained-name-exhausted')
  return parent,fd,size,digest,bound,retained_name
 except Exception:
  if retained_name is not None:
   try:os.unlink(retained_name,dir_fd=parent)
   except FileNotFoundError:pass
  if fd is not None:os.close(fd)
  os.close(parent); raise
def close_retained_upload(retained):
 try:
  if len(retained)>5:os.unlink(retained[5],dir_fd=retained[0])
 except FileNotFoundError:pass
 finally:
  os.close(retained[1]); os.close(retained[0])
def publish_bound_upload(source, target, expected_size, expected_digest, expected_device=None, expected_inode=None, retained=None):
 """Publish one preclaimed name while retaining and verifying the source inode."""
 with MUTATION_LOCK:
  owned=retained is None
  retained=retain_upload_source(source) if owned else retained
  source_parent,fd,size,digest,bound=retained[:5]
  target_parent=os.open(target.parent,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW)
  try:
   if (size,digest)!=(expected_size,expected_digest) or (expected_device is not None and (bound.st_dev,bound.st_ino)!=(expected_device,expected_inode)): raise OSError('upload-artifact-changed')
   link_fd_noreplace(fd,target_parent,target.name)
   try:current_entry=os.stat(source.name,dir_fd=source_parent,follow_symlinks=False)
   except FileNotFoundError:current_entry=None
   if current_entry is not None and (current_entry.st_dev,current_entry.st_ino)==(bound.st_dev,bound.st_ino):os.unlink(source.name,dir_fd=source_parent)
   published=os.stat(target.name,dir_fd=target_parent,follow_symlinks=False); current=os.fstat(fd)
   if (published.st_dev,published.st_ino)!=(current.st_dev,current.st_ino): raise OSError('upload-artifact-changed')
   os.fsync(target_parent)
   return target
  finally:
   os.close(target_parent)
   if owned:close_retained_upload(retained)
def reconcile_upload_sessions(c, now=None):
 now=int(time.time()) if now is None else now
 c.execute('BEGIN IMMEDIATE')
 try:
  # A completed rename may survive a crash after the finalizer's lease expires.
  # Reconcile it before expiry can turn that terminal claim into an expired session.
  for session in c.execute("SELECT u.id,u.owner_id,u.quota_owner_id,u.reservation_id,u.scope,u.total_bytes,u.final_path,u.artifact_bytes,u.artifact_sha256,u.generation,u.lease_token,u.lease_fence,p.source_device,p.source_inode FROM upload_sessions u LEFT JOIN upload_publications p ON p.upload_id=u.id WHERE u.state IN ('created','uploading') AND u.finalizing=1 AND (u.lease_token IS NULL OR u.lease_expires<=?)",(now,)).fetchall():
   root=shared_root() if session['scope']=='shared' else home_root(session['owner_id'] if session['scope']=='home' else session['scope'][5:])
   target=scoped_path(root,session['final_path'] or '')
   matches=False
   if target.is_file() and not target.is_symlink() and session['artifact_bytes'] is not None and session['artifact_sha256']:
    size,digest=artifact_identity(target)
    matches=(size==session['artifact_bytes'] and digest==session['artifact_sha256'])
    if matches and session['source_device'] is not None:
     published=os.stat(target,follow_symlinks=False)
     matches=(published.st_dev,published.st_ino)==(session['source_device'],session['source_inode'])
   if matches:
    changed=c.execute("UPDATE upload_sessions SET state='complete',lease_token=NULL,lease_expires=0,finalizing=0,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND artifact_bytes=? AND artifact_sha256=?",(now,session['id'],session['owner_id'],session['generation'],session['lease_token'],session['lease_fence'],session['artifact_bytes'],session['artifact_sha256'])).rowcount
    if changed:
     c.execute("UPDATE upload_publications SET state='committed',updated=? WHERE upload_id=? AND state='prepared'",(now,session['id']))
     enqueue_media_index_tx(c,session['id'],session['owner_id'],session['scope'],session['final_path'],now)
     c.execute("DELETE FROM quota_reservations WHERE id=? AND user_id=?",(session['reservation_id'],session['quota_owner_id'] or session['owner_id']))
   else:
    c.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",(now,session['id'],session['owner_id'],session['generation'],session['lease_token'],session['lease_fence']))
    c.execute("UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",(now,session['id']))
  c.execute("UPDATE upload_sessions SET state='expired',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE state IN ('created','uploading') AND finalizing=0 AND expires<=?",(now,now))
  c.execute("DELETE FROM quota_reservations WHERE expires>0 AND expires<=?",(now,))
  for session in c.execute("SELECT id,owner_id,quota_owner_id,scope,total_bytes,reservation_id,expires FROM upload_sessions WHERE state IN ('created','uploading') AND expires>? AND (lease_token IS NULL OR lease_expires<=?)",(now,now)).fetchall():
   reservation=session['reservation_id']
   exists=reservation and c.execute('SELECT 1 FROM quota_reservations WHERE id=?',(reservation,)).fetchone()
   if not exists:
    reservation=secrets.token_hex(16)
    c.execute('INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)',(reservation,session['quota_owner_id'] or session['owner_id'],session['total_bytes'],now,session['expires']))
    c.execute('UPDATE upload_sessions SET reservation_id=? WHERE id=?',(reservation,session['id']))
   else: c.execute('UPDATE quota_reservations SET expires=? WHERE id=?',(session['expires'],reservation))
   root=shared_root() if session['scope']=='shared' else home_root(session['owner_id'] if session['scope']=='home' else session['scope'][5:])
   part=internal_dir(root,'.uploads')/(session['id']+'.part')
   actual=0
   if part.exists():
    if part.is_symlink() or not part.is_file(): raise ValueError('invalid-upload-part')
    actual=part.stat().st_size
    if actual>session['total_bytes']:
     fd=os.open(part,os.O_WRONLY|os.O_NOFOLLOW)
     try: os.ftruncate(fd,session['total_bytes']); os.fsync(fd)
     finally: os.close(fd)
     actual=session['total_bytes']
   c.execute('UPDATE upload_sessions SET received_bytes=?,lease_token=NULL,lease_expires=0,updated=? WHERE id=?',(actual,now,session['id']))
  c.execute("DELETE FROM quota_reservations WHERE id IN (SELECT reservation_id FROM upload_sessions WHERE state IN ('expired','revoked') AND reservation_id IS NOT NULL)")
  c.execute("DELETE FROM quota_reservations WHERE id NOT IN (SELECT reservation_id FROM upload_sessions WHERE state IN ('created','uploading') AND reservation_id IS NOT NULL)")
  c.commit()
 except Exception:
  c.rollback(); raise
def reconcile_share_transfers(c, now=None):
 now=int(time.time()) if now is None else now
 c.execute('BEGIN IMMEDIATE')
 try:
  rows=c.execute("SELECT share_id,count(*) AS n FROM share_transfers WHERE state='started' AND (lease_token IS NULL OR lease_expires<=?) GROUP BY share_id",(now,)).fetchall()
  for row in rows:
   c.execute('UPDATE shares SET download_count=MAX(0,download_count-?) WHERE id=?',(row['n'],row['share_id']))
  c.execute("UPDATE share_transfers SET state='failed',completed=?,lease_token=NULL,lease_expires=0 WHERE state='started' AND (lease_token IS NULL OR lease_expires<=?)",(now,now))
  c.commit()
 except Exception:
  c.rollback(); raise
def mutation_root(actor_id, scope):
 return shared_root() if scope=='shared' else home_root(actor_id if scope=='home' else scope[5:])
def mutation_identity(path):
 identity=os.lstat(path)
 digest=''
 if stat.S_ISREG(identity.st_mode):
  digest=hashlib.sha256(path.read_bytes()).hexdigest()
 return identity.st_dev,identity.st_ino,stat.S_IFMT(identity.st_mode),identity.st_ctime_ns,identity.st_size,digest
def journal_identity_matches(journal,path):
 identity=mutation_identity(path)
 return identity[:3]==(journal['source_device'],journal['source_inode'],journal['source_mode']) and identity[5]==(journal['source_sha256'] or '')
def finalize_mutation_tx(c, journal):
 actor={'id':journal['actor_id']}; old_path=journal['source_path']; new_path=journal['target_path']
 target=scoped_path(mutation_root(journal['actor_id'],journal['scope']),new_path)
 if not journal_identity_matches(journal,target): raise OSError('mutation-identity-conflict')
 metadata_rename_tx(c,actor,journal['scope'],old_path,new_path)
 c.execute("UPDATE media_assets SET path=?||substr(path,?) WHERE owner_id=? AND scope=? AND path LIKE ?",(new_path,len(old_path)+1,actor['id'],journal['scope'],old_path+'/%'))
 c.execute("UPDATE media_assets SET path=? WHERE owner_id=? AND scope=? AND path=?",(new_path,actor['id'],journal['scope'],old_path))
 audit_tx(c,actor['id'],'file.'+journal['operation'],new_path,{'mutation_id':journal['id']})
 c.execute("UPDATE mutation_journal SET state='committed',updated=? WHERE id=? AND state='prepared'",(int(time.time()),journal['id']))
def prepare_mutation(actor, scope, operation, old_path, new_path):
 ident=secrets.token_urlsafe(24); now=int(time.time()); root=mutation_root(actor['id'],scope)
 source_device,source_inode,source_mode,source_ctime_ns,source_size,source_sha256=mutation_identity(scoped_path(root,old_path)); c=db()
 try:
  c.execute('INSERT INTO mutation_journal(id,actor_id,scope,operation,source_path,target_path,state,created,updated,source_device,source_inode,source_mode,source_ctime_ns,source_size,source_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)',(ident,actor['id'],scope,operation,old_path,new_path,'prepared',now,now,source_device,source_inode,source_mode,source_ctime_ns,source_size,source_sha256)); c.commit()
 finally: c.close()
 return ident
def finalize_mutation(ident):
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE'); journal=c.execute("SELECT * FROM mutation_journal WHERE id=? AND state='prepared'",(ident,)).fetchone()
  if journal: finalize_mutation_tx(c,journal)
  c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
def discard_mutation(ident):
 c=db()
 try: c.execute("DELETE FROM mutation_journal WHERE id=? AND state='prepared'",(ident,)); c.commit()
 finally: c.close()
def migrate_mutation_identities(c):
 rows=c.execute("SELECT * FROM mutation_journal WHERE state='prepared' AND (source_device IS NULL OR source_sha256 IS NULL)").fetchall()
 if not rows:return
 c.execute('BEGIN IMMEDIATE')
 try:
  for journal in rows:
   root=mutation_root(journal['actor_id'],journal['scope'])
   candidates=[path for path in (scoped_path(root,journal['source_path']),scoped_path(root,journal['target_path'])) if path.exists() or path.is_symlink()]
   if len(candidates)==1:
    device,inode,mode,ctime_ns,size,sha256=mutation_identity(candidates[0])
    c.execute('UPDATE mutation_journal SET source_device=?,source_inode=?,source_mode=?,source_ctime_ns=?,source_size=?,source_sha256=? WHERE id=?',(device,inode,mode,ctime_ns,size,sha256,journal['id']))
   else:
    c.execute("UPDATE mutation_journal SET state='failed',updated=? WHERE id=?",(int(time.time()),journal['id']))
  c.commit()
 except Exception:
  c.rollback(); raise
def reconcile_mutation_journal(c):
 c.execute('BEGIN IMMEDIATE')
 try:
  for journal in c.execute("SELECT * FROM mutation_journal WHERE state='prepared' ORDER BY created,id").fetchall():
   root=mutation_root(journal['actor_id'],journal['scope'])
   source=scoped_path(root,journal['source_path']); target=scoped_path(root,journal['target_path'])
   source_exists=source.exists() or source.is_symlink(); target_exists=target.exists() or target.is_symlink()
   if target_exists and not source_exists and journal_identity_matches(journal,target):
    finalize_mutation_tx(c,journal)
   elif source_exists and not target_exists and journal_identity_matches(journal,source):
    c.execute('DELETE FROM mutation_journal WHERE id=?',(journal['id'],))
   else:
    audit_tx(c,journal['actor_id'],'file.'+journal['operation']+'.recovery_failed',journal['target_path'],{'mutation_id':journal['id']})
    c.execute("UPDATE mutation_journal SET state='failed',updated=? WHERE id=?",(int(time.time()),journal['id']))
  c.commit()
 except Exception:
  c.rollback(); raise
def heartbeat_upload_lease(ident, token, fence, now=None, ttl=60):
 now=int(time.time()) if now is None else now
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  live=c.execute("UPDATE upload_sessions SET lease_expires=? WHERE id=? AND lease_token=? AND lease_fence=? AND state IN ('created','uploading') AND lease_expires>?",(now+ttl,ident,token,fence,now)).rowcount
  c.commit()
  return bool(live)
 finally: c.close()
def upload_lease_live(ident, token, fence, now=None):
 return heartbeat_upload_lease(ident,token,fence,now)
def initialize():
 with MUTATION_LOCK:
  ROOT.mkdir(parents=True,exist_ok=True); c=db()
  try:
   shared=shared_root(); homes=ROOT/'homes'
   shared.mkdir(exist_ok=True); homes.mkdir(exist_ok=True)
   row=c.execute('SELECT id FROM users LIMIT 1').fetchone()
   if not row:
    reserved={'.mynas.db','.mynas.db-wal','.mynas.db-shm','.mynas.db.migration.lock','shared','homes','.provisioning'}
    if any(p.name not in reserved for p in ROOT.iterdir()):
     raise RuntimeError('migration-required')
    valid_username(LEGACY_USER)
    uid=str(uuid.uuid4()); state='password_change_required' if LEGACY_USER=='admin' or LEGACY_PASSWORD=='admin' else 'active'
    c.execute('INSERT INTO users VALUES(?,?,?,?,?,?,?,?,?)',(uid,LEGACY_USER,'admin',pbkdf2(LEGACY_PASSWORD),int(os.environ.get('NAS_DEFAULT_QUOTA_BYTES',str(100*1024**3))),state,int(state!='active'),0,int(time.time())))
    stage=ROOT/'.provisioning'/uid; final=home_root(uid)
    try:
     stage.mkdir(parents=True,exist_ok=False); os.chmod(stage,0o700); final.parent.mkdir(parents=True,exist_ok=True); os.replace(stage,final); c.commit()
    except Exception:
     c.rollback(); shutil.rmtree(stage,ignore_errors=True); shutil.rmtree(final,ignore_errors=True); raise
   for principal in c.execute('SELECT id FROM users').fetchall():
    home_root(principal['id']).mkdir(mode=0o700,parents=True,exist_ok=True)
   reconcile_upload_sessions(c)
   reconcile_share_transfers(c)
   reconcile_mutation_journal(c)
  finally: c.close()
 process_media_index_outbox()

def canonical_home(uid):
 if not isinstance(uid,str) or not uid or '/' in uid or '\\' in uid: raise ValueError('invalid-user-id')
 c=db(); row=c.execute('SELECT id FROM users WHERE id=?',(uid,)).fetchone(); c.close()
 if not row: raise FileNotFoundError('user-not-found')
 root=home_root(row['id']).resolve(); homes=(ROOT/'homes').resolve()
 if homes not in root.parents: raise ValueError('invalid-home')
 return root
def principal_root(user, scope='home'):
 if scope=='home': return canonical_home(user['id'])
 if scope=='shared': return shared_root()
 if scope.startswith('home:') and user['role']=='admin': return canonical_home(scope[5:])
 raise PermissionError('권한이 없습니다')
def scoped_path(root, raw=''): return safe_path(raw,root)
def usage(root):
 return sum(p.stat().st_size for p in root.rglob('*') if p.is_file() and not p.is_symlink())
def growth_size(path):
 return usage(path) if path.is_dir() else path.stat().st_size
def rename_noreplace(src, dst):
 try: fn=getattr(ctypes.CDLL(None,use_errno=True),'renameat2',None)
 except OSError: fn=None
 if fn is None: raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',os.fspath(dst))
 fn.argtypes=(ctypes.c_int,ctypes.c_char_p,ctypes.c_int,ctypes.c_char_p,ctypes.c_uint)
 fn.restype=ctypes.c_int
 if fn(-100,os.fsencode(src),-100,os.fsencode(dst),1)==0:return
 error=ctypes.get_errno()
 if error==errno.EEXIST:raise FileExistsError(dst)
 if error in (errno.ENOSYS,errno.EINVAL,errno.EOPNOTSUPP): raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',os.fspath(dst))
 raise OSError(error,os.strerror(error),dst)

def cooperative_permissions(path):
 paths=[path]
 if path.is_dir(): paths.extend(path.rglob('*'))
 for entry in paths:
  if entry.is_symlink():continue
  mode=stat.S_IMODE(entry.stat().st_mode)
  entry.chmod(mode|0o060|(0o010 if entry.is_dir() else 0))

def copy_noreplace(src, dst):
 if src.is_symlink() or (src.is_dir() and any(entry.is_symlink() for entry in src.rglob('*'))): raise ValueError('symlink-copy-forbidden')
 staging=Path(tempfile.mkdtemp(prefix='.mynas-copy-',dir=dst.parent))
 payload=staging/'payload'
 try:
  if src.is_dir():
   shutil.copytree(src,payload,symlinks=True)
  else:
   fd=os.open(src,os.O_RDONLY|os.O_NOFOLLOW)
   with os.fdopen(fd,'rb') as reader, payload.open('xb') as writer:
    shutil.copyfileobj(reader,writer)
   shutil.copystat(src,payload,follow_symlinks=False)
  if payload.is_symlink() or (payload.is_dir() and any(entry.is_symlink() for entry in payload.rglob('*'))): raise ValueError('symlink-copy-forbidden')
  cooperative_permissions(payload)
  rename_noreplace(payload,dst)
 finally:
  shutil.rmtree(staging,ignore_errors=True)
def quota_owner(user, scope):
 if scope=='shared': return None
 uid=user['id'] if scope=='home' else scope[5:]
 c=db()
 try:
  owner=c.execute('SELECT * FROM users WHERE id=?',(uid,)).fetchone()
 finally: c.close()
 if not owner: raise FileNotFoundError('user-not-found')
 return owner
def mutation_boundary(user, scope, path, allow_root=False):
 root=principal_root(user,scope); target=scoped_path(root,path)
 if not allow_root and target==root.resolve(): raise ValueError('scope-root-mutation-forbidden')
 return root,target,quota_owner(user,scope)
def check_quota(user, root, increase):
 if root.resolve()==shared_root().resolve(): return None # Shared is explicitly global and unmetered.
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  current=c.execute('SELECT quota_bytes,state FROM users WHERE id=?',(user['id'],)).fetchone()
  if not current or current['state']!='active': raise PermissionError('계정이 활성 상태가 아닙니다')
  now=int(time.time()); c.execute('DELETE FROM quota_reservations WHERE expires>0 AND expires<=?',(now,))
  used=usage(root); reserved=c.execute('SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?',(user['id'],)).fetchone()[0]
  if used+reserved+increase>current['quota_bytes']: raise OverflowError('quota-exceeded')
  rid=secrets.token_hex(16); c.execute('INSERT OR REPLACE INTO user_usage VALUES(?,?,?)',(user['id'],used,now)); c.execute('INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)',(rid,user['id'],increase,now,9223372036854775807)); c.commit(); return rid
 except:
  c.rollback(); raise
 finally: c.close()
def release_quota(reservation):
 if reservation:
  c=db(); c.execute('DELETE FROM quota_reservations WHERE id=?',(reservation,)); c.commit(); c.close()
def item(p,root):
 s=p.stat(); return {'name':p.name,'path':rel(p,root),'directory':p.is_dir(),'size':s.st_size,'modified':int(s.st_mtime),'type':mimetypes.guess_type(p.name)[0] or 'application/octet-stream'}
def touch_metadata(owner,scope,path):
 c=db()
 try:
  c.execute("INSERT INTO file_metadata(owner_id,scope,path,accessed) VALUES(?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET accessed=excluded.accessed",(owner['id'],scope,path,int(time.time())))
  c.commit()
 finally: c.close()
def metadata_rename_tx(c, owner, scope, old_path, new_path):
 prefix=old_path+'/'
 c.execute("DELETE FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(owner['id'],scope,new_path,new_path+'/%'))
 c.execute("UPDATE file_metadata SET path=?||substr(path,?) WHERE owner_id=? AND scope=? AND path LIKE ?",(new_path,len(old_path)+1,owner['id'],scope,prefix+'%'))
 c.execute("UPDATE file_metadata SET path=? WHERE owner_id=? AND scope=? AND path=?",(new_path,owner['id'],scope,old_path))
def metadata_delete_tx(c, owner, scope, path):
 c.execute("DELETE FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(owner['id'],scope,path,path+'/%'))
def notification_provider_dto(enabled=False, destination_env=''):
 return {'v':1,'enabled':bool(enabled),'provider':{'kind':'webhook','destination_env':destination_env}}
def notification_destination_env(value):
 if not isinstance(value,str) or not re.fullmatch(r'[A-Z_][A-Z0-9_]{0,127}',value): raise ValueError('invalid-notification-destination-env')
 return value
def notify_tx(c,owner_id,kind,payload,delivery_key):
 if not isinstance(kind,str) or not kind or len(kind)>128 or not isinstance(payload,dict) or not isinstance(delivery_key,str) or not delivery_key: raise ValueError('invalid-notification-event')
 config=c.execute('SELECT enabled,destination_env FROM notification_config WHERE user_id=?',(owner_id,)).fetchone()
 if config and config['enabled'] and config['destination_env']:
  now=int(time.time()); event_payload={'version':1,'payload':payload}
  c.execute("INSERT OR IGNORE INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,?,?,?)",(secrets.token_urlsafe(18),owner_id,kind,json.dumps(event_payload,sort_keys=True,separators=(',',':')),delivery_key,'queued',now,now))
def notify(owner_id,kind,payload,delivery_key):
 c=db()
 try:
  notify_tx(c,owner_id,kind,payload,delivery_key); c.commit()
 finally: c.close()
def audit(action,path='',detail=''):
 c=db(); c.execute('INSERT INTO activity(action,path,detail,created) VALUES(?,?,?,?)',(action,path,detail,int(time.time()))); c.commit(); c.close()
def audit2(actor,action,path='',detail=''):
 c=db(); c.execute('INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)',(actor,action,path,audit_detail(detail),int(time.time()))); c.commit(); c.close()
def audit_tx(c,actor,action,path='',detail=''):
 c.execute('INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)',(actor,action,path,audit_detail(detail),int(time.time())))
def notification_destination(channel, destination, public_key=''):
 if channel!='webhook': raise ValueError('unsupported-notification-provider')
 return notification_destination_env(destination)
def totp(secret,counter):
 digest=hmac.new(secret,counter.to_bytes(8,'big'),hashlib.sha1).digest(); offset=digest[-1]&15; return str((int.from_bytes(digest[offset:offset+4],'big')&0x7fffffff)%1000000).zfill(6)
def verify_totp(secret,code,last):
 now=int(time.time())//30
 for counter in (now-1,now,now+1):
  if counter>last and hmac.compare_digest(totp(secret,counter),str(code)): return counter
 return None
def recovery_codes(): return ['-'.join((secrets.token_hex(4),secrets.token_hex(4))) for _ in range(10)]
def audit_detail(value):
 def redact(item, key=''):
  if re.search(r'(?i)(password|secret|token|code|authorization|cookie)',str(key)): return '[redacted]'
  if isinstance(item,dict): return {str(k):redact(v,k) for k,v in item.items()}
  if isinstance(item,(list,tuple)): return [redact(v) for v in item]
  if isinstance(item,str): return re.sub(r'(?i)\b(password|secret|token|code)\s*[:=]\s*[^,\s}\]]+','[redacted]',item)
  return item
 try: text=json.dumps(redact(value),ensure_ascii=False,sort_keys=True,separators=(',',':'))
 except (TypeError,ValueError): text=str(redact(value))
 return text[:512]
def _aesgcm(key):
 try:
  from cryptography.hazmat.primitives.ciphers.aead import AESGCM
 except ImportError: raise RuntimeError('totp-encryption-unavailable')
 return AESGCM(key)
def _legacy_totp_aead():
 return _aesgcm(hashlib.pbkdf2_hmac('sha256',SECRET,b'myNAS/totp/aes-256-gcm/v1',310000,32))
def _totp_keyring():
 try:
  raw=json.loads(os.environ.get('NAS_TOTP_KEYRING',''))
  keys={int(version):base64.b64decode(value,validate=True) for version,value in raw.items()}
 except (ValueError,TypeError,json.JSONDecodeError):
  raise RuntimeError('totp-keyring-invalid')
 if not keys or any(version<1 or len(key)!=32 for version,key in keys.items()): raise RuntimeError('totp-keyring-invalid')
 try: active=int(os.environ.get('NAS_TOTP_ACTIVE_KEY_VERSION',str(max(keys))))
 except ValueError: raise RuntimeError('totp-keyring-invalid')
 if active not in keys: raise RuntimeError('totp-active-key-unavailable')
 return keys,active
def protect_secret(secret, key_version=None):
 keys,active=_totp_keyring(); version=active if key_version is None else int(key_version)
 if version not in keys: raise RuntimeError('totp-key-unavailable')
 nonce=secrets.token_bytes(12); aad=b'myNAS-totp-v2\0'+version.to_bytes(4,'big')
 return b'\x02'+version.to_bytes(4,'big')+nonce+_aesgcm(keys[version]).encrypt(nonce,bytes(secret),aad)
class SecretTamperedError(ValueError): pass
def unprotect_secret(secret, key_version=None):
 blob=bytes(secret)
 if len(blob)<1+4+12+16 or blob[0]!=2: raise SecretTamperedError('totp-secret-invalid')
 version=int.from_bytes(blob[1:5],'big')
 if key_version is not None and version!=int(key_version): raise SecretTamperedError('totp-key-version-mismatch')
 keys,_=_totp_keyring()
 if version not in keys: raise RuntimeError('totp-key-unavailable')
 try: return _aesgcm(keys[version]).decrypt(blob[5:17],blob[17:],b'myNAS-totp-v2\0'+blob[1:5])
 except Exception as error: raise SecretTamperedError('totp-secret-invalid') from error
def _unprotect_legacy_totp(secret):
 blob=bytes(secret)
 if len(blob)<1+12+16 or blob[0]!=1: raise SecretTamperedError('totp-secret-invalid')
 try: return _legacy_totp_aead().decrypt(blob[1:13],blob[13:],b'myNAS-totp-v1')
 except Exception as error: raise SecretTamperedError('totp-secret-invalid') from error
def rewrap_totp_credentials(c):
 rows=c.execute('SELECT user_id,totp_secret,pending_totp_secret,totp_key_version,pending_totp_key_version FROM security_credentials WHERE totp_secret IS NOT NULL OR pending_totp_secret IS NOT NULL').fetchall()
 if not rows:return
 if not os.environ.get('NAS_TOTP_KEYRING'):
  if any((row['totp_secret'] is not None and row['totp_key_version'] is None) or (row['pending_totp_secret'] is not None and row['pending_totp_key_version'] is None) for row in rows): raise RuntimeError('totp-keyring-required-for-migration')
  return
 _,active=_totp_keyring()
 c.execute('BEGIN IMMEDIATE')
 try:
  for row in rows:
   updates={}
   for column,version_column in (('totp_secret','totp_key_version'),('pending_totp_secret','pending_totp_key_version')):
    blob=row[column]
    if blob is None: continue
    version=row[version_column]
    if version is None:
     plaintext=_unprotect_legacy_totp(blob)
    else:
     plaintext=unprotect_secret(blob,version)
    if version!=active:
     updates[column]=protect_secret(plaintext,active); updates[version_column]=active
   if updates:
    assignments=','.join(name+'=?' for name in updates)
    c.execute('UPDATE security_credentials SET '+assignments+' WHERE user_id=?',(*updates.values(),row['user_id']))
  c.commit()
 except Exception:
  c.rollback(); raise
def csv_cell(value):
 value=''.join(' ' if ord(char)<32 else char for char in str(value))
 if value.lstrip()[:1] in '=+-@': value="'"+value
 return '"'+value.replace('"','""')+'"'
def search_files(root,query,limit=100):
 query=query.casefold()[:128]; found=[]
 for p in root.rglob('*'):
  if len(found)>=limit: break
  if p.is_symlink() or not p.is_file() or p.name.startswith('.'): continue
  text=''
  if query not in p.name.casefold() and p.stat().st_size<=262144:
   try:
    with p.open('rb') as stream:
     text=stream.read(262144).decode('utf-8','ignore').casefold()
   except OSError: continue
  if query in p.name.casefold() or query in text: found.append(item(p,root))
 return found
def effective_capabilities():
 c=db()
 try: features={row['name']:bool(row['enabled']) for row in c.execute('SELECT name,enabled FROM feature_flags ORDER BY name')}
 finally: c.close()
 return {'v':1,'capabilities':{'media':bool(features.get('media')),'resumable_upload':bool(features.get('resumable_upload')),'notifications':True,'totp':True}}
def require_feature(name):
 if name not in {'backup','restore','media','smart_ingest','webdav','resumable_upload','dedupe'} or not feature_enabled(name): raise PermissionError('feature-disabled')
WORKER_FEATURES={'backup':'backup','media':'media','archive_dedup':'dedupe'}
def enqueue_worker(worker,payload,owner=None,connection=None,ident=None):
 feature=WORKER_FEATURES.get(worker)
 if not feature: raise PermissionError('worker-feature-unmapped')
 require_feature(feature)
 if not isinstance(payload,dict): raise ValueError('worker-payload-required')
 now=int(time.time()); ident=ident or secrets.token_urlsafe(24); c=connection or db()
 try:
  c.execute("INSERT INTO worker_jobs(id,worker,state,payload,owner,submitter_id,created,updated) VALUES(?,?,?,?,?,?,?,?)",(ident,worker,'queued',json.dumps(payload,sort_keys=True,separators=(',',':')),None,owner,now,now))
  if not connection: c.commit()
 finally:
  if not connection: c.close()
 return ident
def media_artifact_root(): return Path(os.environ.get('NAS_MEDIA_ARTIFACT_ROOT',str(ROOT/'.media-artifacts'))).resolve()
def canonical_media_artifact(owner, scope, derivative_id, suffix='.jpg'):
 if scope not in ('home','shared') or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',derivative_id) or suffix!='.jpg': raise ValueError('invalid-media-artifact')
 storage=ROOT.resolve(); artifact_root=media_artifact_root()
 if artifact_root!=storage/'.media-artifacts': raise ValueError('media-artifact-root-invalid')
 if scope=='shared': namespace=internal_dir(artifact_root,'shared')
 else: namespace=internal_dir(internal_dir(artifact_root,'homes'),owner['id'])
 return internal_dir(namespace,'derivatives')/(derivative_id+suffix)
def media_job_payload(owner, scope, root, path, derivative_id, preset):
 if preset not in ('thumbnail','preview') or scope not in ('home','shared') or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',derivative_id): raise ValueError('invalid-media-job')
 source=scoped_path(root,path)
 if source.suffix.lower() not in MEDIA_TYPES: raise ValueError('unsupported-media')
 artifact=canonical_media_artifact(owner,scope,derivative_id)
 return {'v':1,'submitter_id':owner['id'],'scope':scope,'source':rel(source,ROOT),'derivative_id':derivative_id,'artifact':rel(artifact,media_artifact_root()),'preset':preset}
def ingest_smart_observation(device, payload, source='smart-observer'):
 require_feature('smart_ingest')
 if source!='smart-observer' or not isinstance(device,str) or '/' in device or not device: raise PermissionError('smart-observer-source-required')
 allowed={item for item in os.environ.get('NAS_SMART_ALLOWLIST','').split(',') if item}
 if device not in allowed: raise PermissionError('smart-device-not-allowlisted')
 if not isinstance(payload,dict): raise ValueError('smart-payload-required')
 c=db()
 try:
  c.execute('INSERT INTO smart_observations(device,observed,payload,source) VALUES(?,?,?,?)',(device,int(time.time()),json.dumps(payload,sort_keys=True,separators=(',',':')),'smart-observer')); c.commit()
 finally: c.close()
def feature_enabled(name):
 c=db()
 try:
  row=c.execute('SELECT enabled FROM feature_flags WHERE name=?',(name,)).fetchone()
  return bool(row and row['enabled'])
 finally: c.close()
def internal_dir(root, name):
 p=root/name
 if p.exists() and (p.is_symlink() or not p.is_dir()): raise ValueError('internal-storage-invalid')
 p.mkdir(mode=0o770,exist_ok=True)
 if p.is_symlink(): raise ValueError('internal-storage-invalid')
 return p
MEDIA_MAX_BYTES=int(os.environ.get('NAS_MEDIA_MAX_BYTES',str(2*1024**3)))
DERIVATIVE_MAX_BYTES=int(os.environ.get('NAS_DERIVATIVE_MAX_BYTES',str(25*1024**2)))
MEDIA_TOOL=os.environ.get('NAS_MEDIA_TOOL','')
MEDIA_TYPES={'.jpg':'photo','.jpeg':'photo','.png':'photo','.webp':'photo','.mp4':'video','.mov':'video','.webm':'video'}
def media_kind(path):
 if path.is_symlink() or not path.is_file() or path.stat().st_size>MEDIA_MAX_BYTES: raise ValueError('invalid-media')
 suffix=path.suffix.lower()
 if suffix not in MEDIA_TYPES: raise ValueError('unsupported-media')
 with path.open('rb') as f:
  sample=f.read(4096); f.seek(-12 if path.stat().st_size>=12 else 0,os.SEEK_END); tail=f.read(12)
 if suffix in ('.jpg','.jpeg') and not (sample.startswith(b'\xff\xd8\xff') and tail[-2:]==b'\xff\xd9'): raise ValueError('invalid-media')
 if suffix=='.png' and not (sample.startswith(b'\x89PNG\r\n\x1a\n') and tail[-12:-8]==b'IEND'): raise ValueError('invalid-media')
 if suffix in ('.mp4','.mov') and (len(sample)<12 or sample[4:8]!=b'ftyp'): raise ValueError('invalid-media')
 if suffix=='.webm' and not sample.startswith(b'\x1aE\xdf\xa3'): raise ValueError('invalid-media')
 if suffix in ('.jpg','.jpeg','.png','.webp') and (b'PK\x03\x04' in sample or b'<html' in sample.lower()): raise ValueError('polyglot-media')
 return MEDIA_TYPES[suffix]
def enqueue_media_index_tx(c, upload_id, owner_id, scope, path, now=None):
 if Path(path).suffix.lower() not in MEDIA_TYPES:return
 enabled=c.execute("SELECT enabled FROM feature_flags WHERE name='media'").fetchone()
 if not enabled or not enabled['enabled']:return
 now=int(time.time()) if now is None else now
 c.execute("INSERT INTO media_index_outbox(upload_id,owner_id,scope,path,state,attempts,retry_at,created,updated) VALUES(?,?,?,?,'queued',0,0,?,?) ON CONFLICT(upload_id) DO NOTHING",(upload_id,owner_id,scope,path,now,now))
def process_media_index_outbox(now=None, limit=32):
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute("UPDATE media_index_outbox SET state='queued',retry_at=? WHERE state='running' AND updated<=?",(now,now-60)); c.commit()
  rows=c.execute("SELECT * FROM media_index_outbox WHERE state='queued' AND retry_at<=? ORDER BY created,upload_id LIMIT ?",(now,limit)).fetchall()
 finally:c.close()
 processed=0
 for row in rows:
  c=db()
  try:
   claimed=c.execute("UPDATE media_index_outbox SET state='running',attempts=attempts+1,updated=? WHERE upload_id=? AND state='queued' AND retry_at<=?",(now,row['upload_id'],now)).rowcount; c.commit()
  finally:c.close()
  if not claimed:continue
  try:
   c=db()
   try:owner=c.execute('SELECT * FROM users WHERE id=?',(row['owner_id'],)).fetchone()
   finally:c.close()
   if not owner:raise FileNotFoundError('media-index-owner-missing')
   root=shared_root() if row['scope']=='shared' else home_root(owner['id'] if row['scope']=='home' else row['scope'][5:])
   index_media(owner,row['scope'],root,scoped_path(root,row['path']))
  except Exception as error:
   c=db()
   try:
    delay=min(3600,30*(2**min(int(row['attempts']),7)))
    c.execute("UPDATE media_index_outbox SET state='queued',retry_at=?,last_error=?,updated=? WHERE upload_id=? AND state='running'",(now+delay,str(error)[:512],now,row['upload_id'])); c.commit()
   finally:c.close()
  else:
   c=db()
   try:c.execute("DELETE FROM media_index_outbox WHERE upload_id=? AND state='running'",(row['upload_id'],)); c.commit()
   finally:c.close()
  processed+=1
 return processed
def index_media(owner,scope,root,source):
 require_feature('media')
 kind=media_kind(source); path=rel(source,root); now=int(time.time()); ident=hashlib.sha256((owner['id']+'\0'+scope+'\0'+path).encode()).hexdigest(); c=db()
 try:
  c.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET kind=excluded.kind,size=excluded.size,modified=excluded.modified",(ident,owner['id'],scope,path,kind,source.stat().st_size,int(source.stat().st_mtime),now)); c.commit()
 finally: c.close()
 return ident,kind
def queue_derivative(owner, scope, root, path, preset):
 media_kind(scoped_path(root,path))
 source=scoped_path(root,path); stamp=source.stat(); derivative_id=hmac.new(SECRET,(owner['id']+'\0'+scope+'\0'+path+'\0'+preset+'\0'+str(stamp.st_size)+'\0'+str(stamp.st_mtime_ns)).encode(),hashlib.sha256).hexdigest(); payload=media_job_payload(owner,scope,root,path,derivative_id,preset); c=db()
 try:
  existing=c.execute("SELECT payload FROM worker_jobs WHERE id=? AND worker='media' AND submitter_id=?",(derivative_id,owner['id'])).fetchone()
  if existing and existing['payload']!=json.dumps(payload,sort_keys=True,separators=(',',':')): raise ValueError('media-delivery-conflict')
  if not existing: enqueue_worker('media',payload,owner['id'],c,derivative_id)
  c.commit()
 finally: c.close()
 return derivative_id
def resumable_create(owner,scope,root,path,name,total,key=''):
 require_feature('resumable_upload')
 valid_name(name)
 if not isinstance(total,int) or total<0 or total>MAX_UPLOAD or (key and (not isinstance(key,str) or len(key)>128)): raise ValueError('invalid-upload')
 c=db()
 try:
  if key:
   old=c.execute('SELECT * FROM upload_sessions WHERE owner_id=? AND idempotency_key=?',(owner['id'],key)).fetchone()
   if old:
    if (old['scope'],old['path'],old['name'],old['total_bytes'])!=(scope,path,name,total): raise ValueError('idempotency-conflict')
    return old['id'],old['expires']
 finally: c.close()
 quota_owner_id=(quota_owner(owner,scope) or owner)['id']; rid=check_quota({'id':quota_owner_id},root,total); ident=secrets.token_urlsafe(24); now=int(time.time()); expires=now+min(SESSION_TTL,86400)
 try:
  c=db()
  try:
   c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id) VALUES(?,?,?,?,?,?,0,'created',?,?,?,?,?,?)",(ident,owner['id'],scope,path,name,total,expires,now,now,rid,key or None,quota_owner_id))
   c.execute('UPDATE quota_reservations SET expires=? WHERE id=?',(expires,rid))
   c.commit()
  finally:
   c.close()
 except:
  release_quota(rid)
  raise
 return ident,expires
def capture_version(user, scope, root, source):
 if not source.is_file() or source.is_symlink(): raise ValueError('version-file-required')
 reservation=check_quota(user,root,source.stat().st_size)
 try:
  vid=secrets.token_urlsafe(24); storage=internal_dir(root,'.versions')/vid
  copy_noreplace(source,storage)
  c=db(); c.execute('INSERT INTO versions(id,path,storage,size,created,owner_id,scope,original_name) VALUES(?,?,?,?,?,?,?,?)',(vid,rel(source,root),rel(storage,root),source.stat().st_size,int(time.time()),user['id'],scope,source.name)); c.execute('INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)',(user['id'],'version.capture',rel(source,root),'',int(time.time()))); c.commit(); c.close()
  return vid
 finally: release_quota(reservation)
def move_to_trash(user, scope, root, source):
 if source.is_symlink(): raise ValueError('symlink-mutation-forbidden')
 original=rel(source,root); tid=secrets.token_urlsafe(24); storage=internal_dir(root,'.trash')/tid
 rename_noreplace(source,storage)
 c=db(); c.execute('BEGIN IMMEDIATE')
 try:
  c.execute('INSERT INTO trash VALUES(?,?,?,?,?,?,?)',(tid,user['id'],scope,original,rel(storage,root),growth_size(storage),int(time.time())))
  c.execute("INSERT INTO trash_file_metadata SELECT ?,path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(tid,user['id'],scope,original,original+'/%'))
  c.execute("INSERT INTO trash_media_assets SELECT ?,id,path,kind,size,modified,created FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(tid,user['id'],scope,original,original+'/%'))
  metadata_delete_tx(c,user,scope,original)
  c.execute("DELETE FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,original,original+'/%'))
  audit_tx(c,user['id'],'trash.move',original,{'trash_id':tid}); c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
 return tid
def owned_row(table, ident, user, scope):
 c=db(); row=c.execute(f'SELECT * FROM {table} WHERE id=? AND owner_id=? AND scope=?',(ident,user['id'],scope)).fetchone(); c.close()
 if not row: raise FileNotFoundError('not-found')
 return row
def restore_noreplace(root, storage, destination):
 if destination.exists(): raise FileExistsError(destination)
 rename_noreplace(storage,destination)
def restore_from_trash(user, scope, root, row):
 storage=scoped_path(root,row['storage']); destination=scoped_path(root,row['path'])
 restore_noreplace(root,storage,destination)
 c=db(); c.execute('BEGIN IMMEDIATE')
 try:
  c.execute("DELETE FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,row['path'],row['path']+'/%'))
  c.execute("DELETE FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,row['path'],row['path']+'/%'))
  c.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) SELECT ?,?,path,tags,favorite,accessed FROM trash_file_metadata WHERE trash_id=?",(user['id'],scope,row['id']))
  c.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created) SELECT id,?,?,path,kind,size,modified,created FROM trash_media_assets WHERE trash_id=?",(user['id'],scope,row['id']))
  audit_tx(c,user['id'],'trash.restore',row['path'],{'trash_id':row['id']})
  c.execute('DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?',(row['id'],user['id'],scope)); c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
def prune_failed(now):
 for key,attempts in list(FAILED.items()):
  fresh=[attempt for attempt in attempts if attempt>now-RATE_WINDOW]
  if fresh: FAILED[key]=fresh
  else: del FAILED[key]
def login_rate_limited(key, now):
 with FAILED_LOCK:
  prune_failed(now)
  return len(FAILED.get(key,()))>=RATE_LIMIT or (key not in FAILED and len(FAILED)>=FAILED_MAX_KEYS)
def record_failed_login(key, now):
 with FAILED_LOCK:
  prune_failed(now)
  if key not in FAILED and len(FAILED)>=FAILED_MAX_KEYS:return False
  FAILED.setdefault(key,[]).append(now)
  return True
def share_rate_limited(key, now):
 with SHARE_FAILED_LOCK:
  for k,attempts in list(SHARE_FAILED.items()):
   fresh=[attempt for attempt in attempts if attempt>now-RATE_WINDOW]
   if fresh: SHARE_FAILED[k]=fresh
   else: del SHARE_FAILED[k]
  return len(SHARE_FAILED.get(key,()))>=SHARE_RATE_LIMIT or (key not in SHARE_FAILED and len(SHARE_FAILED)>=SHARE_FAILED_MAX_KEYS)
def record_failed_share(key, now):
 with SHARE_FAILED_LOCK:
  if key not in SHARE_FAILED and len(SHARE_FAILED)>=SHARE_FAILED_MAX_KEYS: return False
  SHARE_FAILED.setdefault(key,[]).append(now)
  return True
def finish_share_transfer(transfer_id, succeeded, byte_count=0, lease_token=None, lease_fence=None):
 c=db()
 try:
  now=int(time.time()); c.execute('BEGIN IMMEDIATE')
  transfer=c.execute("SELECT share_id,state FROM share_transfers WHERE id=? AND lease_token=? AND lease_fence=? AND lease_expires>?",(transfer_id,lease_token,lease_fence,now)).fetchone()
  if not transfer or transfer['state']!='started': c.rollback(); return False
  if succeeded:
   changed=c.execute("UPDATE share_transfers SET state='completed',completed=?,bytes=?,lease_token=NULL,lease_expires=0 WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",(now,byte_count,transfer_id,lease_token,lease_fence,now)).rowcount
  else:
   changed=c.execute("UPDATE share_transfers SET state='failed',completed=?,lease_token=NULL,lease_expires=0 WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",(now,transfer_id,lease_token,lease_fence,now)).rowcount
   if changed: c.execute('UPDATE shares SET download_count=MAX(0,download_count-1) WHERE id=?',(transfer['share_id'],))
  c.commit(); return bool(changed)
 finally: c.close()
def heartbeat_share_transfer(transfer_id, lease_token, lease_fence, now=None, ttl=60):
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  live=c.execute("UPDATE share_transfers SET lease_expires=? WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",(now+ttl,transfer_id,lease_token,lease_fence,now)).rowcount
  c.commit(); return bool(live)
 finally: c.close()
def start_share_transfer_watchdog(transfer_id, lease_token, lease_fence, ttl=60):
 stop=__import__('threading').Event(); lost=__import__('threading').Event()
 def watch():
  while not stop.wait(max(1,ttl/3)):
   try:
    if not heartbeat_share_transfer(transfer_id,lease_token,lease_fence,ttl=ttl):
     lost.set(); return
   except Exception:
    lost.set(); return
 thread=__import__('threading').Thread(target=watch,name='share-transfer-heartbeat',daemon=True); thread.start()
 return stop,lost,thread
def authorize_share(capability, password, consume=False, remote=''):
 """Atomically validate a secret capability and reserve one GET transfer."""
 now=int(time.time()); key=(remote,capability)
 if share_rate_limited(key,now): return None,'throttled'
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT * FROM shares WHERE id=?',(capability,)).fetchone()
  if not row or row['revoked'] or (row['expires'] and row['expires']<=now): c.rollback(); return None,'missing'
  verifier=row['password_verifier']
  if verifier and not verify_password(password,verifier):
   c.rollback(); record_failed_share(key,now); return None,'missing'
  if verifier:
   with SHARE_FAILED_LOCK: SHARE_FAILED.pop(key,None)
  result=dict(row)
  if consume:
   changed=c.execute('UPDATE shares SET download_count=download_count+1 WHERE id=? AND revoked=0 AND (expires=0 OR expires>?) AND (max_downloads=0 OR download_count<max_downloads)',(capability,now)).rowcount
   if not changed: c.rollback(); return None,'missing'
   token=secrets.token_urlsafe(24)
   result['transfer_id']=c.execute("INSERT INTO share_transfers(share_id,owner_id,started,completed,bytes,state,lease_token,lease_expires,lease_fence) VALUES(?,?,?,?,?,?,?,?,1)",(capability,row['owner_id'],now,None,0,'started',token,now+60)).lastrowid
   result['transfer_token']=token; result['transfer_fence']=1
  c.commit(); return result,None
 finally: c.close()
def make_session(user, restricted=False):
 sid=secrets.token_urlsafe(32); csrf=secrets.token_urlsafe(24); exp=int(time.time())+SESSION_TTL; c=db(); c.execute('INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created) VALUES(?,?,?,?,?,?,?,?)',(sid,user['id'],csrf,exp,user['session_epoch'],0,int(restricted),int(time.time()))); c.commit(); c.close(); return sid,csrf

class Handler(BaseHTTPRequestHandler):
 server_version='myNAS/2.1'
 def json(self,data,status=200,headers=None,v2=False):
  if v2: data={'request_id':secrets.token_hex(8),**data}
  b=json.dumps(data,ensure_ascii=False).encode(); self.send_response(status); self.send_header('Content-Type','application/json; charset=utf-8'); self.send_header('Content-Length',str(len(b))); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization')
  for k,v in (headers or {}).items(): self.send_header(k,v)
  self.end_headers(); self.wfile.write(b)
 def error2(self,code,status,message=None,details=None):
  e={'code':code,'message':message or code};
  if details is not None:e['details']=details
  self.json({'error':e},status,v2=True)
 def security(self): self.send_header('X-Content-Type-Options','nosniff'); self.send_header('X-Frame-Options','DENY'); self.send_header('Referrer-Policy','no-referrer'); self.send_header('Content-Security-Policy',"default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'self'; script-src 'self'; object-src 'self'; base-uri 'none'; frame-ancestors 'none'")
 def body(self,limit=1048576):
  n=int(self.headers.get('Content-Length','0'))
  if n<0 or n>limit: raise ValueError('요청 크기가 올바르지 않습니다')
  return json.loads(self.rfile.read(n) or b'{}')
 def cookies(self): c=http.cookies.SimpleCookie(); c.load(self.headers.get('Cookie','')); return c
 def user(self, csrf=False, v2=False, files=False):
  sid=self.cookies().get('nas_session'); c=db(); row=c.execute('SELECT u.*,s.csrf,s.expires,s.epoch,s.revoked,s.restricted,s.id sid FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=?',(sid.value if sid else '',)).fetchone(); c.close()
  if not row or row['revoked'] or row['expires']<time.time() or row['epoch']!=row['session_epoch'] or row['state'] in ('disabled','retired'):
   (self.error2('authentication-required',401) if v2 else self.json({'error':'인증이 필요합니다'},401)); return None
  if csrf and not hmac.compare_digest(row['csrf'],self.headers.get('X-CSRF-Token','')):
   (self.error2('csrf-invalid',403) if v2 else self.json({'error':'보안 토큰이 올바르지 않습니다'},403)); return None
  if files and (row['restricted'] or row['must_change_password'] or row['state']=='password_change_required'):
   (self.error2('password-change-required',403) if v2 else self.json({'error':'권한이 없습니다'},403)); return None
  return row
 def auth(self,csrf=False): return bool(self.user(csrf))
 def serve_file(self,p,download=False,transfer_id=None):
  transfer_token=None if transfer_id is None else transfer_id.get('transfer_token')
  transfer_fence=None if transfer_id is None else transfer_id.get('transfer_fence')
  transfer_id=None if transfer_id is None else transfer_id['transfer_id']
  fd=None; watchdog=None
  try:
   if isinstance(p,tuple):
    root,relative=p; fd=open_descriptor_relative(root,relative); p=Path(relative)
   else: fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW)
   s=os.fstat(fd)
   if not stat.S_ISREG(s.st_mode): raise OSError(errno.EINVAL,'not-regular-file')
   if transfer_id is not None and not heartbeat_share_transfer(transfer_id,transfer_token,transfer_fence): raise OSError(errno.ESTALE,'share-transfer-expired')
   if transfer_id is not None: watchdog=start_share_transfer_watchdog(transfer_id,transfer_token,transfer_fence)
   start=0; end=s.st_size-1; status=200; raw=self.headers.get('Range','')
   if raw:
    match=re.fullmatch(r'bytes=(\d*)-(\d*)',raw)
    if not match: raise ValueError('invalid-range')
    left,right=match.groups()
    if left: start=int(left); end=int(right) if right else end
    elif right: start=max(0,s.st_size-int(right))
    else: raise ValueError('invalid-range')
    if start>end or start>=s.st_size: raise ValueError('invalid-range')
    end=min(end,s.st_size-1); status=206
   byte_count=max(0,end-start+1)
   self.send_response(status); self.send_header('Content-Type',mimetypes.guess_type(p.name)[0] or 'application/octet-stream'); self.send_header('Content-Length',str(byte_count)); self.send_header('Accept-Ranges','bytes')
   if status==206:self.send_header('Content-Range',f'bytes {start}-{end}/{s.st_size}')
   self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization')
   disposition='attachment' if download else 'inline'
   self.send_header('Content-Disposition',disposition+"; filename*=UTF-8''"+urllib.parse.quote(p.name))
   self.end_headers()
   if self.command!='HEAD':
    offset=start; left=byte_count
    while left:
     chunk=os.pread(fd,min(left,256*1024),offset)
     if not chunk: raise OSError('download-short-read')
     if transfer_id is not None and not heartbeat_share_transfer(transfer_id,transfer_token,transfer_fence): raise OSError('share-transfer-expired')
     if watchdog is not None and watchdog[1].is_set(): raise OSError('share-transfer-expired')
     self.wfile.write(chunk); offset+=len(chunk); left-=len(chunk)
   if transfer_id is not None: finish_share_transfer(transfer_id,True,byte_count,transfer_token,transfer_fence)
  except ValueError:
   if transfer_id is not None: finish_share_transfer(transfer_id,False,lease_token=transfer_token,lease_fence=transfer_fence)
   self.send_error(416)
  except OSError:
   if transfer_id is not None: finish_share_transfer(transfer_id,False,lease_token=transfer_token,lease_fence=transfer_fence)
   if fd is None: self.send_error(404)
   else: raise
  finally:
   if watchdog is not None:
    watchdog[0].set(); watchdog[2].join()
   if fd is not None: os.close(fd)
 def v1root(self): return shared_root()
 def do_GET(self):
  u=urllib.parse.urlsplit(self.path); q=urllib.parse.parse_qs(u.query)
  try:
   if u.path in ('/','/assets/app.css','/assets/app.js','/assets/manifest.json','/assets/sw.js'):
    static={'/':'index.html','/assets/app.css':'app.css','/assets/app.js':'app.js','/assets/manifest.json':'manifest.json','/assets/sw.js':'sw.js'}
    p=safe_path(static[u.path],STATIC)
    if u.path=='/assets/sw.js':
     self.send_response(200); self.send_header('Content-Type','application/javascript; charset=utf-8'); self.send_header('Content-Length',str(p.stat().st_size)); self.send_header('Service-Worker-Allowed','/'); self.security(); self.end_headers()
     if self.command!='HEAD': self.wfile.write(p.read_bytes())
     return
    return self.serve_file(p)
   if u.path=='/api/health': return self.json({'status':'ok','version':'2.1'})
   if u.path.startswith('/s/'):
    capability=u.path[3:]
    if not capability: return self.json({'error':'공유 링크가 만료되었거나 없습니다'},404)
    r,error=authorize_share(capability,self.headers.get('X-Share-Password',''),self.command!='HEAD',self.client_address[0])
    if not r: return self.json({'error':'공유 링크가 만료되었거나 없습니다'},429 if error=='throttled' else 404)
    if r['upload_only']:
     if self.command!='HEAD': finish_share_transfer(r['transfer_id'],False,lease_token=r['transfer_token'],lease_fence=r['transfer_fence'])
     return self.json({'error':'공유 링크가 만료되었거나 없습니다'},404)
    share_root=shared_root() if r['scope']=='shared' else canonical_home(r['owner_id'] if r['scope']=='home' else r['scope'][5:])
    target=scoped_path(share_root,r['path'])
    if not target.is_file() or target.is_symlink():
     if self.command!='HEAD': finish_share_transfer(r['transfer_id'],False,lease_token=r['transfer_token'],lease_fence=r['transfer_fence'])
     return self.json({'error':'공유 링크가 만료되었거나 없습니다'},404)
    return self.serve_file(target,True,r if self.command!='HEAD' else None)
   if u.path=='/api/v2/me':
    x=self.user(v2=True); return self.json({'user':{'id':x['id'],'username':x['username'],'role':x['role'],'state':x['state'],'must_change_password':bool(x['must_change_password']),'quota_bytes':x['quota_bytes'],'usage_bytes':usage(home_root(x['id']))},'csrf':x['csrf'],'resources':['home','shared'],'capabilities':effective_capabilities()},v2=True) if x else None
   if u.path in ('/api/v2/files/list','/api/v2/files/download','/api/v2/files/preview','/api/v2/storage','/api/v2/info','/api/v2/version'):
    x=self.user(v2=True,files=True)
    if not x:return
    root=principal_root(x,q.get('scope',['home'])[0])
    if u.path.endswith('/list'):
     p=scoped_path(root,q.get('path',[''])[0]); return self.json({'path':rel(p,root),'items':sorted([item(a,root) for a in p.iterdir() if not a.name.startswith('.')],key=lambda a:(not a['directory'],a['name'].casefold()))},v2=True)
    if u.path.endswith(('/download','/preview')):
     path=q.get('path',[''])[0]; touch_metadata(x,q.get('scope',['home'])[0],path)
     return self.serve_file(scoped_path(root,path),u.path.endswith('/download'))
    if u.path.endswith('/storage'):
     s=shutil.disk_usage(root); return self.json({'total':s.total,'used':s.used,'free':s.free,'policy':'global-unmetered' if root.resolve()==shared_root().resolve() else 'per-user-quota'},v2=True)
    return self.json({'version':'2.1','scope':q.get('scope',['home'])[0]},v2=True)
   if re.fullmatch(r'/api/v2/uploads/resumable/[A-Za-z0-9_-]{20,128}',u.path):
    x=self.user(v2=True,files=True)
    if not x:return
    c=db()
    try: row=c.execute('SELECT id,received_bytes,total_bytes,state,expires FROM upload_sessions WHERE id=? AND owner_id=?',(u.path.rsplit('/',1)[-1],x['id'])).fetchone()
    finally: c.close()
    if not row:return self.error2('upload-session-not-found',404)
    return self.json({'v':1,'id':row['id'],'received_bytes':row['received_bytes'],'total_bytes':row['total_bytes'],'state':row['state'],'expires':row['expires']},v2=True)
   if u.path=='/api/v2/media/gallery':
    try: require_feature('media')
    except PermissionError: return self.error2('feature-disabled',403)
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]; principal_root(x,scope); limit=min(100,max(1,int(q.get('limit',['50'])[0]))); cursor=q.get('cursor',[''])[0]; c=db()
    try:
     if cursor:
      pivot=c.execute('SELECT created,id FROM media_assets WHERE id=? AND owner_id=? AND scope=?',(cursor,x['id'],scope)).fetchone()
      if not pivot:return self.error2('invalid-cursor',400)
      rows=c.execute('SELECT id,path,kind,size,modified,created FROM media_assets WHERE owner_id=? AND scope=? AND (created<? OR (created=? AND id<?)) ORDER BY created DESC,id DESC LIMIT ?',(x['id'],scope,pivot['created'],pivot['created'],pivot['id'],limit+1)).fetchall()
     else: rows=c.execute('SELECT id,path,kind,size,modified,created FROM media_assets WHERE owner_id=? AND scope=? ORDER BY created DESC,id DESC LIMIT ?',(x['id'],scope,limit+1)).fetchall()
    finally: c.close()
    more=len(rows)>limit; rows=rows[:limit]; return self.json({'v':1,'items':[{**dict(r),'url':'/api/v2/media/assets/'+r['id']} for r in rows],'next_cursor':rows[-1]['id'] if more and rows else None},v2=True)
   if re.fullmatch(r'/api/v2/media/assets/[a-f0-9]{64}',u.path):
    try: require_feature('media')
    except PermissionError: return self.error2('feature-disabled',403)
    x=self.user(v2=True,files=True)
    if not x:return
    c=db()
    try: asset=c.execute('SELECT scope,path FROM media_assets WHERE id=? AND owner_id=?',(u.path.rsplit('/',1)[-1],x['id'])).fetchone()
    finally: c.close()
    if not asset:return self.error2('not-found',404)
    return self.serve_file(scoped_path(principal_root(x,asset['scope']),asset['path']))
   if re.fullmatch(r'/api/v2/media/derivatives/[A-Za-z0-9_-]{20,128}(?:/artifact)?',u.path):
    try: require_feature('media')
    except PermissionError: return self.error2('feature-disabled',403)
    x=self.user(v2=True,files=True)
    if not x:return
    artifact_request=u.path.endswith('/artifact'); ident=u.path.split('/')[-2] if artifact_request else u.path.rsplit('/',1)[-1]; c=db()
    try: row=c.execute("SELECT state,payload,result FROM worker_jobs WHERE id=? AND worker='media' AND submitter_id=?",(ident,x['id'])).fetchone()
    finally: c.close()
    if not row:return self.error2('not-found',404)
    try: payload=json.loads(row['payload'])
    except (TypeError,json.JSONDecodeError): return self.error2('media-result-unavailable',503)
    if set(payload)!={'v','submitter_id','scope','source','derivative_id','artifact','preset'} or payload.get('v')!=1 or payload.get('submitter_id')!=x['id'] or payload.get('derivative_id')!=ident: return self.error2('media-result-unavailable',503)
    try:
     source=scoped_path(ROOT,payload['source']); scope_root=principal_root(x,payload['scope'])
     if source!=scope_root and scope_root not in source.parents: raise ValueError('media-source-outside-scope')
     artifact=canonical_media_artifact(x,payload['scope'],ident)
     if rel(artifact,media_artifact_root())!=payload['artifact']: raise ValueError('media-artifact-not-canonical')
    except (KeyError,TypeError,ValueError,FileNotFoundError):
     return self.error2('media-result-unavailable',503)
    if row['state']=='succeeded':
     result=json.loads(row['result'] or '{}')
     if result!={'state':'succeeded','derivative_id':ident}: return self.error2('media-result-unavailable',503)
     artifact=canonical_media_artifact(x,payload['scope'],ident)
     if artifact_request:
      if not artifact.is_file() or artifact.is_symlink(): return self.error2('media-result-unavailable',503)
      return self.serve_file((media_artifact_root(),payload['artifact']))
     return self.json({'v':1,'state':'succeeded','derivative_id':ident,'artifact_url':'/api/v2/media/derivatives/'+ident+'/artifact'},v2=True)
    if artifact_request:return self.error2('media-not-ready',409)
    if row['state']=='failed':
     result=json.loads(row['result'] or '{}')
     if result=={'state':'failed','error':'media-derivative-failed'}: return self.json({'v':1,'state':'failed','error':result['error']},v2=True)
     return self.error2('media-result-unavailable',503)
    return self.json({'v':1,'state':row['state'],'derivative_id':ident},v2=True)
   if u.path=='/api/v2/security/status':
    x=self.user(v2=True)
    if not x:return
    c=db(); row=c.execute('SELECT totp_secret,pending_totp_secret FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone(); c.close(); return self.json({'totp_enabled':bool(row and row['totp_secret']),'totp_pending':bool(row and row['pending_totp_secret'])},v2=True)
   if u.path=='/api/v2/notifications/config':
    x=self.user(v2=True)
    if not x:return
    c=db()
    try: row=c.execute("SELECT enabled,destination_env FROM notification_config WHERE user_id=?",(x['id'],)).fetchone()
    finally: c.close()
    return self.json(notification_provider_dto(row['enabled'],row['destination_env']) if row else notification_provider_dto(),v2=True)
   if u.path in ('/api/v2/sessions','/api/v2/devices'):
    x=self.user(v2=True)
    if not x:return
    c=db(); table='sessions' if u.path.endswith('sessions') else 'devices'; rows=c.execute(f'SELECT id,created,expires,revoked,device_id FROM sessions WHERE user_id=?' if table=='sessions' else 'SELECT id,label,created,last_seen,revoked FROM devices WHERE user_id=?',(x['id'],)).fetchall(); c.close(); return self.json({table:[dict(r) for r in rows]},v2=True)
   if u.path in ('/api/v2/search','/api/v2/recent','/api/v2/tags','/api/v2/dashboard'):
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]; root=principal_root(x,scope); limit=min(100,max(1,int(q.get('limit',['100'])[0]))); c=db()
    if u.path=='/api/v2/tags':
     rows=c.execute('SELECT tags FROM file_metadata WHERE owner_id=? AND scope=?',(x['id'],scope)).fetchall(); c.close(); return self.json({'tags':sorted({tag for row in rows for tag in json.loads(row['tags'])})},v2=True)
    if u.path=='/api/v2/recent':
     rows=c.execute('SELECT path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=? ORDER BY accessed DESC LIMIT ?',(x['id'],scope,limit)).fetchall(); c.close(); results=[{**item(scoped_path(root,row['path']),root),'scope':scope,'tags':json.loads(row['tags']),'favorite':bool(row['favorite']),'accessed':row['accessed']} for row in rows if scoped_path(root,row['path']).is_file()]; return self.json({'items':results},v2=True)
    if u.path=='/api/v2/dashboard':
     rows=c.execute('SELECT path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=? AND accessed>0 ORDER BY accessed DESC LIMIT 10',(x['id'],scope)).fetchall(); c.close(); s=shutil.disk_usage(root)
     recent=[{**item(scoped_path(root,row['path']),root),'scope':scope,'tags':json.loads(row['tags']),'favorite':bool(row['favorite']),'accessed':row['accessed']} for row in rows if scoped_path(root,row['path']).is_file()]
     return self.json({'storage':{'total':s.total,'used':s.used,'free':s.free},'recent':recent,'scope':scope},v2=True)
    query=q.get('q',[''])[0]; tag=q.get('tag',[''])[0]; favorite=q.get('favorite',['false'])[0].lower() in ('1','true','yes'); metadata={row['path']:row for row in c.execute('SELECT path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=?',(x['id'],scope)).fetchall()}; c.close(); results=[]
    for result in search_files(root,query,limit):
     meta=metadata.get(result['path']); tags=json.loads(meta['tags']) if meta else []
     if (tag and tag not in tags) or (favorite and not meta) or (favorite and not meta['favorite']): continue
     results.append({**result,'scope':scope,'tags':tags,'favorite':bool(meta and meta['favorite']),'accessed':meta['accessed'] if meta else result['modified']})
    return self.json({'items':results},v2=True)
   if u.path in ('/api/v2/admin/system','/api/v2/admin/usage','/api/v2/audit','/api/v2/audit.csv'):
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    c=db()
    if u.path.endswith('/system'): data={'storage':dict(total=shutil.disk_usage(ROOT).total,used=shutil.disk_usage(ROOT).used,free=shutil.disk_usage(ROOT).free),'users':c.execute('SELECT count(*) FROM users').fetchone()[0]}
    elif u.path.endswith('/usage'): data={'usage':[dict(r) for r in c.execute('SELECT u.username,u.quota_bytes,COALESCE(uu.bytes,0) bytes FROM users u LEFT JOIN user_usage uu ON uu.user_id=u.id').fetchall()]}
    else:
     rows=[dict(r) for r in c.execute('SELECT id,actor_id,action,path,detail,created FROM audit_log ORDER BY id DESC LIMIT ?', (min(500,max(1,int(q.get('limit',['100'])[0]))),)).fetchall()]
     c.close()
     if u.path.endswith('.csv'):
      out=io.StringIO(); out.write('id,actor_id,action,path,detail,created\r\n')
      for r in rows: out.write(','.join(csv_cell(r[k]) for k in ('id','actor_id','action','path','detail','created'))+'\r\n')
      b=out.getvalue().encode(); self.send_response(200); self.send_header('Content-Type','text/csv; charset=utf-8'); self.send_header('Content-Disposition','attachment; filename="audit.csv"'); self.send_header('Content-Length',str(len(b))); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers(); self.wfile.write(b); return
     return self.json({'events':rows},v2=True)
    c.close(); return self.json(data,v2=True)
   if u.path.startswith('/api/v2/admin/users'):
    x=self.user(v2=True); 
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    c=db(); rows=c.execute('SELECT id,username,role,quota_bytes,state,must_change_password,session_epoch FROM users ORDER BY username').fetchall(); c.close(); return self.json({'users':[dict(r) for r in rows]},v2=True)
   if u.path in ('/api/v2/versions','/api/v2/trash','/api/v2/shares','/api/versions','/api/trash','/api/shares'):
    v2=u.path.startswith('/api/v2/'); x=self.user(v2=v2,files=True)
    if not x:return
    scope=q.get('scope',['home' if v2 else 'shared'])[0]
    if not v2: scope='shared'
    principal_root(x,scope)
    c=db()
    if u.path.endswith('versions'):
     rows=c.execute('SELECT id,path,size,created FROM versions WHERE owner_id=? AND scope=? ORDER BY created DESC',(x['id'],scope)).fetchall()
    elif u.path.endswith('trash'):
     rows=c.execute('SELECT id,path,size,created FROM trash WHERE owner_id=? AND scope=? ORDER BY created DESC',(x['id'],scope)).fetchall()
    else:
     rows=c.execute('SELECT id,path,expires,created,revoked,max_downloads,download_count,upload_only FROM shares WHERE owner_id=? AND scope=? ORDER BY created DESC',(x['id'],scope)).fetchall()
    c.close(); return self.json({u.path.rsplit('/',1)[-1]:[dict(row) for row in rows]},v2=v2)
   if u.path=='/api/session':
    x=self.user(); return self.json({'csrf':x['csrf'],'user':x['username']}) if x else None
   x=self.user(files=True)
   if not x:return
   root=self.v1root()
   if u.path=='/api/list':
    p=scoped_path(root,q.get('path',[''])[0]); return self.json({'path':rel(p,root),'items':sorted([item(a,root) for a in p.iterdir() if not a.name.startswith('.')],key=lambda a:(not a['directory'],a['name'].casefold()))})
   if u.path in ('/api/download','/api/preview'): return self.serve_file(scoped_path(root,q.get('path',[''])[0]),u.path.endswith('download'))
   if u.path=='/api/storage': s=shutil.disk_usage(root); return self.json({'total':s.total,'used':s.used,'free':s.free})
   return self.json({'error':'찾을 수 없습니다'},404)
  except (ValueError,FileNotFoundError,NotADirectoryError,PermissionError) as e:self.json({'error':str(e) or '찾을 수 없습니다'},400)
 def do_HEAD(self): return self.do_GET()
 def login(self,d,v2=False):
  username=str(d.get('username','')).strip(); ip=self.client_address[0]; key=(ip,username.casefold()); now=time.time()
  if login_rate_limited(key,now):return self.error2('login-throttled',429) if v2 else self.json({'error':'로그인 시도가 너무 많습니다'},429)
  c=db(); user=c.execute('SELECT * FROM users WHERE username=? COLLATE NOCASE',(username,)).fetchone(); c.close()
  setup=user and user['username'].casefold()=='admin' and (user['state']=='password_change_required' or user['must_change_password'])
  capability=self.headers.get('X-NAS-Bootstrap-Token','') or str(d.get('bootstrap_token',''))
  if setup and not capability:
   return self.error2('bootstrap-token-required',401) if v2 else self.json({'error':'Bootstrap token이 필요합니다'},401)
  if setup and not (BOOTSTRAP_TOKEN and hmac.compare_digest(capability,BOOTSTRAP_TOKEN)): user=None
  if not user or not verify_password(str(d.get('password','')),user['password_verifier']) or user['state'] in ('disabled','retired'):
   if not record_failed_login(key,now): return self.error2('login-throttled',429) if v2 else self.json({'error':'로그인 시도가 너무 많습니다'},429)
   return self.error2('invalid-credentials',401) if v2 else self.json({'error':'아이디 또는 비밀번호가 올바르지 않습니다'},401)
  with FAILED_LOCK: FAILED.pop(key,None)
  c=db(); credential=c.execute('SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?',(user['id'],)).fetchone()
  if credential and credential['totp_secret']:
   try: counter=verify_totp(unprotect_secret(credential['totp_secret'],credential['totp_key_version']),d.get('totp_code',d.get('totpCode',d.get('code',''))),credential['totp_last_counter'])
   except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503) if v2 else self.json({'error':'two-factor-unavailable'},503)
   if counter is None:
    recovery=str(d.get('recovery_code',d.get('recoveryCode',''))).strip().lower()
    rows=c.execute('SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0',(user['id'],)).fetchall(); match=next((r['code_hash'] for r in rows if verify_password(recovery,r['code_hash'])),None)
    if not match: c.close(); return self.error2('two-factor-required',401,details={'challenge':'totp-or-recovery'}) if v2 else self.json({'error':'two-factor-required','challenge':'totp-or-recovery'},401)
    c.execute('UPDATE recovery_codes SET used=1 WHERE user_id=? AND code_hash=?',(user['id'],match))
    audit_tx(c,user['id'],'security.recovery.used')
   else: c.execute('UPDATE security_credentials SET totp_last_counter=? WHERE user_id=?',(counter,user['id']))
   c.commit()
  c.close()
  restricted=user['state']=='password_change_required' or user['must_change_password']; sid,csrf=make_session(user,restricted); secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
  audit2(user['id'],'login','',self.client_address[0]); b=json.dumps({'csrf':csrf,'user':user['username'],'restricted':bool(restricted)}).encode(); self.send_response(200); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(b))); self.send_header('Set-Cookie',f'nas_session={sid}; HttpOnly; SameSite=Strict; Path=/{secure}'); self.send_header('Set-Cookie',f'nas_csrf={csrf}; SameSite=Strict; Path=/{secure}'); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers(); self.wfile.write(b)
 def do_POST(self):
  u=urllib.parse.urlsplit(self.path)
  try:
   d=self.body()
   if u.path in ('/api/login','/api/v2/login'): return self.login(d,u.path.startswith('/api/v2'))
   if u.path=='/api/v2/notifications/config':
    x=self.user(True,True)
    if not x:return
    if set(d)!={'v','enabled','provider'} or d.get('v')!=1 or not isinstance(d.get('enabled'),bool): return self.error2('invalid-notification-dto',400)
    enabled=d['enabled']; provider=d['provider']
    if not isinstance(provider,dict) or set(provider)!={'kind','destination_env'} or provider.get('kind')!='webhook' or not isinstance(provider.get('destination_env'),str): return self.error2('invalid-notification-dto',400)
    destination_env=provider['destination_env']
    try: destination_env=notification_destination_env(destination_env) if enabled else ''
    except ValueError as error:return self.error2(str(error),400)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE'); c.execute("INSERT INTO notification_config(user_id,enabled,destination,channel,public_key,updated,destination_env) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET enabled=excluded.enabled,destination='',channel='webhook',public_key='',updated=excluded.updated,destination_env=excluded.destination_env",(x['id'],int(enabled),'','webhook','',int(time.time()),destination_env))
     audit_tx(c,x['id'],'notification.config','',{'enabled':enabled,'provider':'webhook','destination_env':destination_env}); c.commit()
    except: c.rollback(); raise
    finally: c.close()
    return self.json(notification_provider_dto(enabled,destination_env),v2=True)
   if u.path.startswith('/api/v2/security/'):
    x=self.user(True,True)
    if not x:return
    c=db()
    if u.path.endswith('/totp/enroll'):
     try: secret=secrets.token_bytes(20); protected=protect_secret(secret)
     except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503)
     _,key_version=_totp_keyring(); c.execute('INSERT INTO security_credentials(user_id,totp_secret,pending_totp_secret,totp_last_counter,pending_created,created,pending_totp_key_version) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET pending_totp_secret=excluded.pending_totp_secret,pending_created=excluded.pending_created,pending_totp_key_version=excluded.pending_totp_key_version',(x['id'],None,protected,-1,int(time.time()),int(time.time()),key_version)); c.commit(); c.close(); encoded=base64.b32encode(secret).decode().rstrip('='); return self.json({'secret':encoded,'otpauth_uri':'otpauth://totp/myNAS:'+urllib.parse.quote(x['username'])+'?secret='+encoded+'&issuer=myNAS'},v2=True)
    if u.path.endswith('/totp/confirm'):
     row=c.execute('SELECT pending_totp_secret,pending_totp_key_version FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone()
     try: counter=verify_totp(unprotect_secret(row['pending_totp_secret'],row['pending_totp_key_version']) if row and row['pending_totp_secret'] else b'',d.get('code',''),-1)
     except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503)
     if counter is None: c.close(); return self.error2('invalid-totp',400)
     codes=recovery_codes(); c.execute('UPDATE security_credentials SET totp_secret=pending_totp_secret,totp_key_version=pending_totp_key_version,pending_totp_secret=NULL,pending_totp_key_version=NULL,totp_last_counter=?,pending_created=0 WHERE user_id=?',(counter,x['id'])); c.execute('DELETE FROM recovery_codes WHERE user_id=?',(x['id'],)); c.executemany('INSERT INTO recovery_codes VALUES(?,?,0,?)',[(x['id'],pbkdf2(code),int(time.time())) for code in codes]); audit_tx(c,x['id'],'security.totp.enabled'); c.commit(); c.close(); return self.json({'enabled':True,'recovery_codes':codes},v2=True)
    if u.path.endswith('/recovery/regenerate'):
     codes=recovery_codes(); c.execute('DELETE FROM recovery_codes WHERE user_id=?',(x['id'],)); c.executemany('INSERT INTO recovery_codes VALUES(?,?,0,?)',[(x['id'],pbkdf2(code),int(time.time())) for code in codes]); audit_tx(c,x['id'],'security.recovery.regenerated'); c.commit(); c.close(); return self.json({'recovery_codes':codes},v2=True)
    c.close(); return self.error2('not-found',404)
   if u.path=='/api/v2/logout':
    x=self.user(True,True)
    if not x:return
    c=db(); c.execute('UPDATE sessions SET revoked=1 WHERE id=?',(x['sid'],)); c.commit(); c.close()
    secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
    b=json.dumps({'request_id':secrets.token_hex(8),'logged_out':True}).encode()
    self.send_response(200); self.send_header('Content-Type','application/json; charset=utf-8'); self.send_header('Content-Length',str(len(b))); self.send_header('Set-Cookie',f'nas_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/{secure}'); self.send_header('Set-Cookie',f'nas_csrf=; Max-Age=0; SameSite=Strict; Path=/{secure}'); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers(); self.wfile.write(b); return
   if u.path=='/api/v2/me/password':
    x=self.user(True,True)
    if not x:return
    if not verify_password(str(d.get('current_password','')),x['password_verifier']): return self.error2('invalid-credentials',401)
    new=str(d.get('new_password',''))
    if len(new)<8 or new=='admin': return self.error2('invalid-password',400)
    c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('UPDATE users SET password_verifier=?,state="active",must_change_password=0,session_epoch=session_epoch+1 WHERE id=?',(pbkdf2(new),x['id'])); c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(x['id'],)); audit_tx(c,x['id'],'security.password.changed'); c.commit(); c.close(); return self.json({'changed':True},v2=True)
   if u.path=='/api/v2/admin/users':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    username=str(d.get('username','')); password=str(d.get('password','')); role=d.get('role','user')
    try:valid_username(username)
    except ValueError:return self.error2('invalid-username',400)
    if len(password)<8 or password=='admin' or role not in ('admin','user'):return self.error2('invalid-user',400)
    uid=str(uuid.uuid4()); quota=int(d.get('quota_bytes',os.environ.get('NAS_DEFAULT_QUOTA_BYTES',str(100*1024**3))))
    if quota<=0 or quota%1024:return self.error2('invalid-quota',400)
    c=db()
    stage=ROOT/'.provisioning'/uid; final=home_root(uid)
    try:
     stage.mkdir(parents=True,exist_ok=False); os.chmod(stage,0o700); c.execute('INSERT INTO users VALUES(?,?,?,?,?,?,?,?,?)',(uid,username,role,pbkdf2(password),quota,'active',0,0,int(time.time()))); final.parent.mkdir(parents=True,exist_ok=True); os.replace(stage,final); audit_tx(c,x['id'],'admin.user.created',uid,{'username':username,'role':role,'quota_bytes':quota}); c.commit()
    except sqlite3.IntegrityError:
     c.rollback(); shutil.rmtree(stage,ignore_errors=True); return self.error2('username-exists',409)
    except Exception:
     c.rollback(); shutil.rmtree(stage,ignore_errors=True); shutil.rmtree(final,ignore_errors=True); raise
    finally:c.close()
    return self.json({'user':{'id':uid,'username':username}},201,v2=True)
   if u.path in ('/api/v2/versions/capture','/api/v2/versions/restore','/api/v2/trash/restore','/api/v2/shares','/api/versions/capture','/api/versions/restore','/api/trash/restore','/api/shares'):
    v2=u.path.startswith('/api/v2/'); x=self.user(True,v2,True)
    if not x:return
    scope=str(d.get('scope','home' if v2 else 'shared'))
    if not v2: scope='shared'
    root=principal_root(x,scope); owner=x
    try:
     if u.path.endswith('versions/capture'):
      source=scoped_path(root,d.get('path','')); vid=capture_version(owner,scope,root,source); return self.json({'id':vid},201,v2=v2)
     if u.path.endswith('versions/restore'):
      row=owned_row('versions',str(d.get('id','')),owner,scope); destination=scoped_path(root,row['path']); restore_noreplace(root,scoped_path(root,row['storage']),destination); return self.json({'restored':True},v2=v2)
     if u.path.endswith('trash/restore'):
      row=owned_row('trash',str(d.get('id','')),owner,scope); restore_from_trash(owner,scope,root,row); return self.json({'restored':True},v2=v2)
     source=scoped_path(root,d.get('path','')); upload_only=bool(d.get('upload_only',False))
     if (upload_only and (not source.is_dir() or source.is_symlink())) or (not upload_only and (not source.is_file() or source.is_symlink())): raise ValueError('share-target-required')
     expires=int(d.get('expires',0)); maximum=int(d.get('max_downloads',0)); password=d.get('password','')
     if expires and expires<=time.time(): raise ValueError('invalid-expiry')
     if maximum<0 or not isinstance(password,str) or len(password)>1024: raise ValueError('invalid-share-policy')
     ident=secrets.token_urlsafe(32); c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked,password_verifier,max_downloads,download_count,upload_only) VALUES(?,?,?,?,?,?,?,?,?,?,?)',(ident,rel(source,root),expires,int(time.time()),owner['id'],scope,0,pbkdf2(password) if password else None,maximum,0,int(upload_only))); audit_tx(c,x['id'],'share.created',rel(source,root),{'scope':scope,'expires':expires,'max_downloads':maximum,'upload_only':upload_only}); notify_tx(c,owner['id'],'share.created',{'share_id':ident,'path':rel(source,root),'scope':scope},'share.created:'+ident); c.commit(); c.close()
     return self.json({'id':ident,'url':('/r/' if upload_only else '/s/')+ident,'expires':expires,'upload_only':upload_only,'max_downloads':maximum},201,v2=v2)
    except FileExistsError:
     return self.error2('destination-exists',409) if v2 else self.json({'error':'destination-exists'},409)
   if u.path.startswith('/api/v2/admin/users/') and u.path.endswith('/quota'):
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    uid=u.path.split('/')[5]; quota=int(d.get('quota_bytes',-1))
    if quota<=0 or quota%1024:return self.error2('invalid-quota',400)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     current=c.execute('SELECT quota_bytes FROM users WHERE id=?',(uid,)).fetchone()
     if not current:c.rollback(); return self.error2('user-not-found',404)
     if quota<current['quota_bytes']:c.rollback(); return self.error2('quota-decrease-requires-offline',409)
     c.execute('UPDATE users SET quota_bytes=? WHERE id=?',(quota,uid)); audit_tx(c,x['id'],'admin.user.quota',uid,{'quota_bytes':quota}); c.commit()
    except:
     c.rollback(); raise
    finally:c.close()
    return self.json({'quota_bytes':quota,'kernel_reconciliation':'pending'},202,v2=True)
   if u.path.startswith('/api/v2/admin/users/') and u.path.endswith('/state'):
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    uid=u.path.split('/')[5]; state=d.get('state')
    if state not in ('active','disabled'):return self.error2('invalid-state',400)
    if uid==x['id'] and state=='disabled':return self.error2('self-disable-unsupported',409)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     target=c.execute('SELECT role,state FROM users WHERE id=?',(uid,)).fetchone()
     if not target: c.rollback(); return self.error2('user-not-found',404)
     if state=='disabled' and target['role']=='admin' and target['state']=='active' and c.execute('SELECT COUNT(*) FROM users WHERE role="admin" AND state="active"').fetchone()[0]<=1:
      c.rollback(); return self.error2('last-active-admin',409)
     c.execute('UPDATE users SET state=?,session_epoch=session_epoch+1 WHERE id=?',(state,uid))
     c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(uid,))
     audit_tx(c,x['id'],'admin.user.state',uid,{'state':state})
     c.commit()
    except:
     c.rollback(); raise
    finally:c.close()
    return self.json({'state':state},v2=True)
   if re.fullmatch(r'/api/v2/uploads/resumable/[A-Za-z0-9_-]{20,128}/(approve|reject|revoke|expire)',u.path):
    x=self.user(True,True,True)
    if not x:return
    if set(d)!={'v'} or d.get('v')!=1: return self.error2('invalid-resumable-dto',400)
    ident,action=u.path.rsplit('/',2)[1:]; c=db()
    try:
     c.execute('BEGIN IMMEDIATE'); row=c.execute('SELECT * FROM upload_sessions WHERE id=? AND owner_id=?',(ident,x['id'])).fetchone()
     if not row: c.rollback(); return self.error2('upload-session-not-found',404)
     if row['state'] not in ('created','uploading'):
      c.rollback(); return self.error2('upload-session-terminal',409)
     state='expired' if action=='expire' else 'revoked' if action in ('reject','revoke') else row['state']; approved=1 if action=='approve' else 0 if action=='reject' else row['approved']; now=int(time.time())
     changed=c.execute("UPDATE upload_sessions SET state=?,approved=?,finalizing=0,lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0",(state,approved,now,ident,x['id'],row['generation'])).rowcount
     if not changed: c.rollback(); return self.error2('upload-state-conflict',409)
     c.commit()
    finally:c.close()
    if action in ('reject','revoke','expire'):
     root=principal_root(x,row['scope']); (internal_dir(root,'.uploads')/(ident+'.part')).unlink(missing_ok=True); release_quota(row['reservation_id'])
    return self.json({'v':1,'id':ident,'state':state,'approved':bool(approved)},v2=True)
   if u.path in ('/api/v2/media/index','/api/v2/media/derivatives','/api/v2/media/mobile-upload','/api/v2/uploads/resumable','/api/v2/uploads/resumable/complete'):
    x=self.user(True,True,True)
    if not x:return
    scope=str(d.get('scope','home')); root=principal_root(x,scope); path=rel(scoped_path(root,str(d.get('path',''))),root)
    if u.path.startswith('/api/v2/media/'): require_feature('media')
    if u.path.startswith('/api/v2/uploads/resumable'): require_feature('resumable_upload')
    if u.path=='/api/v2/media/index':
     if set(d)!={'v','scope','path'} or d.get('v')!=1: return self.error2('invalid-media-dto',400)
     source=scoped_path(root,path); ident,kind=index_media(x,scope,root,source); return self.json({'v':1,'id':ident,'kind':kind,'indexed':True},201,v2=True)
    if u.path=='/api/v2/media/derivatives':
     if set(d)!={'v','scope','path','preset'} or d.get('v')!=1 or not isinstance(d.get('preset'),str): return self.error2('invalid-media-dto',400)
     job=queue_derivative(x,scope,root,path,str(d.get('preset','thumbnail')))
     return self.json({'v':1,'derivative_id':job,'state':'queued','poll_url':'/api/v2/media/derivatives/'+job},202,v2=True)
    if u.path=='/api/v2/uploads/resumable/complete':
     if set(d)!={'v','id'} or d.get('v')!=1: return self.error2('invalid-resumable-dto',400)
     ident=str(d.get('id','')); now=int(time.time()); lease=secrets.token_urlsafe(24); retained=None; claim_ready=False; c=db()
     try:
      c.execute('BEGIN IMMEDIATE'); row=c.execute("SELECT * FROM upload_sessions WHERE id=? AND owner_id=?",(ident,x['id'])).fetchone()
      if not row: c.rollback(); return self.error2('upload-session-not-found',404)
      if row['state']=='complete': c.rollback(); return self.json({'v':1,'id':ident,'state':'complete','path':row['final_path'] or ''},v2=True)
      if row['state'] not in ('created','uploading') or row['finalizing'] or not row['approved'] or row['expires']<=now: c.rollback(); return self.error2('upload-session-not-ready',409)
      root=principal_root(x,row['scope']); part=internal_dir(root,'.uploads')/(ident+'.part')
      if row['total_bytes']==0 and not part.exists():
       with part.open('xb'): pass
      if row['received_bytes']!=row['total_bytes'] or not part.is_file() or part.is_symlink() or part.stat().st_size!=row['total_bytes']: c.rollback(); return self.error2('incomplete-upload',409)
      retained=retain_upload_source(part); artifact_bytes,artifact_sha256,bound=retained[2:5]
      if artifact_bytes!=row['total_bytes']:
       c.rollback(); return self.error2('incomplete-upload',409)
      requested=scoped_path(root,row['path'])/valid_name(row['name'])
      for index in range(1_000_000):
       dst=upload_candidate(requested,index)
       try:os.stat(dst,follow_symlinks=False)
       except FileNotFoundError:break
      else:
       c.rollback(); raise OSError(errno.EEXIST,'upload-destination-exhausted',os.fspath(requested))
      final_path=rel(dst,root)
      if not c.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1,finalizing=1,final_path=?,artifact_bytes=?,artifact_sha256=?,generation=generation+1 WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",(lease,now+60,final_path,artifact_bytes,artifact_sha256,ident,x['id'],row['generation'],now)).rowcount:
       c.rollback(); return self.error2('upload-lease-conflict',409)
      claimed=c.execute('SELECT generation,lease_fence FROM upload_sessions WHERE id=? AND owner_id=?',(ident,x['id'])).fetchone()
      generation,fence=claimed['generation'],claimed['lease_fence']
      c.execute("INSERT INTO upload_publications(upload_id,owner_id,scope,target_path,source_device,source_inode,artifact_bytes,artifact_sha256,state,created,updated) VALUES(?,?,?,?,?,?,?,?,'prepared',?,?) ON CONFLICT(upload_id) DO UPDATE SET target_path=excluded.target_path,source_device=excluded.source_device,source_inode=excluded.source_inode,artifact_bytes=excluded.artifact_bytes,artifact_sha256=excluded.artifact_sha256,state='prepared',updated=excluded.updated WHERE upload_publications.state='failed'",(ident,x['id'],row['scope'],final_path,bound.st_dev,bound.st_ino,artifact_bytes,artifact_sha256,now,now))
      c.commit()
      claim_ready=True
     finally:
      c.close()
      if retained is not None and not claim_ready:close_retained_upload(retained)
     try:
      if not upload_lease_live(ident,lease,fence):raise OSError('upload-lease-conflict')
      dst=publish_bound_upload(part,dst,artifact_bytes,artifact_sha256,bound.st_dev,bound.st_ino,retained); cooperative_permissions(dst)
      c=db()
      try:
       c.execute('BEGIN IMMEDIATE'); completed_at=int(time.time())
       if not c.execute("UPDATE upload_sessions SET state='complete',finalizing=0,final_path=?,updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>? AND artifact_bytes=? AND artifact_sha256=?",(final_path,completed_at,ident,x['id'],generation,lease,fence,completed_at,artifact_bytes,artifact_sha256)).rowcount:c.rollback(); raise OSError('upload-state-conflict')
       if not c.execute("UPDATE upload_publications SET state='committed',updated=? WHERE upload_id=? AND state='prepared' AND source_device=? AND source_inode=? AND target_path=?",(completed_at,ident,bound.st_dev,bound.st_ino,final_path)).rowcount:c.rollback(); raise OSError('upload-state-conflict')
       enqueue_media_index_tx(c,ident,x['id'],row['scope'],final_path,completed_at)
       c.execute('DELETE FROM quota_reservations WHERE id=? AND user_id=?',(row['reservation_id'],row['quota_owner_id'] or row['owner_id'])); c.commit()
      finally:c.close()
     finally:close_retained_upload(retained)
     return self.json({'v':1,'id':ident,'state':'complete','path':final_path},201,v2=True)
    if set(d) not in ({'v','scope','path','name','total_bytes'},{'v','scope','path','name','total_bytes','idempotency_key'}) or d.get('v')!=1: return self.error2('invalid-resumable-dto',400)
    total=d['total_bytes']; ident,expires=resumable_create(x,scope,root,path,d['name'],total,d.get('idempotency_key','')); return self.json({'v':1,'id':ident,'expires':expires,'upload_url':'/api/v2/uploads/resumable/'+ident},201,v2=True)
   if u.path.startswith('/api/v2/files/'):
    x=self.user(True,True,True)
    if not x:return
    action=u.path.rsplit('/',1)[-1]; scope=str(d.get('scope','home')); root,src,owner=mutation_boundary(x,scope,d.get('path',''),allow_root=action=='mkdir')
    if action=='mkdir':
     dst=src/valid_name(d.get('name',''))
     if dst==root: raise ValueError('scope-root-mutation-forbidden')
     dst.mkdir(mode=0o770); audit2(x['id'],'file.mkdir',rel(dst,root)); return self.json({},201,v2=True)
    if action=='rename':
     dst=src.with_name(valid_name(d.get('name',''))); old_path=rel(src,root); new_path=rel(dst,root)
     journal=prepare_mutation(x,scope,'rename',old_path,new_path)
     try:rename_noreplace(src,dst)
     except FileExistsError:
      discard_mutation(journal); return self.error2('destination-exists',409)
     finalize_mutation(journal)
     return self.json({},v2=True)
    if action=='move':
     _,dst_parent,_=mutation_boundary(x,scope,d.get('destination',''),allow_root=True)
     if src.is_dir() and (dst_parent==src or src in dst_parent.parents): return self.error2('invalid-destination',409)
     dst=dst_parent/src.name; old_path=rel(src,root); new_path=rel(dst,root)
     journal=prepare_mutation(x,scope,'move',old_path,new_path)
     try:rename_noreplace(src,dst)
     except FileExistsError:
      discard_mutation(journal); return self.error2('destination-exists',409)
     finalize_mutation(journal)
     return self.json({},v2=True)
    if action=='copy':
     _,dst_parent,_=mutation_boundary(x,scope,d.get('destination',''),allow_root=True)
     if src.is_dir() and (dst_parent==src or src in dst_parent.parents): return self.error2('invalid-destination',409)
     dst=dst_parent/src.name
     reservation=check_quota(owner,root,growth_size(src))
     try:
      try:copy_noreplace(src,dst)
      except FileExistsError:return self.error2('destination-exists',409)
     finally: release_quota(reservation)
     return self.json({},201,v2=True)
    if action=='delete':
     return self.json({'trash_id':move_to_trash(x,scope,root,src)},v2=True)
    return self.error2('not-found',404)
   x=self.user(True,files=True)
   if not x:return
   root=self.v1root()
   if u.path=='/api/mkdir': p=scoped_path(root,d.get('path',''))/valid_name(d.get('name','')); p.mkdir(mode=0o770); return self.json({},201)
   if u.path=='/api/rename':
    src=scoped_path(root,d['path'])
    if src==root.resolve():raise ValueError('scope-root-mutation-forbidden')
    dst=src.with_name(valid_name(d['name'])); journal=prepare_mutation(x,'shared','rename',rel(src,root),rel(dst,root))
    try:rename_noreplace(src,dst)
    except FileExistsError:
     discard_mutation(journal); return self.json({'error':'destination-exists'},409)
    finalize_mutation(journal); return self.json({})
   if u.path=='/api/delete':
    src=scoped_path(root,d['path'])
    if src==root.resolve():raise ValueError('scope-root-mutation-forbidden')
    return self.json({'trash_id':move_to_trash(x,'shared',root,src)})
   return self.json({'error':'찾을 수 없습니다'},404)
  except OverflowError:return self.error2('quota-exceeded',507) if u.path.startswith('/api/v2/') else self.json({'error':'용량 제한 초과'},413)
  except (ValueError,KeyError,FileExistsError,FileNotFoundError,OSError,PermissionError) as e:self.json({'error':str(e) or '작업을 완료할 수 없습니다'},400)
 def do_PATCH(self):
  u=urllib.parse.urlsplit(self.path)
  try:
   if not u.path.startswith('/api/v2/files/'): return self.error2('not-found',404)
   x=self.user(True,True,True)
   if not x:return
   d=self.body(); scope=str(d.get('scope','home')); root=principal_root(x,scope); path=rel(scoped_path(root,urllib.parse.unquote(u.path[len('/api/v2/files/'):]).lstrip('/')),root)
   tags=d.get('tags',[])
   if not isinstance(tags,list) or len(tags)>20 or any(not isinstance(tag,str) or len(tag)>64 for tag in tags): return self.error2('invalid-tags',400)
   favorite=1 if d.get('favorite',False) else 0
   if not scoped_path(root,path).is_file() or scoped_path(root,path).is_symlink(): return self.error2('file-not-found',404)
   c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,?,?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET tags=excluded.tags,favorite=excluded.favorite,accessed=excluded.accessed',(x['id'],scope,path,json.dumps(tags),favorite,int(time.time()))); audit_tx(c,x['id'],'file.metadata',path); c.commit(); c.close(); return self.json({'path':path,'tags':tags,'favorite':bool(favorite)},v2=True)
  except (ValueError,PermissionError) as e:return self.error2('invalid-path',400,str(e))
 def do_PUT(self):
  u=urllib.parse.urlsplit(self.path); q=urllib.parse.parse_qs(u.query)
  if u.path.startswith('/r/'):
   capability=u.path[3:]; r,error=authorize_share(capability,self.headers.get('X-Share-Password',''),False,self.client_address[0])
   if not r or not r['upload_only']: return self.json({'error':'not-found'},429 if error=='throttled' else 404)
   n=int(self.headers.get('Content-Length','0'))
   if n<0 or n>MAX_UPLOAD:return self.json({'error':'upload-too-large'},413)
   c=db(); owner=c.execute('SELECT * FROM users WHERE id=?',(r['owner_id'],)).fetchone(); c.close()
   root=shared_root() if r['scope']=='shared' else canonical_home(r['owner_id'] if r['scope']=='home' else r['scope'][5:]); target=scoped_path(root,r['path'])/valid_name(q.get('name',[''])[0]); reservation=check_quota(owner,root,n); tmp=target.with_name('.'+target.name+'.'+secrets.token_hex(16)+'.part')
   try:
    with tmp.open('xb') as f:
     left=n
     while left:
      chunk=self.rfile.read(min(left,1024*1024))
      if not chunk: raise OSError('upload-disconnected')
      f.write(chunk); left-=len(chunk)
    dst=publish_upload(tmp,target); tmp=None; cooperative_permissions(dst); return self.json({'uploaded':True},201)
   finally:
    if tmp: tmp.unlink(missing_ok=True)
    release_quota(reservation)
  x=self.user(True,files=True)
  if not x:return
  tmp=None; reservation=None
  try:
   if u.path.startswith('/api/v2/uploads/resumable/'):
    require_feature('resumable_upload')
    ident=u.path.rsplit('/',1)[-1]
    if not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident): return self.error2('upload-session-not-found',404)
    n=int(self.headers.get('Content-Length','0')); match=re.fullmatch(r'bytes (\d+)-(\d+)/(\d+)',self.headers.get('Content-Range',''))
    if not match or n<0 or n>MAX_UPLOAD:return self.error2('invalid-content-range',400)
    start,end,total=map(int,match.groups()); now=int(time.time()); lease=secrets.token_urlsafe(24)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     row=c.execute("SELECT * FROM upload_sessions WHERE id=? AND owner_id=?",(ident,x['id'])).fetchone()
     if not row or not row['approved'] or row['state'] not in ('created','uploading') or row['expires']<=now or total!=row['total_bytes'] or end-start+1!=n or start!=row['received_bytes'] or end>=total:
      c.rollback(); return self.error2('invalid-content-range',409)
     claimed=c.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1 WHERE id=? AND received_bytes=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",(lease,now+60,ident,start,now)).rowcount
     fence=c.execute('SELECT lease_fence FROM upload_sessions WHERE id=?',(ident,)).fetchone()['lease_fence']
     if not claimed: c.rollback(); return self.error2('upload-lease-conflict',409)
     c.commit()
    finally: c.close()
    root=principal_root(x,row['scope']); part=internal_dir(root,'.uploads')/(ident+'.part')
    if not heartbeat_upload_lease(ident,lease,fence): return self.error2('upload-lease-conflict',409)
    fd=os.open(part,os.O_WRONLY|os.O_CREAT|os.O_NOFOLLOW,0o660)
    try:
     size=os.fstat(fd).st_size
     if size<start: return self.error2('upload-offset-conflict',409)
     if size>start: os.ftruncate(fd,start)
     offset=start; left=n
     while left:
      chunk=self.rfile.read(min(left,1024*1024))
      if not chunk: raise OSError('upload-disconnected')
      written=os.pwrite(fd,chunk,offset)
      if written!=len(chunk): raise OSError('upload-short-write')
      offset+=written; left-=written
      if not heartbeat_upload_lease(ident,lease,fence): raise OSError('upload-lease-conflict')
     os.fsync(fd)
    finally: os.close(fd)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     changed=c.execute("UPDATE upload_sessions SET received_bytes=?,state='uploading',updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND received_bytes=? AND lease_token=? AND lease_fence=? AND lease_expires>?",(end+1,int(time.time()),ident,start,lease,fence,int(time.time()))).rowcount
     if not changed: c.rollback(); return self.error2('upload-offset-conflict',409)
     c.commit()
    finally: c.close()
    return self.json({'v':1,'id':ident,'received_bytes':end+1,'total_bytes':total,'state':'uploading','expires':row['expires']},v2=True)
   if u.path not in ('/api/upload','/api/v2/files/upload'): return self.json({'error':'찾을 수 없습니다'},404)
   n=int(self.headers.get('Content-Length','0'))
   if n<0 or n>MAX_UPLOAD:return self.json({'error':'업로드 제한 초과'},413)
   if u.path=='/api/upload':
    root=self.v1root(); owner=x; requested=scoped_path(root,q.get('path',[''])[0])/valid_name(q.get('name',[''])[0])
   else:
    scope=q.get('scope',['home'])[0]; root,parent,owner=mutation_boundary(x,scope,q.get('path',[''])[0],allow_root=True); requested=parent/valid_name(q.get('name',[''])[0])
   reservation=check_quota(owner,root,n)
   while True:
    tmp=requested.with_name('.'+requested.name+'.'+secrets.token_hex(16)+'.part')
    try:
     writer=tmp.open('xb'); break
    except FileExistsError: continue
   with writer as f:
    left=n
    while left:
     chunk=self.rfile.read(min(left,1024*1024))
     if not chunk: raise OSError('업로드 연결이 끊겼습니다')
     f.write(chunk); left-=len(chunk)
   dst=publish_upload(tmp,requested); cooperative_permissions(dst); tmp=None; return self.json(item(dst,root),201,v2=u.path.startswith('/api/v2'))
  except OverflowError:return self.error2('quota-exceeded',507,details={'quota_bytes':x['quota_bytes']})
  except (ValueError,OSError,PermissionError) as e:self.json({'error':str(e)},400)
  finally:
   if tmp: tmp.unlink(missing_ok=True)
   release_quota(reservation)
 def do_DELETE(self):
  u=urllib.parse.urlsplit(self.path)
  x=self.user(True,v2=u.path.startswith('/api/v2/'),files=not u.path.startswith('/api/v2/admin/'))
  if not x:return
  if u.path.startswith('/api/v2/sessions/') or u.path.startswith('/api/v2/devices/'):
   table='sessions' if '/sessions/' in u.path else 'devices'; ident=u.path.rsplit('/',1)[-1]; c=db()
   if table=='sessions': c.execute('UPDATE sessions SET revoked=1 WHERE id=? AND user_id=?',(ident,x['id']))
   else: c.execute('UPDATE devices SET revoked=1 WHERE id=? AND user_id=?',(ident,x['id'])); c.execute('UPDATE sessions SET revoked=1 WHERE device_id=? AND user_id=?',(ident,x['id']))
   changed=c.total_changes
   if changed: audit_tx(c,x['id'],table+'.revoke',ident)
   c.commit(); c.close()
   if not changed:return self.error2('not-found',404)
   return self.json({'revoked':True},v2=True)
  if u.path=='/api/v2/files/delete':
   try:
    q=urllib.parse.parse_qs(u.query); scope=q.get('scope',['home'])[0]; root,p,_=mutation_boundary(x,scope,q.get('path',[''])[0]); return self.json({'trash_id':move_to_trash(x,scope,root,p)},v2=True)
   except (ValueError,OSError,PermissionError) as e:return self.error2('invalid-path',400,str(e))
  if u.path.startswith('/api/v2/shares/') or u.path.startswith('/api/shares/'):
   v2=u.path.startswith('/api/v2/'); ident=u.path.rsplit('/',1)[-1]; scope=urllib.parse.parse_qs(u.query).get('scope',['home' if v2 else 'shared'])[0]
   if not v2: scope='shared'
   try:
    owned_row('shares',ident,x,scope); c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('UPDATE shares SET revoked=1 WHERE id=?',(ident,)); audit_tx(c,x['id'],'share.revoked',ident); c.commit(); c.close(); return self.json({'revoked':True},v2=v2)
   except FileNotFoundError:return self.error2('not-found',404) if v2 else self.json({'error':'not-found'},404)
  if u.path.startswith('/api/v2/trash/') or u.path.startswith('/api/trash/'):
   v2=u.path.startswith('/api/v2/'); ident=u.path.rsplit('/',1)[-1]; scope=urllib.parse.parse_qs(u.query).get('scope',['home' if v2 else 'shared'])[0]
   if not v2: scope='shared'
   try:
    row=owned_row('trash',ident,x,scope); payload=scoped_path(principal_root(x,scope),row['storage']); (shutil.rmtree(payload) if payload.is_dir() else payload.unlink()); c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('DELETE FROM trash WHERE id=?',(ident,)); audit_tx(c,x['id'],'trash.purged',row['path']); c.commit(); c.close(); return self.json({'purged':True},v2=v2)
   except FileNotFoundError:return self.error2('not-found',404) if v2 else self.json({'error':'not-found'},404)
  if u.path.startswith('/api/v2/admin/users/'):
   if x['role']!='admin':return self.error2('forbidden',403)
   uid=u.path.rsplit('/',1)[-1]
   if uid==x['id']:return self.error2('self-retire-unsupported',409)
   c=db()
   try:
    c.execute('BEGIN IMMEDIATE')
    target=c.execute('SELECT role,state FROM users WHERE id=?',(uid,)).fetchone()
    if not target: c.rollback(); return self.error2('user-not-found',404)
    if target['role']=='admin' and target['state']=='active' and c.execute('SELECT COUNT(*) FROM users WHERE role="admin" AND state="active"').fetchone()[0]<=1:
     c.rollback(); return self.error2('last-active-admin',409)
    c.execute('UPDATE users SET state="retired",session_epoch=session_epoch+1 WHERE id=?',(uid,))
    c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(uid,))
    c.commit()
   except:
    c.rollback(); raise
   finally:c.close()
   return self.json({'retired':True},v2=True)
  self.json({'error':'찾을 수 없습니다'},404)
 def log_message(self,fmt,*args): print(f'{self.address_string()} - {self.command} response={args[1] if len(args)>1 else "unknown"}')

def upload_candidate(p, index):
 if not index:return p
 return p.with_name(f'{p.stem} ({index}){p.suffix}')
def publish_upload(tmp, requested):
 for index in range(1_000_000):
  dst=upload_candidate(requested,index)
  try:
   rename_noreplace(tmp,dst)
   return dst
  except FileExistsError: continue
 raise OSError(errno.EEXIST,'upload-destination-exhausted',os.fspath(requested))
def recover_worker_leases(now=None):
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  rows=c.execute("SELECT id,attempts,max_attempts FROM worker_jobs WHERE state='running' AND lease_expires<=?",(now,)).fetchall()
  for row in rows:
   state='failed' if row['attempts']>=row['max_attempts'] else 'queued'
   c.execute("UPDATE worker_jobs SET state=?,owner=NULL,lease_expires=0,retry_at=?,updated=? WHERE id=?",(state,now,now,row['id']))
  c.commit(); return len(rows)
 except:
  c.rollback(); raise
 finally: c.close()
def worker_main():
 initialize()
 while True:
  recover_worker_leases(int(time.time()))
  process_media_index_outbox(int(time.time()))
  time.sleep(30)
def main():
 if os.environ.get('NAS_WORKER_MODE')=='1': return worker_main()
 initialize(); ThreadingHTTPServer((HOST,PORT),Handler).serve_forever()
if __name__=='__main__':main()
