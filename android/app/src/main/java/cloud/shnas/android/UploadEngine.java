package cloud.shnas.android;

import android.content.Context;
import android.net.Uri;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.Semaphore;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.ConcurrentHashMap;

public final class UploadEngine {
    public interface Listener { void onChanged(long confirmedBytes, long totalBytes, int remainingFiles, String current, long currentDoneBytes, long currentTotalBytes, long currentSpeedBps, long overallSpeedBps); }
    private static final long NORMAL_PART = 8L * 1024 * 1024;
    private static final long OVERALL_SPEED_STALE_MS = 5_000L;
    private static final double OVERALL_SPEED_ALPHA = 0.25d;
    private static final long LIVE_PROGRESS_INTERVAL_MS = 250L;
    private static final AtomicBoolean RUNNING = new AtomicBoolean(false);
    private static final AtomicBoolean CANCELLED = new AtomicBoolean(false);
    private static volatile boolean RUNNING_AUTO;
    private static final ConcurrentHashMap<String, Thread> JOB_THREADS = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, ApiClient> JOB_APIS = new ConcurrentHashMap<>();
    private static volatile long latestOverallSpeedBps;
    private static volatile long latestOverallSpeedUpdated;

    private final Context context;
    private final ShnasApp app;
    private final UploadDb db;
    private final ApiClient api;
    private final SecureStore secure;
    private final Listener listener;
    private final Semaphore vaultSlots = new Semaphore(2);
    private final Set<String> trackedIds = ConcurrentHashMap.newKeySet();
    private long overallSampleDone = -1L;
    private long overallSampleAt;
    private double smoothedOverallSpeedBps;

    private static final class UploadCancelledException extends InterruptedException { }
    private static final class UploadPausedException extends InterruptedException { }

    /**
     * Bytes written to a request are not server-confirmed until the part
     * response arrives. Keep that transient amount separate from doneBytes so
     * cancel/retry can roll it back without ever claiming data was committed.
     */
    private static final class TransferSnapshot {
        final long liveBytes;
        final long speedBps;
        TransferSnapshot(long liveBytes, long speedBps) { this.liveBytes = liveBytes; this.speedBps = speedBps; }
    }

    private static final class TransferTelemetry {
        private final Map<Integer, Long> parts = new HashMap<>();
        private long sampleTotal = -1L;
        private long sampleAt;
        private long lastPublished;
        private double smoothedSpeed;

        synchronized TransferSnapshot update(int index, long bytes, long confirmed, boolean finish) {
            if (finish) parts.remove(index);
            else parts.put(index, Math.max(0L, bytes));
            long live = 0L;
            for (long value : parts.values()) live += Math.max(0L, value);
            long total = Math.max(0L, confirmed) + live;
            long now = System.currentTimeMillis();
            if (sampleTotal < 0L || total < sampleTotal || now - sampleAt > OVERALL_SPEED_STALE_MS) {
                sampleTotal = total;
                sampleAt = now;
                smoothedSpeed = 0D;
            } else if (now - sampleAt >= LIVE_PROGRESS_INTERVAL_MS) {
                long delta = total - sampleTotal;
                long elapsed = now - sampleAt;
                if (delta > 0L && elapsed > 0L) {
                    double instant = delta * 1000D / elapsed;
                    smoothedSpeed = smoothedSpeed > 0D
                            ? smoothedSpeed * (1D - OVERALL_SPEED_ALPHA) + instant * OVERALL_SPEED_ALPHA
                            : instant;
                }
                sampleTotal = total;
                sampleAt = now;
            }
            if (!finish && now - lastPublished < LIVE_PROGRESS_INTERVAL_MS) return null;
            lastPublished = now;
            return new TransferSnapshot(live, live > 0L ? Math.max(0L, Math.round(smoothedSpeed)) : 0L);
        }
    }

    public UploadEngine(Context context, Listener listener) {
        this.context = context.getApplicationContext();
        this.app = ShnasApp.from(context);
        this.db = app.uploads(); this.api = app.api(); this.secure = app.secure(); this.listener = listener;
    }

