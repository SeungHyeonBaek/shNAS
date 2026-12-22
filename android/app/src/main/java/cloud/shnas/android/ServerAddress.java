package cloud.shnas.android;

import android.content.Context;
import android.content.SharedPreferences;

import java.net.URI;
import java.util.Locale;

/**
 * The one shNAS server this installation talks to. Session cookies, the native bridge and
 * uploads are bound to it. It is chosen once; changing it erases the app's data first, so a
 * queued file or a sign-in can never reach a different server.
 */
final class ServerAddress {
    private static final String PREFS = "shnas-server", AUTHORITY = "authority";
    /** Installations from before the address could be chosen always used this server. */
    static final String BEFORE_CHOICE = "shnas.cloud";
    private static volatile String authority = "";

    private ServerAddress() { }

    static void load(Context context) {
        String saved = normalize(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(AUTHORITY, ""));
        if (saved == null && context.getSharedPreferences("shnas-shell", Context.MODE_PRIVATE).contains("web-cache-build")) {
            saved = BEFORE_CHOICE;
        }
        authority = saved == null ? "" : saved;
    }

    static boolean choose(Context context, String value) {
        String next = normalize(value);
        if (next == null || configured() && !next.equals(authority)) return false;
        SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        if (!prefs.edit().putString(AUTHORITY, next).commit()) return false;
        authority = next;
        return true;
    }

    static boolean configured() { return !authority.isEmpty(); }
    /** Host, with a port only when it is not 443. Empty until a server is chosen. */
    static String authority() { return authority; }
    static String uploadAuthority() { return authority.isEmpty() ? "" : "upload." + authority; }
    static String origin() { return "https://" + authority; }

    static void useForTest(String value) { authority = value; }

    /** "NAS.example.com/", "https://nas.example.com:443" and so on; null when it is not a plain https address. */
    static String normalize(String raw) {
        if (raw == null) return null;
        String value = raw.trim();
        if (value.isEmpty() || value.length() > 300) return null;
        if (!value.contains("://")) value = "https://" + value;
        try {
            URI uri = new URI(value);
            String host = uri.getHost(), path = uri.getRawPath();
            int port = uri.getPort();
            if (!"https".equalsIgnoreCase(uri.getScheme()) || host == null || uri.getRawUserInfo() != null
                    || uri.getRawQuery() != null || uri.getRawFragment() != null
                    || !(path == null || path.isEmpty() || "/".equals(path))
                    || port == 0 || port > 65535) return null;
            host = host.toLowerCase(Locale.ROOT);
            return port == -1 || port == 443 ? host : host + ":" + port;
        } catch (Exception ignored) { return null; }
    }
}
