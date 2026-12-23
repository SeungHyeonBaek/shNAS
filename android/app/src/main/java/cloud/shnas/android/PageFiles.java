package cloud.shnas.android;

import android.app.DownloadManager;
import android.content.ContentValues;
import android.content.Context;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;

/**
 * Files the web page made itself, such as a recovery kit or a decrypted file. They have no address
 * the download manager could fetch, so the page hands them over in pieces and they are written to
 * Downloads. A file that was not finished is removed.
 */
final class PageFiles {
    private static final int AT_ONCE = 4;

    private static final class Pending {
        String name, mime;
        OutputStream out;
        Uri uri;    // Android 10 and later
        File file;  // before: a folder of the app that the Downloads app shows
    }

    private final Context context;
    private final Map<String, Pending> pending = new HashMap<>();

    PageFiles(Context context) { this.context = context.getApplicationContext(); }

    /** The last part of a path without characters file systems refuse; never empty or hidden. */
    static String safeName(String raw) {
        String name = raw == null ? "" : raw.substring(Math.max(raw.lastIndexOf('/'), raw.lastIndexOf('\\')) + 1);
        name = name.replaceAll("[\\p{Cntrl}:*?\"<>|]", "_").trim().replaceAll("^\\.+", "");
        if (name.length() > 120) {
            int dot = name.lastIndexOf('.');
            String end = dot > 0 && name.length() - dot <= 16 ? name.substring(dot) : "";
            name = name.substring(0, 120 - end.length()) + end;
        }
        return name.isEmpty() ? "shnas-file" : name;
    }

    synchronized String begin(String rawName, String mime) {
        if (pending.size() >= AT_ONCE) return "";
        Pending file = new Pending();
        file.name = safeName(rawName);
        file.mime = mime == null || !mime.matches("[\\w.+-]+/[\\w.+-]+") ? "application/octet-stream" : mime;
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                ContentValues values = new ContentValues();
                values.put(MediaStore.MediaColumns.DISPLAY_NAME, file.name);
                values.put(MediaStore.MediaColumns.MIME_TYPE, file.mime);
                values.put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS);
                values.put(MediaStore.MediaColumns.IS_PENDING, 1);
                file.uri = context.getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
                file.out = file.uri == null ? null : context.getContentResolver().openOutputStream(file.uri);
            } else {
                File folder = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
                if (folder == null) return "";
                int dot = file.name.lastIndexOf('.');
                file.file = new File(folder, file.name);
                for (int n = 1; !file.file.createNewFile(); n++) {
                    file.file = new File(folder, dot > 0 ? file.name.substring(0, dot) + " (" + n + ")" + file.name.substring(dot) : file.name + " (" + n + ")");
                }
                file.out = new FileOutputStream(file.file);
            }
        } catch (IOException | RuntimeException error) {
            Log.w("PageFiles", "cannot create the file", error);
        }
        if (file.out == null) { remove(file); return ""; }
        String id = UUID.randomUUID().toString();
        pending.put(id, file);
        return id;
    }

    synchronized boolean append(String id, byte[] piece) {
        Pending file = pending.get(id);
        if (file == null) return false;
        try { file.out.write(piece); return true; }
        catch (IOException error) { cancel(id); return false; }
    }

    /** The name it was saved under, or null. */
    synchronized String finish(String id) {
        Pending file = pending.remove(id);
        if (file == null) return null;
        try {
            file.out.close();
            if (file.uri != null) {
                ContentValues values = new ContentValues();
                values.put(MediaStore.MediaColumns.IS_PENDING, 0);
                if (context.getContentResolver().update(file.uri, values, null, null) < 1) throw new IOException("not published");
            } else {
                ((DownloadManager) context.getSystemService(Context.DOWNLOAD_SERVICE)).addCompletedDownload(file.file.getName(), "shNAS", false, file.mime, file.file.getPath(), Math.max(1, file.file.length()), true);
            }
            return file.name;
        } catch (IOException | RuntimeException error) {
            Log.w("PageFiles", "cannot finish the file", error);
            remove(file);
            return null;
        }
    }

    synchronized void cancel(String id) {
        Pending file = pending.remove(id);
        if (file != null) remove(file);
    }

    synchronized void cancelAll() {
        for (Pending file : pending.values()) remove(file);
        pending.clear();
    }

    private void remove(Pending file) {
        try { if (file.out != null) file.out.close(); } catch (IOException ignored) { }
        try {
            if (file.uri != null) context.getContentResolver().delete(file.uri, null, null);
            if (file.file != null && !file.file.delete()) Log.w("PageFiles", "an unfinished file stays");
        } catch (RuntimeException ignored) { }
    }
}