    public static boolean isRunning() { return RUNNING.get(); }
    public static boolean isAutoRunning() { return RUNNING.get() && RUNNING_AUTO; }
    public static boolean isCancellationRequested() { return CANCELLED.get(); }
    public static void requestCancelAuto() { if (isAutoRunning()) requestCancel(); }
    public static void requestCancel() {
        CANCELLED.set(true);
        for (String id : JOB_THREADS.keySet()) requestCancel(id);
    }
    public static void requestCancel(String id) {
        if (id == null) return;
        Thread thread = JOB_THREADS.get(id);
        ApiClient client = JOB_APIS.get(id);
        if (client != null) client.cancelThread(thread);
        if (thread != null) thread.interrupt();
    }
    public static long currentOverallSpeedBps() {
        long updated = latestOverallSpeedUpdated;
        return updated > 0 && System.currentTimeMillis() - updated <= OVERALL_SPEED_STALE_MS
                ? Math.max(0, latestOverallSpeedBps) : 0;
    }
    public static long currentOverallSpeedUpdated() { return latestOverallSpeedUpdated; }

    public void runPending() { runPending(false); }
    public void runPendingAuto() { runPending(true); }

    private void runPending(boolean autoOnly) {
        if (!RUNNING.compareAndSet(false, true)) return;
        RUNNING_AUTO = autoOnly;
        CANCELLED.set(false);
        overallSampleDone = -1L; overallSampleAt = 0L; smoothedOverallSpeedBps = 0;
        latestOverallSpeedBps = 0; latestOverallSpeedUpdated = System.currentTimeMillis();
        try {
            for (UploadDb.Job job : db.all()) if (isQueueState(job.state) && job.autoUpload == autoOnly) trackedIds.add(job.id);
            while (!CANCELLED.get()) {
                List<UploadDb.Job> jobs = autoOnly ? db.pendingAuto() : db.pendingManual();
                if (jobs.isEmpty()) break;
                ExecutorService files = Executors.newFixedThreadPool(3);
                ArrayList<Future<?>> futures = new ArrayList<>();
                for (UploadDb.Job job : jobs) {
                    trackedIds.add(job.id);
                    futures.add(files.submit(() -> {
                        if (CANCELLED.get()) return;
                        JOB_THREADS.put(job.id, Thread.currentThread());
                        boolean vault = "vault".equals(job.kind); boolean acquired=false;
                        try {
                            if (vault) { vaultSlots.acquire(); acquired=true; }
                            if (CANCELLED.get()) return;
                            if (db.isState(job.id,"revoked") || db.isState(job.id,"paused")) return;
                            JOB_APIS.put(job.id, api);
                            db.state(job.id, "uploading", ""); notifyChanged(job);
                            if (vault) uploadVault(job); else uploadNormal(job);
                        } catch (UploadCancelledException e) {
                            // UploadScheduler marks the row revoked and owns the
                            // idempotent remote cleanup/retry loop.  Do not issue
                            // a second DELETE from the worker while the request
                            // that is being cancelled may still be unwinding.
                            if (db.isState(job.id,"revoked")) db.cancel(job.id);
                        } catch (UploadPausedException e) {
                            if (db.isState(job.id,"paused")) db.paused(job.id);
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt(); if (!db.isState(job.id, "revoked") && !db.isState(job.id,"queued")) db.state(job.id, "paused", "");
                        } catch (Exception e) {
                            if (CANCELLED.get()) { if (!db.isState(job.id, "revoked") && !db.isState(job.id,"queued")) db.state(job.id, "paused", ""); }
                            else if (!db.isState(job.id, "revoked")) {
                                if (job.autoUpload && autoDeferred(e)) db.state(job.id, "offline", friendly(e));
                                else db.failed(job.id, friendly(e));
                            }
                        } finally {
                            JOB_THREADS.remove(job.id, Thread.currentThread());
                            JOB_APIS.remove(job.id, api);
                            if (acquired) vaultSlots.release(); notifyChanged(job);
                        }
                    }));
                }
                for (Future<?> f : futures) try { f.get(); } catch (Exception ignored) {}
                files.shutdownNow();
            }
        } finally {
            RUNNING_AUTO = false;
            RUNNING.set(false); notifyChanged(null);
        }
    }

