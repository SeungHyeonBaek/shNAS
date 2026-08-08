#!/usr/bin/env python3
"""Small, self-contained shNAS server.  v1 is deliberately Shared-only; v2 is principal scoped."""
import base64, ctypes, errno, fcntl, hashlib, hmac, html, http.cookies, io, json, mimetypes, os, re, secrets, shutil, sqlite3, stat, subprocess, threading, tempfile, time, urllib.parse, uuid, zipfile
import http.client, urllib.error, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath

ROOT=Path(os.environ.get('NAS_ROOT','./data')).resolve(); HOST=os.environ.get('NAS_HOST','0.0.0.0'); PORT=int(os.environ.get('NAS_PORT','8080'))
MAX_UPLOAD=int(os.environ.get('NAS_MAX_UPLOAD',str(10*1024**3))); SESSION_TTL=int(os.environ.get('NAS_SESSION_TTL','43200')); DEVICE_TRUST_TTL=max(86400,int(os.environ.get('NAS_DEVICE_TRUST_TTL',str(90*86400)))); STATIC=Path(__file__).with_name('web')
VENDOR_SUFFIXES={'.mjs','.js','.css','.bcmap','.pfb','.ttf','.woff2','.map','.wasm',
                 '.html','.webmanifest','.png','.svg','.jpg','.jpeg','.md','.ico'}
DB=Path(os.environ.get('NAS_DB',str(ROOT/'.shnas.db'))); _SECRET_VALUE=os.environ.get('NAS_SECRET','');
if not _SECRET_VALUE: raise RuntimeError('missing-nas-secret');
if _SECRET_VALUE=='dev-secret-change-me': raise RuntimeError('insecure-nas-secret');
SECRET=_SECRET_VALUE.encode(); FAILED={}; FAILED_LOCK=__import__('threading').Lock()
SHARE_FAILED={}; SHARE_FAILED_LOCK=__import__('threading').Lock(); SHARE_RATE_LIMIT=int(os.environ.get('NAS_SHARE_RATE_LIMIT','5')); SHARE_FAILED_MAX_KEYS=max(1,int(os.environ.get('NAS_SHARE_RATE_MAX_KEYS','10000')))
LEGACY_USER=os.environ.get('NAS_USER','admin'); LEGACY_PASSWORD=os.environ.get('NAS_PASSWORD') or secrets.token_urlsafe(32); BOOTSTRAP_TOKEN=os.environ.get('NAS_BOOTSTRAP_TOKEN','')
RATE_WINDOW=int(os.environ.get('NAS_LOGIN_RATE_WINDOW','300')); RATE_LIMIT=int(os.environ.get('NAS_LOGIN_RATE_LIMIT','5')); FAILED_MAX_KEYS=max(1,int(os.environ.get('NAS_LOGIN_RATE_MAX_KEYS','10000')))
os.umask(0o007)
# Alpine ships a thin mime.types, so office and Korean document formats resolve to
# None and lose their icon, their kind column, and any inline handling. Registering
# them here keeps one source of truth for the whole service.
for _suffix,_kind in (
  ('.docx','application/vnd.openxmlformats-officedocument.wordprocessingml.document'),
  ('.xlsx','application/vnd.openxmlformats-officedocument.spreadsheetml.sheet'),
  ('.pptx','application/vnd.openxmlformats-officedocument.presentationml.presentation'),
  ('.doc','application/msword'),('.xls','application/vnd.ms-excel'),
  ('.ppt','application/vnd.ms-powerpoint'),
  ('.odt','application/vnd.oasis.opendocument.text'),
  ('.ods','application/vnd.oasis.opendocument.spreadsheet'),
  ('.odp','application/vnd.oasis.opendocument.presentation'),
  ('.rtf','application/rtf'),('.epub','application/epub+zip'),
  ('.hwp','application/x-hwp'),('.hwpx','application/hwp+zip'),
  ('.md','text/markdown'),('.yml','text/yaml'),('.yaml','text/yaml'),
  ('.toml','text/plain'),('.log','text/plain'),('.ini','text/plain'),
  ('.conf','text/plain'),('.heic','image/heic'),('.heif','image/heif'),
  ('.avif','image/avif'),('.webp','image/webp'),('.mkv','video/x-matroska'),
  ('.m4v','video/x-m4v'),('.opus','audio/opus'),('.flac','audio/flac'),
  ('.7z','application/x-7z-compressed'),('.zst','application/zstd')):
 mimetypes.add_type(_kind,_suffix)
MUTATION_LOCK=__import__('threading').RLock()
# Only these peers may assert a client address through forwarding headers.
TRUSTED_PROXIES={value.strip() for value in os.environ.get('NAS_TRUSTED_PROXIES','127.0.0.1,::1').split(',') if value.strip()}
# Bounded retries: a contended destination must fail fast instead of stalling the request.
UPLOAD_PUBLISH_ATTEMPTS=int(os.environ.get('NAS_UPLOAD_PUBLISH_ATTEMPTS','64'))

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

PROFILE_LOCALES=('','ko','en')
def profile_field(value, limit):
 if value is None: return ''
 if not isinstance(value,str): raise ValueError('invalid-profile')
 text=value.strip()
 # Control characters would corrupt headers, mail fields and log lines alike.
 if any(ord(ch)<0x20 or ord(ch)==0x7f for ch in text): raise ValueError('invalid-profile')
 if len(text)>limit: raise ValueError('profile-too-long')
 return text
def valid_email(value):
 email=profile_field(value,254)
 if email and not re.fullmatch(r"[^@\s]+@[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?\.[A-Za-z]{2,63}",email): raise ValueError('invalid-email')
 return email
def valid_timezone(value):
 zone=profile_field(value,64)
 if not zone: return ''
 if not re.fullmatch(r'[A-Za-z][A-Za-z0-9+_-]*(?:/[A-Za-z0-9+_.-]+){0,2}',zone): raise ValueError('invalid-timezone')
 try: __import__('zoneinfo').ZoneInfo(zone)
 except Exception: raise ValueError('invalid-timezone')
 return zone
def valid_locale(value):
 locale=profile_field(value,8)
 if locale not in PROFILE_LOCALES: raise ValueError('invalid-locale')
 return locale
def user_profile(row):
 keys=row.keys() if hasattr(row,'keys') else row
 get=lambda name: (row[name] if name in keys else '') or ''
 return {'display_name':get('display_name'),'email':get('email'),'timezone':get('timezone'),'locale':get('locale')}

DEFAULT_QUOTA_ADMIN=int(os.environ.get('NAS_DEFAULT_QUOTA_ADMIN',str(50*1024**3)))
DEFAULT_QUOTA_USER=int(os.environ.get('NAS_DEFAULT_QUOTA_USER',str(20*1024**3)))
def default_quota(role='user'):
 return DEFAULT_QUOTA_ADMIN if role=='admin' else DEFAULT_QUOTA_USER

PASSWORD_MIN_LENGTH=max(8,int(os.environ.get('NAS_PASSWORD_MIN_LENGTH','8')))
PASSWORD_MAX_LENGTH=int(os.environ.get('NAS_PASSWORD_MAX_LENGTH','256'))
PASSWORD_CLASSES=max(1,min(4,int(os.environ.get('NAS_PASSWORD_CLASSES','2'))))
PASSWORD_MAX_AGE=int(os.environ.get('NAS_PASSWORD_MAX_AGE','0'))
ACCOUNT_MAX_IDLE=int(os.environ.get('NAS_ACCOUNT_MAX_IDLE','0'))
COMMON_PASSWORDS={'admin','password','password1','password1!','password123','password123!','passw0rd','passw0rd!',
 '12345678','123456789','1234567890','qwerty123','qwerty1234','letmein','letmein123','welcome1','welcome123',
 'changeme','changeme1','iloveyou','administrator','abc12345','nas12345','p@ssw0rd','p@ssword1','admin1234'}
def password_expired(user, now=None):
 """A password past its maximum age forces a change before normal access."""
 if not PASSWORD_MAX_AGE: return False
 now=int(time.time()) if now is None else now
 try: changed=int(user['password_changed'] or 0)
 except (KeyError,IndexError,TypeError): return False
 if not changed: return False
 return now-changed>=PASSWORD_MAX_AGE
def mark_password_expired(user_id):
 c=db()
 try:
  c.execute("UPDATE users SET must_change_password=1,state='password_change_required' WHERE id=? AND state='active'",(user_id,))
  audit_tx(c,user_id,'security.password.expired'); c.commit()
 finally: c.close()
def touch_last_seen(user_id, now=None):
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute('UPDATE users SET last_seen=? WHERE id=?',(now,user_id)); c.commit()
 finally: c.close()
def retire_idle_accounts(now=None):
 """Disable accounts that have not signed in within the configured window."""
 if not ACCOUNT_MAX_IDLE: return []
 now=int(time.time()) if now is None else now; cutoff=now-ACCOUNT_MAX_IDLE; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  rows=c.execute("SELECT id,username FROM users WHERE guest=0 AND state='active' AND role!='admin' AND last_seen>0 AND last_seen<?",(cutoff,)).fetchall()
  for row in rows:
   c.execute("UPDATE users SET state='disabled',session_epoch=session_epoch+1 WHERE id=? AND state='active'",(row['id'],))
   c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(row['id'],))
   audit_tx(c,row['id'],'security.account.idle_disabled',row['username'])
  c.commit()
  return [row['username'] for row in rows]
 finally: c.close()
def password_policy():
 return {'v':1,'min_length':PASSWORD_MIN_LENGTH,'classes':PASSWORD_CLASSES,
         'max_age_days':PASSWORD_MAX_AGE//86400 if PASSWORD_MAX_AGE else 0,
         'max_idle_days':ACCOUNT_MAX_IDLE//86400 if ACCOUNT_MAX_IDLE else 0}
def check_password_policy(password, username=''):
 """Reject a weak secret before it ever reaches the verifier."""
 if not isinstance(password,str): raise ValueError('invalid-password')
 if len(password)<PASSWORD_MIN_LENGTH or len(password)>PASSWORD_MAX_LENGTH: raise ValueError('password-too-short')
 lowered=password.lower()
 if lowered in COMMON_PASSWORDS: raise ValueError('password-too-common')
 if username and (lowered==username.lower() or username.lower() in lowered): raise ValueError('password-contains-username')
 classes=sum((
  any(ch.islower() for ch in password),
  any(ch.isupper() for ch in password),
  any(ch.isdigit() for ch in password),
  any(not ch.isalnum() for ch in password)))
 if classes<PASSWORD_CLASSES: raise ValueError('password-too-simple')
 if len(set(password))<4: raise ValueError('password-too-simple')
 return password
def pbkdf2(password, salt=None):
 salt=salt or secrets.token_bytes(16); rounds=310000
 digest=hashlib.pbkdf2_hmac('sha256',password.encode(),salt,rounds)
 return 'pbkdf2_sha256$%d$%s$%s'%(rounds,base64.b64encode(salt).decode(),base64.b64encode(digest).decode())
def verify_password(password, verifier):
 try:
  algo, rounds, salt, digest=verifier.split('$'); got=hashlib.pbkdf2_hmac('sha256',password.encode(),base64.b64decode(salt),int(rounds)); return algo=='pbkdf2_sha256' and hmac.compare_digest(got,base64.b64decode(digest))
 except (ValueError,TypeError): return False

def _db_migrations():
 DB.parent.mkdir(parents=True,exist_ok=True); c=sqlite3.connect(DB, timeout=15); c.row_factory=sqlite3.Row; c.execute('PRAGMA foreign_keys=ON'); c.execute('PRAGMA journal_mode=WAL'); c.execute('PRAGMA secure_delete=ON')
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
    legacy_adoption=(legacy_owner,LEGACY_USER,'admin',pbkdf2(LEGACY_PASSWORD),default_quota('admin'),'password_change_required',1,0,now)
    principals=[{'id':legacy_owner}]
   if len(principals)!=1: raise RuntimeError('legacy-ownership-ambiguous')
   legacy_owner=principals[0]['id']
  statements=["ALTER TABLE shares ADD COLUMN owner_id TEXT REFERENCES users(id)","ALTER TABLE shares ADD COLUMN scope TEXT NOT NULL DEFAULT 'shared'","ALTER TABLE shares ADD COLUMN revoked INTEGER NOT NULL DEFAULT 0","ALTER TABLE versions ADD COLUMN owner_id TEXT REFERENCES users(id)","ALTER TABLE versions ADD COLUMN scope TEXT NOT NULL DEFAULT 'shared'","ALTER TABLE versions ADD COLUMN original_name TEXT","CREATE TABLE trash(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,path TEXT NOT NULL,storage TEXT NOT NULL,size INTEGER NOT NULL,created INTEGER NOT NULL)","CREATE INDEX trash_owner_scope_idx ON trash(owner_id,scope,created)","CREATE INDEX versions_owner_scope_path_idx ON versions(owner_id,scope,path,created)","CREATE INDEX shares_owner_scope_idx ON shares(owner_id,scope,created)"]
  if legacy_owner:
   statements.extend([("UPDATE shares SET owner_id=?,scope='shared',revoked=0 WHERE owner_id IS NULL",(legacy_owner,)),("UPDATE versions SET owner_id=?,scope='shared' WHERE owner_id IS NULL",(legacy_owner,))])
  c.execute('BEGIN IMMEDIATE')
  try:
   if legacy_adoption: c.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)',legacy_adoption)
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
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=27').fetchone():
  apply_migration(27,[
   "CREATE TABLE trash_journal(id TEXT PRIMARY KEY,actor_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,operation TEXT NOT NULL CHECK(operation IN ('move','restore','purge')),trash_id TEXT NOT NULL,source_path TEXT NOT NULL,target_path TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('prepared','committed','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE INDEX trash_journal_state_idx ON trash_journal(state,created)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=28').fetchone():
  apply_migration(28,[
   "CREATE TABLE signup_requests(id TEXT PRIMARY KEY,username TEXT NOT NULL COLLATE NOCASE,password_verifier TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','approved','rejected')),requested INTEGER NOT NULL,decided INTEGER,decided_by TEXT REFERENCES users(id),user_id TEXT REFERENCES users(id))",
   "CREATE UNIQUE INDEX signup_requests_pending_idx ON signup_requests(username) WHERE state='pending'",
   "CREATE INDEX signup_requests_state_idx ON signup_requests(state,requested)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=29').fetchone():
  apply_migration(29,[
   "CREATE TABLE groups(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE COLLATE NOCASE,created INTEGER NOT NULL)",
   "CREATE TABLE group_members(group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,added INTEGER NOT NULL,PRIMARY KEY(group_id,user_id))",
   "CREATE INDEX group_members_user_idx ON group_members(user_id)",
   "CREATE TABLE team_folders(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE COLLATE NOCASE,storage TEXT NOT NULL UNIQUE,created INTEGER NOT NULL,created_by TEXT REFERENCES users(id))",
   "CREATE TABLE folder_grants(folder_id TEXT NOT NULL REFERENCES team_folders(id) ON DELETE CASCADE,subject_kind TEXT NOT NULL CHECK(subject_kind IN ('user','group')),subject_id TEXT NOT NULL,access TEXT NOT NULL CHECK(access IN ('read','write')),granted INTEGER NOT NULL,PRIMARY KEY(folder_id,subject_kind,subject_id))",
   "CREATE INDEX folder_grants_subject_idx ON folder_grants(subject_kind,subject_id)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=30').fetchone():
  apply_migration(30,[
   "ALTER TABLE users ADD COLUMN password_changed INTEGER NOT NULL DEFAULT 0",
   "ALTER TABLE users ADD COLUMN last_seen INTEGER NOT NULL DEFAULT 0",
   "UPDATE users SET password_changed=created WHERE password_changed=0",
   "UPDATE users SET last_seen=created WHERE last_seen=0"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=31').fetchone():
  apply_migration(31,[
   "CREATE TABLE snapshots(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,label TEXT NOT NULL,storage TEXT NOT NULL UNIQUE,files INTEGER NOT NULL DEFAULT 0,bytes INTEGER NOT NULL DEFAULT 0,state TEXT NOT NULL CHECK(state IN ('creating','ready','failed')),created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE INDEX snapshots_owner_idx ON snapshots(owner_id,scope,created)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=32').fetchone():
  apply_migration(32,[
   "CREATE TABLE backup_schedules(id TEXT PRIMARY KEY,scope TEXT NOT NULL,target TEXT NOT NULL,interval_seconds INTEGER NOT NULL CHECK(interval_seconds>=3600),keep_count INTEGER NOT NULL CHECK(keep_count>=1),enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),last_run INTEGER NOT NULL DEFAULT 0,last_state TEXT,next_run INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,created_by TEXT REFERENCES users(id))",
   "CREATE INDEX backup_schedules_due_idx ON backup_schedules(enabled,next_run)",
   "CREATE TABLE backup_runs(id TEXT PRIMARY KEY,schedule_id TEXT REFERENCES backup_schedules(id) ON DELETE CASCADE,scope TEXT NOT NULL,target TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed')),detail TEXT,started INTEGER NOT NULL,finished INTEGER)",
   "CREATE INDEX backup_runs_schedule_idx ON backup_runs(schedule_id,started)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=33').fetchone():
  apply_migration(33,[
   "ALTER TABLE groups ADD COLUMN owner_id TEXT REFERENCES users(id)",
   "CREATE TABLE folder_grants_v2(folder_id TEXT NOT NULL REFERENCES team_folders(id) ON DELETE CASCADE,subject_kind TEXT NOT NULL CHECK(subject_kind IN ('user','group')),subject_id TEXT NOT NULL,access TEXT NOT NULL CHECK(access IN ('read','write','manage')),granted INTEGER NOT NULL,PRIMARY KEY(folder_id,subject_kind,subject_id))",
   "INSERT INTO folder_grants_v2 SELECT folder_id,subject_kind,subject_id,access,granted FROM folder_grants",
   "DROP TABLE folder_grants",
   "ALTER TABLE folder_grants_v2 RENAME TO folder_grants",
   "CREATE INDEX folder_grants_subject_idx ON folder_grants(subject_kind,subject_id)",
   "UPDATE groups SET owner_id=(SELECT id FROM users WHERE role='admin' ORDER BY created LIMIT 1) WHERE owner_id IS NULL"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=34').fetchone():
  apply_migration(34,[
   "ALTER TABLE users ADD COLUMN display_name TEXT NOT NULL DEFAULT ''",
   "ALTER TABLE users ADD COLUMN email TEXT NOT NULL DEFAULT ''",
   "ALTER TABLE users ADD COLUMN timezone TEXT NOT NULL DEFAULT ''",
   "ALTER TABLE users ADD COLUMN locale TEXT NOT NULL DEFAULT ''"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=35').fetchone():
  apply_migration(35,[
   "ALTER TABLE team_folders ADD COLUMN quota_bytes INTEGER NOT NULL DEFAULT 0 CHECK(quota_bytes>=0)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=36').fetchone():
  apply_migration(36,[
   # A guest is an ordinary row with a flag, so the role CHECK stays untouched.
   "ALTER TABLE users ADD COLUMN guest INTEGER NOT NULL DEFAULT 0 CHECK(guest IN (0,1))",
   "CREATE TABLE shared_expiries(path TEXT PRIMARY KEY,owner_id TEXT REFERENCES users(id),expires INTEGER NOT NULL,created INTEGER NOT NULL)",
   "CREATE INDEX shared_expiries_due_idx ON shared_expiries(expires)",
   "CREATE TABLE settings(name TEXT PRIMARY KEY,value TEXT NOT NULL)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=37').fetchone():
  apply_migration(37,[
   # The uploader picks a retention window per file rather than per account.
   "ALTER TABLE upload_sessions ADD COLUMN retain_seconds INTEGER NOT NULL DEFAULT 0 CHECK(retain_seconds>=0)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=38').fetchone():
  apply_migration(38,[
   # A schedule belongs to the principal that owns the scope, so a user can keep
   # their own history without an administrator in the loop.
   "CREATE TABLE snapshot_schedules(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),scope TEXT NOT NULL,interval_seconds INTEGER NOT NULL CHECK(interval_seconds>=3600),keep_count INTEGER NOT NULL CHECK(keep_count>=1),enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),last_run INTEGER NOT NULL DEFAULT 0,last_state TEXT,next_run INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL)",
   "CREATE UNIQUE INDEX snapshot_schedules_scope_idx ON snapshot_schedules(owner_id,scope)",
   "CREATE INDEX snapshot_schedules_due_idx ON snapshot_schedules(enabled,next_run)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=39').fetchone():
  apply_migration(39,[
   "ALTER TABLE upload_sessions ADD COLUMN guest_file_verifier TEXT",
   "CREATE TABLE guest_file_credentials(path TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),verifier TEXT NOT NULL,created INTEGER NOT NULL)",
   "CREATE INDEX guest_file_credentials_owner_idx ON guest_file_credentials(owner_id,path)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=40').fetchone():
  apply_migration(40,[
   "CREATE TABLE restore_requests(id TEXT PRIMARY KEY,target TEXT NOT NULL,snapshot_id TEXT NOT NULL,mode TEXT NOT NULL CHECK(mode IN ('restore','verify')),keyring_env TEXT NOT NULL,kek_env TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),detail TEXT NOT NULL DEFAULT '',owner TEXT,requested_by TEXT REFERENCES users(id),created INTEGER NOT NULL,started INTEGER,finished INTEGER,updated INTEGER NOT NULL)",
   "CREATE INDEX restore_requests_state_idx ON restore_requests(state,created)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=41').fetchone():
  apply_migration(41,[
   "ALTER TABLE users ADD COLUMN privacy_mode INTEGER NOT NULL DEFAULT 0 CHECK(privacy_mode IN (0,1))",
   "CREATE TABLE encrypted_vaults(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,salt BLOB NOT NULL,iterations INTEGER NOT NULL,check_nonce BLOB NOT NULL,check_ciphertext BLOB NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE TABLE encrypted_vault_items(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,name_nonce BLOB NOT NULL,name_ciphertext BLOB NOT NULL,plaintext_size INTEGER NOT NULL CHECK(plaintext_size>=0),chunk_size INTEGER NOT NULL CHECK(chunk_size>0),chunk_count INTEGER NOT NULL CHECK(chunk_count>0),ciphertext_size INTEGER NOT NULL DEFAULT 0 CHECK(ciphertext_size>=0),storage TEXT NOT NULL UNIQUE,state TEXT NOT NULL CHECK(state IN ('uploading','complete')),reservation_id TEXT,created INTEGER NOT NULL,updated INTEGER NOT NULL,expires INTEGER NOT NULL)",
   "CREATE INDEX encrypted_vault_items_owner_idx ON encrypted_vault_items(user_id,state,created)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=42').fetchone():
  apply_migration(42,[
   "CREATE TABLE shared_path_owners(path TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id),created INTEGER NOT NULL)",
   "CREATE INDEX shared_path_owners_owner_idx ON shared_path_owners(owner_id,path)",
   "INSERT OR IGNORE INTO shared_path_owners(path,owner_id,created) SELECT final_path,owner_id,updated FROM upload_sessions WHERE scope='shared' AND state='complete' AND final_path IS NOT NULL AND final_path<>''",
   "INSERT OR IGNORE INTO shared_path_owners(path,owner_id,created) SELECT path,owner_id,created FROM shared_expiries WHERE owner_id IS NOT NULL"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=43').fetchone():
  apply_migration(43,[
   "CREATE TABLE encrypted_vault_folders(id TEXT PRIMARY KEY,user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,name TEXT NOT NULL CHECK(length(name)>0 AND length(name)<=255),salt BLOB NOT NULL,iterations INTEGER NOT NULL,check_nonce BLOB NOT NULL,check_ciphertext BLOB NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL)",
   "CREATE UNIQUE INDEX encrypted_vault_folders_owner_name_idx ON encrypted_vault_folders(user_id,name COLLATE NOCASE)",
   "CREATE INDEX encrypted_vault_folders_owner_idx ON encrypted_vault_folders(user_id,updated,id)",
   "INSERT INTO encrypted_vault_folders(id,user_id,name,salt,iterations,check_nonce,check_ciphertext,created,updated) SELECT user_id,user_id,'개인 보안 폴더',salt,iterations,check_nonce,check_ciphertext,created,updated FROM encrypted_vaults",
   "ALTER TABLE encrypted_vault_items ADD COLUMN vault_id TEXT",
   "UPDATE encrypted_vault_items SET vault_id=user_id WHERE vault_id IS NULL",
   "CREATE INDEX encrypted_vault_items_vault_idx ON encrypted_vault_items(vault_id,state,created)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=44').fetchone():
  apply_migration(44,[
   # New vaults use envelope encryption: the passphrase-derived key wraps a
   # random data-encryption key, while legacy vaults keep the direct-key format.
   "ALTER TABLE encrypted_vault_folders ADD COLUMN crypto_version INTEGER NOT NULL DEFAULT 1 CHECK(crypto_version IN (1,2))",
   "ALTER TABLE encrypted_vault_folders ADD COLUMN key_nonce BLOB",
   "ALTER TABLE encrypted_vault_folders ADD COLUMN key_ciphertext BLOB"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=45').fetchone():
  apply_migration(45,[
   # Vault thumbnails are browser-generated ciphertext.  The server stores only
   # the encrypted payload size in the database; the encrypted bytes live beside
   # the encrypted file and are never passed to the normal media renderer.
   "ALTER TABLE encrypted_vault_items ADD COLUMN thumbnail_ciphertext_size INTEGER NOT NULL DEFAULT 0 CHECK(thumbnail_ciphertext_size>=0)"
  ])
 if not c.execute('SELECT 1 FROM schema_migrations WHERE version=46').fetchone():
  apply_migration(46,[
   "ALTER TABLE upload_sessions ADD COLUMN part_size INTEGER NOT NULL DEFAULT 0 CHECK(part_size>=0)"
  ])
 migrate_mutation_identities(c)
 rewrap_totp_credentials(c)
 return c
def _db():
 DB.parent.mkdir(parents=True,exist_ok=True)
 lock_fd=os.open(str(DB)+'.migration.lock',os.O_RDWR|os.O_CREAT,0o660)
 try:
  os.fchmod(lock_fd,0o600)
  fcntl.flock(lock_fd,fcntl.LOCK_EX)
  connection=_db_migrations()
  # The database contains password verifiers, session tokens and encrypted
  # authenticators. Keep the main file and SQLite sidecars private on the host.
  for candidate in (DB,Path(str(DB)+'-wal'),Path(str(DB)+'-shm')):
   try: os.chmod(candidate,0o600)
   except FileNotFoundError: pass
  return connection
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
 rc,error=_atomic_call('renameat2',ctypes.c_int(source_parent_fd),os.fsencode(source_name),
                       ctypes.c_int(target_parent_fd),os.fsencode(target_name),ctypes.c_uint(1))
 if rc==0:return
 if rc is None: raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',target_name)
 if error==errno.EEXIST: raise FileExistsError(target_name)
 if error in (errno.ENOSYS,errno.EINVAL,errno.EOPNOTSUPP): raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',target_name)
 raise OSError(error,os.strerror(error),target_name)
def link_fd_noreplace(fd, target_parent_fd, target_name):
 rc,error=_atomic_call('linkat',ctypes.c_int(-100),os.fsencode('/proc/self/fd/'+str(fd)),
                       ctypes.c_int(target_parent_fd),os.fsencode(target_name),ctypes.c_int(0x400))
 if rc==0:return
 if rc is None:raise OSError(errno.ENOTSUP,'descriptor-link-unsupported',target_name)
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
def reclaim_upload_destination(source, requested, expected_size, expected_digest, expected_device=None, expected_inode=None, retained=None, start=0, attempts=UPLOAD_PUBLISH_ATTEMPTS):
 """Publish under the first free candidate name, so a raced destination is never replaced."""
 for index in range(start,start+attempts):
  candidate=upload_candidate(requested,index)
  try:return publish_bound_upload(source,candidate,expected_size,expected_digest,expected_device,expected_inode,retained)
  except FileExistsError:continue
 raise FileExistsError(errno.EEXIST,'upload-destination-contended',os.fspath(requested))
def reconcile_scope_root(scope, owner_id, connection=None):
 """Map a stored upload scope back to its root during restart reconciliation.

 A team scope carries a folder id, not a user id, so it must not be resolved
 through the home tree.
 """
 if scope=='shared': return shared_root()
 if scope.startswith('team:'): return team_folder_root(scope[5:], connection)
 if scope.startswith('home:'): return home_root(scope[5:])
 return home_root(owner_id)
def reconcile_upload_sessions(c, now=None):
 now=int(time.time()) if now is None else now
 c.execute('BEGIN IMMEDIATE')
 try:
  # A completed rename may survive a crash after the finalizer's lease expires.
  # Reconcile it before expiry can turn that terminal claim into an expired session.
  for session in c.execute("SELECT u.id,u.owner_id,u.quota_owner_id,u.reservation_id,u.scope,u.total_bytes,u.final_path,u.artifact_bytes,u.artifact_sha256,u.generation,u.lease_token,u.lease_fence,p.source_device,p.source_inode FROM upload_sessions u LEFT JOIN upload_publications p ON p.upload_id=u.id WHERE u.state IN ('created','uploading') AND u.finalizing=1 AND (u.lease_token IS NULL OR u.lease_expires<=?)",(now,)).fetchall():
   root=reconcile_scope_root(session['scope'],session['owner_id'],c)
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
  for session in c.execute("SELECT id,owner_id,quota_owner_id,scope,total_bytes,reservation_id,expires,part_size FROM upload_sessions WHERE state IN ('created','uploading') AND expires>? AND (lease_token IS NULL OR lease_expires<=?)",(now,now)).fetchall():
   reservation=session['reservation_id']
   exists=reservation and c.execute('SELECT 1 FROM quota_reservations WHERE id=?',(reservation,)).fetchone()
   if not exists:
    reservation=secrets.token_hex(16)
    c.execute('INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)',(reservation,session['quota_owner_id'] or session['owner_id'],session['total_bytes'],now,session['expires']))
    c.execute('UPDATE upload_sessions SET reservation_id=? WHERE id=?',(reservation,session['id']))
   else: c.execute('UPDATE quota_reservations SET expires=? WHERE id=?',(session['expires'],reservation))
   root=reconcile_scope_root(session['scope'],session['owner_id'],c)
   part=internal_dir(root,'.uploads')/(session['id']+'.part');actual=0
   if int(session['part_size'] or 0)>0:
    if part.exists() and (part.is_symlink() or not part.is_file() or part.stat().st_size!=session['total_bytes']):raise ValueError('invalid-upload-part')
    received=upload_parallel_received(session,root)
    actual=sum(upload_parallel_expected(session,index)[1] for index in received)
   elif part.exists():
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
def mutation_root(actor_id, scope, connection=None):
 if scope=='shared': return shared_root()
 if scope=='home': return home_root(actor_id)
 if scope.startswith('team:'): return team_folder_root(scope[5:], connection)
 if scope.startswith('home:'): return home_root(scope[5:])
 raise PermissionError('권한이 없습니다')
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
 target=scoped_path(mutation_root(journal['actor_id'],journal['scope'],c),new_path)
 if not journal_identity_matches(journal,target): raise OSError('mutation-identity-conflict')
 metadata_rename_tx(c,actor,journal['scope'],old_path,new_path)
 c.execute("UPDATE media_assets SET path=?||substr(path,?) WHERE owner_id=? AND scope=? AND path LIKE ?",(new_path,len(old_path)+1,actor['id'],journal['scope'],old_path+'/%'))
 c.execute("UPDATE media_assets SET path=? WHERE owner_id=? AND scope=? AND path=?",(new_path,actor['id'],journal['scope'],old_path))
 if journal['scope']=='shared':
  c.execute("UPDATE shared_path_owners SET path=?||substr(path,?) WHERE path LIKE ?",(new_path,len(old_path)+1,old_path+'/%'))
  c.execute("UPDATE shared_path_owners SET path=? WHERE path=?",(new_path,old_path))
  c.execute("UPDATE guest_file_credentials SET path=?||substr(path,?) WHERE path LIKE ?",(new_path,len(old_path)+1,old_path+'/%'))
  c.execute("UPDATE guest_file_credentials SET path=? WHERE path=?",(new_path,old_path))
  c.execute("UPDATE shared_expiries SET path=?||substr(path,?) WHERE path LIKE ?",(new_path,len(old_path)+1,old_path+'/%'))
  c.execute("UPDATE shared_expiries SET path=? WHERE path=?",(new_path,old_path))
 audit_tx(c,actor['id'],'file.'+journal['operation'],new_path,{'mutation_id':journal['id']})
 c.execute("UPDATE mutation_journal SET state='committed',updated=? WHERE id=? AND state='prepared'",(int(time.time()),journal['id']))
def prepare_mutation(actor, scope, operation, old_path, new_path, root=None):
 ident=secrets.token_urlsafe(24); now=int(time.time()); root=root or mutation_root(actor['id'],scope)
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
   root=mutation_root(journal['actor_id'],journal['scope'],c)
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
   root=mutation_root(journal['actor_id'],journal['scope'],c)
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
def release_upload_claim(ident, owner_id, generation, token, fence, now=None):
 """Release one fenced finalizer claim so a contended publication stays retryable."""
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  changed=c.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",(now,ident,owner_id,generation,token,fence)).rowcount
  if changed:c.execute("UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",(now,ident))
  c.commit(); return bool(changed)
 finally:c.close()
def release_chunk_lease(ident, token, fence, now=None):
 """Drop a chunk lease whose write failed, so the client can retry immediately.

 Without this a disconnected or short write leaves the lease held for its full
 TTL and every retry answers 409 until it expires.
 """
 now=int(time.time()) if now is None else now; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  changed=c.execute("UPDATE upload_sessions SET lease_token=NULL,lease_expires=0,updated=? WHERE id=? AND lease_token=? AND lease_fence=?",(now,ident,token,fence)).rowcount
  c.commit(); return bool(changed)
 finally: c.close()
def initialize():
 with MUTATION_LOCK:
  ROOT.mkdir(parents=True,exist_ok=True); c=db()
  try:
   shared=shared_root(); homes=ROOT/'homes'
   shared.mkdir(exist_ok=True); homes.mkdir(exist_ok=True)
   row=c.execute('SELECT id FROM users LIMIT 1').fetchone()
   if not row:
    reserved={'.shnas.db','.shnas.db-wal','.shnas.db-shm','.shnas.db.migration.lock','shared','homes','.provisioning'}
    if any(p.name not in reserved for p in ROOT.iterdir()):
     raise RuntimeError('migration-required')
    valid_username(LEGACY_USER)
    uid=str(uuid.uuid4()); state='password_change_required' if LEGACY_USER=='admin' or LEGACY_PASSWORD=='admin' else 'active'
    c.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)',(uid,LEGACY_USER,'admin',pbkdf2(LEGACY_PASSWORD),default_quota('admin'),state,int(state!='active'),0,int(time.time())))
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
   reconcile_trash_journal(c)
  finally: c.close()
 apply_feature_environment()
 purge_expired_shared()
 sweep_encrypted_vaults()
 try:
  sweep_trash(); sweep_versions()
 except Exception: pass
 # Rebuild the generated Samba include so SMB matches the folder table even if a
 # folder was created while this service was down.
 sync_smb_team_shares()
 process_media_index_outbox()

def canonical_home(uid):
 if not isinstance(uid,str) or not uid or '/' in uid or '\\' in uid: raise ValueError('invalid-user-id')
 c=db(); row=c.execute('SELECT id FROM users WHERE id=?',(uid,)).fetchone(); c.close()
 if not row: raise FileNotFoundError('user-not-found')
 root=home_root(row['id']).resolve(); homes=(ROOT/'homes').resolve()
 if homes not in root.parents: raise ValueError('invalid-home')
 return root
def team_root():
 return internal_dir(ROOT,'teams')
def valid_group_name(name):
 if not isinstance(name,str) or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9 _.-]{0,63}',name): raise ValueError('invalid-group-name')
 return name
def user_group_ids(c, user_id):
 return [row['group_id'] for row in c.execute('SELECT group_id FROM group_members WHERE user_id=?',(user_id,)).fetchall()]
FOLDER_ACCESS_RANK={'read':1,'write':2,'manage':3}
def folder_access(user, folder_id):
 """Return the strongest access this principal holds: manage, write, read, or None.

 'manage' is write plus the right to invite others, so a member can run a shared
 folder without a server administrator doing it for them.
 """
 if not isinstance(folder_id,str) or not folder_id: return None
 c=db()
 try:
  folder=c.execute('SELECT id,created_by FROM team_folders WHERE id=?',(folder_id,)).fetchone()
  if not folder: return None
  # Administrative authority manages ACLs through the admin surface; it does
  # not implicitly grant content access. Browsing a team folder still requires
  # ownership, a direct grant, or membership in a granted group.
  if folder['created_by']==user['id']: return 'manage'
  grants=[row['access'] for row in c.execute(
   "SELECT access FROM folder_grants WHERE folder_id=? AND ((subject_kind='user' AND subject_id=?) OR "
   "(subject_kind='group' AND subject_id IN (SELECT group_id FROM group_members WHERE user_id=?)))",
   (folder_id,user['id'],user['id'])).fetchall()]
 finally: c.close()
 best=max((FOLDER_ACCESS_RANK.get(grant,0) for grant in grants),default=0)
 for name,rank in FOLDER_ACCESS_RANK.items():
  if rank==best: return name
 return None
def require_folder_manage(user, folder_id):
 if user['role']=='admin': return
 if folder_access(user,folder_id)!='manage': raise PermissionError('권한이 없습니다')
def group_is_manageable(user, group_id):
 """A group may be changed by its owner or by a server administrator."""
 if user['role']=='admin': return True
 c=db()
 try:
  row=c.execute('SELECT owner_id FROM groups WHERE id=?',(group_id,)).fetchone()
 finally: c.close()
 return bool(row and row['owner_id']==user['id'])
def team_folder_root(folder_id, connection=None):
 owned=connection is None
 c=db() if owned else connection
 try:
  row=c.execute('SELECT storage FROM team_folders WHERE id=?',(folder_id,)).fetchone()
 finally:
  if owned: c.close()
 if not row: raise PermissionError('권한이 없습니다')
 root=team_root()
 path=safe_path(row['storage'],root)
 if not path.is_dir() or path.is_symlink(): raise PermissionError('권한이 없습니다')
 return path
def require_folder_write(user, scope):
 """Reject a mutation against a team folder the principal may only read."""
 if not isinstance(scope,str) or not scope.startswith('team:'): return
 # 'manage' implies write, so a folder manager is never blocked from its contents.
 if folder_access(user,scope[5:]) not in ('write','manage'): raise PermissionError('권한이 없습니다')
GUEST_USERNAME='guest'
SHARED_TTL_MAX=int(os.environ.get('NAS_SHARED_TTL_MAX','86400'))
SHARED_TTL_DEFAULT=int(os.environ.get('NAS_SHARED_TTL_DEFAULT','1800'))
GUEST_FILE_RATE_LIMIT=max(1,int(os.environ.get('NAS_GUEST_FILE_RATE_LIMIT','5')))
GUEST_FILE_FAILED_MAX_KEYS=max(1,int(os.environ.get('NAS_GUEST_FILE_FAILED_MAX_KEYS','10000')))
GUEST_EDIT_GRANT_TTL=max(60,int(os.environ.get('NAS_GUEST_EDIT_GRANT_TTL','300')))
GUEST_FILE_FAILED={}; GUEST_FILE_FAILED_LOCK=threading.Lock()
def setting(name, default=''):
 c=db()
 try: row=c.execute('SELECT value FROM settings WHERE name=?',(name,)).fetchone()
 finally: c.close()
 return row['value'] if row else default
def set_setting(name, value):
 c=db()
 try:
  c.execute('INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value',(name,str(value)))
  c.commit()
 finally: c.close()
def guest_enabled():
 return setting('guest_access','0')=='1'
GUEST_ALLOWED_PATHS=frozenset({
 '/api/v2/me','/api/v2/logout','/api/v2/capabilities','/api/v2/security/policy',
 '/api/v2/shared/policy','/api/v2/files/list','/api/v2/files/download','/api/v2/files/preview',
 '/api/v2/files/thumbnail','/api/v2/files/document','/api/v2/files/archive-list',
 '/api/v2/files/archive-member',
 '/api/v2/files/guest-edit','/api/v2/files/office-session','/api/v2/files/office-save-as',
 '/api/v2/files/office-convert-save','/api/v2/files/hwp-session','/api/v2/files/text-session',
 '/api/v2/files/hwp-content','/api/v2/files/text-content','/api/v2/files/hwp-save',
 '/api/v2/files/text-save','/api/v2/files/hwp-save-as','/api/v2/files/text-save-as',
 '/api/v2/files/delete','/api/v2/files/mkdir','/api/v2/files/rename','/api/v2/files/move',
 '/api/v2/storage','/api/v2/info','/api/v2/version','/api/v2/trash',
 '/api/v2/uploads/resumable','/api/v2/uploads/resumable/complete'})
GUEST_ALLOWED_PREFIXES=('/api/v2/uploads/resumable/',)
def guest_may_call(path):
 return path in GUEST_ALLOWED_PATHS or path.startswith(GUEST_ALLOWED_PREFIXES)
def validate_guest_file_password(value):
 if not isinstance(value,str) or not re.fullmatch(r'\d{4}',value): raise ValueError('invalid-guest-file-password')
 return value
def guest_file_verifier(value):
 password=validate_guest_file_password(value)
 return hmac.new(SECRET,b'shNAS/guest-file-password/v1\0'+password.encode(),hashlib.sha256).hexdigest()
def guest_file_password_matches(verifier,value):
 try: expected=guest_file_verifier(value)
 except ValueError: return False
 return isinstance(verifier,str) and hmac.compare_digest(verifier,expected)
def prune_guest_file_failures(now):
 for key,attempts in list(GUEST_FILE_FAILED.items()):
  fresh=[stamp for stamp in attempts if now-stamp<RATE_WINDOW]
  if fresh:GUEST_FILE_FAILED[key]=fresh
  else:del GUEST_FILE_FAILED[key]
def guest_file_rate_limited(key,now):
 with GUEST_FILE_FAILED_LOCK:
  prune_guest_file_failures(now)
  return len(GUEST_FILE_FAILED.get(key,()))>=GUEST_FILE_RATE_LIMIT or (key not in GUEST_FILE_FAILED and len(GUEST_FILE_FAILED)>=GUEST_FILE_FAILED_MAX_KEYS)
def record_guest_file_failure(key,now):
 with GUEST_FILE_FAILED_LOCK:
  prune_guest_file_failures(now)
  if key not in GUEST_FILE_FAILED and len(GUEST_FILE_FAILED)>=GUEST_FILE_FAILED_MAX_KEYS:return False
  GUEST_FILE_FAILED.setdefault(key,[]).append(now)
  return True
def clear_guest_file_failures(key):
 with GUEST_FILE_FAILED_LOCK:GUEST_FILE_FAILED.pop(key,None)
def require_guest_file_password(user,scope,path,password,remote_ip):
 if not is_guest(user): return None
 if scope!='shared': raise PermissionError('guest-scope-forbidden')
 key=(remote_ip,path); now=int(time.time())
 if guest_file_rate_limited(key,now): raise PermissionError('guest-file-password-throttled')
 c=db()
 try: row=c.execute('SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?',(user['id'],path)).fetchone()
 finally:c.close()
 if not row or not guest_file_password_matches(row['verifier'],password):
  record_guest_file_failure(key,now); raise PermissionError('guest-file-password-invalid')
 clear_guest_file_failures(key); return row
def guest_edit_grant(user,scope,path,expires):
 sid=str(user['sid']) if 'sid' in user.keys() else ''
 payload='\0'.join((str(user['id']),sid,scope,path,str(int(expires))))
 mac=hmac.new(SECRET,b'shNAS/guest-edit-grant/v1\0'+payload.encode(),hashlib.sha256).hexdigest()
 return '%d.%s'%(int(expires),mac)
def guest_edit_grant_valid(user,scope,path,token,now=None):
 if not is_guest(user) or not isinstance(token,str): return False
 parts=token.split('.')
 if len(parts)!=2:return False
 try:expires=int(parts[0])
 except ValueError:return False
 now=int(time.time()) if now is None else now
 if expires<=now or expires>now+GUEST_EDIT_GRANT_TTL*2:return False
 return hmac.compare_digest(guest_edit_grant(user,scope,path,expires),token)
def inherit_guest_file_policy(user,scope,source_path,destination_path):
 """A guest-created copy keeps the source password and scheduled deletion."""
 if not is_guest(user):return
 if scope!='shared':raise PermissionError('guest-scope-forbidden')
 now=int(time.time());c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  credential=c.execute('SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?',(user['id'],source_path)).fetchone()
  expiry=c.execute('SELECT expires FROM shared_expiries WHERE owner_id=? AND path=?',(user['id'],source_path)).fetchone()
  if not credential or not expiry or int(expiry['expires'])<=now:
   c.rollback();raise PermissionError('guest-file-password-invalid')
  c.execute('INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,?)',(destination_path,user['id'],credential['verifier'],now))
  c.execute('INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?)',(destination_path,user['id'],int(expiry['expires']),now))
  c.commit()
 except Exception:
  if c.in_transaction:c.rollback()
  raise
 finally:c.close()
def is_guest(user):
 keys=user.keys() if hasattr(user,'keys') else user
 return bool(('guest' in keys and user['guest']) or user['username']==GUEST_USERNAME)
def clamp_shared_ttl(seconds):
 """Uploader-chosen lifetime for a shared file, bounded by the server maximum."""
 if seconds is None: return SHARED_TTL_DEFAULT
 if isinstance(seconds,bool) or not isinstance(seconds,int): raise ValueError('invalid-shared-ttl')
 if seconds<60 or seconds>SHARED_TTL_MAX: raise ValueError('invalid-shared-ttl')
 return seconds
def register_shared_expiry(owner_id, relative, seconds=None):
 """Schedule one shared path for deletion; a later upload replaces the entry."""
 ttl=clamp_shared_ttl(seconds); now=int(time.time()); c=db()
 try:
  c.execute('INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?) '
            'ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,expires=excluded.expires,created=excluded.created',
            (relative,owner_id,now+ttl,now))
  c.commit()
 finally: c.close()
 return now+ttl
def annotate_shared_expiry(rows):
 """Attach the pending deletion time to each shared entry that has one."""
 paths=[row['path'] for row in rows if not row['directory']]
 if not paths: return rows
 c=db()
 try:
  found={}
  for offset in range(0,len(paths),400):
   window=paths[offset:offset+400]
   placeholders=','.join('?'*len(window))
   for row in c.execute('SELECT path,expires FROM shared_expiries WHERE path IN (%s)'%placeholders,window):
    found[row['path']]=row['expires']
 finally: c.close()
 for row in rows:
  if row['path'] in found: row['expires']=found[row['path']]
 return rows
TRASH_TTL_DAYS=int(os.environ.get('NAS_TRASH_TTL_DAYS','30'))
VERSION_KEEP=int(os.environ.get('NAS_VERSION_KEEP','10'))
VERSION_TTL_DAYS=int(os.environ.get('NAS_VERSION_TTL_DAYS','90'))
def retention_policy():
 """Effective retention, with a stored override per setting. Zero disables one."""
 def value(name, fallback):
  raw=setting('retention:'+name,'')
  try: return max(0,int(raw)) if raw else fallback
  except ValueError: return fallback
 return {'trash_days':value('trash_days',TRASH_TTL_DAYS),
         'version_keep':value('version_keep',VERSION_KEEP),
         'version_days':value('version_days',VERSION_TTL_DAYS)}
def scope_root_for(scope, owner_id):
 """Resolve a stored scope string to its directory without a live session."""
 if scope=='shared': return shared_root()
 if isinstance(scope,str) and scope.startswith('team:'): return team_folder_root(scope[5:])
 return home_root(owner_id)
def sweep_trash(now=None):
 """Drop trash entries older than the retention window."""
 policy=retention_policy()
 if not policy['trash_days']: return 0
 now=int(time.time()) if now is None else now
 cutoff=now-policy['trash_days']*86400
 c=db()
 try: rows=c.execute('SELECT * FROM trash WHERE created<=?',(cutoff,)).fetchall()
 finally: c.close()
 removed=0
 for row in rows:
  try: root=scope_root_for(row['scope'],row['owner_id'])
  except (FileNotFoundError,ValueError,OSError): continue
  try:
   purge_from_trash({'id':row['owner_id'],'role':'user'},row['scope'],root,row); removed+=1
  except (FileNotFoundError,ValueError,OSError,PermissionError): continue
 return removed
def sweep_versions(now=None):
 """Keep the newest N versions of a path and drop anything past the window."""
 policy=retention_policy()
 now=int(time.time()) if now is None else now
 c=db()
 try: rows=c.execute('SELECT id,path,storage,owner_id,scope,created FROM versions ORDER BY owner_id,scope,path,created DESC').fetchall()
 finally: c.close()
 doomed=[]; seen={}
 for row in rows:
  key=(row['owner_id'],row['scope'],row['path'])
  seen[key]=seen.get(key,0)+1
  too_many=policy['version_keep'] and seen[key]>policy['version_keep']
  too_old=policy['version_days'] and row['created']<=now-policy['version_days']*86400
  if too_many or too_old: doomed.append(row)
 removed=0
 for row in doomed:
  try: root=scope_root_for(row['scope'],row['owner_id'])
  except (FileNotFoundError,ValueError,OSError): continue
  try: payload=scoped_path(root,row['storage'])
  except (ValueError,OSError): payload=None
  try:
   if payload is not None and payload.exists() and not payload.is_symlink():
    shutil.rmtree(payload) if payload.is_dir() else payload.unlink()
  except OSError: continue
  c=db()
  try: c.execute('DELETE FROM versions WHERE id=?',(row['id'],)); c.commit()
  finally: c.close()
  removed+=1
 if removed: invalidate_stored_bytes()
 return removed
def purge_expired_shared(now=None):
 """Delete shared uploads whose lifetime has run out. Returns how many went away."""
 now=int(time.time()) if now is None else now; root=shared_root(); removed=0; c=db()
 try:
  rows=c.execute('SELECT path FROM shared_expiries WHERE expires<=?',(now,)).fetchall()
 finally: c.close()
 for row in rows:
  try: target=scoped_path(root,row['path'])
  except (ValueError,OSError): target=None
  try:
   if target is not None and target.exists() and not target.is_symlink():
    if target.is_dir(): shutil.rmtree(target)
    else: target.unlink()
   removed+=1
  except OSError: continue
  c=db()
  try:
   c.execute('DELETE FROM shared_expiries WHERE path=?',(row['path'],))
   c.execute('DELETE FROM shared_path_owners WHERE path=? OR path LIKE ?',(row['path'],row['path']+'/%'))
   c.execute('DELETE FROM guest_file_credentials WHERE path=? OR path LIKE ?',(row['path'],row['path']+'/%' )); c.commit()
  finally: c.close()
 return removed
def ensure_guest_account():
 """Create the shared guest row on demand; it owns no home content of its own."""
 c=db()
 try:
  row=c.execute('SELECT * FROM users WHERE username=?',(GUEST_USERNAME,)).fetchone()
  if row: return row
  uid=str(uuid.uuid4())
  c.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,guest) '
            'VALUES(?,?,?,?,?,?,?,?,?,1)',
            (uid,GUEST_USERNAME,'user',pbkdf2(secrets.token_urlsafe(32)),0,'active',0,0,int(time.time())))
  c.commit()
  row=c.execute('SELECT * FROM users WHERE id=?',(uid,)).fetchone()
 finally: c.close()
 home_root(row['id']).mkdir(mode=0o700,parents=True,exist_ok=True)
 return row
def principal_root(user, scope='home'):
 if is_guest(user) and scope!='shared': raise PermissionError('guest-scope-forbidden')
 if scope=='home': return canonical_home(user['id'])
 if scope=='shared': return shared_root()
 if scope.startswith('home:') and user['role']=='admin': return canonical_home(scope[5:])
 if scope.startswith('team:'):
  if not folder_access(user,scope[5:]): raise PermissionError('권한이 없습니다')
  return team_folder_root(scope[5:])
 raise PermissionError('권한이 없습니다')
def scoped_path(root, raw=''): return safe_path(raw,root)
def usage(root):
 return sum(p.stat().st_size for p in root.rglob('*') if p.is_file() and not p.is_symlink())
def vault_usage(user_id):
 try:
  root=vault_root(user_id)
  return usage(root) if root.is_dir() and not root.is_symlink() else 0
 except (OSError,ValueError): return 0
def growth_size(path):
 return usage(path) if path.is_dir() else path.stat().st_size
# musl (Alpine) exports no renameat2/linkat wrapper, so fall back to the raw
# syscall rather than declaring atomic no-replace unsupported.
_SYSCALL_NUMBERS={'aarch64':{'renameat2':276,'linkat':37},
                  'x86_64':{'renameat2':316,'linkat':265},
                  'armv7l':{'renameat2':382,'linkat':330}}
def _atomic_call(name, *args):
 """Return (rc, errno) for one libc function, using its syscall if unwrapped."""
 try: libc=ctypes.CDLL(None,use_errno=True)
 except OSError: return None,errno.ENOTSUP
 fn=getattr(libc,name,None)
 if fn is not None:
  fn.restype=ctypes.c_int
  ctypes.set_errno(0)
  rc=fn(*args)
  return rc,(ctypes.get_errno() if rc else 0)
 number=_SYSCALL_NUMBERS.get(__import__('platform').machine(),{}).get(name)
 syscall=getattr(libc,'syscall',None)
 # No wrapper and no usable syscall entry point means we must fail closed.
 if number is None or syscall is None: return None,errno.ENOTSUP
 try: syscall.restype=ctypes.c_long
 except (AttributeError,TypeError): return None,errno.ENOTSUP
 ctypes.set_errno(0)
 try: rc=syscall(ctypes.c_long(number),*args)
 except (AttributeError,TypeError,ctypes.ArgumentError): return None,errno.ENOTSUP
 return (0 if rc==0 else -1),(ctypes.get_errno() if rc else 0)
def rename_noreplace(src, dst):
 rc,error=_atomic_call('renameat2',ctypes.c_int(-100),os.fsencode(src),ctypes.c_int(-100),os.fsencode(dst),ctypes.c_uint(1))
 if rc==0:return
 if rc is None: raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',os.fspath(dst))
 if error==errno.EEXIST:raise FileExistsError(dst)
 if error in (errno.ENOSYS,errno.EINVAL,errno.EOPNOTSUPP): raise OSError(errno.ENOTSUP,'atomic-no-replace-unsupported',os.fspath(dst))
 raise OSError(error,os.strerror(error),dst)

def cooperative_permissions(path):
 """Grant the shared group access so SMB and the web service can both write.

 Only the owner of an inode may chmod it. A file written over SMB belongs to that
 client's uid, so this service cannot change its mode; when the bits are already
 what we would set, that is not a failure and must not abort the caller. A genuine
 EPERM on a file that still lacks group access is reported, because then the two
 protocols really cannot cooperate on it.
 """
 paths=[path]
 if path.is_dir(): paths.extend(path.rglob('*'))
 for entry in paths:
  if entry.is_symlink():continue
  try: mode=stat.S_IMODE(entry.stat().st_mode)
  except OSError: continue
  wanted=mode|0o060|(0o010 if entry.is_dir() else 0)
  if wanted==mode: continue
  try: entry.chmod(wanted)
  except PermissionError:
   # Someone else owns it. Leave the inode alone rather than failing the request.
   continue
  except OSError: continue

def copy_noreplace(src, dst):
 if src.is_symlink() or (src.is_dir() and any(entry.is_symlink() for entry in src.rglob('*'))): raise ValueError('symlink-copy-forbidden')
 staging=Path(tempfile.mkdtemp(prefix='.shnas-copy-',dir=dst.parent))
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
 # Shared and team folders are pooled storage; neither is billed to one principal.
 if scope=='shared' or (isinstance(scope,str) and scope.startswith('team:')): return None
 uid=user['id'] if scope=='home' else scope[5:]
 c=db()
 try:
  owner=c.execute('SELECT * FROM users WHERE id=?',(uid,)).fetchone()
 finally: c.close()
 if not owner: raise FileNotFoundError('user-not-found')
 return owner
def mutation_boundary(user, scope, path, allow_root=False):
 root=principal_root(user,scope); require_folder_write(user,scope); target=scoped_path(root,path)
 if not allow_root and target==root.resolve(): raise ValueError('scope-root-mutation-forbidden')
 return root,target,quota_owner(user,scope)
def team_folder_quota(root):
 """Return the byte ceiling for the team folder that owns this path, or 0."""
 teams=team_root().resolve(); resolved=Path(root).resolve()
 if resolved==teams: return 0
 storage=resolved.relative_to(teams).parts[0] if teams in resolved.parents else ''
 if not storage: return 0
 c=db()
 try: row=c.execute('SELECT quota_bytes FROM team_folders WHERE storage=?',(storage,)).fetchone()
 finally: c.close()
 return int(row['quota_bytes']) if row else 0
TOTAL_QUOTA_BYTES=int(os.environ.get('NAS_TOTAL_QUOTA_BYTES',str(100*1024**3)))
TOTAL_USAGE_TTL=int(os.environ.get('NAS_TOTAL_USAGE_TTL','10'))
_TOTAL_USAGE={'stamp':0.0,'stored':0}
_TOTAL_LOCK=threading.Lock()
def stored_bytes(now=None):
 """Bytes on disk across every scope, recounted at most every few seconds.

 A full walk on each upload would dominate the request, so the figure is cached
 briefly; reservations are always added live on top of it.
 """
 now=time.time() if now is None else now
 with _TOTAL_LOCK:
  if now-_TOTAL_USAGE['stamp']<TOTAL_USAGE_TTL: return _TOTAL_USAGE['stored']
 stored=usage(ROOT)
 with _TOTAL_LOCK:
  _TOTAL_USAGE['stamp']=now; _TOTAL_USAGE['stored']=stored
 return stored
def invalidate_stored_bytes():
 """Force the next total to be recounted, after a publish or a delete."""
 with _TOTAL_LOCK: _TOTAL_USAGE['stamp']=0.0
def total_usage(now=None):
 """Stored bytes plus the space already promised to in-flight uploads."""
 c=db()
 try: reserved=c.execute('SELECT COALESCE(SUM(bytes),0) FROM quota_reservations').fetchone()[0]
 finally: c.close()
 return stored_bytes(now)+int(reserved or 0)
def storage_summary(user, scope):
 """Return one consistent capacity view for the requested storage scope.

 The physical filesystem and the logical quota are different things.  Keep both
 available in the response, while making ``used`` and ``free`` describe the
 scope the caller is currently browsing.  ``free`` is the effective amount that
 can be written after both the scope limit and the appliance limit are applied.
 """
 root=principal_root(user,scope)
 disk=shutil.disk_usage(root)
 physical_total=int(disk.total); physical_used=int(disk.used); physical_free=int(disk.free)
 appliance_total=min(physical_total,TOTAL_QUOTA_BYTES) if TOTAL_QUOTA_BYTES else physical_total
 appliance_used=total_usage() if TOTAL_QUOTA_BYTES else physical_used
 appliance_free=min(max(0,appliance_total-appliance_used),physical_free)
 appliance_policy='global-quota' if TOTAL_QUOTA_BYTES else 'physical'
 resolved=root.resolve()
 teams=team_root().resolve()
 quota_bytes=0
 quota_free=None
 if scope=='shared' or resolved==shared_root().resolve():
  used=appliance_used
  total=appliance_total
  free=appliance_free
  policy='global-unmetered'
 elif isinstance(scope,str) and scope.startswith('team:') and (resolved==teams or teams in resolved.parents):
  used=usage(root)
  quota_bytes=team_folder_quota(resolved)
  quota_free=max(0,quota_bytes-used) if quota_bytes else None
  total=quota_bytes or appliance_total
  free=min(quota_free,appliance_free) if quota_bytes else appliance_free
  policy='team-quota' if quota_bytes else 'team-unmetered'
 else:
  owner=quota_owner(user,scope)
  used=usage(root)+vault_usage(owner['id'])
  quota_bytes=int(owner['quota_bytes'] or 0)
  quota_free=max(0,quota_bytes-used) if quota_bytes else None
  total=quota_bytes or appliance_total
  free=min(quota_free,appliance_free) if quota_bytes else appliance_free
  policy='per-user-quota' if quota_bytes else 'home-unmetered'
 return {'v':1,'scope':scope,'total':int(total),'used':int(used),'free':int(free),
         'quota_bytes':int(quota_bytes),'quota_free_bytes':quota_free,'policy':policy,
         'physical_total':physical_total,'physical_used':physical_used,'physical_free':physical_free,
         'appliance':{'total':int(appliance_total),'used':int(appliance_used),'free':int(appliance_free),
                      'policy':appliance_policy}}
def check_quota(user, root, increase):
 # A server-wide ceiling applies to every scope, including the pooled ones, so no
 # combination of accounts and shared folders can outgrow the appliance budget.
 if TOTAL_QUOTA_BYTES:
  if total_usage()+increase>TOTAL_QUOTA_BYTES: raise OverflowError('appliance-quota-exceeded')
 if root.resolve()==shared_root().resolve(): return None # Shared is explicitly global and unmetered.
 # A team folder is pooled storage, so it is metered against the folder's own
 # ceiling instead of any one member's personal quota. Zero means unlimited.
 teams=team_root().resolve(); resolved=root.resolve()
 if resolved==teams or teams in resolved.parents:
  limit=team_folder_quota(resolved)
  if limit and usage(root)+increase>limit: raise OverflowError('folder-quota-exceeded')
  return None
 if user is None: return None
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  current=c.execute('SELECT quota_bytes,state FROM users WHERE id=?',(user['id'],)).fetchone()
  if not current or current['state']!='active': raise PermissionError('계정이 활성 상태가 아닙니다')
  now=int(time.time()); c.execute('DELETE FROM quota_reservations WHERE expires>0 AND expires<=?',(now,))
  used=usage(root)+(vault_usage(user['id']) if root.resolve()==home_root(user['id']).resolve() else 0); reserved=c.execute('SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?',(user['id'],)).fetchone()[0]
  if used+reserved+increase>current['quota_bytes']: raise OverflowError('quota-exceeded')
  rid=secrets.token_hex(16); c.execute('INSERT OR REPLACE INTO user_usage VALUES(?,?,?)',(user['id'],used,now)); c.execute('INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)',(rid,user['id'],increase,now,9223372036854775807)); c.commit(); return rid
 except:
  c.rollback(); raise
 finally: c.close()
def release_quota(reservation):
 if reservation:
  c=db(); c.execute('DELETE FROM quota_reservations WHERE id=?',(reservation,)); c.commit(); c.close()
def item(p,root):
 s=p.stat(); directory=p.is_dir()
 entry={'name':p.name,'path':rel(p,root),'directory':directory,'size':s.st_size,
        'modified':int(s.st_mtime),'revision':str(s.st_mtime_ns),
        'type':mimetypes.guess_type(p.name)[0] or 'application/octet-stream'}
 # Direct children only: a recursive count would walk the whole tree on every listing.
 if directory:
  try: entry['entries']=sum(1 for child in p.iterdir() if not child.name.startswith('.'))
  except OSError: entry['entries']=None
 return entry
LIST_PAGE_LIMIT=300
LIST_PAGE_TTL=90.0
LIST_PAGE_MAX_CURSORS=16
LIST_PAGE_CACHE={}
LIST_PAGE_LOCK=threading.Lock()
def list_directory_page(user_id,scope,root,directory,cursor='',limit=LIST_PAGE_LIMIT):
 limit=min(500,max(50,int(limit)));now=time.monotonic();path=rel(directory,root);token='';offset=0
 with LIST_PAGE_LOCK:
  expired=[key for key,value in LIST_PAGE_CACHE.items() if value['expires']<=now]
  for key in expired:LIST_PAGE_CACHE.pop(key,None)
  if cursor:
   match=re.fullmatch(r'([A-Za-z0-9_-]{20,128})\.(\d{1,9})',cursor)
   if not match:raise ValueError('invalid-list-cursor')
   token,raw_offset=match.groups();state=LIST_PAGE_CACHE.get(token)
   if not state or state['user_id']!=user_id or state['scope']!=scope or state['path']!=path:raise ValueError('invalid-list-cursor')
   entries=state['entries'];folders=state['folders'];offset=int(raw_offset);state['expires']=now+LIST_PAGE_TTL
  else:
   entries=[];folders=0
   with os.scandir(directory) as scan:
    for entry in scan:
     if entry.name.startswith('.'):continue
     try:is_directory=entry.is_dir(follow_symlinks=False)
     except OSError:continue
     folders+=int(is_directory);entries.append((not is_directory,entry.name.casefold(),entry.name,is_directory))
   entries.sort(key=lambda value:(value[0],value[1],value[2]));entries=[(value[2],value[3]) for value in entries]
   token=secrets.token_urlsafe(24)
   if len(LIST_PAGE_CACHE)>=LIST_PAGE_MAX_CURSORS:
    oldest=min(LIST_PAGE_CACHE,key=lambda key:LIST_PAGE_CACHE[key]['expires']);LIST_PAGE_CACHE.pop(oldest,None)
   LIST_PAGE_CACHE[token]={'user_id':user_id,'scope':scope,'path':path,'entries':entries,'folders':folders,'expires':now+LIST_PAGE_TTL}
 total=len(entries);page=entries[offset:offset+limit];rows=[]
 for name,_ in page:
  try:rows.append(item(directory/name,root))
  except (FileNotFoundError,OSError):continue
 next_offset=offset+len(page);next_cursor=f'{token}.{next_offset}' if next_offset<total else ''
 if not next_cursor:
  with LIST_PAGE_LOCK:LIST_PAGE_CACHE.pop(token,None)
 return rows,next_cursor,total,folders
def register_shared_owner_tx(c, owner_id, path, created=None):
 c.execute('INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created',
           (path,owner_id,int(time.time()) if created is None else int(created)))
def register_shared_owner(owner_id,path):
 c=db()
 try:
  register_shared_owner_tx(c,owner_id,path); c.commit()
 finally:c.close()
def register_shared_copy_owners(owner_id,source_path,destination_path):
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  source=c.execute('SELECT created FROM shared_path_owners WHERE path=? AND owner_id=?',(source_path,owner_id)).fetchone()
  if not source:raise PermissionError('shared-owner-required')
  register_shared_owner_tx(c,owner_id,destination_path)
  descendants=c.execute('SELECT path,created FROM shared_path_owners WHERE path LIKE ? AND owner_id=?',(source_path+'/%',owner_id)).fetchall()
  for row in descendants:
   register_shared_owner_tx(c,owner_id,destination_path+row['path'][len(source_path):],row['created'])
  c.commit()
 except Exception:
  c.rollback();raise
 finally:c.close()
def register_shared_tree_owner(owner_id,root,path):
 target=scoped_path(root,path); paths=[target]
 if target.is_dir():paths.extend(child for child in target.rglob('*') if not child.is_symlink())
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  now=int(time.time())
  for entry in paths:register_shared_owner_tx(c,owner_id,rel(entry,root),now)
  c.commit()
 except Exception:
  c.rollback();raise
 finally:c.close()
def require_shared_owner(user,scope,path,recursive=False):
 """Only the uploader (or an administrator) may mutate a Shared path."""
 if scope!='shared' or user['role']=='admin' or is_guest(user): return
 c=db()
 try:
  row=c.execute('SELECT owner_id FROM shared_path_owners WHERE path=?',(path,)).fetchone()
  if not row or row['owner_id']!=user['id']: raise PermissionError('shared-owner-required')
  if recursive:
   foreign=c.execute('SELECT 1 FROM shared_path_owners WHERE path LIKE ? AND owner_id<>? LIMIT 1',(path+'/%',user['id'])).fetchone()
   if foreign: raise PermissionError('shared-owner-required')
 finally:c.close()
def annotate_shared_owners(rows,viewer):
 paths=[row.get('path') for row in rows if row.get('path')]
 if not paths:return
 found={}
 c=db()
 try:
  for start in range(0,len(paths),400):
   window=paths[start:start+400]; placeholders=','.join('?' for _ in window)
   query=('SELECT o.path,o.owner_id,u.username,u.display_name,u.guest FROM shared_path_owners o '
          'JOIN users u ON u.id=o.owner_id WHERE o.path IN (%s)'%placeholders)
   for owner in c.execute(query,window):found[owner['path']]=owner
 finally:c.close()
 for row in rows:
  owner=found.get(row.get('path'))
  if owner:
   row['uploader']={'id':owner['owner_id'],'username':owner['username'],
                    'name':owner['display_name'] or owner['username'],'guest':bool(owner['guest'])}
   row['owned_by_me']=owner['owner_id']==viewer['id']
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
TOTP_PENDING_TTL=max(60,int(os.environ.get('NAS_TOTP_PENDING_TTL','600')))
def totp_available():
 try: _totp_keyring(); return True
 except (RuntimeError,SecretTamperedError): return False
def recovery_code_status(c,user_id):
 rows=c.execute('SELECT used FROM recovery_codes WHERE user_id=?',(user_id,)).fetchall()
 return len([row for row in rows if not row['used']]),len(rows)
def clear_totp(c,user_id):
 c.execute('UPDATE security_credentials SET totp_secret=NULL,totp_key_version=NULL,pending_totp_secret=NULL,pending_totp_key_version=NULL,totp_last_counter=-1,pending_created=0 WHERE user_id=?',(user_id,))
 c.execute('DELETE FROM recovery_codes WHERE user_id=?',(user_id,))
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
 nonce=secrets.token_bytes(12); aad=b'shNAS-totp-v2\0'+version.to_bytes(4,'big')
 return b'\x02'+version.to_bytes(4,'big')+nonce+_aesgcm(keys[version]).encrypt(nonce,bytes(secret),aad)
class SecretTamperedError(ValueError): pass
def unprotect_secret(secret, key_version=None):
 blob=bytes(secret)
 if len(blob)<1+4+12+16 or blob[0]!=2: raise SecretTamperedError('totp-secret-invalid')
 version=int.from_bytes(blob[1:5],'big')
 if key_version is not None and version!=int(key_version): raise SecretTamperedError('totp-key-version-mismatch')
 keys,_=_totp_keyring()
 if version not in keys: raise RuntimeError('totp-key-unavailable')
 aad=b'shNAS-totp-v2\0'+blob[1:5]
 try: return _aesgcm(keys[version]).decrypt(blob[5:17],blob[17:],aad)
 except Exception: raise SecretTamperedError('totp-secret-invalid')
def rewrap_totp_credentials(c):
 rows=c.execute('SELECT user_id,totp_secret,pending_totp_secret,totp_key_version,pending_totp_key_version FROM security_credentials WHERE totp_secret IS NOT NULL OR pending_totp_secret IS NOT NULL').fetchall()
 if not rows:return
 if not os.environ.get('NAS_TOTP_KEYRING'):
  if any((row['totp_secret'] is not None and row['totp_key_version'] is None) or (row['pending_totp_secret'] is not None and row['pending_totp_key_version'] is None) for row in rows): raise RuntimeError('totp-keyring-required-for-migration')
  return
 _,active=_totp_keyring(); pending=[]
 for row in rows:
  updates={}
  for column,version_column in (('totp_secret','totp_key_version'),('pending_totp_secret','pending_totp_key_version')):
   blob=row[column]
   if blob is None: continue
   version=row[version_column]
   if version is None: raise RuntimeError('totp-legacy-secret-unsupported')
   plaintext=unprotect_secret(blob,version)
   if version!=active:
    updates[column]=protect_secret(plaintext,active); updates[version_column]=active
  if updates: pending.append((row['user_id'],updates))
 if not pending:return
 c.execute('BEGIN IMMEDIATE')
 try:
  for user_id,updates in pending:
   if updates:
    assignments=','.join(name+'=?' for name in updates)
    c.execute('UPDATE security_credentials SET '+assignments+' WHERE user_id=?',(*updates.values(),user_id))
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
  # Dot-prefixed directories are internal storage (for example `.thumbs` and
  # `.uploads`) or hidden entries that are excluded from normal listings.  Do
  # not let their contents leak into recursive search results just because the
  # generated filename itself is not dot-prefixed.
  if p.is_symlink() or not p.is_file() or any(part.startswith('.') for part in p.relative_to(root).parts): continue
  text=''
  if query not in p.name.casefold() and p.stat().st_size<=262144:
   try:
    with p.open('rb') as stream:
     text=stream.read(262144).decode('utf-8','ignore').casefold()
   except OSError: continue
  if query in p.name.casefold() or query in text: found.append(item(p,root))
 return found
# ---- Office document editing (ONLYOFFICE Document Server) ----
# The document server fetches the file itself and posts the edited result back, so
# both directions need an authorization that is not a browser session cookie. A
# short-lived signed grant carries exactly one file for one principal.
OFFICE_PUBLIC_URL=os.environ.get('NAS_OFFICE_PUBLIC_URL','')
# Two different directions, so two different addresses. The browser loads the editor
# from the public URL; the document server calls us back on the callback base, which
# must resolve to the web tier from inside the container network.
OFFICE_INTERNAL_URL=os.environ.get('NAS_OFFICE_INTERNAL_URL','')
OFFICE_CALLBACK_BASE=os.environ.get('NAS_OFFICE_CALLBACK_BASE','')
OFFICE_JWT_SECRET=os.environ.get('NAS_OFFICE_JWT_SECRET','')
# What the document server can open, mapped to the editor it needs.
OFFICE_DOCUMENT_TYPES={'.docx':'word','.doc':'word','.odt':'word','.rtf':'word','.txt':'word',
                       '.xlsx':'cell','.xls':'cell','.ods':'cell','.csv':'cell',
                       '.pptx':'slide','.ppt':'slide','.odp':'slide'}
OFFICE_EDITABLE={'.docx','.xlsx','.pptx','.odt','.ods','.odp','.txt','.csv','.rtf'}
# ONLYOFFICE's conversion table is broader than the formats we open for editing.
# Keep this set output-only: accepting a format here must never widen the editor
# source allow-list above.
OFFICE_SAVE_AS_TYPES={
 '.bmp','.csv','.doc','.docm','.docx','.dot','.dotm','.dotx','.djvu','.epub','.fb2',
 '.fodt','.gif','.htm','.html','.jpg','.jpeg','.odt','.ods','.odp','.otp','.ott',
 '.pdf','.pdfa','.png','.pot','.potm','.potx','.pps','.ppsm','.ppsx','.ppt','.pptm',
 '.pptx','.rtf','.txt','.xls','.xlsb','.xlsm','.xlsx','.xlt','.xltm','.xltx','.xps',
}
OFFICE_IMAGE_OUTPUTS={'.bmp','.gif','.jpg','.jpeg','.png'}
OFFICE_CONVERSION_TIMEOUT=max(30,int(os.environ.get('NAS_OFFICE_CONVERSION_TIMEOUT','300')))
OFFICE_GRANT_TTL=max(60,int(os.environ.get('NAS_OFFICE_GRANT_TTL','3600')))
def office_enabled():
 return bool(OFFICE_PUBLIC_URL and OFFICE_JWT_SECRET and OFFICE_CALLBACK_BASE)
def office_document_type(name):
 return OFFICE_DOCUMENT_TYPES.get(PurePosixPath(name).suffix.lower())
def office_grant(owner_id, scope, path, expires, mode='edit'):
 """Sign one (principal, scope, path, mode) tuple so the document server can act on it."""
 payload='\0'.join((owner_id,scope,path,mode,str(expires)))
 mac=hmac.new(SECRET,b'shnas/office-grant/v1\0'+payload.encode(),hashlib.sha256).hexdigest()[:40]
 return '%d.%s.%s'%(expires,mode,mac)
def office_grant_valid(owner_id, scope, path, token, now=None):
 now=int(time.time()) if now is None else now
 if not isinstance(token,str): return None
 parts=token.split('.')
 if len(parts)!=3: return None
 try: expires=int(parts[0])
 except ValueError: return None
 mode=parts[1]
 if mode not in ('edit','view'): return None
 if expires<=now or expires>now+OFFICE_GRANT_TTL*2: return None
 if not hmac.compare_digest(office_grant(owner_id,scope,path,expires,mode),token): return None
 return mode
def load_user(uid):
 """One active account by id, for paths that authenticate with a grant not a cookie."""
 if not isinstance(uid,str) or not uid: return None
 c=db()
 try: row=c.execute('SELECT * FROM users WHERE id=?',(uid,)).fetchone()
 finally: c.close()
 if not row or row['state'] in ('disabled','retired'): return None
 return row
OFFICE_SAVE_MAX=int(os.environ.get('NAS_OFFICE_SAVE_MAX',str(512*1024*1024)))

# Conversion requests that contain the current browser-side HWP document need a
# short-lived URL that ONLYOFFICE can fetch from the web container. The bytes are
# kept outside the NAS tree and removed when the conversion request finishes.
OFFICE_SOURCE_ROOT=Path(os.environ.get('NAS_OFFICE_SOURCE_ROOT','/tmp/shnas-office-source'))
OFFICE_SOURCE_LOCK=threading.RLock()
OFFICE_SOURCE_FILES={}

# rhwp is self-hosted under /assets/vendor/rhwp.  The editor is deliberately
# separate from ONLYOFFICE: HWP/HWPX bytes never leave this origin, and the
# browser talks to the local Rust/WASM studio through its embed protocol.
HWP_SUFFIXES={'.hwp','.hwpx'}
HWP_NATIVE_SAVE_AS_SUFFIXES=HWP_SUFFIXES|{'.hml'}
HWP_CONVERSION_SUFFIXES={'.bmp','.docm','.docx','.dotm','.dotx','.epub','.fb2','.gif','.html','.htm',
                         '.jpg','.odt','.ott','.pdf','.pdfa','.png','.rtf','.txt'}
HWP_SAVE_AS_SUFFIXES=HWP_NATIVE_SAVE_AS_SUFFIXES|HWP_CONVERSION_SUFFIXES
TEXT_EDIT_SUFFIXES={'.txt','.text','.md','.log','.tsv','.json','.yml','.yaml',
                    '.xml','.ini','.conf','.js','.mjs','.ts','.py','.java','.c','.cc',
                    '.cpp','.h','.go','.rs','.rb','.php','.sh','.css','.html','.htm',
                    '.sql','.toml'}
HWP_SOURCE_MAX=int(os.environ.get('NAS_HWP_SOURCE_MAX',str(256*1024*1024)))
HWP_SAVE_MAX=int(os.environ.get('NAS_HWP_SAVE_MAX',str(512*1024*1024)))
TEXT_EDIT_MAX=int(os.environ.get('NAS_TEXT_EDIT_MAX',str(4*1024*1024)))
EDITOR_GRANT_TTL=max(60,int(os.environ.get('NAS_EDITOR_GRANT_TTL',str(3600))))
def editor_suffix(name): return PurePosixPath(name).suffix.lower()
def hwp_editable(name): return editor_suffix(name) in HWP_SUFFIXES
def text_editable(name): return editor_suffix(name) in TEXT_EDIT_SUFFIXES
def editor_grant(kind, owner_id, scope, path, expires, mode, mtime_ns, size):
 payload='\0'.join((kind,owner_id,scope,path,mode,str(expires),str(int(mtime_ns)),str(int(size))))
 mac=hmac.new(SECRET,b'shnas/'+kind.encode()+b'-grant/v1\0'+payload.encode(),hashlib.sha256).hexdigest()[:40]
 return '%d.%s.%d.%d.%s'%(expires,mode,int(mtime_ns),int(size),mac)
def editor_grant_valid(kind, owner_id, scope, path, token, now=None):
 now=int(time.time()) if now is None else now
 if not isinstance(token,str): return None
 parts=token.split('.')
 if len(parts)!=5: return None
 try: expires=int(parts[0]); mtime_ns=int(parts[2]); size=int(parts[3])
 except ValueError: return None
 mode=parts[1]
 if mode!='edit' or expires<=now or expires>now+EDITOR_GRANT_TTL*2 or mtime_ns<0 or size<0: return None
 expected=editor_grant(kind,owner_id,scope,path,expires,mode,mtime_ns,size)
 if not hmac.compare_digest(expected,token): return None
 return {'mode':mode,'mtime_ns':mtime_ns,'size':size,'expires':expires}
def editor_store_result(user, scope, root, target, payload, prefix='editor'):
 """Capture the old revision and atomically replace one edited file."""
 growth=max(0,len(payload)-target.stat().st_size)
 reservation=check_quota(user,root,growth)
 try:
  if not is_guest(user):
   try: capture_version(user,scope,root,target)
   except (ValueError,OSError): pass
  staging=internal_dir(root,'.uploads')/(prefix+'-'+secrets.token_urlsafe(18))
  fd=os.open(staging,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o660)
  try:
   with os.fdopen(fd,'wb') as handle:
    handle.write(payload); handle.flush(); os.fsync(handle.fileno())
  except BaseException:
   staging.unlink(missing_ok=True); raise
  try: os.replace(staging,target)
  except OSError:
   staging.unlink(missing_ok=True); raise
 finally: release_quota(reservation)
def office_fetch_result(url):
 """Download the edited document from the document server, size-capped.

 Only the configured document server host is accepted: the URL arrives inside a
 signed notice, but a signing key leak must not turn this into a fetch-anything
 primitive against the internal network.
 """
 parsed=urllib.parse.urlsplit(url)
 if parsed.scheme not in ('http','https'): raise ValueError('office-bad-result-url')
 allowed={urllib.parse.urlsplit(candidate).netloc
          for candidate in (OFFICE_INTERNAL_URL,OFFICE_PUBLIC_URL) if candidate}
 if parsed.netloc not in allowed: raise ValueError('office-bad-result-url')
 request=urllib.request.Request(url,method='GET')
 with urllib.request.urlopen(request,timeout=60) as response:
  payload=response.read(OFFICE_SAVE_MAX+1)
 if len(payload)>OFFICE_SAVE_MAX: raise ValueError('office-result-too-large')
 if not payload: raise ValueError('office-empty-result')
 return payload
def office_source_signature(ident,expires):
 return hmac.new(SECRET,b'shnas/office-source/v1\0'+('%s\0%d'%(ident,expires)).encode(),hashlib.sha256).hexdigest()[:40]
def office_publish_source(payload,suffix):
 """Publish one expiring conversion input to the internal web URL."""
 if not isinstance(payload,(bytes,bytearray)) or not payload: raise ValueError('office-empty-source')
 ident=secrets.token_urlsafe(24); expires=int(time.time())+600
 suffix=str(suffix).lower()
 if not suffix.startswith('.'): suffix='.'+suffix
 if suffix not in {'.hwp','.hwpx','.pdf'}: raise ValueError('office-invalid-source-type')
 OFFICE_SOURCE_ROOT.mkdir(mode=0o700,parents=True,exist_ok=True)
 path=OFFICE_SOURCE_ROOT/(ident+suffix)
 with path.open('xb') as handle:
  handle.write(payload); handle.flush(); os.fsync(handle.fileno())
 with OFFICE_SOURCE_LOCK:
  now=int(time.time())
  for old_ident,(old_path,old_expires) in list(OFFICE_SOURCE_FILES.items()):
   if old_expires<=now:
    OFFICE_SOURCE_FILES.pop(old_ident,None); old_path.unlink(missing_ok=True)
  OFFICE_SOURCE_FILES[ident]=(path,expires)
 token='%d.%s.%s'%(expires,ident,office_source_signature(ident,expires))
 base=OFFICE_CALLBACK_BASE.rstrip('/') or 'http://web:8080'
 return ident,'%s/api/v2/files/office-source?token=%s'%(base,urllib.parse.quote(token))
def office_remove_source(ident):
 with OFFICE_SOURCE_LOCK:
  entry=OFFICE_SOURCE_FILES.pop(ident,None)
 if entry: entry[0].unlink(missing_ok=True)
def office_source_path(token):
 if not isinstance(token,str): return None
 parts=token.split('.')
 if len(parts)!=3: return None
 try: expires=int(parts[0])
 except ValueError: return None
 ident=parts[1]
 if expires<=int(time.time()) or not re.fullmatch(r'[A-Za-z0-9_-]{20,80}',ident): return None
 if not hmac.compare_digest(parts[2],office_source_signature(ident,expires)): return None
 with OFFICE_SOURCE_LOCK:
  entry=OFFICE_SOURCE_FILES.get(ident)
 if not entry or entry[1]!=expires or not entry[0].is_file(): return None
 return entry[0]
def office_convert_bytes(payload,source_type,output_type,title):
 """Convert bytes through ONLYOFFICE's authenticated conversion service."""
 if not office_enabled(): raise OSError('office-disabled')
 source_type=str(source_type).lower().lstrip('.')
 output_type=str(output_type).lower().lstrip('.')
 if ('.'+output_type) not in OFFICE_SAVE_AS_TYPES:
  raise ValueError('office-invalid-output-type')
 if source_type not in {'hwp','hwpx','pdf'}: raise ValueError('office-invalid-source-type')
 converter_output='jpg' if output_type=='jpeg' else output_type
 ident,source_url=office_publish_source(payload,'.'+source_type)
 key=secrets.token_hex(16)
 request_body={'async':False,'filetype':source_type,'key':key,'outputtype':converter_output,
               'title':str(title)[:255],'url':source_url}
 if ('.'+output_type) in OFFICE_IMAGE_OUTPUTS:
  request_body['thumbnail']={'aspect':2,'first':True,'height':2400,'width':2400}
 request_body['token']=office_jwt(request_body)
 endpoint=OFFICE_INTERNAL_URL.rstrip('/')+'/converter?shardkey='+urllib.parse.quote(key,safe='')
 try:
  request=urllib.request.Request(endpoint,data=json.dumps(request_body).encode(),method='POST',
   headers={'Content-Type':'application/json','Accept':'application/json'})
  with urllib.request.urlopen(request,timeout=OFFICE_CONVERSION_TIMEOUT) as response:
   result=json.loads(response.read() or b'{}')
  if result.get('error') not in (None,0): raise OSError('office-convert-error')
  if result.get('endConvert') is not True or not isinstance(result.get('fileUrl'),str):
   raise TimeoutError('office-convert-timeout')
  return office_fetch_result(result['fileUrl'])
 except urllib.error.HTTPError as error:
  raise OSError('office-convert-http-%d'%error.code) from error
 except (urllib.error.URLError,TimeoutError) as error:
  if isinstance(error,TimeoutError): raise
  raise OSError('office-convert-unreachable') from error
 except (ValueError,TypeError,json.JSONDecodeError) as error:
  raise OSError('office-convert-invalid-result') from error
 finally:
  office_remove_source(ident)
def office_pptx_needs_normalization(source):
 """Detect the minimal PPTX packages that OnlyOffice cannot open.

 LibreOffice is lenient about a presentation with slides but no slide master,
 layout, or theme.  OnlyOffice expects those OOXML parts during its first slide
 recalculation and otherwise fails inside the client with an opaque "opening"
 error.  Read only the small package metadata files; normal presentations never
 go through the repair path.
 """
 if source.suffix.lower()!='.pptx': return False
 try:
  with zipfile.ZipFile(source) as package:
   names=set(package.namelist())
   presentation=package.read('ppt/presentation.xml')
   relationships=package.read('ppt/_rels/presentation.xml.rels')
 except (OSError,KeyError,RuntimeError,zipfile.BadZipFile,zipfile.LargeZipFile):
  return False
 master=any(name.startswith('ppt/slideMasters/') and name.endswith('.xml') for name in names)
 layout=any(name.startswith('ppt/slideLayouts/') and name.endswith('.xml') for name in names)
 theme=any(name.startswith('ppt/theme/') and name.endswith('.xml') for name in names)
 return (b'sldMasterIdLst' not in presentation or
         b'/slideMaster' not in relationships or not master or not layout or not theme)
def office_normalize_pptx(user, scope, root, target):
 """Repair a malformed PPTX once, before an edit session is handed out."""
 if not office_pptx_needs_normalization(target): return False
 if not docrender_enabled(): raise OSError('office-repair-unavailable')
 if target.stat().st_size>DOCRENDER_MAX_SOURCE: raise ValueError('office-repair-source-too-large')
 try:
  _,payload=docrender_call('/render/pptx','.pptx',target.read_bytes())
 except (ValueError,TimeoutError,OSError) as error:
  raise OSError('office-repair-failed') from error
 if not payload: raise OSError('office-repair-empty')
 if len(payload)>OFFICE_SAVE_MAX: raise ValueError('office-repair-result-too-large')
 office_store_result(user,scope,root,target,payload)
 invalidate_stored_bytes()
 return True
def office_store_result(user, scope, root, target, payload):
 """Keep the previous revision, then replace the file atomically."""
 growth=max(0,len(payload)-target.stat().st_size)
 reservation=check_quota(user,root,growth)
 try:
  if not is_guest(user):
   try: capture_version(user,scope,root,target)
   except (ValueError,OSError): pass
  staging=internal_dir(root,'.uploads')/('office-'+secrets.token_urlsafe(18))
  fd=os.open(staging,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o660)
  try:
   with os.fdopen(fd,'wb') as handle:
    handle.write(payload); handle.flush(); os.fsync(handle.fileno())
  except BaseException:
   staging.unlink(missing_ok=True); raise
  try: os.replace(staging,target)
  except OSError:
   staging.unlink(missing_ok=True); raise
 finally: release_quota(reservation)
def store_new_file(user, scope, root, destination, payload, prefix='editor-copy'):
 """Create a new file without ever replacing an existing destination."""
 reservation=check_quota(user,root,len(payload))
 staging=None
 try:
  staging=internal_dir(root,'.uploads')/(prefix+'-'+secrets.token_urlsafe(18))
  fd=os.open(staging,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o660)
  try:
   with os.fdopen(fd,'wb') as handle:
    handle.write(payload); handle.flush(); os.fsync(handle.fileno())
  except BaseException:
   staging.unlink(missing_ok=True); raise
  try: rename_noreplace(staging,destination)
  except BaseException:
   staging.unlink(missing_ok=True); raise
  cooperative_permissions(destination)
  invalidate_stored_bytes()
 finally:
  if staging is not None: staging.unlink(missing_ok=True)
  release_quota(reservation)
def office_editable(name):
 return PurePosixPath(name).suffix.lower() in OFFICE_EDITABLE
def office_session_key(scope, path, mtime, size):
 """A document key the editor can cache against. It must change when bytes change."""
 digest=hashlib.sha256(('\0'.join((scope,path,str(int(mtime)),str(int(size))))).encode()).hexdigest()
 return digest[:32]
def office_jwt(payload):
 """ONLYOFFICE authenticates its own traffic with HS256; it accepts no other scheme."""
 def segment(raw):
  return base64.urlsafe_b64encode(json.dumps(raw,separators=(',',':'),sort_keys=True).encode()).rstrip(b'=')
 head=segment({'alg':'HS256','typ':'JWT'}); body=segment(payload)
 signing=head+b'.'+body
 mac=hmac.new(OFFICE_JWT_SECRET.encode(),signing,hashlib.sha256).digest()
 return (signing+b'.'+base64.urlsafe_b64encode(mac).rstrip(b'=')).decode()
def office_jwt_payload(token):
 """Verify an inbound callback token and return its claims, or None."""
 if not isinstance(token,str) or token.count('.')!=2: return None
 head,body,signature=token.split('.')
 expected=base64.urlsafe_b64encode(
  hmac.new(OFFICE_JWT_SECRET.encode(),(head+'.'+body).encode(),hashlib.sha256).digest()).rstrip(b'=').decode()
 if not hmac.compare_digest(expected,signature): return None
 try: return json.loads(base64.urlsafe_b64decode(body+'='*(-len(body)%4)))
 except (ValueError,json.JSONDecodeError): return None
# ---- Document and exotic-image preview (docrender sidecar) ----
# Office, PSD, RAW and PostScript files are parsed by large third-party code with a
# long record of memory-safety issues, so that work runs in its own container with
# no data mount. The web tier posts bytes and stores the returned PDF or JPEG in a
# cache keyed by path, size and mtime, exactly like the thumbnail cache.
DOCRENDER_URL=os.environ.get('NAS_DOCRENDER_URL','').rstrip('/')
DOCRENDER_SECRET=os.environ.get('NAS_DOCRENDER_SECRET','')
DOCRENDER_MAX_SOURCE=int(os.environ.get('NAS_DOCRENDER_MAX_SOURCE',str(128*1024*1024)))
DOCRENDER_TIMEOUT=max(10,int(os.environ.get('NAS_DOCRENDER_TIMEOUT','150')))
# Suffix -> ('pdf'|'image'), meaning what the sidecar returns for it.
DOCRENDER_PDF_SUFFIXES={'.doc','.docx','.odt','.rtf','.dot','.dotx','.wps','.pages',
                        '.xls','.xlsx','.ods','.xlsm','.numbers',
                        '.ppt','.pptx','.odp','.pps','.ppsx','.key'}
DOCRENDER_IMAGE_SUFFIXES={'.psd','.psb','.ai','.eps','.ps','.xps','.ttf','.otf',
                          '.dng','.cr2','.cr3','.nef','.arw','.orf','.rw2','.raf',
                          '.pef','.srw','.dcr','.x3f','.tga','.pcx','.xcf','.dds',
                          '.exr','.hdr','.jp2','.j2k','.tif','.tiff','.heic','.heif'}
DOCRENDER_ARCHIVE_SUFFIXES={'.zip','.7z','.rar','.tar','.gz','.tgz','.bz2','.xz',
                            '.iso','.cab','.lzh','.cbz','.cbr'}
def docrender_enabled():
 return bool(DOCRENDER_URL and DOCRENDER_SECRET)
def docrender_kind(name):
 """What the sidecar can produce for this name, or None."""
 suffix=PurePosixPath(name).suffix.lower()
 if suffix in DOCRENDER_PDF_SUFFIXES: return 'pdf'
 if suffix in DOCRENDER_IMAGE_SUFFIXES: return 'image'
 return None
def docrender_cache_path(root, relative, stat_result, kind):
 digest=hashlib.sha256(('docrender\0'+relative+'\0'+str(stat_result.st_size)+'\0'
                        +str(stat_result.st_mtime_ns)+'\0'+kind).encode()).hexdigest()
 return internal_dir(root,'.previews')/(digest+('.pdf' if kind=='pdf' else '.jpg'))
def docrender_call(endpoint, suffix, payload):
 """One request to the sidecar. Returns (content_type, bytes)."""
 request=urllib.request.Request(DOCRENDER_URL+endpoint,data=payload,method='POST',
  headers={'Content-Type':'application/octet-stream','X-Docrender-Auth':DOCRENDER_SECRET,
           'X-Docrender-Suffix':suffix})
 try:
  with urllib.request.urlopen(request,timeout=DOCRENDER_TIMEOUT) as response:
   return response.headers.get('Content-Type',''),response.read()
 except urllib.error.HTTPError as error:
  detail=''
  try: detail=json.loads(error.read() or b'{}').get('error','')
  except (ValueError,json.JSONDecodeError): pass
  if error.code in (415,422): raise ValueError('preview-unsupported: '+str(detail)[:120])
  if error.code==504: raise TimeoutError('preview-timeout')
  raise OSError('preview-backend: %d %s'%(error.code,str(detail)[:120]))
 except urllib.error.URLError as error:
  raise OSError('preview-unreachable: %s'%(getattr(error,'reason','') or ''))

# ---- Full PDF tools (isolated Stirling-PDF engine) ----
PDF_ENGINE_URL=os.environ.get('NAS_PDF_ENGINE_URL','').rstrip('/')
PDF_ENGINE_TIMEOUT=max(30,int(os.environ.get('NAS_PDF_ENGINE_TIMEOUT','300')))
PDF_ENGINE_MAX_SOURCE=max(1024*1024,int(os.environ.get('NAS_PDF_ENGINE_MAX_SOURCE',str(512*1024*1024))))
PDF_ENGINE_MAX_OUTPUT=max(1024*1024,int(os.environ.get('NAS_PDF_ENGINE_MAX_OUTPUT',str(1024*1024*1024))))
PDF_ENGINE_QUEUE_WAIT=max(0,int(os.environ.get('NAS_PDF_ENGINE_QUEUE_WAIT','5')))
PDF_ENGINE_SLOTS=threading.BoundedSemaphore(max(1,int(os.environ.get('NAS_PDF_ENGINE_CONCURRENCY','2'))))
PDF_IMAGE_SUFFIXES={'.jpg','.jpeg','.png','.webp','.gif','.bmp','.tif','.tiff','.heic','.heif','.avif'}
PDF_DOCUMENT_SUFFIXES={'.doc','.docx','.odt','.rtf','.xls','.xlsx','.ods','.csv','.ppt','.pptx','.odp',
                       '.txt','.md','.html','.htm','.svg','.epub','.eml'}
# endpoint, minimum inputs, maximum inputs, accepted input kind, fallback output suffix
PDF_TOOL_RULES={
 'merge':('/api/v1/general/merge-pdfs',2,100,'pdf','.pdf'),
 'split':('/api/v1/general/split-pages',1,1,'pdf','.zip'),
 'remove_pages':('/api/v1/general/remove-pages',1,1,'pdf','.pdf'),
 'organize':('/api/v1/general/rearrange-pages',1,1,'pdf','.pdf'),
 'rotate':('/api/v1/general/rotate-pdf',1,1,'pdf','.pdf'),
 'crop':('/api/v1/general/crop',1,1,'pdf','.pdf'),
 'compress':('/api/v1/misc/compress-pdf',1,1,'pdf','.pdf'),
 'repair':('/api/v1/misc/repair',1,1,'pdf','.pdf'),
 'ocr':('/api/v1/misc/ocr-pdf',1,1,'pdf','.pdf'),
 'page_numbers':('/api/v1/misc/add-page-numbers',1,1,'pdf','.pdf'),
 'watermark':('/api/v1/security/add-watermark',1,1,'pdf','.pdf'),
 'protect':('/api/v1/security/add-password',1,1,'pdf','.pdf'),
 'unlock':('/api/v1/security/remove-password',1,1,'pdf','.pdf'),
 'sanitize':('/api/v1/security/sanitize-pdf',1,1,'pdf','.pdf'),
 'flatten':('/api/v1/misc/flatten',1,1,'pdf','.pdf'),
 'remove_blanks':('/api/v1/misc/remove-blanks',1,1,'pdf','.pdf'),
 'redact_text':('/api/v1/security/auto-redact',1,1,'pdf','.pdf'),
 'images_to_pdf':('/api/v1/convert/img/pdf',1,100,'image','.pdf'),
 'file_to_pdf':('/api/v1/convert/file/pdf',1,1,'document','.pdf'),
 'pdf_to_images':('/api/v1/convert/pdf/img',1,1,'pdf','.zip'),
 'pdf_to_word':('/api/v1/convert/pdf/word',1,1,'pdf','.docx'),
 'pdf_to_presentation':('/api/v1/convert/pdf/presentation',1,1,'pdf','.pptx'),
 'pdf_to_excel':('/api/v1/convert/pdf/xlsx',1,1,'pdf','.xlsx'),
 'pdf_to_markdown':('/api/v1/convert/pdf/markdown',1,1,'pdf','.md'),
 'pdf_to_pdfa':('/api/v1/convert/pdf/pdfa',1,1,'pdf','.pdf'),
 'extract_images':('/api/v1/misc/extract-images',1,1,'pdf','.zip'),
}
PDF_TOOL_CONTENT_SUFFIX={
 'application/pdf':'.pdf','application/zip':'.zip','application/x-zip-compressed':'.zip',
 'image/png':'.png','image/jpeg':'.jpg','image/webp':'.webp','text/markdown':'.md','text/plain':'.txt',
 'application/vnd.openxmlformats-officedocument.wordprocessingml.document':'.docx',
 'application/vnd.openxmlformats-officedocument.presentationml.presentation':'.pptx',
 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet':'.xlsx',
}
def pdf_engine_enabled():
 try:
  parsed=urllib.parse.urlsplit(PDF_ENGINE_URL)
  return parsed.scheme=='http' and bool(parsed.hostname)
 except ValueError:return False
def _pdf_pages(value, default='all'):
 text=str(value or default).strip().replace(' ','')
 if text=='all':return text
 if not text or len(text)>512 or not re.fullmatch(r'[1-9][0-9]*(?:-[1-9][0-9]*)?(?:,[1-9][0-9]*(?:-[1-9][0-9]*)?)*',text):
  raise ValueError('pdf-tool-invalid-pages')
 return text
def _pdf_bool(options,key,default=False):
 value=options.get(key,default)
 if not isinstance(value,bool):raise ValueError('pdf-tool-invalid-option')
 return value
def _pdf_int(options,key,default,minimum,maximum):
 value=options.get(key,default)
 if isinstance(value,bool):raise ValueError('pdf-tool-invalid-option')
 try:value=int(value)
 except (TypeError,ValueError):raise ValueError('pdf-tool-invalid-option')
 if value<minimum or value>maximum:raise ValueError('pdf-tool-invalid-option')
 return value
def _pdf_number(options,key,default,minimum,maximum):
 value=options.get(key,default)
 if isinstance(value,bool):raise ValueError('pdf-tool-invalid-option')
 try:value=float(value)
 except (TypeError,ValueError):raise ValueError('pdf-tool-invalid-option')
 if value<minimum or value>maximum:raise ValueError('pdf-tool-invalid-option')
 return value
def pdf_tool_fields(operation, options):
 """Map a small stable shNAS contract onto Stirling's versioned form fields."""
 if not isinstance(options,dict):raise ValueError('pdf-tool-invalid-option')
 allowed={
  'merge':{'toc'},'split':{'pages'},'remove_pages':{'pages'},'organize':{'pages','mode'},
  'rotate':{'angle'},'crop':set(),'compress':{'level','grayscale'},'repair':set(),
  'ocr':{'languages','deskew','clean','force'},'page_numbers':{'pages','position','start','text','size'},
  'watermark':{'text','opacity','rotation','size','color'},'protect':{'password'},'unlock':{'password'},
  'sanitize':{'metadata','links'},'flatten':{'forms_only'},'remove_blanks':{'white_percent'},
  'redact_text':{'text','regex','whole_word'},'images_to_pdf':{'fit','grayscale','auto_rotate'},
  'file_to_pdf':set(),'pdf_to_images':{'pages','format','dpi','grayscale'},
  'pdf_to_word':{'format'},'pdf_to_presentation':{'format'},'pdf_to_excel':{'pages'},
  'pdf_to_markdown':set(),'pdf_to_pdfa':{'format','strict'},'extract_images':{'format'},
 }
 if operation not in allowed or set(options)-allowed[operation]:raise ValueError('pdf-tool-invalid-option')
 if operation=='merge':return [('sortType','orderProvided'),('removeCertSign',True),('generateToc',_pdf_bool(options,'toc'))]
 if operation in ('split','remove_pages'):return [('pageNumbers',_pdf_pages(options.get('pages')))]
 if operation=='organize':
  mode=str(options.get('mode','CUSTOM'))
  modes={'CUSTOM','REVERSE_ORDER','DUPLEX_SORT','BOOKLET_SORT','ODD_EVEN_SPLIT','DUPLICATE'}
  if mode not in modes:raise ValueError('pdf-tool-invalid-option')
  return [('pageNumbers',_pdf_pages(options.get('pages'))),('customMode',mode)]
 if operation=='rotate':return [('angle',_pdf_int(options,'angle',90,0,270))]
 if operation=='crop':return [('autoCrop',True),('removeDataOutsideCrop',True)]
 if operation=='compress':
  return [('optimizeLevel',_pdf_int(options,'level',5,1,9)),('expectedOutputSize','25KB'),
          ('linearize',True),('normalize',False),('grayscale',_pdf_bool(options,'grayscale'))]
 if operation=='repair':return []
 if operation=='ocr':
  languages=options.get('languages',['eng','kor'])
  if not isinstance(languages,list) or not languages or len(languages)>4:raise ValueError('pdf-tool-invalid-option')
  languages=[str(v) for v in languages]
  if any(v not in {'eng','kor','jpn','chi_sim','deu','fra','por'} for v in languages):raise ValueError('pdf-tool-invalid-option')
  return [('languages',v) for v in languages]+[('deskew',_pdf_bool(options,'deskew',True)),
   ('clean',_pdf_bool(options,'clean')),('cleanFinal',False),
   ('ocrType','force-ocr' if _pdf_bool(options,'force') else 'skip-text'),('ocrRenderType','sandwich'),('removeImagesAfter',False)]
 if operation=='page_numbers':
  text=str(options.get('text','{n}'))
  if len(text)>80 or any(ord(c)<32 for c in text):raise ValueError('pdf-tool-invalid-option')
  return [('pageNumbers',_pdf_pages(options.get('pages'))),('pagesToNumber',_pdf_pages(options.get('pages'))),
          ('customMargin','medium'),('fontSize',_pdf_number(options,'size',12,6,72)),('fontType','helvetica'),
          ('fontColor','#000000'),('position',_pdf_int(options,'position',8,1,9)),
          ('startingNumber',_pdf_int(options,'start',1,0,1000000)),('customText',text)]
 if operation=='watermark':
  text=str(options.get('text','')).strip(); color=str(options.get('color','#707070'))
  if not text or len(text)>200 or any(ord(c)<32 for c in text) or not re.fullmatch(r'#[0-9A-Fa-f]{6}',color):raise ValueError('pdf-tool-invalid-option')
  return [('watermarkType','text'),('watermarkText',text),('alphabet','korean' if any(ord(c)>127 for c in text) else 'roman'),
          ('fontSize',_pdf_number(options,'size',30,6,144)),('rotation',_pdf_number(options,'rotation',45,-360,360)),
          ('opacity',_pdf_number(options,'opacity',0.35,0.05,1)),('widthSpacer',50),('heightSpacer',50),
          ('customColor',color),('convertPDFToImage',False)]
 if operation in ('protect','unlock'):
  password=str(options.get('password',''))
  if not password or len(password)>256 or any(ord(c)<32 for c in password):raise ValueError('pdf-tool-invalid-password')
  if operation=='unlock':return [('password',password)]
  return [('password',password),('ownerPassword',password),('keyLength',256),('preventAssembly',False),
          ('preventExtractContent',False),('preventExtractForAccessibility',False),('preventFillInForm',False),
          ('preventModify',False),('preventModifyAnnotations',False),('preventPrinting',False),('preventPrintingFaithful',False)]
 if operation=='sanitize':return [('removeJavaScript',True),('removeEmbeddedFiles',True),('removeXMPMetadata',_pdf_bool(options,'metadata')),('removeMetadata',_pdf_bool(options,'metadata')),('removeLinks',_pdf_bool(options,'links')),('removeFonts',False)]
 if operation=='flatten':return [('flattenOnlyForms',_pdf_bool(options,'forms_only',True)),('renderDpi',150)]
 if operation=='remove_blanks':return [('threshold',10),('whitePercent',_pdf_number(options,'white_percent',99.8,90,100))]
 if operation=='redact_text':
  text=str(options.get('text','')).strip()
  if not text or len(text)>1000 or any(ord(c)<32 and c not in '\n\t' for c in text):raise ValueError('pdf-tool-invalid-option')
  return [('listOfText',text),('useRegex',_pdf_bool(options,'regex')),('wholeWordSearch',_pdf_bool(options,'whole_word',True)),
          ('redactColor','#000000'),('customPadding',1),('convertPDFToImage',False)]
 if operation=='images_to_pdf':
  fit=str(options.get('fit','maintainAspectRatio'))
  if fit not in {'fillPage','fitDocumentToImage','maintainAspectRatio'}:raise ValueError('pdf-tool-invalid-option')
  return [('fitOption',fit),('colorType','greyscale' if _pdf_bool(options,'grayscale') else 'color'),('autoRotate',_pdf_bool(options,'auto_rotate',True))]
 if operation=='file_to_pdf':return []
 if operation=='pdf_to_images':
  fmt=str(options.get('format','jpeg'))
  if fmt not in {'png','jpeg','webp'}:raise ValueError('pdf-tool-invalid-option')
  return [('pageNumbers',_pdf_pages(options.get('pages'))),('imageFormat',fmt),('singleOrMultiple','multiple'),
          ('colorType','greyscale' if _pdf_bool(options,'grayscale') else 'color'),('dpi',_pdf_int(options,'dpi',150,72,600)),('includeAnnotations',True)]
 if operation=='pdf_to_word':
  fmt=str(options.get('format','docx'))
  if fmt not in {'docx','odt'}:raise ValueError('pdf-tool-invalid-option')
  return [('outputFormat',fmt)]
 if operation=='pdf_to_presentation':
  fmt=str(options.get('format','pptx'))
  if fmt not in {'pptx','odp'}:raise ValueError('pdf-tool-invalid-option')
  return [('outputFormat',fmt)]
 if operation=='pdf_to_excel':return [('pageNumbers',_pdf_pages(options.get('pages')))]
 if operation=='pdf_to_markdown':return []
 if operation=='pdf_to_pdfa':
  fmt=str(options.get('format','pdfa-2b'))
  if fmt not in {'pdfa-1','pdfa-2b','pdfa-3b'}:raise ValueError('pdf-tool-invalid-option')
  return [('outputFormat',fmt),('strict',_pdf_bool(options,'strict'))]
 if operation=='extract_images':
  fmt=str(options.get('format','png'))
  if fmt not in {'png','jpeg'}:raise ValueError('pdf-tool-invalid-option')
  return [('format',fmt)]
 raise ValueError('pdf-tool-unsupported')
def pdf_tool_accepts(kind, path):
 suffix=path.suffix.lower()
 return (kind=='pdf' and suffix=='.pdf') or (kind=='image' and suffix in PDF_IMAGE_SUFFIXES) or (kind=='document' and suffix in PDF_DOCUMENT_SUFFIXES)
def _pdf_form_value(value):
 if isinstance(value,bool):return b'true' if value else b'false'
 return str(value).encode('utf-8')
def pdf_engine_run(endpoint, sources, fields):
 """Stream a multipart request and response without loading large files in RAM."""
 if not pdf_engine_enabled():raise OSError('pdf-tool-unavailable')
 parsed=urllib.parse.urlsplit(PDF_ENGINE_URL)
 boundary='----shnas-'+secrets.token_hex(24)
 pieces=[]
 for name,value in fields:
  head=('--%s\r\nContent-Disposition: form-data; name="%s"\r\n\r\n'%(boundary,name)).encode()
  pieces.append((head,_pdf_form_value(value),b'\r\n'))
 for index,source in enumerate(sources):
  filename='input-%03d%s'%(index+1,source.suffix.lower())
  content_type=mimetypes.guess_type(filename)[0] or 'application/octet-stream'
  head=('--%s\r\nContent-Disposition: form-data; name="fileInput"; filename="%s"\r\nContent-Type: %s\r\n\r\n'%(boundary,filename,content_type)).encode()
  pieces.append((head,source,b'\r\n'))
 ending=('--%s--\r\n'%boundary).encode()
 length=len(ending)
 for head,payload,tail in pieces:length+=len(head)+(payload.stat().st_size if isinstance(payload,Path) else len(payload))+len(tail)
 connection=http.client.HTTPConnection(parsed.hostname,parsed.port or 80,timeout=PDF_ENGINE_TIMEOUT)
 if not PDF_ENGINE_SLOTS.acquire(timeout=PDF_ENGINE_QUEUE_WAIT):
  connection.close();raise OSError('pdf-tool-busy')
 result=None;completed=False
 try:
  target=(parsed.path.rstrip('/')+endpoint) or '/'
  connection.putrequest('POST',target)
  connection.putheader('Content-Type','multipart/form-data; boundary='+boundary)
  connection.putheader('Content-Length',str(length));connection.putheader('Accept','application/octet-stream, application/pdf, application/zip')
  connection.endheaders()
  for head,payload,tail in pieces:
   connection.send(head)
   if isinstance(payload,Path):
    fd=os.open(payload,os.O_RDONLY|os.O_NOFOLLOW)
    with os.fdopen(fd,'rb') as handle:
     while True:
      chunk=handle.read(1024*1024)
      if not chunk:break
      connection.send(chunk)
   else:connection.send(payload)
   connection.send(tail)
  connection.send(ending)
  response=connection.getresponse()
  content_type=(response.getheader('Content-Type') or 'application/octet-stream').split(';',1)[0].strip().lower()
  if response.status!=200:
   detail=response.read(65536).decode('utf-8','replace')
   try:detail=str(json.loads(detail).get('message') or json.loads(detail).get('error') or '')
   except (ValueError,json.JSONDecodeError):pass
   if response.status in (400,409,415,422):raise ValueError('pdf-tool-processing-failed:'+detail[:160])
   if response.status==413:raise OverflowError('pdf-tool-result-too-large')
   raise OSError('pdf-tool-backend-%d:%s'%(response.status,detail[:160]))
  announced=response.getheader('Content-Length')
  if announced and int(announced)>PDF_ENGINE_MAX_OUTPUT:raise OverflowError('pdf-tool-result-too-large')
  handle=tempfile.NamedTemporaryFile(prefix='shnas-pdf-result-',delete=False);result=Path(handle.name);total=0
  try:
   while True:
    chunk=response.read(1024*1024)
    if not chunk:break
    total+=len(chunk)
    if total>PDF_ENGINE_MAX_OUTPUT:raise OverflowError('pdf-tool-result-too-large')
    handle.write(chunk)
   handle.flush();os.fsync(handle.fileno())
  finally:handle.close()
  if not total:raise OSError('pdf-tool-empty-result')
  completed=True
  return result,content_type
 except (TimeoutError,__import__('socket').timeout) as error:
  raise TimeoutError('pdf-tool-timeout') from error
 except (ConnectionError,http.client.HTTPException,OSError) as error:
  if isinstance(error,(OverflowError,ValueError,TimeoutError)):raise
  raise OSError(str(error) or 'pdf-tool-unavailable') from error
 finally:
  connection.close()
  if result is not None and not completed:result.unlink(missing_ok=True)
  PDF_ENGINE_SLOTS.release()
def store_new_path(user, scope, root, destination, source, prefix='pdf-tool'):
 """Publish a generated temporary file under the normal quota/collision rules."""
 size=source.stat().st_size;reservation=check_quota(user,root,size);staging=None
 try:
  staging=internal_dir(root,'.uploads')/(prefix+'-'+secrets.token_urlsafe(18))
  out=os.open(staging,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o660)
  try:
   with os.fdopen(out,'wb') as writer, source.open('rb') as reader:
    shutil.copyfileobj(reader,writer,1024*1024);writer.flush();os.fsync(writer.fileno())
  except BaseException:staging.unlink(missing_ok=True);raise
  rename_noreplace(staging,destination);cooperative_permissions(destination);invalidate_stored_bytes()
 finally:
  if staging is not None:staging.unlink(missing_ok=True)
  release_quota(reservation)
# Formats the sidecar can turn into a listing thumbnail. A document shows its cover
# page, a layered or RAW image its composite: far more useful than a generic glyph.
DOCRENDER_TEXT_THUMB_SUFFIXES={'.txt','.md','.log','.csv','.tsv','.json','.yml','.yaml',
                                '.xml','.ini','.conf','.toml','.sql','.js','.mjs','.ts','.py',
                                '.java','.c','.cc','.cpp','.h','.hpp','.go','.rs','.rb','.php',
                                '.sh','.bash','.css','.html','.htm','.tex'}
DOCRENDER_THUMB_SUFFIXES=(DOCRENDER_PDF_SUFFIXES|DOCRENDER_IMAGE_SUFFIXES
                          |DOCRENDER_TEXT_THUMB_SUFFIXES|{'.pdf'})
def docrender_thumbnailable(name):
 return PurePosixPath(name).suffix.lower() in DOCRENDER_THUMB_SUFFIXES
def build_docrender_thumbnail(source, target):
 """Ask the sidecar for a listing-sized JPEG, staged then atomically replaced."""
 info=source.stat()
 if info.st_size>DOCRENDER_MAX_SOURCE: raise ValueError('preview-source-too-large')
 request=urllib.request.Request(DOCRENDER_URL+'/render/thumbnail',data=source.read_bytes(),
  method='POST',headers={'Content-Type':'application/octet-stream',
                         'X-Docrender-Auth':DOCRENDER_SECRET,
                         'X-Docrender-Suffix':source.suffix.lower(),
                         'X-Docrender-Edge':str(THUMBNAIL_EDGE)})
 try:
  with urllib.request.urlopen(request,timeout=DOCRENDER_TIMEOUT) as response:
   body=response.read()
 except urllib.error.HTTPError as error:
  if error.code in (415,422): raise ValueError('thumbnail-unsupported')
  if error.code==504: raise TimeoutError('thumbnail-timeout')
  raise OSError('thumbnail-backend-%d'%error.code)
 except urllib.error.URLError as error:
  raise OSError('thumbnail-unreachable')
 if not body: raise OSError('thumbnail-empty')
 handle=tempfile.NamedTemporaryFile(dir=target.parent,prefix='.thumb-',suffix='.jpg',delete=False)
 staged=Path(handle.name); handle.close()
 try:
  staged.write_bytes(body)
  os.chmod(staged,0o640)
  os.replace(staged,target)
  return target
 except Exception:
  staged.unlink(missing_ok=True)
  raise
def build_document_preview(source, target, kind):
 """Render one cached preview via the sidecar, staged then atomically replaced."""
 info=source.stat()
 if info.st_size>DOCRENDER_MAX_SOURCE: raise ValueError('preview-source-too-large')
 suffix=source.suffix.lower()
 endpoint='/render/pdf' if kind=='pdf' else '/render/image'
 _,body=docrender_call(endpoint,suffix,source.read_bytes())
 if not body: raise OSError('preview-empty')
 handle=tempfile.NamedTemporaryFile(dir=target.parent,prefix='.preview-',
                                    suffix=target.suffix,delete=False)
 staged=Path(handle.name); handle.close()
 try:
  staged.write_bytes(body)
  os.chmod(staged,0o640)
  os.replace(staged,target)
  return target
 except Exception:
  staged.unlink(missing_ok=True)
  raise
def archive_preview_entries(source):
 """Table of contents for an archive the local extractor cannot read."""
 info=source.stat()
 if info.st_size>DOCRENDER_MAX_SOURCE: raise ValueError('preview-source-too-large')
 _,body=docrender_call('/render/archive',source.suffix.lower(),source.read_bytes())
 try: parsed=json.loads(body or b'{}')
 except (ValueError,json.JSONDecodeError): raise OSError('preview-bad-response')
 return parsed.get('entries',[])
DUPLICATE_MAX_FILES=max(100,int(os.environ.get('NAS_DUPLICATE_MAX_FILES','50000')))
DUPLICATE_MIN_BYTES=max(1,int(os.environ.get('NAS_DUPLICATE_MIN_BYTES','4096')))
def find_duplicates(root, limit=200):
 """Group identical files by content, hashing only same-size candidates.

 Size is a free discriminator, so only files that already agree on length are
 ever read. That keeps a scan proportional to the duplicated bytes rather than
 to the whole tree.
 """
 by_size={}; scanned=0
 for entry in root.rglob('*'):
  if entry.is_symlink() or not entry.is_file(): continue
  if any(part.startswith('.') for part in entry.relative_to(root).parts): continue
  try: size=entry.stat().st_size
  except OSError: continue
  if size<DUPLICATE_MIN_BYTES: continue
  scanned+=1
  if scanned>DUPLICATE_MAX_FILES: break
  by_size.setdefault(size,[]).append(entry)
 groups=[]
 for size,candidates in sorted(by_size.items(),key=lambda pair:-pair[0]):
  if len(candidates)<2: continue
  digests={}
  for candidate in candidates:
   try:
    fd=os.open(candidate,os.O_RDONLY|os.O_NOFOLLOW)
    try: _,digest,_=descriptor_identity(fd)
    finally: os.close(fd)
   except OSError: continue
   digests.setdefault(digest,[]).append(candidate)
  for digest,matches in digests.items():
   if len(matches)<2: continue
   ordered=sorted(matches,key=lambda entry:(entry.stat().st_mtime,entry.as_posix()))
   groups.append({'digest':digest,'size':size,'count':len(ordered),
                  'reclaimable':size*(len(ordered)-1),
                  'paths':[rel(entry,root) for entry in ordered]})
   if len(groups)>=limit: return groups,scanned
 return groups,scanned
ARCHIVE_MAX_ENTRIES=max(1,int(os.environ.get('NAS_ARCHIVE_MAX_ENTRIES','20000')))
ARCHIVE_MAX_BYTES=int(os.environ.get('NAS_ARCHIVE_MAX_BYTES',str(20*1024**3)))
EXTRACT_MAX_ENTRIES=max(1,int(os.environ.get('NAS_EXTRACT_MAX_ENTRIES','20000')))
EXTRACT_MAX_BYTES=int(os.environ.get('NAS_EXTRACT_MAX_BYTES',str(20*1024**3)))
EXTRACT_MAX_RATIO=max(10,int(os.environ.get('NAS_EXTRACT_MAX_RATIO','200')))
def _extract_member_name(name):
 """Reject anything that would escape the destination (Zip Slip) or hide itself."""
 if not isinstance(name,str) or not name or '\0' in name: raise ValueError('invalid-archive-member')
 cleaned=name.replace('\\','/')
 if cleaned.startswith('/') or re.match(r'^[A-Za-z]:',cleaned): raise ValueError('invalid-archive-member')
 parts=[part for part in cleaned.split('/') if part not in ('','.')]
 if not parts or any(part=='..' or part.startswith('.') for part in parts): raise ValueError('invalid-archive-member')
 for part in parts: valid_name(part)
 return parts
# ---- Browsing inside an archive ----
# An archive behaves like a folder: a person steps into it, sees one level at a
# time, and pulls out a single file without unpacking the whole thing. Listing and
# member reads never write to the storage tree.
ARCHIVE_BROWSE_SUFFIXES={'.zip','.7z','.rar','.tar','.gz','.tgz','.bz2','.tbz2','.xz',
                         '.txz','.iso','.cab','.lzh','.cbz','.cbr','.jar','.war','.apk',
                         '.lz4','.zst','.arj','.z'}
# ZIP is read in-process because the standard library can seek to one member; the
# other formats go to the sidecar, which owns libarchive.
ARCHIVE_LOCAL_SUFFIXES={'.zip','.cbz','.jar','.war','.apk'}
ARCHIVE_MEMBER_MAX=int(os.environ.get('NAS_ARCHIVE_MEMBER_MAX',str(2*1024**3)))
def archive_browsable(name):
 return PurePosixPath(name).suffix.lower() in ARCHIVE_BROWSE_SUFFIXES
def archive_member_path(name):
 """Validate a member path for reading. Traversal and absolute paths are refused.

 Unlike extraction, a leading dot is allowed: a dotfile stored inside someone's
 archive is theirs to read, and nothing is written to the storage tree here.
 """
 if not isinstance(name,str) or not name or '\0' in name or len(name)>4096:
  raise ValueError('invalid-archive-member')
 cleaned=name.replace('\\','/')
 if cleaned.startswith('/') or re.match(r'^[A-Za-z]:',cleaned): raise ValueError('invalid-archive-member')
 parts=[part for part in cleaned.split('/') if part not in ('','.')]
 if not parts or any(part=='..' for part in parts): raise ValueError('invalid-archive-member')
 return parts
def archive_entries(source):
 """Every member of an archive as {name, directory, size, modified}."""
 suffix=source.suffix.lower()
 if suffix in ARCHIVE_LOCAL_SUFFIXES:
  rows=[]
  try:
   with zipfile.ZipFile(source) as archive:
    for info in archive.infolist():
     if len(rows)>=ARCHIVE_MAX_ENTRIES: break
     try: archive_member_path(info.filename)
     except ValueError: continue
     stamp=0
     try: stamp=int(time.mktime(tuple(info.date_time)+(0,0,-1)))
     except (ValueError,OverflowError): stamp=0
     rows.append({'name':info.filename.replace('\\','/').rstrip('/'),
                  'directory':info.is_dir(),'size':0 if info.is_dir() else info.file_size,
                  'modified':stamp,'encrypted':bool(info.flag_bits & 0x1)})
  except (zipfile.BadZipFile,OSError): raise ValueError('invalid-archive')
  return rows
 if not docrender_enabled(): raise OSError('preview-unavailable')
 return [{**row,'name':str(row.get('name','')).rstrip('/')}
         for row in archive_preview_entries(source)]
# One level of the tree, the way a folder listing works.
def archive_level(entries, prefix):
 """Direct children of prefix, with folders synthesised when only implied."""
 base=prefix.rstrip('/')
 depth=len([part for part in base.split('/') if part]) if base else 0
 folders={}; files={}
 for entry in entries:
  parts=[part for part in str(entry['name']).split('/') if part]
  if len(parts)<=depth: continue
  if base and parts[:depth]!=[part for part in base.split('/') if part]: continue
  head=parts[depth]
  if len(parts)==depth+1 and not entry.get('directory'):
   files[head]={'name':head,'path':'/'.join(parts),'directory':False,
                'size':int(entry.get('size') or 0),'modified':int(entry.get('modified') or 0),
                'encrypted':bool(entry.get('encrypted')),
                'type':mimetypes.guess_type(head)[0] or 'application/octet-stream'}
   continue
  folder=folders.setdefault(head,{'name':head,'path':'/'.join(parts[:depth+1]),
                                  'directory':True,'size':0,'modified':0,'entries':0})
  if len(parts)>depth+1 or not entry.get('directory'):
   if not entry.get('directory'):
    folder['size']+=int(entry.get('size') or 0)
    folder['entries']+=1
  folder['modified']=max(folder['modified'],int(entry.get('modified') or 0))
 ordered=sorted(folders.values(),key=lambda row:row['name'].casefold())
 ordered+=sorted(files.values(),key=lambda row:row['name'].casefold())
 return ordered
def read_archive_member(source, member, expected_size=None):
 """Bytes of one member. ZIP is read locally; other formats via the sidecar."""
 parts=archive_member_path(member)
 wanted='/'.join(parts)
 suffix=source.suffix.lower()
 if suffix in ARCHIVE_LOCAL_SUFFIXES:
  try:
   with zipfile.ZipFile(source) as archive:
    info=None
    for candidate in (wanted,wanted+'/'):
     try: info=archive.getinfo(candidate); break
     except KeyError: continue
    if info is None: raise FileNotFoundError('archive-member-missing')
    if info.is_dir(): raise ValueError('archive-member-is-directory')
    if info.flag_bits & 0x1: raise ValueError('archive-encrypted')
    if info.file_size>ARCHIVE_MEMBER_MAX: raise ValueError('archive-member-too-large')
    with archive.open(info) as handle:
     payload=handle.read(info.file_size+1)
    # A member that reports one size and delivers another is not trustworthy.
    if len(payload)!=info.file_size: raise ValueError('archive-member-size-mismatch')
    return wanted.split('/')[-1],payload
  except zipfile.BadZipFile: raise ValueError('invalid-archive')
 if not docrender_enabled(): raise OSError('preview-unavailable')
 if source.stat().st_size>DOCRENDER_MAX_SOURCE: raise ValueError('preview-source-too-large')
 encoded=base64.urlsafe_b64encode(wanted.encode()).rstrip(b'=').decode()
 headers={'Content-Type':'application/octet-stream',
          'X-Docrender-Auth':DOCRENDER_SECRET,
          'X-Docrender-Suffix':suffix,
          'X-Docrender-Member':encoded}
 # The listing size is asserted end to end: bsdtar matches a pattern rather than an
 # exact name, and a mismatch means more than one member came back.
 if expected_size is not None: headers['X-Docrender-Member-Size']=str(int(expected_size))
 request=urllib.request.Request(DOCRENDER_URL+'/render/member',data=source.read_bytes(),
  method='POST',headers=headers)
 try:
  with urllib.request.urlopen(request,timeout=DOCRENDER_TIMEOUT) as response:
   return wanted.split('/')[-1],response.read()
 except urllib.error.HTTPError as error:
  if error.code==413: raise ValueError('archive-member-too-large')
  if error.code==409: raise ValueError('archive-member-size-mismatch')
  if error.code in (415,422): raise FileNotFoundError('archive-member-missing')
  if error.code==504: raise TimeoutError('preview-timeout')
  raise OSError('preview-backend-%d'%error.code)
 except urllib.error.URLError: raise OSError('preview-unavailable')
def inspect_archive(source):
 """Measure an archive before writing a single byte of it."""
 with zipfile.ZipFile(source) as archive:
  members=[info for info in archive.infolist()]
  if len(members)>EXTRACT_MAX_ENTRIES: raise ValueError('archive-too-many-entries')
  total=0
  for info in members:
   if info.flag_bits & 0x1: raise ValueError('archive-encrypted')
   if info.is_dir(): continue
   _extract_member_name(info.filename)
   total+=info.file_size
   if total>EXTRACT_MAX_BYTES: raise ValueError('archive-too-large')
  compressed=sum(info.compress_size for info in members) or 1
  # A ratio far past normal compression means a zip bomb, not a real archive.
  if total//compressed>EXTRACT_MAX_RATIO and total>64*1024*1024: raise ValueError('archive-ratio-suspicious')
 return len(members),total
def extract_archive(user, scope, root, path):
 """Unpack a ZIP into a sibling folder named after it, never overwriting."""
 source=scoped_path(root,path)
 if source.is_symlink() or not source.is_file(): raise FileNotFoundError('not-found')
 if source.suffix.lower()!='.zip': raise ValueError('unsupported-archive')
 require_folder_write(user,scope)
 try: count,total=inspect_archive(source)
 except zipfile.BadZipFile: raise ValueError('invalid-archive')
 reservation=check_quota(user,root,total)
 base=source.parent; stem=source.stem or 'archive'
 destination=base/valid_name(stem)
 suffix=1
 while destination.exists():
  destination=base/valid_name('%s (%d)'%(stem,suffix)); suffix+=1
  if suffix>999: release_quota(reservation); raise FileExistsError('destination-exists')
 staging=Path(tempfile.mkdtemp(prefix='.shnas-extract-',dir=base))
 written=0
 try:
  with zipfile.ZipFile(source) as archive:
   for info in archive.infolist():
    parts=_extract_member_name(info.filename)
    target=staging.joinpath(*parts)
    if info.is_dir():
     target.mkdir(mode=0o770,parents=True,exist_ok=True); continue
    target.parent.mkdir(mode=0o770,parents=True,exist_ok=True)
    with archive.open(info) as reader, target.open('xb') as writer:
     while True:
      chunk=reader.read(1024*256)
      if not chunk: break
      written+=len(chunk)
      if written>EXTRACT_MAX_BYTES: raise ValueError('archive-too-large')
      writer.write(chunk)
  rename_noreplace(staging,destination)
  staging=None
 except Exception:
  if staging is not None: shutil.rmtree(staging,ignore_errors=True)
  release_quota(reservation); raise
 finally:
  if staging is not None: shutil.rmtree(staging,ignore_errors=True)
 cooperative_permissions(destination)
 if scope=='shared':register_shared_tree_owner(user['id'],root,rel(destination,root))
 release_quota(reservation); invalidate_stored_bytes()
 c=db()
 try:
  audit_tx(c,user['id'],'file.extract',rel(source,root),{'scope':scope,'entries':count,'bytes':written}); c.commit()
 finally: c.close()
 return {'path':rel(destination,root),'entries':count,'bytes':written}
def collect_archive_entries(root, paths):
 """Resolve requested paths into (arcname, file) pairs inside the scope."""
 if not isinstance(paths,list) or not paths or len(paths)>ARCHIVE_MAX_ENTRIES: raise ValueError('invalid-archive-selection')
 entries=[]; total=0; seen=set()
 for raw in paths:
  target=scoped_path(root,str(raw))
  if target.is_symlink() or not target.exists(): raise FileNotFoundError('archive-entry-missing')
  base=target.parent
  candidates=[target] if target.is_file() else sorted(target.rglob('*'))
  if target.is_dir():
   # Keep empty directories so a folder selection round-trips faithfully.
   marker=target.relative_to(base).as_posix()+'/'
   if marker not in seen:
    seen.add(marker); entries.append((marker,None))
  for candidate in candidates:
   if candidate.is_symlink(): continue
   relative=candidate.relative_to(base)
   if any(part.startswith('.') for part in relative.parts): continue
   if candidate.is_dir():
    name=relative.as_posix()+'/'
    if name in seen: continue
    seen.add(name); entries.append((name,None)); continue
   if not candidate.is_file(): continue
   name=relative.as_posix()
   if name in seen: continue
   seen.add(name)
   total+=candidate.stat().st_size
   if len(entries)>=ARCHIVE_MAX_ENTRIES: raise ValueError('archive-too-many-entries')
   if total>ARCHIVE_MAX_BYTES: raise ValueError('archive-too-large')
   entries.append((name,candidate))
 if not entries: raise ValueError('invalid-archive-selection')
 return entries
SMART_WARN_REALLOCATED=int(os.environ.get('NAS_SMART_WARN_REALLOCATED','1'))
SMART_WARN_PENDING=int(os.environ.get('NAS_SMART_WARN_PENDING','1'))
SMART_WARN_TEMPERATURE=int(os.environ.get('NAS_SMART_WARN_TEMPERATURE','55'))
STORAGE_WARN_PERCENT=int(os.environ.get('NAS_STORAGE_WARN_PERCENT','90'))
def smart_alerts(now=None, window=None):
 """Turn the newest SMART observation per device into explicit warnings."""
 now=int(time.time()) if now is None else now
 window=int(os.environ.get('NAS_SMART_STALE',str(7*86400))) if window is None else window
 c=db()
 try:
  rows=c.execute('SELECT device,observed,payload FROM smart_observations ORDER BY device,observed DESC').fetchall()
 finally: c.close()
 latest={}
 for row in rows:
  if row['device'] not in latest: latest[row['device']]=row
 alerts=[]
 for device,row in sorted(latest.items()):
  try: payload=json.loads(row['payload'])
  except (TypeError,json.JSONDecodeError): payload={}
  reasons=[]
  health=str(payload.get('health','')).lower()
  if health and health not in ('passed','ok','healthy'): reasons.append({'code':'smart-health','value':health})
  for key,threshold,code in (('reallocated_sectors',SMART_WARN_REALLOCATED,'smart-reallocated'),
                             ('pending_sectors',SMART_WARN_PENDING,'smart-pending')):
   value=payload.get(key)
   if isinstance(value,int) and value>=threshold: reasons.append({'code':code,'value':value})
  temperature=payload.get('temperature')
  if isinstance(temperature,int) and temperature>=SMART_WARN_TEMPERATURE:
   reasons.append({'code':'smart-temperature','value':temperature})
  if now-int(row['observed'])>window: reasons.append({'code':'smart-stale','value':int(row['observed'])})
  if reasons: alerts.append({'device':device,'observed':int(row['observed']),'reasons':reasons})
 return alerts
ADVISOR_IDLE_ADMIN_DAYS=max(1,int(os.environ.get('NAS_ADVISOR_IDLE_ADMIN_DAYS','90')))
def security_advisor(now=None):
 """Self-audit the appliance the way Synology's Security Advisor does.

 Every check reads state we already track, so the report costs one pass over the
 user table plus a few settings lookups. Severity drives the ordering in the UI.
 """
 now=int(time.time()) if now is None else now
 findings=[]
 def report(code,severity,detail=None):
  findings.append({'code':code,'severity':severity,'detail':detail or {}})
 c=db()
 try:
  users=c.execute("SELECT id,username,role,state,guest,password_changed,last_seen FROM users").fetchall()
  totp={row['user_id'] for row in c.execute('SELECT user_id FROM security_credentials WHERE totp_secret IS NOT NULL').fetchall()}
  weak=c.execute('SELECT count(*) FROM users WHERE state=?',('password_change_required',)).fetchone()[0]
  dav=c.execute('SELECT count(*) FROM dav_passwords WHERE revoked=0').fetchone()[0]
  stale_shares=c.execute('SELECT count(*) FROM shares WHERE revoked=0 AND expires=0 AND upload_only=0').fetchone()[0]
  open_shares=c.execute('SELECT count(*) FROM shares WHERE revoked=0 AND password_verifier IS NULL AND (expires=0 OR expires>?)',(now,)).fetchone()[0]
 finally: c.close()
 admins=[row for row in users if row['role']=='admin' and row['state']!='retired']
 humans=[row for row in users if not row['guest']]
 if weak: report('default-password','critical',{'accounts':weak})
 no_totp=[row['username'] for row in admins if row['id'] not in totp]
 if no_totp: report('admin-without-2fa','warning',{'accounts':no_totp[:10],'count':len(no_totp)})
 idle=[row['username'] for row in admins
       if row['last_seen'] and row['last_seen']<now-ADVISOR_IDLE_ADMIN_DAYS*86400]
 if idle: report('idle-admin','warning',{'accounts':idle[:10],'days':ADVISOR_IDLE_ADMIN_DAYS})
 if len([row for row in admins if row['state']=='active'])>max(1,len(humans)//2) and len(humans)>2:
  report('too-many-admins','warning',{'admins':len([row for row in admins if row['state']=='active']),'users':len(humans)})
 if guest_enabled(): report('guest-enabled','notice',{})
 if SECRET==b'dev-secret-change-me': report('default-secret','critical',{})
 if PASSWORD_MIN_LENGTH<8: report('weak-password-policy','warning',{'min_length':PASSWORD_MIN_LENGTH})
 if not PASSWORD_MAX_AGE: report('no-password-expiry','notice',{})
 policy=retention_policy()
 if not policy['trash_days']: report('trash-never-purged','notice',{})
 if stale_shares: report('shares-without-expiry','notice',{'count':stale_shares})
 if open_shares: report('shares-without-password','notice',{'count':open_shares})
 if feature_enabled('webdav') and not dav: report('webdav-without-credentials','notice',{})
 rank={'critical':0,'warning':1,'notice':2}
 findings.sort(key=lambda entry:(rank.get(entry['severity'],3),entry['code']))
 counts={level:sum(1 for entry in findings if entry['severity']==level) for level in ('critical','warning','notice')}
 score=max(0,100-counts['critical']*25-counts['warning']*10-counts['notice']*3)
 return {'v':1,'checked':now,'score':score,'counts':counts,'findings':findings}
# ---- Disk inventory ----
# A NAS is expected to say what it is standing on. Everything here is read from
# /sys/block and /proc/self/mounts, so no privileged container, no host binary and
# no write path is involved: the worst a bug can do is report a wrong number.
SECTOR_BYTES=512
DISK_FILESYSTEMS={'ext2','ext3','ext4','xfs','btrfs','zfs','f2fs','vfat','exfat','ntfs','jfs','reiserfs'}
def _sys_text(path):
 try: return path.read_text().strip()
 except OSError: return ''
def _sys_int(path):
 raw=_sys_text(path)
 try: return int(raw)
 except ValueError: return None
def block_devices(sysroot=Path('/sys/block')):
 """Physical disks with their partitions, size, rotation and I/O counters."""
 disks=[]
 try: names=sorted(entry.name for entry in sysroot.iterdir())
 except OSError: return disks
 for name in names:
  # Loop, ram and device-mapper nodes are not disks anybody manages from here.
  # An md array is kept: on a RAID box that is the disk people care about.
  if name.startswith(('loop','ram','zram','dm-')): continue
  base=sysroot/name
  sectors=_sys_int(base/'size')
  if not sectors: continue
  device=base/'device'
  model=' '.join((_sys_text(device/'vendor')+' '+_sys_text(device/'model')).split())
  partitions=[]
  try: children=sorted(entry.name for entry in base.iterdir() if entry.name.startswith(name) and (entry/'partition').exists())
  except OSError: children=[]
  for child in children:
   child_sectors=_sys_int(base/child/'size') or 0
   partitions.append({'name':child,'size':child_sectors*SECTOR_BYTES})
  counters=_sys_text(base/'stat').split()
  io=None
  if len(counters)>=7:
   try: io={'read_bytes':int(counters[2])*SECTOR_BYTES,'write_bytes':int(counters[6])*SECTOR_BYTES}
   except ValueError: io=None
  disks.append({'name':name,'model':model or None,'size':sectors*SECTOR_BYTES,
                'rotational':_sys_text(base/'queue'/'rotational')=='1',
                'removable':_sys_text(base/'removable')=='1',
                'read_only':_sys_text(base/'ro')=='1',
                'partitions':partitions,'io':io})
 return disks
def mounted_filesystems(mounts=Path('/proc/self/mounts')):
 """Real filesystems with usage, one row per device, deepest mount point wins."""
 try: lines=mounts.read_text().splitlines()
 except OSError: return []
 seen={}
 for line in lines:
  parts=line.split()
  if len(parts)<3: continue
  source,target,kind=parts[0],parts[1].replace('\\040',' '),parts[2]
  if kind not in DISK_FILESYSTEMS or not source.startswith('/dev/'): continue
  # A bind mount repeats the same device; keep the shortest target, which is the
  # real mount rather than a file injected into the container.
  previous=seen.get(source)
  if previous and len(previous['target'])<=len(target): continue
  seen[source]={'source':source,'target':target,'kind':kind}
 rows=[]
 for entry in sorted(seen.values(),key=lambda row:row['source']):
  try: usage=shutil.disk_usage(entry['target'])
  except OSError: continue
  percent=round(usage.used/usage.total*100,1) if usage.total else 0.0
  rows.append({'device':entry['source'],'mount':entry['target'],'filesystem':entry['kind'],
               'total':usage.total,'used':usage.used,'free':usage.free,'percent':percent,
               'warning':percent>=STORAGE_WARN_PERCENT})
 return rows
def smart_reports(now=None):
 """The newest SMART observation per device, with its age."""
 now=int(time.time()) if now is None else now
 c=db()
 try: rows=c.execute('SELECT device,observed,payload FROM smart_observations ORDER BY device,observed DESC').fetchall()
 finally: c.close()
 latest={}
 for row in rows:
  if row['device'] not in latest: latest[row['device']]=row
 reports=[]
 for device,row in sorted(latest.items()):
  try: payload=json.loads(row['payload'])
  except (TypeError,json.JSONDecodeError): payload={}
  reports.append({'device':device,'observed':int(row['observed']),'age':max(0,now-int(row['observed'])),
                  'health':payload.get('health'),
                  'reallocated_sectors':payload.get('reallocated_sectors'),
                  'pending_sectors':payload.get('pending_sectors'),
                  'temperature':payload.get('temperature'),
                  'power_on_hours':payload.get('power_on_hours'),
                  # Where the reading came from, so a kernel-counter observation is
                  # not read as a full SMART self-test result.
                  'source_kind':payload.get('source_kind'),
                  'io_errors':payload.get('io_errors'),
                  'device_state':payload.get('device_state')})
 return reports
def raid_arrays(mdstat=Path('/proc/mdstat')):
 """Linux software RAID arrays, if this box has any. Absent file means none."""
 try: text=mdstat.read_text()
 except OSError: return []
 arrays=[]
 current=None
 for line in text.splitlines():
  header=re.match(r'^(md\d+)\s*:\s*(\S+)\s+(\S+)\s+(.*)$',line)
  if header:
   name,state,level,members=header.groups()
   current={'name':name,'state':state,'level':level,
            'members':[part.split('[')[0] for part in members.split()],
            'degraded':None,'total':None,'active':None,'resync':None}
   arrays.append(current)
   continue
  if current is None: continue
  counts=re.search(r'\[(\d+)/(\d+)\]',line)
  if counts:
   total,active=int(counts.group(1)),int(counts.group(2))
   current['total']=total; current['active']=active; current['degraded']=active<total
  progress=re.search(r'(resync|recovery|reshape|check)\s*=\s*([\d.]+)%',line)
  if progress: current['resync']={'action':progress.group(1),'percent':float(progress.group(2))}
 return arrays
def disk_snapshot():
 """What the admin page shows: disks, filesystems, SMART and where our data lives."""
 filesystems=mounted_filesystems()
 data_device=None
 best=''
 for row in filesystems:
  target=row['mount']
  if str(ROOT)==target or str(ROOT).startswith(target.rstrip('/')+'/'):
   if len(target)>=len(best): best=target; data_device=row['device']
 return {'v':1,'disks':block_devices(),'filesystems':filesystems,
         'raid':raid_arrays(),'smart':smart_reports(),'smart_alerts':smart_alerts(),
         'data_root':str(ROOT),'data_device':data_device,
         'smart_ingest':feature_enabled('smart_ingest')}
def resource_snapshot():
 """Read host CPU, memory, and storage pressure from /proc without extra tools."""
 data={'v':1,'storage':[],'load':None,'memory':None,'uptime':None}
 try:
  data['load']=[round(value,2) for value in os.getloadavg()]
 except OSError: data['load']=None
 try:
  fields={}
  for line in Path('/proc/meminfo').read_text().splitlines():
   name,_,rest=line.partition(':')
   parts=rest.split()
   if parts: fields[name]=int(parts[0])*1024
  total=fields.get('MemTotal'); available=fields.get('MemAvailable')
  if total: data['memory']={'total':total,'available':available or 0,'used':total-(available or 0)}
 except (OSError,ValueError): data['memory']=None
 try:
  data['uptime']=int(float(Path('/proc/uptime').read_text().split()[0]))
 except (OSError,ValueError,IndexError): data['uptime']=None
 try:
  usage=shutil.disk_usage(ROOT)
 except OSError:
  usage=None
 if usage is not None:
  percent=round(usage.used/usage.total*100,1) if usage.total else 0.0
  data['storage'].append({'path':'/','total':usage.total,'used':usage.used,'free':usage.free,
                          'percent':percent,'warning':percent>=STORAGE_WARN_PERCENT})
 data['cpu_count']=os.cpu_count() or 1
 data['smart_alerts']=smart_alerts()
 return data
def effective_capabilities():
 c=db()
 try: features={row['name']:bool(row['enabled']) for row in c.execute('SELECT name,enabled FROM feature_flags ORDER BY name')}
 finally: c.close()
 return {'v':1,'capabilities':{'media':bool(features.get('media')),'resumable_upload':bool(features.get('resumable_upload')),'notifications':True,'totp':totp_available(),'document_preview':docrender_enabled(),'document_editing':office_enabled()}}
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
 if (scope not in ('home','shared') and not re.fullmatch(r'team:[0-9a-f-]{36}',scope)) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',derivative_id) or suffix!='.jpg': raise ValueError('invalid-media-artifact')
 storage=ROOT.resolve(); artifact_root=media_artifact_root()
 if artifact_root!=storage/'.media-artifacts': raise ValueError('media-artifact-root-invalid')
 artifact_root=internal_dir(storage,'.media-artifacts')
 if scope=='shared': namespace=internal_dir(artifact_root,'shared')
 elif scope.startswith('team:'): namespace=internal_dir(internal_dir(artifact_root,'teams'),scope[5:])
 else: namespace=internal_dir(internal_dir(artifact_root,'homes'),owner['id'])
 return internal_dir(namespace,'derivatives')/(derivative_id+suffix)
def media_job_payload(owner, scope, root, path, derivative_id, preset, source_bytes=None, source_sha256=None):
 team=scope.startswith('team:') and re.fullmatch(r'team:[0-9a-f-]{36}',scope)
 if preset not in ('thumbnail','preview') or (scope not in ('home','shared') and not team) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',derivative_id): raise ValueError('invalid-media-job')
 source=scoped_path(root,path)
 if source.suffix.lower() not in MEDIA_TYPES: raise ValueError('unsupported-media')
 if source_bytes is None or source_sha256 is None: source_bytes,source_sha256=artifact_identity(source)
 if not isinstance(source_bytes,int) or source_bytes<0 or not re.fullmatch(r'[0-9a-f]{64}',source_sha256): raise ValueError('invalid-media-job')
 artifact=canonical_media_artifact(owner,scope,derivative_id)
 return {'v':1,'submitter_id':owner['id'],'scope':scope,'source':rel(source,ROOT),'derivative_id':derivative_id,'artifact':rel(artifact,media_artifact_root()),'preset':preset,'source_bytes':source_bytes,'source_sha256':source_sha256}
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
# The appliance reads what the kernel already exposes. SMART attributes proper need
# a privileged ioctl, so a host collector may post richer values through the admin
# endpoint; without one, these counters still catch a disk that is failing writes.
def local_disk_health(device, sysroot=Path('/sys/block')):
 """Kernel-visible health for one disk: I/O error counters and a temperature if any."""
 base=sysroot/device
 if not base.is_dir(): raise ValueError('smart-device-unknown')
 payload={'source_kind':'kernel-counters'}
 errors=_sys_text(base/'device'/'ioerr_cnt')
 done=_sys_text(base/'device'/'iodone_cnt')
 def as_count(raw):
  try: return int(raw,16) if raw.lower().startswith('0x') else int(raw)
  except ValueError: return None
 failed=as_count(errors) if errors else None
 completed=as_count(done) if done else None
 if failed is not None: payload['io_errors']=failed
 if completed is not None: payload['io_completed']=completed
 # A disk the kernel has stopped trusting reports read-only or offline state.
 if _sys_text(base/'ro')=='1': payload['read_only']=True
 state=_sys_text(base/'device'/'state')
 if state: payload['device_state']=state
 # Health is a judgement, and the honest one here is based on what we can see.
 payload['health']='PASSED' if not failed else 'WARNING'
 for zone in sorted(Path('/sys/class/hwmon').glob('hwmon*')) if Path('/sys/class/hwmon').is_dir() else []:
  name=_sys_text(zone/'name')
  if name in ('nvme','drivetemp'):
   raw=_sys_int(zone/'temp1_input')
   if raw: payload['temperature']=int(raw/1000); break
 return payload
def collect_disk_health(devices=None):
 """Observe every allowlisted disk. Returns the devices that were recorded."""
 # Checked here as well: with an empty allowlist the loop below never runs, and a
 # disabled feature must still be reported as disabled rather than as "nothing to do".
 require_feature('smart_ingest')
 allowed=[item for item in os.environ.get('NAS_SMART_ALLOWLIST','').split(',') if item]
 wanted=[d for d in (devices or allowed) if d in allowed]
 recorded=[]
 for device in wanted:
  try: payload=local_disk_health(device)
  except (ValueError,OSError): continue
  ingest_smart_observation(device,payload)
  recorded.append(device)
 return recorded
def feature_enabled(name):
 c=db()
 try:
  row=c.execute('SELECT enabled FROM feature_flags WHERE name=?',(name,)).fetchone()
  return bool(row and row['enabled'])
 finally: c.close()
FEATURE_NAMES=('backup','restore','media','smart_ingest','webdav','resumable_upload','dedupe')
# These stay inert until their worker container is running.
FEATURE_WORKERS=frozenset({'backup','restore','media','dedupe','smart_ingest'})
def apply_feature_environment(environ=None):
 """Turn features on or off from NAS_FEATURE_<NAME>, leaving unset ones alone.

 Without this the flags stay at their migration default of 0, which silently
 hides uploads and the gallery in the web client.
 """
 environ=os.environ if environ is None else environ
 wanted={}
 for name in FEATURE_NAMES:
  raw=environ.get('NAS_FEATURE_'+name.upper())
  if raw is None: continue
  value=raw.strip().lower()
  if value in ('1','true','yes','on'): wanted[name]=1
  elif value in ('0','false','no','off'): wanted[name]=0
  else: raise ValueError('invalid-feature-flag:'+name)
 if not wanted: return {}
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  for name,enabled in wanted.items():
   c.execute('INSERT INTO feature_flags(name,enabled) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET enabled=excluded.enabled',(name,enabled))
  c.commit()
 finally: c.close()
 return wanted
def internal_dir(root, name):
 p=root/name
 if p.exists() and (p.is_symlink() or not p.is_dir()): raise ValueError('internal-storage-invalid')
 p.mkdir(mode=0o770,exist_ok=True)
 if p.is_symlink(): raise ValueError('internal-storage-invalid')
 return p
# The encrypted vault is outside every normal scope. Its directory names and
# filenames are opaque; only the browser that holds the WebCrypto key can read
# the metadata and content.
VAULT_CHUNK_SIZE=4*1024*1024
VAULT_CHUNK_OVERHEAD=12+16
VAULT_MAX_ITERATIONS=1000000
# New vaults use a deliberately expensive browser-side KDF. Existing vaults
# retain the iteration count stored with them so an upgrade cannot strand data.
VAULT_MIN_ITERATIONS=600000
VAULT_MAX_METADATA=8192
VAULT_THUMBNAIL_MAX=4*1024*1024
VAULT_WIPE_BLOCK=1024*1024
def vault_secure_unlink(path):
 """Best-effort overwrite before unlinking a vault-only regular file.

 The vault payload is already client-encrypted, so deleting its key material is
 the primary protection.  The overwrite closes the ordinary filesystem
 recovery window without pretending to defeat SSD wear levelling or snapshots.
 """
 try: info=path.lstat()
 except FileNotFoundError:return
 if stat.S_ISLNK(info.st_mode):
  try:path.unlink()
  except FileNotFoundError:pass
  return
 if not stat.S_ISREG(info.st_mode):
  try:path.unlink()
  except (FileNotFoundError,OSError):pass
  return
 fd=None
 try:
  flags=os.O_WRONLY|getattr(os,'O_NOFOLLOW',0)|getattr(os,'O_CLOEXEC',0)
  fd=os.open(path,flags)
  size=os.fstat(fd).st_size; offset=0
  while offset<size:
   block=os.urandom(min(VAULT_WIPE_BLOCK,size-offset)); view=memoryview(block)
   while view:
    written=os.write(fd,view)
    if written<=0:raise OSError(errno.EIO,'vault-wipe-short-write')
    view=view[written:]
   offset+=len(block)
  try:os.fsync(fd)
  except OSError:pass
  try:
   os.ftruncate(fd,0); os.fsync(fd)
  except OSError:pass
 except (OSError,ValueError):pass
 finally:
  if fd is not None:
   try:os.close(fd)
   except OSError:pass
 try:path.unlink(missing_ok=True)
 except (FileNotFoundError,OSError):pass
def vault_secure_remove_tree(path):
 try: mode=path.lstat().st_mode
 except FileNotFoundError:return
 if stat.S_ISDIR(mode):
  try:children=tuple(path.iterdir())
  except OSError:children=()
  for child in children:vault_secure_remove_tree(child)
  try:path.rmdir()
  except (FileNotFoundError,OSError):pass
 else:vault_secure_unlink(path)
def vault_owner_root(user_id, create=False):
 if not isinstance(user_id,str) or not re.fullmatch(r'[0-9a-f-]{20,64}',user_id): raise ValueError('invalid-vault-owner')
 base=ROOT/'.vaults'; target=base/user_id
 if base.exists() and base.is_symlink(): raise ValueError('vault-storage-invalid')
 if create:
  base.mkdir(mode=0o700,exist_ok=True); os.chmod(base,0o700)
  if target.exists() and (target.is_symlink() or not target.is_dir()): raise ValueError('vault-storage-invalid')
  target.mkdir(mode=0o700,exist_ok=True); os.chmod(target,0o700)
 elif not target.exists(): return target
 if target.is_symlink() or not target.is_dir(): raise ValueError('vault-storage-invalid')
 return target
def vault_root(user_id, vault_id=None, create=False):
 owner=vault_owner_root(user_id,create=create)
 if vault_id is None:return owner
 if not isinstance(vault_id,str) or not re.fullmatch(r'[0-9a-f-]{20,64}',vault_id): raise ValueError('invalid-vault-id')
 # The first vault predates multi-vault storage and intentionally keeps its
 # original path so migration never has to copy user ciphertext.
 if vault_id==user_id:return owner
 target=owner/vault_id
 if create:
  if owner.is_symlink() or not owner.is_dir(): raise ValueError('vault-storage-invalid')
  target.mkdir(mode=0o700,exist_ok=True); os.chmod(target,0o700)
 elif not target.exists(): return target
 if target.is_symlink() or not target.is_dir(): raise ValueError('vault-storage-invalid')
 return target
def vault_parts_root(user_id,vault_id,item_id,create=False):
 if not isinstance(item_id,str) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',item_id): raise ValueError('invalid-vault-item')
 root=vault_root(user_id,vault_id,create=create)
 parts=root/'.parts'/item_id
 if create:
  parts.parent.mkdir(mode=0o700,exist_ok=True); parts.mkdir(mode=0o700,exist_ok=True)
 elif not parts.exists(): return parts
 if parts.is_symlink() or not parts.is_dir(): raise ValueError('vault-storage-invalid')
 return parts
def vault_b64(value): return base64.b64encode(bytes(value)).decode('ascii')
def vault_unb64(value,minimum=1,maximum=VAULT_MAX_METADATA):
 if not isinstance(value,str) or len(value)>max(16,maximum*2): raise ValueError('invalid-vault-encoding')
 try: raw=base64.b64decode(value.encode('ascii'),validate=True)
 except (ValueError,UnicodeEncodeError): raise ValueError('invalid-vault-encoding')
 if len(raw)<minimum or len(raw)>maximum: raise ValueError('invalid-vault-encoding')
 return raw
def vault_expected_ciphertext(plaintext_size,chunk_size,chunk_count):
 if isinstance(plaintext_size,bool) or not isinstance(plaintext_size,int) or plaintext_size<0 or plaintext_size>MAX_UPLOAD: raise ValueError('invalid-vault-size')
 if isinstance(chunk_size,bool) or not isinstance(chunk_size,int) or not (1024*1024<=chunk_size<=8*1024*1024): raise ValueError('invalid-vault-chunk-size')
 expected=max(1,(plaintext_size+chunk_size-1)//chunk_size)
 if isinstance(chunk_count,bool) or not isinstance(chunk_count,int) or chunk_count!=expected: raise ValueError('invalid-vault-chunk-count')
 return sum(min(chunk_size,max(0,plaintext_size-index*chunk_size))+VAULT_CHUNK_OVERHEAD for index in range(chunk_count))
def vault_item_dto(row):
 return {'id':row['id'],'vault_id':row['vault_id'] if 'vault_id' in row.keys() and row['vault_id'] else row['user_id'],'name_nonce':vault_b64(row['name_nonce']),'name_ciphertext':vault_b64(row['name_ciphertext']),
         'plaintext_size':int(row['plaintext_size']),'chunk_size':int(row['chunk_size']),'chunk_count':int(row['chunk_count']),
         'ciphertext_size':int(row['ciphertext_size']),'state':row['state'],'created':int(row['created']),'modified':int(row['updated']),
         'thumbnail':bool(int(row['thumbnail_ciphertext_size'] or 0)) if 'thumbnail_ciphertext_size' in row.keys() else False}
def vault_folder_dto(row,items):
 return {'id':row['id'],'name':row['name'],'salt':vault_b64(row['salt']),'iterations':int(row['iterations']),
         'check_nonce':vault_b64(row['check_nonce']),'check_ciphertext':vault_b64(row['check_ciphertext']),
         'crypto_version':int(row['crypto_version']) if 'crypto_version' in row.keys() and row['crypto_version'] is not None else 1,
         'key_nonce':vault_b64(row['key_nonce']) if 'key_nonce' in row.keys() and row['key_nonce'] is not None else '',
         'key_ciphertext':vault_b64(row['key_ciphertext']) if 'key_ciphertext' in row.keys() and row['key_ciphertext'] is not None else '',
         'created':int(row['created']),'updated':int(row['updated']),'items':items}
def vault_folder_name(value, default=''):
 if value is None:value=default
 if not isinstance(value,str):raise ValueError('invalid-vault-name')
 value=value.strip()
 if len(value)>255:raise ValueError('invalid-vault-name')
 try:return valid_name(value)
 except ValueError:raise ValueError('invalid-vault-name')
def vault_folder_row(user_id,vault_id):
 if not isinstance(vault_id,str) or not re.fullmatch(r'[0-9a-f-]{20,64}',vault_id):raise ValueError('invalid-vault-id')
 c=db()
 try:row=c.execute('SELECT * FROM encrypted_vault_folders WHERE id=? AND user_id=?',(vault_id,user_id)).fetchone()
 finally:c.close()
 if not row:raise FileNotFoundError('vault-not-found')
 return row
def default_vault_id(user_id):
 c=db()
 try:rows=c.execute('SELECT id FROM encrypted_vault_folders WHERE user_id=? ORDER BY created,id',(user_id,)).fetchall()
 finally:c.close()
 if len(rows)!=1:raise ValueError('vault-id-required')
 return rows[0]['id']
def rename_vault_folder(user_id,vault_id,name):
 name=vault_folder_name(name)
 now=int(time.time());c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  changed=c.execute('UPDATE encrypted_vault_folders SET name=?,updated=? WHERE id=? AND user_id=?',(name,now,vault_id,user_id)).rowcount
  if not changed:c.rollback();raise FileNotFoundError('vault-not-found')
  audit_tx(c,user_id,'security.vault.renamed',name,{'vault_id':vault_id});c.commit()
 except:
  c.rollback();raise
 finally:c.close()
 return {'id':vault_id,'name':name,'updated':now}
def delete_vault_folder(user_id,vault_id):
 c=db();rows=[]
 try:
  c.execute('BEGIN IMMEDIATE')
  folder=c.execute('SELECT id,name FROM encrypted_vault_folders WHERE id=? AND user_id=?',(vault_id,user_id)).fetchone()
  if not folder:c.rollback();raise FileNotFoundError('vault-not-found')
  rows=c.execute('SELECT id,storage,reservation_id,vault_id FROM encrypted_vault_items WHERE user_id=? AND vault_id=?',(user_id,vault_id)).fetchall()
  c.execute('DELETE FROM encrypted_vault_items WHERE user_id=? AND vault_id=?',(user_id,vault_id))
  c.execute('DELETE FROM encrypted_vault_folders WHERE id=? AND user_id=?',(vault_id,user_id))
  if vault_id==user_id:c.execute('DELETE FROM encrypted_vaults WHERE user_id=?',(user_id,))
  for row in rows:
   if row['reservation_id']:c.execute('DELETE FROM quota_reservations WHERE id=?',(row['reservation_id'],))
  audit_tx(c,user_id,'security.vault.deleted',folder['name'],{'vault_id':vault_id});c.commit()
 finally:
  c.close()
 try:
  root=vault_root(user_id,vault_id)
  if vault_id==user_id:
   # The legacy singleton used the owner's directory directly. Preserve any
   # newer sibling vault directories when that first vault is removed.
   for child in root.iterdir():
    if child.name=='.parts':vault_secure_remove_tree(child)
    elif child.is_file() and re.fullmatch(r'[A-Za-z0-9_-]{20,160}(?:\.thumb)?\.bin',child.name):vault_secure_unlink(child)
  else:vault_secure_remove_tree(root)
 except (OSError,ValueError):pass
 invalidate_stored_bytes()
 return {'id':vault_id,'deleted':True}
def vault_listing(user):
 c=db()
 try:
  folders=c.execute('SELECT id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated FROM encrypted_vault_folders WHERE user_id=? ORDER BY updated DESC,id DESC',(user['id'],)).fetchall()
  items=c.execute("SELECT id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,ciphertext_size,thumbnail_ciphertext_size,state,created,updated FROM encrypted_vault_items WHERE user_id=? AND state='complete' ORDER BY updated DESC,id DESC",(user['id'],)).fetchall()
 finally: c.close()
 grouped={row['id']:[] for row in folders}
 for row in items: grouped.setdefault(row['vault_id'] or row['user_id'],[]).append(vault_item_dto(row))
 vaults=[vault_folder_dto(row,grouped.get(row['id'],[])) for row in folders]
 result={'exists':bool(vaults),'vaults':vaults,'items':[]}
 # Keep the former singleton response fields for older cached clients during
 # the rollout. New clients use the explicit vaults array.
 if vaults:
  first=vaults[0]; result.update({key:first[key] for key in ('salt','iterations','check_nonce','check_ciphertext','created','updated','items')})
 return result
def vault_storage_path(user_id, vault_id, storage):
 if not isinstance(storage,str) or not re.fullmatch(r'[A-Za-z0-9_-]{20,160}\.bin',storage):
  raise ValueError('invalid-vault-storage')
 root=vault_root(user_id,vault_id)
 target=root/storage
 if target.exists() and target.is_symlink(): raise ValueError('vault-storage-invalid')
 return target
def vault_thumbnail_path(user_id, vault_id, item_id, create=False):
 if not isinstance(item_id,str) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',item_id): raise ValueError('invalid-vault-item')
 root=vault_root(user_id,vault_id,create=create)
 target=root/(item_id+'.thumb.bin')
 if target.exists() and target.is_symlink(): raise ValueError('vault-storage-invalid')
 return target
def vault_part_size(row, index):
 if not isinstance(index,int) or index<0 or index>=int(row['chunk_count']): raise ValueError('invalid-vault-part')
 plain=min(int(row['chunk_size']),max(0,int(row['plaintext_size'])-index*int(row['chunk_size'])))
 return plain+VAULT_CHUNK_OVERHEAD
def vault_part_path(user_id, vault_id, item_id, index, create=False):
 if not isinstance(index,int) or index<0: raise ValueError('invalid-vault-part')
 parts=vault_parts_root(user_id,vault_id,item_id,create=create)
 target=parts/(str(index)+'.part')
 if target.exists() and target.is_symlink(): raise ValueError('vault-storage-invalid')
 return target
def vault_staging_path(user_id, vault_id, item_id, create=False):
 parts=vault_parts_root(user_id,vault_id,item_id,create=create)
 target=parts/'payload.bin'
 if target.exists() and target.is_symlink(): raise ValueError('vault-storage-invalid')
 return target
def vault_part_marker_path(user_id, vault_id, item_id, index, create=False):
 if not isinstance(index,int) or index<0: raise ValueError('invalid-vault-part')
 parts=vault_parts_root(user_id,vault_id,item_id,create=create)
 target=parts/(str(index)+'.ok')
 if target.exists() and target.is_symlink(): raise ValueError('vault-storage-invalid')
 return target
def vault_part_offset(row,index):
 if not isinstance(index,int) or index<0 or index>=int(row['chunk_count']): raise ValueError('invalid-vault-part')
 return index*(int(row['chunk_size'])+VAULT_CHUNK_OVERHEAD)
def vault_ensure_staging(user_id,vault_id,item_id,expected):
 parts=vault_parts_root(user_id,vault_id,item_id,create=True);staging=vault_staging_path(user_id,vault_id,item_id,create=True);lock=parts/'.payload.lock'
 lock_fd=os.open(lock,os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW,0o600)
 try:
  fcntl.flock(lock_fd,fcntl.LOCK_EX)
  if not staging.exists():
   fd=os.open(staging,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
   try:os.ftruncate(fd,expected);os.fsync(fd)
   finally:os.close(fd)
  if staging.is_symlink() or not staging.is_file() or staging.stat().st_size!=expected:raise ValueError('vault-storage-invalid')
  return staging
 finally:
  fcntl.flock(lock_fd,fcntl.LOCK_UN);os.close(lock_fd)
def vault_file_sha256(path):
 digest=hashlib.sha256()
 with path.open('rb') as handle:
  for block in iter(lambda:handle.read(1024*1024),b''): digest.update(block)
 return digest.hexdigest()
def store_vault_thumbnail(user, row, payload):
 if not isinstance(payload,(bytes,bytearray)) or len(payload)<VAULT_CHUNK_OVERHEAD or len(payload)>VAULT_THUMBNAIL_MAX:
  raise ValueError('invalid-vault-thumbnail')
 vault_id=row['vault_id'] or row['user_id']; item_id=row['id']; old_size=int(row['thumbnail_ciphertext_size'] or 0)
 reservation=check_quota(user,home_root(user['id']),max(0,len(payload)-old_size)); temp=None
 try:
  target=vault_thumbnail_path(user['id'],vault_id,item_id,create=True)
  temp=target.with_name('.'+target.name+'.'+secrets.token_urlsafe(12)+'.tmp')
  with temp.open('xb') as output:
   os.chmod(temp,0o600); output.write(payload); output.flush(); os.fsync(output.fileno())
  os.replace(temp,target); temp=None
  c=db()
  try:
   c.execute('BEGIN IMMEDIATE')
   changed=c.execute("UPDATE encrypted_vault_items SET thumbnail_ciphertext_size=?,updated=? WHERE id=? AND user_id=? AND state='complete'",(len(payload),int(time.time()),item_id,user['id'])).rowcount
   if not changed:
    c.rollback(); raise FileNotFoundError('vault-item-not-found')
   audit_tx(c,user['id'],'security.vault.item.thumbnail',item_id,{'bytes':len(payload)})
   c.commit()
  finally: c.close()
  invalidate_stored_bytes()
 finally:
  if temp is not None: temp.unlink(missing_ok=True)
  release_quota(reservation)
def remove_vault_files(user_id, vault_id, row):
 try: vault_secure_unlink(vault_storage_path(user_id,vault_id,row['storage']))
 except (OSError,ValueError): pass
 try: vault_secure_unlink(vault_thumbnail_path(user_id,vault_id,row['id']))
 except (OSError,ValueError): pass
 try: vault_secure_remove_tree(vault_parts_root(user_id,vault_id,row['id']))
 except (OSError,ValueError): pass
def sweep_encrypted_vaults(now=None):
 now=int(time.time()) if now is None else now; c=db()
 try: rows=c.execute("SELECT id,user_id,vault_id,storage,reservation_id FROM encrypted_vault_items WHERE state='uploading' AND expires<=?",(now,)).fetchall()
 finally: c.close()
 removed=0
 for row in rows:
  c=db()
  try:
   c.execute('BEGIN IMMEDIATE'); changed=c.execute("DELETE FROM encrypted_vault_items WHERE id=? AND state='uploading' AND expires<=?",(row['id'],now)).rowcount
   if changed and row['reservation_id']: c.execute('DELETE FROM quota_reservations WHERE id=?',(row['reservation_id'],))
   c.commit()
  finally: c.close()
  if not changed: continue
  try:
   vault_secure_unlink(vault_storage_path(row['user_id'],row['vault_id'] or row['user_id'],row['storage']))
   vault_secure_unlink(vault_thumbnail_path(row['user_id'],row['vault_id'] or row['user_id'],row['id']))
   vault_secure_remove_tree(vault_parts_root(row['user_id'],row['vault_id'] or row['user_id'],row['id']))
  except (OSError,ValueError): pass
  removed+=1
 return removed
# iPhone photos arrive as HEIC by default, so they must render like any other photo.
THUMBNAIL_IMAGE_SUFFIXES={'.jpg','.jpeg','.png','.webp','.gif','.avif','.bmp','.heic','.heif','.tif','.tiff'}
THUMBNAIL_VIDEO_SUFFIXES={'.mp4','.mov','.webm','.mkv','.m4v','.avi'}
THUMBNAIL_SUFFIXES=THUMBNAIL_IMAGE_SUFFIXES|THUMBNAIL_VIDEO_SUFFIXES
THUMBNAIL_EDGE=int(os.environ.get('NAS_THUMBNAIL_EDGE','320'))
THUMBNAIL_MAX_SOURCE=int(os.environ.get('NAS_THUMBNAIL_MAX_SOURCE',str(64*1024*1024)))
# A video is read by seek, not in full, so its ceiling can be much higher.
THUMBNAIL_MAX_VIDEO=int(os.environ.get('NAS_THUMBNAIL_MAX_VIDEO',str(8*1024**3)))
def thumbnail_cache_path(root, relative, stat_result):
 """Cache key binds the path, size and mtime so an edited photo re-renders."""
 digest=hashlib.sha256((relative+'\0'+str(stat_result.st_size)+'\0'+str(stat_result.st_mtime_ns)+'\0'+str(THUMBNAIL_EDGE)).encode()).hexdigest()
 return internal_dir(root,'.thumbs')/(digest+'.jpg')
HEIF_SUFFIXES={'.heic','.heif'}
def _decode_heif(source, staged):
 """Turn a HEIC/HEIF still into a JPEG ffmpeg can then downscale.

 ffmpeg 6.1 has no HEIF container demuxer, so iPhone photos need libheif first.
 heif-dec appends an index to multi-image files, so the output name is discovered
 rather than assumed.
 """
 workspace=Path(tempfile.mkdtemp(dir=staged.parent,prefix='.heif-'))
 try:
  produced=workspace/'frame.jpg'
  for tool in ('heif-dec','heif-convert'):
   try:
    result=subprocess.run([tool,'-q','82',os.fspath(source),os.fspath(produced)],
                          stdin=subprocess.DEVNULL,capture_output=True,timeout=30)
   except FileNotFoundError: continue
   except subprocess.TimeoutExpired: return None
   if result.returncode!=0: continue
   if produced.is_file() and produced.stat().st_size: return produced,workspace
   siblings=sorted(entry for entry in workspace.iterdir() if entry.is_file() and entry.stat().st_size)
   if siblings: return siblings[0],workspace
  shutil.rmtree(workspace,ignore_errors=True)
  return None
 except Exception:
  shutil.rmtree(workspace,ignore_errors=True)
  raise
def build_thumbnail(source, target):
 """Render one cached JPEG: a downscaled image, or a frame lifted from a video."""
 handle=tempfile.NamedTemporaryFile(dir=target.parent,prefix='.thumb-',suffix='.jpg',delete=False)
 staged=Path(handle.name); handle.close()
 video=source.suffix.lower() in THUMBNAIL_VIDEO_SUFFIXES
 workspace=None
 if source.suffix.lower() in HEIF_SUFFIXES:
  decoded=_decode_heif(source,staged)
  if decoded is None:
   staged.unlink(missing_ok=True); raise OSError('thumbnail-failed')
  source,workspace=decoded
 try:
  scale=f'scale=\'min({THUMBNAIL_EDGE},iw)\':-2:flags=bilinear'
  # Seeking before -i is fast; a very short clip falls back to its first frame.
  attempts=[['-ss','1','-i',os.fspath(source)],['-i',os.fspath(source)]] if video else [['-i',os.fspath(source)]]
  for index,inputs in enumerate(attempts):
   result=subprocess.run(['ffmpeg','-hide_banner','-loglevel','error','-nostdin','-y',
                          *inputs,'-vf',scale,'-frames:v','1','-q:v','5','-an',
                          os.fspath(staged)],
                         stdin=subprocess.DEVNULL,capture_output=True,timeout=40 if video else 25)
   if result.returncode==0 and staged.is_file() and staged.stat().st_size>0: break
   if index==len(attempts)-1:
    raise OSError('thumbnail-failed')
  os.chmod(staged,0o640)
  os.replace(staged,target)
  return target
 except Exception:
  staged.unlink(missing_ok=True)
  raise
 finally:
  if workspace is not None: shutil.rmtree(workspace,ignore_errors=True)
MEDIA_MAX_BYTES=int(os.environ.get('NAS_MEDIA_MAX_BYTES',str(2*1024**3)))
DERIVATIVE_MAX_BYTES=int(os.environ.get('NAS_DERIVATIVE_MAX_BYTES',str(25*1024**2)))
MEDIA_TOOL=os.environ.get('NAS_MEDIA_TOOL','')
MEDIA_TYPES={'.jpg':'photo','.jpeg':'photo','.png':'photo','.webp':'photo','.heic':'photo','.heif':'photo','.mp4':'video','.mov':'video','.webm':'video'}
# Consoles and legacy handhelds cannot parse the modern client bundle at all.
LEGACY_CLIENT_AGENTS=('playstation vita','ps vita','playstation 3','playstation 4','nintendo 3ds','nintendo wiiu','wiiu','nintendo dsi','psp','kindle/3','netfront','nintendo browser')
def legacy_client_preferred(user_agent, requested=''):
 if requested=='legacy': return True
 if requested=='modern': return False
 agent=(user_agent or '').lower()
 if any(token in agent for token in LEGACY_CLIENT_AGENTS): return True
 match=re.search(r'msie (\d+)',agent)
 if match and int(match.group(1))<11: return True
 return 'trident/' in agent
def media_kind(path):
 if path.is_symlink() or not path.is_file() or path.stat().st_size>MEDIA_MAX_BYTES: raise ValueError('invalid-media')
 suffix=path.suffix.lower()
 if suffix not in MEDIA_TYPES: raise ValueError('unsupported-media')
 with path.open('rb') as f:
  sample=f.read(4096); f.seek(-12 if path.stat().st_size>=12 else 0,os.SEEK_END); tail=f.read(12)
 if suffix in ('.jpg','.jpeg') and not (sample.startswith(b'\xff\xd8\xff') and tail[-2:]==b'\xff\xd9'): raise ValueError('invalid-media')
 # A conforming PNG ends with the IEND chunk: 4-byte length, the "IEND" type, then a 4-byte CRC.
 if suffix=='.png' and not (sample.startswith(b'\x89PNG\r\n\x1a\n') and tail[-8:-4]==b'IEND'): raise ValueError('invalid-media')
 if suffix in ('.mp4','.mov') and (len(sample)<12 or sample[4:8]!=b'ftyp'): raise ValueError('invalid-media')
 if suffix=='.webp' and not (sample.startswith(b'RIFF') and sample[8:12]==b'WEBP'): raise ValueError('invalid-media')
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
 source=scoped_path(root,path)
 # Bind the derivative identity to the source content, so a same-size rewrite cannot reuse an artifact.
 source_bytes,source_digest=artifact_identity(source)
 derivative_id=hmac.new(SECRET,(owner['id']+'\0'+scope+'\0'+path+'\0'+preset+'\0'+str(source_bytes)+'\0'+source_digest).encode(),hashlib.sha256).hexdigest(); payload=media_job_payload(owner,scope,root,path,derivative_id,preset,source_bytes,source_digest); c=db()
 try:
  existing=c.execute("SELECT payload,state FROM worker_jobs WHERE id=? AND worker='media' AND submitter_id=?",(derivative_id,owner['id'])).fetchone()
  if existing and existing['payload']!=json.dumps(payload,sort_keys=True,separators=(',',':')): raise ValueError('media-delivery-conflict')
  if not existing: enqueue_worker('media',payload,owner['id'],c,derivative_id)
  elif existing['state']=='failed':
   # A previous failure must not pin this derivative forever; a fresh request retries it.
   c.execute("UPDATE worker_jobs SET state='queued',owner=NULL,lease_expires=0,lease_fence=lease_fence+1,attempts=0,retry_at=0,result=NULL,last_error=NULL,updated=? WHERE id=? AND worker='media' AND state='failed'",(int(time.time()),derivative_id))
  c.commit()
 finally: c.close()
 return derivative_id
UPLOAD_PART_MIN=4*1024*1024
UPLOAD_PART_MAX=32*1024*1024
def upload_parallel_root(root,ident,create=False):
 if not isinstance(ident,str) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident): raise ValueError('invalid-upload')
 base=internal_dir(root,'.uploads'); parts=base/(ident+'.parts')
 if create: parts.mkdir(mode=0o770,exist_ok=True)
 if parts.exists() and (parts.is_symlink() or not parts.is_dir()): raise ValueError('invalid-upload-part')
 return parts
def upload_parallel_marker(root,ident,index,create=False):
 if not isinstance(index,int) or index<0: raise ValueError('invalid-upload-part')
 parts=upload_parallel_root(root,ident,create=create); marker=parts/(str(index)+'.ok')
 if marker.exists() and (marker.is_symlink() or not marker.is_file()): raise ValueError('invalid-upload-part')
 return marker
def upload_parallel_expected(row,index):
 size=int(row['part_size'] or 0); total=int(row['total_bytes'])
 if size<=0: raise ValueError('parallel-upload-disabled')
 count=(total+size-1)//size if total else 0
 if index<0 or index>=count: raise ValueError('invalid-upload-part')
 start=index*size; return start,min(size,total-start)
def upload_parallel_received(row,root):
 size=int(row['part_size'] or 0); total=int(row['total_bytes'])
 if size<=0:return []
 count=(total+size-1)//size if total else 0; received=[]
 parts=upload_parallel_root(root,row['id'])
 if not parts.exists():return received
 for index in range(count):
  marker=upload_parallel_marker(root,row['id'],index)
  if not marker.exists():continue
  try: marker_size=int(marker.read_text().strip())
  except (OSError,ValueError):raise ValueError('invalid-upload-part')
  _,expected=upload_parallel_expected(row,index)
  if marker_size!=expected:raise ValueError('invalid-upload-part')
  received.append(index)
 return received
def ensure_parallel_upload_file(root,row):
 uploads=internal_dir(root,'.uploads'); target=uploads/(row['id']+'.part'); lock=uploads/(row['id']+'.alloc.lock')
 lock_fd=os.open(lock,os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW,0o600)
 try:
  fcntl.flock(lock_fd,fcntl.LOCK_EX)
  if not target.exists():
   fd=os.open(target,os.O_RDWR|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o660)
   try:os.ftruncate(fd,int(row['total_bytes']));os.fsync(fd)
   finally:os.close(fd)
  if target.is_symlink() or not target.is_file() or target.stat().st_size!=int(row['total_bytes']):raise ValueError('invalid-upload-part')
 finally:
  fcntl.flock(lock_fd,fcntl.LOCK_UN);os.close(lock_fd)
 return target
def remove_parallel_upload_state(root,ident):
 try:
  parts=upload_parallel_root(root,ident)
  if parts.exists():shutil.rmtree(parts)
 except (OSError,ValueError):pass
 try:(internal_dir(root,'.uploads')/(ident+'.alloc.lock')).unlink(missing_ok=True)
 except OSError:pass
def resumable_create(owner,scope,root,path,name,total,key='',retain=0,guest_verifier='',part_size=0):
 require_feature('resumable_upload')
 valid_name(name)
 if not isinstance(total,int) or total<0 or total>MAX_UPLOAD or (key and (not isinstance(key,str) or len(key)>128)): raise ValueError('invalid-upload')
 if isinstance(part_size,bool) or not isinstance(part_size,int) or (part_size and not UPLOAD_PART_MIN<=part_size<=UPLOAD_PART_MAX):raise ValueError('invalid-upload-part-size')
 if total==0:part_size=0
 # A folder upload names a subtree that may not exist yet; create it inside the scope.
 destination=scoped_path(root,path)
 if not destination.exists():
  for part in PurePosixPath(path).parts: valid_name(part)
  destination.mkdir(mode=0o770,parents=True,exist_ok=True)
  cooperative_permissions(destination)
 elif destination.is_symlink() or not destination.is_dir(): raise ValueError('invalid-upload-destination')
 c=db()
 try:
  if key:
   old=c.execute('SELECT * FROM upload_sessions WHERE owner_id=? AND idempotency_key=?',(owner['id'],key)).fetchone()
   if old:
    if (old['scope'],old['path'],old['name'],old['total_bytes'])!=(scope,path,name,total) or (old['guest_file_verifier'] or '')!=guest_verifier: raise ValueError('idempotency-conflict')
    return old['id'],old['expires']
 finally: c.close()
 quota_owner_id=(quota_owner(owner,scope) or owner)['id']; rid=check_quota({'id':quota_owner_id},root,total); ident=secrets.token_urlsafe(24); now=int(time.time()); expires=now+min(SESSION_TTL,86400)
 try:
  c=db()
  try:
   c.execute('BEGIN IMMEDIATE')
   # One active session per destination. Retire an abandoned one instead of failing
   # the retry, which is what re-picking the same file looks like.
   stale=c.execute("SELECT id,received_bytes,expires,lease_expires FROM upload_sessions WHERE owner_id=? AND scope=? AND path=? AND name=? AND state IN ('created','uploading')",(owner['id'],scope,path,name)).fetchone()
   if stale:
    reclaimable=stale['expires']<=now or (stale['received_bytes']==0 and stale['lease_expires']<=now)
    if not reclaimable:
     c.rollback(); raise ValueError('upload-destination-busy')
    c.execute("UPDATE upload_sessions SET state='revoked',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=?",(now,stale['id']))
   c.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id,retain_seconds,guest_file_verifier,part_size) VALUES(?,?,?,?,?,?,0,'created',?,?,?,?,?,?,?,?,?)",(ident,owner['id'],scope,path,name,total,expires,now,now,rid,key or None,quota_owner_id,int(retain or 0),guest_verifier or None,int(part_size or 0)))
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
def prepare_trash_journal(user, scope, operation, trash_id, source_path, target_path):
 """Record one intended trash effect before touching the filesystem."""
 ident=secrets.token_urlsafe(24); now=int(time.time()); c=db()
 try:
  c.execute('INSERT INTO trash_journal(id,actor_id,scope,operation,trash_id,source_path,target_path,state,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?)',(ident,user['id'],scope,operation,trash_id,source_path,target_path,'prepared',now,now)); c.commit()
 finally: c.close()
 return ident
def commit_trash_journal_tx(c, ident):
 c.execute("UPDATE trash_journal SET state='committed',updated=? WHERE id=? AND state='prepared'",(int(time.time()),ident))
def discard_trash_journal(ident):
 c=db()
 try: c.execute("DELETE FROM trash_journal WHERE id=? AND state='prepared'",(ident,)); c.commit()
 finally: c.close()
def reconcile_trash_journal(c):
 """Resolve trash effects whose filesystem step outlived their database step."""
 c.execute('BEGIN IMMEDIATE')
 try:
  for journal in c.execute("SELECT * FROM trash_journal WHERE state='prepared' ORDER BY created,id").fetchall():
   root=mutation_root(journal['actor_id'],journal['scope'],c)
   source=scoped_path(root,journal['source_path']); target=scoped_path(root,journal['target_path'])
   source_exists=source.exists() or source.is_symlink(); target_exists=target.exists() or target.is_symlink()
   tracked=c.execute('SELECT 1 FROM trash WHERE id=? AND owner_id=? AND scope=?',(journal['trash_id'],journal['actor_id'],journal['scope'])).fetchone()
   if journal['operation']=='purge':
    settled=not target_exists
   elif source_exists and not target_exists:
    # The filesystem step never happened, so the intent can simply be dropped.
    c.execute('DELETE FROM trash_journal WHERE id=?',(journal['id'],)); continue
   else:
    settled=target_exists and not source_exists
   if not settled:
    audit_tx(c,journal['actor_id'],'trash.'+journal['operation']+'.recovery_failed',journal['target_path'],{'trash_journal_id':journal['id']})
    c.execute("UPDATE trash_journal SET state='failed',updated=? WHERE id=?",(int(time.time()),journal['id'])); continue
   if journal['operation']=='purge' and tracked:
    c.execute('DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?',(journal['trash_id'],journal['actor_id'],journal['scope']))
    audit_tx(c,journal['actor_id'],'trash.purged',journal['source_path'],{'trash_journal_id':journal['id']})
   elif journal['operation']=='restore' and tracked:
    c.execute('DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?',(journal['trash_id'],journal['actor_id'],journal['scope']))
    audit_tx(c,journal['actor_id'],'trash.restore',journal['target_path'],{'trash_journal_id':journal['id']})
   elif journal['operation']=='move' and not tracked:
    audit_tx(c,journal['actor_id'],'trash.move.recovery_failed',journal['source_path'],{'trash_journal_id':journal['id']})
    c.execute("UPDATE trash_journal SET state='failed',updated=? WHERE id=?",(int(time.time()),journal['id'])); continue
   c.execute("UPDATE trash_journal SET state='committed',updated=? WHERE id=?",(int(time.time()),journal['id']))
  c.commit()
 except Exception:
  c.rollback(); raise
def move_to_trash(user, scope, root, source):
 if source.is_symlink(): raise ValueError('symlink-mutation-forbidden')
 original=rel(source,root); tid=secrets.token_urlsafe(24); storage=internal_dir(root,'.trash')/tid
 journal=prepare_trash_journal(user,scope,'move',tid,original,rel(storage,root))
 try:
  rename_noreplace(source,storage)
 except Exception:
  discard_trash_journal(journal); raise
 c=db(); c.execute('BEGIN IMMEDIATE')
 try:
  c.execute('INSERT INTO trash VALUES(?,?,?,?,?,?,?)',(tid,user['id'],scope,original,rel(storage,root),growth_size(storage),int(time.time())))
  c.execute("INSERT INTO trash_file_metadata SELECT ?,path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(tid,user['id'],scope,original,original+'/%'))
  c.execute("INSERT INTO trash_media_assets SELECT ?,id,path,kind,size,modified,created FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(tid,user['id'],scope,original,original+'/%'))
  metadata_delete_tx(c,user,scope,original)
  c.execute("DELETE FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,original,original+'/%'))
  audit_tx(c,user['id'],'trash.move',original,{'trash_id':tid})
  commit_trash_journal_tx(c,journal); c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
 return tid
def delete_shared_permanently(user, root, source):
 """Shared files have no recovery bin: remove the payload and its indexes now."""
 if source.is_symlink(): raise ValueError('symlink-mutation-forbidden')
 original=rel(source,root)
 if source.is_dir(): shutil.rmtree(source)
 else: source.unlink()
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  prefix=original+'/'
  c.execute("DELETE FROM file_metadata WHERE scope='shared' AND (path=? OR path LIKE ?)",(original,prefix+'%'))
  c.execute("DELETE FROM media_assets WHERE scope='shared' AND (path=? OR path LIKE ?)",(original,prefix+'%'))
  c.execute("DELETE FROM shared_path_owners WHERE path=? OR path LIKE ?",(original,prefix+'%'))
  c.execute("DELETE FROM shared_expiries WHERE path=? OR path LIKE ?",(original,prefix+'%'))
  c.execute("DELETE FROM guest_file_credentials WHERE path=? OR path LIKE ?",(original,prefix+'%'))
  audit_tx(c,user['id'],'trash.purged',original,{'permanent':True,'scope':'shared'})
  c.commit()
 finally: c.close()
 invalidate_stored_bytes()
 return {'permanent':True}
def owned_row(table, ident, user, scope):
 c=db(); row=c.execute(f'SELECT * FROM {table} WHERE id=? AND owner_id=? AND scope=?',(ident,user['id'],scope)).fetchone(); c.close()
 if not row: raise FileNotFoundError('not-found')
 return row
def restore_noreplace(root, storage, destination):
 if destination.exists(): raise FileExistsError(destination)
 rename_noreplace(storage,destination)
def restore_from_trash(user, scope, root, row):
 storage=scoped_path(root,row['storage']); destination=scoped_path(root,row['path'])
 journal=prepare_trash_journal(user,scope,'restore',row['id'],row['storage'],row['path'])
 try:
  restore_noreplace(root,storage,destination)
 except Exception:
  discard_trash_journal(journal); raise
 c=db(); c.execute('BEGIN IMMEDIATE')
 try:
  c.execute("DELETE FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,row['path'],row['path']+'/%'))
  c.execute("DELETE FROM media_assets WHERE owner_id=? AND scope=? AND (path=? OR path LIKE ?)",(user['id'],scope,row['path'],row['path']+'/%'))
  c.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) SELECT ?,?,path,tags,favorite,accessed FROM trash_file_metadata WHERE trash_id=?",(user['id'],scope,row['id']))
  c.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created) SELECT id,?,?,path,kind,size,modified,created FROM trash_media_assets WHERE trash_id=?",(user['id'],scope,row['id']))
  audit_tx(c,user['id'],'trash.restore',row['path'],{'trash_id':row['id']})
  c.execute('DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?',(row['id'],user['id'],scope))
  commit_trash_journal_tx(c,journal); c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
def purge_from_trash(user, scope, root, row):
 """Delete one trash payload under a journal so a crash cannot leave a phantom row."""
 payload=scoped_path(root,row['storage'])
 journal=prepare_trash_journal(user,scope,'purge',row['id'],row['path'],row['storage'])
 try:
  if payload.is_dir() and not payload.is_symlink(): shutil.rmtree(payload)
  else: payload.unlink(missing_ok=True)
 except Exception:
  discard_trash_journal(journal); raise
 c=db(); c.execute('BEGIN IMMEDIATE')
 try:
  c.execute('DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?',(row['id'],user['id'],scope))
  audit_tx(c,user['id'],'trash.purged',row['path'],{'trash_id':row['id']})
  commit_trash_journal_tx(c,journal); c.commit()
 except Exception:
  c.rollback(); raise
 finally: c.close()
def prune_failed(now):
 for key,attempts in list(FAILED.items()):
  fresh=[attempt for attempt in attempts if attempt>now-RATE_WINDOW]
  if fresh: FAILED[key]=fresh
  else: del FAILED[key]
SIGNUP_ATTEMPTS={}; SIGNUP_LOCK=__import__('threading').Lock()
SIGNUP_RATE_LIMIT=int(os.environ.get('NAS_SIGNUP_RATE_LIMIT','10'))
SIGNUP_RATE_WINDOW=int(os.environ.get('NAS_SIGNUP_RATE_WINDOW','3600'))
SIGNUP_MAX_KEYS=max(1,int(os.environ.get('NAS_SIGNUP_RATE_KEYS','2048')))
SIGNUP_MAX_PENDING=max(1,int(os.environ.get('NAS_SIGNUP_MAX_PENDING','50')))
def signup_rate_limited(remote, now=None, consume=True):
 """Report whether this visitor is over budget, optionally spending one slot."""
 now=int(time.time()) if now is None else now
 with SIGNUP_LOCK:
  for key,stamps in list(SIGNUP_ATTEMPTS.items()):
   fresh=[stamp for stamp in stamps if stamp>now-SIGNUP_RATE_WINDOW]
   if fresh: SIGNUP_ATTEMPTS[key]=fresh
   else: del SIGNUP_ATTEMPTS[key]
  if remote not in SIGNUP_ATTEMPTS and len(SIGNUP_ATTEMPTS)>=SIGNUP_MAX_KEYS: return True
  if len(SIGNUP_ATTEMPTS.get(remote,()))>=SIGNUP_RATE_LIMIT: return True
  if consume: SIGNUP_ATTEMPTS.setdefault(remote,[]).append(now)
  return False
def request_signup(username, password):
 """Record one pending account request without creating a usable principal."""
 ident=secrets.token_urlsafe(24); now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  if c.execute("SELECT count(*) FROM signup_requests WHERE state='pending'").fetchone()[0]>=SIGNUP_MAX_PENDING:
   c.rollback(); raise FileExistsError('signup-queue-full')
  if c.execute('SELECT 1 FROM users WHERE username=?',(username,)).fetchone():
   c.rollback(); raise FileExistsError('username-exists')
  try:
   c.execute("INSERT INTO signup_requests(id,username,password_verifier,state,requested) VALUES(?,?,?,'pending',?)",(ident,username,pbkdf2(password),now))
  except sqlite3.IntegrityError:
   c.rollback(); raise FileExistsError('signup-already-requested')
  audit_tx(c,None,'signup.requested',username,{'signup_id':ident}); c.commit()
 finally: c.close()
 return ident
def decide_signup(admin, ident, decision):
 """Approve a pending request into a real principal, or reject it."""
 now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute("SELECT * FROM signup_requests WHERE id=? AND state='pending'",(ident,)).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('signup-not-found')
  if decision=='reject':
   c.execute("UPDATE signup_requests SET state='rejected',decided=?,decided_by=? WHERE id=? AND state='pending'",(now,admin['id'],ident))
   audit_tx(c,admin['id'],'signup.rejected',row['username'],{'signup_id':ident}); c.commit()
   return {'id':ident,'state':'rejected'}
  if c.execute('SELECT 1 FROM users WHERE username=?',(row['username'],)).fetchone():
   c.rollback(); raise FileExistsError('username-exists')
  uid=str(uuid.uuid4()); quota=default_quota('user')
  stage=ROOT/'.provisioning'/uid; final=home_root(uid)
  try:
   stage.mkdir(parents=True,exist_ok=False); os.chmod(stage,0o700)
   c.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen) VALUES(?,?,?,?,?,?,?,?,?,?,?)',(uid,row['username'],'user',row['password_verifier'],quota,'active',0,0,now,now,now))
   c.execute("UPDATE signup_requests SET state='approved',decided=?,decided_by=?,user_id=? WHERE id=? AND state='pending'",(now,admin['id'],uid,ident))
   final.parent.mkdir(parents=True,exist_ok=True); os.replace(stage,final)
   audit_tx(c,admin['id'],'signup.approved',row['username'],{'signup_id':ident,'user_id':uid}); c.commit()
  except sqlite3.IntegrityError:
   c.rollback(); shutil.rmtree(stage,ignore_errors=True); raise FileExistsError('username-exists')
  except Exception:
   c.rollback(); shutil.rmtree(stage,ignore_errors=True); shutil.rmtree(final,ignore_errors=True); raise
  return {'id':ident,'state':'approved','user':{'id':uid,'username':row['username']}}
 finally: c.close()
def create_group(actor, name):
 """Any signed-in principal may start a group; the creator owns it."""
 valid_group_name(name); ident=str(uuid.uuid4()); now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  try:
   c.execute('INSERT INTO groups(id,name,created,owner_id) VALUES(?,?,?,?)',(ident,name,now,actor['id']))
  except sqlite3.IntegrityError:
   c.rollback(); raise FileExistsError('group-exists')
  audit_tx(c,actor['id'],'group.created',name,{'group_id':ident}); c.commit()
 finally: c.close()
 return {'id':ident,'name':name}
def delete_group(actor, group_id):
 if not group_is_manageable(actor,group_id): raise PermissionError('권한이 없습니다')
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT name FROM groups WHERE id=?',(group_id,)).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('group-not-found')
  c.execute('DELETE FROM group_members WHERE group_id=?',(group_id,))
  c.execute("DELETE FROM folder_grants WHERE subject_kind='group' AND subject_id=?",(group_id,))
  c.execute('DELETE FROM groups WHERE id=?',(group_id,))
  audit_tx(c,actor['id'],'group.deleted',row['name'],{'group_id':group_id}); c.commit()
 finally: c.close()
def set_group_member(actor, group_id, user_id, member):
 if not group_is_manageable(actor,group_id): raise PermissionError('권한이 없습니다')
 now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  group=c.execute('SELECT name FROM groups WHERE id=?',(group_id,)).fetchone()
  user=c.execute('SELECT username FROM users WHERE id=?',(user_id,)).fetchone()
  if not group or not user: c.rollback(); raise FileNotFoundError('group-or-user-not-found')
  if member: c.execute('INSERT OR IGNORE INTO group_members(group_id,user_id,added) VALUES(?,?,?)',(group_id,user_id,now))
  else: c.execute('DELETE FROM group_members WHERE group_id=? AND user_id=?',(group_id,user_id))
  audit_tx(c,actor['id'],'group.member.'+('added' if member else 'removed'),group['name'],{'group_id':group_id,'user_id':user_id}); c.commit()
 finally: c.close()
def create_team_folder(actor, name):
 """Any signed-in principal may create a shared folder and manages it by default."""
 valid_group_name(name); ident=str(uuid.uuid4()); storage=ident; now=int(time.time())
 root=team_root(); target=root/storage
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  try:
   c.execute('INSERT INTO team_folders(id,name,storage,created,created_by) VALUES(?,?,?,?,?)',(ident,name,storage,now,actor['id']))
  except sqlite3.IntegrityError:
   c.rollback(); raise FileExistsError('folder-exists')
  target.mkdir(mode=0o2770,exist_ok=False)
  audit_tx(c,actor['id'],'folder.created',name,{'folder_id':ident}); c.commit()
 except Exception:
  c.rollback(); shutil.rmtree(target,ignore_errors=True); raise
 finally: c.close()
 cooperative_permissions(target)
 sync_smb_team_shares()
 return {'id':ident,'name':name}
def set_folder_grant(actor, folder_id, subject_kind, subject_id, access):
 if subject_kind not in ('user','group') or access not in ('read','write','manage','none'): raise ValueError('invalid-grant')
 require_folder_manage(actor,folder_id)
 now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  folder=c.execute('SELECT name FROM team_folders WHERE id=?',(folder_id,)).fetchone()
  table='users' if subject_kind=='user' else 'groups'
  subject=c.execute('SELECT 1 FROM '+table+' WHERE id=?',(subject_id,)).fetchone()
  if not folder or not subject: c.rollback(); raise FileNotFoundError('folder-or-subject-not-found')
  if access=='none':
   c.execute('DELETE FROM folder_grants WHERE folder_id=? AND subject_kind=? AND subject_id=?',(folder_id,subject_kind,subject_id))
  else:
   c.execute('INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,?,?,?,?) '
             'ON CONFLICT(folder_id,subject_kind,subject_id) DO UPDATE SET access=excluded.access,granted=excluded.granted',
             (folder_id,subject_kind,subject_id,access,now))
  audit_tx(c,actor['id'],'folder.grant',folder['name'],{'folder_id':folder_id,'subject_kind':subject_kind,'subject_id':subject_id,'access':access}); c.commit()
 finally: c.close()
def delete_team_folder(actor, folder_id, force=False):
 """Remove a shared folder. Its contents must be empty unless force is set."""
 c=db()
 try:
  row=c.execute('SELECT name,storage FROM team_folders WHERE id=?',(folder_id,)).fetchone()
 finally: c.close()
 # Report a missing folder as missing rather than as a permission problem.
 if not row: raise FileNotFoundError('folder-not-found')
 require_folder_manage(actor,folder_id)
 target=team_root()/row['storage']
 if target.is_dir() and not target.is_symlink():
  visible=[entry for entry in target.iterdir() if not entry.name.startswith('.')]
  if visible and not force: raise FileExistsError('folder-not-empty')
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  c.execute('DELETE FROM folder_grants WHERE folder_id=?',(folder_id,))
  c.execute('DELETE FROM team_folders WHERE id=?',(folder_id,))
  audit_tx(c,actor['id'],'folder.deleted',row['name'],{'folder_id':folder_id,'forced':bool(force)}); c.commit()
 finally: c.close()
 # The row is gone first so a crash can never leave a folder pointing at deleted storage.
 shutil.rmtree(target,ignore_errors=True)
 sync_smb_team_shares()
 return {'id':folder_id,'deleted':True}
def visible_groups(actor):
 """Groups the principal owns or belongs to for the personal settings view."""
 c=db()
 try:
  rows=c.execute('SELECT DISTINCT g.id,g.name,g.owner_id FROM groups g '
                 'LEFT JOIN group_members m ON m.group_id=g.id '
                 'WHERE g.owner_id=? OR m.user_id=? ORDER BY g.name',(actor['id'],actor['id'])).fetchall()
  result=[]
  for row in rows:
   members=[m['user_id'] for m in c.execute('SELECT user_id FROM group_members WHERE group_id=?',(row['id'],)).fetchall()]
   result.append({'id':row['id'],'name':row['name'],'owner_id':row['owner_id'],
                  'members':members,'manageable':actor['role']=='admin' or row['owner_id']==actor['id']})
  return result
 finally: c.close()
def visible_directory(actor):
 """Names a principal may grant access to: never more than the account list."""
 c=db()
 try:
  rows=c.execute("SELECT id,username FROM users WHERE guest=0 AND state IN ('active','password_change_required') ORDER BY username").fetchall()
 finally: c.close()
 return [{'id':row['id'],'username':row['username']} for row in rows]
def list_groups():
 c=db()
 try:
  return [{'id':r['id'],'name':r['name'],'members':[m['user_id'] for m in
           c.execute('SELECT user_id FROM group_members WHERE group_id=?',(r['id'],)).fetchall()]}
          for r in c.execute('SELECT id,name FROM groups ORDER BY name').fetchall()]
 finally: c.close()
FOLDER_QUOTA_MAX=1<<50
def set_team_folder_quota(user, folder_id, quota_bytes):
 """Set one folder's byte ceiling. Zero means unlimited."""
 if isinstance(quota_bytes,bool) or not isinstance(quota_bytes,int) or quota_bytes<0 or quota_bytes>FOLDER_QUOTA_MAX:
  raise ValueError('invalid-folder-quota')
 if user['role']!='admin': require_folder_manage(user,folder_id)
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  if not c.execute('SELECT 1 FROM team_folders WHERE id=?',(folder_id,)).fetchone():
   c.rollback(); raise FileNotFoundError('folder-not-found')
  c.execute('UPDATE team_folders SET quota_bytes=? WHERE id=?',(quota_bytes,folder_id))
  audit_tx(c,user['id'],'folder.quota',folder_id,{'quota_bytes':quota_bytes}); c.commit()
 finally: c.close()
 return {'folder_id':folder_id,'quota_bytes':quota_bytes,'usage_bytes':team_folder_usage(folder_id)}
def team_folder_usage(folder_id):
 """Bytes stored in one team folder, ignoring a missing directory."""
 try: return usage(team_folder_root(folder_id))
 except (FileNotFoundError,ValueError,OSError): return 0
SMB_INCLUDE_NAME='.smb-teams.conf'
def smb_team_include_path():
 """Where the Samba container reads generated team shares from.

 The file lives in the data root because that is the one directory both the web
 service and the Samba container already share. Samba re-reads an included file
 on each connection, so a new folder becomes visible without recreating the
 container the way a Compose-level share would require.
 """
 return ROOT/SMB_INCLUDE_NAME
def render_smb_team_shares(folders):
 """Emit one share stanza per team folder, keyed by folder name.

 Access stays a filesystem decision: the directory is setgid to the shnas group
 and every member is in that group, so Samba does not need to duplicate the grant
 table. A name Samba cannot express as a share is skipped rather than escaped.
 """
 lines=['# Generated by shNAS. Do not edit; changes are overwritten.']
 for folder in sorted(folders,key=lambda entry:entry['name'].casefold()):
  name=folder['name']
  if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9 _.-]{0,63}',name): continue
  share=re.sub(r'\s+','_',name.strip())
  lines.append('[team_%s]'%share)
  lines.append(' path = /shares/teams/%s'%folder['storage'])
  lines.append(' valid users = @shnas')
  lines.append(' guest ok = no')
  lines.append(' read only = no')
  lines.append(' browseable = yes')
  lines.append(' force group = shnas')
  lines.append(' create mask = 0660')
  lines.append(' directory mask = 2770')
  lines.append(' hide dot files = yes')
  lines.append(' veto files = /.trash/.versions/.thumbs/.uploads/')
  lines.append(' follow symlinks = no')
  lines.append(' wide links = no')
  lines.append('')
 return '\n'.join(lines)+'\n'
def sync_smb_team_shares():
 """Rewrite the generated include atomically. Never raises into a request path."""
 try:
  c=db()
  try: folders=[{'name':row['name'],'storage':row['storage']} for row in
                c.execute('SELECT name,storage FROM team_folders ORDER BY name').fetchall()]
  finally: c.close()
  target=smb_team_include_path()
  body=render_smb_team_shares(folders)
  if target.is_file() and target.read_text(encoding='utf-8')==body: return False
  staged=target.with_name(target.name+'.'+secrets.token_hex(8)+'.tmp')
  staged.write_text(body,encoding='utf-8')
  os.chmod(staged,0o644)
  os.replace(staged,target)
  return True
 except OSError: return False
def list_team_folders():
 c=db()
 try:
  rows=c.execute('SELECT id,name,quota_bytes FROM team_folders ORDER BY name').fetchall()
  return [{'id':r['id'],'name':r['name'],'quota_bytes':r['quota_bytes'],'usage_bytes':team_folder_usage(r['id']),
           'grants':[dict(g) for g in
           c.execute('SELECT subject_kind,subject_id,access FROM folder_grants WHERE folder_id=?',(r['id'],)).fetchall()]}
          for r in rows]
 finally: c.close()
def accessible_team_folders(user):
 """Folders the principal may open, with the access level that applies."""
 c=db()
 try:
  rows=c.execute('SELECT id,name,quota_bytes FROM team_folders ORDER BY name').fetchall()
 finally: c.close()
 result=[]
 c=db()
 try:
  for row in rows:
   access=folder_access(user,row['id'])
   if not access: continue
   entry={'id':row['id'],'name':row['name'],'access':access,'manageable':access=='manage',
          'quota_bytes':row['quota_bytes'],'usage_bytes':team_folder_usage(row['id'])}
   if access=='manage':
    entry['grants']=[dict(grant) for grant in c.execute(
     'SELECT subject_kind,subject_id,access FROM folder_grants WHERE folder_id=?',(row['id'],)).fetchall()]
   result.append(entry)
 finally: c.close()
 return result
SNAPSHOT_MAX_PER_SCOPE=max(1,int(os.environ.get('NAS_SNAPSHOT_MAX','20')))
SNAPSHOT_MAX_FILES=max(1,int(os.environ.get('NAS_SNAPSHOT_MAX_FILES','200000')))
def snapshot_root():
 return internal_dir(ROOT,'.snapshots')
def valid_snapshot_label(label):
 if not isinstance(label,str) or not re.fullmatch(r'[^\x00-\x1f/\\]{1,80}',label): raise ValueError('invalid-snapshot-label')
 return label
def _clone_tree(source, target):
 """Copy the tree into a snapshot.

 A hard-link clone would be cheaper, but SMB and WebDAV clients can rewrite a
 file in place, and that mutates every name sharing the inode. Copying keeps a
 snapshot a real point-in-time view regardless of how a client writes.
 """
 files=0; total=0
 target.mkdir(mode=0o700,parents=True,exist_ok=False)
 for entry in sorted(source.rglob('*')):
  if entry.is_symlink(): continue
  relative=entry.relative_to(source)
  if any(part.startswith('.') for part in relative.parts): continue
  destination=target/relative
  if entry.is_dir():
   destination.mkdir(mode=0o700,exist_ok=True); continue
  if not entry.is_file(): continue
  files+=1
  if files>SNAPSHOT_MAX_FILES: raise ValueError('snapshot-too-large')
  destination.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
  fd=os.open(entry,os.O_RDONLY|os.O_NOFOLLOW)
  try:
   with os.fdopen(fd,'rb') as reader, destination.open('xb') as writer:
    shutil.copyfileobj(reader,writer)
  except Exception:
   destination.unlink(missing_ok=True); raise
  total+=destination.stat().st_size
 return files,total
def create_snapshot(user, scope, label):
 """Capture one point-in-time view of a scope without copying file contents."""
 valid_snapshot_label(label)
 root=principal_root(user,scope); require_folder_write(user,scope)
 ident=str(uuid.uuid4()); now=int(time.time()); storage=ident
 target=snapshot_root()/storage
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  live=c.execute("SELECT count(*) FROM snapshots WHERE owner_id=? AND scope=? AND state!='failed'",(user['id'],scope)).fetchone()[0]
  if live>=SNAPSHOT_MAX_PER_SCOPE: c.rollback(); raise FileExistsError('snapshot-limit-reached')
  c.execute("INSERT INTO snapshots(id,owner_id,scope,label,storage,state,created,updated) VALUES(?,?,?,?,?,'creating',?,?)",
            (ident,user['id'],scope,label,storage,now,now))
  c.commit()
 finally: c.close()
 try:
  with MUTATION_LOCK:
   files,total=_clone_tree(root,target)
 except Exception:
  shutil.rmtree(target,ignore_errors=True)
  c=db()
  try:
   c.execute("UPDATE snapshots SET state='failed',updated=? WHERE id=?",(int(time.time()),ident)); c.commit()
  finally: c.close()
  raise
 c=db()
 try:
  c.execute("UPDATE snapshots SET state='ready',files=?,bytes=?,updated=? WHERE id=? AND state='creating'",(files,total,int(time.time()),ident))
  audit_tx(c,user['id'],'snapshot.created',label,{'snapshot_id':ident,'scope':scope,'files':files,'bytes':total}); c.commit()
 finally: c.close()
 return {'id':ident,'label':label,'scope':scope,'files':files,'bytes':total,'state':'ready','created':now}
def list_snapshots(user, scope=None):
 c=db()
 try:
  if scope:
   rows=c.execute("SELECT id,label,scope,files,bytes,state,created FROM snapshots WHERE owner_id=? AND scope=? AND state='ready' ORDER BY created DESC,id",(user['id'],scope)).fetchall()
  else:
   rows=c.execute("SELECT id,label,scope,files,bytes,state,created FROM snapshots WHERE owner_id=? AND state='ready' ORDER BY created DESC,id",(user['id'],)).fetchall()
  return [dict(row) for row in rows]
 finally: c.close()
def owned_snapshot(user, snapshot_id):
 c=db()
 try:
  row=c.execute("SELECT * FROM snapshots WHERE id=? AND owner_id=? AND state='ready'",(snapshot_id,user['id'])).fetchone()
 finally: c.close()
 if not row: raise FileNotFoundError('snapshot-not-found')
 return row
def restore_snapshot(user, snapshot_id):
 """Swap the live tree for the snapshot, keeping the displaced tree as a snapshot."""
 row=owned_snapshot(user,snapshot_id)
 root=principal_root(user,row['scope']); require_folder_write(user,row['scope'])
 staged=snapshot_root()/(row['storage']+'.restore-'+secrets.token_hex(8))
 source=snapshot_root()/row['storage']
 if not source.is_dir() or source.is_symlink(): raise FileNotFoundError('snapshot-not-found')
 rollback=create_snapshot(user,row['scope'],'before restore '+time.strftime('%Y-%m-%d %H:%M'))
 with MUTATION_LOCK:
  files,total=_clone_tree(source,staged)
  try:
   for entry in list(root.iterdir()):
    if entry.name.startswith('.'): continue
    if entry.is_dir() and not entry.is_symlink(): shutil.rmtree(entry)
    else: entry.unlink()
   for entry in list(staged.iterdir()):
    os.replace(entry,root/entry.name)
  finally:
   shutil.rmtree(staged,ignore_errors=True)
 cooperative_permissions(root)
 c=db()
 try:
  audit_tx(c,user['id'],'snapshot.restored',row['label'],{'snapshot_id':snapshot_id,'scope':row['scope'],'rollback_id':rollback['id']}); c.commit()
 finally: c.close()
 return {'id':snapshot_id,'restored':True,'files':files,'bytes':total,'rollback_id':rollback['id']}
def delete_snapshot(user, snapshot_id):
 row=owned_snapshot(user,snapshot_id)
 shutil.rmtree(snapshot_root()/row['storage'],ignore_errors=True)
 c=db()
 try:
  c.execute('DELETE FROM snapshots WHERE id=? AND owner_id=?',(snapshot_id,user['id']))
  audit_tx(c,user['id'],'snapshot.deleted',row['label'],{'snapshot_id':snapshot_id}); c.commit()
 finally: c.close()
SNAPSHOT_SCHEDULE_MIN_INTERVAL=max(3600,int(os.environ.get('NAS_SNAPSHOT_MIN_INTERVAL','3600')))
SNAPSHOT_SCHEDULE_MAX=max(1,int(os.environ.get('NAS_SNAPSHOT_SCHEDULE_MAX','10')))
def valid_snapshot_schedule(interval_seconds, keep_count):
 if isinstance(interval_seconds,bool) or not isinstance(interval_seconds,int) or interval_seconds<SNAPSHOT_SCHEDULE_MIN_INTERVAL or interval_seconds>2592000:
  raise ValueError('invalid-snapshot-interval')
 if isinstance(keep_count,bool) or not isinstance(keep_count,int) or not 1<=keep_count<=SNAPSHOT_MAX_PER_SCOPE:
  raise ValueError('invalid-snapshot-keep')
 return interval_seconds,keep_count
def upsert_snapshot_schedule(user, scope, interval_seconds, keep_count, enabled=True):
 """One schedule per (owner, scope): re-saving replaces the previous timing."""
 valid_snapshot_schedule(interval_seconds,keep_count)
 principal_root(user,scope); require_folder_write(user,scope)
 now=int(time.time()); ident=str(uuid.uuid4()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  existing=c.execute('SELECT id FROM snapshot_schedules WHERE owner_id=? AND scope=?',(user['id'],scope)).fetchone()
  if not existing and c.execute('SELECT count(*) FROM snapshot_schedules WHERE owner_id=?',(user['id'],)).fetchone()[0]>=SNAPSHOT_SCHEDULE_MAX:
   c.rollback(); raise FileExistsError('snapshot-schedule-limit')
  if existing:
   ident=existing['id']
   c.execute('UPDATE snapshot_schedules SET interval_seconds=?,keep_count=?,enabled=?,next_run=? WHERE id=?',
             (interval_seconds,keep_count,1 if enabled else 0,now+interval_seconds,ident))
  else:
   c.execute('INSERT INTO snapshot_schedules(id,owner_id,scope,interval_seconds,keep_count,enabled,next_run,created) VALUES(?,?,?,?,?,?,?,?)',
             (ident,user['id'],scope,interval_seconds,keep_count,1 if enabled else 0,now+interval_seconds,now))
  audit_tx(c,user['id'],'snapshot.schedule.saved',scope,{'schedule_id':ident,'interval':interval_seconds,'keep':keep_count,'enabled':bool(enabled)})
  c.commit()
 finally: c.close()
 return {'id':ident,'scope':scope,'interval_seconds':interval_seconds,'keep_count':keep_count,'enabled':bool(enabled),'next_run':now+interval_seconds}
def list_snapshot_schedules(user):
 c=db()
 try:
  rows=c.execute('SELECT id,scope,interval_seconds,keep_count,enabled,last_run,last_state,next_run FROM snapshot_schedules WHERE owner_id=? ORDER BY created',(user['id'],)).fetchall()
 finally: c.close()
 return [{**dict(row),'enabled':bool(row['enabled'])} for row in rows]
def delete_snapshot_schedule(user, schedule_id):
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT scope FROM snapshot_schedules WHERE id=? AND owner_id=?',(schedule_id,user['id'])).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('snapshot-schedule-not-found')
  c.execute('DELETE FROM snapshot_schedules WHERE id=?',(schedule_id,))
  audit_tx(c,user['id'],'snapshot.schedule.deleted',row['scope'],{'schedule_id':schedule_id}); c.commit()
 finally: c.close()
 return {'id':schedule_id,'deleted':True}
def due_snapshot_schedules(now=None):
 now=int(time.time()) if now is None else now; c=db()
 try:
  return [dict(row) for row in c.execute(
   'SELECT id,owner_id,scope,interval_seconds,keep_count FROM snapshot_schedules '
   'WHERE enabled=1 AND next_run<=? ORDER BY next_run,id',(now,)).fetchall()]
 finally: c.close()
def prune_scheduled_snapshots(owner_id, scope, keep_count):
 """Keep the newest automatic snapshots for a scope and drop the rest."""
 c=db()
 try:
  rows=c.execute("SELECT id,storage FROM snapshots WHERE owner_id=? AND scope=? AND label LIKE 'auto %' AND state='ready' "
                 'ORDER BY created DESC,id LIMIT -1 OFFSET ?',(owner_id,scope,keep_count)).fetchall()
 finally: c.close()
 removed=0
 for row in rows:
  shutil.rmtree(snapshot_root()/row['storage'],ignore_errors=True)
  c=db()
  try:
   c.execute('DELETE FROM snapshots WHERE id=?',(row['id'],)); c.commit()
  finally: c.close()
  removed+=1
 return removed
def run_snapshot_schedule(schedule, now=None):
 """Take one scheduled snapshot and advance the timer, success or failure."""
 now=int(time.time()) if now is None else now
 c=db()
 try: owner=c.execute('SELECT * FROM users WHERE id=?',(schedule['owner_id'],)).fetchone()
 finally: c.close()
 state='succeeded'; created=None
 if not owner or owner['state']!='active': state='skipped'
 else:
  label='auto '+time.strftime('%Y-%m-%d %H:%M',time.localtime(now))
  try:
   created=create_snapshot(owner,schedule['scope'],label)
   prune_scheduled_snapshots(schedule['owner_id'],schedule['scope'],int(schedule['keep_count']))
  except FileExistsError:
   # The scope is at its ceiling; prune the automatic history and retry once.
   prune_scheduled_snapshots(schedule['owner_id'],schedule['scope'],max(1,int(schedule['keep_count'])-1))
   try: created=create_snapshot(owner,schedule['scope'],label)
   except Exception: state='failed'
  except Exception: state='failed'
 c=db()
 try:
  c.execute('UPDATE snapshot_schedules SET last_run=?,last_state=?,next_run=? WHERE id=?',
            (now,state,now+int(schedule['interval_seconds']),schedule['id'])); c.commit()
 finally: c.close()
 return {'id':schedule['id'],'state':state,'snapshot_id':(created or {}).get('id')}
def run_due_snapshot_schedules(now=None):
 results=[]
 for schedule in due_snapshot_schedules(now):
  try: results.append(run_snapshot_schedule(schedule,now))
  except Exception: continue
 return results
BACKUP_MIN_INTERVAL=max(3600,int(os.environ.get('NAS_BACKUP_MIN_INTERVAL','3600')))
BACKUP_MAX_SCHEDULES=max(1,int(os.environ.get('NAS_BACKUP_MAX_SCHEDULES','20')))
def valid_backup_target(target):
 if not isinstance(target,str) or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9 _./:-]{0,255}',target): raise ValueError('invalid-backup-target')
 return target
def create_backup_schedule(admin, scope, target, interval_seconds, keep_count):
 """Register one recurring backup with its retention window."""
 valid_backup_target(target)
 if not isinstance(interval_seconds,int) or interval_seconds<BACKUP_MIN_INTERVAL: raise ValueError('invalid-backup-interval')
 if not isinstance(keep_count,int) or not 1<=keep_count<=365: raise ValueError('invalid-backup-retention')
 if scope!='shared' and not scope.startswith('team:') and scope!='home': raise ValueError('invalid-backup-scope')
 ident=str(uuid.uuid4()); now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  if c.execute('SELECT count(*) FROM backup_schedules').fetchone()[0]>=BACKUP_MAX_SCHEDULES:
   c.rollback(); raise FileExistsError('backup-schedule-limit')
  c.execute('INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by) '
            'VALUES(?,?,?,?,?,1,?,?,?)',(ident,scope,target,interval_seconds,keep_count,now+interval_seconds,now,admin['id']))
  audit_tx(c,admin['id'],'backup.schedule.created',target,{'schedule_id':ident,'scope':scope,'interval':interval_seconds,'keep':keep_count}); c.commit()
 finally: c.close()
 return {'id':ident,'scope':scope,'target':target,'interval_seconds':interval_seconds,'keep_count':keep_count,'enabled':True,'next_run':now+interval_seconds}
def update_backup_schedule(admin, schedule_id, enabled):
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT target FROM backup_schedules WHERE id=?',(schedule_id,)).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('backup-schedule-not-found')
  c.execute('UPDATE backup_schedules SET enabled=? WHERE id=?',(1 if enabled else 0,schedule_id))
  audit_tx(c,admin['id'],'backup.schedule.'+('enabled' if enabled else 'disabled'),row['target'],{'schedule_id':schedule_id}); c.commit()
 finally: c.close()
 return {'id':schedule_id,'enabled':bool(enabled)}
def run_backup_schedule_now(admin, schedule_id):
 c=db(); now=int(time.time())
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT target,enabled FROM backup_schedules WHERE id=?',(schedule_id,)).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('backup-schedule-not-found')
  if not row['enabled']: c.rollback(); raise ValueError('backup-schedule-disabled')
  c.execute('UPDATE backup_schedules SET next_run=? WHERE id=?',(now,schedule_id))
  audit_tx(c,admin['id'],'backup.schedule.run_now',row['target'],{'schedule_id':schedule_id}); c.commit()
 finally: c.close()
 return {'id':schedule_id,'state':'queued','next_run':now}
def delete_backup_schedule(admin, schedule_id):
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT target FROM backup_schedules WHERE id=?',(schedule_id,)).fetchone()
  if not row: c.rollback(); raise FileNotFoundError('backup-schedule-not-found')
  c.execute('DELETE FROM backup_schedules WHERE id=?',(schedule_id,))
  audit_tx(c,admin['id'],'backup.schedule.deleted',row['target'],{'schedule_id':schedule_id}); c.commit()
 finally: c.close()
def list_backup_schedules():
 c=db()
 try:
  rows=c.execute('SELECT id,scope,target,interval_seconds,keep_count,enabled,last_run,last_state,next_run FROM backup_schedules ORDER BY created').fetchall()
  runs={}
  for run in c.execute("SELECT schedule_id,state,started,finished,detail FROM backup_runs ORDER BY started DESC").fetchall():
   runs.setdefault(run['schedule_id'],[]).append(dict(run))
  return [{**dict(row),'enabled':bool(row['enabled']),'runs':runs.get(row['id'],[])[:5]} for row in rows]
 finally: c.close()
def create_restore_request(admin, target, snapshot_id, mode):
 """Queue an administrator-approved restore or non-destructive verification."""
 valid_backup_target(target)
 if (not isinstance(snapshot_id,str) or
     not re.fullmatch(r'[A-Za-z0-9._-]{1,128}',snapshot_id)):
  raise ValueError('invalid-snapshot-id')
 if mode not in ('restore','verify'): raise ValueError('invalid-restore-mode')
 keyring_env=os.environ.get('NAS_BACKUP_KEYRING_ENV','NAS_BACKUP_KEYRING')
 kek_env=os.environ.get('NAS_BACKUP_KEK_ENV','NAS_BACKUP_KEK')
 if (not re.fullmatch(r'[A-Z_][A-Z0-9_]{0,127}',keyring_env) or
     not re.fullmatch(r'[A-Z_][A-Z0-9_]{0,127}',kek_env)):
  raise ValueError('invalid-backup-secret-ref')
 ident=str(uuid.uuid4()); now=int(time.time()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  c.execute('INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,requested_by,created,updated) VALUES(?,?,?,?,?,?,?, ?,?,?)',
            (ident,target,snapshot_id,mode,keyring_env,kek_env,'queued',admin['id'],now,now))
  audit_tx(c,admin['id'],'backup.restore.'+mode,target,{'request_id':ident,'snapshot_id':snapshot_id})
  c.commit()
 finally: c.close()
 return {'id':ident,'target':target,'snapshot_id':snapshot_id,'mode':mode,'state':'queued','created':now}
def list_restore_requests():
 c=db()
 try:
  return [dict(row) for row in c.execute(
   'SELECT id,target,snapshot_id,mode,state,detail,created,started,finished,updated '
   'FROM restore_requests ORDER BY created DESC,id DESC LIMIT 50').fetchall()]
 finally: c.close()
def due_backup_schedules(now=None):
 """Schedules whose next run has arrived, oldest first."""
 now=int(time.time()) if now is None else now; c=db()
 try:
  return [dict(row) for row in c.execute(
   'SELECT id,scope,target,interval_seconds,keep_count FROM backup_schedules '
   'WHERE enabled=1 AND next_run<=? ORDER BY next_run,id',(now,)).fetchall()]
 finally: c.close()
def record_backup_run(schedule_id, scope, target, state, detail='', now=None):
 """Record one attempt and advance the schedule; prune history beyond retention."""
 now=int(time.time()) if now is None else now; ident=str(uuid.uuid4()); c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  schedule=c.execute('SELECT interval_seconds,keep_count FROM backup_schedules WHERE id=?',(schedule_id,)).fetchone()
  finished=now if state in ('succeeded','failed') else None
  c.execute('INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished) VALUES(?,?,?,?,?,?,?,?)',
            (ident,schedule_id,scope,target,state,detail[:512],now,finished))
  if schedule:
   c.execute('UPDATE backup_schedules SET last_run=?,last_state=?,next_run=? WHERE id=?',
             (now,state,now+int(schedule['interval_seconds']),schedule_id))
   keep=int(schedule['keep_count'])
   stale=[row['id'] for row in c.execute(
    'SELECT id FROM backup_runs WHERE schedule_id=? ORDER BY started DESC,id LIMIT -1 OFFSET ?',(schedule_id,keep)).fetchall()]
   for old in stale: c.execute('DELETE FROM backup_runs WHERE id=?',(old,))
  c.commit()
 finally: c.close()
 return {'id':ident,'state':state}
def purge_user(admin, user_id):
 """Delete a principal outright: its rows, its home directory, and its snapshots.

 This is irreversible and deliberately separate from retiring an account, which
 only blocks sign-in while preserving history.
 """
 if user_id==admin['id']: raise ValueError('self-purge-unsupported')
 storage=[]
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  target=c.execute('SELECT id,username,role,state FROM users WHERE id=?',(user_id,)).fetchone()
  if not target: c.rollback(); raise FileNotFoundError('user-not-found')
  if target['role']=='admin' and c.execute("SELECT count(*) FROM users WHERE role='admin' AND state='active' AND id!=?",(user_id,)).fetchone()[0]<1:
   c.rollback(); raise ValueError('last-active-admin')
  storage=[row['storage'] for row in c.execute('SELECT storage FROM snapshots WHERE owner_id=?',(user_id,)).fetchall()]
  # Order matters only where a row would otherwise be orphaned; SQLite has no
  # cascade here, so every reference is cleared explicitly.
  for statement in (
   'DELETE FROM sessions WHERE user_id=?',
   'DELETE FROM devices WHERE user_id=?',
   'DELETE FROM recovery_codes WHERE user_id=?',
   'DELETE FROM security_credentials WHERE user_id=?',
   'DELETE FROM encrypted_vault_items WHERE user_id=?',
   'DELETE FROM encrypted_vault_folders WHERE user_id=?',
   'DELETE FROM encrypted_vaults WHERE user_id=?',
   'DELETE FROM dav_passwords WHERE owner_id=?',
   'DELETE FROM dav_locks WHERE owner_id=?',
   'DELETE FROM quota_reservations WHERE user_id=?',
   'DELETE FROM file_metadata WHERE owner_id=?',
   'DELETE FROM media_assets WHERE owner_id=?',
   'DELETE FROM media_index_outbox WHERE owner_id=?',
   'DELETE FROM notification_config WHERE user_id=?',
   'DELETE FROM notification_events WHERE owner_id=?',
   'DELETE FROM group_members WHERE user_id=?',
   "DELETE FROM folder_grants WHERE subject_kind='user' AND subject_id=?",
   'DELETE FROM snapshot_schedules WHERE owner_id=?',
   'DELETE FROM snapshots WHERE owner_id=?',
   "DELETE FROM settings WHERE name='shared_ttl:'||?",
   'DELETE FROM shared_expiries WHERE owner_id=?',
   'DELETE FROM shared_path_owners WHERE owner_id=?',
   'DELETE FROM guest_file_credentials WHERE owner_id=?',
   'DELETE FROM trash_journal WHERE actor_id=?',
   'DELETE FROM trash WHERE owner_id=?',
   'DELETE FROM mutation_journal WHERE actor_id=?',
   'DELETE FROM upload_publications WHERE owner_id=?',
   'DELETE FROM upload_sessions WHERE owner_id=?',
   'DELETE FROM versions WHERE owner_id=?',
   'DELETE FROM shares WHERE owner_id=?',
   'DELETE FROM signup_requests WHERE user_id=?',
   'DELETE FROM user_usage WHERE user_id=?',
   'UPDATE worker_jobs SET submitter_id=NULL WHERE submitter_id=?',
   'UPDATE backup_schedules SET created_by=NULL WHERE created_by=?',
   'UPDATE restore_requests SET requested_by=NULL WHERE requested_by=?',
   'UPDATE team_folders SET created_by=NULL WHERE created_by=?',
   'UPDATE audit_log SET actor_id=NULL WHERE actor_id=?'):
   try: c.execute(statement,(user_id,))
   except sqlite3.OperationalError: continue
  c.execute('DELETE FROM users WHERE id=?',(user_id,))
  audit_tx(c,admin['id'],'admin.user.purged',target['username'],{'user_id':user_id,'role':target['role']})
  c.commit()
 finally: c.close()
 # Filesystem cleanup happens after the row is gone so a crash cannot leave a
 # live account pointing at a deleted home.
 for name in storage: shutil.rmtree(snapshot_root()/name,ignore_errors=True)
 try: shutil.rmtree(home_root(user_id),ignore_errors=True)
 except (ValueError,FileNotFoundError): pass
 try: vault_secure_remove_tree(vault_root(user_id))
 except (ValueError,FileNotFoundError): pass
 return {'id':user_id,'purged':True}
def pending_signups():
 c=db()
 try:
  return [{'id':r['id'],'username':r['username'],'requested':r['requested']} for r in
          c.execute("SELECT id,username,requested FROM signup_requests WHERE state='pending' ORDER BY requested,id").fetchall()]
 finally: c.close()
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
SHARE_UNLOCK_TTL=max(60,int(os.environ.get('NAS_SHARE_UNLOCK_TTL','1800')))
def share_unlock_token(capability, expires):
 """A signed, expiring grant so a browser can fetch a protected link without JS headers."""
 payload=('%s.%d'%(capability,expires)).encode()
 mac=hmac.new(SECRET,b'shnas/share-unlock/v1\0'+payload,hashlib.sha256).hexdigest()[:32]
 return '%d.%s'%(expires,mac)
def share_unlock_valid(capability, token, now=None):
 now=int(time.time()) if now is None else now
 if not isinstance(token,str) or '.' not in token: return False
 stamp,_,mac=token.partition('.')
 try: expires=int(stamp)
 except ValueError: return False
 if expires<=now or expires>now+SHARE_UNLOCK_TTL*2: return False
 return hmac.compare_digest(share_unlock_token(capability,expires),token)
def share_cookie_suffix(capability):
 return hashlib.sha256(capability.encode()).hexdigest()[:16]
def share_needs_password(capability):
 c=db()
 try: row=c.execute('SELECT password_verifier FROM shares WHERE id=?',(capability,)).fetchone()
 finally: c.close()
 return bool(row and row['password_verifier'])
def authorize_share(capability, password, consume=False, remote='', unlocked=False):
 """Atomically validate a secret capability and reserve one GET transfer."""
 now=int(time.time()); key=(remote,capability)
 if share_rate_limited(key,now): return None,'throttled'
 c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  row=c.execute('SELECT * FROM shares WHERE id=?',(capability,)).fetchone()
  if not row or row['revoked'] or (row['expires'] and row['expires']<=now): c.rollback(); return None,'missing'
  verifier=row['password_verifier']
  if verifier and unlocked: verifier=None
  if verifier and not verify_password(password or '',verifier):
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
DEVICE_COOKIE='nas_device_id'
DEVICE_COOKIE_PREFIX='nas_device_'
def device_cookie_name(user_id=None):
 if not isinstance(user_id,str) or not user_id:return DEVICE_COOKIE
 # Keep the account identity out of the cookie name while retaining one stable
 # trusted-device token per account in the same browser.
 return DEVICE_COOKIE_PREFIX+hashlib.sha256(user_id.encode()).hexdigest()[:32]
def device_cookie_value(cookies,user_id):
 scoped=cookies.get(device_cookie_name(user_id))
 if scoped:return scoped.value
 # Migrate the old single-cookie format on its first post-upgrade login.
 legacy=cookies.get(DEVICE_COOKIE)
 return legacy.value if legacy else ''
def device_cookie_header(device_id, secure='', user_id=None):
 return f'{device_cookie_name(user_id)}={device_id}; Max-Age={DEVICE_TRUST_TTL}; HttpOnly; SameSite=Strict; Path=/{secure}'
def device_label(user_agent):
 ua=str(user_agent or '').lower()
 if 'iphone' in ua or 'ipad' in ua: platform='iOS'
 elif 'android' in ua: platform='Android'
 elif 'windows' in ua: platform='Windows'
 elif 'mac os x' in ua or 'macintosh' in ua: platform='macOS'
 elif 'linux' in ua: platform='Linux'
 else: platform='Unknown OS'
 if 'edg/' in ua: browser='Edge'
 elif 'firefox/' in ua: browser='Firefox'
 elif 'chrome/' in ua or 'chromium/' in ua: browser='Chrome'
 elif 'safari/' in ua and 'chrome/' not in ua: browser='Safari'
 else: browser='Browser'
 return browser+' · '+platform
def ensure_device(user, supplied='', user_agent='', now=None):
 now=int(time.time()) if now is None else int(now)
 ident=str(supplied or '')
 c=db()
 try:
  row=c.execute('SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0',(ident,user['id'])).fetchone() if re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident) else None
  if row:
   c.execute('UPDATE devices SET last_seen=?,label=? WHERE id=? AND user_id=?',(now,device_label(user_agent),ident,user['id'])); c.commit(); return ident
  ident=secrets.token_urlsafe(24)
  c.execute('INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES(?,?,?,?,?,0)',(ident,user['id'],device_label(user_agent),now,now)); c.commit(); return ident
 finally: c.close()
def registered_device(user, supplied=''):
 """Return a live device id only when the browser presents this user's device token."""
 ident=str(supplied or '')
 if not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident): return None
 c=db()
 try:
  row=c.execute('SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0',(ident,user['id'])).fetchone()
  return row['id'] if row else None
 finally: c.close()
def make_session(user, restricted=False, device_id=None, reuse_device=False):
 sid=secrets.token_urlsafe(32); csrf=secrets.token_urlsafe(24); now=int(time.time()); exp=now+SESSION_TTL; c=db()
 try:
  c.execute('BEGIN IMMEDIATE')
  # Prune this account's dead rows so repeated sign-ins do not pile up forever.
  c.execute('DELETE FROM sessions WHERE user_id=? AND (expires<=? OR revoked=1 OR epoch<?)',(user['id'],now,user['session_epoch']))
  if reuse_device and device_id:
   existing=c.execute('SELECT id,csrf FROM sessions WHERE user_id=? AND device_id=? AND revoked=0 AND expires>? AND epoch=? ORDER BY created DESC LIMIT 1',(user['id'],device_id,now,user['session_epoch'])).fetchone()
   if existing:
    # Older releases could already have created several live sessions for one
    # browser. Keep the newest one and retire the duplicates during re-login.
    c.execute('UPDATE sessions SET revoked=1 WHERE user_id=? AND device_id=? AND revoked=0 AND id<>?',(user['id'],device_id,existing['id']))
    c.execute('UPDATE sessions SET expires=?,restricted=? WHERE id=? AND user_id=? AND revoked=0',(exp,int(restricted),existing['id'],user['id']))
    c.commit(); return existing['id'],existing['csrf']
  c.execute('INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES(?,?,?,?,?,?,?, ?,?)',(sid,user['id'],csrf,exp,user['session_epoch'],0,int(restricted),now,device_id))
  c.commit()
 finally: c.close()
 return sid,csrf

class Handler(BaseHTTPRequestHandler):
 server_version='shNAS/2.1'
 def json(self,data,status=200,headers=None,v2=False):
  if v2: data={'request_id':secrets.token_hex(8),**data}
  b=json.dumps(data,ensure_ascii=False).encode(); self.send_response(status); self.send_header('Content-Type','application/json; charset=utf-8'); self.send_header('Content-Length',str(len(b))); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization')
  if getattr(self,'_device_cookie_id',''):
   secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
   self.send_header('Set-Cookie',device_cookie_header(self._device_cookie_id,secure,getattr(self,'_device_cookie_user_id',None)))
  for k,v in (headers or {}).items(): self.send_header(k,v)
  self.end_headers(); self.wfile.write(b)
 def error2(self,code,status,message=None,details=None):
  e={'code':code,'message':message or code};
  if details is not None:e['details']=details
  self.json({'error':e},status,v2=True)
 def office_callback(self,u):
  """Accept the document server's save notice and write the edited bytes back.

  ONLYOFFICE calls this with `status` 2 or 6 when a document is ready to store.
  Everything is verified independently of the caller: the grant proves which file
  the session was for, the JWT proves the notice came from the document server,
  and the bytes are fetched from the URL it supplies rather than from its body.
  """
  q=urllib.parse.parse_qs(u.query)
  if not office_enabled(): return self.error2('office-disabled',503)
  owner=q.get('owner',[''])[0]; scope=q.get('scope',['home'])[0]
  relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  mode=office_grant_valid(owner,scope,relative,grant)
  if mode!='edit': return self.error2('forbidden',403)
  try: payload=self.body(limit=1048576)
  except (ValueError,json.JSONDecodeError): return self.error2('invalid-office-callback',400)
  # The document server signs its own traffic; an unsigned notice is not trusted.
  token=payload.get('token') or self.headers.get('Authorization','').removeprefix('Bearer ').strip()
  claims=office_jwt_payload(token) if token else None
  if claims is None: return self.error2('forbidden',403)
  body=claims.get('payload') if isinstance(claims.get('payload'),dict) else claims
  status=body.get('status')
  # 1 and 4 mean "being edited" and "closed with no change": nothing to store.
  if status in (1,4): return self.json({'error':0})
  if status not in (2,6): return self.json({'error':0})
  url=body.get('url')
  if not isinstance(url,str) or not url: return self.error2('invalid-office-callback',400)
  user=load_user(owner)
  if not user: return self.error2('forbidden',403)
  try:
   root=principal_root(user,scope); require_folder_write(user,scope); require_shared_owner(user,scope,relative)
  except PermissionError: return self.error2('forbidden',403)
  try: target=scoped_path(root,relative)
  except ValueError: return self.error2('invalid-path',400)
  if target.is_symlink() or not target.is_file(): return self.error2('not-found',404)
  try: edited=office_fetch_result(url)
  except ValueError as error: return self.error2(str(error),502)
  except OSError: return self.error2('office-unreachable',502)
  try: office_store_result(user,scope,root,target,edited)
  except OverflowError as error: return self.error2(str(error) or 'quota-exceeded',507)
  except OSError: return self.error2('office-store-failed',500)
  audit2(user['id'],'office.save',relative,str(status))
  # Media indexing is a separate feature; an editing save must not depend on it.
  try: index_media(user,scope,root,target)
  except (PermissionError,ValueError,OSError): pass
  return self.json({'error':0})
 def office_save_as(self,u,d):
  x=self.user(csrf=True,v2=True,files=True)
  if not x:return
  q=urllib.parse.parse_qs(u.query); owner=q.get('owner',[''])[0]
  scope=q.get('scope',['home'])[0]; relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  if set(d)-{'v','source_url','name','file_type','directory'} or d.get('v')!=1:
   return self.error2('invalid-office-save-as',400)
  mode=office_grant_valid(owner,scope,relative,grant)
  if owner!=x['id'] or mode!='edit':return self.error2('forbidden',403)
  try: root=principal_root(x,scope); require_folder_write(x,scope); target=scoped_path(root,relative)
  except (PermissionError,ValueError): return self.error2('forbidden',403)
  if target.is_symlink() or not target.is_file():return self.error2('forbidden',403)
  try: require_shared_owner(x,scope,relative)
  except PermissionError:return self.error2('shared-owner-required',403)
  if not office_editable(target.name):return self.error2('unsupported-media',415)
  name=d.get('name'); file_type=str(d.get('file_type','')).lower().lstrip('.')
  if not isinstance(name,str) or not name.strip() or not isinstance(d.get('source_url'),str):
   return self.error2('invalid-office-save-as',400)
  name=name.strip()
  try: valid_name(name)
  except ValueError:return self.error2('invalid-save-as-name',400)
  suffix=PurePosixPath(name).suffix.lower()
  if file_type not in {value.lstrip('.') for value in OFFICE_SAVE_AS_TYPES} or suffix!=('.'+file_type):
   return self.error2('invalid-save-as-name',400)
  directory=d.get('directory','')
  if not isinstance(directory,str): return self.error2('invalid-save-as-path',400)
  try: destination_dir=scoped_path(root,directory)
  except ValueError: return self.error2('invalid-save-as-path',400)
  if destination_dir.is_symlink() or not destination_dir.is_dir(): return self.error2('invalid-save-as-path',400)
  destination=destination_dir/name
  try: payload=office_fetch_result(d['source_url'])
  except ValueError as error:return self.error2(str(error),502)
  except OSError:return self.error2('office-unreachable',502)
  try:
   store_new_file(x,scope,root,destination,payload,'office-copy')
   if scope=='shared':
    if is_guest(x): inherit_guest_file_policy(x,scope,relative,rel(destination,root))
    else: register_shared_owner(x['id'],rel(destination,root))
  except FileExistsError:return self.error2('destination-exists',409)
  except PermissionError:
   destination.unlink(missing_ok=True); return self.error2('guest-file-password-invalid',403)
  except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',507)
  except OSError:return self.error2('office-store-failed',500)
  audit2(x['id'],'office.save_as',rel(destination,root),str(len(payload)))
  return self.json({'saved':True,'size':len(payload),'path':rel(destination,root)},v2=True)
 def office_convert_save(self,u,d):
  """Convert the current editor result to an image and save it in the NAS."""
  x=self.user(csrf=True,v2=True,files=True)
  if not x:return
  q=urllib.parse.parse_qs(u.query); owner=q.get('owner',[''])[0]
  scope=q.get('scope',['home'])[0]; relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  if set(d)-{'v','source_url','source_type','name','file_type','directory'} or d.get('v')!=1:
   return self.error2('invalid-office-convert',400)
  mode=office_grant_valid(owner,scope,relative,grant)
  if owner!=x['id'] or mode!='edit':return self.error2('forbidden',403)
  try: root=principal_root(x,scope); require_folder_write(x,scope); target=scoped_path(root,relative)
  except (PermissionError,ValueError): return self.error2('forbidden',403)
  if target.is_symlink() or not target.is_file():return self.error2('forbidden',403)
  try: require_shared_owner(x,scope,relative)
  except PermissionError:return self.error2('shared-owner-required',403)
  if not office_editable(target.name):return self.error2('unsupported-media',415)
  name=d.get('name'); output_type=str(d.get('file_type','')).lower().lstrip('.')
  source_type=str(d.get('source_type','pdf')).lower().lstrip('.')
  if not isinstance(name,str) or not name.strip() or not isinstance(d.get('source_url'),str):
   return self.error2('invalid-office-convert',400)
  name=name.strip()
  try: valid_name(name)
  except ValueError:return self.error2('invalid-save-as-name',400)
  suffix=PurePosixPath(name).suffix.lower()
  if suffix!=('.'+output_type) or ('.'+output_type) not in OFFICE_IMAGE_OUTPUTS or source_type!='pdf':
   return self.error2('invalid-save-as-name',400)
  directory=d.get('directory','')
  if not isinstance(directory,str):return self.error2('invalid-save-as-path',400)
  try: destination_dir=scoped_path(root,directory)
  except ValueError:return self.error2('invalid-save-as-path',400)
  if destination_dir.is_symlink() or not destination_dir.is_dir():return self.error2('invalid-save-as-path',400)
  try: source=office_fetch_result(d['source_url'])
  except ValueError as error:return self.error2(str(error),502)
  except OSError:return self.error2('office-unreachable',502)
  try: payload=office_convert_bytes(source,source_type,output_type,name)
  except TimeoutError:return self.error2('office-convert-timeout',504)
  except ValueError as error:return self.error2(str(error),415)
  except OSError:return self.error2('office-convert-failed',502)
  destination=destination_dir/name
  try:
   store_new_file(x,scope,root,destination,payload,'office-image-copy')
   if scope=='shared':
    if is_guest(x): inherit_guest_file_policy(x,scope,relative,rel(destination,root))
    else: register_shared_owner(x['id'],rel(destination,root))
  except FileExistsError:return self.error2('destination-exists',409)
  except PermissionError:
   destination.unlink(missing_ok=True); return self.error2('guest-file-password-invalid',403)
  except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',507)
  except OSError:return self.error2('office-store-failed',500)
  audit2(x['id'],'office.convert_image',rel(destination,root),str(len(payload)))
  return self.json({'saved':True,'size':len(payload),'path':rel(destination,root)},v2=True)
 def share_unlock(self,capability):
  """Verify the link password once and hand back a signed, expiring cookie."""
  now=int(time.time())
  if share_rate_limited((self.remote_ip(),capability),now): return self.share_gate(capability,True)
  size=int(self.headers.get('Content-Length','0') or 0)
  if size<0 or size>4096: return self.share_gate(capability,True)
  fields=urllib.parse.parse_qs(self.rfile.read(size).decode('utf-8','replace'))
  password=fields.get('password',[''])[0]
  found,_=authorize_share(capability,password,False,self.remote_ip())
  if not found: return self.share_gate(capability,True)
  expires=now+SHARE_UNLOCK_TTL
  secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
  self.send_response(303); self.send_header('Location','/s/'+capability)
  self.send_header('Set-Cookie','nas_share_%s=%s; Max-Age=%d; HttpOnly; SameSite=Lax; Path=/s/%s%s'
                   %(share_cookie_suffix(capability),share_unlock_token(capability,expires),SHARE_UNLOCK_TTL,capability,secure))
  self.send_header('Content-Length','0'); self.security(); self.send_header('Cache-Control','private, no-store'); self.end_headers()
 def share_gate(self,capability,failed=False):
  """Ask for the link password with a self-contained page (no app shell, no session)."""
  title='보호된 공유 링크 / Protected link'
  warn='<p class="bad">비밀번호가 올바르지 않습니다. / That password is not correct.</p>' if failed else ''
  body=('<!doctype html><html lang="ko"><head><meta charset="utf-8">'
        '<meta name="viewport" content="width=device-width,initial-scale=1">'
        '<title>'+title+'</title><link rel="stylesheet" href="/assets/app.css"></head>'
        '<body class="share-gate"><main class="gate-card"><h1>'+title+'</h1>'
        '<p>이 링크는 비밀번호로 보호되어 있습니다. / This link is password protected.</p>'+warn+
        '<form method="post" action="/s/'+capability+'/unlock">'
        '<label for="sharePassword">비밀번호 / Password</label>'
        '<input id="sharePassword" name="password" type="password" autocomplete="current-password" required autofocus>'
        '<button class="lime" type="submit">열기 / Unlock</button></form></main></body></html>').encode()
  self.send_response(401); self.send_header('Content-Type','text/html; charset=utf-8')
  self.send_header('Content-Length',str(len(body))); self.security()
  self.send_header('Cache-Control','private, no-store'); self.end_headers()
  if self.command!='HEAD': self.wfile.write(body)
 def file_request_page(self,capability):
  """Render the public upload page for an upload-only share.

  The page contains no session state. The browser sends each selected file to
  the existing PUT endpoint, so large files still use the streaming path.
  """
  if not re.fullmatch(r'[A-Za-z0-9_-]{1,128}',capability):
   return self.json({'error':'not-found'},404)
  c=db()
  try: row=c.execute('SELECT path,expires,revoked,password_verifier FROM shares WHERE id=? AND upload_only=1',(capability,)).fetchone()
  finally: c.close()
  now=int(time.time())
  if not row or row['revoked'] or (row['expires'] and row['expires']<=now):
   return self.json({'error':'not-found'},404)
  endpoint='/r/'+urllib.parse.quote(capability,safe='')
  target=html.escape(PurePosixPath(row['path']).name or 'Shared',quote=True)
  protected='1' if row['password_verifier'] else '0'
  body=("<!doctype html><html lang='ko'><head><meta charset='utf-8'>"
        "<meta name='viewport' content='width=device-width,initial-scale=1'>"
        "<title>파일 요청 · shNAS</title><link rel='stylesheet' href='/assets/app.css'>"
        "</head><body class='request-page'><main class='request-card' data-request-endpoint='"+endpoint+"' data-password-required='"+protected+"'>"
        "<p class='kicker'>shNAS</p><h1>파일 요청 / File request</h1>"
        "<p class='muted'>Shared에 파일을 올려 주세요. / Upload files to this shared folder.</p>"
        "<p class='request-target'>업로드 대상 / Destination: <b>"+target+"</b></p>"
        "<form id='requestForm' class='form'>"
        "<label>파일 / Files<input id='requestFiles' type='file' multiple required></label>"
        "<label id='requestPasswordLabel'>비밀번호 / Password<input id='requestPassword' type='password' autocomplete='current-password'></label>"
        "<button class='lime' type='submit'>파일 올리기 / Upload files</button></form>"
        "<p id='requestStatus' class='muted' role='status'></p><ul id='requestResults'></ul>"
        "</main><script src='/assets/request.js' defer></script></body></html>").encode()
  self.send_response(200); self.send_header('Content-Type','text/html; charset=utf-8'); self.send_header('Content-Length',str(len(body)))
  self.security(); self.send_header('Cache-Control','no-store'); self.end_headers()
  if self.command!='HEAD': self.wfile.write(body)
 def office_security(self):
  """Headers for the editor page only: the document server needs its own origin.

  The app-wide policy forbids third-party script and any framing at all, which is
  right for every other page. Relaxing it globally to host an editor would give up
  that protection everywhere, so this one page carries its own narrower exception.
  """
  # CSP takes an origin, not a path. When the document server is proxied under our
  # own host the origin is already 'self', so nothing extra is added.
  parsed=urllib.parse.urlsplit(OFFICE_PUBLIC_URL)
  origin=('%s://%s'%(parsed.scheme,parsed.netloc)) if parsed.scheme and parsed.netloc else ''
  if origin==('%s://%s'%('https',self.headers.get('Host',''))) or not origin: origin=''
  self.send_header('X-Content-Type-Options','nosniff')
  self.send_header('X-Frame-Options','SAMEORIGIN')
  self.send_header('Referrer-Policy','no-referrer')
  extra=(' '+origin) if origin else ''
  # The editor injects its own styles and builds workers from blobs, so those two
  # relaxations are unavoidable. They apply to this page only.
  self.send_header('Content-Security-Policy',
   "default-src 'self'"+extra+"; img-src 'self' data: blob:"+extra+"; "
   "media-src 'self' blob:"+extra+"; style-src 'self' 'unsafe-inline'"+extra+"; "
   "script-src 'self' 'unsafe-eval' blob:"+extra+"; worker-src 'self' blob:"+extra+"; "
   "connect-src 'self' blob:"+extra+"; frame-src 'self' blob:"+extra+"; "
   "font-src 'self' data:"+extra+"; object-src 'none'; base-uri 'none'; frame-ancestors 'self'")
 def hwp_security(self):
  """Relaxed headers for the local rhwp page and its iframe assets only."""
  self.send_header('X-Content-Type-Options','nosniff')
  self.send_header('X-Frame-Options','SAMEORIGIN')
  self.send_header('Referrer-Policy','no-referrer')
  self.send_header('Content-Security-Policy',
   "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; "
   "style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-eval' blob:; "
   "worker-src 'self' blob:; connect-src 'self' blob:; frame-src 'self' blob:; "
   "font-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'self'")
 def security(self):
  self.send_header('X-Content-Type-Options','nosniff'); self.send_header('X-Frame-Options','DENY'); self.send_header('Referrer-Policy','no-referrer')
  self.send_header('Permissions-Policy','camera=(), microphone=(), geolocation=(), payment=(), usb=()')
  if self.headers.get('X-Forwarded-Proto','').lower()=='https': self.send_header('Strict-Transport-Security','max-age=31536000')
  self.send_header('Content-Security-Policy',"default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; style-src 'self'; script-src 'self'; object-src 'self'; base-uri 'none'; frame-ancestors 'none'")
 def concept_security(self): self.send_header('X-Content-Type-Options','nosniff'); self.send_header('X-Frame-Options','DENY'); self.send_header('Referrer-Policy','no-referrer'); self.send_header('Content-Security-Policy',"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'")
 def persona_security(self):
  self.send_header('X-Content-Type-Options','nosniff'); self.send_header('X-Frame-Options','DENY'); self.send_header('Referrer-Policy','no-referrer')
  self.send_header('Content-Security-Policy',"default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
 def body(self,limit=1048576):
  n=int(self.headers.get('Content-Length','0'))
  if n<0 or n>limit: raise ValueError('요청 크기가 올바르지 않습니다')
  return json.loads(self.rfile.read(n) or b'{}')
 def binary_body(self,limit):
  n=int(self.headers.get('Content-Length','0'))
  if n<0 or n>limit: raise ValueError('요청 크기가 올바르지 않습니다')
  payload=self.rfile.read(n)
  if len(payload)!=n: raise ValueError('요청 본문이 잘렸습니다')
  return payload
 def editor_session(self,d,kind):
  x=self.user(csrf=True,v2=True,files=True)
  if not x:return
  if set(d)-{'v','scope','path','guest_edit_grant'} or d.get('v')!=1:
   return self.error2('invalid-editor-dto',400)
  scope=str(d.get('scope','home')); relative=str(d.get('path',''))
  try: root=principal_root(x,scope)
  except PermissionError: return self.error2('forbidden',403)
  try: source=scoped_path(root,relative)
  except ValueError: return self.error2('invalid-path',400)
  if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
  supported=hwp_editable(source.name) if kind=='hwp' else text_editable(source.name)
  if not supported:return self.error2('unsupported-media',415)
  try: require_folder_write(x,scope)
  except PermissionError: return self.error2('forbidden',403)
  try: require_shared_owner(x,scope,relative)
  except PermissionError:return self.error2('shared-owner-required',403)
  if is_guest(x) and not guest_edit_grant_valid(x,scope,relative,d.get('guest_edit_grant','')):
   return self.error2('guest-file-password-invalid',403)
  stat_result=source.stat(); maximum=HWP_SOURCE_MAX if kind=='hwp' else TEXT_EDIT_MAX
  if stat_result.st_size>maximum:return self.error2('editor-source-too-large',413)
  expires=int(time.time())+EDITOR_GRANT_TTL
  grant=editor_grant(kind,x['id'],scope,relative,expires,'edit',stat_result.st_mtime_ns,stat_result.st_size)
  query=urllib.parse.urlencode({'owner':x['id'],'scope':scope,'path':relative,'grant':grant})
  endpoint='hwp' if kind=='hwp' else 'text'
  result={'v':1,'kind':kind,'file_name':source.name,'grant':grant,'expires':expires,
          'size':stat_result.st_size,'mtime_ns':stat_result.st_mtime_ns,
          'content_url':'/api/v2/files/'+endpoint+'-content?'+query,
          'save_url':'/api/v2/files/'+endpoint+'-save?'+query,
          'save_as_url':'/api/v2/files/'+endpoint+'-save-as?'+query}
  if kind=='hwp':
   result['format']='hwpx' if editor_suffix(source.name)=='.hwpx' else 'hwp'
   result['studio_url']='/assets/vendor/rhwp/index.html'
  else: result['encoding']='utf-8'
  audit2(x['id'],kind+'.session',relative,'edit')
  return self.json(result,v2=True)
 def editor_content(self,u,kind):
  x=self.user(v2=True,files=True)
  if not x:return
  q=urllib.parse.parse_qs(u.query); owner=q.get('owner',[''])[0]
  scope=q.get('scope',['home'])[0]; relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  if owner!=x['id'] or editor_grant_valid(kind,owner,scope,relative,grant) is None:
   return self.error2('forbidden',403)
  try: root=principal_root(x,scope); source=scoped_path(root,relative)
  except (PermissionError,ValueError): return self.error2('not-found',404)
  if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
  if (kind=='hwp' and not hwp_editable(source.name)) or (kind=='text' and not text_editable(source.name)):
   return self.error2('unsupported-media',415)
  expected=editor_grant_valid(kind,owner,scope,relative,grant)
  current=source.stat()
  maximum=HWP_SOURCE_MAX if kind=='hwp' else TEXT_EDIT_MAX
  if current.st_mtime_ns!=expected['mtime_ns'] or current.st_size!=expected['size']:
   return self.error2('editor-conflict',409)
  if current.st_size>maximum:return self.error2('editor-source-too-large',413)
  return self.serve_file(source,False,name=source.name,cache='private, no-store')
 def editor_save(self,u,kind):
  x=self.user(csrf=True,v2=True,files=True)
  if not x:return
  q=urllib.parse.parse_qs(u.query); owner=q.get('owner',[''])[0]
  scope=q.get('scope',['home'])[0]; relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  expected=editor_grant_valid(kind,owner,scope,relative,grant)
  if owner!=x['id'] or expected is None:return self.error2('forbidden',403)
  try: root=principal_root(x,scope); require_folder_write(x,scope); target=scoped_path(root,relative)
  except (PermissionError,ValueError): return self.error2('forbidden',403)
  try: require_shared_owner(x,scope,relative)
  except PermissionError:return self.error2('shared-owner-required',403)
  if target.is_symlink() or not target.is_file():return self.error2('not-found',404)
  if (kind=='hwp' and not hwp_editable(target.name)) or (kind=='text' and not text_editable(target.name)):
   return self.error2('unsupported-media',415)
  current=target.stat()
  if current.st_mtime_ns!=expected['mtime_ns'] or current.st_size!=expected['size']:
   return self.error2('editor-conflict',409)
  maximum=HWP_SAVE_MAX if kind=='hwp' else TEXT_EDIT_MAX
  try: payload=self.binary_body(maximum)
  except ValueError: return self.error2('invalid-editor-body',400)
  if kind=='hwp' and not payload:return self.error2('editor-empty-result',400)
  if kind=='text':
   try: payload.decode('utf-8')
   except UnicodeDecodeError:return self.error2('invalid-text-encoding',400)
  try: editor_store_result(x,scope,root,target,payload,kind)
  except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',507)
  except OSError:return self.error2('editor-store-failed',500)
  audit2(x['id'],kind+'.save',relative,str(len(payload)))
  try:index_media(x,scope,root,target)
  except (PermissionError,ValueError,OSError):pass
  return self.json({'saved':True,'size':len(payload)},v2=True)
 def editor_save_as(self,u,kind):
  x=self.user(csrf=True,v2=True,files=True)
  if not x:return
  q=urllib.parse.parse_qs(u.query); owner=q.get('owner',[''])[0]
  scope=q.get('scope',['home'])[0]; relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
  name=q.get('name',[''])[0].strip(); directory=q.get('directory',[''])[0]
  requested_format=q.get('format',[''])[0].lower().lstrip('.')
  expected=editor_grant_valid(kind,owner,scope,relative,grant)
  if owner!=x['id'] or expected is None:return self.error2('forbidden',403)
  try: root=principal_root(x,scope); require_folder_write(x,scope); target=scoped_path(root,relative)
  except (PermissionError,ValueError): return self.error2('forbidden',403)
  try: require_shared_owner(x,scope,relative)
  except PermissionError:return self.error2('shared-owner-required',403)
  if target.is_symlink() or not target.is_file():return self.error2('not-found',404)
  if (kind=='hwp' and not hwp_editable(target.name)) or (kind=='text' and not text_editable(target.name)):
   return self.error2('unsupported-media',415)
  if not name or '/' in name or '\\' in name or '\0' in name:return self.error2('invalid-save-as-name',400)
  if not PurePosixPath(name).suffix:
   name+='.'+(requested_format or target.suffix.lower().lstrip('.'))
  try: valid_name(name)
  except ValueError:return self.error2('invalid-save-as-name',400)
  output_suffix=PurePosixPath(name).suffix.lower()
  if requested_format and output_suffix!=('.'+requested_format):return self.error2('invalid-save-as-name',400)
  if kind=='hwp' and output_suffix not in HWP_SAVE_AS_SUFFIXES:return self.error2('invalid-save-as-name',400)
  if kind=='text' and not text_editable(name):return self.error2('invalid-save-as-name',400)
  try: payload=self.binary_body(HWP_SAVE_MAX if kind=='hwp' else TEXT_EDIT_MAX)
  except ValueError:return self.error2('invalid-editor-body',400)
  if kind=='hwp' and not payload:return self.error2('editor-empty-result',400)
  if kind=='text':
   try: payload.decode('utf-8')
   except UnicodeDecodeError:return self.error2('invalid-text-encoding',400)
  if kind=='hwp' and output_suffix not in HWP_NATIVE_SAVE_AS_SUFFIXES:
   source_format=editor_suffix(target.name).lstrip('.')
   try: payload=office_convert_bytes(payload,source_format,output_suffix.lstrip('.'),name)
   except TimeoutError:return self.error2('office-convert-timeout',504)
   except ValueError as error:return self.error2(str(error),415)
   except OSError:return self.error2('office-convert-failed',502)
  if not isinstance(directory,str): return self.error2('invalid-save-as-path',400)
  try: destination_dir=scoped_path(root,directory)
  except ValueError: return self.error2('invalid-save-as-path',400)
  if destination_dir.is_symlink() or not destination_dir.is_dir(): return self.error2('invalid-save-as-path',400)
  destination=destination_dir/name
  try:
   store_new_file(x,scope,root,destination,payload,kind+'-copy')
   if scope=='shared':
    if is_guest(x): inherit_guest_file_policy(x,scope,relative,rel(destination,root))
    else: register_shared_owner(x['id'],rel(destination,root))
  except FileExistsError:return self.error2('destination-exists',409)
  except PermissionError:
   destination.unlink(missing_ok=True); return self.error2('guest-file-password-invalid',403)
  except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',507)
  except OSError:return self.error2('editor-store-failed',500)
  audit2(x['id'],kind+'.save_as',rel(destination,root),str(len(payload)))
  return self.json({'saved':True,'size':len(payload),'path':rel(destination,root)},v2=True)
 def cookies(self): c=http.cookies.SimpleCookie(); c.load(self.headers.get('Cookie','')); return c
 def user(self, csrf=False, v2=False, files=False):
  sid=self.cookies().get('nas_session'); c=db(); row=c.execute('SELECT u.*,s.csrf,s.expires,s.epoch,s.revoked,s.restricted,s.device_id,s.id sid,d.last_seen device_last_seen FROM sessions s JOIN users u ON u.id=s.user_id LEFT JOIN devices d ON d.id=s.device_id AND d.user_id=s.user_id WHERE s.id=?',(sid.value if sid else '',)).fetchone()
  if not row or row['revoked'] or row['expires']<time.time() or row['epoch']!=row['session_epoch'] or row['state'] in ('disabled','retired'):
   c.close(); (self.error2('authentication-required',401) if v2 else self.json({'error':'인증이 필요합니다'},401)); return None
  if csrf and not hmac.compare_digest(row['csrf'],self.headers.get('X-CSRF-Token','')):
   c.close(); (self.error2('csrf-invalid',403) if v2 else self.json({'error':'보안 토큰이 올바르지 않습니다'},403)); return None
  if files and (row['restricted'] or row['must_change_password'] or row['state']=='password_change_required'):
   c.close(); (self.error2('password-change-required',403) if v2 else self.json({'error':'권한이 없습니다'},403)); return None
  # One gate for the guest identity: anything outside the drop-box surface is refused.
  if is_guest(row) and not guest_may_call(urllib.parse.urlsplit(self.path).path):
   c.close(); (self.error2('guest-scope-forbidden',403) if v2 else self.json({'error':'권한이 없습니다'},403)); return None
  now=int(time.time())
  cookies=self.cookies(); scoped_device=cookies.get(device_cookie_name(row['id'])); supplied_device_id=device_cookie_value(cookies,row['id'])
  if not row['device_id']:
   # Sessions created before device tracking was enabled are adopted on their
   # next request, so the settings page never stays empty after an upgrade.
   original=dict(row); c.close()
   device_id=ensure_device(original,supplied_device_id,self.headers.get('User-Agent',''),now)
   c=db()
   try:
    c.execute('UPDATE sessions SET device_id=? WHERE id=? AND user_id=? AND revoked=0',(device_id,original['sid'],original['id'])); c.commit()
   finally: c.close()
   original['device_id']=device_id; original['device_last_seen']=now; self._device_cookie_id=device_id; self._device_cookie_user_id=original['id']
   return original
  # A valid authenticated session is enough to repair a missing or stale
  # browser token. This matters after an upgrade and after browser cookie
  # cleanup: the next request restores the trusted-device cookie before the
  # user signs out and signs in again.
  if not scoped_device or supplied_device_id!=row['device_id']:
   self._device_cookie_id=row['device_id']; self._device_cookie_user_id=row['id']
  if row['device_last_seen'] is None or now-int(row['device_last_seen'])>=60:
   c.execute('UPDATE devices SET last_seen=? WHERE id=? AND user_id=? AND revoked=0',(now,row['device_id'],row['id'])); c.commit()
  c.close()
  return row
 def auth(self,csrf=False): return bool(self.user(csrf))
 def serve_file_accel(self,p,download=False):
  fd=None
  try:
   fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW);s=os.fstat(fd)
   if not stat.S_ISREG(s.st_mode):raise OSError(errno.EINVAL,'not-regular-file')
   resolved=Path(p).resolve(strict=True);relative=resolved.relative_to(ROOT.resolve())
  except (OSError,ValueError):
   if fd is not None:os.close(fd)
   return self.send_error(404)
  os.close(fd);label=resolved.name
  self.send_response(200);self.send_header('Content-Type',mimetypes.guess_type(label)[0] or 'application/octet-stream');self.send_header('Accept-Ranges','bytes')
  self.security();self.send_header('Cache-Control','private, no-store');self.send_header('Vary','Cookie, Authorization')
  self.send_header('Content-Disposition',('attachment' if download else 'inline')+"; filename*=UTF-8''"+urllib.parse.quote(label))
  self.send_header('X-Accel-Redirect','/__shnas_data__/'+urllib.parse.quote(relative.as_posix(),safe='/'))
  self.end_headers()
 def serve_file(self,p,download=False,transfer_id=None,name=None,cache=None,etag=None,security_fn=None):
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
   # A trashed payload is stored under a random name, so the caller may supply the original.
   label=name or p.name
   self.send_response(status); self.send_header('Content-Type',mimetypes.guess_type(label)[0] or 'application/octet-stream'); self.send_header('Content-Length',str(byte_count)); self.send_header('Accept-Ranges','bytes')
   if status==206:self.send_header('Content-Range',f'bytes {start}-{end}/{s.st_size}')
   (security_fn or self.security)(); self.send_header('Cache-Control',cache or 'private, no-store'); self.send_header('Vary','Cookie, Authorization')
   if etag: self.send_header('ETag',etag)
   disposition='attachment' if download else 'inline'
   self.send_header('Content-Disposition',disposition+"; filename*=UTF-8''"+urllib.parse.quote(label))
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
 def serve_archive(self,entries,scope):
  """Stream a ZIP of the selected entries without staging it on disk."""
  name='shnas-'+re.sub(r'[^A-Za-z0-9]+','-',scope).strip('-')+'-'+time.strftime('%Y%m%d-%H%M%S')+'.zip'
  self.send_response(200); self.send_header('Content-Type','application/zip')
  self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization')
  self.send_header('Content-Disposition',"attachment; filename*=UTF-8''"+urllib.parse.quote(name))
  self.end_headers()
  if self.command=='HEAD': return
  with zipfile.ZipFile(self.wfile,'w',zipfile.ZIP_DEFLATED,allowZip64=True) as archive:
   for arcname,path in entries:
    if path is None:
     archive.writestr(zipfile.ZipInfo(arcname),b''); continue
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW)
    try:
     info=zipfile.ZipInfo(arcname,time.localtime(path.stat().st_mtime)[:6])
     info.compress_type=zipfile.ZIP_DEFLATED
     with os.fdopen(fd,'rb') as reader, archive.open(info,'w') as writer:
      shutil.copyfileobj(reader,writer,1024*256)
    except (OSError,ValueError):
     continue
 def remote_ip(self):
  """Resolve the real client address behind a trusted reverse proxy.

  Forwarding headers are attacker-controlled in general, so they are honoured
  only when the immediate peer is a configured trusted proxy. Otherwise the
  socket address wins, and every visitor would otherwise share one rate-limit
  bucket keyed on the proxy itself.
  """
  peer=self.client_address[0] if self.client_address else ''
  if peer not in TRUSTED_PROXIES: return peer
  forwarded=self.headers.get('X-Real-IP','').strip()
  if not forwarded:
   chain=self.headers.get('X-Forwarded-For','')
   forwarded=chain.split(',')[0].strip() if chain else ''
  if not forwarded or len(forwarded)>64 or any(ch.isspace() for ch in forwarded): return peer
  return forwarded
 def _webdav_proxy_error(self,status):
  self.close_connection=True
  body=(b'WebDAV proxy unavailable\n' if status>=500 else b'Invalid WebDAV request\n')
  self.send_response(status)
  self.send_header('Content-Type','text/plain; charset=utf-8')
  self.send_header('Content-Length',str(len(body)))
  self.send_header('Connection','close')
  self.send_header('Cache-Control','no-store')
  self.send_header('X-Content-Type-Options','nosniff')
  self.end_headers()
  if self.command!='HEAD': self.wfile.write(body)
 def proxy_webdav(self):
  """Forward the public /dav/ collection to the private WebDAV service.

  Cloudflare reaches the normal web container, while the WebDAV implementation
  deliberately has no public ingress. Keeping this proxy here makes the apex
  hostname usable by Windows without exposing the WebDAV port or trusting any
  client-supplied forwarding headers.
  """
  parsed=urllib.parse.urlsplit(self.path)
  if not parsed.path.startswith('/dav/'):
   return False
  if self.headers.get('Transfer-Encoding'):
   self._webdav_proxy_error(400); return True
  raw_length=self.headers.get('Content-Length')
  if raw_length is not None and (not raw_length.isdecimal() or int(raw_length)<0):
   self._webdav_proxy_error(400); return True
  length=int(raw_length or 0)
  target_url=os.environ.get('NAS_DAV_PROXY_URL','http://webdav:8081')
  target=urllib.parse.urlsplit(target_url)
  if target.scheme not in ('http','https') or not target.hostname or target.path not in ('','/') or target.query or target.fragment:
   self._webdav_proxy_error(502); return True
  connection=None; response_started=False
  try:
   connection_class=http.client.HTTPSConnection if target.scheme=='https' else http.client.HTTPConnection
   connection=connection_class(target.hostname,target.port or (443 if target.scheme=='https' else 80),timeout=120)
   backend_path=parsed.path+('?' + parsed.query if parsed.query else '')
   connection.putrequest(self.command,backend_path,skip_host=True,skip_accept_encoding=True)
   host=self.headers.get('Host','') or target.hostname
   connection.putheader('Host',host)
   # webdav.py accepts requests only when this assertion comes from a trusted
   # Compose peer. The public request is already TLS-terminated by Cloudflare.
   connection.putheader('X-Forwarded-Proto','https')
   connection.putheader('X-Forwarded-Host',host)
   for name in ('Authorization','Depth','Destination','If','If-Match','If-None-Match',
                'Lock-Token','Overwrite','Timeout','Content-Type','Content-Length',
                'User-Agent','Accept','Accept-Language','Translate','Brief','Range',
                'If-Range'):
    value=self.headers.get(name)
    if value is not None: connection.putheader(name,value)
   connection.putheader('Connection','close')
   connection.endheaders()
   remaining=length
   while remaining:
    chunk=self.rfile.read(min(remaining,1024*1024))
    if not chunk: raise OSError('webdav-request-truncated')
    connection.send(chunk); remaining-=len(chunk)
   response=connection.getresponse(); response_started=True
   self.send_response(response.status,response.reason)
   sent=set()
   hop_by_hop={'connection','keep-alive','proxy-authenticate','proxy-authorization',
               'te','trailer','transfer-encoding','upgrade','server','date'}
   for name,value in response.getheaders():
    lower=name.lower()
    if lower in hop_by_hop or '\r' in value or '\n' in value: continue
    self.send_header(name,value); sent.add(lower)
   self.send_header('Connection','close')
   if 'cache-control' not in sent: self.send_header('Cache-Control','private, no-store')
   if 'vary' not in sent: self.send_header('Vary','Authorization')
   if 'x-content-type-options' not in sent: self.send_header('X-Content-Type-Options','nosniff')
   if 'x-frame-options' not in sent: self.send_header('X-Frame-Options','DENY')
   if 'referrer-policy' not in sent: self.send_header('Referrer-Policy','no-referrer')
   self.end_headers(); self.close_connection=True
   if self.command!='HEAD':
    while True:
     chunk=response.read(1024*1024)
     if not chunk: break
     self.wfile.write(chunk)
  except (OSError,ValueError,http.client.HTTPException):
   self.close_connection=True
   if not response_started:
    try: self._webdav_proxy_error(502)
    except OSError: pass
  finally:
   if connection is not None: connection.close()
  return True
 def v1root(self): return shared_root()
 def do_GET(self):
  if self.proxy_webdav(): return
  u=urllib.parse.urlsplit(self.path); q=urllib.parse.parse_qs(u.query)
  try:
   if u.path.startswith('/assets/persona4/'):
    relative=u.path[len('/assets/persona4/'):]
    if not re.fullmatch(r'[A-Za-z0-9._/-]{1,120}',relative) or PurePosixPath(relative).suffix.lower() not in {'.png','.jpg','.jpeg'}:
     return self.send_error(404)
    try: p=safe_path(relative,STATIC/'assets'/'persona4')
    except ValueError: return self.send_error(404)
    if not p.is_file(): return self.send_error(404)
    return self.serve_file(p,cache='public, max-age=31536000, immutable',security_fn=self.persona_security)
   if u.path.startswith('/assets/dragonball/'):
    relative=u.path[len('/assets/dragonball/'):]
    if not re.fullmatch(r'[A-Za-z0-9._/-]{1,120}',relative) or PurePosixPath(relative).suffix.lower() not in {'.png'}:
     return self.send_error(404)
    try: p=safe_path(relative,STATIC/'assets'/'dragonball')
    except ValueError: return self.send_error(404)
    if not p.is_file(): return self.send_error(404)
    return self.serve_file(p,cache='public, max-age=31536000, immutable',security_fn=self.persona_security)
   # Vendored viewer runtime (pdf.js). Served as an immutable subtree so the
   # document renderer never needs a third-party origin in the CSP.
   if u.path.startswith('/assets/vendor/'):
    relative=u.path[len('/assets/vendor/'):]
    if not re.fullmatch(r'[A-Za-z0-9._/-]{1,120}',relative) or PurePosixPath(relative).suffix.lower() not in VENDOR_SUFFIXES:
     return self.send_error(404)
    try: p=safe_path(relative,STATIC/'vendor')
    except ValueError: return self.send_error(404)
    if not p.is_file(): return self.send_error(404)
    relaxed=self.hwp_security if relative.startswith('rhwp/') else None
    return self.serve_file(p,cache='public, max-age=31536000, immutable',security_fn=relaxed)
   if u.path in ('/hwp','/assets/hwp.js','/assets/editor-picker.js','/hwp-preview','/assets/hwp-preview.js','/text','/assets/text.js'):
    mapping={'/hwp':'hwp.html','/assets/hwp.js':'hwp.js',
             '/assets/editor-picker.js':'editor-picker.js',
             '/hwp-preview':'hwp-preview.html','/assets/hwp-preview.js':'hwp-preview.js',
             '/text':'text.html','/assets/text.js':'text.js'}
    p=safe_path(mapping[u.path],STATIC)
    if not p.is_file():return self.send_error(404)
    body=p.read_bytes(); is_hwp=u.path in ('/hwp','/assets/hwp.js','/hwp-preview','/assets/hwp-preview.js')
    self.send_response(200)
    self.send_header('Content-Type',('text/html; charset=utf-8' if u.path in ('/hwp','/hwp-preview','/text') else 'application/javascript; charset=utf-8'))
    self.send_header('Content-Length',str(len(body)))
    (self.hwp_security if is_hwp else self.security)()
    self.send_header('Cache-Control','private, no-store'); self.end_headers()
    if self.command!='HEAD':self.wfile.write(body)
    return
   # The editor lives on its own page so its relaxed policy cannot reach the app.
   if u.path in ('/office','/assets/office.js'):
    if not office_enabled(): return self.send_error(404)
    p=safe_path('office.html' if u.path=='/office' else 'office.js',STATIC)
    if not p.is_file(): return self.send_error(404)
    kind='text/html; charset=utf-8' if u.path=='/office' else 'application/javascript; charset=utf-8'
    body=p.read_bytes()
    self.send_response(200); self.send_header('Content-Type',kind)
    self.send_header('Content-Length',str(len(body))); self.office_security()
    self.send_header('Cache-Control','private, no-store'); self.end_headers()
    if self.command!='HEAD': self.wfile.write(body)
    return
   if u.path=='/main-concept.html':
    p=safe_path('main-concept.html',STATIC)
    if not p.is_file(): return self.send_error(404)
    return self.serve_file(p,cache='no-store',security_fn=self.concept_security)
   if u.path=='/dragonball-concept.html':
    p=safe_path('dragonball-concept.html',STATIC)
    if not p.is_file(): return self.send_error(404)
    return self.serve_file(p,cache='no-store',security_fn=self.persona_security)
   if u.path in ('/','/assets/app.css','/assets/persona4-theme.css','/assets/dragonball-live.css','/assets/app.js','/assets/manifest.json','/assets/sw.js','/assets/icon.svg','/assets/icon-180.png','/assets/icon-192.png','/assets/icon-512.png','/assets/request.js','/legacy','/assets/legacy.css','/assets/legacy.js'):
    static={'/':'index.html','/assets/app.css':'app.css','/assets/persona4-theme.css':'persona4-theme.css','/assets/dragonball-live.css':'dragonball-live.css','/assets/app.js':'app.js','/assets/manifest.json':'manifest.json','/assets/sw.js':'sw.js','/assets/icon.svg':'icon.svg','/assets/icon-180.png':'icon-180.png','/assets/icon-192.png':'icon-192.png','/assets/icon-512.png':'icon-512.png','/assets/request.js':'request.js','/legacy':'legacy.html','/assets/legacy.css':'legacy.css','/assets/legacy.js':'legacy.js'}
    if u.path=='/' and legacy_client_preferred(self.headers.get('User-Agent',''),q.get('client',[''])[0]):
     self.send_response(303); self.send_header('Location','/legacy'); self.send_header('Content-Length','0'); self.security(); self.end_headers(); return
    p=safe_path(static[u.path],STATIC)
    if u.path=='/':
     body=p.read_bytes()
     for asset in ('app.css','persona4-theme.css','app.js'):
      body=re.sub(fr'/assets/{re.escape(asset)}(?:\?v=[^\"\']*)?'.encode(),f'/assets/{asset}?v=20260808-thumbfix1'.encode(),body)
     self.send_response(200); self.send_header('Content-Type','text/html; charset=utf-8'); self.send_header('Content-Length',str(len(body))); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers()
     if self.command!='HEAD': self.wfile.write(body)
     return
    if u.path=='/assets/sw.js':
     self.send_response(200); self.send_header('Content-Type','application/javascript; charset=utf-8'); self.send_header('Content-Length',str(p.stat().st_size)); self.send_header('Service-Worker-Allowed','/'); self.send_header('Cache-Control','no-store, no-cache, must-revalidate'); self.send_header('CDN-Cache-Control','no-store'); self.security(); self.end_headers()
     if self.command!='HEAD': self.wfile.write(p.read_bytes())
     return
    return self.serve_file(p)
   if u.path=='/api/health': return self.json({'status':'ok','version':'2.1'})
   if u.path.startswith('/r/') and len(u.path)>3:
    return self.file_request_page(u.path[3:])
   # The document server fetches bytes with the signed grant, never with a cookie.
   # The grant names one principal, one scope and one path, and it expires.
   if u.path=='/api/v2/files/office-content':
    if not office_enabled(): return self.error2('office-disabled',503)
    owner=q.get('owner',[''])[0]; scope=q.get('scope',['home'])[0]
    relative=q.get('path',[''])[0]; grant=q.get('grant',[''])[0]
    if not office_grant_valid(owner,scope,relative,grant): return self.error2('forbidden',403)
    user=load_user(owner)
    if not user: return self.error2('forbidden',403)
    try: root=principal_root(user,scope)
    except PermissionError: return self.error2('forbidden',403)
    try: source=scoped_path(root,relative)
    except ValueError: return self.error2('invalid-path',400)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    return self.serve_file(source,True,name=source.name,cache='private, no-store')
   if u.path=='/api/v2/files/office-source':
    source=office_source_path(q.get('token',[''])[0])
    if source is None: return self.error2('office-source-expired',404)
    return self.serve_file(source,True,name=source.name,cache='private, no-store')
   if u.path=='/api/v2/files/hwp-content': return self.editor_content(u,'hwp')
   if u.path=='/api/v2/files/text-content': return self.editor_content(u,'text')
   if u.path=='/assets/shnas-sync.py':
    p=safe_path('sync_client.py',Path(__file__).parent)
    return self.serve_file(p,True,name='shnas-sync.py',cache='private, no-store')
   if u.path.startswith('/s/'):
    capability=u.path[3:]
    if not capability: return self.json({'error':'공유 링크가 만료되었거나 없습니다'},404)
    # A protected link cannot carry a header from an address-bar navigation, so a
    # short-lived signed cookie stands in for one after the visitor unlocks it.
    supplied=self.headers.get('X-Share-Password','')
    unlock=self.cookies().get('nas_share_'+share_cookie_suffix(capability))
    if not supplied and share_needs_password(capability):
     if not (unlock and share_unlock_valid(capability,unlock.value)):
      return self.share_gate(capability)
     supplied=None
    r,error=authorize_share(capability,supplied,self.command!='HEAD',self.remote_ip(),unlocked=supplied is None)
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
   if u.path=='/api/v2/vault':
    x=self.user(v2=True,files=True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    return self.json({'v':1,**vault_listing(x)},v2=True)
   upload_status_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})/upload-status',u.path)
   if upload_status_match:
    x=self.user(v2=True,files=True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    ident=upload_status_match.group(1); c=db()
    try: row=c.execute("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?",(ident,x['id'])).fetchone()
    finally:c.close()
    if not row:return self.error2('vault-item-not-found',404)
    try:
     vault_id=row['vault_id'] or row['user_id']; received=[]
     if row['state']=='complete':received=list(range(int(row['chunk_count'])))
     else:
      expected_total=vault_expected_ciphertext(int(row['plaintext_size']),int(row['chunk_size']),int(row['chunk_count']))
      staging=vault_staging_path(x['id'],vault_id,ident,create=True)
      staging_ok=staging.is_file() and not staging.is_symlink() and staging.stat().st_size==expected_total
      for index in range(int(row['chunk_count'])):
       marker=vault_part_marker_path(x['id'],vault_id,ident,index);legacy=vault_part_path(x['id'],vault_id,ident,index)
       if staging_ok and marker.is_file() and not marker.is_symlink():received.append(index)
       elif legacy.is_file() and not legacy.is_symlink() and legacy.stat().st_size==vault_part_size(row,index):received.append(index)
    except (OSError,ValueError):return self.error2('vault-storage-invalid',500)
    expires=int(row['expires'])
    if row['state']=='uploading' and expires<=int(time.time()):return self.error2('vault-item-expired',409)
    return self.json({'v':1,'id':ident,'vault_id':vault_id,'state':row['state'],'plaintext_size':int(row['plaintext_size']),
                      'chunk_size':int(row['chunk_size']),'chunk_count':int(row['chunk_count']),'received_parts':received,
                      'name_nonce':vault_b64(row['name_nonce']),'name_ciphertext':vault_b64(row['name_ciphertext']),
                      'ciphertext_size':int(row['ciphertext_size']),'expires':expires},v2=True)
   thumbnail_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})/thumbnail',u.path)
   if thumbnail_match:
    x=self.user(v2=True,files=True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    ident=thumbnail_match.group(1); c=db()
    try: row=c.execute("SELECT vault_id,thumbnail_ciphertext_size FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",(ident,x['id'])).fetchone()
    finally: c.close()
    if not row or int(row['thumbnail_ciphertext_size'] or 0)<=0:return self.error2('vault-thumbnail-not-found',404)
    try: target=vault_thumbnail_path(x['id'],row['vault_id'] or x['id'],ident)
    except ValueError:return self.error2('vault-storage-invalid',500)
    if not target.is_file() or target.is_symlink() or target.stat().st_size!=int(row['thumbnail_ciphertext_size']):
     return self.error2('vault-thumbnail-not-found',404)
    return self.serve_file(target,False,name='vault-thumbnail.bin',cache='private, no-store')
   match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})',u.path)
   if match:
    x=self.user(v2=True,files=True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    ident=match.group(1); c=db()
    try: row=c.execute("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",(ident,x['id'])).fetchone()
    finally: c.close()
    if not row:return self.error2('vault-item-not-found',404)
    try: target=vault_storage_path(x['id'],row['vault_id'] or row['user_id'],row['storage'])
    except ValueError:return self.error2('vault-storage-invalid',500)
    if not target.is_file() or target.is_symlink(): return self.error2('vault-item-not-found',404)
    return self.serve_file(target,False,name='vault.bin',cache='private, no-store')
   if u.path=='/api/v2/me':
    x=self.user(v2=True); return self.json({'user':{'id':x['id'],'username':x['username'],'role':x['role'],'state':x['state'],'must_change_password':bool(x['must_change_password']),'quota_bytes':x['quota_bytes'],'usage_bytes':usage(home_root(x['id']))+vault_usage(x['id']),'profile':user_profile(x),'guest':is_guest(x),'created':x['created'],'password_changed':(x['password_changed'] if 'password_changed' in x.keys() else 0) or 0,'privacy_mode':bool(x['privacy_mode'] if 'privacy_mode' in x.keys() else 0),'device_id':x['device_id'] or ''},'csrf':x['csrf'],'resources':['home','shared'],'capabilities':effective_capabilities()},v2=True) if x else None
   if u.path=='/api/v2/files/thumbnail':
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]; root=principal_root(x,scope); relative=q.get('path',[''])[0]
    source=scoped_path(root,relative)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    suffix=source.suffix.lower()
    # Media is rendered locally by ffmpeg; documents, layered images and RAW go to
    # the sidecar, which owns the heavy decoders.
    delegated=suffix not in THUMBNAIL_SUFFIXES and docrender_thumbnailable(source.name) and docrender_enabled()
    if suffix not in THUMBNAIL_SUFFIXES and not delegated: return self.error2('unsupported-media',415)
    info=source.stat()
    if info.st_size>(THUMBNAIL_MAX_VIDEO if suffix in THUMBNAIL_VIDEO_SUFFIXES else THUMBNAIL_MAX_SOURCE): return self.error2('media-too-large',413)
    cached=thumbnail_cache_path(root,rel(source,root),info)
    etag='"'+cached.stem+'"'
    if self.headers.get('If-None-Match')==etag:
     self.send_response(304); self.send_header('ETag',etag); self.send_header('Cache-Control','private, max-age=604800, immutable'); self.security(); self.send_header('Content-Length','0'); self.end_headers(); return
    if not cached.is_file():
     try:
      if delegated: build_docrender_thumbnail(source,cached)
      else: build_thumbnail(source,cached)
     except TimeoutError: return self.error2('thumbnail-timeout',504)
     except (OSError,subprocess.SubprocessError,ValueError): return self.error2('thumbnail-unavailable',503)
    # A cache entry is immutable: its key already includes size and mtime.
    return self.serve_file(cached,False,None,name=source.stem+'.jpg',
                           cache='private, max-age=604800, immutable',etag=etag)
   # An Office document becomes a PDF and a PSD/RAW becomes a JPEG, both rendered
   # once by the sidecar and then served from cache like any other derivative.
   if u.path=='/api/v2/files/document':
    x=self.user(v2=True,files=True)
    if not x:return
    if not docrender_enabled(): return self.error2('preview-disabled',503)
    scope=q.get('scope',['home'])[0]; root=principal_root(x,scope); relative=q.get('path',[''])[0]
    source=scoped_path(root,relative)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    kind=docrender_kind(source.name)
    if kind is None: return self.error2('unsupported-media',415)
    info=source.stat()
    if info.st_size>DOCRENDER_MAX_SOURCE: return self.error2('media-too-large',413)
    cached=docrender_cache_path(root,rel(source,root),info,kind)
    etag='"'+cached.stem+'"'
    if self.headers.get('If-None-Match')==etag:
     self.send_response(304); self.send_header('ETag',etag); self.send_header('Cache-Control','private, max-age=604800, immutable'); self.security(); self.send_header('Content-Length','0'); self.end_headers(); return
    if not cached.is_file():
     try: build_document_preview(source,cached,kind)
     except ValueError as error: return self.error2(str(error).split(':')[0],415)
     except TimeoutError: return self.error2('preview-timeout',504)
     except OSError: return self.error2('preview-unavailable',503)
    label=source.stem+('.pdf' if kind=='pdf' else '.jpg')
    return self.serve_file(cached,False,None,name=label,
                           cache='private, max-age=604800, immutable',etag=etag)
   # An archive is browsed one level at a time, like a folder. `inner` is the path
   # inside it; omitting it lists the root.
   if u.path=='/api/v2/files/archive-list':
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]; root=principal_root(x,scope); relative=q.get('path',[''])[0]
    source=scoped_path(root,relative)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    if not archive_browsable(source.name): return self.error2('unsupported-media',415)
    inner=q.get('inner',[''])[0]
    if inner:
     try: inner='/'.join(archive_member_path(inner))
     except ValueError: return self.error2('invalid-archive-member',400)
    try: entries=archive_entries(source)
    except ValueError as error: return self.error2(str(error).split(':')[0],415)
    except TimeoutError: return self.error2('preview-timeout',504)
    except OSError: return self.error2('preview-unavailable',503)
    return self.json({'v':1,'inner':inner,'total':len(entries),
                      'entries':archive_level(entries,inner)},v2=True)
   # One file pulled out of an archive, streamed straight to the browser. Nothing
   # is unpacked into the storage tree.
   if u.path=='/api/v2/files/archive-member':
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]; root=principal_root(x,scope); relative=q.get('path',[''])[0]
    source=scoped_path(root,relative)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    if not archive_browsable(source.name): return self.error2('unsupported-media',415)
    member=q.get('member',[''])[0]
    if not member: return self.error2('invalid-archive-member',400)
    # The declared size comes from the archive's own directory, not the caller.
    expected=None
    if source.suffix.lower() not in ARCHIVE_LOCAL_SUFFIXES:
     try:
      wanted='/'.join(archive_member_path(member))
      for row in archive_entries(source):
       if str(row.get('name','')).rstrip('/')==wanted and not row.get('directory'):
        expected=int(row.get('size') or 0); break
      else: return self.error2('archive-member-missing',404)
     except ValueError as error: return self.error2(str(error).split(':')[0],415)
     except TimeoutError: return self.error2('preview-timeout',504)
     except OSError: return self.error2('preview-unavailable',503)
    try: label,payload=read_archive_member(source,member,expected)
    except FileNotFoundError: return self.error2('archive-member-missing',404)
    except ValueError as error: return self.error2(str(error).split(':')[0],415)
    except TimeoutError: return self.error2('preview-timeout',504)
    except OSError: return self.error2('preview-unavailable',503)
    download=q.get('download',['0'])[0]=='1'
    guessed=mimetypes.guess_type(label)[0] or 'application/octet-stream'
    self.send_response(200)
    self.send_header('Content-Type',guessed)
    self.send_header('Content-Length',str(len(payload)))
    self.security(); self.send_header('Cache-Control','private, no-store')
    self.send_header('Vary','Cookie, Authorization')
    self.send_header('Content-Disposition',('attachment' if download else 'inline')
                     +"; filename*=UTF-8''"+urllib.parse.quote(label))
    self.end_headers()
    if self.command!='HEAD': self.wfile.write(payload)
    return
   if u.path in ('/api/v2/files/list','/api/v2/files/download','/api/v2/files/preview','/api/v2/storage','/api/v2/info','/api/v2/version'):
    x=self.user(v2=True,files=True)
    if not x:return
    root=principal_root(x,q.get('scope',['home'])[0])
    if u.path.endswith('/list'):
     scope=q.get('scope',['home'])[0]
     p=scoped_path(root,q.get('path',[''])[0])
     if q.get('paged',['0'])[0]=='1':
      try:limit=int(q.get('limit',[str(LIST_PAGE_LIMIT)])[0]);rows,next_cursor,total,folders=list_directory_page(x['id'],scope,root,p,q.get('cursor',[''])[0],limit)
      except ValueError as error:return self.error2(str(error),400)
      if scope=='shared' and rows:annotate_shared_expiry(rows);annotate_shared_owners(rows,x)
      return self.json({'path':rel(p,root),'items':rows,'next_cursor':next_cursor,'total':total,'folders':folders},v2=True)
     rows=sorted([item(a,root) for a in p.iterdir() if not a.name.startswith('.')],key=lambda a:(not a['directory'],a['name'].casefold()))
     if scope=='shared' and rows:annotate_shared_expiry(rows);annotate_shared_owners(rows,x)
     return self.json({'path':rel(p,root),'items':rows},v2=True)
    if u.path.endswith(('/download','/preview')):
     path=q.get('path',[''])[0]; touch_metadata(x,q.get('scope',['home'])[0],path)
     return self.serve_file_accel(scoped_path(root,path),u.path.endswith('/download'))
    if u.path.endswith('/storage'):
     return self.json(storage_summary(x,q.get('scope',['home'])[0]),v2=True)
    return self.json({'version':'2.1','scope':q.get('scope',['home'])[0]},v2=True)
   if re.fullmatch(r'/api/v2/uploads/resumable/[A-Za-z0-9_-]{20,128}',u.path):
    x=self.user(v2=True,files=True)
    if not x:return
    c=db()
    try: row=c.execute('SELECT * FROM upload_sessions WHERE id=? AND owner_id=?',(u.path.rsplit('/',1)[-1],x['id'])).fetchone()
    finally: c.close()
    if not row:return self.error2('upload-session-not-found',404)
    if q.get('parts',['0'])[0]=='1':
     try:
      status_root=principal_root(x,row['scope']);received=upload_parallel_received(row,status_root) if int(row['part_size'] or 0)>0 else []
      received_bytes=sum(upload_parallel_expected(row,index)[1] for index in received) if int(row['part_size'] or 0)>0 else int(row['received_bytes'])
     except (OSError,ValueError):return self.error2('invalid-upload-part',500)
     return self.json({'v':1,'id':row['id'],'received_bytes':received_bytes,'total_bytes':row['total_bytes'],'state':row['state'],'expires':row['expires'],'part_size':int(row['part_size'] or 0),'received_parts':received},v2=True)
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
    if set(payload)!={'v','submitter_id','scope','source','derivative_id','artifact','preset','source_bytes','source_sha256'} or payload.get('v')!=1 or payload.get('submitter_id')!=x['id'] or payload.get('derivative_id')!=ident: return self.error2('media-result-unavailable',503)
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
    c=db()
    try:
     row=c.execute('SELECT totp_secret,pending_totp_secret,pending_created FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone()
     unused,total=recovery_code_status(c,x['id'])
    finally: c.close()
    pending=bool(row and row['pending_totp_secret']) and int(time.time())-int((row['pending_created'] if row else 0) or 0)<=TOTP_PENDING_TTL
    return self.json({'totp_enabled':bool(row and row['totp_secret']),'totp_pending':pending,'totp_available':totp_available(),'recovery_unused':unused,'recovery_total':total},v2=True)
   if u.path=='/api/v2/security/totp/pending':
    x=self.user(v2=True)
    if not x:return
    c=db()
    try:
     row=c.execute('SELECT pending_totp_secret,pending_totp_key_version,pending_created FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone()
     if not (row and row['pending_totp_secret']): return self.error2('totp-enrollment-missing',409)
     if int(time.time())-int(row['pending_created'] or 0)>TOTP_PENDING_TTL:
      c.execute('UPDATE security_credentials SET pending_totp_secret=NULL,pending_totp_key_version=NULL,pending_created=0 WHERE user_id=?',(x['id'],)); c.commit(); return self.error2('totp-enrollment-expired',409)
     try: secret=unprotect_secret(row['pending_totp_secret'],row['pending_totp_key_version'])
     except (RuntimeError,SecretTamperedError): return self.error2('two-factor-unavailable',503)
     encoded=base64.b32encode(secret).decode().rstrip('=')
     return self.json({'secret':encoded,'otpauth_uri':'otpauth://totp/shNAS:'+urllib.parse.quote(x['username'])+'?secret='+encoded+'&issuer=shNAS'},v2=True)
    finally: c.close()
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
    c=db(); table='sessions' if u.path.endswith('sessions') else 'devices'
    try:
     if table=='sessions':
      now=int(time.time())
      # Expired and revoked rows are history, not sign-ins the user can act on.
      c.execute('DELETE FROM sessions WHERE user_id=? AND (expires<=? OR revoked=1 OR epoch<?)',(x['id'],now,x['session_epoch'])); c.commit()
      rows=c.execute("SELECT s.id,s.created,s.expires,s.revoked,s.device_id,d.label device_label,d.last_seen device_last_seen,(s.id=? AND s.revoked=0) current FROM sessions s LEFT JOIN devices d ON d.id=s.device_id AND d.user_id=s.user_id WHERE s.user_id=? ORDER BY s.created DESC",(x['sid'],x['id'])).fetchall()
     else: rows=c.execute("SELECT d.id,d.label,d.created,d.last_seen,d.revoked,(d.id=? AND d.revoked=0) current,COUNT(s.id) session_count FROM devices d LEFT JOIN sessions s ON s.device_id=d.id AND s.user_id=d.user_id AND s.revoked=0 AND s.expires>? WHERE d.user_id=? GROUP BY d.id ORDER BY d.last_seen DESC,d.created DESC",(x['device_id'],int(time.time()),x['id'])).fetchall()
    finally: c.close()
    return self.json({table:[dict(r) for r in rows]},v2=True)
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
   if u.path=='/api/v2/files/duplicates':
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',['home'])[0]
    try: root=principal_root(x,scope)
    except (PermissionError,ValueError,FileNotFoundError): return self.error2('forbidden',403)
    groups,scanned=find_duplicates(root)
    return self.json({'v':1,'scope':scope,'scanned':scanned,'groups':groups,
                      'reclaimable':sum(group['reclaimable'] for group in groups)},v2=True)
   if u.path=='/api/v2/snapshots':
    x=self.user(v2=True,files=True)
    if not x:return
    scope=q.get('scope',[''])[0]
    try:
     if scope: principal_root(x,scope)
    except (PermissionError,ValueError,FileNotFoundError): return self.error2('forbidden',403)
    return self.json({'v':1,'snapshots':list_snapshots(x,scope or None),'schedules':list_snapshot_schedules(x)},v2=True)
   if u.path=='/api/v2/security/policy':
    # Public on purpose: the sign-up form must state its requirements before
    # anyone has an account, and the policy itself carries no secret.
    return self.json({**password_policy(),'guest_access':guest_enabled()},v2=True)
   if u.path=='/api/v2/me/privacy':
    x=self.user(v2=True)
    if not x:return
    return self.json({'v':1,'enabled':bool(x['privacy_mode'] if 'privacy_mode' in x.keys() else 0)},v2=True)
   if u.path in ('/api/v2/groups','/api/v2/directory'):
    x=self.user(v2=True,files=True)
    if not x:return
    if u.path=='/api/v2/groups': return self.json({'v':1,'groups':visible_groups(x)},v2=True)
    return self.json({'v':1,'users':visible_directory(x)},v2=True)
   if u.path=='/api/v2/folders':
    x=self.user(v2=True,files=True)
    if not x:return
    return self.json({'v':1,'folders':accessible_team_folders(x)},v2=True)
   if u.path=='/api/v2/admin/security-advisor':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json(security_advisor(),v2=True)
   if u.path=='/api/v2/admin/monitor':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json(resource_snapshot(),v2=True)
   # Read-only disk inventory. Nothing here changes a partition table: creating or
   # rebuilding an array needs host tooling and is deliberately out of scope.
   if u.path=='/api/v2/admin/disks':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json(disk_snapshot(),v2=True)
   if u.path=='/api/v2/admin/backups':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json({'v':1,'schedules':list_backup_schedules(),
                      'restores':list_restore_requests()},v2=True)
   if u.path in ('/api/v2/admin/groups','/api/v2/admin/folders'):
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    if u.path.endswith('/groups'): return self.json({'v':1,'groups':list_groups()},v2=True)
    return self.json({'v':1,'folders':list_team_folders()},v2=True)
   if u.path=='/api/v2/admin/signups':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json({'v':1,'signups':pending_signups()},v2=True)
   if u.path=='/api/v2/admin/retention':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    c=db()
    try:
     trash=c.execute('SELECT count(*) n,COALESCE(SUM(size),0) b FROM trash').fetchone()
     versions=c.execute('SELECT count(*) n,COALESCE(SUM(size),0) b FROM versions').fetchone()
    finally: c.close()
    return self.json({'v':1,'policy':retention_policy(),
                      'trash':{'entries':trash['n'],'bytes':trash['b']},
                      'versions':{'entries':versions['n'],'bytes':versions['b']}},v2=True)
   if u.path=='/api/v2/admin/features':
    x=self.user(v2=True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    c=db()
    try: rows={row['name']:bool(row['enabled']) for row in c.execute('SELECT name,enabled FROM feature_flags ORDER BY name')}
    finally: c.close()
    return self.json({'v':1,'features':[{'name':name,'enabled':rows.get(name,False),'needs_worker':name in FEATURE_WORKERS} for name in FEATURE_NAMES]},v2=True)
   if re.fullmatch(r'/api/v2/trash/[A-Za-z0-9_-]{1,128}/preview',u.path):
    x=self.user(v2=True,files=True)
    if not x:return
    ident=u.path.split('/')[-2]; scope=q.get('scope',['home'])[0]
    try: row=owned_row('trash',ident,x,scope)
    except FileNotFoundError: return self.error2('not-found',404)
    root=principal_root(x,scope); payload=scoped_path(root,row['storage'])
    if payload.is_dir() or payload.is_symlink() or not payload.is_file(): return self.error2('not-found',404)
    # Serve the stored payload under the name it had before deletion.
    return self.serve_file(payload,False,None,name=PurePosixPath(row['path']).name)
   if u.path=='/api/v2/me/dav-password':
    x=self.user(v2=True)
    if not x:return
    c=db()
    try: row=c.execute('SELECT created FROM dav_passwords WHERE owner_id=? AND revoked=0 ORDER BY created DESC LIMIT 1',(x['id'],)).fetchone()
    finally: c.close()
    return self.json({'v':1,'enabled':feature_enabled('webdav'),'issued':bool(row),'created':row['created'] if row else 0,
                      'username':x['username'],'url':'/dav/'},v2=True)
   if u.path=='/api/v2/shared/policy':
    x=self.user(v2=True)
    if not x:return
    purge_expired_shared()
    return self.json({'v':1,'ttl_max':SHARED_TTL_MAX,'ttl_default':SHARED_TTL_DEFAULT,'guest_access':guest_enabled()},v2=True)
   if u.path=='/api/v2/me/activity':
    x=self.user(v2=True)
    if not x:return
    limit=min(100,max(1,int(q.get('limit',['25'])[0]))) if q.get('limit',['25'])[0].isdigit() else 25
    c=db()
    try: rows=[{'id':r['id'],'action':r['action'],'path':r['path'],'created':r['created']} for r in c.execute('SELECT id,action,path,created FROM audit_log WHERE actor_id=? ORDER BY id DESC LIMIT ?',(x['id'],limit)).fetchall()]
    finally: c.close()
    return self.json({'v':1,'events':rows},v2=True)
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
    c=db(); rows=c.execute('SELECT id,username,role,quota_bytes,state,must_change_password,session_epoch FROM users WHERE guest=0 ORDER BY username').fetchall(); c.close(); return self.json({'users':[dict(r) for r in rows]},v2=True)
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
     c.close()
     # Trash rows carry their own deadline so the client never has to guess when
     # the sweeper will take them. Zero trash_days means retention is disabled.
     days=retention_policy()['trash_days']
     return self.json({'trash':[{**dict(row),'expires':(row['created']+days*86400) if days else 0}
                                for row in rows],'retain_days':days},v2=v2)
    else:
     rows=c.execute('SELECT id,path,expires,created,revoked,max_downloads,download_count,upload_only,password_verifier FROM shares WHERE owner_id=? AND scope=? ORDER BY created DESC',(x['id'],scope)).fetchall()
     c.close()
     # The verifier itself never leaves the server; only whether one exists.
     return self.json({'shares':[{**{k:v for k,v in dict(row).items() if k!='password_verifier'},
                                  'password_protected':bool(row['password_verifier'])} for row in rows]},v2=v2)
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
  except PermissionError as e:
   code=str(e) or 'forbidden'
   return self.error2(code,403) if u.path.startswith('/api/v2/') else self.json({'error':code},403)
  except (ValueError,FileNotFoundError,NotADirectoryError) as e:self.json({'error':str(e) or '찾을 수 없습니다'},400)
 def do_HEAD(self): return self.do_GET()
 def do_OPTIONS(self):
  if self.proxy_webdav(): return
  # The Windows WebDAV redirector probes the site root before it will treat any
  # URL below it as DAV. Answering 501 here made it fall back to SMB and report
  # "Windows cannot access". The real collections live under /dav/.
  self.send_response(200)
  self.send_header('DAV','1,2'); self.send_header('MS-Author-Via','DAV')
  self.send_header('Allow','OPTIONS, GET, HEAD, POST, PUT, PATCH, DELETE')
  self.send_header('Content-Length','0')
  self.security(); self.send_header('Cache-Control','private, no-store')
  self.end_headers()
 def do_PROPFIND(self): return self.proxy_webdav()
 def do_PROPPATCH(self): return self.proxy_webdav()
 def do_MKCOL(self): return self.proxy_webdav()
 def do_MOVE(self): return self.proxy_webdav()
 def do_COPY(self): return self.proxy_webdav()
 def do_LOCK(self): return self.proxy_webdav()
 def do_UNLOCK(self): return self.proxy_webdav()
 def do_REPORT(self): return self.proxy_webdav()
 def login(self,d,v2=False):
  username=str(d.get('username','')).strip(); ip=self.remote_ip(); key=(ip,username.casefold()); now=time.time()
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
  supplied_device_id=device_cookie_value(self.cookies(),user['id'])
  trusted_device=registered_device(user,supplied_device_id)
  c=db(); credential=c.execute('SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?',(user['id'],)).fetchone()
  if credential and credential['totp_secret'] and not trusted_device:
   # The throttle counter stays armed until the second factor also passes, otherwise a
   # stolen password would buy an attacker unlimited guesses at a six-digit code.
   try: counter=verify_totp(unprotect_secret(credential['totp_secret'],credential['totp_key_version']),d.get('totp_code',d.get('totpCode',d.get('code',''))),credential['totp_last_counter'])
   except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503) if v2 else self.json({'error':'two-factor-unavailable'},503)
   if counter is None:
    recovery=str(d.get('recovery_code',d.get('recoveryCode',''))).strip().lower()
    rows=c.execute('SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0',(user['id'],)).fetchall(); match=next((r['code_hash'] for r in rows if verify_password(recovery,r['code_hash'])),None)
    if not match:
     supplied=bool(str(d.get('totp_code',d.get('totpCode',d.get('code','')))).strip() or recovery)
     if supplied:
      audit_tx(c,user['id'],'security.totp.failed','',{'ip':self.remote_ip()}); c.commit()
     c.close()
     if supplied and not record_failed_login(key,now): return self.error2('login-throttled',429) if v2 else self.json({'error':'로그인 시도가 너무 많습니다'},429)
     return self.error2('two-factor-required',401,details={'challenge':'totp-or-recovery'}) if v2 else self.json({'error':'two-factor-required','challenge':'totp-or-recovery'},401)
    c.execute('UPDATE recovery_codes SET used=1 WHERE user_id=? AND code_hash=?',(user['id'],match))
    audit_tx(c,user['id'],'security.recovery.used')
   else: c.execute('UPDATE security_credentials SET totp_last_counter=? WHERE user_id=?',(counter,user['id']))
   c.commit()
  c.close()
  with FAILED_LOCK: FAILED.pop(key,None)
  expired=password_expired(user)
  if expired: mark_password_expired(user['id'])
  touch_last_seen(user['id'],now)
  restricted=expired or user['state']=='password_change_required' or user['must_change_password']; device_id=ensure_device(user,supplied_device_id,self.headers.get('User-Agent',''),now); sid,csrf=make_session(user,restricted,device_id,reuse_device=True); secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
  audit2(user['id'],'login','',self.remote_ip()); b=json.dumps({'csrf':csrf,'user':user['username'],'restricted':bool(restricted)}).encode(); self.send_response(200); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(b))); self.send_header('Set-Cookie',f'nas_session={sid}; Max-Age={SESSION_TTL}; HttpOnly; SameSite=Strict; Path=/{secure}'); self.send_header('Set-Cookie',f'nas_csrf={csrf}; Max-Age={SESSION_TTL}; SameSite=Strict; Path=/{secure}'); self.send_header('Set-Cookie',device_cookie_header(device_id,secure,user['id'])); self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers(); self.wfile.write(b)
 def do_POST(self):
  if self.proxy_webdav(): return
  u=urllib.parse.urlsplit(self.path)
  try:
   if re.fullmatch(r'/s/[A-Za-z0-9_-]{1,128}/unlock',u.path): return self.share_unlock(u.path.split('/')[2])
   # The document server posts the save notice here. It is not a browser request:
   # there is no cookie and no CSRF token, only the grant and its own JWT.
   if u.path=='/api/v2/files/office-callback': return self.office_callback(u)
   if u.path=='/api/v2/files/hwp-save': return self.editor_save(u,'hwp')
   if u.path=='/api/v2/files/hwp-save-as': return self.editor_save_as(u,'hwp')
   if u.path=='/api/v2/files/text-save': return self.editor_save(u,'text')
   if u.path=='/api/v2/files/text-save-as': return self.editor_save_as(u,'text')
   d=self.body()
   if u.path in ('/api/login','/api/v2/login'): return self.login(d,u.path.startswith('/api/v2'))
   vault_rename_match=re.fullmatch(r'/api/v2/vault/([0-9a-f-]{20,64})/rename',u.path)
   if vault_rename_match:
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    if set(d)-{'v','name'} or d.get('v')!=1:return self.error2('invalid-vault-dto',400)
    try: result=rename_vault_folder(x['id'],vault_rename_match.group(1),d.get('name'))
    except sqlite3.IntegrityError:return self.error2('vault-name-conflict',409)
    except FileNotFoundError:return self.error2('vault-not-found',404)
    except ValueError as error:return self.error2(str(error),400)
    return self.json({'v':1,**result},v2=True)
   if u.path=='/api/v2/vault':
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    if set(d)-{'v','name','salt','iterations','check_nonce','check_ciphertext','crypto_version','key_nonce','key_ciphertext'} or d.get('v')!=1:
     return self.error2('invalid-vault-dto',400)
    crypto_version=d.get('crypto_version',1)
    if isinstance(crypto_version,bool) or not isinstance(crypto_version,int) or crypto_version not in (1,2):
     return self.error2('invalid-vault-crypto-version',400)
    try:
     name=vault_folder_name(d.get('name'),'개인 보안 폴더')
     salt=vault_unb64(d.get('salt'),16,512)
     check_nonce=vault_unb64(d.get('check_nonce'),12,12)
     check_ciphertext=vault_unb64(d.get('check_ciphertext'),16,VAULT_MAX_METADATA)
     key_nonce=vault_unb64(d.get('key_nonce'),12,12) if crypto_version==2 else None
     key_ciphertext=vault_unb64(d.get('key_ciphertext'),48,VAULT_MAX_METADATA) if crypto_version==2 else None
    except ValueError as error:return self.error2(str(error),400)
    if crypto_version==1 and ('key_nonce' in d or 'key_ciphertext' in d):
     return self.error2('invalid-vault-dto',400)
    iterations=d.get('iterations')
    if isinstance(iterations,bool) or not isinstance(iterations,int) or not VAULT_MIN_ITERATIONS<=iterations<=VAULT_MAX_ITERATIONS:
     return self.error2('invalid-vault-iterations',400)
    vault_id=str(uuid.uuid4())
    try: vault_root(x['id'],vault_id,create=True)
    except (OSError,ValueError): return self.error2('vault-storage-invalid',500)
    now=int(time.time()); c=db()
    try:
     c.execute('INSERT INTO encrypted_vault_folders(id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)',
               (vault_id,x['id'],name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,now,now))
     audit_tx(c,x['id'],'security.vault.created',name,{'vault_id':vault_id,'crypto_version':crypto_version})
     c.commit()
    except sqlite3.IntegrityError:
     c.rollback(); return self.error2('vault-name-conflict',409)
    finally:c.close()
    return self.json({'v':1,'id':vault_id,'name':name,**vault_listing(x)},201,v2=True)
   if u.path=='/api/v2/vault/items':
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    if set(d)-{'v','id','vault_id','name_nonce','name_ciphertext','plaintext_size','chunk_size','chunk_count'} or d.get('v')!=1 or 'id' not in d:
     return self.error2('invalid-vault-item-dto',400)
    try: vault_id=d.get('vault_id') or default_vault_id(x['id']); vault_folder_row(x['id'],vault_id)
    except (FileNotFoundError,ValueError) as error:return self.error2(str(error),404 if isinstance(error,FileNotFoundError) else 400)
    try:
     name_nonce=vault_unb64(d.get('name_nonce'),12,12)
     name_ciphertext=vault_unb64(d.get('name_ciphertext'),16,VAULT_MAX_METADATA)
     expected=vault_expected_ciphertext(d.get('plaintext_size'),d.get('chunk_size'),d.get('chunk_count'))
     vault_root(x['id'],vault_id,create=True)
    except ValueError as error:return self.error2(str(error),400)
    except OSError:return self.error2('vault-storage-invalid',500)
    # The browser authenticates metadata with this exact identifier. Requiring
    # it prevents an old client from silently creating ciphertext that can
    # never be listed again after the server chooses a different ID.
    ident=d.get('id')
    if not isinstance(ident,str) or not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident):
     return self.error2('invalid-vault-item-dto',400)
    c=db()
    try:
     if c.execute('SELECT 1 FROM encrypted_vault_items WHERE id=?',(ident,)).fetchone():
      return self.error2('vault-item-conflict',409)
    finally:c.close()
    reservation=None; now=int(time.time()); expires=now+86400
    try:
     reservation=check_quota(x,home_root(x['id']),expected)
     vault_parts_root(x['id'],vault_id,ident,create=True)
     c=db()
     try:
      c.execute('INSERT INTO encrypted_vault_items(id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,ciphertext_size,storage,state,reservation_id,created,updated,expires) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
                (ident,x['id'],vault_id,name_nonce,name_ciphertext,int(d['plaintext_size']),int(d['chunk_size']),int(d['chunk_count']),0,ident+'.bin','uploading',reservation,now,now,expires))
      c.commit()
     finally:c.close()
     try:vault_ensure_staging(x['id'],vault_id,ident,expected)
     except (OSError,ValueError):
      c=db()
      try:c.execute('DELETE FROM encrypted_vault_items WHERE id=? AND user_id=?',(ident,x['id']));c.commit()
      finally:c.close()
      try:vault_secure_remove_tree(vault_parts_root(x['id'],vault_id,ident))
      except (OSError,ValueError):pass
      raise
    except sqlite3.IntegrityError:
     release_quota(reservation); return self.error2('vault-item-conflict',409)
    except (OSError,ValueError):
     release_quota(reservation); return self.error2('vault-storage-invalid',500)
    except BaseException:
     release_quota(reservation); raise
    return self.json({'v':1,'id':ident,'vault_id':vault_id,'state':'uploading','plaintext_size':int(d['plaintext_size']),
                      'chunk_size':int(d['chunk_size']),'chunk_count':int(d['chunk_count']),
                      'ciphertext_size':expected,'expires':expires},201,v2=True)
   complete_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})/complete',u.path)
   if complete_match:
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    if set(d)!={'v'} or d.get('v')!=1:return self.error2('invalid-vault-item-dto',400)
    ident=complete_match.group(1); c=db()
    try: row=c.execute('SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?',(ident,x['id'])).fetchone()
    finally:c.close()
    if not row:return self.error2('vault-item-not-found',404)
    if row['state']=='complete':return self.json({'v':1,'id':ident,'state':'complete','ciphertext_size':int(row['ciphertext_size'])},v2=True)
    if row['expires']<=int(time.time()):return self.error2('vault-item-expired',409)
    try:
     vault_id=row['vault_id'] or row['user_id']; root=vault_root(x['id'],vault_id); parts=vault_parts_root(x['id'],vault_id,ident)
     expected=vault_expected_ciphertext(int(row['plaintext_size']),int(row['chunk_size']),int(row['chunk_count']))
    except (OSError,ValueError):return self.error2('vault-storage-invalid',500)
    target=vault_storage_path(x['id'],vault_id,row['storage']);staging=vault_staging_path(x['id'],vault_id,ident,create=True)
    try:
     marker_paths=[vault_part_marker_path(x['id'],vault_id,ident,index) for index in range(int(row['chunk_count']))]
     has_markers=any(marker.exists() for marker in marker_paths)
     if not staging.exists() and has_markers:return self.error2('vault-storage-invalid',500)
     staging=vault_ensure_staging(x['id'],vault_id,ident,expected)
     fd=os.open(staging,os.O_RDWR|os.O_NOFOLLOW)
     try:
      for index in range(int(row['chunk_count'])):
       marker=marker_paths[index]
       if marker.is_file() and not marker.is_symlink():
        try: marker_hash=marker.read_text().strip().lower()
        except OSError:return self.error2('vault-storage-invalid',500)
        if not re.fullmatch(r'[0-9a-f]{64}',marker_hash):return self.error2('vault-storage-invalid',500)
        continue
       legacy=vault_part_path(x['id'],vault_id,ident,index);size=vault_part_size(row,index)
       if not legacy.is_file() or legacy.is_symlink() or legacy.stat().st_size!=size:return self.error2('vault-item-incomplete',409)
       offset=vault_part_offset(row,index);written_total=0
       with legacy.open('rb') as source:
        while True:
         block=source.read(1024*1024)
         if not block:break
         written=os.pwrite(fd,block,offset+written_total)
         if written!=len(block):raise OSError('vault-publish-short-write')
         written_total+=written
       if written_total!=size:return self.error2('vault-item-incomplete',409)
      os.fsync(fd)
     finally:os.close(fd)
     rename_noreplace(staging,target);staging=None
    except FileExistsError:return self.error2('vault-item-conflict',409)
    except (OSError,ValueError) as error:return self.error2(str(error) or 'vault-publish-failed',500)
    c=db(); changed=False
    try:
     c.execute('BEGIN IMMEDIATE')
     fresh=c.execute('SELECT state,reservation_id FROM encrypted_vault_items WHERE id=? AND user_id=?',(ident,x['id'])).fetchone()
     if not fresh: c.rollback(); return self.error2('vault-item-not-found',404)
     if fresh['state']=='complete':c.rollback();return self.json({'v':1,'id':ident,'state':'complete','ciphertext_size':expected},v2=True)
     changed=bool(c.execute("UPDATE encrypted_vault_items SET state='complete',ciphertext_size=?,updated=?,reservation_id=NULL WHERE id=? AND user_id=? AND state='uploading'",(expected,int(time.time()),ident,x['id'])).rowcount)
     if not changed:c.rollback();return self.error2('vault-item-conflict',409)
     if fresh['reservation_id']:c.execute('DELETE FROM quota_reservations WHERE id=?',(fresh['reservation_id'],))
     audit_tx(c,x['id'],'security.vault.item.completed',ident,{'bytes':expected});c.commit()
    finally:c.close()
    shutil.rmtree(parts,ignore_errors=True);invalidate_stored_bytes()
    return self.json({'v':1,'id':ident,'state':'complete','ciphertext_size':expected},v2=True)
   if u.path=='/api/v2/files/guest-edit':
    x=self.user(csrf=True,v2=True,files=True)
    if not x:return
    if not is_guest(x):return self.error2('guest-scope-forbidden',403)
    if set(d)-{'v','scope','path'} or d.get('v')!=1:return self.error2('invalid-editor-dto',400)
    scope=str(d.get('scope','shared')); relative=str(d.get('path',''))
    try:
     root=principal_root(x,scope); source=scoped_path(root,relative)
     if source.is_symlink() or not source.is_file():return self.error2('not-found',404)
     require_guest_file_password(x,scope,relative,self.headers.get('X-SHNAS-Guest-File-Password',''),self.remote_ip())
    except PermissionError as error:return self.error2(str(error),403)
    except ValueError:return self.error2('invalid-path',400)
    if not (office_editable(source.name) or hwp_editable(source.name) or text_editable(source.name)):
     return self.error2('unsupported-media',415)
    expires=int(time.time())+GUEST_EDIT_GRANT_TTL
    return self.json({'v':1,'grant':guest_edit_grant(x,scope,relative,expires),'expires':expires},v2=True)
   if u.path=='/api/v2/files/office-save-as': return self.office_save_as(u,d)
   if u.path=='/api/v2/files/office-convert-save': return self.office_convert_save(u,d)
   # An editing session: the browser gets a config, the document server gets a
   # signed grant that names exactly one file. No session cookie leaves this origin.
   if u.path=='/api/v2/files/office-session':
    x=self.user(csrf=True,v2=True,files=True)
    if not x:return
    if not office_enabled(): return self.error2('office-disabled',503)
    if set(d)-{'v','scope','path','mode','lang','guest_edit_grant'} or d.get('v')!=1: return self.error2('invalid-office-dto',400)
    scope=str(d.get('scope','home')); relative=str(d.get('path',''))
    mode=str(d.get('mode','edit'))
    if mode not in ('edit','view'): return self.error2('invalid-office-dto',400)
    lang=str(d.get('lang','en'))
    if lang not in ('ko','en'): lang='en'
    try: root=principal_root(x,scope)
    except PermissionError: return self.error2('forbidden',403)
    try: source=scoped_path(root,relative)
    except ValueError: return self.error2('invalid-path',400)
    if source.is_symlink() or not source.is_file(): return self.error2('not-found',404)
    kind=office_document_type(source.name)
    if not kind: return self.error2('unsupported-media',415)
    # A reader on a shared folder must not be handed an editing grant.
    if mode=='edit':
     if not office_editable(source.name): return self.error2('unsupported-media',415)
     try: require_folder_write(x,scope)
     except PermissionError: return self.error2('forbidden',403)
     try: require_shared_owner(x,scope,relative)
     except PermissionError:return self.error2('shared-owner-required',403)
     if is_guest(x) and not guest_edit_grant_valid(x,scope,relative,d.get('guest_edit_grant','')):
      return self.error2('guest-file-password-invalid',403)
     try:
      office_normalize_pptx(x,scope,root,source)
     except ValueError as error:
      return self.error2(str(error),422)
     except OSError as error:
      return self.error2(str(error) or 'office-repair-failed',503)
    stat=source.stat()
    expires=int(time.time())+OFFICE_GRANT_TTL
    grant=office_grant(x['id'],scope,relative,expires,mode)
    key=office_session_key(scope,relative,stat.st_mtime_ns,stat.st_size)
    fetch=('%s/api/v2/files/office-content?owner=%s&scope=%s&path=%s&grant=%s'
           %(OFFICE_CALLBACK_BASE.rstrip('/') or OFFICE_PUBLIC_URL.rstrip('/'),
             urllib.parse.quote(x['id']),urllib.parse.quote(scope),
             urllib.parse.quote(relative),urllib.parse.quote(grant)))
    callback=fetch.replace('/office-content?','/office-callback?',1)
    config={'document':{'fileType':PurePosixPath(source.name).suffix.lower().lstrip('.'),
                        'key':key,'title':source.name,'url':fetch,
                        'permissions':{'edit':mode=='edit','download':True,'print':True}},
            'documentType':kind,
            'editorConfig':{'mode':mode,'lang':lang,
                            'callbackUrl':callback,
                            'user':{'id':x['id'],'name':x['username']},
                            'customization':{'autosave':True,'forcesave':True}}}
    config['token']=office_jwt(config)
    audit2(x['id'],'office.session',relative,mode)
    return self.json({'v':1,'server':OFFICE_PUBLIC_URL.rstrip('/'),'key':key,'mode':mode,
                      'expires':expires,
                      'save_as_url':'/api/v2/files/office-save-as?'+urllib.parse.urlencode({'owner':x['id'],'scope':scope,'path':relative,'grant':grant}),
                      'convert_save_url':'/api/v2/files/office-convert-save?'+urllib.parse.urlencode({'owner':x['id'],'scope':scope,'path':relative,'grant':grant}),
                      'config':config},v2=True)
   if u.path=='/api/v2/files/hwp-session': return self.editor_session(d,'hwp')
   if u.path=='/api/v2/files/text-session': return self.editor_session(d,'text')
   if u.path=='/api/v2/guest':
    if not guest_enabled(): return self.error2('guest-access-disabled',403)
    if login_rate_limited(self.remote_ip(),int(time.time())): return self.error2('login-throttled',429)
    user=ensure_guest_account()
    device_id=ensure_device(user,device_cookie_value(self.cookies(),user['id']),self.headers.get('User-Agent',''))
    sid,csrf=make_session(user,False,device_id,reuse_device=True)
    audit2(user['id'],'login.guest','',self.remote_ip())
    secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
    b=json.dumps({'request_id':secrets.token_hex(8),'v':1,'csrf':csrf,'user':user['username'],'guest':True}).encode()
    self.send_response(200); self.send_header('Content-Type','application/json; charset=utf-8'); self.send_header('Content-Length',str(len(b)))
    self.send_header('Set-Cookie',f'nas_session={sid}; Max-Age={SESSION_TTL}; HttpOnly; SameSite=Strict; Path=/{secure}')
    self.send_header('Set-Cookie',f'nas_csrf={csrf}; Max-Age={SESSION_TTL}; SameSite=Strict; Path=/{secure}')
    self.send_header('Set-Cookie',device_cookie_header(device_id,secure,user['id']))
    self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization')
    self.end_headers(); self.wfile.write(b); return
   if u.path=='/api/v2/signup':
    if set(d)!={'v','username','password'} or d.get('v')!=1: return self.error2('invalid-signup-dto',400)
    if signup_rate_limited(self.remote_ip(),consume=False): return self.error2('too-many-requests',429)
    try: username=valid_username(str(d.get('username','')))
    except ValueError: return self.error2('invalid-username',400)
    password=str(d.get('password',''))
    try: check_password_policy(password,username)
    except ValueError as error: return self.error2(str(error),400,details=password_policy())
    # Only a request that actually enters the queue consumes the visitor's budget,
    # so a typo or a weak password never locks someone out for an hour.
    if signup_rate_limited(self.remote_ip()): return self.error2('too-many-requests',429)
    try: ident=request_signup(username,password)
    except FileExistsError: return self.error2('signup-already-requested',409)
    return self.json({'v':1,'id':ident,'state':'pending'},201,v2=True)
   if u.path in ('/api/v2/admin/backups','/api/v2/admin/backups/toggle','/api/v2/admin/backups/run','/api/v2/admin/backups/restore'):
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    try:
     if u.path=='/api/v2/admin/backups':
      if set(d)!={'v','scope','target','interval_seconds','keep_count'} or d.get('v')!=1: return self.error2('invalid-backup-dto',400)
      return self.json({'v':1,**create_backup_schedule(x,str(d.get('scope','')),str(d.get('target','')),d.get('interval_seconds'),d.get('keep_count'))},201,v2=True)
     if u.path=='/api/v2/admin/backups/restore':
      if set(d)!={'v','target','snapshot_id','mode'} or d.get('v')!=1: return self.error2('invalid-backup-dto',400)
      return self.json({'v':1,**create_restore_request(x,str(d.get('target','')),str(d.get('snapshot_id','')),d.get('mode'))},202,v2=True)
     if u.path=='/api/v2/admin/backups/run':
      if set(d)!={'v','id'} or d.get('v')!=1: return self.error2('invalid-backup-dto',400)
      return self.json({'v':1,**run_backup_schedule_now(x,str(d.get('id','')))},202,v2=True)
     if set(d)!={'v','id','enabled'} or d.get('v')!=1 or not isinstance(d.get('enabled'),bool): return self.error2('invalid-backup-dto',400)
     return self.json({'v':1,**update_backup_schedule(x,str(d.get('id','')),d['enabled'])},v2=True)
    except ValueError as error: return self.error2(str(error) or 'invalid-request',400)
    except FileExistsError as error: return self.error2(str(error) or 'backup-schedule-limit',409)
    except FileNotFoundError as error: return self.error2(str(error) or 'backup-schedule-not-found',404)
   if u.path in ('/api/v2/groups','/api/v2/groups/members','/api/v2/folders','/api/v2/folders/grant','/api/v2/folders/quota'):
    x=self.user(True,True,True)
    if not x:return
    try:
     if u.path=='/api/v2/groups':
      if set(d)!={'v','name'} or d.get('v')!=1: return self.error2('invalid-group-dto',400)
      return self.json({'v':1,**create_group(x,str(d.get('name','')))},201,v2=True)
     if u.path=='/api/v2/groups/members':
      if set(d)!={'v','group_id','user_id','member'} or d.get('v')!=1 or not isinstance(d.get('member'),bool): return self.error2('invalid-group-dto',400)
      set_group_member(x,str(d.get('group_id','')),str(d.get('user_id','')),d['member'])
      return self.json({'v':1,'group_id':str(d.get('group_id','')),'user_id':str(d.get('user_id','')),'member':d['member']},v2=True)
     if u.path=='/api/v2/folders':
      if set(d)!={'v','name'} or d.get('v')!=1: return self.error2('invalid-folder-dto',400)
      return self.json({'v':1,**create_team_folder(x,str(d.get('name','')))},201,v2=True)
     if u.path=='/api/v2/folders/quota':
      if set(d)!={'v','folder_id','quota_bytes'} or d.get('v')!=1: return self.error2('invalid-folder-dto',400)
      return self.json({'v':1,**set_team_folder_quota(x,str(d.get('folder_id','')),d.get('quota_bytes'))},v2=True)
     if set(d)!={'v','folder_id','subject_kind','subject_id','access'} or d.get('v')!=1: return self.error2('invalid-grant-dto',400)
     set_folder_grant(x,str(d.get('folder_id','')),str(d.get('subject_kind','')),str(d.get('subject_id','')),str(d.get('access','')))
     return self.json({'v':1,'folder_id':str(d.get('folder_id','')),'access':str(d.get('access',''))},v2=True)
    except PermissionError: return self.error2('forbidden',403)
    except ValueError as error: return self.error2(str(error) or 'invalid-request',400)
    except FileExistsError as error: return self.error2(str(error) or 'already-exists',409)
    except FileNotFoundError as error: return self.error2(str(error) or 'not-found',404)
   if u.path in ('/api/v2/admin/groups','/api/v2/admin/groups/members','/api/v2/admin/folders','/api/v2/admin/folders/grant','/api/v2/admin/folders/quota'):
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    try:
     if u.path=='/api/v2/admin/groups':
      if set(d)!={'v','name'} or d.get('v')!=1: return self.error2('invalid-group-dto',400)
      return self.json({'v':1,**create_group(x,str(d.get('name','')))},201,v2=True)
     if u.path=='/api/v2/admin/groups/members':
      if set(d)!={'v','group_id','user_id','member'} or d.get('v')!=1 or not isinstance(d.get('member'),bool): return self.error2('invalid-group-dto',400)
      set_group_member(x,str(d.get('group_id','')),str(d.get('user_id','')),d['member'])
      return self.json({'v':1,'group_id':str(d.get('group_id','')),'user_id':str(d.get('user_id','')),'member':d['member']},v2=True)
     if u.path=='/api/v2/admin/folders':
      if set(d)!={'v','name'} or d.get('v')!=1: return self.error2('invalid-folder-dto',400)
      return self.json({'v':1,**create_team_folder(x,str(d.get('name','')))},201,v2=True)
     if u.path=='/api/v2/admin/folders/quota':
      if set(d)!={'v','folder_id','quota_bytes'} or d.get('v')!=1: return self.error2('invalid-folder-dto',400)
      return self.json({'v':1,**set_team_folder_quota(x,str(d.get('folder_id','')),d.get('quota_bytes'))},v2=True)
     if set(d)!={'v','folder_id','subject_kind','subject_id','access'} or d.get('v')!=1: return self.error2('invalid-grant-dto',400)
     set_folder_grant(x,str(d.get('folder_id','')),str(d.get('subject_kind','')),str(d.get('subject_id','')),str(d.get('access','')))
     return self.json({'v':1,'folder_id':str(d.get('folder_id','')),'access':str(d.get('access',''))},v2=True)
    except ValueError as error: return self.error2(str(error) or 'invalid-request',400)
    except FileExistsError as error: return self.error2(str(error) or 'already-exists',409)
    except FileNotFoundError as error: return self.error2(str(error) or 'not-found',404)
   if u.path=='/api/v2/files/pdf-tool':
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    if set(d)!={'v','scope','paths','operation','options','destination','name'} or d.get('v')!=1:
     return self.error2('invalid-pdf-tool-dto',400)
    scope=str(d.get('scope','home'));operation=str(d.get('operation',''));rule=PDF_TOOL_RULES.get(operation)
    paths=d.get('paths');result=None
    if not rule or not isinstance(paths,list) or not all(isinstance(value,str) for value in paths):
     return self.error2('invalid-pdf-tool-dto',400)
    endpoint,minimum,maximum,kind,fallback_suffix=rule
    if not minimum<=len(paths)<=maximum or len(set(paths))!=len(paths):return self.error2('invalid-pdf-tool-input-count',400)
    try:
     root=principal_root(x,scope);require_folder_write(x,scope)
     sources=[];total=0
     for relative in paths:
      source=scoped_path(root,relative)
      if source.is_symlink() or not source.is_file():raise FileNotFoundError('not-found')
      if not pdf_tool_accepts(kind,source):raise ValueError('pdf-tool-input-unsupported')
      total+=source.stat().st_size
      if total>PDF_ENGINE_MAX_SOURCE:raise OverflowError('pdf-tool-source-too-large')
      sources.append(source)
     destination=scoped_path(root,str(d.get('destination','')))
     if destination.is_symlink() or not destination.is_dir():raise FileNotFoundError('destination-not-found')
     fields=pdf_tool_fields(operation,d.get('options'))
     result,content_type=pdf_engine_run(endpoint,sources,fields)
     suffix=PDF_TOOL_CONTENT_SUFFIX.get(content_type,fallback_suffix)
     raw_name=str(d.get('name','')).strip() or (sources[0].stem+'-'+operation)
     raw_name=valid_name(raw_name)
     if not raw_name.lower().endswith(suffix):raw_name+=suffix
     target=destination/raw_name
     if target.exists():raise FileExistsError('destination-exists')
     store_new_path(x,scope,root,target,result)
     if scope=='shared':register_shared_owner(x['id'],rel(target,root))
     audit2(x['id'],'file.pdf-tool',rel(target,root),{'operation':operation,'inputs':len(sources),'bytes':target.stat().st_size})
     return self.json({'v':1,'operation':operation,'path':rel(target,root),'name':target.name,
                       'size':target.stat().st_size,'type':mimetypes.guess_type(target.name)[0] or content_type},201,v2=True)
    except FileNotFoundError as error:return self.error2(str(error) or 'not-found',404)
    except FileExistsError:return self.error2('destination-exists',409)
    except PermissionError:return self.error2('forbidden',403)
    except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',413)
    except TimeoutError:return self.error2('pdf-tool-timeout',504)
    except ValueError as error:
     code=(str(error) or 'pdf-tool-processing-failed').split(':',1)[0]
     return self.error2(code,422)
    except OSError:return self.error2('pdf-tool-unavailable',503)
    finally:
     if result is not None:result.unlink(missing_ok=True)
   if u.path=='/api/v2/files/extract':
    x=self.user(True,True,True)
    if not x:return
    if set(d)!={'v','scope','path'} or d.get('v')!=1: return self.error2('invalid-extract-dto',400)
    scope=str(d.get('scope','home'))
    try:
     root=principal_root(x,scope)
     return self.json({'v':1,**extract_archive(x,scope,root,str(d.get('path','')))},201,v2=True)
    except FileNotFoundError: return self.error2('not-found',404)
    except FileExistsError: return self.error2('destination-exists',409)
    except OverflowError as error: return self.error2(str(error) or 'quota-exceeded',413)
    except PermissionError: return self.error2('forbidden',403)
    except ValueError as error: return self.error2(str(error) or 'invalid-archive',400)
   if u.path=='/api/v2/files/archive':
    x=self.user(True,True,True)
    if not x:return
    if set(d)!={'v','scope','paths'} or d.get('v')!=1: return self.error2('invalid-archive-dto',400)
    scope=str(d.get('scope','home')); root=principal_root(x,scope)
    try: entries=collect_archive_entries(root,d.get('paths'))
    except FileNotFoundError: return self.error2('archive-entry-missing',404)
    except ValueError as error: return self.error2(str(error),400)
    return self.serve_archive(entries,scope)
   if u.path=='/api/v2/snapshots/schedule':
    x=self.user(True,True,True)
    if not x:return
    if set(d)-{'v','scope','interval_seconds','keep_count','enabled'} or d.get('v')!=1: return self.error2('invalid-snapshot-dto',400)
    enabled=d.get('enabled',True)
    if not isinstance(enabled,bool): return self.error2('invalid-snapshot-dto',400)
    try:
     return self.json({'v':1,**upsert_snapshot_schedule(x,str(d.get('scope','home')),d.get('interval_seconds'),d.get('keep_count'),enabled)},v2=True)
    except ValueError as error: return self.error2(str(error) or 'invalid-request',400)
    except FileExistsError as error: return self.error2(str(error) or 'snapshot-schedule-limit',409)
    except PermissionError: return self.error2('forbidden',403)
   if u.path in ('/api/v2/snapshots','/api/v2/snapshots/restore'):
    x=self.user(True,True,True)
    if not x:return
    try:
     if u.path=='/api/v2/snapshots':
      if set(d)!={'v','scope','label'} or d.get('v')!=1: return self.error2('invalid-snapshot-dto',400)
      return self.json({'v':1,**create_snapshot(x,str(d.get('scope','home')),str(d.get('label','')))},201,v2=True)
     if set(d)!={'v','id'} or d.get('v')!=1: return self.error2('invalid-snapshot-dto',400)
     return self.json({'v':1,**restore_snapshot(x,str(d.get('id','')))},v2=True)
    except FileExistsError as error: return self.error2(str(error) or 'snapshot-limit-reached',409)
    except FileNotFoundError as error: return self.error2(str(error) or 'snapshot-not-found',404)
   if u.path=='/api/v2/admin/signups/decide':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    if set(d)!={'v','id','decision'} or d.get('v')!=1 or d.get('decision') not in ('approve','reject'): return self.error2('invalid-signup-dto',400)
    try: result=decide_signup(x,str(d.get('id','')),str(d.get('decision')))
    except FileNotFoundError: return self.error2('signup-not-found',404)
    except FileExistsError: return self.error2('username-exists',409)
    return self.json({'v':1,**result},v2=True)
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
     _,key_version=_totp_keyring(); c.execute('INSERT INTO security_credentials(user_id,totp_secret,pending_totp_secret,totp_last_counter,pending_created,created,pending_totp_key_version) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET pending_totp_secret=excluded.pending_totp_secret,pending_created=excluded.pending_created,pending_totp_key_version=excluded.pending_totp_key_version',(x['id'],None,protected,-1,int(time.time()),int(time.time()),key_version)); c.commit(); c.close(); encoded=base64.b32encode(secret).decode().rstrip('='); return self.json({'secret':encoded,'otpauth_uri':'otpauth://totp/shNAS:'+urllib.parse.quote(x['username'])+'?secret='+encoded+'&issuer=shNAS'},v2=True)
    if u.path.endswith('/totp/confirm'):
     row=c.execute('SELECT pending_totp_secret,pending_totp_key_version,pending_created FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone()
     if not (row and row['pending_totp_secret']): c.close(); return self.error2('totp-enrollment-missing',409)
     # An abandoned enrolment must not stay usable forever; the QR handoff is short lived.
     if int(time.time())-int(row['pending_created'] or 0)>TOTP_PENDING_TTL:
      c.execute('UPDATE security_credentials SET pending_totp_secret=NULL,pending_totp_key_version=NULL,pending_created=0 WHERE user_id=?',(x['id'],)); c.commit(); c.close(); return self.error2('totp-enrollment-expired',409)
     try: counter=verify_totp(unprotect_secret(row['pending_totp_secret'],row['pending_totp_key_version']),d.get('code',''),-1)
     except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503)
     if counter is None: audit_tx(c,x['id'],'security.totp.failed','',{'stage':'confirm'}); c.commit(); c.close(); return self.error2('invalid-totp',400)
     codes=recovery_codes(); c.execute('UPDATE security_credentials SET totp_secret=pending_totp_secret,totp_key_version=pending_totp_key_version,pending_totp_secret=NULL,pending_totp_key_version=NULL,totp_last_counter=?,pending_created=0 WHERE user_id=?',(counter,x['id'])); c.execute('DELETE FROM recovery_codes WHERE user_id=?',(x['id'],)); c.executemany('INSERT INTO recovery_codes VALUES(?,?,0,?)',[(x['id'],pbkdf2(code),int(time.time())) for code in codes]); audit_tx(c,x['id'],'security.totp.enabled'); c.commit(); c.close(); return self.json({'enabled':True,'recovery_codes':codes},v2=True)
    if u.path.endswith('/totp/cancel'):
     c.execute('UPDATE security_credentials SET pending_totp_secret=NULL,pending_totp_key_version=NULL,pending_created=0 WHERE user_id=?',(x['id'],)); c.commit(); c.close(); return self.json({'cancelled':True},v2=True)
    if u.path.endswith('/totp/disable'):
     row=c.execute('SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?',(x['id'],)).fetchone()
     if not (row and row['totp_secret']): c.close(); return self.error2('totp-not-enabled',409)
     # Turning the second factor off is itself a sensitive act, so it needs the password
     # and a live code (or a recovery code) rather than just a valid session.
     if not verify_password(str(d.get('current_password','')),x['password_verifier']): c.close(); return self.error2('invalid-credentials',401)
     try: counter=verify_totp(unprotect_secret(row['totp_secret'],row['totp_key_version']),d.get('code',''),row['totp_last_counter'])
     except (RuntimeError,SecretTamperedError): c.close(); return self.error2('two-factor-unavailable',503)
     if counter is None:
      recovery=str(d.get('recovery_code','')).strip().lower()
      rows=c.execute('SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0',(x['id'],)).fetchall()
      if not next((r['code_hash'] for r in rows if verify_password(recovery,r['code_hash'])),None):
       audit_tx(c,x['id'],'security.totp.failed','',{'stage':'disable'}); c.commit(); c.close(); return self.error2('invalid-totp',400)
     clear_totp(c,x['id']); audit_tx(c,x['id'],'security.totp.disabled'); c.commit(); c.close(); return self.json({'enabled':False},v2=True)
    if u.path.endswith('/recovery/regenerate'):
     codes=recovery_codes(); c.execute('DELETE FROM recovery_codes WHERE user_id=?',(x['id'],)); c.executemany('INSERT INTO recovery_codes VALUES(?,?,0,?)',[(x['id'],pbkdf2(code),int(time.time())) for code in codes]); audit_tx(c,x['id'],'security.recovery.regenerated'); c.commit(); c.close(); return self.json({'recovery_codes':codes},v2=True)
    c.close(); return self.error2('not-found',404)
   if u.path=='/api/v2/logout':
    x=self.user(True,True)
    if not x:return
    c=db(); c.execute('UPDATE sessions SET revoked=1 WHERE id=?',(x['sid'],)); c.commit(); c.close()
    secure='; Secure' if self.headers.get('X-Forwarded-Proto','').lower()=='https' else ''
    b=json.dumps({'request_id':secrets.token_hex(8),'logged_out':True}).encode()
    self.send_response(200); self.send_header('Content-Type','application/json; charset=utf-8'); self.send_header('Content-Length',str(len(b))); self.send_header('Set-Cookie',f'nas_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/{secure}'); self.send_header('Set-Cookie',f'nas_csrf=; Max-Age=0; SameSite=Strict; Path=/{secure}');
    if getattr(self,'_device_cookie_id',''): self.send_header('Set-Cookie',device_cookie_header(self._device_cookie_id,secure,getattr(self,'_device_cookie_user_id',x['id'])))
    self.security(); self.send_header('Cache-Control','private, no-store'); self.send_header('Vary','Cookie, Authorization'); self.end_headers(); self.wfile.write(b); return
   if u.path=='/api/v2/admin/retention':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    if set(d)-{'v','trash_days','version_keep','version_days'} or d.get('v')!=1: return self.error2('invalid-retention-dto',400)
    limits={'trash_days':3650,'version_keep':1000,'version_days':3650}
    for name,ceiling in limits.items():
     if name not in d: continue
     value=d[name]
     if isinstance(value,bool) or not isinstance(value,int) or value<0 or value>ceiling:
      return self.error2('invalid-retention-dto',400,details={'field':name,'max':ceiling})
     set_setting('retention:'+name,value)
    audit2(x['id'],'admin.retention.updated','',json.dumps(retention_policy(),sort_keys=True))
    return self.json({'v':1,'policy':retention_policy()},v2=True)
   if u.path=='/api/v2/admin/retention/run':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    return self.json({'v':1,'trash_removed':sweep_trash(),'versions_removed':sweep_versions()},v2=True)
   if u.path=='/api/v2/admin/features':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    name=str(d.get('name','')); enabled=d.get('enabled')
    if name not in FEATURE_NAMES or not isinstance(enabled,bool): return self.error2('invalid-feature-flag',400)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     c.execute('INSERT INTO feature_flags(name,enabled) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET enabled=excluded.enabled',(name,int(enabled)))
     audit_tx(c,x['id'],'admin.feature.'+('enabled' if enabled else 'disabled'),name); c.commit()
    finally: c.close()
    return self.json({'v':1,'name':name,'enabled':enabled},v2=True)
   # Observe disk health now. A host collector with privileged access can post its
   # own richer reading; without a payload we record what the kernel already shows.
   if u.path=='/api/v2/admin/disks/observe':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    if set(d)-{'v','device','payload'} or d.get('v')!=1: return self.error2('invalid-smart-dto',400)
    device=d.get('device')
    if device is not None and (not isinstance(device,str) or not device):
     return self.error2('invalid-smart-dto',400)
    supplied=d.get('payload')
    if supplied is not None and not isinstance(supplied,dict): return self.error2('invalid-smart-dto',400)
    try:
     if supplied is not None:
      if not device: return self.error2('invalid-smart-dto',400)
      ingest_smart_observation(device,{**supplied,'source_kind':'host-collector'})
      recorded=[device]
     else:
      recorded=collect_disk_health([device] if device else None)
    except PermissionError as error: return self.error2(str(error) or 'forbidden',403)
    except ValueError as error: return self.error2(str(error) or 'invalid-smart-dto',400)
    audit2(x['id'],'admin.smart.observed','',','.join(recorded))
    return self.json({'v':1,'devices':recorded},v2=True)
   if u.path=='/api/v2/me/dav-password':
    x=self.user(True,True)
    if not x:return
    try: require_feature('webdav')
    except PermissionError: return self.error2('feature-disabled',403)
    if set(d) not in ({'v'},{'v','revoke'}) or d.get('v')!=1: return self.error2('invalid-dav-dto',400)
    now=int(time.time()); c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     # One credential at a time: issuing a new one retires whatever came before.
     c.execute('UPDATE dav_passwords SET revoked=1 WHERE owner_id=? AND revoked=0',(x['id'],))
     if d.get('revoke'):
      audit_tx(c,x['id'],'dav.password.revoked'); c.commit()
      return self.json({'v':1,'revoked':True},v2=True)
     secret=secrets.token_urlsafe(18)
     c.execute('INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES(?,?,?,?,0)',
               (secrets.token_urlsafe(16),x['id'],pbkdf2(secret),now))
     audit_tx(c,x['id'],'dav.password.issued'); c.commit()
    finally: c.close()
    # Shown once: only its verifier is stored.
    return self.json({'v':1,'username':x['username'],'password':secret},v2=True)
   if u.path=='/api/v2/me/sessions/revoke':
    x=self.user(True,True)
    if not x:return
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     c.execute('UPDATE users SET session_epoch=session_epoch+1 WHERE id=?',(x['id'],))
     c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(x['id'],))
     audit_tx(c,x['id'],'account.sessions.revoked'); c.commit()
    finally: c.close()
    return self.json({'v':1,'revoked':True},v2=True)
   if u.path=='/api/v2/admin/guest':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    if set(d)!={'v','enabled'} or d.get('v')!=1 or not isinstance(d.get('enabled'),bool): return self.error2('invalid-guest-dto',400)
    set_setting('guest_access','1' if d['enabled'] else '0')
    if d['enabled']: ensure_guest_account()
    else:
     # Turning it off must also end any session already signed in as the guest.
     c=db()
     try:
      c.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE username=?",(GUEST_USERNAME,))
      c.execute("UPDATE sessions SET revoked=1 WHERE user_id IN (SELECT id FROM users WHERE username=?)",(GUEST_USERNAME,))
      audit_tx(c,x['id'],'admin.guest.disabled'); c.commit()
     finally: c.close()
    return self.json({'v':1,'enabled':d['enabled']},v2=True)
   if u.path=='/api/v2/me/profile':
    x=self.user(True,True)
    if not x:return
    try:
     fields={'display_name':profile_field(d.get('display_name',''),64),'email':valid_email(d.get('email','')),
             'timezone':valid_timezone(d.get('timezone','')),'locale':valid_locale(d.get('locale',''))}
    except ValueError as error: return self.error2(str(error),400)
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     c.execute('UPDATE users SET display_name=?,email=?,timezone=?,locale=? WHERE id=?',
               (fields['display_name'],fields['email'],fields['timezone'],fields['locale'],x['id']))
     audit_tx(c,x['id'],'account.profile.updated'); c.commit()
    finally: c.close()
    return self.json({'v':1,'profile':fields},v2=True)
   if u.path=='/api/v2/me/privacy':
    x=self.user(True,True)
    if not x:return
    if set(d)!={'v','enabled'} or d.get('v')!=1 or not isinstance(d.get('enabled'),bool): return self.error2('invalid-privacy-dto',400)
    c=db()
    try:
     c.execute('UPDATE users SET privacy_mode=? WHERE id=?',(int(d['enabled']),x['id'])); audit_tx(c,x['id'],'security.privacy.changed','',{'enabled':d['enabled']}); c.commit()
    finally: c.close()
    return self.json({'v':1,'enabled':d['enabled']},v2=True)
   if u.path=='/api/v2/me/password':
    x=self.user(True,True)
    if not x:return
    if not verify_password(str(d.get('current_password','')),x['password_verifier']): return self.error2('invalid-credentials',401)
    new=str(d.get('new_password',''))
    try: check_password_policy(new,x['username'])
    except ValueError as error: return self.error2(str(error),400,details=password_policy())
    c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('UPDATE users SET password_verifier=?,state="active",must_change_password=0,session_epoch=session_epoch+1,password_changed=? WHERE id=?',(pbkdf2(new),int(time.time()),x['id'])); c.execute('UPDATE sessions SET revoked=1 WHERE user_id=?',(x['id'],)); audit_tx(c,x['id'],'security.password.changed'); c.commit(); c.close(); return self.json({'changed':True},v2=True)
   if u.path=='/api/v2/admin/users':
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    username=str(d.get('username','')); password=str(d.get('password','')); role=d.get('role','user')
    try:valid_username(username)
    except ValueError:return self.error2('invalid-username',400)
    if role not in ('admin','user'):return self.error2('invalid-user',400)
    try: check_password_policy(password,username)
    except ValueError as error: return self.error2(str(error),400,details=password_policy())
    uid=str(uuid.uuid4()); quota=int(d.get('quota_bytes',default_quota(role)))
    if quota<=0 or quota%1024:return self.error2('invalid-quota',400)
    c=db()
    stage=ROOT/'.provisioning'/uid; final=home_root(uid)
    try:
     stage.mkdir(parents=True,exist_ok=False); os.chmod(stage,0o700); c.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen) VALUES(?,?,?,?,?,?,?,?,?,?,?)',(uid,username,role,pbkdf2(password),quota,'active',0,0,int(time.time()),int(time.time()),int(time.time()))); final.parent.mkdir(parents=True,exist_ok=True); os.replace(stage,final); audit_tx(c,x['id'],'admin.user.created',uid,{'username':username,'role':role,'quota_bytes':quota}); c.commit()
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
      source=scoped_path(root,d.get('path','')); require_shared_owner(x,scope,rel(source,root),source.is_dir()); vid=capture_version(owner,scope,root,source); return self.json({'id':vid},201,v2=v2)
     if u.path.endswith('versions/restore'):
      row=owned_row('versions',str(d.get('id','')),owner,scope); destination=scoped_path(root,row['path']); restore_noreplace(root,scoped_path(root,row['storage']),destination); return self.json({'restored':True},v2=v2)
     if u.path.endswith('trash/restore'):
      row=owned_row('trash',str(d.get('id','')),owner,scope); restore_from_trash(owner,scope,root,row); return self.json({'restored':True},v2=v2)
     source=scoped_path(root,d.get('path','')); upload_only=bool(d.get('upload_only',False))
     require_shared_owner(x,scope,rel(source,root),source.is_dir())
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
   if u.path.startswith('/api/v2/admin/users/') and u.path.endswith('/totp/reset'):
    x=self.user(True,True)
    if not x:return
    if x['role']!='admin':return self.error2('forbidden',403)
    uid=u.path.split('/')[5]
    c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     target=c.execute('SELECT id,username FROM users WHERE id=?',(uid,)).fetchone()
     if not target: c.rollback(); return self.error2('user-not-found',404)
     # A lost authenticator otherwise locks the account out permanently, so an
     # administrator can clear it. Every reset is audited with the acting admin.
     clear_totp(c,uid); audit_tx(c,x['id'],'security.totp.admin_reset','',{'username':target['username']}); c.commit()
    except Exception: c.rollback(); raise
    finally: c.close()
    return self.json({'reset':True},v2=True)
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
     root=principal_root(x,row['scope']); (internal_dir(root,'.uploads')/(ident+'.part')).unlink(missing_ok=True); remove_parallel_upload_state(root,ident); release_quota(row['reservation_id'])
    return self.json({'v':1,'id':ident,'state':state,'approved':bool(approved)},v2=True)
   if u.path in ('/api/v2/media/index','/api/v2/media/derivatives','/api/v2/media/mobile-upload','/api/v2/uploads/resumable','/api/v2/uploads/resumable/complete'):
    x=self.user(True,True,True)
    if not x:return
    if u.path=='/api/v2/uploads/resumable/complete': scope,root,path='',None,''
    else: scope=str(d.get('scope','home')); root=principal_root(x,scope); path=rel(scoped_path(root,str(d.get('path',''))),root)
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
      if is_guest(x) and row['scope']=='shared' and not row['guest_file_verifier']: c.rollback(); return self.error2('guest-file-password-required',403)
      root=principal_root(x,row['scope']); part=internal_dir(root,'.uploads')/(ident+'.part')
      if row['total_bytes']==0 and not part.exists():
       with part.open('xb'): pass
      if int(row['part_size'] or 0)>0:
       try:
        received=upload_parallel_received(row,root);expected_count=(int(row['total_bytes'])+int(row['part_size'])-1)//int(row['part_size']) if row['total_bytes'] else 0
       except (OSError,ValueError):c.rollback();return self.error2('invalid-upload-part',500)
       if len(received)!=expected_count or not part.is_file() or part.is_symlink() or part.stat().st_size!=row['total_bytes']:c.rollback();return self.error2('incomplete-upload',409)
       c.execute('UPDATE upload_sessions SET received_bytes=? WHERE id=?',(row['total_bytes'],ident))
      elif row['received_bytes']!=row['total_bytes'] or not part.is_file() or part.is_symlink() or part.stat().st_size!=row['total_bytes']: c.rollback(); return self.error2('incomplete-upload',409)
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
      try:
       dst=reclaim_upload_destination(part,requested,artifact_bytes,artifact_sha256,bound.st_dev,bound.st_ino,retained)
      except FileExistsError:
       release_upload_claim(ident,x['id'],generation,lease,fence)
       return self.error2('upload-destination-contended',409)
      cooperative_permissions(dst)
      published_path=rel(dst,root)
      c=db()
      try:
       c.execute('BEGIN IMMEDIATE'); completed_at=int(time.time())
       if not c.execute("UPDATE upload_sessions SET state='complete',finalizing=0,final_path=?,updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>? AND artifact_bytes=? AND artifact_sha256=?",(published_path,completed_at,ident,x['id'],generation,lease,fence,completed_at,artifact_bytes,artifact_sha256)).rowcount:c.rollback(); raise OSError('upload-state-conflict')
       if not c.execute("UPDATE upload_publications SET state='committed',target_path=?,updated=? WHERE upload_id=? AND state='prepared' AND source_device=? AND source_inode=?",(published_path,completed_at,ident,bound.st_dev,bound.st_ino)).rowcount:c.rollback(); raise OSError('upload-state-conflict')
       if row['scope']=='shared':
        register_shared_owner_tx(c,x['id'],published_path,completed_at)
        if is_guest(x):
         c.execute('INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,verifier=excluded.verifier,created=excluded.created',(published_path,x['id'],row['guest_file_verifier'],completed_at))
       enqueue_media_index_tx(c,ident,x['id'],row['scope'],published_path,completed_at)
       c.execute('DELETE FROM quota_reservations WHERE id=? AND user_id=?',(row['reservation_id'],row['quota_owner_id'] or row['owner_id'])); c.commit()
       invalidate_stored_bytes()
      finally:c.close()
     finally:close_retained_upload(retained)
     remove_parallel_upload_state(root,ident)
     if row['scope']=='shared':
      chosen=row['retain_seconds'] if 'retain_seconds' in row.keys() else 0
      try: register_shared_expiry(x['id'],published_path,chosen or SHARED_TTL_DEFAULT)
      except ValueError: pass
     return self.json({'v':1,'id':ident,'state':'complete','path':published_path},201,v2=True)
    allowed={'v','scope','path','name','total_bytes'}
    if not allowed.issubset(set(d)) or not set(d).issubset(allowed|{'idempotency_key','retain_seconds','guest_file_password','part_size'}) or d.get('v')!=1:
     return self.error2('invalid-resumable-dto',400)
    total=d['total_bytes'];part_size=d.get('part_size',0)
    if isinstance(part_size,bool) or not isinstance(part_size,int) or (part_size and not UPLOAD_PART_MIN<=part_size<=UPLOAD_PART_MAX):return self.error2('invalid-upload-part-size',400)
    retain=0
    guest_verifier=''
    if is_guest(x):
     if scope!='shared': return self.error2('guest-scope-forbidden',403)
     try: guest_verifier=guest_file_verifier(d.get('guest_file_password',''))
     except ValueError: return self.error2('invalid-guest-file-password',400)
    elif 'guest_file_password' in d:
     return self.error2('invalid-resumable-dto',400)
    if scope=='shared' and d.get('retain_seconds') is not None:
     try: retain=clamp_shared_ttl(d.get('retain_seconds'))
     except ValueError as error: return self.error2(str(error),400,details={'ttl_max':SHARED_TTL_MAX})
    try: ident,expires=resumable_create(x,scope,root,path,d['name'],total,d.get('idempotency_key',''),retain,guest_verifier,part_size)
    except sqlite3.IntegrityError: return self.error2('upload-destination-busy',409)
    except ValueError as error:
     code=str(error)
     if code=='upload-destination-busy': return self.error2(code,409)
     if code=='idempotency-conflict': return self.error2(code,409)
     return self.error2('invalid-resumable-dto',400,code)
    return self.json({'v':1,'id':ident,'expires':expires,'upload_url':'/api/v2/uploads/resumable/'+ident},201,v2=True)
   if u.path.startswith('/api/v2/files/'):
    x=self.user(True,True,True)
    if not x:return
    action=u.path.rsplit('/',1)[-1]; scope=str(d.get('scope','home')); root,src,owner=mutation_boundary(x,scope,d.get('path',''),allow_root=action=='mkdir')
    if is_guest(x):
     if action in ('mkdir','copy') or (action in ('rename','move') and src.is_dir()): return self.error2('guest-folder-forbidden',403)
     if action in ('rename','move'): require_guest_file_password(x,scope,rel(src,root),self.headers.get('X-SHNAS-Guest-File-Password',''),self.remote_ip())
    elif action!='mkdir':
     require_shared_owner(x,scope,rel(src,root),src.is_dir())
    if action=='mkdir':
     dst=src/valid_name(d.get('name',''))
     if dst==root: raise ValueError('scope-root-mutation-forbidden')
     dst.mkdir(mode=0o770)
     if scope=='shared':register_shared_owner(x['id'],rel(dst,root))
     audit2(x['id'],'file.mkdir',rel(dst,root)); return self.json({},201,v2=True)
    if action=='rename':
     dst=src.with_name(valid_name(d.get('name',''))); old_path=rel(src,root); new_path=rel(dst,root)
     journal=prepare_mutation(x,scope,'rename',old_path,new_path,root)
     try:rename_noreplace(src,dst)
     except FileExistsError:
      discard_mutation(journal); return self.error2('destination-exists',409)
     finalize_mutation(journal)
     return self.json({},v2=True)
    if action=='move':
     _,dst_parent,_=mutation_boundary(x,scope,d.get('destination',''),allow_root=True)
     if src.is_dir() and (dst_parent==src or src in dst_parent.parents): return self.error2('invalid-destination',409)
     dst=dst_parent/src.name; old_path=rel(src,root); new_path=rel(dst,root)
     journal=prepare_mutation(x,scope,'move',old_path,new_path,root)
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
     if scope=='shared':
      try:register_shared_copy_owners(x['id'],rel(src,root),rel(dst,root))
      except Exception:
       if dst.is_dir():shutil.rmtree(dst,ignore_errors=True)
       else:dst.unlink(missing_ok=True)
       raise
     return self.json({},201,v2=True)
    if action=='delete':
     if scope=='shared': return self.json(delete_shared_permanently(x,root,src),v2=True)
     return self.json({'trash_id':move_to_trash(x,scope,root,src)},v2=True)
    return self.error2('not-found',404)
   x=self.user(True,files=True)
   if not x:return
   root=self.v1root()
   if u.path=='/api/mkdir':
    p=scoped_path(root,d.get('path',''))/valid_name(d.get('name','')); p.mkdir(mode=0o770)
    register_shared_owner(x['id'],rel(p,root)); return self.json({},201)
   if u.path=='/api/rename':
    src=scoped_path(root,d['path'])
    if src==root.resolve():raise ValueError('scope-root-mutation-forbidden')
    require_shared_owner(x,'shared',rel(src,root),src.is_dir())
    dst=src.with_name(valid_name(d['name'])); journal=prepare_mutation(x,'shared','rename',rel(src,root),rel(dst,root),root)
    try:rename_noreplace(src,dst)
    except FileExistsError:
     discard_mutation(journal); return self.json({'error':'destination-exists'},409)
    finalize_mutation(journal); return self.json({})
   if u.path=='/api/delete':
    src=scoped_path(root,d['path'])
    if src==root.resolve():raise ValueError('scope-root-mutation-forbidden')
    require_shared_owner(x,'shared',rel(src,root),src.is_dir())
    return self.json(delete_shared_permanently(x,root,src))
   return self.json({'error':'찾을 수 없습니다'},404)
  except OverflowError as error:
   code=str(error) or 'quota-exceeded'
   if code not in ('quota-exceeded','appliance-quota-exceeded','folder-quota-exceeded'): code='quota-exceeded'
   return self.error2(code,507) if u.path.startswith('/api/v2/') else self.json({'error':'용량 제한 초과'},413)
  except PermissionError as e:
   code=str(e) or 'forbidden'
   return self.error2(code,403) if u.path.startswith('/api/v2/') else self.json({'error':code},403)
  except (ValueError,KeyError,FileExistsError,FileNotFoundError,OSError) as e:self.json({'error':str(e) or '작업을 완료할 수 없습니다'},400)
 def do_PATCH(self):
  if self.proxy_webdav(): return
  u=urllib.parse.urlsplit(self.path)
  try:
   vault_metadata_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})/metadata',u.path)
   if vault_metadata_match:
    x=self.user(True,True,True)
    if not x:return
    if is_guest(x):return self.error2('forbidden',403)
    d=self.body()
    if set(d)!={'v','name_nonce','name_ciphertext'} or d.get('v')!=1:
     return self.error2('invalid-vault-item-metadata',400)
    try:
     name_nonce=vault_unb64(d.get('name_nonce'),12,12)
     name_ciphertext=vault_unb64(d.get('name_ciphertext'),16,VAULT_MAX_METADATA)
    except ValueError as error:
     return self.error2(str(error),400)
    ident=vault_metadata_match.group(1);now=int(time.time());c=db()
    try:
     c.execute('BEGIN IMMEDIATE')
     row=c.execute("SELECT id FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",(ident,x['id'])).fetchone()
     if not row:
      c.rollback();return self.error2('vault-item-not-found',404)
     changed=c.execute('UPDATE encrypted_vault_items SET name_nonce=?,name_ciphertext=?,updated=? WHERE id=? AND user_id=? AND state=\'complete\'',(name_nonce,name_ciphertext,now,ident,x['id'])).rowcount
     if not changed:
      c.rollback();return self.error2('vault-item-not-found',404)
     # The server deliberately records only that an opaque metadata blob changed.
     # The filename, tags and favourite flag remain inside the browser ciphertext.
     audit_tx(c,x['id'],'security.vault.item.metadata',ident,{'bytes':len(name_ciphertext)})
     c.commit()
    finally:c.close()
    return self.json({'v':1,'id':ident,'updated':now},v2=True)
   if not u.path.startswith('/api/v2/files/'): return self.error2('not-found',404)
   x=self.user(True,True,True)
   if not x:return
   d=self.body(); scope=str(d.get('scope','home')); root=principal_root(x,scope); path=rel(scoped_path(root,urllib.parse.unquote(u.path[len('/api/v2/files/'):]).lstrip('/')),root)
   tags=d.get('tags',[])
   if not isinstance(tags,list) or len(tags)>20 or any(not isinstance(tag,str) or len(tag)>64 for tag in tags): return self.error2('invalid-tags',400)
   favorite=1 if d.get('favorite',False) else 0
   if not scoped_path(root,path).is_file() or scoped_path(root,path).is_symlink(): return self.error2('file-not-found',404)
   c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,?,?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET tags=excluded.tags,favorite=excluded.favorite,accessed=excluded.accessed',(x['id'],scope,path,json.dumps(tags),favorite,int(time.time()))); audit_tx(c,x['id'],'file.metadata',path); c.commit(); c.close(); return self.json({'path':path,'tags':tags,'favorite':bool(favorite)},v2=True)
  except PermissionError as e:return self.error2('forbidden',403,str(e))
  except ValueError as e:return self.error2('invalid-path',400,str(e))
 def do_PUT(self):
  if self.proxy_webdav(): return
  u=urllib.parse.urlsplit(self.path); q=urllib.parse.parse_qs(u.query)
  if u.path.startswith('/r/'):
   capability=u.path[3:]; r,error=authorize_share(capability,self.headers.get('X-Share-Password',''),False,self.remote_ip())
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
    dst=publish_upload(tmp,target); tmp=None; cooperative_permissions(dst)
    if r['scope']=='shared':register_shared_owner(owner['id'],rel(dst,root))
    return self.json({'uploaded':True},201)
   finally:
    if tmp: tmp.unlink(missing_ok=True)
    release_quota(reservation)
  x=self.user(True,v2=u.path.startswith('/api/v2/'),files=True)
  if not x:return
  if u.path.startswith('/api/v2/vault/') and is_guest(x):return self.error2('forbidden',403)
  vault_thumbnail_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})/thumbnail',u.path)
  if vault_thumbnail_match:
   ident=vault_thumbnail_match.group(1); c=db()
   try: row=c.execute("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",(ident,x['id'])).fetchone()
   finally: c.close()
   if not row:return self.error2('vault-item-not-found',404)
   try: payload=self.binary_body(VAULT_THUMBNAIL_MAX)
   except ValueError:return self.error2('invalid-vault-thumbnail',400)
   try:
    store_vault_thumbnail(x,row,payload)
   except FileNotFoundError:return self.error2('vault-item-not-found',404)
   except OverflowError as error:return self.error2(str(error) or 'quota-exceeded',507)
   except ValueError:return self.error2('invalid-vault-thumbnail',400)
   except OSError:return self.error2('vault-thumbnail-store-failed',500)
   return self.json({'v':1,'id':ident,'thumbnail':True,'size':len(payload)},v2=True)
  vault_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})',u.path)
  if vault_match:
   ident=vault_match.group(1); part_values=q.get('part',[])
   if len(part_values)!=1 or not re.fullmatch(r'\d{1,9}',part_values[0]):return self.error2('invalid-vault-part',400)
   index=int(part_values[0]); c=db()
   try: row=c.execute("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?",(ident,x['id'])).fetchone()
   finally:c.close()
   if not row:return self.error2('vault-item-not-found',404)
   if row['state']!='uploading':return self.error2('vault-item-not-uploading',409)
   try:
    vault_id=row['vault_id'] or row['user_id']; expected=vault_part_size(row,index); expected_total=vault_expected_ciphertext(int(row['plaintext_size']),int(row['chunk_size']),int(row['chunk_count'])); parts=vault_parts_root(x['id'],vault_id,ident,create=True)
    legacy=vault_part_path(x['id'],vault_id,ident,index,create=True); marker=vault_part_marker_path(x['id'],vault_id,ident,index,create=True); staging=vault_staging_path(x['id'],vault_id,ident,create=True)
   except (OSError,ValueError) as error:return self.error2(str(error) or 'vault-storage-invalid',500)
   try:n=int(self.headers.get('Content-Length','-1'))
   except ValueError:n=-1
   if n!=expected:return self.error2('invalid-vault-part-size',400,details={'expected':expected})
   supplied=self.headers.get('X-SHNAS-Vault-Part-SHA256','').strip().lower()
   if supplied and not re.fullmatch(r'[0-9a-f]{64}',supplied):return self.error2('invalid-vault-part-hash',400)
   if marker.exists():
    if marker.is_symlink() or not marker.is_file():return self.error2('vault-part-conflict',409)
    try: stored=marker.read_text().strip().lower()
    except OSError:return self.error2('vault-storage-invalid',500)
    if not re.fullmatch(r'[0-9a-f]{64}',stored) or (supplied and not hmac.compare_digest(stored,supplied)):return self.error2('vault-part-conflict',409)
    return self.json({'v':1,'id':ident,'part':index,'size':expected,'already_present':True},v2=True)
   if legacy.exists():
    if legacy.is_symlink() or not legacy.is_file() or legacy.stat().st_size!=expected:return self.error2('vault-part-conflict',409)
    if supplied and vault_file_sha256(legacy)!=supplied:return self.error2('vault-part-conflict',409)
    return self.json({'v':1,'id':ident,'part':index,'size':expected,'already_present':True},v2=True)
   try:staging=vault_ensure_staging(x['id'],vault_id,ident,expected_total)
   except (OSError,ValueError):return self.error2('vault-storage-invalid',500)
   lock_path=parts/('.'+str(index)+'.lock');lock_fd=os.open(lock_path,os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW,0o600)
   try:
    try:fcntl.flock(lock_fd,fcntl.LOCK_EX|fcntl.LOCK_NB)
    except BlockingIOError:return self.error2('vault-part-busy',409)
    marker_tmp=parts/('.'+str(index)+'-'+secrets.token_urlsafe(8)+'.ok.tmp');digest=hashlib.sha256();left=n;fd=None;marker_fd=None
    try:
     fd=os.open(staging,os.O_RDWR|os.O_NOFOLLOW)
     offset=vault_part_offset(row,index);written_total=0
     while left:
      try:
       block=self.rfile.read(min(left,1024*1024))
      except (BrokenPipeError,ConnectionAbortedError,ConnectionResetError,TimeoutError):
       # A client or tunnel can disappear while the request body is still in
       # flight.  The part has no marker yet, so it is safe to overwrite its
       # staging range on the next retry.  Do not turn this transport event
       # into a misleading 400 response or leave a traceback in the worker.
       self.close_connection=True;return
      if not block:
       self.close_connection=True;return
      written=os.pwrite(fd,block,offset+written_total)
      if written!=len(block):raise OSError('vault-upload-short-write')
      digest.update(block);written_total+=written;left-=written
     os.fsync(fd);hexdigest=digest.hexdigest()
     if supplied and not hmac.compare_digest(hexdigest,supplied):return self.error2('vault-part-hash-mismatch',409)
     marker_fd=os.open(marker_tmp,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600);os.write(marker_fd,hexdigest.encode('ascii'));os.fsync(marker_fd);os.close(marker_fd);marker_fd=None
     os.replace(marker_tmp,marker)
     c=db();now=int(time.time())
     try:c.execute("UPDATE encrypted_vault_items SET updated=?,expires=? WHERE id=? AND user_id=? AND state='uploading'",(now,now+86400,ident,x['id']));c.commit()
     finally:c.close()
     try:return self.json({'v':1,'id':ident,'part':index,'size':expected},v2=True)
     except (BrokenPipeError,ConnectionAbortedError,ConnectionResetError,TimeoutError):
      # The response itself can also race with a cancelled tunnel stream.
      self.close_connection=True;return
    finally:
     if fd is not None:os.close(fd)
     if marker_fd is not None:os.close(marker_fd)
     marker_tmp.unlink(missing_ok=True)
   finally:
    fcntl.flock(lock_fd,fcntl.LOCK_UN);os.close(lock_fd)
  tmp=None; reservation=None
  try:
   if u.path.startswith('/api/v2/uploads/resumable/'):
    require_feature('resumable_upload')
    ident=u.path.rsplit('/',1)[-1]
    if not re.fullmatch(r'[A-Za-z0-9_-]{20,128}',ident): return self.error2('upload-session-not-found',404)
    n=int(self.headers.get('Content-Length','0')); match=re.fullmatch(r'bytes (\d+)-(\d+)/(\d+)',self.headers.get('Content-Range',''))
    if not match or n<0 or n>MAX_UPLOAD:return self.error2('invalid-content-range',400)
    start,end,total=map(int,match.groups());now=int(time.time());part_values=q.get('part',[])
    if part_values:
     if len(part_values)!=1 or not re.fullmatch(r'\d{1,9}',part_values[0]):return self.error2('invalid-upload-part',400)
     index=int(part_values[0]);c=db()
     try:row=c.execute("SELECT * FROM upload_sessions WHERE id=? AND owner_id=?",(ident,x['id'])).fetchone()
     finally:c.close()
     if not row or not row['approved'] or row['state'] not in ('created','uploading') or row['expires']<=now:return self.error2('upload-session-not-ready',409)
     if int(row['part_size'] or 0)<=0:return self.error2('parallel-upload-disabled',409)
     try:expected_start,expected_size=upload_parallel_expected(row,index)
     except ValueError:return self.error2('invalid-upload-part',400)
     if total!=row['total_bytes'] or start!=expected_start or end!=start+expected_size-1 or n!=expected_size:return self.error2('invalid-content-range',409)
     root=principal_root(x,row['scope'])
     try:target=ensure_parallel_upload_file(root,row);parts=upload_parallel_root(root,ident,create=True);marker=upload_parallel_marker(root,ident,index,create=True)
     except (OSError,ValueError):return self.error2('invalid-upload-part',500)
     lock_path=parts/(str(index)+'.lock');lock_fd=os.open(lock_path,os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW,0o600)
     try:
      try:fcntl.flock(lock_fd,fcntl.LOCK_EX|fcntl.LOCK_NB)
      except BlockingIOError:return self.error2('upload-part-busy',409)
      if marker.exists():
       try:stored=int(marker.read_text().strip())
       except (OSError,ValueError):return self.error2('invalid-upload-part',500)
       if stored!=expected_size:return self.error2('invalid-upload-part',500)
       left=n
       while left:
        block=self.rfile.read(min(left,1024*1024))
        if not block:raise OSError('upload-disconnected')
        left-=len(block)
       return self.json({'v':1,'id':ident,'part':index,'size':expected_size,'already_present':True},v2=True)
      fd=os.open(target,os.O_RDWR|os.O_NOFOLLOW);left=n;written_total=0
      try:
       while left:
        block=self.rfile.read(min(left,1024*1024))
        if not block:raise OSError('upload-disconnected')
        written=os.pwrite(fd,block,start+written_total)
        if written!=len(block):raise OSError('upload-short-write')
        written_total+=written;left-=written
       os.fsync(fd)
      finally:os.close(fd)
      marker_tmp=parts/('.'+str(index)+'-'+secrets.token_urlsafe(8)+'.ok.tmp')
      try:
       marker_tmp.write_text(str(expected_size));marker_fd=os.open(marker_tmp,os.O_RDONLY|os.O_NOFOLLOW);os.fsync(marker_fd);os.close(marker_fd);os.replace(marker_tmp,marker)
      finally:marker_tmp.unlink(missing_ok=True)
      c=db()
      try:
       c.execute('BEGIN IMMEDIATE');fresh=c.execute("SELECT state,expires FROM upload_sessions WHERE id=? AND owner_id=?",(ident,x['id'])).fetchone()
       if not fresh or fresh['state'] not in ('created','uploading') or fresh['expires']<=int(time.time()):c.rollback();return self.error2('upload-session-not-ready',409)
       renewed=max(int(row['expires']),int(time.time())+min(SESSION_TTL,86400))
       c.execute("UPDATE upload_sessions SET received_bytes=MIN(total_bytes,received_bytes+?),state='uploading',updated=?,expires=? WHERE id=? AND owner_id=?",(expected_size,int(time.time()),renewed,ident,x['id']));c.execute('UPDATE quota_reservations SET expires=? WHERE id=?',(renewed,row['reservation_id']));c.commit()
      finally:c.close()
      return self.json({'v':1,'id':ident,'part':index,'size':expected_size},v2=True)
     finally:
      fcntl.flock(lock_fd,fcntl.LOCK_UN);os.close(lock_fd)
    lease=secrets.token_urlsafe(24)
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
    # Any failure below must free the lease, otherwise retries answer 409 for its whole TTL.
    settled=False
    try:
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
      c.commit(); settled=True
     finally: c.close()
     return self.json({'v':1,'id':ident,'received_bytes':end+1,'total_bytes':total,'state':'uploading','expires':row['expires']},v2=True)
    finally:
     if not settled: release_chunk_lease(ident,lease,fence)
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
   dst=publish_upload(tmp,requested); cooperative_permissions(dst); tmp=None
   if (u.path=='/api/upload') or scope=='shared':register_shared_owner(x['id'],rel(dst,root))
   return self.json(item(dst,root),201,v2=u.path.startswith('/api/v2'))
  except OverflowError:return self.error2('quota-exceeded',507,details={'quota_bytes':x['quota_bytes']})
  except PermissionError as e:self.json({'error':str(e) or '권한이 없습니다'},403)
  except (ValueError,OSError) as e:self.json({'error':str(e)},400)
  finally:
   if tmp: tmp.unlink(missing_ok=True)
   release_quota(reservation)
 def do_DELETE(self):
  if self.proxy_webdav(): return
  u=urllib.parse.urlsplit(self.path)
  x=self.user(True,v2=u.path.startswith('/api/v2/'),files=not u.path.startswith('/api/v2/admin/'))
  if not x:return
  vault_folder_delete_match=re.fullmatch(r'/api/v2/vault/([0-9a-f-]{20,64})',u.path)
  if vault_folder_delete_match:
   if is_guest(x):return self.error2('forbidden',403)
   try:return self.json({'v':1,**delete_vault_folder(x['id'],vault_folder_delete_match.group(1))},v2=True)
   except FileNotFoundError:return self.error2('vault-not-found',404)
   except ValueError as error:return self.error2(str(error),400)
  vault_delete_match=re.fullmatch(r'/api/v2/vault/items/([A-Za-z0-9_-]{20,128})',u.path)
  if vault_delete_match:
   ident=vault_delete_match.group(1); c=db()
   try:
    c.execute('BEGIN IMMEDIATE'); row=c.execute('SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?',(ident,x['id'])).fetchone()
    if not row:c.rollback();return self.error2('vault-item-not-found',404)
    c.execute('DELETE FROM encrypted_vault_items WHERE id=? AND user_id=?',(ident,x['id']))
    if row['reservation_id']:c.execute('DELETE FROM quota_reservations WHERE id=?',(row['reservation_id'],))
    audit_tx(c,x['id'],'security.vault.item.deleted',ident);c.commit()
   finally:c.close()
   remove_vault_files(x['id'],row['vault_id'] or row['user_id'],row);invalidate_stored_bytes()
   return self.json({'v':1,'deleted':True,'id':ident},v2=True)
  if re.fullmatch(r'/api/v2/snapshots/schedule/[0-9a-f-]{36}',u.path):
   try: return self.json({'v':1,**delete_snapshot_schedule(x,u.path.rsplit('/',1)[-1])},v2=True)
   except FileNotFoundError: return self.error2('snapshot-schedule-not-found',404)
  if re.fullmatch(r'/api/v2/snapshots/[0-9a-f-]{36}',u.path):
   try: delete_snapshot(x,u.path.rsplit('/',1)[-1])
   except FileNotFoundError: return self.error2('snapshot-not-found',404)
   return self.json({'v':1,'deleted':True},v2=True)
  if re.fullmatch(r'/api/v2/admin/users/[^/]+/purge',u.path):
   if x['role']!='admin':return self.error2('forbidden',403)
   try: return self.json({'v':1,**purge_user(x,u.path.split('/')[-2])},v2=True)
   except FileNotFoundError: return self.error2('user-not-found',404)
   except ValueError as error: return self.error2(str(error),409)
  if re.fullmatch(r'/api/v2/admin/backups/[0-9a-f-]{36}',u.path):
   if x['role']!='admin':return self.error2('forbidden',403)
   try: delete_backup_schedule(x,u.path.rsplit('/',1)[-1])
   except FileNotFoundError: return self.error2('backup-schedule-not-found',404)
   return self.json({'v':1,'deleted':True},v2=True)
  if re.fullmatch(r'/api/v2/groups/[0-9a-f-]{36}',u.path):
   try: delete_group(x,u.path.rsplit('/',1)[-1])
   except PermissionError: return self.error2('forbidden',403)
   except FileNotFoundError: return self.error2('group-not-found',404)
   return self.json({'v':1,'deleted':True},v2=True)
  if re.fullmatch(r'/api/v2/folders/[0-9a-f-]{36}',u.path):
   force=urllib.parse.parse_qs(u.query).get('force',['0'])[0] in ('1','true','yes')
   try: return self.json({'v':1,**delete_team_folder(x,u.path.rsplit('/',1)[-1],force)},v2=True)
   except PermissionError: return self.error2('forbidden',403)
   except FileNotFoundError: return self.error2('folder-not-found',404)
   except FileExistsError: return self.error2('folder-not-empty',409)
  if re.fullmatch(r'/api/v2/admin/groups/[0-9a-f-]{36}',u.path):
   if x['role']!='admin':return self.error2('forbidden',403)
   try: delete_group(x,u.path.rsplit('/',1)[-1])
   except FileNotFoundError: return self.error2('group-not-found',404)
   return self.json({'v':1,'deleted':True},v2=True)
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
    q=urllib.parse.parse_qs(u.query); scope=q.get('scope',['home'])[0]; root,p,_=mutation_boundary(x,scope,q.get('path',[''])[0])
    if is_guest(x):
     if p.is_dir(): return self.error2('guest-folder-forbidden',403)
     require_guest_file_password(x,scope,rel(p,root),self.headers.get('X-SHNAS-Guest-File-Password',''),self.remote_ip())
    else: require_shared_owner(x,scope,rel(p,root),p.is_dir())
    return self.json(delete_shared_permanently(x,root,p) if scope=='shared' else {'trash_id':move_to_trash(x,scope,root,p)},v2=True)
   except PermissionError as e:
    code=str(e)
    if code in ('guest-file-password-invalid','guest-file-password-throttled','guest-scope-forbidden'):
     return self.error2(code,403)
    return self.error2('forbidden',403,code)
   except (ValueError,OSError) as e:return self.error2('invalid-path',400,str(e))
  if u.path.startswith('/api/v2/shares/') or u.path.startswith('/api/shares/'):
   v2=u.path.startswith('/api/v2/'); ident=u.path.rsplit('/',1)[-1]; scope=urllib.parse.parse_qs(u.query).get('scope',['home' if v2 else 'shared'])[0]
   if not v2: scope='shared'
   try:
    owned_row('shares',ident,x,scope); c=db(); c.execute('BEGIN IMMEDIATE'); c.execute('UPDATE shares SET revoked=1 WHERE id=?',(ident,)); audit_tx(c,x['id'],'share.revoked',ident); c.commit(); c.close(); return self.json({'revoked':True},v2=v2)
   except FileNotFoundError:return self.error2('not-found',404) if v2 else self.json({'error':'not-found'},404)
  if re.fullmatch(r'/api/v2/uploads/resumable/[A-Za-z0-9_-]{20,128}',u.path):
   ident=u.path.rsplit('/',1)[-1]; now=int(time.time()); c=db()
   try:
    c.execute('BEGIN IMMEDIATE')
    row=c.execute("SELECT id,reservation_id,quota_owner_id,owner_id,scope,finalizing FROM upload_sessions WHERE id=? AND owner_id=? AND state IN ('created','uploading')",(ident,x['id'])).fetchone()
    if not row: c.rollback(); return self.error2('upload-session-not-found',404)
    # A session mid-publish owns its destination; let the finalizer settle it.
    if row['finalizing']: c.rollback(); return self.error2('upload-lease-conflict',409)
    c.execute("UPDATE upload_sessions SET state='revoked',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=?",(now,ident))
    c.execute('DELETE FROM quota_reservations WHERE id=? AND user_id=?',(row['reservation_id'],row['quota_owner_id'] or row['owner_id']))
    c.commit()
   finally: c.close()
   try:
    cancel_root=principal_root(x,row['scope']);part=internal_dir(cancel_root,'.uploads')/(ident+'.part')
    part.unlink(missing_ok=True);remove_parallel_upload_state(cancel_root,ident)
   except (OSError,ValueError,PermissionError): pass
   return self.json({'v':1,'cancelled':True},v2=True)
  if u.path=='/api/v2/trash':
   scope=urllib.parse.parse_qs(u.query).get('scope',['home'])[0]
   root=principal_root(x,scope); c=db()
   try: rows=c.execute('SELECT * FROM trash WHERE owner_id=? AND scope=? ORDER BY created',(x['id'],scope)).fetchall()
   finally: c.close()
   purged=0; failed=[]
   for row in rows:
    try: purge_from_trash(x,scope,root,row); purged+=1
    except FileNotFoundError: purged+=1
    except (OSError,ValueError) as error: failed.append(str(error))
   return self.json({'v':1,'purged':purged,'failed':len(failed)},v2=True)
  if u.path.startswith('/api/v2/trash/') or u.path.startswith('/api/trash/'):
   v2=u.path.startswith('/api/v2/'); ident=u.path.rsplit('/',1)[-1]; scope=urllib.parse.parse_qs(u.query).get('scope',['home' if v2 else 'shared'])[0]
   if not v2: scope='shared'
   try:
    row=owned_row('trash',ident,x,scope); purge_from_trash(x,scope,principal_root(x,scope),row); return self.json({'purged':True},v2=v2)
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
  purge_expired_shared()
  sweep_encrypted_vaults()
  time.sleep(30)
def shared_expiry_sweeper(interval=60):
 """Delete lapsed shared uploads and enforce retention on a timer."""
 cycle=0
 while True:
  time.sleep(interval)
  try: purge_expired_shared()
  except Exception: pass
  try: sweep_encrypted_vaults()
  except Exception: pass
  try: run_due_snapshot_schedules()
  except Exception: pass
  cycle+=1
  # Retention is far less urgent than an expiry, so it runs hourly.
  if cycle%60: continue
  for sweep in (sweep_trash,sweep_versions):
   try: sweep()
   except Exception: pass
def main():
 if os.environ.get('NAS_WORKER_MODE')=='1': return worker_main()
 initialize()
 threading.Thread(target=shared_expiry_sweeper,daemon=True,name='shared-expiry').start()
 ThreadingHTTPServer((HOST,PORT),Handler).serve_forever()
if __name__=='__main__':main()
