package cloud.shnas.android;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteOpenHelper;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

public final class UploadDb extends SQLiteOpenHelper {
    private static final String DB_NAME = "uploads.db";
    private static final int DB_VERSION = 5;

    public static final class Job {
        public String id, uri, name, mime, kind, scope, path, vaultId, vaultKey, remoteId, remoteUrl, state, error, sourceKey, sourceSha256;
        public long size, modified, partSize, doneBytes, liveBytes, speedBps, speedUpdated, created, updated, retainSeconds, capturedAt;
        public int attempts;
        public boolean autoUpload;
        public long effectiveDoneBytes() { return Math.min(Math.max(0, size), Math.max(0, doneBytes) + Math.max(0, liveBytes)); }
        public long remaining() { return Math.max(0, size - effectiveDoneBytes()); }
        public int percent() { return size <= 0 ? 100 : (int) Math.min(100, effectiveDoneBytes() * 100 / size); }
    }

    public UploadDb(Context context) { super(context.getApplicationContext(), DB_NAME, null, DB_VERSION); }

    @Override public void onCreate(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE uploads(" +
                "id TEXT PRIMARY KEY," +
                "uri TEXT NOT NULL," +
                "name TEXT NOT NULL," +
                "mime TEXT NOT NULL DEFAULT ''," +
                "kind TEXT NOT NULL," +
                "scope TEXT NOT NULL DEFAULT 'home'," +
                "path TEXT NOT NULL DEFAULT ''," +
                "vault_id TEXT NOT NULL DEFAULT ''," +
                "vault_key TEXT NOT NULL DEFAULT ''," +
                "size INTEGER NOT NULL," +
                "modified INTEGER NOT NULL DEFAULT 0," +
                "remote_id TEXT NOT NULL DEFAULT ''," +
                "remote_url TEXT NOT NULL DEFAULT ''," +
                "part_size INTEGER NOT NULL DEFAULT 0," +
                "done_bytes INTEGER NOT NULL DEFAULT 0," +
                "live_bytes INTEGER NOT NULL DEFAULT 0," +
                "speed_bps INTEGER NOT NULL DEFAULT 0," +
                "speed_updated INTEGER NOT NULL DEFAULT 0," +
                "state TEXT NOT NULL," +
                "error TEXT NOT NULL DEFAULT ''," +
                "attempts INTEGER NOT NULL DEFAULT 0," +
                "retain_seconds INTEGER NOT NULL DEFAULT 0," +
                "auto_upload INTEGER NOT NULL DEFAULT 0 CHECK(auto_upload IN (0,1))," +
                "source_key TEXT NOT NULL DEFAULT ''," +
                "source_sha256 TEXT NOT NULL DEFAULT ''," +
                "captured_at INTEGER NOT NULL DEFAULT 0," +
                "created INTEGER NOT NULL," +
                "updated INTEGER NOT NULL)");
        db.execSQL("CREATE INDEX uploads_state_idx ON uploads(state,created)");
        db.execSQL("CREATE INDEX uploads_kind_state_idx ON uploads(kind,state,created)");
        db.execSQL("CREATE UNIQUE INDEX uploads_auto_source_idx ON uploads(source_key) WHERE auto_upload=1 AND source_key<>''");
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        if (oldVersion < 2) db.execSQL("ALTER TABLE uploads ADD COLUMN retain_seconds INTEGER NOT NULL DEFAULT 0");
        if (oldVersion < 3) {
            db.execSQL("ALTER TABLE uploads ADD COLUMN speed_bps INTEGER NOT NULL DEFAULT 0");
            db.execSQL("ALTER TABLE uploads ADD COLUMN speed_updated INTEGER NOT NULL DEFAULT 0");
        }
        if (oldVersion < 4) db.execSQL("ALTER TABLE uploads ADD COLUMN live_bytes INTEGER NOT NULL DEFAULT 0");
        if (oldVersion < 5) {
            db.execSQL("ALTER TABLE uploads ADD COLUMN auto_upload INTEGER NOT NULL DEFAULT 0");
            db.execSQL("ALTER TABLE uploads ADD COLUMN source_key TEXT NOT NULL DEFAULT ''");
            db.execSQL("ALTER TABLE uploads ADD COLUMN source_sha256 TEXT NOT NULL DEFAULT ''");
            db.execSQL("ALTER TABLE uploads ADD COLUMN captured_at INTEGER NOT NULL DEFAULT 0");
            db.execSQL("CREATE UNIQUE INDEX uploads_auto_source_idx ON uploads(source_key) WHERE auto_upload=1 AND source_key<>''");
        }
    }

