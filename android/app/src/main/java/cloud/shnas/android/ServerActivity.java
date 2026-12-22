package cloud.shnas.android;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.AlertDialog;
import android.content.Intent;
import android.os.Bundle;
import android.text.InputType;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import javax.net.ssl.SSLException;

/** First start: which shNAS server does this phone use? */
public final class ServerActivity extends Activity {
    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private EditText address;
    private Button connect;
    private TextView status;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (ServerAddress.configured()) { open(); return; }
        LinearLayout root = Ui.scrollPage(this, R.string.server_title, false);
        root.addView(Ui.text(this, getString(R.string.server_hint)));
        root.addView(Ui.label(this, getString(R.string.server_address)));
        address = Ui.edit(this, getString(R.string.server_address), false);
        address.setHint("nas.example.com");
        address.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        address.setImeOptions(EditorInfo.IME_ACTION_GO);
        address.setOnEditorActionListener((view, action, event) -> { connect(); return true; });
        root.addView(address);
        connect = Ui.primaryButton(this, getString(R.string.server_connect));
        connect.setOnClickListener(view -> connect());
        root.addView(connect);
        status = Ui.status(this);
        root.addView(status);
    }

    private void connect() {
        if (!connect.isEnabled()) return;
        String chosen = ServerAddress.normalize(address.getText().toString());
        if (chosen == null) { Ui.say(status, getString(R.string.server_https_only), true); return; }
        connect.setEnabled(false);
        Ui.say(status, getString(R.string.server_checking), false);
        io.execute(() -> {
            int problem = probe(chosen);
            runOnUiThread(() -> {
                if (isFinishing()) return;
                connect.setEnabled(true);
                if (problem != 0) { Ui.say(status, getString(problem), true); return; }
                if (ServerAddress.choose(this, chosen)) open();
                else Ui.say(status, getString(R.string.server_save_failed), true);
            });
        });
    }

    /** Nothing private is sent before the address is known to be a shNAS server with a valid certificate. */
    private static int probe(String authority) {
        HttpURLConnection connection = null;
        try {
            connection = (HttpURLConnection) new URL("https://" + authority + "/api/health").openConnection();
            connection.setConnectTimeout(15_000);
            connection.setReadTimeout(15_000);
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            if (connection.getResponseCode() != 200) return R.string.server_not_found;
            ByteArrayOutputStream body = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            try (InputStream in = connection.getInputStream()) {
                for (int n; body.size() < 65_536 && (n = in.read(buffer)) > 0; ) body.write(buffer, 0, n);
            }
            JSONObject health = new JSONObject(new String(body.toByteArray(), StandardCharsets.UTF_8));
            return health.has("status") && health.has("release") ? 0 : R.string.server_not_found;
        } catch (SSLException e) {
            return R.string.server_certificate;
        } catch (IOException e) {
            return R.string.server_unreachable;
        } catch (Exception e) {
            return R.string.server_not_found;
        } finally {
            if (connection != null) connection.disconnect();
        }
    }

    private void open() {
        startActivity(new Intent(this, ShellActivity.class));
        finish();
    }

    /** Erases everything stored for the current server, then the app starts from this screen again. */
    static void confirmChange(Activity from) {
        new AlertDialog.Builder(from)
                .setTitle(R.string.server_change)
                .setMessage(R.string.server_change_detail)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.server_change_confirm, (dialog, which) -> {
                    ActivityManager manager = from.getSystemService(ActivityManager.class);
                    if (manager == null || !manager.clearApplicationUserData()) Ui.toast(from, from.getString(R.string.server_change_failed));
                })
                .show();
    }

    @Override protected void onDestroy() { io.shutdownNow(); super.onDestroy(); }
}
