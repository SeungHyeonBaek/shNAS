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
    private static final int DB_VERSION = 2;

    public static final class Job {
        public String id, uri, name, mime, kind, scope, path, vaultId, vaultKey, remoteId, remoteUrl, state, error;
        public long size, modified, partSize, doneBytes, created, updated, retainSeconds;
        public int attempts;
        public long remaining() { return Math.max(0, size - doneBytes); }
        public int percent() { return size <= 0 ? 100 : (int) Math.min(100, doneBytes * 100 / size); }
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
                "state TEXT NOT NULL," +
                "error TEXT NOT NULL DEFAULT ''," +
                "attempts INTEGER NOT NULL DEFAULT 0," +
                "retain_seconds INTEGER NOT NULL DEFAULT 0," +
                "created INTEGER NOT NULL," +
                "updated INTEGER NOT NULL)");
        db.execSQL("CREATE INDEX uploads_state_idx ON uploads(state,created)");
        db.execSQL("CREATE INDEX uploads_kind_state_idx ON uploads(kind,state,created)");
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        if (oldVersion == 1 && newVersion >= 2) { db.execSQL("ALTER TABLE uploads ADD COLUMN retain_seconds INTEGER NOT NULL DEFAULT 0"); return; }
        throw new IllegalStateException("unsupported upload DB upgrade");
    }

    public synchronized String insertNormal(String uri, String name, String mime, long size, long modified, String scope, String path) {
        return insertNormal(uri, name, mime, size, modified, scope, path, 0);
    }

    public synchronized String insertNormal(String uri, String name, String mime, long size, long modified, String scope, String path, long retainSeconds) {
        return insert(uri, name, mime, size, modified, "normal", scope, path, "", "", retainSeconds);
    }

    public synchronized String insertVault(String uri, String name, String mime, long size, long modified, String vaultId, String sealedVaultKey) {
        return insert(uri, name, mime, size, modified, "vault", "vault", "", vaultId, sealedVaultKey, 0);
    }

    private String insert(String uri, String name, String mime, long size, long modified, String kind, String scope, String path, String vaultId, String vaultKey, long retainSeconds) {
        long now = System.currentTimeMillis();
        String id = UUID.randomUUID().toString();
        ContentValues v = new ContentValues();
        v.put("id", id); v.put("uri", uri); v.put("name", name); v.put("mime", mime == null ? "" : mime);
        v.put("kind", kind); v.put("scope", scope); v.put("path", path == null ? "" : path); v.put("vault_id", vaultId == null ? "" : vaultId);
        v.put("vault_key", vaultKey == null ? "" : vaultKey); v.put("size", Math.max(0, size)); v.put("modified", Math.max(0, modified));
        v.put("state", "queued"); v.put("retain_seconds", Math.max(0, retainSeconds)); v.put("created", now); v.put("updated", now);
        getWritableDatabase().insertOrThrow("uploads", null, v);
        return id;
    }

    public synchronized void recoverInterrupted() {
        ContentValues v = new ContentValues(); v.put("state", "queued"); v.put("error", ""); v.put("updated", System.currentTimeMillis());
        getWritableDatabase().update("uploads", v, "state IN ('uploading','retrying','verifying')", null);
    }

    public synchronized List<Job> pending() { return query("state IN ('queued','retrying')", null, "created ASC"); }
    public synchronized List<Job> all() { return query(null, null, "created DESC"); }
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
        j.size=l(c,"size"); j.modified=l(c,"modified"); j.partSize=l(c,"part_size"); j.doneBytes=l(c,"done_bytes"); j.created=l(c,"created"); j.updated=l(c,"updated"); j.retainSeconds=l(c,"retain_seconds"); j.attempts=i(c,"attempts");
        return j;
    }
    private static String s(Cursor c,String n){return c.getString(c.getColumnIndexOrThrow(n));}
    private static long l(Cursor c,String n){return c.getLong(c.getColumnIndexOrThrow(n));}
    private static int i(Cursor c,String n){return c.getInt(c.getColumnIndexOrThrow(n));}

    private synchronized void update(String id, ContentValues v) { v.put("updated", System.currentTimeMillis()); getWritableDatabase().update("uploads", v, "id=?", new String[]{id}); }

    public void state(String id, String state, String error) { ContentValues v=new ContentValues();v.put("state",state);v.put("error",error==null?"":error);update(id,v); }
    public synchronized void retrying(String id, String error) {
        getWritableDatabase().execSQL("UPDATE uploads SET state='retrying',error=?,attempts=attempts+1,updated=? WHERE id=?", new Object[]{error==null?"":error,System.currentTimeMillis(),id});
    }

    public void setRemote(String id, String remoteId, String remoteUrl, long partSize) {
        ContentValues v=new ContentValues();v.put("remote_id",remoteId==null?"":remoteId);v.put("remote_url",remoteUrl==null?"":remoteUrl);v.put("part_size",partSize);update(id,v);
    }
    public void setRemoteId(String id, String remoteId) { ContentValues v=new ContentValues();v.put("remote_id",remoteId==null?"":remoteId);update(id,v); }
    public void progress(String id, long done, long partSize) { ContentValues v=new ContentValues();v.put("done_bytes",Math.max(0,done));if(partSize>0)v.put("part_size",partSize);update(id,v); }
    public void done(String id) { ContentValues v=new ContentValues();v.put("state","done");v.put("done_bytes",getSize(id));v.put("error","");v.put("vault_key","");update(id,v); }
    public void failed(String id, String error) { ContentValues v=new ContentValues();v.put("state","failed");v.put("error",error==null?"업로드 실패":error);update(id,v); }
    public void paused(String id) { ContentValues v=new ContentValues();v.put("state","paused");v.put("error","");update(id,v); }
    public void resume(String id) { ContentValues v=new ContentValues();v.put("state","queued");v.put("error","");update(id,v); }
    public synchronized void pauseAllActive() { ContentValues v=new ContentValues();v.put("state","paused");v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"state IN ('queued','uploading','retrying','verifying')",null); }
    public synchronized void resumeAllPaused() { ContentValues v=new ContentValues();v.put("state","queued");v.put("error","");v.put("updated",System.currentTimeMillis());getWritableDatabase().update("uploads",v,"state='paused'",null); }
    public synchronized void delete(String id) { getWritableDatabase().delete("uploads","id=?",new String[]{id}); }
    public synchronized void clearDone() { getWritableDatabase().delete("uploads","state='done'",null); }

    public synchronized long pendingBytes() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT COALESCE(SUM(CASE WHEN size>done_bytes THEN size-done_bytes ELSE 0 END),0) FROM uploads WHERE state IN ('queued','retrying')",null)) { return c.moveToFirst()?c.getLong(0):0; }
    }
    public synchronized int activeCount() {
        try (Cursor c=getReadableDatabase().rawQuery("SELECT count(*) FROM uploads WHERE state IN ('queued','uploading','retrying','verifying')",null)) { return c.moveToFirst()?c.getInt(0):0; }
    }
    private synchronized long getSize(String id) {
        try(Cursor c=getReadableDatabase().rawQuery("SELECT size FROM uploads WHERE id=?",new String[]{id})){return c.moveToFirst()?c.getLong(0):0;}
    }
}