    public synchronized String insertNormal(String uri, String name, String mime, long size, long modified, String scope, String path) {
        return insertNormal(uri, name, mime, size, modified, scope, path, 0);
    }

    public synchronized String insertNormal(String uri, String name, String mime, long size, long modified, String scope, String path, long retainSeconds) {
        return insert(uri, name, mime, size, modified, "normal", scope, path, "", "", retainSeconds, false, "", "", 0);
    }

    public synchronized String insertVault(String uri, String name, String mime, long size, long modified, String vaultId, String sealedVaultKey) {
        return insert(uri, name, mime, size, modified, "vault", "vault", "", vaultId, sealedVaultKey, 0, false, "", "", 0);
    }

    public synchronized String insertAuto(String uri, String sourceKey, String name, String mime, long size, long modified,
                                          long capturedAt, String path, String sourceSha256) {
        if (sourceKey == null || sourceKey.isEmpty() || sourceSha256 == null || sourceSha256.length() != 64) return null;
        return insert(uri, name, mime, size, modified, "normal", "home", path, "", "", 0,
                true, sourceKey, sourceSha256.toLowerCase(java.util.Locale.ROOT), capturedAt);
    }

    private String insert(String uri, String name, String mime, long size, long modified, String kind, String scope, String path,
                          String vaultId, String vaultKey, long retainSeconds, boolean autoUpload, String sourceKey,
                          String sourceSha256, long capturedAt) {
        long now = System.currentTimeMillis();
        String id = UUID.randomUUID().toString();
        ContentValues v = new ContentValues();
        v.put("id", id); v.put("uri", uri); v.put("name", name); v.put("mime", mime == null ? "" : mime);
        v.put("kind", kind); v.put("scope", scope); v.put("path", path == null ? "" : path); v.put("vault_id", vaultId == null ? "" : vaultId);
        v.put("vault_key", vaultKey == null ? "" : vaultKey); v.put("size", Math.max(0, size)); v.put("modified", Math.max(0, modified));
        v.put("auto_upload", autoUpload ? 1 : 0); v.put("source_key", sourceKey == null ? "" : sourceKey);
        v.put("source_sha256", sourceSha256 == null ? "" : sourceSha256); v.put("captured_at", Math.max(0, capturedAt));
        v.put("state", "queued"); v.put("retain_seconds", Math.max(0, retainSeconds)); v.put("created", now); v.put("updated", now);
        long row = getWritableDatabase().insertWithOnConflict("uploads", null, v, SQLiteDatabase.CONFLICT_IGNORE);
        return row < 0 ? null : id;
    }

    public synchronized void recoverInterrupted() {
        ContentValues v = new ContentValues(); v.put("state", "queued"); v.put("error", ""); v.put("live_bytes", 0); v.put("speed_bps", 0); v.put("speed_updated", 0); v.put("updated", System.currentTimeMillis());
        getWritableDatabase().update("uploads", v, "state IN ('uploading','retrying','verifying')", null);
    }

    /**
     * Android may stop a UIDT job for a reason unrelated to the user's pause
     * or cancel action. Those rows must remain eligible for JobScheduler's
     * automatic retry instead of being left in the manually-paused state.
     */
    public synchronized void requeueSystemInterrupted() {
        ContentValues v = new ContentValues();
        v.put("state", "queued");
        v.put("error", "");
        v.put("live_bytes", 0);
        v.put("speed_bps", 0);
        v.put("speed_updated", 0);
        v.put("updated", System.currentTimeMillis());
        getWritableDatabase().update("uploads", v, "state IN ('uploading','retrying','verifying')", null);
    }

