package cloud.shnas.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class TrustedOriginTest {
    @Test public void onlyTheExactHttpsOriginCanOwnTheNativeBridge() {
        assertTrue(TrustedOrigin.page("https://shnas.cloud/", "shnas.cloud"));
        assertTrue(TrustedOrigin.page("HTTPS://SHNAS.CLOUD:443/files?q=1#home", "shnas.cloud"));
        for (String raw : new String[]{null,"http://shnas.cloud/","https://shnas.cloud:444/",
                "https://shnas.cloud.evil.invalid/","https://user@shnas.cloud/",
                "https://shnas.cloud@evil.invalid/","//shnas.cloud/","javascript:alert(1)",
                "data:text/html,hello","file:///shnas.cloud/","https://%73hnas.cloud/"}) {
            assertFalse(raw, TrustedOrigin.page(raw,"shnas.cloud"));
        }
    }
    @Test public void uploadConfigurationIsAnOriginNotAnArbitraryUrl() {
        assertTrue(TrustedOrigin.base("https://upload.shnas.cloud", "upload.shnas.cloud"));
        assertTrue(TrustedOrigin.base("https://upload.shnas.cloud:443/", "upload.shnas.cloud"));
        for (String raw : new String[]{"https://upload.shnas.cloud:8443/",
                "https://user@upload.shnas.cloud/","https://upload.shnas.cloud/path",
                "https://upload.shnas.cloud/?next=elsewhere","https://upload.shnas.cloud/#part"}) {
            assertFalse(raw,TrustedOrigin.base(raw,"upload.shnas.cloud"));
        }
    }
}
