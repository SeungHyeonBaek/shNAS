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

public final class UploadEngine {
    public interface Listener { void onChanged(long confirmedBytes, long totalBytes, int remainingFiles, String current); }
    private static final long NORMAL_PART = 8L * 1024 * 1024;
    private static final AtomicBoolean RUNNING = new AtomicBoolean(false);
    private static final AtomicBoolean CANCELLED = new AtomicBoolean(false);

    private final Context context;
    private final ShnasApp app;
    private final UploadDb db;
    private final ApiClient api;
    private final SecureStore secure;
    private final Listener listener;
    private final Semaphore vaultSlots = new Semaphore(2);

    public UploadEngine(Context context, Listener listener) {
        this.context = context.getApplicationContext();
        this.app = ShnasApp.from(context);
        this.db = app.uploads(); this.api = app.api(); this.secure = app.secure(); this.listener = listener;
    }

    public static boolean isRunning() { return RUNNING.get(); }
    public static void requestCancel() { CANCELLED.set(true); }

    public void runPending() {
        if (!RUNNING.compareAndSet(false, true)) return;
        CANCELLED.set(false);
        try {
            while (!CANCELLED.get()) {
                List<UploadDb.Job> jobs = db.pending();
                if (jobs.isEmpty()) break;
                ExecutorService files = Executors.newFixedThreadPool(3);
                ArrayList<Future<?>> futures = new ArrayList<>();
                for (UploadDb.Job job : jobs) {
                    futures.add(files.submit(() -> {
                        if (CANCELLED.get()) return;
                        boolean vault = "vault".equals(job.kind); boolean acquired=false;
                        try {
                            if (vault) { vaultSlots.acquire(); acquired=true; }
                            if (CANCELLED.get()) return;
                            db.state(job.id, "uploading", ""); notifyChanged(job.name);
                            if (vault) uploadVault(job); else uploadNormal(job);
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt(); db.state(job.id, "paused", "");
                        } catch (Exception e) {
                            if (CANCELLED.get()) db.state(job.id, "paused", ""); else db.failed(job.id, friendly(e));
                        } finally {
                            if (acquired) vaultSlots.release(); notifyChanged(job.name);
                        }
                    }));
                }
                for (Future<?> f : futures) try { f.get(); } catch (Exception ignored) {}
                files.shutdownNow();
            }
        } finally {
            RUNNING.set(false); notifyChanged("");
        }
    }

    private void uploadNormal(UploadDb.Job job) throws Exception {
        checkCancelled();
        String remoteId = job.remoteId, remoteUrl = job.remoteUrl;
        if (remoteId == null || remoteId.isEmpty()) {
            JSONObject body = new JSONObject();
            body.put("v",1); body.put("scope",job.scope); body.put("path",job.path); body.put("name",job.name);
            body.put("total_bytes",job.size); body.put("idempotency_key",job.id); body.put("part_size",NORMAL_PART);
            if ("shared".equals(job.scope) && job.retainSeconds >= 60) body.put("retain_seconds", job.retainSeconds);
            JSONObject created = retryJson(() -> api.uploadPostJson("/api/v2/uploads/resumable", body), job, "업로드 세션 생성");
            remoteId = created.getString("id"); remoteUrl = created.getString("upload_url");
            db.setRemote(job.id, remoteId, remoteUrl, NORMAL_PART); job.remoteId=remoteId; job.remoteUrl=remoteUrl;
        }
        if (remoteUrl == null || remoteUrl.isEmpty()) remoteUrl = "/api/v2/uploads/resumable/" + remoteId;
        JSONObject status = retryJson(() -> api.uploadGetJson("/api/v2/uploads/resumable/" + job.remoteId + "?parts=1"), job, "업로드 상태 확인");
        if ("complete".equals(status.optString("state"))) { db.done(job.id); return; }
        long partSize = status.optLong("part_size", NORMAL_PART); if (partSize <= 0) throw new IOException("parallel upload session required");
        Set<Integer> received = intSet(status.optJSONArray("received_parts"));
        AtomicLong confirmed = new AtomicLong(confirmedBytes(job.size, partSize, received));
        db.progress(job.id, confirmed.get(), partSize); notifyChanged(job.name);
        int count=(int)Math.max(1,(job.size+partSize-1)/partSize); ArrayList<Integer> missing=new ArrayList<>();
        for(int i=0;i<count;i++)if(!received.contains(i))missing.add(i);
        AtomicInteger cursor=new AtomicInteger(); ExecutorService parts=Executors.newFixedThreadPool(Math.min(2,Math.max(1,missing.size()))); ArrayList<Future<?>> futures=new ArrayList<>();
        final String finalRemoteUrl=remoteUrl; final long finalPartSize=partSize;
        for(int w=0;w<Math.min(2,Math.max(1,missing.size()));w++) futures.add(parts.submit(() -> {
            for(;;){int pos=cursor.getAndIncrement();if(pos>=missing.size())return null;int index=missing.get(pos);long start=index*finalPartSize,length=Math.min(finalPartSize,job.size-start);sendNormalPart(job,finalRemoteUrl,index,start,length,confirmed,finalPartSize);}
        }));
        waitFutures(futures); parts.shutdownNow();
        checkCancelled(); db.state(job.id,"verifying",""); notifyChanged(job.name);
        JSONObject complete = retryJson(() -> api.uploadPostJson("/api/v2/uploads/resumable/complete", new JSONObject().put("v",1).put("id",job.remoteId)), job, "파일 게시");
        if(!"complete".equals(complete.optString("state")))throw new IOException("완료 응답이 올바르지 않습니다.");
        db.done(job.id);
    }

