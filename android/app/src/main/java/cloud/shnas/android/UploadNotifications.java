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
        String currentLabel=current==null||current.isEmpty()?"":current;
        int currentPercent=currentTotal<=0?0:(int)Math.min(100,Math.max(0,currentDone)*100/currentTotal);
        String remainingFiles=remaining>0?" · 남은 파일 "+remaining+"개":"";
        String overall="전체 "+overallPercent+"% · "+Ui.bytes(safeDone)+" / "+Ui.bytes(safeTotal)+remainingFiles;
        String speed=overallSpeed>0?" · "+rate(overallSpeed)+"/s":"";
        String eta=remaining>0?(etaSeconds>0?" · 남은 시간 "+formatEta(etaSeconds):" · 남은 시간 계산 중"):"";
        String currentSpeedText=currentSpeed>0?" · "+rate(currentSpeed)+"/s":" · 속도 계산 중";
        String currentText=currentLabel.isEmpty()?"":" · 현재 "+currentLabel+(currentTotal>0?" "+currentPercent+"%":"")+currentSpeedText;
        String failure=failed>0?" · 실패 "+failed+"개":"";
        String title=remaining>0?"shNAS 업로드 중 · 전체 "+overallPercent+"% · 남은 파일 "+remaining+"개":failed>0?"shNAS 업로드 실패 "+failed+"개":"shNAS 업로드 완료";
        String text=remaining>0?overall+failure+speed+eta+currentText:overall+failure;
        Notification.Builder b=new Notification.Builder(context,ShnasApp.UPLOAD_CHANNEL_ID).setSmallIcon(android.R.drawable.stat_sys_upload).setContentTitle(title).setContentText(text).setStyle(new Notification.BigTextStyle().bigText(text)).setOnlyAlertOnce(true).setOngoing(remaining>0).setContentIntent(content).setCategory(Notification.CATEGORY_PROGRESS).setVisibility(Notification.VISIBILITY_PRIVATE);
        if(safeTotal>0)b.setProgress(100,overallPercent,false);else b.setProgress(0,0,true);
        if(remaining>0){b.addAction(new Notification.Action.Builder(null,"일시중지",pausePi).build());b.addAction(new Notification.Action.Builder(null,"취소",cancelPi).build());}
        return b.build();
    }

    private static String formatEta(long seconds){
        long value=Math.max(1,seconds);
        if(value<60)return value+"초";
        long minutes=(value+59)/60;
        if(minutes<60)return minutes+"분";
        long hours=minutes/60,rest=minutes%60;
        return rest==0?hours+"시간":hours+"시간 "+rest+"분";
    }

    // Keep the rate text byte-for-byte compatible with web/app.js: fmt().
    private static String rate(long value){
        if(value<1024)return value+" B";
        double n=value;String[] units={"KB","MB","GB","TB","PB"};int index=0;
        while(n>=1024&&index<units.length-1){n/=1024.0;index++;}
        return String.format(java.util.Locale.US,"%.1f %s",n,units[index]);
    }
}
