package cloud.shnas.android;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

public final class Ui {
    private Ui() {}
    public static int dp(Context c, int value) { return Math.round(value * c.getResources().getDisplayMetrics().density); }
    public static LinearLayout column(Context c) {
        LinearLayout v = new LinearLayout(c); v.setOrientation(LinearLayout.VERTICAL);
        v.setPadding(dp(c, 20), dp(c, 20), dp(c, 20), dp(c, 20)); return v;
    }
    public static TextView title(Context c, String text) {
        TextView v = new TextView(c); v.setText(text); v.setTextSize(26); v.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        v.setTextColor(Color.WHITE); v.setPadding(0, 0, 0, dp(c, 12)); return v;
    }
    public static TextView text(Context c, String text) {
        TextView v = new TextView(c); v.setText(text); v.setTextSize(15); v.setTextColor(0xffdddddd); v.setPadding(0, dp(c, 4), 0, dp(c, 4)); return v;
    }
    public static EditText edit(Context c, String hint, boolean password) {
        EditText v = new EditText(c); v.setHint(hint); v.setSingleLine(true);
        v.setTextColor(Color.WHITE); v.setHintTextColor(0xff888888);
        if (password) v.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        return v;
    }
    public static Button button(Context c, String text) { Button b = new Button(c); b.setText(text); return b; }
    public static LinearLayout row(Context c) {
        LinearLayout r = new LinearLayout(c); r.setOrientation(LinearLayout.HORIZONTAL); r.setGravity(Gravity.CENTER_VERTICAL); return r;
    }
    public static LinearLayout.LayoutParams weight() { return new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f); }
    public static View gap(Context c, int height) { View v = new View(c); v.setLayoutParams(new LinearLayout.LayoutParams(1, dp(c, height))); return v; }
    public static void toast(Context c, String text) { Toast.makeText(c, text, Toast.LENGTH_SHORT).show(); }
    public static String bytes(long value) {
        if (value < 1024) return value + " B";
        double n = value; String[] u = {"KiB","MiB","GiB","TiB"}; int i = -1;
        do { n /= 1024.0; i++; } while (n >= 1024 && i < u.length - 1);
        return String.format(java.util.Locale.US, n >= 100 ? "%.0f %s" : n >= 10 ? "%.1f %s" : "%.2f %s", n, u[i]);
    }
}
