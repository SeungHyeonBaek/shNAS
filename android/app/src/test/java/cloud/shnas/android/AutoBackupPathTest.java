package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.time.ZoneId;

public final class AutoBackupPathTest {
    @Test public void normalizesDestinationWithoutTraversal() {
        assertEquals("Photos/Camera Uploads", AutoBackupPath.normalizeBase("/.././"));
        assertEquals("Photos/Camera Uploads", AutoBackupPath.normalizeBase("Photos//Camera Uploads/"));
        assertEquals("Camera/Family", AutoBackupPath.normalizeBase(" /Camera/../Family/ "));
    }

    @Test public void derivesCaptureYearMonthInRequestedZone() {
        assertEquals("Photos/Camera Uploads/2026/08",
                AutoBackupPath.dated("Photos/Camera Uploads", 1786500000L, ZoneId.of("Asia/Seoul")));
    }

    @Test public void supportsPhoneMediaFormatsOnly() {
        assertTrue(AutoBackupPath.supportedName("IMG_1.HEIC"));
        assertTrue(AutoBackupPath.supportedName("clip.MOV"));
        assertTrue(AutoBackupPath.supportedName("raw.dng"));
        assertFalse(AutoBackupPath.supportedName("note.txt"));
        assertFalse(AutoBackupPath.supportedName("no-extension"));
    }
}
