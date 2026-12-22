package cloud.shnas.android;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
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
import android.os.CancellationSignal;
import android.os.Environment;
import android.os.SystemClock;
import android.provider.DocumentsContract;
import android.util.Base64;
import android.util.Log;
import android.webkit.CookieManager;
import android.webkit.ConsoleMessage;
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
import android.view.View;
import android.widget.FrameLayout;
import android.widget.Toast;
import android.window.OnBackInvokedDispatcher;

import androidx.credentials.CreateCredentialResponse;
import androidx.credentials.CreatePublicKeyCredentialRequest;
import androidx.credentials.CreatePublicKeyCredentialResponse;
import androidx.credentials.Credential;
import androidx.credentials.CredentialManager;
import androidx.credentials.CredentialManagerCallback;
import androidx.credentials.GetCredentialRequest;
import androidx.credentials.GetCredentialResponse;
import androidx.credentials.GetPublicKeyCredentialOption;
import androidx.credentials.PublicKeyCredential;
import androidx.credentials.exceptions.CreateCredentialException;
import androidx.credentials.exceptions.GetCredentialException;
import androidx.credentials.exceptions.NoCredentialException;
import androidx.biometric.BiometricManager;
import androidx.biometric.BiometricPrompt;
import androidx.fragment.app.FragmentActivity;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.Collections;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Production shNAS web shell + Android OS integrations.
 *
 * The visual tree comes from the chosen server so Android never drifts from
 * the web UI. File selection can still hand normal/Vault uploads to the native
 * persistent queue, preserving UIDT/foreground-service background transfers.
 */
public final class ShellActivity extends FragmentActivity {
    public static final String EXTRA_SECURITY_SETTINGS = "cloud.shnas.android.OPEN_SECURITY_SETTINGS";
    private static final String TAG = "ShnasShell";
    private static final int PICK_FILES = 0x5341;
    private static final int PICK_FOLDER = 0x5342;
    private final Object pickedLock = new Object();
    private final ArrayList<Uri> pickedUris = new ArrayList<>();
    private WebView web;
    private MediaFullscreenController mediaFullscreen;
    private boolean backPending;
    private long backSequence;
    private ValueCallback<Uri[]> fileCallback;
    private volatile boolean trustedPage;
    private volatile String browserCookies = "";
    private volatile String preparedVaultId = "";
    private volatile String preparedVaultKey = "";
    private volatile String pendingFolderContext = "";
    private volatile boolean pendingFolderVault;
    private volatile String pendingFolderVaultId = "";
    private volatile String pendingFolderVaultKey = "";
    private volatile String pendingFileContext = "";
    private volatile boolean pendingFileVault;
    private volatile String pendingFileVaultId = "";
    private volatile String pendingFileVaultKey = "";
    private volatile boolean pendingNativeFilePicker;
    private volatile int navigationBottomInset;
    private CredentialManager credentialManager;
    private CancellationSignal passkeySignal;
    private volatile String stepUpRequestId = "";
    private boolean openSecuritySettings;
    private final ExecutorService passkeyIo = Executors.newSingleThreadExecutor();
    private final Executor passkeyMain = command -> runOnUiThread(command);
    private BiometricPrompt appLockPrompt;
    private boolean appUnlocked;
    private boolean appLockFallbackInFlight;
    private long appBackgroundAt;
    private static final long APP_LOCK_BACKGROUND_TIMEOUT_MS = 30_000L;

    @SuppressLint({"SetJavaScriptEnabled", "AddJavascriptInterface"})
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (!ServerAddress.configured()) {
            startActivity(new Intent(this, ServerActivity.class));
            finish();
            return;
        }
        openSecuritySettings = getIntent() != null && getIntent().getBooleanExtra(EXTRA_SECURITY_SETTINGS, false);
        credentialManager = CredentialManager.create(this);
        getWindow().setStatusBarColor(getColor(R.color.frame));
        getWindow().setNavigationBarColor(getColor(R.color.frame));
        getWindow().getDecorView().setSystemUiVisibility(0);

        FrameLayout safeRoot = new FrameLayout(this);
        safeRoot.setBackgroundColor(getColor(R.color.frame));
        web = new WebView(this);
        web.setBackgroundColor(getColor(R.color.paper));
        safeRoot.addView(web, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        setContentView(safeRoot);
        mediaFullscreen = new MediaFullscreenController(this, web);

        // Keep the normal WebView layout unchanged. Only the video viewer
        // needs the Android navigation-bar inset; moving the whole page would
        // incorrectly lift the app's own bottom menu.
        if (Build.VERSION.SDK_INT >= 35) {
            safeRoot.setOnApplyWindowInsetsListener((view, insets) -> {
                Insets safe = insets.getInsets(
                        WindowInsets.Type.statusBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.navigationBars());
                navigationBottomInset = safe.bottom;
                view.setPadding(safe.left, safe.top, safe.right, 0);
                if (web != null) web.post(this::applyWebNavigationInset);
                return insets;
            });
            safeRoot.requestApplyInsets();
        }

        CookieManager cookies = CookieManager.getInstance();
        cookies.setAcceptCookie(true);
        cookies.setAcceptThirdPartyCookies(web, false);
        seedNativeSessionCookies(cookies);

        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(true);
        s.setSupportZoom(true);
        s.setBuiltInZoomControls(true);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        s.setDisplayZoomControls(false);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        s.setUserAgentString(s.getUserAgentString() + " shNAS-Android/0.2");
        s.setSafeBrowsingEnabled(true);

        web.addJavascriptInterface(new NativeBridge(), "ShNASAndroid");
        web.setWebViewClient(new WebViewClient() {
            @Override public void onPageStarted(WebView view, String url, android.graphics.Bitmap favicon) {
                backPending = false; backSequence++;
                if (mediaFullscreen != null) mediaFullscreen.hide(false);
                trustedPage = trustedUri(Uri.parse(url));
                if (!trustedPage) clearNativeSecrets();
            }
            @Override public void onPageFinished(WebView view, String url) {
                trustedPage = trustedUri(Uri.parse(url));
                applyWebNavigationInset();
                if (trustedPage) {
                    browserCookies = safeCookies();
                    installBridgeScript();
                }
            }
            @Override public void onReceivedError(WebView view, WebResourceRequest request, android.webkit.WebResourceError error) {
                if (request.isForMainFrame() && trustedUri(request.getUrl())) showUnreachable();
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
            @Override public void onShowCustomView(View view, CustomViewCallback callback) {
                if (!trustedPage || !appUnlocked || isFinishing()) {
                    if (callback != null) callback.onCustomViewHidden();
                    return;
                }
                mediaFullscreen.show(view, callback);
                applyWebNavigationInset();
            }
            @Override public void onHideCustomView() {
                mediaFullscreen.hide(appUnlocked && appBackgroundAt == 0L);
                applyWebNavigationInset();
            }

            @Override public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams params) {
                Log.d(TAG, "WebView file chooser requested mode=" + (params == null ? -1 : params.getMode()));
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
                    Log.e(TAG, "WebView file chooser activity not found", e);
                    Toast.makeText(ShellActivity.this, "파일 선택기를 열 수 없습니다.", Toast.LENGTH_SHORT).show();
                    return false;
                }
                return true;
            }

            @Override public boolean onConsoleMessage(ConsoleMessage message) {
                if (message != null && BuildConfig.DEBUG) {
                    Log.d(TAG, "JS " + message.messageLevel() + " " + message.sourceId() + ":" + message.lineNumber() + " " + message.message());
                }
                return true;
            }
        });

