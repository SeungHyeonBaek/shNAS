package cloud.shnas.android;

import android.app.job.JobInfo;
import android.app.job.JobScheduler;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import org.json.JSONObject;

import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

public final class UploadScheduler {
    public static final int JOB_ID = 0x53484e;
    private static final String TAG = "ShnasUploadCleanup";
    private static final AtomicBoolean CLEANUP_RUNNING = new AtomicBoolean(false);
    private static final AtomicBoolean CLEANUP_REQUESTED = new AtomicBoolean(false);
    private static final AtomicBoolean SCHEDULE_AFTER_ENGINE = new AtomicBoolean(false);
    private static final Handler CLEANUP_HANDLER = new Handler(Looper.getMainLooper());
    private static final long CLEANUP_ENGINE_WAIT_MS = 15_000L;
    private UploadScheduler() {}

    public static boolean scheduleFromForeground(Context context){
        Context app=context.getApplicationContext();UploadDb db=ShnasApp.from(app).uploads();
        // A service can be recreated while the process (and its SQLite queue)
        // survives. In that case an old `uploading` row would not be returned
        // by UploadEngine.pending(), leaving the transfer permanently stuck.
        // Only recover when no engine is running; explicit paused/revoked rows
        // are intentionally left untouched by recoverInterrupted().
        if(!UploadEngine.isRunning())db.recoverInterrupted();
        if(db.activeCount()==0){SCHEDULE_AFTER_ENGINE.set(false);return true;}if(UploadEngine.isRunning()){SCHEDULE_AFTER_ENGINE.set(true);return true;}
        if(Build.VERSION.SDK_INT>=34){
            JobInfo info=new JobInfo.Builder(JOB_ID,new ComponentName(app,UploadJobService.class)).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).setEstimatedNetworkBytes(0,Math.max(1,db.pendingBytes())).setUserInitiated(true).build();
            int result=app.getSystemService(JobScheduler.class).schedule(info);return result==JobScheduler.RESULT_SUCCESS;
        }
        Intent intent=new Intent(app,UploadForegroundService.class);app.startForegroundService(intent);return true;
    }

    public static void cancelSystemWork(Context context){Context app=context.getApplicationContext();SCHEDULE_AFTER_ENGINE.set(false);UploadEngine.requestCancel();app.getSystemService(JobScheduler.class).cancel(JOB_ID);app.stopService(new Intent(app,UploadForegroundService.class));UploadNotifications.cancel(app);}
    public static void pauseAll(Context context){Context app=context.getApplicationContext();cancelSystemWork(app);ShnasApp.from(app).uploads().pauseAllActive();}
    public static void cancelAll(Context context){Context app=context.getApplicationContext();ShnasApp.from(app).uploads().cancelAllActive();cancelSystemWork(app);reconcileRemoteCleanup(app);}
    public static boolean pauseOne(Context context,String id){
        Context app=context.getApplicationContext();
        if(id==null||id.isEmpty())return false;
        UploadDb db=ShnasApp.from(app).uploads();UploadDb.Job job=db.get(id);
        if(job==null||"done".equals(job.state)||"failed".equals(job.state)||"revoked".equals(job.state))return false;
        if("paused".equals(job.state))return true;
        db.paused(id);UploadEngine.requestCancel(id);
        if(db.activeCount()==0)cancelSystemWork(app);
        return true;
    }
    public static boolean cancelOne(Context context,String id){
        Context app=context.getApplicationContext();if(id==null||id.isEmpty())return false;UploadDb db=ShnasApp.from(app).uploads();UploadDb.Job job=db.get(id);
        if(job==null)return false;if("done".equals(job.state))return false;
        db.cancel(id);UploadEngine.requestCancel(id);reconcileRemoteCleanup(app);
        if(db.activeCount()==0)cancelSystemWork(app);
        return true;
    }
    public static boolean removeFailed(Context context,String id){
        Context app=context.getApplicationContext();if(id==null||id.isEmpty())return false;
        UploadDb db=ShnasApp.from(app).uploads();UploadDb.Job job=db.get(id);
        if(job==null)return true;if(!"failed".equals(job.state)&&!"expired".equals(job.state)&&!"revoked".equals(job.state))return false;
        if(!"revoked".equals(job.state))db.cancel(id);reconcileRemoteCleanup(app);return true;
    }
    public static int clearFailed(Context context){
        Context app=context.getApplicationContext();UploadDb db=ShnasApp.from(app).uploads();List<UploadDb.Job> jobs=db.failed();
        if(jobs.isEmpty())return 0;
        for(UploadDb.Job job:jobs)db.cancel(job.id);reconcileRemoteCleanup(app);
        return jobs.size();
    }
    public static void reconcileRemoteCleanup(Context context){
        Context app=context.getApplicationContext();
        CLEANUP_REQUESTED.set(true);
        if(!CLEANUP_RUNNING.compareAndSet(false,true))return;
        new Thread(()->{
            boolean retryLater=false;
            try{
                UploadDb db=ShnasApp.from(app).uploads();
                // A cancel can mark the row immediately while the worker is
                // still unwinding a blocking HTTP request. Do not delete the
                // remote session underneath that request; doing so can leave
                // a committed part, a transient 409, or a quota reservation
                // that looks stuck until the next maintenance sweep.
                long deadline=System.currentTimeMillis()+CLEANUP_ENGINE_WAIT_MS;
                while(UploadEngine.isRunning()&&System.currentTimeMillis()<deadline){
                    try{Thread.sleep(100L);}catch(InterruptedException e){Thread.currentThread().interrupt();retryLater=true;break;}
                }
                if(UploadEngine.isRunning())retryLater=true;
                if(retryLater)return;
                for(int round=0;round<3;round++){
                    CLEANUP_REQUESTED.set(false);
                    List<UploadDb.Job> pending=db.cleanupPending();
                    if(pending.isEmpty())break;
                    boolean failed=false;
                    for(UploadDb.Job job:pending){
                        if(deleteRemoteWithRetry(app,job)){db.delete(job.id);Log.d(TAG,"remote cleanup complete id="+job.id);}
                        else{failed=true;Log.w(TAG,"remote cleanup pending id="+job.id);}
                    }
                    if(!failed&&db.cleanupPending().isEmpty()&&!CLEANUP_REQUESTED.get())break;
                    if(failed){retryLater=true;break;}
                }
                if(!db.cleanupPending().isEmpty())retryLater=true;
            }finally{
                CLEANUP_RUNNING.set(false);
                if(retryLater||CLEANUP_REQUESTED.get())CLEANUP_HANDLER.postDelayed(()->reconcileRemoteCleanup(app),30_000L);
            }
        },"shnas-remote-cleanup").start();
    }
    private static boolean isActiveState(String state){return "queued".equals(state)||"uploading".equals(state)||"retrying".equals(state)||"verifying".equals(state)||"paused".equals(state)||"offline".equals(state);}
    private static boolean deleteRemoteWithRetry(Context app,UploadDb.Job job){
        for(int attempt=0;attempt<3;attempt++){
            if(deleteRemote(app,job))return true;
            if(attempt<2)try{Thread.sleep(750L*(attempt+1));}catch(InterruptedException e){Thread.currentThread().interrupt();return false;}
        }
        return false;
    }
    private static boolean deleteRemote(Context app,UploadDb.Job job){
        if(job==null)return true;
        try{
            String remoteId=job.remoteId;
            if(!"vault".equals(job.kind)&& (remoteId==null||remoteId.isEmpty())){
                // The POST response can be lost after the server commits a
                // session. Android uses the local job id as its idempotency
                // key, so recover the remote id before cleanup.
                JSONObject found=ShnasApp.from(app).api().uploadGetJson("/api/v2/uploads/resumable?idempotency_key="+Uri.encode(job.id));
                if(!found.optBoolean("found",false))return true;
                remoteId=found.optString("id","");
                if("complete".equals(found.optString("state")))return true;
            }
            if(remoteId==null||remoteId.isEmpty())return true;
            if("vault".equals(job.kind))ShnasApp.from(app).api().uploadDeleteJson("/api/v2/vault/items/"+remoteId);
            else ShnasApp.from(app).api().uploadDeleteJson("/api/v2/uploads/resumable/"+remoteId);
            return true;
        }catch(ApiException e){
            // The server's maintenance sweep can win the race with this
            // client-side cleanup.  In that case DELETE is reported as a
            // domain-level "not found" (HTTP 400), not HTTP 404.  Keeping the
            // local row revoked forever makes the failure queue look stuck
            // even though the remote staging bytes are already gone.
            if(e.status==404||"upload-session-not-found".equals(e.code)||"vault-item-not-found".equals(e.code))return true;
            Log.w(TAG,"remote delete failed id="+job.id+" code="+e.code+" status="+e.status);return false;
        }catch(Exception e){Log.w(TAG,"remote delete failed id="+job.id,e);return false;}
    }
    public static boolean resumeOne(Context context,String id){Context app=context.getApplicationContext();if(id==null||id.isEmpty())return false;UploadDb db=ShnasApp.from(app).uploads();UploadDb.Job job=db.get(id);if(job==null||"done".equals(job.state)||"revoked".equals(job.state))return false;db.resume(id);return scheduleFromForeground(app);}
    public static boolean resumeAllFromForeground(Context context){ShnasApp.from(context).uploads().resumeAllPaused();return scheduleFromForeground(context);}

    /**
     * A resume/cancel action can arrive while the previous worker is still
     * unwinding.  Starting work is deliberately deferred until the old
     * foreground service/UIDT job has returned; otherwise isRunning() makes
     * the new queue look scheduled while no worker will ever pick it up.
     */
    public static void onEngineFinished(Context context){
        Context app=context.getApplicationContext();
        reconcileRemoteCleanup(app);
        if(!SCHEDULE_AFTER_ENGINE.getAndSet(false)&&ShnasApp.from(app).uploads().activeCount()==0)return;
        CLEANUP_HANDLER.postDelayed(()->{
            if(!UploadEngine.isRunning()&&ShnasApp.from(app).uploads().activeCount()>0)scheduleFromForeground(app);
        },250L);
    }
}
