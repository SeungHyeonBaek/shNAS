package cloud.shnas.android;

import android.content.Context;

import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

public final class ApiClient {
    public static final String MAIN_BASE = "https://shnas.cloud";
    private static final String DIRECT_BASE = "direct.base";
    private static final String DIRECT_TOKEN = "direct.token";
    private static final String DIRECT_EXPIRES = "direct.expires";

    public interface ProgressSink { void onBytes(long bytes) throws IOException; }

    private final Context context;
    private final SessionStore session;
    private final SecureStore secure;
    private final ConcurrentHashMap<Long, HttpURLConnection> activeConnections = new ConcurrentHashMap<>();
    private volatile long directCheckedAtMs = 0;

    public ApiClient(Context context, SessionStore session, SecureStore secure) {
        this.context = context.getApplicationContext();
        this.session = session;
        this.secure = secure;
    }

    public JSONObject login(String username, String password, String totp, String recovery) throws Exception {
        session.clearSession(); clearDirectUpload(); directCheckedAtMs = 0;
        JSONObject body = new JSONObject();
        body.put("username", username);
        body.put("password", password);
        if (totp != null && !totp.trim().isEmpty()) body.put("totp_code", totp.trim());
        if (recovery != null && !recovery.trim().isEmpty()) body.put("recovery_code", recovery.trim());
        JSONObject result = requestJson("POST", "/api/v2/login", body, false, false);
        String csrf = result.optString("csrf", "");
        String user = result.optString("user", username);
        if (csrf.isEmpty()) throw new IOException("로그인 응답에 CSRF 토큰이 없습니다.");
        session.setIdentity(csrf, user);
        UploadScheduler.reconcileRemoteCleanup(context);
        return result;
    }

    public JSONObject passkeyAuthStart(String username) throws Exception {
        session.clearSession(); clearDirectUpload(); directCheckedAtMs = 0;
        return requestJson("POST", "/api/v2/passkeys/auth/start",
                new JSONObject().put("v", 1).put("username", username), false, false);
    }

    public JSONObject passkeyAuthFinish(String username, String challengeId, String credentialJson) throws Exception {
        JSONObject body = new JSONObject()
                .put("v", 1)
                .put("username", username)
                .put("challenge_id", challengeId)
                .put("credential", new JSONObject(credentialJson));
        JSONObject result = requestJson("POST", "/api/v2/passkeys/auth/finish", body, false, false);
        String csrf = result.optString("csrf", "");
        String user = result.optString("user", username);
        if (csrf.isEmpty()) throw new IOException("Passkey 로그인 응답에 CSRF 토큰이 없습니다.");
        session.setIdentity(csrf, user);
        UploadScheduler.reconcileRemoteCleanup(context);
        return result;
    }

    public JSONObject passkeyRegisterStart(String stepUpToken) throws Exception {
        if (stepUpToken == null || !stepUpToken.matches("[A-Za-z0-9_-]{32,128}")) throw new IOException("보안 확인 후 패스키 등록을 다시 시작하세요.");
        return requestJson("POST", "/api/v2/passkeys/register/start", new JSONObject().put("v", 1), true, false,
                java.util.Collections.singletonMap("X-Shnas-Step-Up", stepUpToken));
    }

    public JSONObject passkeyReauthStart(String purpose, String target) throws Exception {
        return requestJson("POST", "/api/v2/passkeys/reauth/start",
                new JSONObject().put("v", 1).put("purpose", purpose).put("target", target), true, false);
    }

    public JSONObject passkeyReauthFinish(String challengeId, String credentialJson) throws Exception {
        return requestJson("POST", "/api/v2/passkeys/reauth/finish",
                new JSONObject().put("v", 1).put("challenge_id", challengeId)
                        .put("credential", new JSONObject(credentialJson)), true, false);
    }

    public JSONObject passkeyRegisterFinish(String challengeId, String credentialJson, String label) throws Exception {
        JSONObject body = new JSONObject()
                .put("v", 1)
                .put("challenge_id", challengeId)
                .put("credential", new JSONObject(credentialJson))
                .put("label", label == null ? "Android" : label);
        return requestJson("POST", "/api/v2/passkeys/register/finish", body, true, false);
    }

    public JSONObject getJson(String path) throws Exception { return requestJson("GET", path, null, false, false); }
    public JSONObject postJson(String path, JSONObject body) throws Exception { return requestJson("POST", path, body, true, false); }
    public JSONObject deleteJson(String path) throws Exception { return requestJson("DELETE", path, null, true, false); }

    public JSONObject uploadGetJson(String path) throws Exception { prepareUploadPlane(); boolean direct=hasDirectUpload(); try{return requestJson("GET",path,null,false,direct);}catch(Exception e){if(direct&&transportFailure(e)){clearDirectAfterFailure();return requestJson("GET",path,null,false,false);}throw e;} }
    public JSONObject uploadPostJson(String path, JSONObject body) throws Exception { prepareUploadPlane(); boolean direct=hasDirectUpload(); try{return requestJson("POST",path,body,true,direct);}catch(Exception e){if(direct&&transportFailure(e)){clearDirectAfterFailure();return requestJson("POST",path,body,true,false);}throw e;} }
    public JSONObject uploadDeleteJson(String path) throws Exception { prepareUploadPlane(); boolean direct=hasDirectUpload(); try{return requestJson("DELETE",path,null,true,direct);}catch(Exception e){if(direct&&transportFailure(e)){clearDirectAfterFailure();return requestJson("DELETE",path,null,true,false);}throw e;} }