    private static boolean isQueueState(String state) {
        return "queued".equals(state) || "uploading".equals(state) || "retrying".equals(state)
                || "verifying".equals(state) || "paused".equals(state);
    }

    private void uploadNormal(UploadDb.Job job) throws Exception {
        checkCancelled(job);
        String remoteId = job.remoteId, remoteUrl = job.remoteUrl;
        if (remoteId == null || remoteId.isEmpty()) {
            JSONObject body = new JSONObject();
            body.put("v",1); body.put("scope",job.scope); body.put("path",job.path); body.put("name",job.name);
            body.put("total_bytes",job.size); body.put("idempotency_key",job.id); body.put("part_size",NORMAL_PART);
            if (job.autoUpload) {
                body.put("media_sha256", job.sourceSha256);
                if (job.capturedAt > 0) body.put("media_captured_at", job.capturedAt);
                if (job.mime != null && !job.mime.isEmpty()) body.put("media_mime", job.mime);
            }
            if ("shared".equals(job.scope) && job.retainSeconds >= 60) body.put("retain_seconds", job.retainSeconds);
            JSONObject created = retryJson(() -> api.uploadPostJson("/api/v2/uploads/resumable", body), job);
            remoteId = created.getString("id"); remoteUrl = created.getString("upload_url");
            db.setRemote(job.id, remoteId, remoteUrl, NORMAL_PART); job.remoteId=remoteId; job.remoteUrl=remoteUrl;
        }
        if (remoteUrl == null || remoteUrl.isEmpty()) remoteUrl = "/api/v2/uploads/resumable/" + remoteId;
        JSONObject status = retryJson(() -> api.uploadGetJson("/api/v2/uploads/resumable/" + job.remoteId + "?parts=1"), job);
        if(status.optInt("v",0)!=1||!job.remoteId.equals(status.optString("id"))||status.optLong("total_bytes",-1)!=job.size)throw new IOException("invalid-upload-status");
        if ("complete".equals(status.optString("state"))) { checkCancelled(job); db.done(job.id); return; }
        long partSize = status.optLong("part_size", NORMAL_PART); if (partSize <= 0) throw new IOException("parallel upload session required");
        Set<Integer> received = intSet(status.optJSONArray("received_parts"));
        long durable=TransferChecks.confirmed(job.size,partSize,received);
        if(status.optJSONArray("received_parts")==null||status.getJSONArray("received_parts").length()!=received.size()||status.optLong("received_bytes",-1)!=durable)throw new IOException("invalid-upload-parts");
        AtomicLong confirmed = new AtomicLong(durable);
        db.progress(job.id, confirmed.get(), partSize); notifyChanged(job);
        int count=TransferChecks.partCount(job.size,partSize); ArrayList<Integer> missing=new ArrayList<>();
        for(int i=0;i<count;i++)if(!received.contains(i))missing.add(i);
        AtomicInteger cursor=new AtomicInteger(); TransferTelemetry telemetry=new TransferTelemetry(); ExecutorService parts=Executors.newFixedThreadPool(Math.min(2,Math.max(1,missing.size()))); ArrayList<Future<?>> futures=new ArrayList<>();
        final String finalRemoteUrl=remoteUrl; final long finalPartSize=partSize;
        for(int w=0;w<Math.min(2,Math.max(1,missing.size()));w++) futures.add(parts.submit(() -> {
            for(;;){int pos=cursor.getAndIncrement();if(pos>=missing.size())return null;int index=missing.get(pos);long start=index*finalPartSize,length=Math.min(finalPartSize,job.size-start);sendNormalPart(job,finalRemoteUrl,index,start,length,confirmed,finalPartSize,telemetry);}
        }));
        try { waitFutures(futures); } finally { parts.shutdownNow(); }
        checkCancelled(job); db.state(job.id,"verifying",""); notifyChanged(job);
        JSONObject complete = retryJson(() -> api.uploadPostJson("/api/v2/uploads/resumable/complete", new JSONObject().put("v",1).put("id",job.remoteId)), job);
        if(complete.optInt("v",0)!=1||!job.remoteId.equals(complete.optString("id"))||!"complete".equals(complete.optString("state")))throw new IOException(ShnasApp.text(R.string.error_reply));
        db.done(job.id);
    }

