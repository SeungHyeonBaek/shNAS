package cloud.shnas.android;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.ColorDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ProgressBar;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

/** Native queue details screen opened from the background upload notification. */
public final class UploadQueueActivity extends Activity {
    private final Handler timer = new Handler(Looper.getMainLooper());
    private final ArrayList<UploadDb.Job> rows = new ArrayList<>();
    private QueueAdapter adapter;
    private TextView summary;
    private LinearLayout active;
    private Button cancel, clearFailed, clearDone;
    private final Runnable tick = new Runnable() {
        @Override public void run() { refresh(); timer.postDelayed(this, 1000); }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout root = Ui.page(this, R.string.queue_title, true);
        summary = Ui.text(this, "");
        root.addView(summary);
        Button resume = Ui.primaryButton(this, getString(R.string.queue_resume_all));
        Button pause = Ui.button(this, getString(R.string.pause));
        cancel = Ui.dangerButton(this, getString(R.string.queue_cancel_all));
        active = Ui.buttons(this, resume, pause, cancel);
        root.addView(active);
        clearFailed = Ui.linkButton(this, getString(R.string.queue_clear_failed));
        clearDone = Ui.linkButton(this, getString(R.string.queue_clear_done));
        root.addView(Ui.buttons(this, clearFailed, clearDone));

        ListView list = new ListView(this);
        list.setDivider(new ColorDrawable(getColor(R.color.line)));
        list.setDividerHeight(Ui.dp(this, 1));
        adapter = new QueueAdapter();
        list.setAdapter(adapter);
        root.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        resume.setOnClickListener(v -> {
            if (!UploadScheduler.resumeAllFromForeground(this)) Ui.toast(this, getString(R.string.queue_start_failed));
            refresh();
        });
        pause.setOnClickListener(v -> { UploadScheduler.pauseAll(this); refresh(); });
        cancel.setOnClickListener(v -> new AlertDialog.Builder(this)
                .setTitle(R.string.queue_cancel_title)
                .setMessage(R.string.queue_cancel_detail)
                .setNegativeButton(R.string.close, null)
                .setPositiveButton(R.string.queue_cancel_all, (dialog, which) -> { UploadScheduler.cancelAll(this); refresh(); })
                .show());
        clearFailed.setOnClickListener(v -> { UploadScheduler.clearFailed(this); refresh(); });
        clearDone.setOnClickListener(v -> { ShnasApp.from(this).uploads().clearDone(); refresh(); });
        list.setOnItemClickListener((parent, view, position, id) -> { if (position < rows.size()) showActions(rows.get(position)); });
    }

    private void refresh() {
        List<UploadDb.Job> all = ShnasApp.from(this).uploads().all();
        rows.clear();
        long total = 0, done = 0;
        int remaining = 0, failed = 0, finished = 0;
        for (UploadDb.Job job : all) {
            if ("revoked".equals(job.state)) continue;
            rows.add(job);
            total += Math.max(0, job.size);
            done += job.effectiveDoneBytes();
            if ("failed".equals(job.state) || "expired".equals(job.state)) failed++;
            else if ("done".equals(job.state)) finished++;
            else remaining++;
        }
        int percent = total <= 0 ? (remaining > 0 ? 0 : 100) : (int) Math.min(100, done * 100 / total);
        long speed = UploadEngine.currentOverallSpeedBps();
        String detail = rows.isEmpty() ? getString(R.string.queue_empty)
                : getString(R.string.queue_summary, Ui.files(this, remaining), percent, Ui.bytes(done), Ui.bytes(total));
        if (speed > 0 && total > done) detail += "\n" + getString(R.string.queue_speed, Ui.bytes(speed), Ui.eta(this, Math.ceil((double) (total - done) / speed)));
        if (failed > 0) detail += " · " + getString(R.string.queue_failed, failed);
        if (!detail.contentEquals(summary.getText())) summary.setText(detail);
        // Only offer what would do something right now.
        active.setVisibility(remaining > 0 ? View.VISIBLE : View.GONE);
        clearFailed.setVisibility(failed > 0 ? View.VISIBLE : View.GONE);
        clearDone.setVisibility(finished > 0 ? View.VISIBLE : View.GONE);
        adapter.notifyDataSetChanged();
    }

