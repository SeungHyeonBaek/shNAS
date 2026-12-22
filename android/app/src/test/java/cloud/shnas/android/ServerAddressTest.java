package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.net.URL;

public final class ServerAddressTest {
    @Test public void whatPeopleTypeBecomesOneAddress() {
        for (String raw : new String[]{"nas.example.com", " NAS.Example.com/ ", "https://nas.example.com", "https://nas.example.com:443/"}) {
            assertEquals(raw, "nas.example.com", ServerAddress.normalize(raw));
        }
        assertEquals("nas.example.com:8443", ServerAddress.normalize("nas.example.com:8443"));
        assertEquals("192.168.0.5:8443", ServerAddress.normalize("https://192.168.0.5:8443"));
    }

    @Test public void anythingElseIsRefused() {
        for (String raw : new String[]{null, "", "  ", "http://nas.example.com", "ftp://nas.example.com", "https://user@nas.example.com",
                "https://nas.example.com/files", "https://nas.example.com/?a=1", "https://nas.example.com/#a", "nas example.com", "https://", "nas.example.com:0"}) {
            assertNull(raw, ServerAddress.normalize(raw));
        }
    }

    @Test public void credentialsGoOnlyToTheChosenServerAndPort() throws Exception {
        ServerAddress.useForTest("nas.example.com:8443");
        assertTrue(TransferChecks.trusted(new URL("https://nas.example.com:8443/api"), false));
        assertTrue(ApiClient.isAllowedDirectBase("https://upload.nas.example.com:8443"));
        for (String raw : new String[]{"https://nas.example.com/api", "https://nas.example.com:9443/api", "https://shnas.cloud/api", "https://nas.example.com.evil.example:8443/api"}) {
            assertFalse(raw, TransferChecks.trusted(new URL(raw), false));
        }
    }

    @Test public void nothingIsTrustedBeforeAServerIsChosen() throws Exception {
        ServerAddress.useForTest("");
        assertFalse(ServerAddress.configured());
        assertFalse(TransferChecks.trusted(new URL("https://shnas.cloud/api"), false));
        assertFalse(ApiClient.isAllowedDirectBase("https://upload.shnas.cloud"));
        assertFalse(TrustedOrigin.page("https://shnas.cloud/", ServerAddress.authority()));
    }
}
