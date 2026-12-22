package cloud.shnas.android;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Before;
import org.junit.Test;

public final class ApiClientTest {
    @Before public void server() { ServerAddress.useForTest("shnas.cloud"); }

    @Test public void acceptsOnlyTheConfiguredHttpsUploadOrigin() {
        assertTrue(ApiClient.isAllowedDirectBase("https://upload.shnas.cloud"));
        assertTrue(ApiClient.isAllowedDirectBase("https://upload.shnas.cloud/"));
        assertFalse(ApiClient.isAllowedDirectBase("http://upload.shnas.cloud"));
        assertFalse(ApiClient.isAllowedDirectBase("https://shnas.cloud"));
        assertFalse(ApiClient.isAllowedDirectBase("https://upload.shnas.cloud.evil.example"));
        assertFalse(ApiClient.isAllowedDirectBase("https://upload.shnas.cloud/?redirect=1"));
    }
}
