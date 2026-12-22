package cloud.shnas.android;

import java.net.URI;
import java.net.URISyntaxException;

/** Exact HTTPS origin checks against a {@link ServerAddress} authority. */
final class TrustedOrigin {
    private TrustedOrigin() { }

    static boolean page(String raw, String expected) {
        return accepts(raw, expected, false);
    }

    static boolean base(String raw, String expected) {
        return accepts(raw, expected, true);
    }

    private static boolean accepts(String raw, String expected, boolean originOnly) {
        if (raw == null || expected == null || expected.isEmpty()) return false;
        try {
            URI uri = new URI(raw);
            if (!"https".equalsIgnoreCase(uri.getScheme())
                    || uri.getHost() == null || uri.getRawUserInfo() != null) return false;
            int port = uri.getPort();
            String authority = port == -1 || port == 443 ? uri.getHost() : uri.getHost() + ":" + port;
            if (!expected.equalsIgnoreCase(authority)) return false;
            if (!originOnly) return true;
            String path = uri.getRawPath();
            return (path == null || path.isEmpty() || "/".equals(path))
                    && uri.getRawQuery() == null && uri.getRawFragment() == null;
        } catch (URISyntaxException | IllegalArgumentException ignored) {
            return false;
        }
    }
}
