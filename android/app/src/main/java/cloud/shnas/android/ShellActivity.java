package cloud.shnas.android;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.database.Cursor;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.util.Base64;
import android.webkit.CookieManager;
import android.webkit.DownloadListener;
import android.webkit.JavascriptInterface;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.widget.Toast;
import android.window.OnBackInvokedDispatcher;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Production shNAS web shell + Android OS integrations.
 *
 * The visual tree comes from https://shnas.cloud so Android never drifts from
 * the web UI. File selection can still hand normal/Vault uploads to the native
 * persistent queue, preserving UIDT/foreground-service background transfers.
 */
public final class ShellActivity extends Activity {
    private static final String HOME = "https://shnas.cloud/";
    private static final int PICK_FILES = 0x5341;
    private static final int PICK_FOLDER = 0x5342;
    private final Object pickedLock = new Object();
    private final ArrayList<Uri> pickedUris = new ArrayList<>();
    private WebView web;
    private ValueCallback<Uri[]> fileCallback;
    private volatile boolean trustedPage;
    private volatile String browserCookies = "";
    private volatile String preparedVaultId = "";
    private volatile String preparedVaultKey = "";
    private volatile String pendingFolderContext = "";
    private volatile boolean pendingFolderVault;
    private volatile String pendingFolderVaultId = "";
    private volatile String pendingFolderVaultKey = "";

    @SuppressLint({"SetJavaScriptEnabled", "AddJavascriptInterface"})
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().setStatusBarColor(Color.rgb(37, 38, 33));
        getWindow().setNavigationBarColor(Color.rgb(37, 38, 33));
        getWindow().getDecorView().setSystemUiVisibility(0);

        FrameLayout safeRoot = new FrameLayout(this);
        safeRoot.setBackgroundColor(Color.rgb(37, 38, 33));
        web = new WebView(this);
        web.setBackgroundColor(Color.rgb(37, 38, 33));
        safeRoot.addView(web, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        setContentView(safeRoot);

        // Android 15+ enforces edge-to-edge for targetSdk 35+. Keep the web
        // viewport below the status bar / display cutout instead of letting the
        // system bar cover the shNAS header. The bottom navigation area is
        // already fitted on the supported navigation modes, so avoid adding a
        // second bottom inset.
        if (Build.VERSION.SDK_INT >= 35) {
            safeRoot.setOnApplyWindowInsetsListener((view, insets) -> {
                Insets safe = insets.getInsets(
                        WindowInsets.Type.statusBars() | WindowInsets.Type.displayCutout());
                view.setPadding(safe.left, safe.top, safe.right, 0);
                return insets;
            });
            safeRoot.requestApplyInsets();
        }

        CookieManager cookies = CookieManager.getInstance();
        cookies.setAcceptCookie(true);
        cookies.setAcceptThirdPartyCookies(web, false);

        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(true);
        s.setSupportZoom(false);
        s.setBuiltInZoomControls(false);
        s.setDisplayZoomControls(false);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        s.setUserAgentString(s.getUserAgentString() + " shNAS-Android/0.2");
        s.setSafeBrowsingEnabled(true);

        web.addJavascriptInterface(new NativeBridge(), "ShNASAndroid");
        web.setWebViewClient(new WebViewClient() {
            @Override public void onPageStarted(WebView view, String url, android.graphics.Bitmap favicon) {
                trustedPage = trustedUri(Uri.parse(url));
                if (!trustedPage) clearNativeSecrets();
            }
            @Override public void onPageFinished(WebView view, String url) {
                trustedPage = trustedUri(Uri.parse(url));
                if (trustedPage) {
                    browserCookies = safeCookies();
                    installBridgeScript();
                }
            }
            @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return handleNavigation(request.getUrl());
            }
            @SuppressWarnings("deprecation")
            @Override public boolean shouldOverrideUrlLoading(WebView view, String url) {
                return handleNavigation(Uri.parse(url));
            }
        });