    private void sendNormalPart(UploadDb.Job job,String remoteUrl,int index,long start,long length,AtomicLong confirmed,long partSize)throws Exception{
        int attempt=0;
        for(;;){checkCancelled();
            Map<String,String> headers=new HashMap<>();headers.put("Content-Range","bytes "+start+"-"+(start+length-1)+"/"+job.size);
            try(InputStream in=FileSource.openRange(context, Uri.parse(job.uri),start,length)){
                api.uploadPutStream(remoteUrl+(remoteUrl.contains("?")?"&":"?")+"part="+index,in,length,headers,null);
                long value=confirmed.addAndGet(length);db.progress(job.id,Math.min(job.size,value),partSize);notifyChanged(job.name);return;
            }catch(Exception e){
                if(partPresentNormal(job.remoteId,index)) { long value=confirmed.addAndGet(length);db.progress(job.id,Math.min(job.size,value),partSize);notifyChanged(job.name);return; }
                if(++attempt>8||!retryable(e))throw e;retryPause(job,attempt,e);
            }
        }
    }

    private boolean partPresentNormal(String id,int index){try{return intSet(api.uploadGetJson("/api/v2/uploads/resumable/"+id+"?parts=1").optJSONArray("received_parts")).contains(index);}catch(Exception ignored){return false;}}

    private void uploadVault(UploadDb.Job job) throws Exception {
        checkCancelled(); byte[] folderKey=secure.unseal(job.vaultKey); if(folderKey.length!=32)throw new SecurityException("보안 폴더 키를 복원할 수 없습니다.");
        String itemId=job.remoteId; if(itemId==null||itemId.isEmpty()){itemId=UUID.randomUUID().toString();db.setRemoteId(job.id,itemId);job.remoteId=itemId;}
        VaultSession session=ensureVaultSession(job,folderKey,itemId);
        if("complete".equals(session.state)){db.done(job.id);return;}
        long chunk=session.chunk;Set<Integer> received=session.received;AtomicLong confirmed=new AtomicLong(confirmedBytes(job.size,chunk,received));db.progress(job.id,confirmed.get(),chunk);notifyChanged(job.name);
        int count=(int)Math.max(1,(job.size+chunk-1)/chunk);ArrayList<Integer> missing=new ArrayList<>();for(int i=0;i<count;i++)if(!received.contains(i))missing.add(i);
        AtomicInteger cursor=new AtomicInteger();ExecutorService parts=Executors.newFixedThreadPool(Math.min(2,Math.max(1,missing.size())));ArrayList<Future<?>> futures=new ArrayList<>();
        for(int w=0;w<Math.min(2,Math.max(1,missing.size()));w++)futures.add(parts.submit(() -> {for(;;){int pos=cursor.getAndIncrement();if(pos>=missing.size())return null;int index=missing.get(pos);sendVaultPart(job,session.fileKey,index,chunk,confirmed);}}));
        waitFutures(futures);parts.shutdownNow();checkCancelled();db.state(job.id,"verifying","");notifyChanged(job.name);
        JSONObject completed=retryJson(() -> api.uploadPostJson("/api/v2/vault/items/"+job.remoteId+"/complete",new JSONObject().put("v",1)),job,"보안 파일 게시");
        if(!"complete".equals(completed.optString("state")))throw new IOException("보안 파일 완료 응답이 올바르지 않습니다.");db.done(job.id);
    }

    private static final class VaultSession {String state;long chunk;Set<Integer> received;byte[] fileKey;VaultSession(String s,long c,Set<Integer> r,byte[] k){state=s;chunk=c;received=r;fileKey=k;}}

