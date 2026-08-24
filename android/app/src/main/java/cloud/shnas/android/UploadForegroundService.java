package cloud.shnas.android;

import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

public final class UploadForegroundService extends Service {
    private Thread worker;
    @Override public int onStartCommand(Intent intent,int flags,int startId){
        UploadDb db=ShnasApp.from(this).uploads();startForeground(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,db.activeDoneBytes(),Math.max(1,db.activeTotalBytes()),db.activeCount(),"준비 중",0,0,0,0,db.failed().size()));
        if(worker==null||!worker.isAlive()){worker=new Thread(()->{new UploadEngine(this,(done,total,remaining,current,currentDone,currentTotal,currentSpeed,overallSpeed)->{if(!UploadEngine.isCancellationRequested()){UploadDb live=ShnasApp.from(this).uploads();getSystemService(NotificationManager.class).notify(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,done,total,remaining,current,currentDone,currentTotal,currentSpeed,overallSpeed,live.failed().size()));}}).runPending();UploadScheduler.onEngineFinished(this);stopForeground(STOP_FOREGROUND_REMOVE);UploadNotifications.cancel(this);stopSelf();},"shnas-upload-fgs");worker.start();}
        // If Android reclaims the process while a transfer is active, the
        // database recovery path can put interrupted rows back in the queue
        // and redeliver this start request. Explicit stopService() calls still
        // prevent a restart.
        return START_REDELIVER_INTENT;
    }
    @Override public void onDestroy(){UploadEngine.requestCancel();if(worker!=null)worker.interrupt();super.onDestroy();}
    @Override public IBinder onBind(Intent intent){return null;}
}