    private void showActions(UploadDb.Job job) {
        final boolean done = "done".equals(job.state);
        final boolean failed = "failed".equals(job.state) || "expired".equals(job.state);
        final boolean paused = "paused".equals(job.state) || "offline".equals(job.state);
        final int[] labels = actionsFor(job.state);
        final String[] actions = new String[labels.length];
        for (int i = 0; i < labels.length; i++) actions[i] = getString(labels[i]);
        new AlertDialog.Builder(this).setTitle(job.name).setItems(actions, (dialog, which) -> {
            if (done) {
                ShnasApp.from(this).uploads().delete(job.id);
            } else if (failed) {
                if (which == 0) UploadScheduler.resumeOne(this, job.id);
                else UploadScheduler.removeFailed(this, job.id);
            } else if (paused) {
                if (which == 0) UploadScheduler.resumeOne(this, job.id);
                else UploadScheduler.cancelOne(this, job.id);
            } else {
                if (which == 0) UploadScheduler.pauseOne(this, job.id);
                else UploadScheduler.cancelOne(this, job.id);
            }
            refresh();
        }).show();
    }

    static int[] actionsFor(String state) {
        if ("done".equals(state)) return new int[]{R.string.queue_remove};
        if ("failed".equals(state) || "expired".equals(state)) return new int[]{R.string.queue_retry, R.string.queue_remove};
        if ("paused".equals(state) || "offline".equals(state)) return new int[]{R.string.queue_resume, R.string.cancel};
        return new int[]{R.string.pause, R.string.cancel};
    }

    @Override protected void onResume() { super.onResume(); timer.post(tick); }
    @Override protected void onPause() { timer.removeCallbacks(tick); super.onPause(); }
    @Override protected void onDestroy() { timer.removeCallbacks(tick); super.onDestroy(); }

    private static final class Row { TextView name, detail; ProgressBar bar; }

    private final class QueueAdapter extends BaseAdapter {
        @Override public int getCount() { return rows.size(); }
        @Override public Object getItem(int position) { return rows.get(position); }
        @Override public long getItemId(int position) { return position; }

        @Override public View getView(int position, View convert, ViewGroup parent) {
            Context c = UploadQueueActivity.this;
            Row row;
            if (convert == null) {
                row = new Row();
                LinearLayout view = new LinearLayout(c);
                view.setOrientation(LinearLayout.VERTICAL);
                view.setPadding(0, Ui.dp(c, 8), 0, Ui.dp(c, 8));
                row.name = Ui.label(c, "");
                row.name.setTextSize(15);
                row.name.setSingleLine(true);
                row.name.setEllipsize(TextUtils.TruncateAt.MIDDLE);
                row.name.setPadding(0, Ui.dp(c, 4), 0, Ui.dp(c, 4));
                row.bar = new ProgressBar(c, null, android.R.attr.progressBarStyleHorizontal);
                row.bar.setProgressTintList(ColorStateList.valueOf(getColor(R.color.focus)));
                row.detail = Ui.text(c, "");
                row.detail.setTextSize(13);
                view.addView(row.name);
                view.addView(row.bar, Ui.wide());
                view.addView(row.detail);
                view.setTag(row);
                convert = view;
            } else row = (Row) convert.getTag();
            UploadDb.Job job = rows.get(position);
            boolean failed = "failed".equals(job.state) || "expired".equals(job.state), done = "done".equals(job.state);
            row.name.setText(job.name);
            row.bar.setProgress(job.percent());
            row.bar.setVisibility(failed || done ? View.GONE : View.VISIBLE);
            String text = getString(stateLabel(job.state)) + " · " + (done ? Ui.bytes(job.size) : Ui.bytes(job.effectiveDoneBytes()) + " / " + Ui.bytes(job.size));
            if ("vault".equals(job.kind)) text = getString(R.string.queue_vault) + " · " + text;
            if ("uploading".equals(job.state) && job.speedBps > 0) text += " · " + Ui.bytes(job.speedBps) + "/s";
            if ((failed || "offline".equals(job.state)) && job.error != null && !job.error.isEmpty()) text += "\n" + job.error;
            row.detail.setText(text);
            row.detail.setTextColor(getColor(failed ? R.color.danger : R.color.muted));
            return convert;
        }
    }

    private static int stateLabel(String state) {
        switch (state == null ? "" : state) {
            case "queued": return R.string.state_queued;
            case "uploading": return R.string.state_uploading;
            case "retrying": return R.string.state_retrying;
            case "verifying": return R.string.state_verifying;
            case "paused": return R.string.state_paused;
            case "offline": return R.string.state_offline;
            case "failed": return R.string.state_failed;
            case "expired": return R.string.state_expired;
            case "done": return R.string.state_done;
            case "revoked": return R.string.state_revoked;
            default: return R.string.state_unknown;
        }
    }
}
