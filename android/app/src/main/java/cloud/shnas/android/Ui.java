package cloud.shnas.android;

import android.app.Activity;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;
import android.widget.Toast;

/** The web design in native views: same colours (light and dark), corners and spacing. */
public final class Ui {
    private Ui() {}

    public static int dp(Context c, int value) {
        return Math.round(value * c.getResources().getDisplayMetrics().density);
    }

    private static GradientDrawable box(Context c, int fill, int stroke, int radius) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setColor(c.getColor(fill));
        if (stroke != 0) drawable.setStroke(dp(c, 1), c.getColor(stroke));
        drawable.setCornerRadius(dp(c, radius));
        return drawable;
    }

    private static Drawable pressable(Context c, Drawable shape, int pressed) {
        return new RippleDrawable(ColorStateList.valueOf(c.getColor(pressed)), shape, box(c, R.color.ink, 0, 10));
    }

    /** A screen with a title and, when there is somewhere to go back to, a back button. */
    public static LinearLayout page(Activity a, int title, boolean back) {
        LinearLayout root = column(a);
        root.setBackgroundColor(a.getColor(R.color.paper));
        root.addView(header(a, title, back));
        a.setContentView(root);
        applyInsets(root);
        return root;
    }

    /** The same for content that can be taller than the screen, such as a form above the keyboard. */
    public static LinearLayout scrollPage(Activity a, int title, boolean back) {
        ScrollView scroll = new ScrollView(a);
        scroll.setBackgroundColor(a.getColor(R.color.paper));
        scroll.setFillViewport(true);
        LinearLayout root = column(a);
        root.addView(header(a, title, back));
        scroll.addView(root, new ScrollView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        a.setContentView(scroll);
        applyInsets(scroll);
        return root;
    }

    private static View header(Activity a, int title, boolean back) {
        LinearLayout row = row(a);
        row.setPadding(0, dp(a, 4), 0, dp(a, 12));
        if (back) {
            ImageButton button = new ImageButton(a);
            button.setImageResource(R.drawable.ic_back);
            button.setContentDescription(a.getString(R.string.back));
            TypedValue ripple = new TypedValue();
            a.getTheme().resolveAttribute(android.R.attr.selectableItemBackgroundBorderless, ripple, true);
            button.setBackgroundResource(ripple.resourceId);
            button.setOnClickListener(view -> a.finish());
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(dp(a, 48), dp(a, 48));
            params.setMarginStart(-dp(a, 12));
            row.addView(button, params);
        }
        TextView view = new TextView(a);
        view.setText(title);
        view.setTextSize(24);
        view.setTypeface(Typeface.DEFAULT_BOLD);
        view.setTextColor(a.getColor(R.color.ink));
        view.setMinHeight(dp(a, 48));
        view.setGravity(Gravity.CENTER_VERTICAL);
        if (Build.VERSION.SDK_INT >= 28) view.setAccessibilityHeading(true);
        row.addView(view);
        return row;
    }

    /** Android 15 draws behind the clock, camera cut-out, navigation bar and keyboard; keep content clear of them. */
    private static void applyInsets(View root) {
        final int left = root.getPaddingLeft(), top = root.getPaddingTop(), right = root.getPaddingRight(), bottom = root.getPaddingBottom();
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                Insets safe = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                view.setPadding(left + safe.left, top + safe.top, right + safe.right, bottom + safe.bottom);
            } else {
                view.setPadding(left + insets.getSystemWindowInsetLeft(), top + insets.getSystemWindowInsetTop(),
                        right + insets.getSystemWindowInsetRight(), bottom + insets.getSystemWindowInsetBottom());
            }
            return insets;
        });
        root.requestApplyInsets();
    }

    public static LinearLayout column(Context c) {
        LinearLayout view = new LinearLayout(c);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setPadding(dp(c, 20), dp(c, 12), dp(c, 20), dp(c, 20));
        return view;
    }

    /** A white rounded card that groups related settings. */
    public static LinearLayout card(Context c) {
        LinearLayout view = new LinearLayout(c);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setBackground(box(c, R.color.panel, R.color.line, 14));
        view.setPadding(dp(c, 16), dp(c, 8), dp(c, 16), dp(c, 8));
        LinearLayout.LayoutParams params = wide();
        params.bottomMargin = dp(c, 16);
        view.setLayoutParams(params);
        return view;
    }

    public static TextView label(Context c, CharSequence text) {
        TextView view = new TextView(c);
        view.setText(text);
        view.setTextSize(14);
        view.setTypeface(Typeface.DEFAULT_BOLD);
        view.setTextColor(c.getColor(R.color.ink));
        view.setPadding(0, dp(c, 12), 0, dp(c, 6));
        return view;
    }

    public static TextView text(Context c, CharSequence text) {
        TextView view = new TextView(c);
        view.setText(text);
        view.setTextSize(14);
        view.setTextColor(c.getColor(R.color.muted));
        view.setLineSpacing(0f, 1.15f);
        view.setPadding(0, dp(c, 4), 0, dp(c, 8));
        return view;
    }

    /** One place for results and problems; hidden while there is nothing to say. */
    public static TextView status(Context c) {
        TextView view = text(c, "");
        view.setTextSize(15);
        view.setPadding(dp(c, 14), dp(c, 12), dp(c, 14), dp(c, 12));
        view.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        LinearLayout.LayoutParams params = wide();
        params.topMargin = dp(c, 14);
        view.setLayoutParams(params);
        view.setVisibility(View.GONE);
        return view;
    }

    public static void say(TextView status, CharSequence message, boolean problem) {
        Context c = status.getContext();
        status.setText(message);
        status.setTextColor(c.getColor(problem ? R.color.danger : R.color.muted));
        status.setBackground(box(c, problem ? R.color.danger_bg : R.color.sunken, 0, 12));
        status.setVisibility(message == null || message.length() == 0 ? View.GONE : View.VISIBLE);
    }

    /** A text field; add its {@link #label} above so the name stays visible while typing. */
    public static EditText edit(Context c, CharSequence name, boolean password) {
        EditText view = new EditText(c);
        view.setSingleLine(true);
        view.setTextSize(16);
        view.setTextColor(c.getColor(R.color.ink));
        view.setHintTextColor(c.getColor(R.color.muted));
        view.setMinHeight(dp(c, 50));
        view.setPadding(dp(c, 14), 0, dp(c, 14), 0);
        view.setContentDescription(name);
        StateListDrawable states = new StateListDrawable();
        GradientDrawable focused = box(c, R.color.panel, 0, 10);
        focused.setStroke(dp(c, 2), c.getColor(R.color.focus));
        states.addState(new int[]{android.R.attr.state_focused}, focused);
        states.addState(new int[]{}, box(c, R.color.panel, R.color.line_strong, 10));
        view.setBackground(states);
        view.setLayoutParams(wide());
        if (password) view.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        return view;
    }

    private static Button styled(Context c, CharSequence text, int fill, int stroke, int ink, int pressed) {
        Button button = new Button(c);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextSize(15);
        button.setTypeface(Typeface.DEFAULT_BOLD);
        button.setMinHeight(dp(c, 48));
        button.setMinimumHeight(dp(c, 48));
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setPadding(dp(c, 14), 0, dp(c, 14), 0);
        button.setStateListAnimator(null);
        button.setBackground(pressable(c, box(c, fill, stroke, 10), pressed));
        int color = c.getColor(ink);
        button.setTextColor(new ColorStateList(new int[][]{{-android.R.attr.state_enabled}, {}},
                new int[]{(color & 0x00ffffff) | 0x66000000, color}));
        LinearLayout.LayoutParams params = wide();
        params.topMargin = dp(c, 10);
        button.setLayoutParams(params);
        return button;
    }

    public static Button button(Context c, CharSequence text) {
        return styled(c, text, R.color.panel, R.color.line_strong, R.color.ink, R.color.hover);
    }

    public static Button primaryButton(Context c, CharSequence text) {
        return styled(c, text, R.color.accent, 0, R.color.accent_ink, R.color.accent_pressed);
    }

    public static Button dangerButton(Context c, CharSequence text) {
        return styled(c, text, R.color.panel, R.color.line_strong, R.color.danger, R.color.danger_bg);
    }

    /** A quiet action that should not compete with the main button. */
    public static Button linkButton(Context c, CharSequence text) {
        return styled(c, text, android.R.color.transparent, 0, R.color.focus, R.color.hover);
    }

    public static Switch toggle(Context c, int label, boolean checked) {
        Switch view = new Switch(c);
        view.setText(label);
        view.setTextSize(16);
        view.setTextColor(c.getColor(R.color.ink));
        view.setMinHeight(dp(c, 52));
        view.setChecked(checked);
        view.setLayoutParams(wide());
        return view;
    }

    public static LinearLayout row(Context c) {
        LinearLayout row = new LinearLayout(c);
        row.setGravity(Gravity.CENTER_VERTICAL);
        return row;
    }

    /** Buttons side by side, sharing the width equally. */
    public static LinearLayout buttons(Context c, Button... buttons) {
        LinearLayout row = row(c);
        row.setBaselineAligned(false);
        row.setPadding(0, dp(c, 8), 0, 0);
        for (int i = 0; i < buttons.length; i++) {
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            if (i > 0) params.setMarginStart(dp(c, 8));
            row.addView(buttons[i], params);
        }
        return row;
    }

    public static LinearLayout.LayoutParams wide() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    }

    public static void toast(Context c, CharSequence text) {
        Toast.makeText(c, text, Toast.LENGTH_SHORT).show();
    }

    public static String eta(Context c, double seconds) {
        int value = (int) Math.max(1, Math.min(seconds, 360_000d));
        if (value < 60) return c.getString(R.string.eta_seconds, value);
        int minutes = (value + 59) / 60;
        return minutes < 60 ? c.getString(R.string.eta_minutes, minutes) : c.getString(R.string.eta_hours, minutes / 60, minutes % 60);
    }

    public static String files(Context c, int count) {
        return c.getResources().getQuantityString(R.plurals.files, count, count);
    }

    public static String bytes(long value) {
        if (value < 1024) return value + " B";
        double n = value;
        String[] units = {"KB", "MB", "GB", "TB"};
        int i = -1;
        do { n /= 1024.0; i++; } while (n >= 1024 && i < units.length - 1);
        return String.format(java.util.Locale.US, "%.1f %s", n, units[i]);
    }
}