    private void sendNormalPart(UploadDb.Job job,String remoteUrl,int index,long start,long length,AtomicLong confirmed,long partSize,TransferTelemetry telemetry)throws Exception{
        int attempt=0;
        for(;;){checkCancelled(job);
            Map<String,String> headers=new HashMap<>();headers.put("Content-Range","bytes "+start+"-"+(start+length-1)+"/"+job.size);
            try(InputStream in=FileSource.openRange(context, Uri.parse(job.uri),start,length)){
                AtomicLong streamed=new AtomicLong();
                JSONObject receipt=api.uploadPutStream(remoteUrl+(remoteUrl.contains("?")?"&":"?")+"part="+index,in,length,headers,bytes->{
                    if(CANCELLED.get()||Thread.currentThread().isInterrupted())throw new IOException("upload-cancelled");
                    long live=streamed.addAndGet(bytes);publishTelemetry(job,telemetry,index,live,confirmed.get(),partSize,false);
                });
                if(receipt.optInt("v",0)!=1||!TransferChecks.receipt(job.remoteId,index,length,receipt.optString("id"),receipt.optInt("part",-1),receipt.optLong("size",-1)))throw new ApiException(502,"invalid-upload-receipt",ShnasApp.text(R.string.error_reply));
                long value=confirmed.addAndGet(length);publishTelemetry(job,telemetry,index,0L,Math.min(job.size,value),partSize,true);return;
            }catch(Exception e){
                publishTelemetry(job,telemetry,index,0L,confirmed.get(),partSize,true);
                // A cancelled request may surface as a normal I/O exception after
                // the HTTP connection is closed. Do not perform another network
                // reconciliation request in that case; the scheduler will clean
                // the resumable session asynchronously.
                checkCancelled(job);
                if(partPresentNormal(job.remoteId,index)) { long value=confirmed.addAndGet(length);publishTelemetry(job,telemetry,index,0L,Math.min(job.size,value),partSize,true);return; }
                if(++attempt>8||!retryable(e))throw e;retryPause(job,attempt,e);
            }
        }
    }

    private boolean partPresentNormal(String id,int index){try{return intSet(api.uploadGetJson("/api/v2/uploads/resumable/"+id+"?parts=1").optJSONArray("received_parts")).contains(index);}catch(Exception ignored){return false;}}

    private void uploadVault(UploadDb.Job job) throws Exception {
        checkCancelled(job); byte[] folderKey=secure.unseal(job.vaultKey); if(folderKey.length!=32)throw new SecurityException(ShnasApp.text(R.string.vault_key_failed));
        String itemId=job.remoteId; if(itemId==null||itemId.isEmpty()){itemId=UUID.randomUUID().toString();db.setRemoteId(job.id,itemId);job.remoteId=itemId;}
        VaultSession session=ensureVaultSession(job,folderKey,itemId);
        if("complete".equals(session.state)){checkCancelled(job);db.done(job.id);return;}
        long chunk=session.chunk;Set<Integer> received=session.received;AtomicLong confirmed=new AtomicLong(confirmedBytes(job.size,chunk,received));db.progress(job.id,confirmed.get(),chunk);notifyChanged(job);
        int count=(int)Math.max(1,(job.size+chunk-1)/chunk);ArrayList<Integer> missing=new ArrayList<>();for(int i=0;i<count;i++)if(!received.contains(i))missing.add(i);
        AtomicInteger cursor=new AtomicInteger(); TransferTelemetry telemetry=new TransferTelemetry();ExecutorService parts=Executors.newFixedThreadPool(Math.min(2,Math.max(1,missing.size())));ArrayList<Future<?>> futures=new ArrayList<>();
        for(int w=0;w<Math.min(2,Math.max(1,missing.size()));w++)futures.add(parts.submit(() -> {for(;;){int pos=cursor.getAndIncrement();if(pos>=missing.size())return null;int index=missing.get(pos);sendVaultPart(job,session.fileKey,index,chunk,confirmed,telemetry);}}));
        try { waitFutures(futures); } finally { parts.shutdownNow(); } checkCancelled(job);db.state(job.id,"verifying","");notifyChanged(job);
        JSONObject completed=retryJson(() -> api.uploadPostJson("/api/v2/vault/items/"+job.remoteId+"/complete",new JSONObject().put("v",1)), job);
        if(!"complete".equals(completed.optString("state")))throw new IOException(ShnasApp.text(R.string.error_reply));db.done(job.id);
    }

