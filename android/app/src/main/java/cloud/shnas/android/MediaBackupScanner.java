package cloud.shnas.android;

import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.provider.MediaStore;

import java.io.IOException;
import java.time.ZoneId;

public final class MediaBackupScanner {
    public static final class Result {
        public int seen, queued, alreadyQueued, unsupported;
    }

    private MediaBackupScanner() {}

    public static Result scan(Context context, UploadDb db, AutoBackupPrefs prefs) throws IOException {
        Result result = new Result();
        if (prefs.includePhotos()) scanCollection(context, db, prefs, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "image", result);
        if (prefs.includeVideos()) scanCollection(context, db, prefs, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video", result);
        return result;
    }

    private static void scanCollection(Context context, UploadDb db, AutoBackupPrefs prefs, Uri collection,
                                       String type, Result result) throws IOException {
        ContentResolver resolver = context.getContentResolver();
        String[] projection = new String[]{
                MediaStore.MediaColumns._ID,
                MediaStore.MediaColumns.DISPLAY_NAME,
                MediaStore.MediaColumns.MIME_TYPE,
                MediaStore.MediaColumns.SIZE,
                MediaStore.MediaColumns.DATE_MODIFIED,
                MediaStore.MediaColumns.DATE_ADDED,
                "datetaken"
        };
        try (Cursor cursor = resolver.query(collection, projection, null, null, MediaStore.MediaColumns.DATE_ADDED + " ASC")) {
            if (cursor == null) return;
            int idIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns._ID);
            int nameIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME);
            int mimeIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.MIME_TYPE);
            int sizeIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.SIZE);
            int modifiedIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_MODIFIED);
            int addedIndex = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_ADDED);
            int takenIndex = cursor.getColumnIndex("datetaken");
            while (cursor.moveToNext()) {
                result.seen++;
                long id = cursor.getLong(idIndex);
                String name = cursor.isNull(nameIndex) ? (type + "-" + id) : cursor.getString(nameIndex);
                String mime = cursor.isNull(mimeIndex) ? "application/octet-stream" : cursor.getString(mimeIndex);
                long size = cursor.isNull(sizeIndex) ? -1 : cursor.getLong(sizeIndex);
                long modifiedSeconds = cursor.isNull(modifiedIndex) ? 0 : cursor.getLong(modifiedIndex);
                long addedSeconds = cursor.isNull(addedIndex) ? 0 : cursor.getLong(addedIndex);
                long takenMillis = takenIndex >= 0 && !cursor.isNull(takenIndex) ? cursor.getLong(takenIndex) : 0;
                if (size <= 0 || !AutoBackupPath.supportedName(name)) { result.unsupported++; continue; }
                String sourceKey = type + ":" + id + ":" + size + ":" + modifiedSeconds;
                if (db.hasAutoSource(sourceKey)) { result.alreadyQueued++; continue; }
                Uri source = ContentUris.withAppendedId(collection, id);
                String sha256 = FileSource.sha256Hex(context, source);
                long capturedAt = takenMillis > 0 ? takenMillis / 1000L : (addedSeconds > 0 ? addedSeconds : modifiedSeconds);
                String path = AutoBackupPath.dated(prefs.destination(), capturedAt, ZoneId.systemDefault());
                String jobId = db.insertAuto(source.toString(), sourceKey, name, mime, size,
                        Math.max(0, modifiedSeconds * 1000L), capturedAt, path, sha256);
                if (jobId != null) result.queued++; else result.alreadyQueued++;
            }
        }
    }
}
