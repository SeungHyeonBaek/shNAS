package cloud.shnas.android;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class UploadErrorsTest {
    @Test public void aFailedUploadSaysWhatToDo() {
        assertEquals(R.string.failed_quota, UploadErrors.message(507, "quota-exceeded"));
        assertEquals(R.string.failed_quota, UploadErrors.message(507, "shared-quota-exceeded"));
        assertEquals(R.string.failed_full, UploadErrors.message(507, "appliance-quota-exceeded"));
        assertEquals(R.string.failed_read_only, UploadErrors.message(503, "emergency-read-only"));
        assertEquals(R.string.failed_two_step, UploadErrors.message(403, "admin-mfa-required"));
        assertEquals(R.string.failed_virus, UploadErrors.message(422, "antivirus-infected"));
        assertEquals("a check that did not finish is not a virus", R.string.failed_virus_check, UploadErrors.message(503, "antivirus-timeout"));
        assertEquals(R.string.failed_sign_in, UploadErrors.message(401, "auth-required"));
        assertEquals(R.string.failed_forbidden, UploadErrors.message(403, "forbidden"));
        assertEquals(R.string.failed_busy, UploadErrors.message(502, "http-502"));
        assertEquals("an unknown refusal keeps its code for support", 0, UploadErrors.message(400, "invalid-path"));
    }
}
