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
        LinearLayout root = Ui.column(this);
        Ui.applyNavigationInsets(root);
        root.addView(Ui.title(this, "shNAS 서버 연결"));
        root.addView(Ui.text(this, "브라우저에서 내 NAS를 열 때 쓰는 https 주소를 입력하세요."));
        address = Ui.edit(this, "nas.example.com", false);
        address.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        address.setImeOptions(EditorInfo.IME_ACTION_GO);
        address.setOnEditorActionListener((view, action, event) -> { connect(); return true; });
        root.addView(address);
        root.addView(Ui.gap(this, 12));
        connect = Ui.primaryButton(this, "연결");
        connect.setOnClickListener(view -> connect());
        root.addView(connect);
        status = Ui.text(this, "");
        root.addView(status);
        setContentView(root);
    }

    private void connect() {
        if (!connect.isEnabled()) return;
        String chosen = ServerAddress.normalize(address.getText().toString());
        if (chosen == null) { status.setText("https로 시작하는 주소만 쓸 수 있습니다. 예: https://nas.example.com"); return; }
        connect.setEnabled(false);
        status.setText("서버 확인 중...");
        io.execute(() -> {
            String problem = probe(chosen);
            runOnUiThread(() -> {
                if (isFinishing()) return;
                connect.setEnabled(true);
                if (problem != null) { status.setText(problem); return; }
                if (ServerAddress.choose(this, chosen)) open();
                else status.setText("주소를 저장하지 못했습니다. 다시 시도하세요.");
            });
        });
    }

    /** Nothing private is sent before the address is known to be a shNAS server with a valid certificate. */
    private static String probe(String authority) {
        HttpURLConnection connection = null;
        try {
            connection = (HttpURLConnection) new URL("https://" + authority + "/api/health").openConnection();
            connection.setConnectTimeout(15_000);
            connection.setReadTimeout(15_000);
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            if (connection.getResponseCode() != 200) return "이 주소에서 shNAS를 찾지 못했습니다.";
            ByteArrayOutputStream body = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            try (InputStream in = connection.getInputStream()) {
                for (int n; body.size() < 65_536 && (n = in.read(buffer)) > 0; ) body.write(buffer, 0, n);
            }
            JSONObject health = new JSONObject(new String(body.toByteArray(), StandardCharsets.UTF_8));
            return health.has("status") && health.has("release") ? null : "이 주소에서 shNAS를 찾지 못했습니다.";
        } catch (SSLException e) {
            return "인증서를 확인할 수 없습니다. 자체 서명 인증서라면 먼저 휴대폰에 인증서를 설치하세요.";
        } catch (IOException e) {
            return "서버에 연결하지 못했습니다. 주소와 네트워크를 확인하세요.";
        } catch (Exception e) {
            return "이 주소에서 shNAS를 찾지 못했습니다.";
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
                .setTitle("다른 서버로 바꾸기")
                .setMessage("이 앱에 저장된 로그인, 업로드 대기열과 자동 백업 설정을 지우고 앱을 닫습니다. 서버에 올린 파일은 그대로 있습니다. 앱을 다시 열어 새 주소를 입력하세요.")
                .setNegativeButton("취소", null)
                .setPositiveButton("지우고 바꾸기", (dialog, which) -> {
                    ActivityManager manager = from.getSystemService(ActivityManager.class);
                    if (manager == null || !manager.clearApplicationUserData()) Ui.toast(from, "휴대폰 설정의 앱 정보에서 저장공간을 지워 주세요.");
                })
                .show();
    }

    @Override protected void onDestroy() { io.shutdownNow(); super.onDestroy(); }
}