    private VaultSession ensureVaultSession(UploadDb.Job job,byte[] folderKey,String itemId)throws Exception{
        int attempt=0;
        for(;;){checkCancelled();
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

    private void sendVaultPart(UploadDb.Job job,byte[] fileKey,int index,long chunk,AtomicLong confirmed)throws Exception{
        long start=index*chunk,plainLength=Math.min(chunk,job.size-start);byte[] plain;
        try(InputStream in=FileSource.openRange(context,Uri.parse(job.uri),start,plainLength)){plain=readExact(in,(int)plainLength);}byte[] payload=VaultCrypto.encrypt(fileKey,plain,"part:"+job.remoteId+":"+index+":"+job.size);java.util.Arrays.fill(plain,(byte)0);String hash=VaultCrypto.sha256Hex(payload);Map<String,String> headers=new HashMap<>();headers.put("X-SHNAS-Vault-Part-SHA256",hash);int attempt=0;
        for(;;){checkCancelled();try{api.uploadPutBytes("/api/v2/vault/items/"+job.remoteId+"?part="+index,payload,headers);long value=confirmed.addAndGet(plainLength);db.progress(job.id,Math.min(job.size,value),chunk);notifyChanged(job.name);java.util.Arrays.fill(payload,(byte)0);return;}catch(Exception e){if(partPresentVault(job.remoteId,index)){long value=confirmed.addAndGet(plainLength);db.progress(job.id,Math.min(job.size,value),chunk);notifyChanged(job.name);java.util.Arrays.fill(payload,(byte)0);return;}if(++attempt>8||!retryable(e)){java.util.Arrays.fill(payload,(byte)0);throw e;}retryPause(job,attempt,e);}}
    }
    private boolean partPresentVault(String id,int index){try{return intSet(api.uploadGetJson("/api/v2/vault/items/"+id+"/upload-status").optJSONArray("received_parts")).contains(index);}catch(Exception ignored){return false;}}

    private interface JsonCall{JSONObject call()throws Exception;}
    private JSONObject retryJson(JsonCall call,UploadDb.Job job,String stage)throws Exception{int attempt=0;for(;;){checkCancelled();try{return call.call();}catch(Exception e){if(++attempt>8||!retryable(e))throw e;db.retrying(job.id,stage+" 재시도 "+attempt);notifyChanged(job.name);sleepBackoff(attempt);db.state(job.id,"uploading","");}}}
    private void retryPause(UploadDb.Job job,int attempt,Exception e)throws Exception{db.retrying(job.id,"네트워크 재시도 "+attempt);notifyChanged(job.name);sleepBackoff(attempt);db.state(job.id,"uploading","");}
    private static void sleepBackoff(int attempt)throws InterruptedException{Thread.sleep(Math.min(15_000L,750L*(1L<<Math.min(5,attempt-1))));}
    private static boolean retryable(Exception e){if(e instanceof ApiException){int s=((ApiException)e).status;return s==408||s==425||s==429||s==499||s==500||s==502||s==503||s==504||(s>=520&&s<=524)||"upload-part-busy".equals(((ApiException)e).code)||"vault-part-busy".equals(((ApiException)e).code)||"upload-session-not-ready".equals(((ApiException)e).code);}return e instanceof IOException;}
    private static String friendly(Exception e){if(e instanceof ApiException)return ((ApiException)e).code+" (HTTP "+((ApiException)e).status+")";String m=e.getMessage();return m==null||m.isEmpty()?e.getClass().getSimpleName():m;}
    private static Set<Integer> intSet(JSONArray array){HashSet<Integer>s=new HashSet<>();if(array!=null)for(int i=0;i<array.length();i++)s.add(array.optInt(i,-1));s.remove(-1);return s;}
    private static long confirmedBytes(long total,long part,Set<Integer>parts){long sum=0;for(int i:parts){long start=(long)i*part;if(start<total)sum+=Math.min(part,total-start);}return Math.min(total,sum);}
    private static byte[] readExact(InputStream in,int length)throws IOException{ByteArrayOutputStream out=new ByteArrayOutputStream(length);byte[] b=new byte[Math.min(256*1024,Math.max(1,length))];int left=length;while(left>0){int n=in.read(b,0,Math.min(b.length,left));if(n<0)throw new IOException("파일 읽기가 중간에 끝났습니다.");out.write(b,0,n);left-=n;}return out.toByteArray();}
    private static void waitFutures(List<Future<?>> futures)throws Exception{for(Future<?>f:futures)try{f.get();}catch(java.util.concurrent.ExecutionException e){Throwable c=e.getCause();if(c instanceof Exception)throw(Exception)c;throw new RuntimeException(c);}}
    private void checkCancelled()throws InterruptedException{if(CANCELLED.get()||Thread.currentThread().isInterrupted())throw new InterruptedException("cancelled");}
    private void notifyChanged(String current){if(listener==null)return;List<UploadDb.Job> all=db.all();long total=0,done=0;int remaining=0;for(UploadDb.Job j:all){total+=j.size;done+=Math.min(j.size,j.doneBytes);if(!"done".equals(j.state))remaining++;}listener.onChanged(done,total,remaining,current==null?"":current);}
}
