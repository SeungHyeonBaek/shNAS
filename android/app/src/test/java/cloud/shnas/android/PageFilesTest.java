package cloud.shnas.android;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.content.Context;
import android.os.Build;
import android.os.Environment;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.nio.file.Files;

/** Saving the way it is done before Android 10, where the files can be looked at. Runs on x86-64 only. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class PageFilesTest {
    private final Context context = RuntimeEnvironment.getApplication();
    private final File folder = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);

    private final int real = Build.VERSION.SDK_INT;

    @Before public void beforeAndroid10() { ReflectionHelpers.setStaticField(Build.VERSION.class, "SDK_INT", 28); }
    @After public void backToNow() { ReflectionHelpers.setStaticField(Build.VERSION.class, "SDK_INT", real); }

    @Test public void piecesBecomeOneFile() throws Exception {
        PageFiles files = new PageFiles(context);
        String id = files.begin("nas.kit", "application/octet-stream");
        assertTrue(files.append(id, new byte[]{1, 2}));
        assertTrue(files.append(id, new byte[]{3}));
        assertEquals("nas.kit", files.finish(id));
        assertArrayEquals(new byte[]{1, 2, 3}, Files.readAllBytes(new File(folder, "nas.kit").toPath()));
        assertNull("a file is finished once", files.finish(id));

        String second = files.begin("nas.kit", "x");
        files.append(second, new byte[]{9});
        files.finish(second);
        assertEquals("an older file is never replaced", 3, new File(folder, "nas.kit").length());
        assertEquals(1, new File(folder, "nas (1).kit").length());
    }

    @Test public void whatWasNotFinishedIsRemoved() {
        PageFiles files = new PageFiles(context);
        String id = files.begin("secret.txt", "text/plain");
        files.append(id, new byte[]{1});
        files.cancel(id);
        assertFalse(files.append(id, new byte[]{1}));
        files.begin("other.txt", "text/plain");
        files.cancelAll();
        assertFalse(new File(folder, "secret.txt").exists() || new File(folder, "other.txt").exists());
        for (int n = 0; n < 4; n++) assertFalse(files.begin("f" + n, "text/plain").isEmpty());
        assertEquals("", files.begin("one too many", "text/plain"));
    }

    @Test public void namesCannotLeaveTheFolder() {
        assertEquals("passwd", PageFiles.safeName("../../etc/passwd"));
        assertEquals("a_b.txt", PageFiles.safeName("c:\\x\\a:b.txt"));
        assertEquals("shnas-file", PageFiles.safeName(".."));
        assertEquals("shnas-file", PageFiles.safeName(null));
        assertEquals("여행 사진.jpg", PageFiles.safeName("여행 사진.jpg"));
        String cut = PageFiles.safeName("x".repeat(300) + ".jpeg");
        assertEquals(120, cut.length());
        assertTrue(cut.endsWith(".jpeg"));
    }
}
