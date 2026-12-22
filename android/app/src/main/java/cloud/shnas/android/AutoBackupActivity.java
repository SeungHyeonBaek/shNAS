package cloud.shnas.android;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Switch;

public final class AutoBackupActivity extends Activity {
    private static final int MEDIA_PERMISSION_REQUEST = 6104;
    private AutoBackupPrefs prefs;
    private Switch enabled, wifiOnly, chargingOnly, photos, videos;
    private EditText destination;
    private LinearLayout permission;
    private boolean pendingRunNow;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = new AutoBackupPrefs(this);
        LinearLayout root = Ui.scrollPage(this, R.string.backup_title, true);
        root.addView(Ui.text(this, getString(R.string.backup_intro)));
        LinearLayout main = Ui.card(this); root.addView(main);
        enabled = Ui.toggle(this, R.string.backup_enabled, prefs.enabled()); main.addView(enabled);

        permission = Ui.card(this); root.addView(permission);
        permission.addView(Ui.text(this, getString(R.string.backup_permission_needed)));
        Button allow = Ui.button(this, getString(R.string.backup_permission)); allow.setOnClickListener(v -> requestMediaPermissions()); ((LinearLayout.LayoutParams) allow.getLayoutParams()).bottomMargin = Ui.dp(this, 8); permission.addView(allow);

        LinearLayout what = Ui.card(this); root.addView(what);
        what.addView(Ui.label(this, getString(R.string.backup_what)));
        photos = Ui.toggle(this, R.string.backup_photos, prefs.includePhotos()); what.addView(photos);
        videos = Ui.toggle(this, R.string.backup_videos, prefs.includeVideos()); what.addView(videos);

        LinearLayout when = Ui.card(this); root.addView(when);
        when.addView(Ui.label(this, getString(R.string.backup_when)));
        wifiOnly = Ui.toggle(this, R.string.backup_wifi, prefs.wifiOnly()); when.addView(wifiOnly);
        chargingOnly = Ui.toggle(this, R.string.backup_charging, prefs.chargingOnly()); when.addView(chargingOnly);

        LinearLayout where = Ui.card(this); root.addView(where);
        where.addView(Ui.label(this, getString(R.string.backup_folder)));
        destination = Ui.edit(this, getString(R.string.backup_folder), false); destination.setText(prefs.destination()); where.addView(destination);
        where.addView(Ui.text(this, getString(R.string.backup_folder_hint)));

        Button save = Ui.primaryButton(this, getString(R.string.backup_save)); save.setOnClickListener(v -> save(false)); root.addView(save);
        Button now = Ui.button(this, getString(R.string.backup_now)); now.setOnClickListener(v -> save(true)); root.addView(now);
        photos.setOnCheckedChangeListener((view, on) -> refreshPermissionStatus());
        videos.setOnCheckedChangeListener((view, on) -> refreshPermissionStatus());
        refreshPermissionStatus();
    }

    private void save(boolean runNow) {
        if (!photos.isChecked() && !videos.isChecked()) {
            Ui.toast(this, getString(R.string.backup_choose)); return;
        }
        prefs.save(enabled.isChecked(), wifiOnly.isChecked(), chargingOnly.isChecked(), photos.isChecked(), videos.isChecked(), destination.getText().toString());
        AutoBackupScheduler.reconcile(this);
        boolean needsPermission = enabled.isChecked() && !hasMediaPermission();
        pendingRunNow = runNow && needsPermission;
        if (needsPermission) requestMediaPermissions();
        else if (runNow && enabled.isChecked()) AutoBackupScheduler.runNow(this);
        boolean waiting = pendingRunNow, started = runNow && enabled.isChecked();
        Ui.toast(this, getString(waiting ? R.string.backup_after_permission : started ? R.string.backup_started : R.string.backup_saved));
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
        permission.setVisibility(hasMediaPermission() ? View.GONE : View.VISIBLE);
    }

    /** Access may have been changed in the phone's settings meanwhile. */
    @Override protected void onResume() { super.onResume(); refreshPermissionStatus(); }

    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == MEDIA_PERMISSION_REQUEST) {
            refreshPermissionStatus(); AutoBackupScheduler.reconcile(this);
            if (pendingRunNow && enabled.isChecked() && hasMediaPermission()) AutoBackupScheduler.runNow(this);
            pendingRunNow = false;
        }
    }
}
