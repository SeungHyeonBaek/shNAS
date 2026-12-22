package cloud.shnas.android;

import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.pm.ServiceInfo;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.work.ForegroundInfo;
import androidx.work.Worker;
import androidx.work.WorkerParameters;

public final class AutoBackupWorker extends Worker {
    private static final int NOTIFICATION_ID = 4302;

    public AutoBackupWorker(@NonNull Context context, @NonNull WorkerParameters parameters) { super(context, parameters); }

    @NonNull @Override public Result doWork() {
        Context context = getApplicationContext();
        AutoBackupPrefs prefs = new AutoBackupPrefs(context);
        if (!prefs.enabled()) return Result.success();
        setForegroundAsync(foreground(context));
        try {
            ShnasApp app = ShnasApp.from(context);
            if (!app.session().hasSession()) return Result.success();
            app.uploads().requeueAutoDeferred();
            MediaBackupScanner.scan(context, app.uploads(), prefs);
            new UploadEngine(context, null).runPendingAuto();
            return Result.success();
        } catch (SecurityException permission) {
            return Result.failure();
        } catch (Exception retryable) {
            return Result.retry();
        }
    }

    @Override public void onStopped() {
        UploadEngine.requestCancelAuto();
        super.onStopped();
    }

    private static ForegroundInfo foreground(Context context) {
        Notification.Builder builder = new Notification.Builder(context, ShnasApp.UPLOAD_CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_upload)
                .setContentTitle(context.getString(R.string.notify_backup))
                .setContentText(context.getString(R.string.notify_backup_detail))
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_PROGRESS);
        if (Build.VERSION.SDK_INT >= 31) builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        Notification notification = builder.build();
        if (Build.VERSION.SDK_INT >= 29) return new ForegroundInfo(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        return new ForegroundInfo(NOTIFICATION_ID, notification);
    }
}
