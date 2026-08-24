package cloud.shnas.android;

import android.app.Activity;
import android.app.AlertDialog;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

/** Native queue details screen opened from the background upload notification. */
public final class UploadQueueActivity extends Activity {
    private final Handler timer = new Handler(Looper.getMainLooper());
    private final ArrayList<UploadDb.Job> rows = new ArrayList<>();
    private QueueAdapter adapter;
    private TextView summary;
    private final Runnable tick = new Runnable() {
        @Override public void run() { refresh(); timer.postDelayed(this, 1000); }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout root = Ui.column(this);
        root.setBackgroundColor(Ui.BACKGROUND);
        final int baseBottom = root.getPaddingBottom();
        if (Build.VERSION.SDK_INT >= 23) {
            root.setOnApplyWindowInsetsListener((view, insets) -> {
                int bottom = Build.VERSION.SDK_INT >= 30
                        ? insets.getInsets(WindowInsets.Type.navigationBars()).bottom
                        : insets.getSystemWindowInsetBottom();
                view.setPadding(view.getPaddingLeft(), view.getPaddingTop(), view.getPaddingRight(), baseBottom + bottom);
                return insets;
            });
            root.requestApplyInsets();
        }

        root.addView(Ui.title(this, "업로드 큐"));
        LinearLayout actions = Ui.row(this);
        Button resume = Ui.primaryButton(this, "모두 재개");
        Button pause = Ui.button(this, "일시중지");
        Button cancel = Ui.dangerButton(this, "전체 취소");
        actions.addView(resume, Ui.weight());
        actions.addView(pause, Ui.weight());
        actions.addView(cancel, Ui.weight());
        root.addView(actions);
        LinearLayout cleanup = Ui.row(this);
        Button clearFailed = Ui.dangerButton(this, "실패 삭제");
        Button clearDone = Ui.button(this, "완료 지우기");
        cleanup.addView(clearFailed, Ui.weight());
        cleanup.addView(clearDone, Ui.weight());
        root.addView(cleanup);
        summary = Ui.text(this, "");
        root.addView(summary);

        ListView list = new ListView(this);
        adapter = new QueueAdapter();
        list.setAdapter(adapter);
        root.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        setContentView(root);

        resume.setOnClickListener(v -> {
            if (!UploadScheduler.resumeAllFromForeground(this)) Ui.toast(this, "업로드 작업을 시작하지 못했습니다.");
            refresh();
        });
        pause.setOnClickListener(v -> { UploadScheduler.pauseAll(this); refresh(); });
        cancel.setOnClickListener(v -> new AlertDialog.Builder(this)
                .setTitle("전체 업로드 취소")
                .setMessage("진행 중인 업로드와 서버의 임시 예약을 모두 취소할까요?")
                .setNegativeButton("닫기", null)
                .setPositiveButton("전체 취소", (dialog, which) -> { UploadScheduler.cancelAll(this); refresh(); })
                .show());
        clearFailed.setOnClickListener(v -> { UploadScheduler.clearFailed(this); refresh(); });
        clearDone.setOnClickListener(v -> { ShnasApp.from(this).uploads().clearDone(); refresh(); });
        list.setOnItemLongClickListener((parent, view, position, id) -> { showActions(rows.get(position)); return true; });
    }

    private void refresh() {
        List<UploadDb.Job> all = ShnasApp.from(this).uploads().all();
        rows.clear();
        long total = 0, done = 0;
        int remaining = 0, failed = 0;
        for (UploadDb.Job job : all) {
            if ("revoked".equals(job.state)) continue;
            rows.add(job);
            total += Math.max(0, job.size);
            done += job.effectiveDoneBytes();
            if ("failed".equals(job.state) || "expired".equals(job.state)) failed++;
            else if (!"done".equals(job.state)) remaining++;
        }
        int percent = total <= 0 ? (remaining > 0 ? 0 : 100) : (int) Math.min(100, done * 100 / total);
        long speed = UploadEngine.currentOverallSpeedBps();
        String detail = "남은 파일 " + remaining + "개 · 전체 " + percent + "% · " + Ui.bytes(done) + " / " + Ui.bytes(total);
        if (speed > 0 && total > done) detail += " · " + Ui.bytes(speed) + "/s · 남은 시간 " + eta(Math.ceil((double) (total - done) / speed));
        else if (remaining > 0) detail += " · 속도 계산 중";
        if (failed > 0) detail += " · 실패 " + failed + "개";
        summary.setText(detail);
        adapter.notifyDataSetChanged();
    }

    private static String eta(double seconds) {
        long value = Math.max(1, (long) seconds);
        if (value < 60) return value + "초";
        long minutes = (value + 59) / 60;
        if (minutes < 60) return minutes + "분";
        long hours = minutes / 60, rest = minutes % 60;
        return rest == 0 ? hours + "시간" : hours + "시간 " + rest + "분";
    }

    private void showActions(UploadDb.Job job) {
        final boolean done = "done".equals(job.state);
        final boolean failed = "failed".equals(job.state) || "expired".equals(job.state);
        final boolean paused = "paused".equals(job.state) || "offline".equals(job.state);
        final String[] actions = actionsFor(job.state);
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

    static String[] actionsFor(String state) {
        if ("done".equals(state)) return new String[]{"큐에서 제거"};
        if ("failed".equals(state) || "expired".equals(state)) return new String[]{"재시도", "실패 삭제"};
        if ("paused".equals(state) || "offline".equals(state)) return new String[]{"재개", "취소"};
        return new String[]{"일시중지", "취소"};
    }

    @Override protected void onResume() { super.onResume(); timer.post(tick); }
    @Override protected void onPause() { timer.removeCallbacks(tick); super.onPause(); }
    @Override protected void onDestroy() { timer.removeCallbacks(tick); super.onDestroy(); }

    private final class QueueAdapter extends ArrayAdapter<UploadDb.Job> {
        QueueAdapter() { super(UploadQueueActivity.this, android.R.layout.simple_list_item_2, android.R.id.text1, rows); }

        @Override public View getView(int position, View convert, ViewGroup parent) {
            View view = super.getView(position, convert, parent);
            TextView title = view.findViewById(android.R.id.text1);
            TextView detail = view.findViewById(android.R.id.text2);
            UploadDb.Job job = rows.get(position);
            title.setText(("vault".equals(job.kind) ? "🔒 " : "") + job.name + " · " + job.percent() + "%");
            String text = stateLabel(job.state) + " · " + Ui.bytes(job.effectiveDoneBytes()) + " / " + Ui.bytes(job.size);
            if ("uploading".equals(job.state) && job.speedBps > 0) {
                text += " · " + Ui.bytes(job.speedBps) + "/s";
            }
            if (job.error != null && !job.error.isEmpty()) text += " · " + job.error;
            detail.setText(text);
            title.setTextColor(Ui.INK);
            detail.setTextColor(Ui.MUTED);
            return view;
        }
    }

    private static String stateLabel(String state) {
        if ("queued".equals(state)) return "대기 중";
        if ("uploading".equals(state)) return "업로드 중";
        if ("retrying".equals(state)) return "재시도 중";
        if ("verifying".equals(state)) return "확인 중";
        if ("paused".equals(state)) return "일시중지";
        if ("offline".equals(state)) return "네트워크 대기";
        if ("failed".equals(state)) return "실패";
        if ("expired".equals(state)) return "만료됨";
        if ("done".equals(state)) return "완료";
        if ("revoked".equals(state)) return "취소됨";
        return state == null || state.isEmpty() ? "상태 확인 중" : state;
    }
}
