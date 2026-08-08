package cloud.shnas.android;

import android.app.Notification;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;

public final class UploadNotifications {
    public static final int NOTIFICATION_ID = 0x53484e;
    private UploadNotifications() {}

    public static Notification build(Context context,long done,long total,int remaining,String current){
        Intent open=new Intent(context,UploadQueueActivity.class);PendingIntent content=PendingIntent.getActivity(context,10,open,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        Intent pause=new Intent(context,UploadActionReceiver.class).setAction(UploadActionReceiver.ACTION_PAUSE_ALL);PendingIntent pausePi=PendingIntent.getBroadcast(context,11,pause,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        int percent=total<=0?0:(int)Math.min(100,done*100/total);String title=remaining>0?"shNAS 업로드 중 · "+remaining+"개 남음":"shNAS 업로드 완료";String text=(current==null||current.isEmpty()?"":current+" · ")+Ui.bytes(done)+" / "+Ui.bytes(total);
        Notification.Builder b=new Notification.Builder(context,ShnasApp.UPLOAD_CHANNEL_ID).setSmallIcon(android.R.drawable.stat_sys_upload).setContentTitle(title).setContentText(text).setOnlyAlertOnce(true).setOngoing(remaining>0).setContentIntent(content).setCategory(Notification.CATEGORY_PROGRESS).setVisibility(Notification.VISIBILITY_PRIVATE);
        if(total>0)b.setProgress(100,percent,false);else b.setProgress(0,0,true);if(remaining>0)b.addAction(new Notification.Action.Builder(null,"일시중지",pausePi).build());return b.build();
    }
}
