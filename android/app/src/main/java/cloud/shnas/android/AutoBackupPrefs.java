package cloud.shnas.android;

import android.content.Context;
import android.content.SharedPreferences;

public final class AutoBackupPrefs {
    private static final String NAME = "auto_media_backup";
    private static final String DEFAULT_PATH = "Photos/Camera Uploads";
    private final SharedPreferences prefs;

    public AutoBackupPrefs(Context context) { prefs = context.getApplicationContext().getSharedPreferences(NAME, Context.MODE_PRIVATE); }
    public boolean enabled() { return prefs.getBoolean("enabled", false); }
    public boolean wifiOnly() { return prefs.getBoolean("wifi_only", true); }
    public boolean chargingOnly() { return prefs.getBoolean("charging_only", false); }
    public boolean includePhotos() { return prefs.getBoolean("photos", true); }
    public boolean includeVideos() { return prefs.getBoolean("videos", true); }
    public String destination() {
        String value = prefs.getString("destination", DEFAULT_PATH);
        return value == null || value.trim().isEmpty() ? DEFAULT_PATH : value.trim();
    }
    public void save(boolean enabled, boolean wifiOnly, boolean chargingOnly, boolean photos, boolean videos, String destination) {
        String safe = AutoBackupPath.normalizeBase(destination);
        prefs.edit().putBoolean("enabled", enabled).putBoolean("wifi_only", wifiOnly)
                .putBoolean("charging_only", chargingOnly).putBoolean("photos", photos).putBoolean("videos", videos)
                .putString("destination", safe).apply();
    }
}
