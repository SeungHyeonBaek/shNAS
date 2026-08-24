package cloud.shnas.android;

import android.content.Context;

import androidx.work.BackoffPolicy;
import androidx.work.Constraints;
import androidx.work.ExistingPeriodicWorkPolicy;
import androidx.work.ExistingWorkPolicy;
import androidx.work.NetworkType;
import androidx.work.OneTimeWorkRequest;
import androidx.work.PeriodicWorkRequest;
import androidx.work.WorkManager;

import java.util.concurrent.TimeUnit;

public final class AutoBackupScheduler {
    private static final String PERIODIC = "shnas-auto-media-backup";
    private static final String NOW = "shnas-auto-media-backup-now";
    private AutoBackupScheduler() {}

    public static void reconcile(Context context) {
        AutoBackupPrefs prefs = new AutoBackupPrefs(context);
        WorkManager manager = WorkManager.getInstance(context.getApplicationContext());
        if (!prefs.enabled()) {
            manager.cancelUniqueWork(PERIODIC);
            manager.cancelUniqueWork(NOW);
            return;
        }
        PeriodicWorkRequest request = new PeriodicWorkRequest.Builder(AutoBackupWorker.class, 15, TimeUnit.MINUTES)
                .setConstraints(constraints(prefs))
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .build();
        manager.enqueueUniquePeriodicWork(PERIODIC, ExistingPeriodicWorkPolicy.UPDATE, request);
    }

    public static void runNow(Context context) {
        AutoBackupPrefs prefs = new AutoBackupPrefs(context);
        if (!prefs.enabled()) return;
        OneTimeWorkRequest request = new OneTimeWorkRequest.Builder(AutoBackupWorker.class)
                .setConstraints(constraints(prefs))
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .build();
        WorkManager.getInstance(context.getApplicationContext()).enqueueUniqueWork(NOW, ExistingWorkPolicy.REPLACE, request);
    }

    private static Constraints constraints(AutoBackupPrefs prefs) {
        return new Constraints.Builder()
                .setRequiredNetworkType(prefs.wifiOnly() ? NetworkType.UNMETERED : NetworkType.CONNECTED)
                .setRequiresCharging(prefs.chargingOnly())
                .setRequiresStorageNotLow(true)
                .build();
    }
}