    public synchronized boolean refreshDirectUploadToken() throws Exception {
        JSONObject request = new JSONObject().put("v", 1).put("ttl", 3600);
        JSONObject result = requestJson("POST", "/api/v2/upload-token", request, true, false);
        directCheckedAtMs = System.currentTimeMillis();
        if (!result.optBoolean("enabled", false)) { clearDirectUpload(); return false; }
        String base = result.optString("upload_base", ""), token = result.optString("token", ""); long expires = result.optLong("expires", 0);
        if (!isAllowedDirectBase(base) || token.isEmpty() || expires <= System.currentTimeMillis()/1000L + 30L) throw new IOException("직접 업로드 토큰 응답이 올바르지 않습니다.");
        setDirectUpload(base, token, expires); return true;
    }

    private void prepareUploadPlane() {
        if (hasDirectUpload()) return;
        long now = System.currentTimeMillis(); if (now - directCheckedAtMs < 300_000L) return;
        try { refreshDirectUploadToken(); } catch (Exception ignored) { directCheckedAtMs = now; clearDirectUpload(); }
    }
    private static boolean transportFailure(Exception e) {
        if (e instanceof ApiException) { int s=((ApiException)e).status; return s==401||s==408||s==425||s==429||s==500||s==502||s==503||s==504||(s>=520&&s<=524); }
        return e instanceof IOException;
    }
    private synchronized void clearDirectAfterFailure(){ clearDirectUpload(); directCheckedAtMs=System.currentTimeMillis(); }

    public synchronized void setDirectUpload(String base, String bearer, long expiresEpochSeconds) {
        if (!isAllowedDirectBase(base) || bearer == null || bearer.isEmpty() || expiresEpochSeconds <= System.currentTimeMillis() / 1000L + 30L) return;
        secure.putString(DIRECT_BASE, base.replaceAll("/+$", ""));
        secure.putString(DIRECT_TOKEN, bearer);
        secure.putString(DIRECT_EXPIRES, Long.toString(expiresEpochSeconds));
    }

    public synchronized void clearDirectUpload() {
        secure.remove(DIRECT_BASE); secure.remove(DIRECT_TOKEN); secure.remove(DIRECT_EXPIRES);
    }

    public synchronized boolean hasDirectUpload() {
        String base = secure.getString(DIRECT_BASE), token = secure.getString(DIRECT_TOKEN), raw = secure.getString(DIRECT_EXPIRES);
        if (!isAllowedDirectBase(base) || token.isEmpty()) { clearDirectUpload(); return false; }
        try {
            long expires = Long.parseLong(raw);
            if (expires > 0 && expires <= System.currentTimeMillis() / 1000L + 30) {
                clearDirectUpload(); return false;
            }
        } catch (Exception ignored) {}
        return true;
    }

    static boolean isAllowedDirectBase(String raw) {
        if (raw == null || raw.isEmpty()) return false;
        try {
            URL url = new URL(raw);
            return "https".equalsIgnoreCase(url.getProtocol())
                    && "upload.shnas.cloud".equalsIgnoreCase(url.getHost())
                    && (url.getPort() == -1 || url.getPort() == 443)
                    && (url.getPath().isEmpty() || "/".equals(url.getPath()))
                    && url.getQuery() == null && url.getRef() == null
                    && url.getUserInfo() == null;
        } catch (Exception ignored) { return false; }
    }

    /** Interrupting a Java thread does not reliably abort Android's blocking URL connection. */
    public void cancelThread(Thread thread) {
        if (thread == null) return;
        HttpURLConnection connection = activeConnections.get(thread.getId());
        if (connection != null) connection.disconnect();
    }

    private JSONObject requestJson(String method, String path, JSONObject body, boolean csrf, boolean uploadPlane) throws Exception {
        return requestJson(method, path, body, csrf, uploadPlane, java.util.Collections.emptyMap());
    }

    private JSONObject requestJson(String method, String path, JSONObject body, boolean csrf, boolean uploadPlane, Map<String, String> extraHeaders) throws Exception {
        byte[] payload = body == null ? null : body.toString().getBytes(StandardCharsets.UTF_8);
        HttpURLConnection connection = open(method, path, csrf, uploadPlane);
        try {
            for (Map.Entry<String, String> entry : extraHeaders.entrySet()) connection.setRequestProperty(entry.getKey(), entry.getValue());
            if (payload != null) {
                connection.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                connection.setFixedLengthStreamingMode(payload.length);
                connection.setDoOutput(true);
                try (OutputStream out = new BufferedOutputStream(connection.getOutputStream())) { out.write(payload); }
            }
            String text = finish(connection);
            if (text.isEmpty()) return new JSONObject();
            return new JSONObject(text);
        } finally {
            activeConnections.remove(Thread.currentThread().getId(), connection);
            connection.disconnect();
        }
    }

