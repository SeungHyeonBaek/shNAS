package cloud.shnas.android;

import android.annotation.TargetApi;
import android.app.NotificationManager;
import android.app.job.JobParameters;
import android.app.job.JobService;

@TargetApi(34)
public final class UploadJobService extends JobService {
    private Thread worker;
    @Override public boolean onStartJob(JobParameters params){
        UploadDb db=ShnasApp.from(this).uploads();long total=Math.max(1,db.pendingBytes());setNotification(params,UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,0,total,db.activeCount(),"준비 중"),JOB_END_NOTIFICATION_POLICY_REMOVE);
        worker=new Thread(()->{
            UploadEngine engine=new UploadEngine(this,(done,all,remaining,current)->{getSystemService(NotificationManager.class).notify(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,done,all,remaining,current));try{updateTransferredNetworkBytes(params,0,done);}catch(Exception ignored){}});
            engine.runPending();jobFinished(params,false);
        },"shnas-uidt");worker.start();return true;
    }
    @Override public boolean onStopJob(JobParameters params){UploadEngine.requestCancel();if(worker!=null)worker.interrupt();return true;}
}
