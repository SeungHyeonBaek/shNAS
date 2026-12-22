package cloud.shnas.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;

/** Opens every native screen in both languages and colour modes. The pictures land in build/screens. Runs on x86-64 only. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35)
public class ScreensTest {
    private static final String KOREAN_LIGHT = "ko-w390dp-h844dp-notnight-xhdpi", ENGLISH_DARK = "en-w390dp-h844dp-night-xhdpi";

    @Before public void chooseServer() {
        assertTrue(ServerAddress.choose(RuntimeEnvironment.getApplication(), "nas.example.com"));
    }

    @Test @Config(qualifiers = KOREAN_LIGHT) public void koreanLight() throws Exception { openAll("ko-light", "로그인", "사진 자동 백업", "업로드 목록"); }
    @Test @Config(qualifiers = ENGLISH_DARK) public void englishDark() throws Exception { openAll("en-dark", "Sign in", "Photo backup", "Uploads"); }

    private void openAll(String name, String login, String backup, String queue) throws Exception {
        UploadDb db = ShnasApp.from(RuntimeEnvironment.getApplication()).uploads();
        db.insertNormal("content://test/1", "IMG_20261223_101500_a-rather-long-photo-name-from-a-camera.jpg", "image/jpeg", 8_400_000, 1, "home", "");
        db.failed(db.insertNormal("content://test/2", "movie.mp4", "video/mp4", 734_003_200, 1, "home", ""), UploadErrors.text(new ApiException(507, "quota-exceeded", "")));
        db.state(db.insertNormal("content://test/4", "IMG_20261223_101600.jpg", "image/jpeg", 5_100_000, 1, "home", ""), "offline", UploadErrors.text(new ApiException(401, "auth-required", "")));
        db.done(db.insertNormal("content://test/3", "notes.txt", "text/plain", 2_048, 1, "home", ""));
        check(LoginActivity.class, login, "login-" + name);
        check(AutoBackupActivity.class, backup, "backup-" + name);
        check(UploadQueueActivity.class, queue, "queue-" + name);
    }

    private static void check(Class<? extends Activity> type, String title, String name) throws Exception {
        Activity activity = Robolectric.buildActivity(type).setup().get();
        ShadowLooper.idleMainLooper();
        View root = activity.getWindow().getDecorView();
        List<View> views = new ArrayList<>();
        collect(root, views);
        assertEquals(1, views.stream().filter(v -> v instanceof TextView && !(v instanceof Button) && title.contentEquals(((TextView) v).getText())).count());
        float density = activity.getResources().getDisplayMetrics().density;
        for (View view : views) {
            if (view instanceof Button && view.isShown()) assertTrue(name + ": a button is too small to tap: " + ((Button) view).getText(), view.getHeight() >= 48 * density - 1);
            if (view instanceof Button && view.isShown() && view.getParent() instanceof View) assertTrue(name + ": a button is cut off: " + ((Button) view).getText(), view.getBottom() <= ((View) view.getParent()).getHeight());
            if (view instanceof EditText) assertTrue(name + ": a field has no spoken name", view.getContentDescription() != null);
        }
        Bitmap picture = Bitmap.createBitmap(root.getWidth(), root.getHeight(), Bitmap.Config.ARGB_8888);
        root.draw(new Canvas(picture));
        File folder = new File(System.getProperty("shnas.screens"));
        assertTrue(folder.isDirectory() || folder.mkdirs());
        try (OutputStream out = new FileOutputStream(new File(folder, name + ".png"))) { picture.compress(Bitmap.CompressFormat.PNG, 100, out); }
    }

    private static void collect(View view, List<View> into) {
        into.add(view);
        if (view instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) collect(((ViewGroup) view).getChildAt(i), into);
    }
}
