package cloud.shnas.android;

import android.app.job.JobInfo;
import android.app.job.JobScheduler;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Build;

public final class UploadScheduler {
    public static final int JOB_ID = 0x53484e;
    private UploadScheduler() {}

    public static boolean scheduleFromForeground(Context context){
        Context app=context.getApplicationContext();UploadDb db=ShnasApp.from(app).uploads();if(db.activeCount()==0)return true;if(UploadEngine.isRunning())return true;
        if(Build.VERSION.SDK_INT>=34){
            JobInfo info=new JobInfo.Builder(JOB_ID,new ComponentName(app,UploadJobService.class)).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).setEstimatedNetworkBytes(0,Math.max(1,db.pendingBytes())).setUserInitiated(true).build();
            int result=app.getSystemService(JobScheduler.class).schedule(info);return result==JobScheduler.RESULT_SUCCESS;
        }
        Intent intent=new Intent(app,UploadForegroundService.class);app.startForegroundService(intent);return true;
    }

    public static void cancelSystemWork(Context context){Context app=context.getApplicationContext();UploadEngine.requestCancel();app.getSystemService(JobScheduler.class).cancel(JOB_ID);app.stopService(new Intent(app,UploadForegroundService.class));}
    public static void pauseAll(Context context){Context app=context.getApplicationContext();cancelSystemWork(app);ShnasApp.from(app).uploads().pauseAllActive();}
    public static boolean resumeAllFromForeground(Context context){ShnasApp.from(context).uploads().resumeAllPaused();return scheduleFromForeground(context);}
}
