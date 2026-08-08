package cloud.shnas.android;

import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

public final class UploadForegroundService extends Service {
    private Thread worker;
    @Override public int onStartCommand(Intent intent,int flags,int startId){
        UploadDb db=ShnasApp.from(this).uploads();startForeground(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,0,Math.max(1,db.pendingBytes()),db.activeCount(),"준비 중"));
        if(worker==null||!worker.isAlive()){worker=new Thread(()->{new UploadEngine(this,(done,total,remaining,current)->getSystemService(NotificationManager.class).notify(UploadNotifications.NOTIFICATION_ID,UploadNotifications.build(this,done,total,remaining,current))).runPending();stopForeground(STOP_FOREGROUND_REMOVE);stopSelf();},"shnas-upload-fgs");worker.start();}
        return START_NOT_STICKY;
    }
    @Override public void onDestroy(){UploadEngine.requestCancel();if(worker!=null)worker.interrupt();super.onDestroy();}
    @Override public IBinder onBind(Intent intent){return null;}
}
