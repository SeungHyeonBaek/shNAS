package cloud.shnas.android;

import java.time.Instant;
import java.time.ZoneId;
import java.time.ZonedDateTime;
import java.util.Locale;

public final class AutoBackupPath {
    private AutoBackupPath() {}

    public static String normalizeBase(String value) {
        String raw = value == null ? "" : value.trim().replace('\\', '/');
        while (raw.startsWith("/")) raw = raw.substring(1);
        while (raw.endsWith("/")) raw = raw.substring(0, raw.length() - 1);
        if (raw.isEmpty()) raw = "Photos/Camera Uploads";
        String[] parts = raw.split("/");
        StringBuilder out = new StringBuilder();
        for (String part : parts) {
            String p = part.trim();
            if (p.isEmpty() || p.equals(".") || p.equals("..") || p.indexOf('\0') >= 0 || p.length() > 255) continue;
            if (out.length() > 0) out.append('/');
            out.append(p);
        }
        return out.length() == 0 ? "Photos/Camera Uploads" : out.toString();
    }

    public static String dated(String base, long capturedAtSeconds, ZoneId zone) {
        long seconds = capturedAtSeconds > 0 ? capturedAtSeconds : Instant.now().getEpochSecond();
        ZonedDateTime time = Instant.ofEpochSecond(seconds).atZone(zone == null ? ZoneId.systemDefault() : zone);
        return String.format(Locale.ROOT, "%s/%04d/%02d", normalizeBase(base), time.getYear(), time.getMonthValue());
    }

    public static boolean supportedName(String name) {
        if (name == null) return false;
        int dot = name.lastIndexOf('.');
        if (dot < 0 || dot == name.length() - 1) return false;
        String ext = name.substring(dot + 1).toLowerCase(Locale.ROOT);
        return ext.equals("jpg") || ext.equals("jpeg") || ext.equals("png") || ext.equals("webp") ||
                ext.equals("heic") || ext.equals("heif") || ext.equals("dng") || ext.equals("mp4") ||
                ext.equals("mov") || ext.equals("m4v") || ext.equals("3gp") || ext.equals("3gpp") ||
                ext.equals("webm") || ext.equals("mkv");
    }
}
