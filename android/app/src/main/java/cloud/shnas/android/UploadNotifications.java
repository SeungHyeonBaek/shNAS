package cloud.shnas.android;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;

public final class UploadNotifications {
    public static final int NOTIFICATION_ID = 0x53484e;
    private UploadNotifications() {}

    public static void cancel(Context context) {
        NotificationManager manager=context.getApplicationContext().getSystemService(NotificationManager.class);
        if(manager!=null)manager.cancel(NOTIFICATION_ID);
    }

    public static Notification build(Context context,long done,long total,int remaining,String current,long currentDone,long currentTotal,long currentSpeed,long overallSpeedBps){
        return build(context,done,total,remaining,current,currentDone,currentTotal,currentSpeed,overallSpeedBps,0);
    }

    public static Notification build(Context context,long done,long total,int remaining,String current,long currentDone,long currentTotal,long currentSpeed,long overallSpeedBps,int failed){
        Intent open=new Intent(context,UploadQueueActivity.class);PendingIntent content=PendingIntent.getActivity(context,10,open,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        Intent pause=new Intent(context,UploadActionReceiver.class).setAction(UploadActionReceiver.ACTION_PAUSE_ALL);PendingIntent pausePi=PendingIntent.getBroadcast(context,11,pause,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        Intent cancel=new Intent(context,UploadActionReceiver.class).setAction(UploadActionReceiver.ACTION_CANCEL_ALL);PendingIntent cancelPi=PendingIntent.getBroadcast(context,12,cancel,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        long safeTotal=Math.max(0,total),safeDone=Math.max(0,Math.min(safeTotal,done)),remainingBytes=Math.max(0,safeTotal-safeDone);
        int overallPercent=safeTotal<=0?(remaining>0?0:100):(int)Math.min(100,safeDone*100/safeTotal);
        long overallSpeed=Math.max(0,overallSpeedBps),etaSeconds=overallSpeed>0&&remainingBytes>0?(long)Math.ceil((double)remainingBytes/overallSpeed):0;
        String files=Ui.files(context,remaining);
        String title=remaining>0?context.getString(R.string.notify_uploading,overallPercent,files):failed>0?context.getString(R.string.notify_failed,failed):context.getString(R.string.notify_done);
        String text=context.getString(R.string.notify_bytes,Ui.bytes(safeDone),Ui.bytes(safeTotal));
        if(remaining>0){
            text+=overallSpeed>0?" · "+Ui.bytes(overallSpeed)+"/s":" · "+context.getString(R.string.notify_calculating);
            if(etaSeconds>0)text+=" · "+context.getString(R.string.notify_eta,Ui.eta(context,etaSeconds));
            if(failed>0)text+=" · "+context.getString(R.string.queue_failed,failed);
            if(current!=null&&!current.isEmpty())text+="\n"+current+(currentTotal>0?" "+(int)Math.min(100,Math.max(0,currentDone)*100/currentTotal)+"%":"");
        }
        Notification.Builder b=new Notification.Builder(context,ShnasApp.UPLOAD_CHANNEL_ID).setSmallIcon(android.R.drawable.stat_sys_upload).setContentTitle(title).setContentText(text).setStyle(new Notification.BigTextStyle().bigText(text)).setOnlyAlertOnce(true).setOngoing(remaining>0).setContentIntent(content).setCategory(Notification.CATEGORY_PROGRESS).setVisibility(Notification.VISIBILITY_PRIVATE);
        if(safeTotal>0)b.setProgress(100,overallPercent,false);else b.setProgress(0,0,true);
        if(remaining>0){b.addAction(new Notification.Action.Builder(null,context.getString(R.string.pause),pausePi).build());b.addAction(new Notification.Action.Builder(null,context.getString(R.string.queue_cancel_all),cancelPi).build());}
        return b.build();
    }
}
