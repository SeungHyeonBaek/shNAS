package cloud.shnas.android;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;
import android.widget.Toast;

public final class AutoBackupActivity extends Activity {
    private static final int MEDIA_PERMISSION_REQUEST = 6104;
    private AutoBackupPrefs prefs;
    private Switch enabled, wifiOnly, chargingOnly, photos, videos;
    private EditText destination;
    private TextView permissionStatus;
    private boolean pendingRunNow;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = new AutoBackupPrefs(this);
        setTitle("사진/동영상 자동 백업");

        LinearLayout root = Ui.column(this);
        ScrollView scroll = new ScrollView(this); scroll.addView(root);
        setContentView(scroll);

        TextView intro = text("새 사진과 동영상을 Android 백그라운드 작업으로 찾아 shNAS에 원본 그대로 업로드합니다.");
        root.addView(intro);
        enabled = toggle("자동 백업 사용", prefs.enabled()); root.addView(enabled);
        wifiOnly = toggle("Wi-Fi에서만 업로드", prefs.wifiOnly()); root.addView(wifiOnly);
        chargingOnly = toggle("충전 중에만 업로드", prefs.chargingOnly()); root.addView(chargingOnly);
        photos = toggle("사진 포함", prefs.includePhotos()); root.addView(photos);
        videos = toggle("동영상 포함", prefs.includeVideos()); root.addView(videos);

        TextView pathLabel = text("shNAS 저장 경로 (촬영 연/월이 자동으로 뒤에 붙습니다)"); root.addView(pathLabel);
        destination = Ui.edit(this, "", false); destination.setText(prefs.destination()); root.addView(destination, matchWrap());
        permissionStatus = text(""); root.addView(permissionStatus);

        Button permission = Ui.button(this, "사진/동영상 접근 권한 확인"); permission.setOnClickListener(v -> requestMediaPermissions()); root.addView(permission, matchWrap());
        Button save = Ui.button(this, "저장"); save.setOnClickListener(v -> save(false)); root.addView(save, matchWrap());
        Button now = Ui.primaryButton(this, "저장하고 지금 백업"); now.setOnClickListener(v -> save(true)); root.addView(now, matchWrap());
        refreshPermissionStatus();
    }

    private void save(boolean runNow) {
        if (!photos.isChecked() && !videos.isChecked()) {
            Toast.makeText(this, "사진 또는 동영상 중 하나는 선택해야 합니다.", Toast.LENGTH_SHORT).show(); return;
        }
        prefs.save(enabled.isChecked(), wifiOnly.isChecked(), chargingOnly.isChecked(), photos.isChecked(), videos.isChecked(), destination.getText().toString());
        AutoBackupScheduler.reconcile(this);
        boolean needsPermission = enabled.isChecked() && !hasMediaPermission();
        pendingRunNow = runNow && needsPermission;
        if (needsPermission) requestMediaPermissions();
        else if (runNow && enabled.isChecked()) AutoBackupScheduler.runNow(this);
        String message = runNow && needsPermission ? "권한을 허용하면 바로 백업을 시작합니다."
                : runNow ? "자동 백업 작업을 예약했습니다." : "자동 백업 설정을 저장했습니다.";
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show();
        refreshPermissionStatus();
    }

    private void requestMediaPermissions() {
        if (Build.VERSION.SDK_INT >= 34) {
            requestPermissions(new String[]{Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO, "android.permission.READ_MEDIA_VISUAL_USER_SELECTED"}, MEDIA_PERMISSION_REQUEST);
        } else if (Build.VERSION.SDK_INT >= 33) {
            requestPermissions(new String[]{Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO}, MEDIA_PERMISSION_REQUEST);
        } else {
            requestPermissions(new String[]{Manifest.permission.READ_EXTERNAL_STORAGE}, MEDIA_PERMISSION_REQUEST);
        }
    }

    private boolean hasMediaPermission() {
        if (Build.VERSION.SDK_INT >= 34 && checkSelfPermission("android.permission.READ_MEDIA_VISUAL_USER_SELECTED") == PackageManager.PERMISSION_GRANTED) return true;
        if (Build.VERSION.SDK_INT >= 33) {
            boolean imageOk = !photos.isChecked() || checkSelfPermission(Manifest.permission.READ_MEDIA_IMAGES) == PackageManager.PERMISSION_GRANTED;
            boolean videoOk = !videos.isChecked() || checkSelfPermission(Manifest.permission.READ_MEDIA_VIDEO) == PackageManager.PERMISSION_GRANTED;
            return imageOk && videoOk;
        }
        return checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED;
    }

    private void refreshPermissionStatus() {
        if (permissionStatus != null) permissionStatus.setText(hasMediaPermission() ? "미디어 접근 권한: 허용됨" : "미디어 접근 권한: 필요함");
    }

    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == MEDIA_PERMISSION_REQUEST) {
            refreshPermissionStatus(); AutoBackupScheduler.reconcile(this);
            if (pendingRunNow && enabled.isChecked() && hasMediaPermission()) AutoBackupScheduler.runNow(this);
            pendingRunNow = false;
        }
    }

    private Switch toggle(String label, boolean checked) { Switch view = new Switch(this); view.setText(label); view.setTextColor(Ui.INK); view.setMinHeight(Ui.dp(this,48)); view.setChecked(checked); return view; }
    private TextView text(String value) { TextView view = Ui.text(this,value); view.setPadding(0,dp(8),0,dp(8)); return view; }
    private ViewGroup.LayoutParams matchWrap() { return new ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT); }
    private int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }
}