    public JSONObject uploadPutStream(String path, InputStream input, long length, Map<String, String> headers, ProgressSink sink) throws Exception {
        prepareUploadPlane();
        boolean direct=hasDirectUpload();
        HttpURLConnection connection = null;
        try {
            connection = open("PUT", path, true, direct);
            connection.setDoOutput(true);
            connection.setFixedLengthStreamingMode(length);
            connection.setRequestProperty("Content-Type", "application/octet-stream");
            if (headers != null) for (Map.Entry<String, String> entry : headers.entrySet()) connection.setRequestProperty(entry.getKey(), entry.getValue());
            long written = 0;
            byte[] buffer = new byte[256 * 1024];
            try (InputStream in = new BufferedInputStream(input); OutputStream out = new BufferedOutputStream(connection.getOutputStream(), 256 * 1024)) {
                while (written < length) {
                    int need = (int) Math.min(buffer.length, length - written);
                    int n = in.read(buffer, 0, need);
                    if (n < 0) throw new IOException("파일 데이터가 예상보다 일찍 끝났습니다.");
                    out.write(buffer, 0, n);
                    written += n;
                    if (sink != null) sink.onBytes(n);
                }
            }
            if (written != length) throw new IOException("업로드 길이가 일치하지 않습니다.");
            String text = finish(connection);
            return text.isEmpty() ? new JSONObject() : new JSONObject(text);
        } catch (Exception e) {
            if (direct && transportFailure(e)) clearDirectAfterFailure();
            throw e;
        } finally {
            if (connection != null) {
                activeConnections.remove(Thread.currentThread().getId(), connection);
                connection.disconnect();
            }
        }
    }

    public JSONObject uploadPutBytes(String path, byte[] payload, Map<String, String> headers) throws Exception {
        return uploadPutBytes(path, payload, headers, null);
    }

    public JSONObject uploadPutBytes(String path, byte[] payload, Map<String, String> headers, ProgressSink sink) throws Exception {
        return uploadPutStream(path, new java.io.ByteArrayInputStream(payload), payload.length, headers, sink);
    }

    private HttpURLConnection open(String method, String path, boolean csrf, boolean uploadPlane) throws Exception {
        boolean direct = uploadPlane && hasDirectUpload();
        String base = direct ? secure.getString(DIRECT_BASE) : MAIN_BASE;
        URL url = new URL(path.startsWith("http://") || path.startsWith("https://") ? path : base + (path.startsWith("/") ? path : "/" + path));
        if (!"https".equalsIgnoreCase(url.getProtocol())) throw new IOException("HTTPS가 아닌 서버는 허용하지 않습니다.");
        if (direct && uploadPlane && !"upload.shnas.cloud".equalsIgnoreCase(url.getHost())) {
            throw new IOException("허용되지 않은 직접 업로드 주소입니다.");
        }
        if (!TransferChecks.trusted(url,direct)) throw new IOException("허용되지 않은 NAS 서버 주소입니다.");
        HttpURLConnection connection = (HttpURLConnection) url.openConnection();
        connection.setRequestMethod(method);
        connection.setConnectTimeout(20_000);
        connection.setReadTimeout(90_000);
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        connection.setRequestProperty("Accept", "application/json");
        connection.setRequestProperty("User-Agent", "shNAS-Android/0.2");
        if (direct) {
            connection.setRequestProperty("Authorization", "Bearer " + secure.getString(DIRECT_TOKEN));
        } else {
            String cookie = session.cookieHeader();
            if (!cookie.isEmpty()) connection.setRequestProperty("Cookie", cookie);
            if (csrf && !session.csrf().isEmpty()) connection.setRequestProperty("X-CSRF-Token", session.csrf());
        }
        activeConnections.put(Thread.currentThread().getId(), connection);
        return connection;
    }

    private String finish(HttpURLConnection connection) throws Exception {
        int status;
        try { status = connection.getResponseCode(); }
        catch (IOException e) {
            status = connection.getResponseCode();
            if (status <= 0) throw e;
        }
        session.captureSetCookies(connection.getHeaderFields());
        InputStream raw = status >= 400 ? connection.getErrorStream() : connection.getInputStream();
        String text = raw == null ? "" : readAll(raw);
        if (status < 200 || status >= 300) {
            String code = "http-" + status, message = text;
            try {
                JSONObject root = new JSONObject(text), error = root.optJSONObject("error");
                if (error != null) { code = error.optString("code", code); message = error.optString("message", code); }
            } catch (Exception ignored) {}
            throw new ApiException(status, code, message, TransferChecks.retryAfter(connection.getHeaderField("Retry-After"),System.currentTimeMillis()));
        }
        return text;
    }

    private static String readAll(InputStream input) throws IOException {
        try (InputStream in = input; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[32 * 1024];
            int n;
            while ((n = in.read(buffer)) >= 0) out.write(buffer, 0, n);
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        }
    }
}
