package cloud.shnas.android;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.os.Build;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

public final class Ui {
    public static final int BACKGROUND = 0xff20211d;
    public static final int PANEL = 0xff292a25;
    public static final int INK = 0xfff3efe4;
    public static final int MUTED = 0xffb7b2a6;
    public static final int BORDER = 0xff77786f;
    public static final int LIME = 0xffc9f32b;
    public static final int LIME_PRESSED = 0xffb8e41e;
    public static final int LIME_TEXT = 0xff182000;
    public static final int HOVER = 0xff38401f;
    public static final int DARK = 0xff252621;
    public static final int DANGER = 0xffb64036;

    private Ui() {}

    public static int dp(Context c, int value) {
        return Math.round(value * c.getResources().getDisplayMetrics().density);
    }

    private static GradientDrawable box(Context c, int fill, int stroke) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setShape(GradientDrawable.RECTANGLE);
        drawable.setColor(fill);
        drawable.setStroke(dp(c, 1), stroke);
        drawable.setCornerRadius(0f);
        return drawable;
    }

    private static StateListDrawable controlBackground(Context c, boolean primary, boolean danger) {
        StateListDrawable states = new StateListDrawable();
        if (primary) {
            states.addState(new int[]{android.R.attr.state_pressed}, box(c, LIME_PRESSED, DARK));
            states.addState(new int[]{-android.R.attr.state_enabled}, box(c, 0xff56612d, 0xff56584f));
            states.addState(new int[]{}, box(c, LIME, DARK));
        } else if (danger) {
            states.addState(new int[]{android.R.attr.state_pressed}, box(c, DANGER, DANGER));
            states.addState(new int[]{-android.R.attr.state_enabled}, box(c, PANEL, 0xff5d4743));
            states.addState(new int[]{}, box(c, PANEL, DANGER));
        } else {
            states.addState(new int[]{android.R.attr.state_pressed}, box(c, HOVER, BORDER));
            states.addState(new int[]{-android.R.attr.state_enabled}, box(c, 0xff242520, 0xff4d4e48));
            states.addState(new int[]{}, box(c, PANEL, BORDER));
        }
        return states;
    }

    public static LinearLayout column(Context c) {
        LinearLayout view = new LinearLayout(c);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setBackgroundColor(BACKGROUND);
        view.setPadding(dp(c, 18), dp(c, 18), dp(c, 18), dp(c, 18));
        return view;
    }

    /** Keep the last native row above Android's gesture/navigation area. */
    public static void applyNavigationInsets(View root) {
        if (root == null || Build.VERSION.SDK_INT < 23) return;
        final int left = root.getPaddingLeft(), top = root.getPaddingTop(), right = root.getPaddingRight();
        final int baseBottom = root.getPaddingBottom();
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            int bottom = Build.VERSION.SDK_INT >= 30
                    ? insets.getInsets(WindowInsets.Type.navigationBars()).bottom
                    : insets.getSystemWindowInsetBottom();
            view.setPadding(left, top, right, baseBottom + bottom);
            return insets;
        });
        root.requestApplyInsets();
    }

    public static TextView title(Context c, String text) {
        TextView view = new TextView(c);
        view.setText(text);
        view.setTextSize(25);
        view.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        view.setLetterSpacing(-0.02f);
        view.setTextColor(INK);
        view.setPadding(0, 0, 0, dp(c, 14));
        return view;
    }

    public static TextView text(Context c, String text) {
        TextView view = new TextView(c);
        view.setText(text);
        view.setTextSize(14);
        view.setTextColor(MUTED);
        view.setLineSpacing(0f, 1.08f);
        view.setPadding(0, dp(c, 4), 0, dp(c, 4));
        return view;
    }

    public static EditText edit(Context c, String hint, boolean password) {
        EditText view = new EditText(c);
        view.setHint(hint);
        view.setSingleLine(true);
        view.setTextSize(16);
        view.setTextColor(INK);
        view.setHintTextColor(0xff8d8e86);
        view.setMinHeight(dp(c, 48));
        view.setPadding(dp(c, 12), 0, dp(c, 12), 0);
        view.setBackground(box(c, PANEL, BORDER));
        if (password) view.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        return view;
    }

    private static Button styledButton(Context c, String text, boolean primary, boolean danger) {
        Button button = new Button(c);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextSize(14);
        button.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        button.setMinHeight(dp(c, 48));
        button.setMinimumHeight(dp(c, 48));
        button.setPadding(dp(c, 14), 0, dp(c, 14), 0);
        button.setGravity(Gravity.CENTER);
        button.setStateListAnimator(null);
        button.setBackground(controlBackground(c, primary, danger));
        button.setTextColor(primary ? LIME_TEXT : (danger ? DANGER : INK));
        return button;
    }

    public static Button button(Context c, String text) {
        return styledButton(c, text, false, false);
    }

    public static Button primaryButton(Context c, String text) {
        return styledButton(c, text, true, false);
    }

    public static Button dangerButton(Context c, String text) {
        return styledButton(c, text, false, true);
    }

    public static LinearLayout row(Context c) {
        LinearLayout row = new LinearLayout(c);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        return row;
    }

    public static LinearLayout.LayoutParams weight() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        params.setMarginEnd(4);
        return params;
    }

    public static View gap(Context c, int height) {
        View view = new View(c);
        view.setLayoutParams(new LinearLayout.LayoutParams(1, dp(c, height)));
        return view;
    }

    public static void toast(Context c, String text) {
        Toast.makeText(c, text, Toast.LENGTH_SHORT).show();
    }

    public static String bytes(long value) {
        if (value < 1024) return value + " B";
        double n = value;
        String[] units = {"KiB", "MiB", "GiB", "TiB"};
        int i = -1;
        do { n /= 1024.0; i++; } while (n >= 1024 && i < units.length - 1);
        return String.format(java.util.Locale.US, n >= 100 ? "%.0f %s" : n >= 10 ? "%.1f %s" : "%.2f %s", n, units[i]);
    }
}
