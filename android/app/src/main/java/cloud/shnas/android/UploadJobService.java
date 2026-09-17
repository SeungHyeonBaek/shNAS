package cloud.shnas.android;

import android.app.NotificationManager;
import android.app.job.JobParameters;
import android.app.job.JobService;

import androidx.annotation.RequiresApi;

@RequiresApi(34)
public final class UploadJobService extends JobService {
    private Thread worker;
    @Override public boolean onStartJob(JobParameters params){
        UploadDb db=ShnasApp.from(this).uploads();long initialDone=db.activeDoneBytes(),total=Math.max(1,db.activeTotalBytes());setNotification(params,UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,initialDone,total,db.activeCount(),"준비 중",0,0,0,0,db.failed().size()),JOB_END_NOTIFICATION_POLICY_REMOVE);
        worker=new Thread(()->{
            UploadEngine engine=new UploadEngine(this,(done,all,remaining,current,currentDone,currentTotal,currentSpeed,overallSpeed)->{if(!UploadEngine.isCancellationRequested()){UploadDb live=ShnasApp.from(this).uploads();getSystemService(NotificationManager.class).notify(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,done,all,remaining,current,currentDone,currentTotal,currentSpeed,overallSpeed,live.failed().size()));}try{updateTransferredNetworkBytes(params,0,done);}catch(Exception ignored){}});
            engine.runPending();UploadScheduler.onEngineFinished(this);UploadNotifications.cancel(this);jobFinished(params,false);
        },"shnas-uidt");worker.start();return true;
    }
    @Override public boolean onStopJob(JobParameters params){boolean alreadyRequested=UploadEngine.isCancellationRequested();UploadEngine.requestCancel();if(worker!=null)worker.interrupt();if(!alreadyRequested)ShnasApp.from(this).uploads().requeueSystemInterrupted();else UploadNotifications.cancel(this);return !alreadyRequested;}
}