        web.setDownloadListener(new AuthenticatedDownloadListener());
        boolean refreshedWebCache = refreshWebCacheAfterUpgrade();
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, 77);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::handleBack);
        }
        // The web shell is versioned independently from the APK. Restoring a saved
        // WebView state revives the old DOM and its old immutable asset URLs without
        // requesting the no-store HTML again, so a server-side UI fix can remain
        // invisible after a process restart. Always navigate to the live shell here;
        // cookies/session storage survive separately and versioned assets stay cached.
        if (state != null && !refreshedWebCache) Log.i(TAG, "Discarding saved WebView page state to refresh the live shell");
        if (ShnasApp.from(this).session().hasSession() && canUseAppLock()) {
            web.setVisibility(View.INVISIBLE);
            requestAppUnlock();
        } else {
            loadShell();
        }
    }

    @Override public void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (intent != null && intent.getBooleanExtra(EXTRA_SECURITY_SETTINGS, false)) {
            openSecuritySettings = true;
            seedNativeSessionCookies(CookieManager.getInstance());
            // onResume enforces the existing background lock before routing.
            if (appUnlocked && appBackgroundAt == 0L) loadShell();
        }
    }

    private static String home() { return ServerAddress.origin() + "/"; }

    private void showUnreachable() {
        if (isFinishing() || !appUnlocked) return;
        new android.app.AlertDialog.Builder(this)
                .setTitle("서버에 연결하지 못했습니다")
                .setMessage(ServerAddress.authority() + "에 접속할 수 없습니다. 네트워크와 서버 상태를 확인하세요.")
                .setPositiveButton("다시 시도", (dialog, which) -> loadShell())
                .setNeutralButton("서버 바꾸기", (dialog, which) -> ServerActivity.confirmChange(this))
                .setNegativeButton("닫기", null)
                .show();
    }

    private void loadShell() {
        if (web == null || isFinishing()) return;
        appUnlocked = true;
        web.setVisibility(View.VISIBLE);
        String destination = home() + "?android_build=" + appVersionCode()
                + (openSecuritySettings ? "&page=settings" : "");
        openSecuritySettings = false;
        if (getIntent() != null) getIntent().removeExtra(EXTRA_SECURITY_SETTINGS);
        web.loadUrl(destination);
    }

    /**
     * Keep the encrypted native session for one-tap reopen while requiring the
     * device's biometric or screen lock before rendering private WebView content.
     * The keyguard fallback is intentionally available when a device has no
     * biometric sensor or the biometric subsystem is temporarily unavailable.
     */
    private boolean canUseAppLock() {
        try {
            android.app.KeyguardManager keyguard = (android.app.KeyguardManager) getSystemService(KEYGUARD_SERVICE);
            if (keyguard == null || !keyguard.isKeyguardSecure()) return false;
            BiometricManager manager = BiometricManager.from(this);
            int authenticators = Build.VERSION.SDK_INT >= 30
                    ? BiometricManager.Authenticators.BIOMETRIC_STRONG | BiometricManager.Authenticators.DEVICE_CREDENTIAL
                    : BiometricManager.Authenticators.BIOMETRIC_WEAK;
            int result = manager.canAuthenticate(authenticators);
            return result == BiometricManager.BIOMETRIC_SUCCESS || Build.VERSION.SDK_INT < 30;
        } catch (Exception e) {
            Log.w(TAG, "App lock availability check failed", e);
            return false;
        }
    }

    private void requestAppUnlock() {
        if (appUnlocked || appLockFallbackInFlight || web == null) return;
        try {
            BiometricPrompt.AuthenticationCallback callback = new BiometricPrompt.AuthenticationCallback() {
                @Override public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                    appUnlocked = true;
                    appLockFallbackInFlight = false;
                    loadShell();
                }

                @Override public void onAuthenticationError(int errorCode, CharSequence errString) {
                    appLockFallbackInFlight = false;
                    if (errorCode == BiometricPrompt.ERROR_NEGATIVE_BUTTON || errorCode == BiometricPrompt.ERROR_USER_CANCELED) {
                        finishToLogin();
                        return;
                    }
                    // Lockout or a transient biometric failure should still leave
                    // the user a secure PIN/pattern/password route into the app.
                    launchDeviceCredentialFallback();
                }
            };
            appLockPrompt = new BiometricPrompt(this, command -> runOnUiThread(command), callback);
            BiometricPrompt.PromptInfo.Builder builder = new BiometricPrompt.PromptInfo.Builder()
                    .setTitle("shNAS 잠금 해제")
                    .setSubtitle("저장된 세션을 열려면 기기 인증이 필요합니다")
                    .setDescription("지문 또는 기기 PIN·패턴·비밀번호를 사용하세요.");
            if (Build.VERSION.SDK_INT >= 30) {
                builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG | BiometricManager.Authenticators.DEVICE_CREDENTIAL);
            } else {
                builder.setDeviceCredentialAllowed(true);
            }
            appLockPrompt.authenticate(builder.build());
        } catch (Exception e) {
            Log.w(TAG, "Biometric app lock prompt failed", e);
            launchDeviceCredentialFallback();
        }
    }

    private void launchDeviceCredentialFallback() {
        if (appLockFallbackInFlight || isFinishing()) return;
        try {
            android.app.KeyguardManager keyguard = (android.app.KeyguardManager) getSystemService(KEYGUARD_SERVICE);
            Intent intent = keyguard == null ? null : keyguard.createConfirmDeviceCredentialIntent("shNAS 잠금 해제", "기기 인증으로 shNAS를 엽니다.");
            if (intent == null) { finishToLogin(); return; }
            appLockFallbackInFlight = true;
            startActivityForResult(intent, 0x534c);
        } catch (Exception e) {
            Log.w(TAG, "Device credential fallback failed", e);
            finishToLogin();
        }
    }

    private void finishToLogin() {
        try { startActivity(new Intent(this, LoginActivity.class)); } catch (Exception ignored) { }
        finish();
    }

    private long appVersionCode() {
        try {
            android.content.pm.PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
        } catch (Exception ignored) { return 0L; }
    }

    private boolean refreshWebCacheAfterUpgrade() {
        long build = appVersionCode();
        long seen = getSharedPreferences("shnas-shell", MODE_PRIVATE).getLong("web-cache-build", -1L);
        if (seen == build) return false;
        web.clearCache(true);
        getSharedPreferences("shnas-shell", MODE_PRIVATE).edit().putLong("web-cache-build", build).apply();
        Log.i(TAG, "Cleared WebView cache for app build " + build);
        return true;
    }

    /**
     * The shell renders web code served by shNAS, so the web side ships on its own
     * cadence while the APK does not. Keying the cache purge to versionCode alone
     * meant a server-side release stayed invisible inside the app until the next
     * store update, which is how a stale bundle survives here. The build stamp
     * reported by the page is therefore recorded too, and a change in it purges the
     * cache and reloads exactly once.
     */
    private void refreshWebCacheForAssetVersion(String assetVersion) {
        if (assetVersion == null) return;
        String value = assetVersion.trim();
        // A short sanity bound: this string comes from the page, so it is treated as
        // untrusted input and never interpolated anywhere but a preference value.
        if (value.isEmpty() || value.length() > 120) return;
        android.content.SharedPreferences prefs = getSharedPreferences("shnas-shell", MODE_PRIVATE);
        if (value.equals(prefs.getString("web-asset-version", ""))) return;
        boolean firstObservation = prefs.getString("web-asset-version", null) == null;
        prefs.edit().putString("web-asset-version", value).apply();
        Log.i(TAG, "Web asset version is now " + value);
        if (firstObservation) return;
        web.clearCache(true);
        web.loadUrl(home() + "?android_build=" + appVersionCode() + "&asset=" + Uri.encode(value));
    }

    private void applyWebNavigationInset() {
        if (web == null) return;
        int inset = mediaFullscreen != null && mediaFullscreen.isActive() ? 0 : navigationBottomInset;
        String value = MediaViewport.cssPixels(inset, getResources().getDisplayMetrics().density) + "px";
        web.evaluateJavascript("document.documentElement.style.setProperty('--shnas-android-nav-bottom','" + value + "')", null);
    }

    /**
     * Native login is kept for recovery/first-run, but the application surface
     * is the same WebView shell as the browser.  Copy the already authenticated
     * native cookie jar before the first navigation so a native login does not
     * land on a second, apparently logged-out product.
     */
    private void seedNativeSessionCookies(CookieManager cookies) {
        try {
            String header = ShnasApp.from(this).session().cookieHeader();
            if (header.isEmpty()) return;
            for (String part : header.split(";")) {
                String value = part.trim();
                if (value.isEmpty() || !value.contains("=")) continue;
                String name = value.substring(0, value.indexOf('='));
                String flags = name.endsWith("nas_session") || name.startsWith("nas_device_") ? "; HttpOnly" : "";
                cookies.setCookie(home(), value + "; Path=/; Secure; SameSite=Strict" + flags);
            }
            if (Build.VERSION.SDK_INT >= 21) cookies.flush();
        } catch (Exception e) {
            Log.w(TAG, "Could not seed the WebView session from native storage", e);
        }
    }

    private boolean trustedUri(Uri uri) {
        return uri != null && TrustedOrigin.page(uri.toString(), ServerAddress.authority());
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
        if (requestCode == 0x534c) {
            appLockFallbackInFlight = false;
            if (resultCode == RESULT_OK) {
                appUnlocked = true;
                loadShell();
            } else {
                finishToLogin();
            }
            return;
        }
        if (requestCode == PICK_FOLDER) {
            String rawContext = pendingFolderContext;
            boolean vault = pendingFolderVault;
            String vaultId = pendingFolderVaultId, vaultKey = pendingFolderVaultKey;
            pendingFolderContext = ""; pendingFolderVault = false; pendingFolderVaultId = ""; pendingFolderVaultKey = "";
            Log.d(TAG, "Folder picker result=" + resultCode + " vault=" + vault + " hasUri=" + (data != null && data.getData() != null));
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                Uri tree = data.getData();
                try {
                    getContentResolver().takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
                } catch (SecurityException ignored) { }
                new Thread(() -> enqueueFolderTree(tree, rawContext, vault, vaultId, vaultKey), "shnas-folder-scan").start();
            }
            return;
        }
        if (requestCode == PICK_FILES && pendingNativeFilePicker) {
            String rawContext = pendingFileContext;
            boolean vault = pendingFileVault;
            String vaultId = pendingFileVaultId, vaultKey = pendingFileVaultKey;
            pendingFileContext = ""; pendingFileVault = false; pendingFileVaultId = ""; pendingFileVaultKey = ""; pendingNativeFilePicker = false;
            Log.d(TAG, "Native file picker result=" + resultCode + " vault=" + vault + " hasData=" + (data != null && (data.getData() != null || data.getClipData() != null)));
            if (resultCode == RESULT_OK && data != null) {
                persistReadPermissions(data);
                new Thread(() -> enqueuePickedFiles(data, rawContext, vault, vaultId, vaultKey), "shnas-file-queue").start();
            }
            return;
        }
        if (requestCode != PICK_FILES || fileCallback == null) return;
        Log.d(TAG, "WebView file picker result=" + resultCode + " hasData=" + (data != null && (data.getData() != null || data.getClipData() != null)));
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

    private static final class PendingNormalUpload {
        final Uri uri; final String name, mime, scope, path;
        final long size, modified, retain;
        PendingNormalUpload(Uri uri, String name, String mime, long size, long modified, String scope, String path, long retain) {
            this.uri = uri; this.name = name; this.mime = mime; this.size = size; this.modified = modified;
            this.scope = scope; this.path = path == null ? "" : path; this.retain = retain;
        }
        String key() { return path + String.valueOf((char) 0) + name; }
        String displayName() { return path.isEmpty() ? name : path + "/" + name; }
    }

    private static String nativeVaultLogicalName(String value) {
        String raw = value == null ? "" : value.replace('\\', '/');
        StringBuilder out = new StringBuilder();
        for (String part : raw.split("/")) {
            String clean = part.trim();
            if (clean.isEmpty() || ".".equals(clean) || "..".equals(clean)) continue;
            if (out.length() > 0) out.append('/');
            out.append(clean);
        }
        return out.toString();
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
        int added = 0, skipped = 0; String error = "";
        try {
            JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
            if (!syncBrowserSession(context)) throw new IllegalStateException("웹 로그인 세션을 확인할 수 없습니다. 앱을 다시 열어주세요.");
            List<TreeFile> files = scanTree(tree);
            if (files.isEmpty()) throw new IllegalStateException("선택한 폴더가 비어 있습니다.");
            String scope = context.optString("scope", "home"), basePath = context.optString("path", "");
            long retain = Math.max(0, Math.min(86_400, context.optLong("retain", 0)));
            ArrayList<PendingNormalUpload> pending = new ArrayList<>();
            for (TreeFile entry : files) {
                FileSource.Meta meta = FileSource.meta(this, entry.uri);
                if (meta.size < 0) { skipped++; continue; }
                if (vault) {
                    if (vaultId.isEmpty() || sealedVaultKey.isEmpty()) throw new IllegalStateException("보안 폴더 키가 없습니다.");
                    pending.add(new PendingNormalUpload(entry.uri, nativeVaultLogicalName(entry.relative), meta.mime, meta.size, meta.modified, "vault", "", retain));
                } else {
                    String remotePath = FolderUploadPath.parent(basePath, entry.relative);
                    String leaf = FolderUploadPath.leaf(entry.relative);
                    pending.add(new PendingNormalUpload(entry.uri, leaf, meta.mime, meta.size, meta.modified, scope, remotePath, retain));
                }
            }
            if (!pending.isEmpty()) {
                if (vault) resolveNativeVaultConflictsAndEnqueue(pending, skipped, "보안 폴더 업로드", vaultId, sealedVaultKey);
                else resolveNativeConflictsAndEnqueue(pending, skipped, "폴더 업로드");
                return;
            }
        } catch (Exception e) { error = e.getMessage() == null ? "폴더를 읽을 수 없습니다." : e.getMessage(); }
        finishNativeQueue("Folder scan", added, skipped, error);
    }

    private List<Uri> urisFrom(Intent data) {
        ArrayList<Uri> out = new ArrayList<>();
        if (data == null) return out;
        if (data.getData() != null) out.add(data.getData());
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                Uri uri = data.getClipData().getItemAt(i).getUri();
                if (uri != null && !out.contains(uri)) out.add(uri);
            }
        }
        return out;
    }

    private void enqueuePickedFiles(Intent data, String rawContext, boolean vault, String vaultId, String sealedVaultKey) {
        int added = 0, skipped = 0; String error = "";
        try {
            JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
            if (!syncBrowserSession(context)) throw new IllegalStateException("웹 로그인 세션을 확인할 수 없습니다. 앱을 다시 열어주세요.");
            List<Uri> uris = urisFrom(data);
            if (uris.isEmpty()) throw new IllegalStateException("선택된 파일이 없습니다.");
            String scope = context.optString("scope", "home"), basePath = context.optString("path", "");
            long retain = Math.max(0, Math.min(86_400, context.optLong("retain", 0)));
            ArrayList<PendingNormalUpload> pending = new ArrayList<>();
            for (Uri uri : uris) {
                FileSource.persistReadPermission(this, uri);
                FileSource.Meta meta = FileSource.meta(this, uri);
                if (meta.size < 0) { skipped++; continue; }
                if (vault) {
                    if (vaultId.isEmpty() || sealedVaultKey.isEmpty()) throw new IllegalStateException("보안 폴더 키가 없습니다.");
                    pending.add(new PendingNormalUpload(uri, nativeVaultLogicalName(meta.name), meta.mime, meta.size, meta.modified, "vault", "", retain));
                } else {
                    pending.add(new PendingNormalUpload(uri, meta.name, meta.mime, meta.size, meta.modified, scope, basePath, retain));
                }
            }
            if (!pending.isEmpty()) {
                if (vault) resolveNativeVaultConflictsAndEnqueue(pending, skipped, "보안 파일 업로드", vaultId, sealedVaultKey);
                else resolveNativeConflictsAndEnqueue(pending, skipped, "파일 업로드");
                return;
            }
        } catch (Exception e) { error = e.getMessage() == null ? "파일을 읽을 수 없습니다." : e.getMessage(); }
        finishNativeQueue("File queue", added, skipped, error);
    }

    private JSONObject nativeConflictBody(List<PendingNormalUpload> pending, Set<String> only) throws Exception {
        if (pending.isEmpty()) throw new IllegalArgumentException("업로드할 파일이 없습니다.");
        JSONArray entries = new JSONArray();
        for (PendingNormalUpload item : pending) {
            if (only != null && !only.contains(item.key())) continue;
            entries.put(new JSONObject().put("path", item.path).put("name", item.name));
        }
        return new JSONObject().put("v", 1).put("scope", pending.get(0).scope).put("entries", entries);
    }

    private Set<String> nativeConflictKeys(JSONObject response) throws Exception {
        if (response.optInt("v", 0) != 1) throw new IllegalStateException("중복 확인 응답이 올바르지 않습니다.");
        JSONArray conflicts = response.optJSONArray("conflicts");
        if (conflicts == null) throw new IllegalStateException("중복 확인 응답이 올바르지 않습니다.");
        HashSet<String> keys = new HashSet<>();
        for (int i = 0; i < conflicts.length(); i++) {
            JSONObject item = conflicts.optJSONObject(i);
            if (item == null || !item.has("path") || !item.has("name")) throw new IllegalStateException("중복 확인 응답이 올바르지 않습니다.");
            keys.add(item.optString("path", "") + String.valueOf((char) 0) + item.optString("name", ""));
        }
        return keys;
    }

    private void resolveNativeConflictsAndEnqueue(List<PendingNormalUpload> pending, int skipped, String source) {
        try {
            JSONObject response = ShnasApp.from(this).api().uploadPostJson("/api/v2/uploads/conflicts", nativeConflictBody(pending, null));
            Set<String> conflicts = nativeConflictKeys(response);
            if (conflicts.isEmpty()) {
                enqueueNativePending(pending, skipped, source);
                return;
            }
            runOnUiThread(() -> showNativeConflictDialog(pending, conflicts, skipped, source));
        } catch (Exception e) {
            finishNativeQueue(source, 0, skipped, e.getMessage() == null ? "중복 파일을 확인하지 못했습니다." : e.getMessage());
        }
    }

    private void showNativeConflictDialog(List<PendingNormalUpload> pending, Set<String> conflicts, int skipped, String source) {
        StringBuilder message = new StringBuilder("같은 이름의 항목 ").append(conflicts.size()).append("개가 이미 있습니다.\n\n");
        int shown = 0;
        for (PendingNormalUpload item : pending) {
            if (!conflicts.contains(item.key())) continue;
            if (shown++ < 12) message.append("• ").append(item.displayName()).append('\n');
        }
        if (conflicts.size() > 12) message.append("• 외 ").append(conflicts.size() - 12).append("개\n");
        message.append("\n전체 파일에 같은 작업을 적용합니다.");
        new AlertDialog.Builder(this)
                .setTitle("중복 파일 확인")
                .setMessage(message.toString())
                .setNegativeButton("취소", (dialog, which) -> Toast.makeText(this, "업로드를 취소했습니다.", Toast.LENGTH_SHORT).show())
                .setNeutralButton("전체 건너뛰기", (dialog, which) -> finishNativeConflictChoice(pending, conflicts, skipped, source, false))
                .setPositiveButton("전체 덮어쓰기", (dialog, which) -> finishNativeConflictChoice(pending, conflicts, skipped, source, true))
                .show();
    }

    private void finishNativeConflictChoice(List<PendingNormalUpload> pending, Set<String> conflicts, int skipped, String source, boolean overwrite) {
        Toast.makeText(this, overwrite ? "기존 파일을 처리하는 중입니다…" : "중복 파일을 건너뛰는 중입니다…", Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            try {
                if (overwrite) {
                    JSONObject body = nativeConflictBody(pending, conflicts).put("policy", "overwrite");
                    JSONObject response = ShnasApp.from(this).api().uploadPostJson("/api/v2/uploads/conflicts/resolve", body);
                    if (response.optInt("v", 0) != 1 || !response.has("resolved") || !response.has("missing")) throw new IllegalStateException("기존 파일을 처리하지 못했습니다.");
                }
                ArrayList<PendingNormalUpload> selected = new ArrayList<>();
                for (PendingNormalUpload item : pending) if (overwrite || !conflicts.contains(item.key())) selected.add(item);
                enqueueNativePending(selected, skipped + (pending.size() - selected.size()), source);
            } catch (Exception e) {
                finishNativeQueue(source, 0, skipped, e.getMessage() == null ? "기존 파일을 처리하지 못했습니다." : e.getMessage());
            }
        }, "shnas-conflict-choice").start();
    }

    private void enqueueNativePending(List<PendingNormalUpload> pending, int skipped, String source) {
        int added = 0;
        try {
            UploadDb db = ShnasApp.from(this).uploads();
            for (PendingNormalUpload item : pending) {
                db.insertNormal(item.uri.toString(), item.name, item.mime, item.size, item.modified, item.scope, item.path, item.retain);
                added++;
            }
        } catch (Exception e) {
            finishNativeQueue(source, added, skipped, e.getMessage() == null ? "업로드 큐에 추가하지 못했습니다." : e.getMessage());
            return;
        }
        finishNativeQueue(source, added, skipped, "");
    }

    private void resolveNativeVaultConflictsAndEnqueue(List<PendingNormalUpload> pending, int skipped, String source, String vaultId, String sealedVaultKey) {
        byte[] folderKey = null;
        try {
            folderKey = ShnasApp.from(this).secure().unseal(sealedVaultKey);
            if (folderKey.length != 32) throw new IllegalStateException("보안 폴더 키를 복원하지 못했습니다.");
            Map<String, String> existing = new HashMap<>();
            // Names are encrypted, so the client must inspect every item for a
            // complete duplicate check. Keep that guarantee, but page the
            // ciphertext metadata so a large vault is never materialized as one
            // oversized JSON response.
            String cursor = "";
            do {
                StringBuilder request = new StringBuilder("/api/v2/vault?paged=1&vault_id=")
                        .append(Uri.encode(vaultId)).append("&limit=200");
                if (!cursor.isEmpty()) request.append("&cursor=").append(Uri.encode(cursor));
                JSONObject page = ShnasApp.from(this).api().getJson(request.toString());
                JSONArray vaults = page.optJSONArray("vaults");
                JSONObject folder = vaults == null || vaults.length() == 0
                        ? null : vaults.optJSONObject(0);
                if (folder == null || !vaultId.equals(folder.optString("id", ""))) {
                    throw new IllegalStateException("보안 폴더를 찾을 수 없습니다.");
                }
                JSONArray items = folder.optJSONArray("items");
                if (items != null) {
                    for (int i = 0; i < items.length(); i++) {
                        JSONObject item = items.optJSONObject(i);
                        if (item == null) continue;
                        JSONObject metadata = VaultCrypto.decryptMetadata(item, folderKey);
                        String logical = nativeVaultLogicalName(metadata.optString("name", ""));
                        String itemId = item.optString("id", "");
                        if (!logical.isEmpty() && !itemId.isEmpty()) existing.put(logical, itemId);
                    }
                }
                String next = page.optString("next_cursor", "");
                if (next.equals(cursor)) throw new IllegalStateException("보안 폴더 목록 커서가 반복됩니다.");
                cursor = next;
            } while (!cursor.isEmpty());

            Map<String, String> conflicts = new HashMap<>();
            for (PendingNormalUpload item : pending) {
                String logical = nativeVaultLogicalName(item.name);
                String existingId = existing.get(logical);
                if (existingId != null && !existingId.isEmpty()) conflicts.put(logical, existingId);
            }
            if (conflicts.isEmpty()) {
                enqueueNativeVaultPending(pending, skipped, source, vaultId, sealedVaultKey);
                return;
            }
            Map<String, String> conflictCopy = new HashMap<>(conflicts);
            runOnUiThread(() -> showNativeVaultConflictDialog(pending, conflictCopy, skipped, source, vaultId, sealedVaultKey));
        } catch (Exception e) {
            finishNativeQueue(source, 0, skipped, e.getMessage() == null ? "보안 폴더의 중복 파일을 확인하지 못했습니다." : e.getMessage());
        } finally {
            if (folderKey != null) Arrays.fill(folderKey, (byte) 0);
        }
    }

    private void showNativeVaultConflictDialog(List<PendingNormalUpload> pending, Map<String, String> conflicts, int skipped, String source, String vaultId, String sealedVaultKey) {
        StringBuilder message = new StringBuilder("같은 경로의 보안 파일 ").append(conflicts.size()).append("개가 이미 있습니다.\n\n");
        int shown = 0;
        for (PendingNormalUpload item : pending) {
            if (!conflicts.containsKey(nativeVaultLogicalName(item.name))) continue;
            if (shown++ < 12) message.append("• ").append(item.displayName()).append('\n');
        }
        if (conflicts.size() > 12) message.append("• 외 ").append(conflicts.size() - 12).append("개\n");
        message.append("\n전체 파일에 같은 작업을 적용합니다.");
        new AlertDialog.Builder(this)
                .setTitle("중복 파일 확인")
                .setMessage(message.toString())
                .setNegativeButton("취소", (dialog, which) -> Toast.makeText(this, "업로드를 취소했습니다.", Toast.LENGTH_SHORT).show())
                .setNeutralButton("전체 건너뛰기", (dialog, which) -> finishNativeVaultConflictChoice(pending, conflicts, skipped, source, vaultId, sealedVaultKey, false))
                .setPositiveButton("전체 덮어쓰기", (dialog, which) -> finishNativeVaultConflictChoice(pending, conflicts, skipped, source, vaultId, sealedVaultKey, true))
                .show();
    }

    private void finishNativeVaultConflictChoice(List<PendingNormalUpload> pending, Map<String, String> conflicts, int skipped, String source, String vaultId, String sealedVaultKey, boolean overwrite) {
        Toast.makeText(this, overwrite ? "기존 보안 파일을 처리하는 중입니다…" : "중복 보안 파일을 건너뛰는 중입니다…", Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            try {
                if (overwrite) {
                    for (String itemId : new HashSet<>(conflicts.values())) {
                        ShnasApp.from(this).api().deleteJson("/api/v2/vault/items/" + Uri.encode(itemId));
                    }
                }
                ArrayList<PendingNormalUpload> selected = new ArrayList<>();
                for (PendingNormalUpload item : pending) {
                    if (overwrite || !conflicts.containsKey(nativeVaultLogicalName(item.name))) selected.add(item);
                }
                enqueueNativeVaultPending(selected, skipped + (pending.size() - selected.size()), source, vaultId, sealedVaultKey);
            } catch (Exception e) {
                finishNativeQueue(source, 0, skipped, e.getMessage() == null ? "기존 보안 파일을 처리하지 못했습니다." : e.getMessage());
            }
        }, "shnas-vault-conflict-choice").start();
    }

    private void enqueueNativeVaultPending(List<PendingNormalUpload> pending, int skipped, String source, String vaultId, String sealedVaultKey) {
        int added = 0;
        try {
            UploadDb db = ShnasApp.from(this).uploads();
            for (PendingNormalUpload item : pending) {
                db.insertVault(item.uri.toString(), nativeVaultLogicalName(item.name), item.mime, item.size, item.modified, vaultId, sealedVaultKey);
                added++;
            }
        } catch (Exception e) {
            finishNativeQueue(source, added, skipped, e.getMessage() == null ? "보안 파일을 업로드 큐에 추가하지 못했습니다." : e.getMessage());
            return;
        }
        finishNativeQueue(source, added, skipped, "");
    }

    private void finishNativeQueue(String source, int count, int skipped, String error) {
        final String message = error == null ? "" : error;
        Log.d(TAG, source + " finished added=" + count + " skipped=" + skipped + " error=" + (message.isEmpty() ? "none" : message));
        runOnUiThread(() -> {
            if (count > 0) {
                boolean scheduled = UploadScheduler.scheduleFromForeground(this);
                if (web != null) web.evaluateJavascript("window.__shnasSyncNativeUploads?.()", null);
                String suffix = skipped > 0 ? " · " + skipped + "개 제외" : "";
                Toast.makeText(this, count + "개 파일을 백그라운드 업로드에 추가했습니다." + suffix + (scheduled ? "" : " 큐에서 재시도하세요."), Toast.LENGTH_SHORT).show();
            } else if (!message.isEmpty()) {
                Toast.makeText(this, message, Toast.LENGTH_LONG).show();
            } else if (skipped > 0) {
                Toast.makeText(this, "업로드할 파일이 없습니다. 중복 또는 파일 크기 확인 실패 항목을 제외했습니다.", Toast.LENGTH_LONG).show();
            }
        });
    }

    private String safeCookies() {
        try {
            String value = CookieManager.getInstance().getCookie(home());
            return value == null ? "" : value;
        } catch (Exception ignored) { return ""; }
    }

    private boolean syncBrowserSession(JSONObject context) {
        String csrf = context.optString("csrf", ""), user = context.optString("user", "");
        if (context.optBoolean("guest", false) || csrf.isEmpty() || browserCookies.isEmpty()) return false;
        ShnasApp.from(this).session().adoptBrowserSession(browserCookies, csrf, user);
        UploadScheduler.reconcileRemoteCleanup(this);
        return ShnasApp.from(this).session().hasSession();
    }

    private void installBridgeScript() {
        if (web == null) return;
        web.evaluateJavascript(NATIVE_BRIDGE_SCRIPT, null);
    }

    private void clearNativeSecrets() {
        preparedVaultId = "";
        preparedVaultKey = "";
        pendingFolderContext = "";
        pendingFolderVault = false;
        pendingFolderVaultId = "";
        pendingFolderVaultKey = "";
        pendingFileContext = "";
        pendingFileVault = false;
        pendingFileVaultId = "";
        pendingFileVaultKey = "";
        pendingNativeFilePicker = false;
        clearPickedUris();
    }


    private void dispatchPasskeyState(String operation, String state, String code, String message) {
        JSONObject detail = new JSONObject();
        try {
            detail.put("operation", operation == null ? "" : operation);
            detail.put("state", state == null ? "" : state);
            detail.put("code", code == null ? "" : code);
            detail.put("message", message == null ? "" : message);
        } catch (Exception ignored) { }
        String payload = detail.toString();
        runOnUiThread(() -> {
            if (web == null || !trustedPage) return;
            web.evaluateJavascript("window.dispatchEvent(new CustomEvent('shnas:android-passkey',{detail:" + payload + "}));", null);
        });
    }

    private String passkeyFriendly(Exception e) {
        if (e instanceof ApiException) {
            String code = ((ApiException) e).code;
            if ("passkey-unavailable".equals(code)) return "이 계정에 등록된 Passkey가 없습니다. 설정에서 먼저 이 기기를 등록하세요.";
            if ("passkey-login-throttled".equals(code)) return "Passkey 시도가 너무 많습니다. 잠시 후 다시 시도하세요.";
            if ("passkey-challenge-invalid".equals(code)) return "Passkey 요청이 만료되었습니다. 다시 시도하세요.";
            if ("passkey-verification-failed".equals(code)) return "Passkey 확인에 실패했습니다. 다시 시도하거나 비밀번호로 로그인하세요.";
            if ("step-up-required".equals(code) || "step-up-session-invalid".equals(code)) return "기존 인증수단을 다시 확인한 뒤 시도하세요.";
            if ("step-up-existing-factor-required".equals(code)) return "등록된 인증 앱의 새 코드 또는 기존 패스키로 확인하세요.";
            if ("step-up-method-unavailable".equals(code)) return "등록된 인증수단을 사용하거나 관리자에게 계정 복구를 요청하세요.";
            if ("step-up-throttled".equals(code)) return "보안 확인 요청이 많습니다. 잠시 후 다시 시도하세요.";
            if ("passkey-recent-login-required".equals(code)) return "보안을 위해 현재 비밀번호를 다시 확인한 뒤 등록해 주세요.";
            if ("passkey-already-registered".equals(code)) return "이미 등록된 Passkey입니다.";
        }
        String message = e == null ? "" : e.getMessage();
        return message == null || message.trim().isEmpty() ? "Passkey 작업을 완료하지 못했습니다." : message;
    }

    private String passkeyCode(Exception e) {
        return e instanceof ApiException ? ((ApiException) e).code : "passkey-native-error";
    }

    private boolean beginNativePasskeyLogin(String rawUsername) {
        if (!trustedPage || credentialManager == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return false;
        String username = rawUsername == null ? "" : rawUsername.trim();
        if (username.isEmpty()) return false;
        if (passkeySignal != null) passkeySignal.cancel();
        dispatchPasskeyState("login", "working", "", "Android 보안 확인을 준비하는 중입니다…");
        passkeyIo.execute(() -> {
            try {
                JSONObject start = ShnasApp.from(this).api().passkeyAuthStart(username);
                String challengeId = start.getString("challenge_id");
                String options = start.getJSONObject("options").toString();
                runOnUiThread(() -> requestNativePasskeyLogin(username, challengeId, options));
            } catch (Exception e) {
                dispatchPasskeyState("login", "error", passkeyCode(e), passkeyFriendly(e));
            }
        });
        return true;
    }

    private void requestNativePasskeyLogin(String username, String challengeId, String options) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            dispatchPasskeyState("login", "error", "passkey-platform-unsupported", "Android 9 이상에서 Passkey를 사용할 수 있습니다.");
            return;
        }
        try {
            passkeySignal = new CancellationSignal();
            GetPublicKeyCredentialOption option = new GetPublicKeyCredentialOption(options, null, Collections.emptySet());
            GetCredentialRequest request = new GetCredentialRequest.Builder().addCredentialOption(option).build();
            credentialManager.getCredentialAsync(this, request, passkeySignal, passkeyMain,
                    new CredentialManagerCallback<GetCredentialResponse, GetCredentialException>() {
                        @Override public void onResult(GetCredentialResponse response) {
                            Credential credential = response.getCredential();
                            if (!(credential instanceof PublicKeyCredential)) {
                                dispatchPasskeyState("login", "error", "passkey-native-response", "지원되지 않는 Passkey 응답입니다.");
                                return;
                            }
                            String credentialJson = ((PublicKeyCredential) credential).getAuthenticationResponseJson();
                            passkeyIo.execute(() -> finishNativePasskeyLogin(username, challengeId, credentialJson));
                        }
                        @Override public void onError(GetCredentialException e) {
                            if (e instanceof NoCredentialException) {
                                dispatchPasskeyState("login", "error", "passkey-unavailable", "이 계정에 등록된 Passkey가 없습니다. 비밀번호로 로그인해 주세요.");
                                return;
                            }
                            dispatchPasskeyState("login", "error", "passkey-cancelled", passkeyFriendly(e));
                        }
                    });
        } catch (Exception e) {
            dispatchPasskeyState("login", "error", passkeyCode(e), passkeyFriendly(e));
        }
    }

    private void finishNativePasskeyLogin(String username, String challengeId, String credentialJson) {
        try {
            JSONObject result = ShnasApp.from(this).api().passkeyAuthFinish(username, challengeId, credentialJson);
            if (result.optBoolean("restricted", false)) {
                dispatchPasskeyState("login", "error", "password-change-required", "먼저 비밀번호를 변경해야 합니다. 비밀번호로 로그인해 주세요.");
                return;
            }
            runOnUiThread(() -> {
                CookieManager cookies = CookieManager.getInstance();
                seedNativeSessionCookies(cookies);
                browserCookies = ShnasApp.from(ShellActivity.this).session().cookieHeader();
                dispatchPasskeyState("login", "success", "", "지문 / Passkey 로그인이 완료되었습니다.");
                if (web != null) web.postDelayed(() -> web.loadUrl(home() + "?android_build=" + appVersionCode() + "&passkey=1"), 120);
            });
        } catch (Exception e) {
            dispatchPasskeyState("login", "error", passkeyCode(e), passkeyFriendly(e));
        }
    }

    private void dispatchStepUp(String requestId, JSONObject proof, String error) {
        if (!requestId.equals(stepUpRequestId)) return;
        stepUpRequestId = "";
        JSONObject detail = new JSONObject();
        try {
            detail.put("request_id", requestId);
            if (proof != null) detail.put("proof", proof);
            if (error != null && !error.isEmpty()) detail.put("error", error);
        } catch (Exception ignored) { return; }
        String payload = detail.toString();
        runOnUiThread(() -> {
            if (web == null || !trustedPage) return;
            web.evaluateJavascript("window.dispatchEvent(new CustomEvent('shnas:android-step-up',{detail:" + payload + "}));", null);
        });
    }

    private boolean beginNativePasskeyReauthentication(String rawContext) {
        if (!trustedPage || credentialManager == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return false;
        final String requestId, purpose, target;
        try {
            JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
            requestId = context.optString("request_id", "");
            purpose = context.optString("purpose", "");
            target = context.optString("target", "");
            if (!requestId.matches("[A-Za-z0-9-]{20,80}") || purpose.length() > 64 || target.length() > 128) return false;
            browserCookies = safeCookies();
            if (!syncBrowserSession(context)) return false;
        } catch (Exception error) { return false; }
        stepUpRequestId = requestId;
        if (passkeySignal != null) passkeySignal.cancel();
        passkeyIo.execute(() -> {
            try {
                JSONObject start = ShnasApp.from(this).api().passkeyReauthStart(purpose, target);
                String challengeId = start.getString("challenge_id");
                String options = start.getJSONObject("options").toString();
                runOnUiThread(() -> requestNativePasskeyReauthentication(requestId, challengeId, options));
            } catch (Exception error) { dispatchStepUp(requestId, null, passkeyCode(error)); }
        });
        return true;
    }

    private void requestNativePasskeyReauthentication(String requestId, String challengeId, String options) {
        if (!requestId.equals(stepUpRequestId)) return;
        try {
            passkeySignal = new CancellationSignal();
            GetPublicKeyCredentialOption option = new GetPublicKeyCredentialOption(options, null, Collections.emptySet());
            GetCredentialRequest request = new GetCredentialRequest.Builder().addCredentialOption(option).build();
            credentialManager.getCredentialAsync(this, request, passkeySignal, passkeyMain,
                    new CredentialManagerCallback<GetCredentialResponse, GetCredentialException>() {
                        @Override public void onResult(GetCredentialResponse response) {
                            Credential credential = response.getCredential();
                            if (!(credential instanceof PublicKeyCredential)) {
                                dispatchStepUp(requestId, null, "passkey-verification-failed"); return;
                            }
                            String credentialJson = ((PublicKeyCredential) credential).getAuthenticationResponseJson();
                            passkeyIo.execute(() -> {
                                if (!requestId.equals(stepUpRequestId)) return;
                                try { dispatchStepUp(requestId, ShnasApp.from(ShellActivity.this).api().passkeyReauthFinish(challengeId, credentialJson), null); }
                                catch (Exception error) { dispatchStepUp(requestId, null, passkeyCode(error)); }
                            });
                        }
                        @Override public void onError(GetCredentialException error) {
                            dispatchStepUp(requestId, null, "passkey-verification-failed");
                        }
                    });
        } catch (Exception error) { dispatchStepUp(requestId, null, passkeyCode(error)); }
    }

    private boolean beginNativePasskeyRegistration(String rawContext) {
        if (!trustedPage || credentialManager == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return false;
        final String stepUpToken;
        try {
            JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
            stepUpToken = context.optString("step_up_token", "");
            if (!stepUpToken.matches("[A-Za-z0-9_-]{32,128}")) {
                dispatchPasskeyState("register", "error", "step-up-required", "기존 인증수단을 확인하고 등록을 다시 시작하세요.");
                return false;
            }
            browserCookies = safeCookies();
            if (!syncBrowserSession(context)) {
                dispatchPasskeyState("register", "error", "auth-required", "로그인 상태를 확인한 뒤 다시 시도하세요.");
                return false;
            }
        } catch (Exception e) {
            dispatchPasskeyState("register", "error", "invalid-context", "로그인 상태를 확인하지 못했습니다.");
            return false;
        }
        if (passkeySignal != null) passkeySignal.cancel();
        dispatchPasskeyState("register", "working", "", "Android Passkey 등록을 준비하는 중입니다…");
        passkeyIo.execute(() -> {
            try {
                JSONObject start = ShnasApp.from(this).api().passkeyRegisterStart(stepUpToken);
                String challengeId = start.getString("challenge_id");
                String options = start.getJSONObject("options").toString();
                runOnUiThread(() -> requestNativePasskeyRegistration(challengeId, options));
            } catch (Exception e) {
                dispatchPasskeyState("register", "error", passkeyCode(e), passkeyFriendly(e));
            }
        });
        return true;
    }

    private void requestNativePasskeyRegistration(String challengeId, String options) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            dispatchPasskeyState("register", "error", "passkey-platform-unsupported", "Android 9 이상에서 Passkey를 사용할 수 있습니다.");
            return;
        }
        try {
            passkeySignal = new CancellationSignal();
            CreatePublicKeyCredentialRequest request = new CreatePublicKeyCredentialRequest(options, null, false, null, false, false);
            credentialManager.createCredentialAsync(this, request, passkeySignal, passkeyMain,
                    new CredentialManagerCallback<CreateCredentialResponse, CreateCredentialException>() {
                        @Override public void onResult(CreateCredentialResponse response) {
                            if (!(response instanceof CreatePublicKeyCredentialResponse)) {
                                dispatchPasskeyState("register", "error", "passkey-native-response", "지원되지 않는 Passkey 등록 응답입니다.");
                                return;
                            }
                            String credentialJson = ((CreatePublicKeyCredentialResponse) response).getRegistrationResponseJson();
                            passkeyIo.execute(() -> finishNativePasskeyRegistration(challengeId, credentialJson));
                        }
                        @Override public void onError(CreateCredentialException e) {
                            dispatchPasskeyState("register", "error", "passkey-cancelled", passkeyFriendly(e));
                        }
                    });
        } catch (Exception e) {
            dispatchPasskeyState("register", "error", passkeyCode(e), passkeyFriendly(e));
        }
    }

    private void finishNativePasskeyRegistration(String challengeId, String credentialJson) {
        try {
            String label = (Build.MANUFACTURER + " " + Build.MODEL).trim();
            ShnasApp.from(this).api().passkeyRegisterFinish(challengeId, credentialJson, label.isEmpty() ? "Android" : label);
            dispatchPasskeyState("register", "success", "", "이 기기의 지문 / Passkey 등록이 완료되었습니다.");
        } catch (Exception e) {
            dispatchPasskeyState("register", "error", passkeyCode(e), passkeyFriendly(e));
        }
    }

    private final class NativeBridge {
        @JavascriptInterface public boolean supportsPasskeys() {
            return trustedPage && credentialManager != null;
        }

        /**
         * The page reports which web bundle it is running so the shell can drop a
         * stale WebView cache without waiting for an APK update.
         */
        @JavascriptInterface public void reportAssetVersion(String assetVersion) {
            if (!trustedPage) return;
            final String value = assetVersion;
            runOnUiThread(() -> refreshWebCacheForAssetVersion(value));
        }

        @JavascriptInterface public String passkeyDeviceLabel() {
            String label = (Build.MANUFACTURER + " " + Build.MODEL).trim();
            return label.isEmpty() ? "Android" : label;
        }

        @JavascriptInterface public boolean beginPasskeyLogin(String username) {
            return beginNativePasskeyLogin(username);
        }

        @JavascriptInterface public boolean beginPasskeyReauthentication(String rawContext) {
            return beginNativePasskeyReauthentication(rawContext);
        }

        @JavascriptInterface public void cancelPasskeyReauthentication(String requestId) {
            if (!trustedPage || requestId == null) return;
            runOnUiThread(() -> {
                if (!requestId.equals(stepUpRequestId)) return;
                stepUpRequestId = "";
                if (passkeySignal != null) passkeySignal.cancel();
            });
        }

        @JavascriptInterface public boolean beginPasskeyRegistration(String rawContext) {
            return beginNativePasskeyRegistration(rawContext);
        }

        @JavascriptInterface public boolean setDirectUpload(String base, String bearer, long expires) {
            if (!trustedPage) return false;
            try {
                Uri uri = Uri.parse(base);
                if (!TrustedOrigin.base(base, ServerAddress.uploadAuthority())) return false;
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
                Log.d(TAG, "Vault key prepared by WebCrypto vault=" + vaultId);
                return true;
            } catch (Exception e) { Log.e(TAG, "WebCrypto vault key preparation failed", e); return false; }
            finally { if (raw != null) Arrays.fill(raw, (byte) 0); }
        }

        /**
         * Unlock the vault for the native upload queue. The raw folder key only
         * exists for the duration of this call and is sealed with the Android
         * Keystore before it is retained by the bridge.
         */
        @JavascriptInterface public boolean unlockVault(String vaultId, String rawFolder, String passphrase) {
            return !unlockVaultKey(vaultId, rawFolder, passphrase).isEmpty();
        }

        /** Returns the already verified data key so the WebView does not run PBKDF2 a second time. */
        @JavascriptInterface public String unlockVaultKey(String vaultId, String rawFolder, String passphrase) {
            if (!trustedPage || vaultId == null || vaultId.isEmpty() || rawFolder == null || passphrase == null) return "";
            byte[] raw = null;
            try {
                JSONObject folder = new JSONObject(rawFolder);
                if (!vaultId.equals(folder.optString("id", ""))) return "";
                raw = VaultCrypto.unlockFolder(folder, passphrase);
                if (raw.length != 32) return "";
                preparedVaultKey = ShnasApp.from(ShellActivity.this).secure().seal(raw);
                preparedVaultId = vaultId;
                Log.d(TAG, "Vault unlocked natively vault=" + vaultId);
                return VaultCrypto.b64s(raw);
            } catch (Exception e) {
                Log.e(TAG, "Native vault unlock failed vault=" + vaultId, e);
                return "";
            } finally {
                if (raw != null) Arrays.fill(raw, (byte) 0);
            }
        }

        @JavascriptInterface public boolean isVaultPrepared(String vaultId) {
            return trustedPage && vaultId != null && vaultId.equals(preparedVaultId) && !preparedVaultKey.isEmpty();
        }

        @JavascriptInterface public void clearPreparedVault() {
            if (trustedPage) {
                preparedVaultId = "";
                preparedVaultKey = "";
                pendingFolderContext = "";
                pendingFolderVault = false;
                pendingFolderVaultId = "";
                pendingFolderVaultKey = "";
                pendingFileContext = "";
                pendingFileVault = false;
                pendingFileVaultId = "";
                pendingFileVaultKey = "";
                pendingNativeFilePicker = false;
            }
        }

        @JavascriptInterface public boolean openAutoBackupSettings(String rawContext) {
            if (!trustedPage) return false;
            try {
                JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
                browserCookies = safeCookies();
                if (!syncBrowserSession(context)) return false;
                runOnUiThread(() -> startActivity(new Intent(ShellActivity.this, AutoBackupActivity.class)));
                return true;
            } catch (Exception e) {
                Log.w(TAG, "Could not open automatic media backup settings", e);
                return false;
            }
        }

        @JavascriptInterface public String queueSnapshot() {
            if (!trustedPage) return "[]";
            try {
                JSONArray out = new JSONArray();
                long cutoff = System.currentTimeMillis() - 5 * 60_000L;
                long queueSpeed = UploadEngine.currentOverallSpeedBps(), queueSpeedUpdated = UploadEngine.currentOverallSpeedUpdated();
                for (UploadDb.Job job : ShnasApp.from(ShellActivity.this).uploads().allOldestFirst()) {
                    if ("revoked".equals(job.state)) continue;
                    if ("done".equals(job.state) && job.updated < cutoff) continue;
                    JSONObject row = new JSONObject();
                    row.put("id", job.id); row.put("name", job.name); row.put("kind", job.kind);
                    String destination = job.path == null ? "" : job.path.trim();
                    String displayName = destination.isEmpty() ? job.name : destination + "/" + job.name;
                    row.put("displayName", displayName); row.put("scope", job.scope); row.put("path", job.path == null ? "" : job.path); row.put("vaultId", job.vaultId == null ? "" : job.vaultId);
                    row.put("size", job.size); row.put("done", job.effectiveDoneBytes()); row.put("confirmedDone", job.doneBytes); row.put("liveBytes", job.liveBytes); row.put("percent", job.percent()); row.put("speedBps", job.speedBps); row.put("speedUpdated", job.speedUpdated); row.put("overallSpeedBps", queueSpeed); row.put("overallSpeedUpdated", queueSpeedUpdated); row.put("state", job.state);
                    row.put("partSize", job.partSize); row.put("attempts", job.attempts); row.put("remaining", job.remaining());
                    row.put("error", job.error == null ? "" : job.error); row.put("created", job.created); row.put("updated", job.updated);
                    out.put(row);
                }
                return out.toString();
            } catch (Exception ignored) { return "[]"; }
        }

        @JavascriptInterface public boolean pauseUpload(String id) {
            if (!trustedPage || id == null || id.isEmpty()) return false;
            return UploadScheduler.pauseOne(ShellActivity.this, id);
        }

        @JavascriptInterface public boolean resumeUpload(String id) {
            if (!trustedPage || id == null || id.isEmpty()) return false;
            return UploadScheduler.resumeOne(ShellActivity.this, id);
        }

        @JavascriptInterface public boolean resumeAllUploads() {
            if (!trustedPage) return false;
            return UploadScheduler.resumeAllFromForeground(ShellActivity.this);
        }

        @JavascriptInterface public boolean cancelUpload(String id) {
            if (!trustedPage || id == null || id.isEmpty()) return false;
            return UploadScheduler.cancelOne(ShellActivity.this, id);
        }

        @JavascriptInterface public boolean removeFailedUpload(String id) {
            if (!trustedPage || id == null || id.isEmpty()) return false;
            return UploadScheduler.removeFailed(ShellActivity.this, id);
        }

        @JavascriptInterface public int clearFailedUploads() {
            if (!trustedPage) return 0;
            return UploadScheduler.clearFailed(ShellActivity.this);
        }

        @JavascriptInterface public boolean pickFolder(String rawContext, boolean vault) {
            if (!trustedPage || rawContext == null || rawContext.isEmpty()) return false;
            try {
                JSONObject context = new JSONObject(rawContext);
                browserCookies = safeCookies();
                boolean sessionReady = syncBrowserSession(context);
                if (!sessionReady) Log.w(TAG, "Folder picker opened before native session sync; queue will retry sync");
                if (vault && (preparedVaultId.isEmpty() || preparedVaultKey.isEmpty())) {
                    Log.w(TAG, "Vault folder picker rejected because native key is not prepared");
                    return false;
                }
                pendingFolderContext = rawContext; pendingFolderVault = vault;
                pendingFolderVaultId = vault ? preparedVaultId : "";
                pendingFolderVaultKey = vault ? preparedVaultKey : "";
                Log.d(TAG, "Opening native folder picker vault=" + vault + " sessionReady=" + sessionReady);
                runOnUiThread(() -> {
                    Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
                    try { startActivityForResult(picker, PICK_FOLDER); }
                    catch (Exception e) {
                        pendingFolderContext = ""; pendingFolderVault = false; pendingFolderVaultId = ""; pendingFolderVaultKey = "";
                        Log.e(TAG, "Native folder picker failed to launch", e);
                        Toast.makeText(ShellActivity.this, "폴더 선택기를 열 수 없습니다.", Toast.LENGTH_SHORT).show();
                    }
                });
                return true;
            } catch (Exception e) { Log.e(TAG, "Native folder picker request failed", e); return false; }
        }

        @JavascriptInterface public boolean pickFiles(String rawContext, boolean vault) {
            if (!trustedPage || rawContext == null || rawContext.isEmpty()) return false;
            try {
                JSONObject context = new JSONObject(rawContext);
                if (context.optBoolean("guest", false)) return false;
                browserCookies = safeCookies();
                boolean sessionReady = syncBrowserSession(context);
                if (!sessionReady) Log.w(TAG, "File picker opened before native session sync; queue will retry sync");
                if (vault && (preparedVaultId.isEmpty() || preparedVaultKey.isEmpty())) {
                    Log.w(TAG, "Vault file picker rejected because native key is not prepared");
                    return false;
                }
                pendingFileContext = rawContext; pendingFileVault = vault;
                pendingFileVaultId = vault ? preparedVaultId : "";
                pendingFileVaultKey = vault ? preparedVaultKey : "";
                pendingNativeFilePicker = true;
                clearPickedUris();
                Log.d(TAG, "Opening native file picker vault=" + vault + " sessionReady=" + sessionReady);
                runOnUiThread(() -> {
                    Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                            .addCategory(Intent.CATEGORY_OPENABLE)
                            .setType("*/*")
                            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
                    try { startActivityForResult(picker, PICK_FILES); }
                    catch (Exception e) {
                        pendingFileContext = ""; pendingFileVault = false; pendingFileVaultId = ""; pendingFileVaultKey = ""; pendingNativeFilePicker = false;
                        Log.e(TAG, "Native file picker failed to launch", e);
                        Toast.makeText(ShellActivity.this, "파일 선택기를 열 수 없습니다.", Toast.LENGTH_SHORT).show();
                    }
                });
                return true;
            } catch (Exception e) { Log.e(TAG, "Native file picker request failed", e); return false; }
        }

        @JavascriptInterface public int enqueueNormal(String rawContext) {
            if (!trustedPage) return 0;
            List<Uri> uris = takePickedUris();
            if (uris.isEmpty()) return 0;
            try {
                JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
                if (context.optBoolean("guest", false)) return 0;
                if (!syncBrowserSession(context)) return 0;
                String scope = context.optString("scope", "home"), path = context.optString("path", "");
                long retain = Math.max(0, Math.min(86_400, context.optLong("retain", 0)));
                int skipped = 0;
                ArrayList<PendingNormalUpload> pending = new ArrayList<>();
                for (Uri uri : uris) {
                    FileSource.persistReadPermission(ShellActivity.this, uri);
                    FileSource.Meta meta = FileSource.meta(ShellActivity.this, uri);
                    if (meta.size < 0) { skipped++; continue; }
                    pending.add(new PendingNormalUpload(uri, meta.name, meta.mime, meta.size, meta.modified, scope, path, retain));
                }
                final int skippedCount = skipped;
                if (pending.isEmpty()) {
                    finishNativeQueue("Browser file queue", 0, skippedCount, "");
                    return 0;
                }
                new Thread(() -> resolveNativeConflictsAndEnqueue(pending, skippedCount, "Browser file queue"), "shnas-browser-conflict-check").start();
                // The queue is being processed asynchronously. Tell the JS
                // change handler not to fall back to a second web upload.
                return -1;
            } catch (Exception ignored) { return 0; }
        }

        @JavascriptInterface public int enqueueVault(String rawContext) {
            if (!trustedPage || preparedVaultId.isEmpty() || preparedVaultKey.isEmpty()) return 0;
            List<Uri> uris = takePickedUris();
            if (uris.isEmpty()) return 0;
            try {
                JSONObject context = new JSONObject(rawContext == null ? "{}" : rawContext);
                if (!syncBrowserSession(context)) return 0;
                String vaultId = preparedVaultId, sealedKey = preparedVaultKey;
                int skipped = 0;
                ArrayList<PendingNormalUpload> pending = new ArrayList<>();
                for (Uri uri : uris) {
                    FileSource.persistReadPermission(ShellActivity.this, uri);
                    FileSource.Meta meta = FileSource.meta(ShellActivity.this, uri);
                    if (meta.size < 0) { skipped++; continue; }
                    pending.add(new PendingNormalUpload(uri, nativeVaultLogicalName(meta.name), meta.mime, meta.size, meta.modified, "vault", "", 0));
                }
                final int skippedCount = skipped;
                if (pending.isEmpty()) {
                    finishNativeQueue("Browser secure file queue", 0, skippedCount, "");
                    return 0;
                }
                new Thread(() -> resolveNativeVaultConflictsAndEnqueue(pending, skippedCount, "Browser secure file queue", vaultId, sealedKey), "shnas-browser-vault-conflict-check").start();
                // The full vault preflight is asynchronous. Do not let the
                // WebView enqueue the same files through its fallback path.
                return -1;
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
          const nativeOriginalUnlockVaultKey = typeof unlockVaultKey === 'function' ? unlockVaultKey : null;
          if (nativeOriginalUnlockVaultKey) unlockVaultKey = async function(folder, passphrase){
            const key=await nativeOriginalUnlockVaultKey(folder, passphrase);
            // PBKDF2 must stay asynchronous in the WebView. Calling the Java
            // bridge here performs 600,000 iterations synchronously on the
            // WebView/UI thread and makes a correct password look frozen.
            // Export only the already verified WebCrypto data key for the
            // native upload queue; this is a 32-byte operation.
            let raw=null;
            try{
              if(folder?.id&&key)ShNASAndroid.prepareVault(String(folder.id),b64(raw=new Uint8Array(await crypto.subtle.exportKey('raw',key))));
            }catch(_){ }
            finally{if(raw)raw.fill(0)}
            return key;
          };
          const nativeOriginalLockVault = typeof lockVault === 'function' ? lockVault : null;
          if (nativeOriginalLockVault) lockVault = function(...args){
            try { ShNASAndroid.clearPreparedVault?.(); } catch (_) {}
            return nativeOriginalLockVault.apply(this, args);
          };
          const nativeOriginalClearPrincipalState = typeof clearPrincipalState === 'function' ? clearPrincipalState : null;
          if (nativeOriginalClearPrincipalState) clearPrincipalState = function(...args){
            try { ShNASAndroid.clearPreparedVault?.(); } catch (_) {}
            return nativeOriginalClearPrincipalState.apply(this, args);
          };
          const nativeStates = new Map();
          const nativeDismissed = new Set();
          try {
            const saved=JSON.parse(localStorage.getItem('shnas-native-dismissed-v1')||'[]');
            if(Array.isArray(saved)) for(const id of saved) if(typeof id==='string'&&id) nativeDismissed.add(id);
          } catch (_) {}
          const persistNativeDismissed=()=>{try{localStorage.setItem('shnas-native-dismissed-v1',JSON.stringify([...nativeDismissed].slice(-200)))}catch(_){}};
          let nativeHadActiveRows = false;
          let nativeFailedCount = 0;
          const nativeSettled = status => ['done','expired','revoked'].includes(status);
          const nativeDismissible = status => ['done','failed','expired','revoked'].includes(status);
          const nativeActive = status => ['queued','uploading','retrying','verifying','paused','offline'].includes(status);
          const nativeOriginalUploadAction = typeof uploadAction === 'function' ? uploadAction : null;
          if (nativeOriginalUploadAction) uploadAction = u => {
            if (!u?.nativeId) return nativeOriginalUploadAction(u);
            if (nativeSettled(u.status)) return '';
            if (['uploading','queued','retrying','verifying'].includes(u.status)) return 'pause';
            if (['paused','offline'].includes(u.status)) return 'resume';
            if (u.status==='failed') return 'retry';
            return '';
          };
          let nativeVaultRefreshTimer = 0;
          let nativeFileRefreshTimer = 0;
          const requestNativeFileRefresh = () => {
            if (nativeFileRefreshTimer) clearTimeout(nativeFileRefreshTimer);
            nativeFileRefreshTimer = setTimeout(() => {
              nativeFileRefreshTimer = 0;
              try {
                if (typeof scheduleUploadBatchRefresh === 'function') { scheduleUploadBatchRefresh(); return; }
                if (typeof currentPage !== 'undefined' && currentPage === 'files' && typeof loadFiles === 'function') loadFiles();
              } catch (_) {}
            }, 250);
          };
          const requestNativeVaultRefresh = () => {
            if (nativeVaultRefreshTimer) clearTimeout(nativeVaultRefreshTimer);
            nativeVaultRefreshTimer = setTimeout(() => {
              nativeVaultRefreshTimer = 0;
              try {
                if (typeof refreshVault === 'function') {
                  Promise.resolve(refreshVault()).catch(() => {});
                  return;
                }
                if (typeof loadVaultSummary !== 'function') return;
                Promise.resolve(loadVaultSummary()).then(() => {
                  if (typeof vaultBrowsePath === 'function' && vaultBrowsePath() && typeof loadFiles === 'function') return loadFiles();
                  if (document.querySelector('#modal')?.open && typeof vaultKey !== 'undefined' && vaultKey && typeof renderVaultModal === 'function') renderVaultModal();
                  return null;
                }).catch(() => {});
              } catch (_) {}
            }, 250);
          };
          const syncNativeUploads = () => {
            try {
              const rows=JSON.parse(ShNASAndroid.queueSnapshot()||'[]'), seen=new Set();
              let failedCount=0;
              for (const [nativeOrder,row] of rows.entries()) {
                if (!row?.id || !Number.isFinite(Number(row.size))) continue;
                const nativeId=String(row.id);
                const status=['queued','uploading','retrying','verifying','done','failed','expired','paused','offline','revoked'].includes(String(row.state))?String(row.state):'uploading';
                if(status==='failed'||status==='expired') failedCount++;
                const previous=nativeStates.get(nativeId);
                nativeStates.set(nativeId,status);
                if(status==='revoked'){nativeDismissed.add(nativeId);persistNativeDismissed();continue;}
                if (status==='done' && previous!=='done') row.kind==='vault'?requestNativeVaultRefresh():requestNativeFileRefresh();
                if(status==='failed'&&previous===undefined){nativeDismissed.add(nativeId);persistNativeDismissed();continue;}
                if(status==='failed'&&previous&&previous!=='failed'){
                  nativeDismissed.delete(nativeId);persistNativeDismissed();
                  try{if(typeof setUploadPanelDismissed==='function')setUploadPanelDismissed(false)}catch(_){ }
                  try{if(typeof setUploadPanelExpanded==='function')setUploadPanelExpanded(true)}catch(_){ }
                }
                if (nativeActive(status)&&nativeDismissed.delete(nativeId)) persistNativeDismissed();
                if (nativeDismissed.has(nativeId)) continue;
                seen.add(nativeId);
                let job=uploads.find(u=>u.nativeId===nativeId);
                const size=Math.max(0,Number(row.size)||0), offset=Math.min(size,Math.max(0,Number(row.done)||0));
                const speed=Math.max(0,Number(row.speedBps)||0),speedUpdated=Math.max(0,Number(row.speedUpdated)||0),overallSpeed=Math.max(0,Number(row.overallSpeedBps)||0),overallSpeedUpdated=Math.max(0,Number(row.overallSpeedUpdated)||0);
                if(!job){
                  job={nativeId,nativeOrder,kind:row.kind==='vault'?'vault':'file',name:String(row.displayName||row.name||'upload'),size,type:'',scope:String(row.scope||''),path:String(row.path||''),vaultId:String(row.vaultId||''),generation:sessionGeneration,file:null,offset,percent:size?Math.floor(offset*100/size):100,speedBps:status==='uploading'?speed:0,speedUpdatedAt:status==='uploading'?speedUpdated:0,overallSpeedBps:overallSpeed,overallSpeedUpdatedAt:overallSpeedUpdated,status,error:String(row.error||''),controller:null,terminal:false,needsFile:false};
                  uploads.push(job);
                }else{
                  job.nativeOrder=nativeOrder;job.name=String(row.displayName||row.name||job.name);job.size=size;job.offset=offset;job.percent=size?Math.floor(offset*100/size):100;job.status=status;job.error=String(row.error||'');job.scope=String(row.scope||job.scope||'');job.path=String(row.path||job.path||'');job.vaultId=String(row.vaultId||job.vaultId||'');job.speedBps=status==='uploading'?speed:0;job.speedUpdatedAt=status==='uploading'?speedUpdated:0;job.overallSpeedBps=overallSpeed;job.overallSpeedUpdatedAt=overallSpeedUpdated;
                }
              }
              nativeFailedCount=failedCount;
              window.__shnasNativeFailedCount=failedCount;
              uploads=uploads.filter(u=>!u.nativeId||seen.has(u.nativeId));
              const hasActiveRows=rows.some(row=>row?.id&&nativeActive(String(row.state)));
              if(hasActiveRows&&!nativeHadActiveRows){
                nativeHadActiveRows=true;
                try{if(typeof setUploadPanelDismissed==='function')setUploadPanelDismissed(false)}catch(_){ }
                try{if(typeof setUploadPanelExpanded==='function')setUploadPanelExpanded(true)}catch(_){ }
              }else if(!hasActiveRows)nativeHadActiveRows=false;
              if(rows.length||uploads.some(u=>u.nativeId))renderUploads();
              else if(typeof syncUploadFailedShortcut==='function')syncUploadFailedShortcut();
            } catch (_) {}
          };
          window.__shnasSyncNativeUploads=syncNativeUploads;
          window.__shnasDismissNativeUpload=(id)=>{
            const target=String(id||'');
            if(!target)return;
            nativeDismissed.add(target);
            persistNativeDismissed();
            uploads=uploads.filter(job=>!job.nativeId||String(job.nativeId)!==target);
            renderUploads();
          };
          window.__shnasRevealNativeFailedUploads=()=>{
            try{
              const rows=JSON.parse(ShNASAndroid.queueSnapshot()||'[]');
              for(const row of rows)if(row?.id&&String(row.state)==='failed')nativeDismissed.delete(String(row.id));
              persistNativeDismissed();
              if(typeof setUploadPanelDismissed==='function')setUploadPanelDismissed(false);
              if(typeof setUploadPanelExpanded==='function')setUploadPanelExpanded(true);
              syncNativeUploads();
            }catch(_){}
          };
          window.__shnasForgetNativeUpload=(id)=>{
            const target=String(id||'');if(!target)return;
            nativeDismissed.add(target);nativeStates.delete(target);persistNativeDismissed();
            uploads=uploads.filter(job=>!job.nativeId||String(job.nativeId)!==target);
            renderUploads();
          };
          window.__shnasForgetNativeUploads=()=>{
            try{
              const rows=JSON.parse(ShNASAndroid.queueSnapshot()||'[]');
              for(const row of rows)if(row?.id&&String(row.state)==='failed'){const id=String(row.id);nativeDismissed.add(id);nativeStates.delete(id)}
            }catch(_){}
            nativeFailedCount=0;window.__shnasNativeFailedCount=0;persistNativeDismissed();
            uploads=uploads.filter(job=>!job.nativeId||!['failed','needsFile','mismatch','expired'].includes(job.status));
            renderUploads();
          };
          window.__shnasClearNativeUploadDismissals=()=>{nativeDismissed.clear();persistNativeDismissed()};
          window.__shnasDismissNativeUploads=()=>{
            for(const job of uploads)if(job?.nativeId&&nativeDismissible(job.status))nativeDismissed.add(String(job.nativeId));
            persistNativeDismissed();
            nativeHadActiveRows=uploads.some(job=>job?.nativeId&&nativeActive(job.status));
            uploads=uploads.filter(job=>!job.nativeId||!nativeDismissed.has(String(job.nativeId)));
            renderUploads();
          };
          document.addEventListener('click', event => {
            try {
              const target = event.target;
              if (target && typeof target.closest === 'function' && target.closest('#uploadPanelClose')) window.__shnasDismissNativeUploads();
            } catch (_) {}
          }, true);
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

          const androidPasskeySupported = () => {
            try { return typeof ShNASAndroid.supportsPasskeys === 'function' && !!ShNASAndroid.supportsPasskeys(); }
            catch (_) { return false; }
          };
          const androidEsc = value => String(value == null ? '' : value).replace(/[&<>"']/g, ch => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[ch]));
          const androidPasskeyApi = async (method, path, body, extraHeaders={}) => {
            const ctx=context(), headers={'Accept':'application/json',...extraHeaders};
            if(method!=='GET') headers['X-CSRF-Token']=ctx.csrf||'';
            if(body!==undefined){headers['Content-Type']='application/json';}
            const response=await fetch(path,{method,credentials:'same-origin',cache:'no-store',headers,body:body===undefined?undefined:JSON.stringify(body)});
            let value={};try{value=await response.json()}catch(_){ }
            if(!response.ok){const error=value?.error||{};const e=new Error(error.message||error.code||`HTTP ${response.status}`);e.code=error.code||`http-${response.status}`;throw e}
            return value;
          };
          const installAndroidPasskeyStyle = () => {
            if(document.querySelector('#shnasAndroidPasskeyStyle'))return;
            const style=document.createElement('style');style.id='shnasAndroidPasskeyStyle';
            style.textContent=`
              #androidPasskeyLogin{width:100%;margin-top:8px;min-height:44px;background:var(--ink,#252621);color:var(--paper,#f5f2e9);border:2px solid var(--ink,#252621);font-weight:900;white-space:nowrap}
              #androidPasskeyLogin:disabled{opacity:.55;cursor:wait}
              #shnasAndroidPasskeyCard .setting-actions{display:flex;gap:8px;flex-wrap:wrap}
              #shnasAndroidPasskeyCard .setting-actions button{white-space:nowrap}
              #shnasAndroidPasskeyList{margin-top:10px}
              #shnasAndroidPasskeyList .android-passkey-row{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:10px 0;border-top:1px solid color-mix(in srgb,currentColor 18%,transparent)}
              #shnasAndroidPasskeyList .android-passkey-row>div{min-width:0}
              #shnasAndroidPasskeyList .android-passkey-row strong{display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
              #shnasAndroidPasskeyList .android-passkey-row small{display:block;opacity:.68;margin-top:2px}
              #shnasAndroidPasskeyList .android-passkey-row button{flex:0 0 auto;white-space:nowrap}
              @media(max-width:520px){#shnasAndroidPasskeyCard .setting-actions{display:grid;grid-template-columns:1fr 1fr}#shnasAndroidPasskeyCard .setting-actions button{width:100%}}
            `;
            document.head.appendChild(style);
          };
          const installAndroidPasskeyLogin = () => {
            if(!androidPasskeySupported())return;
            const form=document.querySelector('#loginForm');if(!form||document.querySelector('#androidPasskeyLogin'))return;
            const submit=form.querySelector('button[type="submit"]');if(!submit)return;
            const button=document.createElement('button');button.id='androidPasskeyLogin';button.type='button';button.textContent='◉  지문 / Passkey로 로그인';
            submit.insertAdjacentElement('afterend',button);
            button.addEventListener('click',()=>{
              const user=document.querySelector('#username')?.value?.trim()||'';
              const error=document.querySelector('#loginError');
              if(!user){if(error)error.textContent='사용자 이름을 먼저 입력하세요.';document.querySelector('#username')?.focus();return}
              if(error)error.textContent='';button.disabled=true;button.textContent='Android 보안 확인 준비 중…';
              try{if(!ShNASAndroid.beginPasskeyLogin(user)){button.disabled=false;button.textContent='◉  지문 / Passkey로 로그인';if(error)error.textContent='지문 로그인을 시작할 수 없습니다.'}}
              catch(_){button.disabled=false;button.textContent='◉  지문 / Passkey로 로그인';if(error)error.textContent='지문 로그인을 시작할 수 없습니다.'}
            });
          };
          const androidPasskeyStatus = (message, error=false) => {
            const node=document.querySelector('#shnasAndroidPasskeyStatus');if(!node)return;
            node.textContent=message||'';node.classList.toggle('error',!!error);
          };
          const loadAndroidPasskeys = async () => {
            const card=document.querySelector('#shnasAndroidPasskeyCard');if(!card||!context().user)return;
            const list=card.querySelector('#shnasAndroidPasskeyList');if(!list)return;
            androidPasskeyStatus('등록된 Passkey를 확인하는 중입니다…');
            try{
              const value=await androidPasskeyApi('GET','/api/v2/passkeys');
              const rows=Array.isArray(value.passkeys)?value.passkeys:[];
              const device=(()=>{try{return String(ShNASAndroid.passkeyDeviceLabel?.()||'Android')}catch(_){return 'Android'}})();
              list.innerHTML=rows.length?rows.map(row=>{
                const created=Number(row.created)>0?new Date(Number(row.created)*1000).toLocaleString():'';
                const used=Number(row.last_used)>0?` · 최근 사용 ${new Date(Number(row.last_used)*1000).toLocaleString()}`:'';
                const current=String(row.label||'')===device?' · 이 기기':'';
                return `<div class="android-passkey-row" data-passkey-id="${androidEsc(row.id)}"><div><strong>${androidEsc(row.label||'Passkey')}${androidEsc(current)}</strong><small>${androidEsc(created+used)}</small></div><button type="button" class="danger" data-passkey-revoke>해제</button></div>`;
              }).join(''):'<p class="muted">등록된 Passkey가 없습니다. 이 기기를 등록하면 다음 로그인부터 지문을 사용할 수 있습니다.</p>';
              for(const button of list.querySelectorAll('[data-passkey-revoke]'))button.addEventListener('click',async()=>{
                const row=button.closest('[data-passkey-id]'),id=row?.dataset.passkeyId||'';if(!id)return;
                if(!confirm('이 Passkey를 해제할까요? 해제 후에는 이 인증 정보로 로그인할 수 없습니다.'))return;
                button.disabled=true;
                try{if(typeof requestStepUp!=='function')throw new Error('최신 shNAS 화면으로 새로고침한 뒤 다시 시도하세요.');const proof=await requestStepUp('passkey-revoke',id,{closeOnSuccess:true});await androidPasskeyApi('DELETE','/api/v2/passkeys/'+encodeURIComponent(id),undefined,{'X-Shnas-Step-Up':proof});androidPasskeyStatus('Passkey를 해제했습니다.');await loadAndroidPasskeys()}
                catch(e){button.disabled=false;androidPasskeyStatus(e?.message||'Passkey를 해제하지 못했습니다.',true)}
              });
              androidPasskeyStatus(rows.length?`${rows.length}개의 Passkey가 등록되어 있습니다.`:'아직 등록된 Passkey가 없습니다.');
            }catch(e){list.innerHTML='';androidPasskeyStatus(e?.message||'Passkey 목록을 불러오지 못했습니다.',true)}
          };
          const openAndroidPasskeyRegistration = async () => {
            try {
              if(typeof requestStepUp!=='function')throw new Error('최신 shNAS 화면으로 새로고침한 뒤 다시 시도하세요.');
              const proof=await requestStepUp('passkey-register','',{closeOnSuccess:true});
              androidPasskeyStatus('Android 보안 확인을 기다리는 중입니다…');
              if(!ShNASAndroid.beginPasskeyRegistration(JSON.stringify({...context(),step_up_token:proof})))throw new Error('Passkey 등록을 시작할 수 없습니다. 보안 확인부터 다시 시도하세요.');
            }catch(error){if(error?.name!=='AbortError')androidPasskeyStatus(error?.message||'Passkey 등록을 시작하지 못했습니다.',true)}
          };
          const installAndroidPasskeySettings = () => {
            if(!androidPasskeySupported())return;
            const security=document.querySelector('#securityHeading')?.closest('.admin-section');
            const grid=security?.querySelector('.settings-grid');if(!grid||document.querySelector('#shnasAndroidPasskeyCard'))return;
            const card=document.createElement('article');card.id='shnasAndroidPasskeyCard';card.className='setting-card';
            card.innerHTML='<h3>지문 / Passkey</h3><p class="muted">Android 지문·얼굴 또는 기기 잠금으로 비밀번호 없이 로그인합니다. 등록된 인증 정보는 계정별로 관리됩니다.</p><div class="setting-actions"><button id="shnasAndroidPasskeyRegister" class="lime" type="button">이 기기에 등록</button><button id="shnasAndroidPasskeyRefresh" type="button">목록 새로고침</button></div><p id="shnasAndroidPasskeyStatus" class="muted" role="status"></p><div id="shnasAndroidPasskeyList"></div>';
            grid.appendChild(card);
            card.querySelector('#shnasAndroidPasskeyRegister')?.addEventListener('click',openAndroidPasskeyRegistration);
            card.querySelector('#shnasAndroidPasskeyRefresh')?.addEventListener('click',loadAndroidPasskeys);
            if(context().user)loadAndroidPasskeys();
          };
          const installAndroidPasskeyUi = () => {installAndroidPasskeyStyle();installAndroidPasskeyLogin();installAndroidPasskeySettings();};
          window.addEventListener('shnas:android-passkey',event=>{
            const detail=event?.detail||{},operation=String(detail.operation||''),state=String(detail.state||''),message=String(detail.message||'');
            if(operation==='login'){
              const button=document.querySelector('#androidPasskeyLogin'),error=document.querySelector('#loginError');
              if(state==='working'){if(button){button.disabled=true;button.textContent='Android 보안 확인 중…'};if(error)error.textContent=''}
              if(state==='error'){if(button){button.disabled=false;button.textContent='◉  지문 / Passkey로 로그인'};if(error)error.textContent=message||'지문 로그인에 실패했습니다.'}
            }
            if(operation==='register'){
              if(state==='working')androidPasskeyStatus(message||'Android 보안 확인 중입니다…');
              if(state==='error')androidPasskeyStatus(message||'Passkey 등록에 실패했습니다.',true);
              if(state==='success'){androidPasskeyStatus(message||'Passkey 등록이 완료되었습니다.');loadAndroidPasskeys()}
            }
          });
          installAndroidPasskeyUi();
          document.addEventListener('click',event=>{if(event.target?.closest?.('[data-page="settings"]'))setTimeout(loadAndroidPasskeys,80)},true);
          new MutationObserver(installAndroidPasskeyUi).observe(document.documentElement,{childList:true,subtree:true});
          const installAutoBackupSettings = () => {
            try {
              const page=document.querySelector('#settingsPage');
              if(!page||document.querySelector('#shnasAndroidAutoBackup'))return;
              const section=document.createElement('section');
              section.id='shnasAndroidAutoBackup';section.className='admin-section';
              section.innerHTML='<div class="admin-top"><div><h3>Android 사진 자동 백업</h3><p class="muted">Wi-Fi/충전 조건, 사진·동영상 선택과 촬영 연·월별 저장 경로를 설정합니다.</p></div><button id="shnasAndroidAutoBackupOpen" class="lime">자동 백업 설정</button></div>';
              page.appendChild(section);
              section.querySelector('#shnasAndroidAutoBackupOpen')?.addEventListener('click',()=>{
                try{if(!ShNASAndroid.openAutoBackupSettings(JSON.stringify(context())))toast?.('로그인 상태를 확인한 뒤 다시 시도하세요.',true)}catch(_){try{toast?.('자동 백업 설정을 열 수 없습니다.',true)}catch(__){}}
              });
            } catch (_) {}
          };
          installAutoBackupSettings();
          new MutationObserver(installAutoBackupSettings).observe(document.documentElement,{childList:true,subtree:true});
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
            let raw=null;
            try {
              if (!(typeof vaultKey !== 'undefined' && vaultKey && typeof vaultMeta === 'object' && vaultMeta?.id)) return false;
              if (typeof ShNASAndroid.isVaultPrepared === 'function' && ShNASAndroid.isVaultPrepared(String(vaultMeta.id))) return true;
              raw=new Uint8Array(await crypto.subtle.exportKey('raw',vaultKey));
              return !!ShNASAndroid.prepareVault(String(vaultMeta.id),b64(raw));
            } catch (_) { return false; }
            finally { if(raw)raw.fill(0); }
          };
          const nativeVaultReady = () => {
            try {
              return !!(typeof vaultMeta === 'object' && vaultMeta?.id && typeof ShNASAndroid.isVaultPrepared === 'function' && ShNASAndroid.isVaultPrepared(String(vaultMeta.id)));
            } catch (_) { return false; }
          };
          const openBrowserFolderPicker = forceVault => {
            const fallback=forceVault?'#vaultFolderInput':'#folderInput',intent=typeof captureUploadIntent==='function'?captureUploadIntent(forceVault):null;
            allowBrowserFolderPicker();
            try { closeRowMenu(); armUploadInput($(fallback),forceVault,intent)?.click(); return true; } catch (_) { return false; }
          };
          const nativeFolderUpload = forceVault => {
            const ctx=context(); if(ctx.guest) return false;
            const useVault=!!forceVault || (typeof vaultBrowsePath==='function' && !!vaultBrowsePath());
            prepareTransport();
            // Do not wait for a WebCrypto export here. Waiting loses the
            // user's click activation and a WebView file picker may then do
            // nothing. The native unlock hook prepares the key synchronously;
            // otherwise the caller opens the browser fallback immediately.
            if(useVault && !nativeVaultReady()) return false;
            try{return !!ShNASAndroid.pickFolder(JSON.stringify(ctx),useVault)}catch(_){return false}
          };
          const nativeFileUpload = forceVault => {
            const ctx=context(); if(ctx.guest) return false;
            const useVault=!!forceVault || (typeof vaultBrowsePath==='function' && !!vaultBrowsePath());
            prepareTransport();
            if(useVault && !nativeVaultReady()) return false;
            try{return typeof ShNASAndroid.pickFiles==='function'&&!!ShNASAndroid.pickFiles(JSON.stringify(ctx),useVault)}catch(_){return false}
          };
          let browserFolderPickerAllowed=false, browserFolderPickerTimer=0, nativeFolderWebFallback=null;
          const allowBrowserFolderPicker=()=>{
            browserFolderPickerAllowed=true;
            if(browserFolderPickerTimer)clearTimeout(browserFolderPickerTimer);
            browserFolderPickerTimer=setTimeout(()=>{browserFolderPickerAllowed=false;browserFolderPickerTimer=0},2000);
          };
          const consumeBrowserFolderPicker=()=>{
            if(!browserFolderPickerAllowed)return false;
            browserFolderPickerAllowed=false;
            if(browserFolderPickerTimer){clearTimeout(browserFolderPickerTimer);browserFolderPickerTimer=0}
            return true;
          };
          if(typeof openFolderUploadChooser==='function'){
            const webFolderUploadChooser=openFolderUploadChooser;
            nativeFolderWebFallback=webFolderUploadChooser;
            openFolderUploadChooser=async function(forceVault=false){
              const useVault=!!forceVault || (typeof vaultBrowsePath==='function' && !!vaultBrowsePath());
              if(useVault && !nativeVaultReady()){
                try{if(await prepareNativeVault()&&nativeFolderUpload(forceVault)){try{closeRowMenu()}catch(_){};return}}catch(_){ }
                try{toast('보안 폴더 키를 준비하지 못했습니다. 잠금을 해제한 뒤 다시 시도하세요.',true)}catch(_){ }
                return;
              }
              try{if(await nativeFolderUpload(forceVault)){try{closeRowMenu()}catch(_){};return}}catch(_){}
              if(useVault){try{toast('보안 폴더 폴더 선택기를 열 수 없습니다.',true)}catch(_){ }return}
              allowBrowserFolderPicker();
              return webFolderUploadChooser(forceVault);
            };
          }
          document.addEventListener('click', event => {
            const input = event.target;
            if (!(input instanceof HTMLInputElement) || input.type !== 'file') return;
            if (['folderInput','vaultFolderInput'].includes(input.id)) {
              if(input.id==='vaultFolderInput' && !nativeVaultReady()){
                event.preventDefault(); event.stopImmediatePropagation();
                prepareNativeVault().then(ok=>{
                  const opened=ok&&nativeFolderUpload(true);
                  if(!opened)try{toast('보안 폴더 키를 준비하지 못했습니다. 잠금을 해제한 뒤 다시 시도하세요.',true)}catch(_){ }
                }).catch(()=>{try{toast('보안 폴더 폴더 선택기를 열 수 없습니다.',true)}catch(_){ }});
                return;
              }
              if(consumeBrowserFolderPicker())return;
              event.preventDefault(); event.stopImmediatePropagation();
              const forceVault=input.id === 'vaultFolderInput',ok=nativeFolderUpload(forceVault);
              if(ok)return;
              if(forceVault){try{toast('보안 폴더 폴더 선택기를 열 수 없습니다.',true)}catch(_){ }return}
              allowBrowserFolderPicker();
              try{
                if(nativeFolderWebFallback)nativeFolderWebFallback(input.id==='vaultFolderInput');
                else input.click();
              }catch(_){try{toast('폴더 선택기를 열 수 없습니다.',true)}catch(_){}
              }
              return;
            }
            if(inNativeVault(input)&&!['folderInput','vaultFolderInput'].includes(input.id)){
              event.preventDefault(); event.stopImmediatePropagation();
              if(nativeVaultReady()){
                if(!nativeFileUpload(true))try{toast('파일 선택기를 열 수 없습니다.',true)}catch(_){ }
              }else{
                prepareNativeVault().then(ok=>{
                  const opened=ok&&nativeFileUpload(true);
                  if(!opened)try{toast('보안 폴더 키를 준비하지 못했습니다. 잠금을 해제한 뒤 다시 시도하세요.',true)}catch(_){ }
                }).catch(()=>{try{toast('보안 폴더 파일 선택기를 열 수 없습니다.',true)}catch(_){ }});
              }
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
            const files=[...input.files];
            const intent=useVault&&typeof captureUploadIntent==='function'?captureUploadIntent(true):null;
            // Keep the web handler from starting a second upload while the
            // Android bridge prepares the Vault key and queues the selected URI.
            event.preventDefault(); event.stopImmediatePropagation();
            if (useVault && !(await prepareNativeVault())) {
              input.value='';
              try { uploadSelectedFiles(files,true,intent); } catch (_) { try { toast('보안 폴더 업로드를 시작하지 못했습니다.',true); } catch (_) {} }
              return;
            }
            let count = 0;
            try {
              count = useVault
                ? Number(ShNASAndroid.enqueueVault(JSON.stringify(ctx)))
                : Number(ShNASAndroid.enqueueNormal(JSON.stringify(ctx)));
            } catch (_) { count = 0; }
            if (count === -1) {
              input.value = '';
              return;
            }
            if (!(count > 0)) {
              input.value='';
              try { uploadSelectedFiles(files,useVault,intent); } catch (_) { try { toast('업로드를 시작하지 못했습니다.',true); } catch (_) {} }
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
            if (!trustedUri(uri)) {
                try { startActivity(new Intent(Intent.ACTION_VIEW, uri)); }
                catch (ActivityNotFoundException ignored) { }
                return;
            }
            try {
                DownloadManager.Request request = new DownloadManager.Request(uri);
                String cookies = safeCookies();
                if (!cookies.isEmpty()) request.addRequestHeader("Cookie", cookies);
                request.addRequestHeader("User-Agent", userAgent == null ? web.getSettings().getUserAgentString() : userAgent);
                request.addRequestHeader("Referer", web.getUrl() == null ? home() : web.getUrl());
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
        if (mediaFullscreen != null && mediaFullscreen.isActive()) {
            mediaFullscreen.hide(appUnlocked && appBackgroundAt == 0L);
            applyWebNavigationInset(); return;
        }
        if (backPending) return;
        if (web != null && trustedPage && appUnlocked) {
            backPending = true;
            final WebView current = web;
            final long request = ++backSequence;
            current.evaluateJavascript("(function(){return typeof window.shnasHandleMediaBack==='function' && window.shnasHandleMediaBack()===true})()", result -> {
                if (request != backSequence) return;
                backPending = false;
                if (current != web || isFinishing() || "true".equals(result)) return;
                if (current.canGoBack()) current.goBack(); else finish();
            });
            // A renderer crash must not permanently consume the Android Back key.
            current.postDelayed(() -> { if (request == backSequence) { backPending = false; backSequence++; } }, 1000L);
        } else if (web != null && web.canGoBack()) web.goBack(); else finish();
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        getWindow().getDecorView().requestApplyInsets();
        if (web != null) web.post(this::applyWebNavigationInset);
    }

    @Override protected void onPause() {
        if (mediaFullscreen != null) mediaFullscreen.hide(false);
        if (web != null) {
            if (trustedPage) web.evaluateJavascript("document.querySelectorAll('video,audio').forEach(function(m){m.pause()})", null);
            web.onPause();
        }
        super.onPause();
    }

    @SuppressLint("GestureBackNavigation")
    @Override public void onBackPressed() { handleBack(); }

    @Override protected void onResume() {
        super.onResume();
        if (appUnlocked && appBackgroundAt > 0) {
            long away = SystemClock.elapsedRealtime() - appBackgroundAt;
            appBackgroundAt = 0L;
            if (away >= APP_LOCK_BACKGROUND_TIMEOUT_MS && ShnasApp.from(this).session().hasSession()) {
                appUnlocked = false;
                if (web != null) web.setVisibility(View.INVISIBLE);
                requestAppUnlock();
            } else if (web != null) {
                web.setVisibility(View.VISIBLE);
            }
        }
        if (web != null) { web.onResume(); if (appUnlocked) web.setVisibility(View.VISIBLE); }
        if (appUnlocked && openSecuritySettings) loadShell();
    }

    @Override protected void onStop() {
        if (appUnlocked && !isFinishing()) {
            // Hide the DOM before Android captures the task-switcher preview. A
            // short trip to a document picker is restored onResume; a longer
            // absence is gated by the biometric/device-credential prompt.
            appBackgroundAt = SystemClock.elapsedRealtime();
            if (web != null) web.setVisibility(View.INVISIBLE);
        }
        super.onStop();
    }

    @Override protected void onSaveInstanceState(Bundle out) {
        if (web != null) web.saveState(out);
        super.onSaveInstanceState(out);
    }

    @Override protected void onDestroy() {
        if (mediaFullscreen != null) mediaFullscreen.hide(false);
        if (passkeySignal != null) passkeySignal.cancel();
        passkeyIo.shutdownNow();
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