    public synchronized List<Job> pending() { return query("state IN ('queued','retrying')", null, "created ASC"); }
    public synchronized List<Job> pendingManual() { return query("auto_upload=0 AND state IN ('queued','retrying')", null, "created ASC"); }
    public synchronized List<Job> pendingAuto() { return query("auto_upload=1 AND state IN ('queued','retrying')", null, "created ASC"); }
    public synchronized void requeueAutoDeferred() {
        ContentValues v=new ContentValues();v.put("state","queued");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("updated",System.currentTimeMillis());
        getWritableDatabase().update("uploads",v,"auto_upload=1 AND state='offline'",null);
    }
    public synchronized boolean hasAutoSource(String sourceKey) {
        if (sourceKey == null || sourceKey.isEmpty()) return false;
        try (Cursor c=getReadableDatabase().rawQuery("SELECT 1 FROM uploads WHERE auto_upload=1 AND source_key=? LIMIT 1",new String[]{sourceKey})) { return c.moveToFirst(); }
    }
    public synchronized List<Job> failed() { return query("state IN ('failed','expired')", null, "created ASC"); }
    public synchronized List<Job> all() { return query(null, null, "created DESC"); }
    public synchronized List<Job> allOldestFirst() { return query(null, null, "created ASC, rowid ASC"); }
    public synchronized Job get(String id) { List<Job> rows = query("id=?", new String[]{id}, "created ASC"); return rows.isEmpty() ? null : rows.get(0); }

    private List<Job> query(String where, String[] args, String order) {
        ArrayList<Job> out = new ArrayList<>();
        try (Cursor c = getReadableDatabase().query("uploads", null, where, args, null, null, order)) {
            while (c.moveToNext()) out.add(read(c));
        }
        return out;
    }

    private static Job read(Cursor c) {
        Job j = new Job();
        j.id = s(c,"id"); j.uri=s(c,"uri"); j.name=s(c,"name"); j.mime=s(c,"mime"); j.kind=s(c,"kind"); j.scope=s(c,"scope"); j.path=s(c,"path");
        j.vaultId=s(c,"vault_id"); j.vaultKey=s(c,"vault_key"); j.remoteId=s(c,"remote_id"); j.remoteUrl=s(c,"remote_url"); j.state=s(c,"state"); j.error=s(c,"error");
        j.size=l(c,"size"); j.modified=l(c,"modified"); j.partSize=l(c,"part_size"); j.doneBytes=l(c,"done_bytes"); j.liveBytes=l(c,"live_bytes"); j.speedBps=l(c,"speed_bps"); j.speedUpdated=l(c,"speed_updated"); j.created=l(c,"created"); j.updated=l(c,"updated"); j.retainSeconds=l(c,"retain_seconds"); j.capturedAt=l(c,"captured_at"); j.attempts=i(c,"attempts");
        j.autoUpload=i(c,"auto_upload")!=0; j.sourceKey=s(c,"source_key"); j.sourceSha256=s(c,"source_sha256");
        return j;
    }
    private static String s(Cursor c,String n){return c.getString(c.getColumnIndexOrThrow(n));}
    private static long l(Cursor c,String n){return c.getLong(c.getColumnIndexOrThrow(n));}
    private static int i(Cursor c,String n){return c.getInt(c.getColumnIndexOrThrow(n));}

    private synchronized void update(String id, ContentValues v) { v.put("updated", System.currentTimeMillis()); getWritableDatabase().update("uploads", v, "id=?", new String[]{id}); }

