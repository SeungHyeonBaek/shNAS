package cloud.shnas.android;

import android.app.Activity;
import android.graphics.Color;
import android.os.Build;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.WebChromeClient;
import android.webkit.WebView;
import android.widget.FrameLayout;

/** Owns only the custom fullscreen surface. It never grants a JS bridge capability. */
final class MediaFullscreenController {
    private final Activity activity;
    private final WebView web;
    private FrameLayout overlay;
    private WebChromeClient.CustomViewCallback callback;
    private int systemUi, windowFlags, orientation, cutoutMode, barsBehavior;
    private boolean statusVisible, navigationVisible;

    MediaFullscreenController(Activity activity, WebView web) {
        this.activity = activity;
        this.web = web;
    }
    boolean isActive() { return overlay != null; }

    @SuppressWarnings("deprecation")
    void show(View content, WebChromeClient.CustomViewCallback completion) {
        if (isActive() || content == null || content.getParent() != null || activity.isFinishing()) {
            if (completion != null) completion.onCustomViewHidden();
            return;
        }
        Window window = activity.getWindow();
        View decor = window.getDecorView();
        if (!(decor instanceof ViewGroup)) { if (completion != null) completion.onCustomViewHidden(); return; }
        systemUi = decor.getSystemUiVisibility();
        windowFlags = window.getAttributes().flags;
        orientation = activity.getRequestedOrientation();
        statusVisible = navigationVisible = true;
        if (Build.VERSION.SDK_INT >= 30 && decor.getRootWindowInsets() != null) {
            statusVisible = decor.getRootWindowInsets().isVisible(WindowInsets.Type.statusBars());
            navigationVisible = decor.getRootWindowInsets().isVisible(WindowInsets.Type.navigationBars());
        }
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams attrs = window.getAttributes();
            cutoutMode = attrs.layoutInDisplayCutoutMode;
            attrs.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(attrs);
        }
        callback = completion;
        overlay = new FrameLayout(activity);
        overlay.setBackgroundColor(Color.BLACK);
        overlay.setFitsSystemWindows(false);
        overlay.addView(content, new FrameLayout.LayoutParams(-1, -1));
        // Do not inherit the normal shell's status/nav padding. The media view
        // occupies the window; only physical cutouts bound touchable controls.
        if (Build.VERSION.SDK_INT >= 28) overlay.setOnApplyWindowInsetsListener((view, insets) -> {
            android.view.DisplayCutout cutout = insets.getDisplayCutout();
            view.setPadding(cutout == null ? 0 : cutout.getSafeInsetLeft(),
                    cutout == null ? 0 : cutout.getSafeInsetTop(),
                    cutout == null ? 0 : cutout.getSafeInsetRight(),
                    cutout == null ? 0 : cutout.getSafeInsetBottom());
            return insets;
        });
        ((ViewGroup) decor).addView(overlay, new ViewGroup.LayoutParams(-1, -1));
        web.setVisibility(View.INVISIBLE);
        window.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN | WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (Build.VERSION.SDK_INT >= 30 && window.getInsetsController() != null) {
            WindowInsetsController controller = window.getInsetsController();
            barsBehavior = controller.getSystemBarsBehavior();
            controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(WindowInsets.Type.systemBars());
        } else {
            decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        overlay.requestApplyInsets();
    }

    @SuppressWarnings("deprecation")
    void hide(boolean restoreWeb) {
        if (overlay == null) return;
        FrameLayout old = overlay;
        WebChromeClient.CustomViewCallback done = callback;
        overlay = null; callback = null; // Clear ownership before the reentrant callback.
        old.removeAllViews();
        if (old.getParent() instanceof ViewGroup) ((ViewGroup) old.getParent()).removeView(old);
        Window window = activity.getWindow();
        window.setFlags(windowFlags, WindowManager.LayoutParams.FLAG_FULLSCREEN | WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        window.getDecorView().setSystemUiVisibility(systemUi);
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams attrs = window.getAttributes();
            attrs.layoutInDisplayCutoutMode = cutoutMode; window.setAttributes(attrs);
        }
        if (Build.VERSION.SDK_INT >= 30 && window.getInsetsController() != null) {
            WindowInsetsController controller = window.getInsetsController();
            controller.setSystemBarsBehavior(barsBehavior);
            if (statusVisible) controller.show(WindowInsets.Type.statusBars()); else controller.hide(WindowInsets.Type.statusBars());
            if (navigationVisible) controller.show(WindowInsets.Type.navigationBars()); else controller.hide(WindowInsets.Type.navigationBars());
        }
        if (activity.getRequestedOrientation() != orientation) activity.setRequestedOrientation(orientation);
        if (restoreWeb && !activity.isFinishing()) web.setVisibility(View.VISIBLE);
        window.getDecorView().requestApplyInsets();
        if (done != null) done.onCustomViewHidden();
    }
}