    private static final class VaultSession {String state;long chunk;Set<Integer> received;byte[] fileKey;VaultSession(String s,long c,Set<Integer> r,byte[] k){state=s;chunk=c;received=r;fileKey=k;}}

    private VaultSession ensureVaultSession(UploadDb.Job job,byte[] folderKey,String itemId)throws Exception{
        int attempt=0;
        for(;;){checkCancelled(job);
            try{
                JSONObject status=api.uploadGetJson("/api/v2/vault/items/"+itemId+"/upload-status");String state=status.optString("state");long chunk=status.optLong("chunk_size",VaultCrypto.CHUNK_BYTES);Set<Integer> received=intSet(status.optJSONArray("received_parts"));
                if("complete".equals(state))return new VaultSession(state,chunk,received,new byte[0]);
                JSONObject meta=VaultCrypto.decryptMetadata(status,folderKey);byte[] fileKey=VaultCrypto.decryptFileKey(meta,folderKey,itemId);return new VaultSession(state,chunk,received,fileKey);
            }catch(ApiException e){if(e.status!=404&&!(e.status==409&&"vault-item-expired".equals(e.code)))throw e;if(e.status==409&&"vault-item-expired".equals(e.code))throw e;}
            byte[] fileKey=VaultCrypto.randomKey();byte[] wrapped=VaultCrypto.encrypt(folderKey,fileKey,"filekey:"+itemId);JSONObject meta=VaultCrypto.newMetadata(job.name,job.mime,job.modified,wrapped);byte[] metaPayload=VaultCrypto.encrypt(folderKey,meta.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8),"meta:"+itemId);long chunk=VaultCrypto.CHUNK_BYTES;long count=Math.max(1,(job.size+chunk-1)/chunk);
            JSONObject body=new JSONObject();body.put("v",1).put("id",itemId).put("vault_id",job.vaultId).put("name_nonce",VaultCrypto.b64s(java.util.Arrays.copyOfRange(metaPayload,0,12))).put("name_ciphertext",VaultCrypto.b64s(java.util.Arrays.copyOfRange(metaPayload,12,metaPayload.length))).put("plaintext_size",job.size).put("chunk_size",chunk).put("chunk_count",count);
            try{JSONObject created=api.uploadPostJson("/api/v2/vault/items",body);db.setRemote(job.id,itemId,"/api/v2/vault/items/"+itemId,chunk);return new VaultSession(created.optString("state","uploading"),chunk,new HashSet<>(),fileKey);}
            catch(ApiException e){if(e.status==409&&"vault-item-conflict".equals(e.code)){continue;}if(++attempt>8||!retryable(e))throw e;retryPause(job,attempt,e);}
            catch(Exception e){if(++attempt>8||!retryable(e))throw e;retryPause(job,attempt,e);}
        }
    }

    private void sendVaultPart(UploadDb.Job job,byte[] fileKey,int index,long chunk,AtomicLong confirmed,TransferTelemetry telemetry)throws Exception{
        long start=index*chunk,plainLength=Math.min(chunk,job.size-start);byte[] plain;
        try(InputStream in=FileSource.openRange(context,Uri.parse(job.uri),start,plainLength)){plain=readExact(in,(int)plainLength);}byte[] payload=VaultCrypto.encrypt(fileKey,plain,"part:"+job.remoteId+":"+index+":"+job.size);java.util.Arrays.fill(plain,(byte)0);String hash=VaultCrypto.sha256Hex(payload);Map<String,String> headers=new HashMap<>();headers.put("X-SHNAS-Vault-Part-SHA256",hash);int attempt=0;
        for(;;){checkCancelled(job);try{AtomicLong streamed=new AtomicLong();api.uploadPutBytes("/api/v2/vault/items/"+job.remoteId+"?part="+index,payload,headers,bytes->{if(CANCELLED.get()||Thread.currentThread().isInterrupted())throw new IOException("upload-cancelled");long live=streamed.addAndGet(bytes);publishTelemetry(job,telemetry,index,live,confirmed.get(),chunk,false);});long value=confirmed.addAndGet(plainLength);publishTelemetry(job,telemetry,index,0L,Math.min(job.size,value),chunk,true);java.util.Arrays.fill(payload,(byte)0);return;}catch(Exception e){publishTelemetry(job,telemetry,index,0L,confirmed.get(),chunk,true);try{checkCancelled(job);}catch(InterruptedException stopped){java.util.Arrays.fill(payload,(byte)0);throw stopped;}if(partPresentVault(job.remoteId,index)){long value=confirmed.addAndGet(plainLength);publishTelemetry(job,telemetry,index,0L,Math.min(job.size,value),chunk,true);java.util.Arrays.fill(payload,(byte)0);return;}if(++attempt>8||!retryable(e)){java.util.Arrays.fill(payload,(byte)0);throw e;}retryPause(job,attempt,e);}}
    }
    private boolean partPresentVault(String id,int index){try{return intSet(api.uploadGetJson("/api/v2/vault/items/"+id+"/upload-status").optJSONArray("received_parts")).contains(index);}catch(Exception ignored){return false;}}

    private interface JsonCall{JSONObject call()throws Exception;}
    private JSONObject retryJson(JsonCall call,UploadDb.Job job)throws Exception{int attempt=0;for(;;){checkCancelled(job);try{return call.call();}catch(Exception e){if(++attempt>8||!retryable(e))throw e;db.retrying(job.id,ShnasApp.text(R.string.upload_attempt, attempt));notifyChanged(job);sleepBackoff(job,attempt,e);checkCancelled(job);db.state(job.id,"uploading","");}}}
    private void retryPause(UploadDb.Job job,int attempt,Exception e)throws Exception{db.retrying(job.id,ShnasApp.text(R.string.upload_attempt_network, attempt));notifyChanged(job);sleepBackoff(job,attempt,e);checkCancelled(job);db.state(job.id,"uploading","");}
    private void sleepBackoff(UploadDb.Job job,int attempt,Exception error)throws Exception{long requested=error instanceof ApiException?((ApiException)error).retryAfterMillis:0L;if(requested>60_000L)throw error;long millis=Math.max(requested,Math.min(15_000L,750L*(1L<<Math.min(5,attempt-1))));long until=android.os.SystemClock.elapsedRealtime()+millis;for(;;){checkCancelled(job);long left=until-android.os.SystemClock.elapsedRealtime();if(left<=0)return;Thread.sleep(Math.min(200L,left));}}
    private static boolean retryable(Exception e){if(e instanceof ApiException){int s=((ApiException)e).status;return s==408||s==425||s==429||s==499||s==500||s==502||s==503||s==504||(s>=520&&s<=524)||"upload-part-busy".equals(((ApiException)e).code)||"vault-part-busy".equals(((ApiException)e).code)||"upload-session-not-ready".equals(((ApiException)e).code);}return e instanceof IOException;}
    private static boolean autoDeferred(Exception e){if(retryable(e))return true;if(e instanceof ApiException){int status=((ApiException)e).status;return status==401||status==403;}return false;}
    private void publishTelemetry(UploadDb.Job job,TransferTelemetry telemetry,int index,long live,long confirmed,long partSize,boolean finish){
        TransferSnapshot snapshot=telemetry.update(index,live,confirmed,finish);
        if(snapshot!=null) { db.liveProgress(job.id,confirmed,snapshot.liveBytes,snapshot.speedBps,partSize); notifyChanged(job); }
    }
    private static String friendly(Exception e){if(e instanceof ApiException)return ((ApiException)e).code+" (HTTP "+((ApiException)e).status+")";String m=e.getMessage();return m==null||m.isEmpty()?e.getClass().getSimpleName():m;}
    private static Set<Integer> intSet(JSONArray array){HashSet<Integer>s=new HashSet<>();if(array!=null)for(int i=0;i<array.length();i++)s.add(array.optInt(i,-1));s.remove(-1);return s;}
    private static long confirmedBytes(long total,long part,Set<Integer>parts){long sum=0;for(int i:parts){long start=(long)i*part;if(start<total)sum+=Math.min(part,total-start);}return Math.min(total,sum);}
    private static byte[] readExact(InputStream in,int length)throws IOException{ByteArrayOutputStream out=new ByteArrayOutputStream(length);byte[] b=new byte[Math.min(256*1024,Math.max(1,length))];int left=length;while(left>0){int n=in.read(b,0,Math.min(b.length,left));if(n<0)throw new IOException(ShnasApp.text(R.string.upload_file_ended));out.write(b,0,n);left-=n;}return out.toByteArray();}
    private static void waitFutures(List<Future<?>> futures)throws Exception{for(Future<?>f:futures)try{f.get();}catch(java.util.concurrent.ExecutionException e){Throwable c=e.getCause();if(c instanceof Exception)throw(Exception)c;throw new RuntimeException(c);}}
    private void checkCancelled(UploadDb.Job job)throws InterruptedException{
        if (job != null) {
            if (db.isState(job.id,"revoked")) throw new UploadCancelledException();
            if (db.isState(job.id,"paused")) throw new UploadPausedException();
        }
        if(CANCELLED.get()||Thread.currentThread().isInterrupted())throw new InterruptedException("cancelled");
    }
    private synchronized void notifyChanged(UploadDb.Job currentJob){
        if(listener==null)return;
        if(currentJob!=null)trackedIds.add(currentJob.id);
        List<UploadDb.Job> all=db.all();long total=0,done=0;int remaining=0;long now=System.currentTimeMillis();
        for(UploadDb.Job j:all){
            if(!trackedIds.contains(j.id)||"revoked".equals(j.state))continue;
            total+=j.size;done+=j.effectiveDoneBytes();
            if(!"done".equals(j.state)&&!"failed".equals(j.state))remaining++;
        }
        if(overallSampleDone<0||done<overallSampleDone){overallSampleDone=done;overallSampleAt=now;smoothedOverallSpeedBps=0;}
        else if(now-overallSampleAt>OVERALL_SPEED_STALE_MS){overallSampleDone=done;overallSampleAt=now;smoothedOverallSpeedBps=0;}
        else if(done>overallSampleDone){long elapsed=now-overallSampleAt;if(elapsed>=250){double instant=(double)(done-overallSampleDone)*1000d/elapsed;smoothedOverallSpeedBps=smoothedOverallSpeedBps>0?smoothedOverallSpeedBps*(1-OVERALL_SPEED_ALPHA)+instant*OVERALL_SPEED_ALPHA:instant;overallSampleDone=done;overallSampleAt=now;}}
        if(remaining<=0)smoothedOverallSpeedBps=0;
        long overallSpeed=Math.max(0,Math.round(smoothedOverallSpeedBps));
        latestOverallSpeedBps=overallSpeed;latestOverallSpeedUpdated=now;
        UploadDb.Job live=currentJob==null?null:db.get(currentJob.id);
        long currentDone=live==null?0:live.effectiveDoneBytes(),currentTotal=live==null?0:live.size,currentSpeed=0;
        if(live!=null&&"uploading".equals(live.state)&&live.speedBps>0&&live.speedUpdated>0&&now-live.speedUpdated<=20_000L)currentSpeed=live.speedBps;
        listener.onChanged(done,total,remaining,live==null?"":live.name,currentDone,currentTotal,currentSpeed,overallSpeed);
    }
}