    public void state(String id, String state, String error) { ContentValues v=new ContentValues();v.put("state",state);v.put("error",error==null?"":error);if(!"uploading".equals(state)){v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);}update(id,v); }
    public synchronized void retrying(String id, String error) {
        getWritableDatabase().execSQL("UPDATE uploads SET state='retrying',error=?,live_bytes=0,speed_bps=0,speed_updated=0,attempts=attempts+1,updated=? WHERE id=?", new Object[]{error==null?"":error,System.currentTimeMillis(),id});
    }

    public void setRemote(String id, String remoteId, String remoteUrl, long partSize) {
        ContentValues v=new ContentValues();v.put("remote_id",remoteId==null?"":remoteId);v.put("remote_url",remoteUrl==null?"":remoteUrl);v.put("part_size",partSize);update(id,v);
    }
    public void setRemoteId(String id, String remoteId) { ContentValues v=new ContentValues();v.put("remote_id",remoteId==null?"":remoteId);update(id,v); }
    public synchronized void progress(String id, long done, long partSize) {
        long now=System.currentTimeMillis(),safeDone=Math.max(0,done),speed=0;Job previous=get(id);
        if(previous!=null&&safeDone>previous.effectiveDoneBytes()&&previous.speedUpdated>0){long elapsed=now-previous.speedUpdated;if(elapsed>0)speed=(safeDone-previous.effectiveDoneBytes())*1000/elapsed;}
        ContentValues v=new ContentValues();v.put("done_bytes",safeDone);v.put("live_bytes",0);v.put("speed_bps",Math.max(0,speed));v.put("speed_updated",now);if(partSize>0)v.put("part_size",partSize);update(id,v);
    }
    public synchronized void liveProgress(String id, long confirmed, long live, long speed, long partSize) { ContentValues v=new ContentValues();v.put("done_bytes",Math.max(0,confirmed));v.put("live_bytes",Math.max(0,live));v.put("speed_bps",Math.max(0,speed));v.put("speed_updated",System.currentTimeMillis());if(partSize>0)v.put("part_size",partSize);update(id,v); }
    public void done(String id) { ContentValues v=new ContentValues();v.put("state","done");v.put("done_bytes",getSize(id));v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("error","");v.put("vault_key","");update(id,v); }
    public void failed(String id, String error) { ContentValues v=new ContentValues();v.put("state","failed");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("error",error==null?ShnasApp.text(R.string.upload_failed):error);update(id,v); }
    public void paused(String id) { ContentValues v=new ContentValues();v.put("state","paused");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("error","");update(id,v); }
    public void resume(String id) { ContentValues v=new ContentValues();v.put("state","queued");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("error","");update(id,v); }
    public synchronized void cancel(String id) { ContentValues v=new ContentValues();v.put("state","revoked");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("vault_key","");v.put("error",ShnasApp.text(R.string.upload_revoked));v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"id=? AND state!='done'",new String[]{id}); }
    public synchronized List<Job> cleanupPending() { return query("state='revoked'", null, "updated ASC, created ASC"); }
    public synchronized void pauseAllActive() { ContentValues v=new ContentValues();v.put("state","paused");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"state IN ('queued','uploading','retrying','verifying')",null); }
    public synchronized void cancelAllActive() { ContentValues v=new ContentValues();v.put("state","revoked");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("vault_key","");v.put("error",ShnasApp.text(R.string.upload_revoked));v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"state IN ('queued','uploading','retrying','verifying','paused','offline')",null); }
    public synchronized void resumeAllPaused() { ContentValues v=new ContentValues();v.put("state","queued");v.put("live_bytes",0);v.put("speed_bps",0);v.put("speed_updated",0);v.put("error","");v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"state IN ('paused','offline','failed')",null); }
    public synchronized void delete(String id) { getWritableDatabase().delete("uploads","id=?",new String[]{id}); }
    public synchronized void clearDone() { getWritableDatabase().delete("uploads","state='done'",null); }
    public synchronized boolean isState(String id, String expected) {
        try (Cursor c=getReadableDatabase().query("uploads",new String[]{"state"},"id=?",new String[]{id},null,null,null)) {
            return c.moveToFirst() && expected.equals(c.getString(0));
        }
    }

    public synchronized long pendingBytes() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT COALESCE(SUM(CASE WHEN size>(done_bytes+live_bytes) THEN size-(done_bytes+live_bytes) ELSE 0 END),0) FROM uploads WHERE state IN ('queued','retrying')",null)) { return c.moveToFirst()?c.getLong(0):0; }
    }
    public synchronized long activeTotalBytes() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT COALESCE(SUM(size),0) FROM uploads WHERE state IN ('queued','uploading','retrying','verifying','paused')",null)) { return c.moveToFirst()?c.getLong(0):0; }
    }
    public synchronized long activeDoneBytes() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT COALESCE(SUM(CASE WHEN done_bytes+live_bytes>size THEN size ELSE done_bytes+live_bytes END),0) FROM uploads WHERE state IN ('queued','uploading','retrying','verifying','paused')",null)) { return c.moveToFirst()?c.getLong(0):0; }
    }
    public synchronized int activeCount() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT count(*) FROM uploads WHERE state IN ('queued','uploading','retrying','verifying')",null)) { return c.moveToFirst()?c.getInt(0):0; }
    }
    private synchronized long getSize(String id) {
        try(Cursor c=getReadableDatabase().rawQuery("SELECT size FROM uploads WHERE id=?",new String[]{id})){return c.moveToFirst()?c.getLong(0):0;}
    }
}
