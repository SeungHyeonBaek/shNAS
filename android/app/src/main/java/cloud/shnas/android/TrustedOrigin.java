package cloud.shnas.android;

import java.net.URI;
import java.net.URISyntaxException;

/** Exact HTTPS origin checks shared by native navigation and upload setup. */
final class TrustedOrigin {
    private TrustedOrigin() { }

    static boolean page(String raw, String expectedHost) {
        return accepts(raw, expectedHost, false);
    }

    static boolean base(String raw, String expectedHost) {
        return accepts(raw, expectedHost, true);
    }

    private static boolean accepts(String raw, String expectedHost, boolean originOnly) {
        if (raw == null || expectedHost == null) return false;
        try {
            URI uri = new URI(raw);
            if (!"https".equalsIgnoreCase(uri.getScheme())
                    || !expectedHost.equalsIgnoreCase(uri.getHost())
                    || uri.getRawUserInfo() != null
                    || (uri.getPort() != -1 && uri.getPort() != 443)) return false;
            if (!originOnly) return true;
            String path = uri.getRawPath();
            return (path == null || path.isEmpty() || "/".equals(path))
                    && uri.getRawQuery() == null && uri.getRawFragment() == null;
        } catch (URISyntaxException | IllegalArgumentException ignored) {
            return false;
        }
    }
}