        web.setWebChromeClient(new WebChromeClient() {
            @Override public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams params) {
                if (fileCallback != null) fileCallback.onReceiveValue(null);
                clearPickedUris();
                browserCookies = safeCookies();
                fileCallback = callback;
                Intent picker;
                try {
                    picker = params.createIntent();
                    picker.addCategory(Intent.CATEGORY_OPENABLE);
                    picker.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
                    if (params.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE) picker.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                } catch (Exception ignored) {
                    picker = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
                }
                try { startActivityForResult(picker, PICK_FILES); }
                catch (ActivityNotFoundException e) {
                    fileCallback = null;
                    Toast.makeText(ShellActivity.this, "파일 선택기를 열 수 없습니다.", Toast.LENGTH_SHORT).show();
                    return false;
                }
                return true;
            }
        });

        web.setDownloadListener(new AuthenticatedDownloadListener());
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, 77);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::handleBack);
        }
        if (state == null) web.loadUrl(HOME); else web.restoreState(state);
    }

    private boolean trustedUri(Uri uri) {
        return uri != null && "https".equalsIgnoreCase(uri.getScheme()) && "shnas.cloud".equalsIgnoreCase(uri.getHost());
    }

    private boolean handleNavigation(Uri uri) {
        String scheme = uri.getScheme();
        if (scheme == null || "about".equals(scheme) || "blob".equals(scheme) || "data".equals(scheme)) return false;
        if (trustedUri(uri)) return false;
        try { startActivity(new Intent(Intent.ACTION_VIEW, uri)); }
        catch (ActivityNotFoundException ignored) { }
        return true;
    }

    @Override protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == PICK_FOLDER) {
            String rawContext = pendingFolderContext;
            boolean vault = pendingFolderVault;
            String vaultId = pendingFolderVaultId, vaultKey = pendingFolderVaultKey;
            pendingFolderContext = ""; pendingFolderVault = false; pendingFolderVaultId = ""; pendingFolderVaultKey = "";
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                Uri tree = data.getData();
                try {
                    getContentResolver().takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
                } catch (SecurityException ignored) { }
                new Thread(() -> enqueueFolderTree(tree, rawContext, vault, vaultId, vaultKey), "shnas-folder-scan").start();
            }
            return;
        }
        if (requestCode != PICK_FILES || fileCallback == null) return;
        if (resultCode == RESULT_OK && data != null) {
            persistReadPermissions(data);
            rememberPickedUris(data);
        } else clearPickedUris();
        Uri[] result = WebChromeClient.FileChooserParams.parseResult(resultCode, data);
        ValueCallback<Uri[]> callback = fileCallback;
        fileCallback = null;
        callback.onReceiveValue(result);
    }

    private void rememberPickedUris(Intent data) {
        synchronized (pickedLock) {
            pickedUris.clear();
            if (data.getData() != null) pickedUris.add(data.getData());
            if (data.getClipData() != null) {
                for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                    Uri uri = data.getClipData().getItemAt(i).getUri();
                    if (uri != null && !pickedUris.contains(uri)) pickedUris.add(uri);
                }
            }
        }
    }

    private List<Uri> takePickedUris() {
        synchronized (pickedLock) {
            ArrayList<Uri> copy = new ArrayList<>(pickedUris);
            pickedUris.clear();
            return copy;
        }
    }

    private void clearPickedUris() { synchronized (pickedLock) { pickedUris.clear(); } }

    private void persistReadPermissions(Intent data) {
        if ((data.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) == 0) return;
        try { if (data.getData() != null) getContentResolver().takePersistableUriPermission(data.getData(), Intent.FLAG_GRANT_READ_URI_PERMISSION); }
        catch (SecurityException ignored) { }
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                try { getContentResolver().takePersistableUriPermission(data.getClipData().getItemAt(i).getUri(), Intent.FLAG_GRANT_READ_URI_PERMISSION); }
                catch (SecurityException ignored) { }
            }
        }
    }

    private static final class TreeFile {
        final Uri uri; final String relative;
        TreeFile(Uri uri, String relative) { this.uri = uri; this.relative = relative; }
    }

    private String documentName(Uri documentUri) {
        String[] projection = {DocumentsContract.Document.COLUMN_DISPLAY_NAME};
        try (Cursor c = getContentResolver().query(documentUri, projection, null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) return c.getString(0);
        } catch (Exception ignored) { }
        return "folder";
    }

    private List<TreeFile> scanTree(Uri treeUri) throws Exception {
        String rootId = DocumentsContract.getTreeDocumentId(treeUri);
        Uri root = DocumentsContract.buildDocumentUriUsingTree(treeUri, rootId);
        String rootName = documentName(root);
        ArrayList<TreeFile> out = new ArrayList<>();
        scanTreeChildren(treeUri, rootId, rootName + "/", out, 0);
        return out;
    }

    private void scanTreeChildren(Uri treeUri, String parentId, String prefix, ArrayList<TreeFile> out, int depth) throws Exception {
        if (depth > 128) throw new IllegalStateException("폴더 깊이가 너무 큽니다.");
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentId);
        String[] projection = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE
        };
        try (Cursor c = getContentResolver().query(children, projection, null, null, null)) {
            if (c == null) return;
            while (c.moveToNext()) {
                String id = c.getString(0), name = c.getString(1), mime = c.getString(2);
                if (id == null || name == null || name.isEmpty()) continue;
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                    scanTreeChildren(treeUri, id, prefix + name + "/", out, depth + 1);
                    continue;
                }
                Uri uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, id);
                out.add(new TreeFile(uri, prefix + name));
                if (out.size() > 100_000) throw new IllegalStateException("폴더의 파일이 너무 많습니다.");
            }
        }
    }

    private void enqueueFolderTree(Uri tree, String rawContext, boolean vault, String vaultId, String sealedVaultKey) {
        int added = 0; String error = "";
        try {
            JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
            List<TreeFile> files = scanTree(tree);
            if (files.isEmpty()) throw new IllegalStateException("선택한 폴더가 비어 있습니다.");
            UploadDb db = ShnasApp.from(this).uploads();
            String scope = context.optString("scope", "home"), basePath = context.optString("path", "");
            long retain = Math.max(0, Math.min(86_400, context.optLong("retain", 0)));
            for (TreeFile entry : files) {
                FileSource.Meta meta = FileSource.meta(this, entry.uri);
                if (meta.size < 0) continue;
                if (vault) {
                    if (vaultId.isEmpty() || sealedVaultKey.isEmpty()) throw new IllegalStateException("보안 폴더 키가 없습니다.");
                    db.insertVault(entry.uri.toString(), entry.relative, meta.mime, meta.size, meta.modified, vaultId, sealedVaultKey);
                } else {
                    String remotePath = FolderUploadPath.parent(basePath, entry.relative);
                    String leaf = FolderUploadPath.leaf(entry.relative);
                    db.insertNormal(entry.uri.toString(), leaf, meta.mime, meta.size, meta.modified, scope, remotePath, retain);
                }
                added++;
            }
        } catch (Exception e) { error = e.getMessage() == null ? "폴더를 읽을 수 없습니다." : e.getMessage(); }
        final int count = added; final String message = error;
        runOnUiThread(() -> {
            if (count > 0) {
                UploadScheduler.scheduleFromForeground(this);
                if (web != null) web.evaluateJavascript("window.__shnasSyncNativeUploads?.()", null);
                Toast.makeText(this, count + "개 파일을 백그라운드 업로드에 추가했습니다.", Toast.LENGTH_SHORT).show();
            } else if (!message.isEmpty()) {
                Toast.makeText(this, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    private String safeCookies() {
        try {
            String value = CookieManager.getInstance().getCookie(HOME);
            return value == null ? "" : value;
        } catch (Exception ignored) { return ""; }
    }

    private boolean syncBrowserSession(JSONObject context) {
        String csrf = context.optString("csrf", ""), user = context.optString("user", "");
        if (context.optBoolean("guest", false) || csrf.isEmpty() || browserCookies.isEmpty()) return false;
        ShnasApp.from(this).session().adoptBrowserSession(browserCookies, csrf, user);
        return ShnasApp.from(this).session().hasSession();
    }

    private void installBridgeScript() {
        if (web == null) return;
        web.evaluateJavascript(NATIVE_BRIDGE_SCRIPT, null);
    }

    private void clearNativeSecrets() {
        preparedVaultId = "";
        preparedVaultKey = "";
        clearPickedUris();
    }

    private final class NativeBridge {
        @JavascriptInterface public boolean setDirectUpload(String base, String bearer, long expires) {
            if (!trustedPage) return false;
            try {
                Uri uri = Uri.parse(base);
                if (!"https".equalsIgnoreCase(uri.getScheme()) || !"upload.shnas.cloud".equalsIgnoreCase(uri.getHost())) return false;
                ShnasApp.from(ShellActivity.this).api().setDirectUpload(base, bearer, expires);
                return true;
            } catch (Exception ignored) { return false; }
        }

        @JavascriptInterface public boolean prepareVault(String vaultId, String rawKeyB64) {
            if (!trustedPage || vaultId == null || vaultId.isEmpty() || rawKeyB64 == null || rawKeyB64.isEmpty()) return false;
            byte[] raw = null;
            try {
                raw = Base64.decode(rawKeyB64, Base64.NO_WRAP);
                if (raw.length != 32) return false;
                preparedVaultKey = ShnasApp.from(ShellActivity.this).secure().seal(raw);
                preparedVaultId = vaultId;
                return true;
            } catch (Exception ignored) { return false; }
            finally { if (raw != null) Arrays.fill(raw, (byte) 0); }
        }

        @JavascriptInterface public String queueSnapshot() {
            if (!trustedPage) return "[]";
            try {
                JSONArray out = new JSONArray();
                long cutoff = System.currentTimeMillis() - 5 * 60_000L;
                for (UploadDb.Job job : ShnasApp.from(ShellActivity.this).uploads().all()) {
                    if ("done".equals(job.state) && job.updated < cutoff) continue;
                    JSONObject row = new JSONObject();
                    row.put("id", job.id); row.put("name", job.name); row.put("kind", job.kind);
                    row.put("size", job.size); row.put("done", job.doneBytes); row.put("state", job.state);
                    row.put("error", job.error == null ? "" : job.error); row.put("updated", job.updated);
                    out.put(row);
                    if (out.length() >= 120) break;
                }
                return out.toString();
            } catch (Exception ignored) { return "[]"; }
        }

        @JavascriptInterface public boolean pickFolder(String rawContext, boolean vault) {
            if (!trustedPage || rawContext == null || rawContext.isEmpty()) return false;
            try {
                JSONObject context = new JSONObject(rawContext);
                browserCookies = safeCookies();
                if (!syncBrowserSession(context)) return false;
                if (vault && (preparedVaultId.isEmpty() || preparedVaultKey.isEmpty())) return false;
                pendingFolderContext = rawContext; pendingFolderVault = vault;
                pendingFolderVaultId = vault ? preparedVaultId : "";
                pendingFolderVaultKey = vault ? preparedVaultKey : "";
                runOnUiThread(() -> {
                    Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
                    try { startActivityForResult(picker, PICK_FOLDER); }
                    catch (ActivityNotFoundException e) {
                        pendingFolderContext = ""; pendingFolderVault = false; pendingFolderVaultId = ""; pendingFolderVaultKey = "";
                        Toast.makeText(ShellActivity.this, "폴더 선택기를 열 수 없습니다.", Toast.LENGTH_SHORT).show();
                    }
                });
                return true;
            } catch (Exception ignored) { return false; }
        }

        @JavascriptInterface public int enqueueNormal(String rawContext) {
            if (!trustedPage) return 0;
            List<Uri> uris = takePickedUris();
            if (uris.isEmpty()) return 0;
            try {
                JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
                if (!syncBrowserSession(context)) return 0;
                String scope = context.optString("scope", "home"), path = context.optString("path", "");
                long retain = Math.max(0, Math.min(86_400, context.optLong("retain", 0)));
                int added = 0;
                UploadDb db = ShnasApp.from(ShellActivity.this).uploads();
                for (Uri uri : uris) {
                    FileSource.persistReadPermission(ShellActivity.this, uri);
                    FileSource.Meta meta = FileSource.meta(ShellActivity.this, uri);
                    if (meta.size < 0) continue;
                    db.insertNormal(uri.toString(), meta.name, meta.mime, meta.size, meta.modified, scope, path, retain);
                    added++;
                }
                if (added > 0) runOnUiThread(() -> { UploadScheduler.scheduleFromForeground(ShellActivity.this); if (web != null) web.evaluateJavascript("window.__shnasSyncNativeUploads?.()", null); });
                return added;
            } catch (Exception ignored) { return 0; }
        }

        @JavascriptInterface public int enqueueVault(String rawContext) {
            if (!trustedPage || preparedVaultId.isEmpty() || preparedVaultKey.isEmpty()) return 0;
            List<Uri> uris = takePickedUris();
            if (uris.isEmpty()) return 0;
            try {
                JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
                if (!syncBrowserSession(context)) return 0;
                int added = 0;
                UploadDb db = ShnasApp.from(ShellActivity.this).uploads();
                String vaultId = preparedVaultId, sealedKey = preparedVaultKey;
                for (Uri uri : uris) {
                    FileSource.persistReadPermission(ShellActivity.this, uri);
                    FileSource.Meta meta = FileSource.meta(ShellActivity.this, uri);
                    if (meta.size < 0) continue;
                    db.insertVault(uri.toString(), meta.name, meta.mime, meta.size, meta.modified, vaultId, sealedKey);
                    added++;
                }
                if (added > 0) runOnUiThread(() -> { UploadScheduler.scheduleFromForeground(ShellActivity.this); if (web != null) web.evaluateJavascript("window.__shnasSyncNativeUploads?.()", null); });
                return added;
            } catch (Exception ignored) { return 0; }
        }
    }

    private static final String NATIVE_BRIDGE_SCRIPT = """
        (() => {
          if (window.__shnasAndroidBridgeV2 || !window.ShNASAndroid) return;
          window.__shnasAndroidBridgeV2 = true;
          const nativeOriginalSaveQueue = typeof saveQueue === 'function' ? saveQueue : null;
          if (nativeOriginalSaveQueue) saveQueue = function(){
            const current=uploads;
            try { uploads=current.filter(u=>!u.nativeId); return nativeOriginalSaveQueue(); }
            finally { uploads=current; }
          };
          const nativeOriginalUploadAction = typeof uploadAction === 'function' ? uploadAction : null;
          if (nativeOriginalUploadAction) uploadAction = u => u?.nativeId ? '' : nativeOriginalUploadAction(u);
          const nativeSpeeds = new Map();
          const syncNativeUploads = () => {
            try {
              const rows=JSON.parse(ShNASAndroid.queueSnapshot()||'[]'), seen=new Set(), now=Date.now();
              for (const row of rows) {
                if (!row?.id || !Number.isFinite(Number(row.size))) continue;
                const nativeId=String(row.id); seen.add(nativeId);
                let job=uploads.find(u=>u.nativeId===nativeId);
                const size=Math.max(0,Number(row.size)||0), offset=Math.min(size,Math.max(0,Number(row.done)||0));
                const old=nativeSpeeds.get(nativeId), elapsed=old?Math.max(.001,(now-old.at)/1000):0, delta=old?Math.max(0,offset-old.bytes):0;
                let speed=job?.speedBps||0; if(delta>0&&elapsed>0)speed=delta/elapsed; else if(old&&now-old.at>20000)speed=0;
                nativeSpeeds.set(nativeId,{bytes:offset,at:now});
                const status=['queued','uploading','retrying','verifying','done','failed','paused','offline'].includes(String(row.state))?String(row.state):'uploading';
                if(!job){
                  job={nativeId,kind:row.kind==='vault'?'vault':'file',name:String(row.name||'upload'),size,type:'',scope:'',path:'',generation:sessionGeneration,file:null,offset,percent:size?Math.floor(offset*100/size):100,speedBps:speed,speedUpdatedAt:now,status,error:String(row.error||''),controller:null,terminal:false,needsFile:false};
                  uploads.push(job);
                }else{
                  job.name=String(row.name||job.name);job.size=size;job.offset=offset;job.percent=size?Math.floor(offset*100/size):100;job.status=status;job.error=String(row.error||'');job.speedBps=status==='uploading'?speed:0;job.speedUpdatedAt=now;
                }
              }
              uploads=uploads.filter(u=>!u.nativeId||seen.has(u.nativeId));
              if(rows.length||uploads.some(u=>u.nativeId))renderUploads();
            } catch (_) {}
          };
          window.__shnasSyncNativeUploads=syncNativeUploads;
          setInterval(syncNativeUploads,1000);
          syncNativeUploads();
          try {
            if (typeof importVaultDataKey === 'function') {
              importVaultDataKey = raw => crypto.subtle.importKey('raw', raw, {name:'AES-GCM', length:256}, true, ['encrypt','decrypt']);
            }
          } catch (_) {}
          const b64 = bytes => {
            let out='', view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
            for (let i=0;i<view.length;i+=0x8000) out += String.fromCharCode(...view.subarray(i,i+0x8000));
            return btoa(out);
          };
          const context = () => ({
            scope: typeof scope === 'string' ? scope : 'home',
            path: typeof path === 'string' ? path : '',
            retain: typeof retainSeconds === 'number' ? retainSeconds : 0,
            csrf: typeof csrf === 'string' ? csrf : '',
            user: typeof me === 'object' && me ? String(me.username || me.id || '') : '',
            guest: !!(typeof me === 'object' && me && me.guest)
          });
          const prepareTransport = () => {
            try {
              if (typeof ensureDirectUpload === 'function') ensureDirectUpload(true).then(s => {
                if (s && s.base && s.token) ShNASAndroid.setDirectUpload(String(s.base), String(s.token), Number(s.expires)||0);
              }).catch(()=>{});
            } catch (_) {}
          };
          const inNativeVault = input => input?.id === 'vaultFileInput' || input?.id === 'vaultFolderInput'
            || (typeof vaultBrowsePath === 'function' && !!vaultBrowsePath());
          const prepareNativeVault = async () => {
            try {
              if (!(typeof vaultKey !== 'undefined' && vaultKey && typeof vaultMeta === 'object' && vaultMeta?.id)) return false;
              const raw=await crypto.subtle.exportKey('raw',vaultKey);
              return !!ShNASAndroid.prepareVault(String(vaultMeta.id),b64(raw));
            } catch (_) { return false; }
          };
          const nativeFolderUpload = async forceVault => {
            const ctx=context(); if(ctx.guest) return false;
            const useVault=!!forceVault || (typeof vaultBrowsePath==='function' && !!vaultBrowsePath());
            prepareTransport();
            if(useVault && !(await prepareNativeVault())) return false;
            try{return !!ShNASAndroid.pickFolder(JSON.stringify(ctx),useVault)}catch(_){return false}
          };
          if(typeof openFolderUploadChooser==='function'){
            const webFolderUploadChooser=openFolderUploadChooser;
            openFolderUploadChooser=async function(forceVault=false){
              try{if(await nativeFolderUpload(forceVault)){try{closeRowMenu()}catch(_){};return}}catch(_){}
              return webFolderUploadChooser(forceVault);
            };
          }
          document.addEventListener('click', event => {
            const input = event.target;
            if (!(input instanceof HTMLInputElement) || input.type !== 'file') return;
            if (['folderInput','vaultFolderInput'].includes(input.id)) {
              event.preventDefault(); event.stopImmediatePropagation();
              nativeFolderUpload(input.id === 'vaultFolderInput').then(ok=>{if(!ok)try{toast('폴더 선택기를 열 수 없습니다.',true)}catch(_){}});
              return;
            }
            if (!['fileInput','mediaInput','vaultFileInput'].includes(input.id)) return;
            prepareTransport();
            if (inNativeVault(input)) prepareNativeVault();
          }, true);
          document.addEventListener('change', async event => {
            const input = event.target;
            if (!(input instanceof HTMLInputElement) || input.type !== 'file' || !input.files?.length) return;
            if (!['fileInput','mediaInput','vaultFileInput'].includes(input.id)) return;
            const ctx = context();
            if (ctx.guest) return;
            const useVault=inNativeVault(input);
            // Keep the web handler from starting a second upload while the
            // Android bridge prepares the Vault key and queues the selected URI.
            event.preventDefault(); event.stopImmediatePropagation();
            if (useVault && !(await prepareNativeVault())) {
              try { toast('보안 폴더 키를 Android 업로드에 전달하지 못했습니다.',true); } catch (_) {}
              return;
            }
            let count = 0;
            try {
              count = useVault
                ? Number(ShNASAndroid.enqueueVault(JSON.stringify(ctx)))
                : Number(ShNASAndroid.enqueueNormal(JSON.stringify(ctx)));
            } catch (_) { count = 0; }
            if (!(count > 0)) {
              try { toast('Android 업로드 큐에 파일을 추가하지 못했습니다.',true); } catch (_) {}
              return;
            }
            input.value = '';
            try { toast(`${count}개 파일을 Android 백그라운드 업로드에 추가했습니다.`); } catch (_) {}
          }, true);
        })();
        """;

    private final class AuthenticatedDownloadListener implements DownloadListener {
        @Override public void onDownloadStart(String url, String userAgent, String contentDisposition, String mimeType, long contentLength) {
            Uri uri = Uri.parse(url);
            if (!"https".equalsIgnoreCase(uri.getScheme())) {
                Toast.makeText(ShellActivity.this, "이 형식은 앱 다운로드 관리자가 처리할 수 없습니다.", Toast.LENGTH_SHORT).show();
                return;
            }
            if (!"shnas.cloud".equalsIgnoreCase(uri.getHost())) {
                try { startActivity(new Intent(Intent.ACTION_VIEW, uri)); }
                catch (ActivityNotFoundException ignored) { }
                return;
            }
            try {
                DownloadManager.Request request = new DownloadManager.Request(uri);
                String cookies = safeCookies();
                if (!cookies.isEmpty()) request.addRequestHeader("Cookie", cookies);
                request.addRequestHeader("User-Agent", userAgent == null ? web.getSettings().getUserAgentString() : userAgent);
                request.addRequestHeader("Referer", web.getUrl() == null ? HOME : web.getUrl());
                if (mimeType != null && !mimeType.isEmpty()) request.setMimeType(mimeType);
                String filename = URLUtil.guessFileName(url, contentDisposition, mimeType);
                String requestedPath = uri.getQueryParameter("path");
                if (requestedPath != null && !requestedPath.isEmpty()) {
                    String candidate = requestedPath.replace('\\', '/');
                    int slash = candidate.lastIndexOf('/');
                    if (slash >= 0) candidate = candidate.substring(slash + 1);
                    if (!candidate.isEmpty() && !candidate.equals(".") && !candidate.equals("..")) filename = candidate;
                }
                request.setTitle(filename);
                request.setDescription("shNAS에서 다운로드 중");
                request.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
                request.setAllowedOverMetered(true);
                request.setAllowedOverRoaming(true);
                request.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, filename);
                ((DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE)).enqueue(request);
                Toast.makeText(ShellActivity.this, "다운로드를 시작했습니다.", Toast.LENGTH_SHORT).show();
            } catch (Exception e) {
                Toast.makeText(ShellActivity.this, "다운로드를 시작하지 못했습니다.", Toast.LENGTH_SHORT).show();
            }
        }
    }

    private void handleBack() {
        if (web != null && web.canGoBack()) web.goBack(); else finish();
    }

    @SuppressLint("GestureBackNavigation")
    @Override public void onBackPressed() { handleBack(); }

    @Override protected void onSaveInstanceState(Bundle out) {
        if (web != null) web.saveState(out);
        super.onSaveInstanceState(out);
    }

    @Override protected void onDestroy() {
        clearNativeSecrets();
        if (fileCallback != null) { fileCallback.onReceiveValue(null); fileCallback = null; }
        if (web != null) {
            web.removeJavascriptInterface("ShNASAndroid");
            web.stopLoading();
            web.setWebChromeClient(null);
            web.setWebViewClient(null);
            web.destroy();
            web = null;
        }
        super.onDestroy();
    }
}
