package cloud.shnas.android;

import android.app.Application;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.work.Configuration;

public final class ShnasApp extends Application implements Configuration.Provider {
    public static final String UPLOAD_CHANNEL_ID = "shnas_uploads";
    private static ShnasApp instance;
    private SecureStore secureStore;
    private SessionStore sessionStore;
    private ApiClient apiClient;
    private UploadDb uploadDb;

    @Override public void onCreate() {
        super.onCreate();
        instance = this;
        ServerAddress.load(this);
        secureStore = new SecureStore(this);
        sessionStore = new SessionStore(this, secureStore);
        apiClient = new ApiClient(this, sessionStore, secureStore);
        uploadDb = new UploadDb(this);
        uploadDb.recoverInterrupted();
        UploadScheduler.reconcileRemoteCleanup(this);
        AutoBackupScheduler.reconcile(this);
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel channel = new NotificationChannel(
                    UPLOAD_CHANNEL_ID, getString(R.string.upload_channel), NotificationManager.IMPORTANCE_LOW);
            channel.setDescription(getString(R.string.upload_channel_detail));
            getSystemService(NotificationManager.class).createNotificationChannel(channel);
        }
    }

    public SecureStore secure() { return secureStore; }
    public SessionStore session() { return sessionStore; }
    public ApiClient api() { return apiClient; }
    public UploadDb uploads() { return uploadDb; }

    @NonNull
    @Override public Configuration getWorkManagerConfiguration() {
        // Keep WorkManager away from the dedicated user-initiated upload job ID.
        return new Configuration.Builder().setJobSchedulerJobIdRange(10_000,19_999).build();
    }

    /** A message in the phone's language, also where no screen is at hand (uploads, network errors). */
    static String text(int id, Object... values) {
        return instance == null ? "shNAS" : instance.getString(id, values);
    }

    public static ShnasApp from(android.content.Context context) {
        return (ShnasApp) context.getApplicationContext();
    }
}
