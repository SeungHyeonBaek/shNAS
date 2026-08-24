package cloud.shnas.android;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.text.DateFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Date;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class VaultActivity extends Activity {
    private static final int PICK_VAULT = 2001;
    private static final int VAULT_PAGE_LIMIT = 128;
    private static final int VAULT_INITIAL_PAGE_LIMIT = 24;
    private static final int VAULT_FIRST_RENDER_BATCH = 12;
    private static final int VAULT_RENDER_BATCH = 48;
    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private final ArrayList<JSONObject> folders = new ArrayList<>();
    private final ArrayList<String> display = new ArrayList<>();

    private ListView list;
    private ArrayAdapter<String> adapter;
    private TextView status;
    private TextView title;
    private Button upload;
    private Button lock;
    private JSONObject currentFolder;
    private byte[] folderKey;
    private String vaultCursor = "";
    private int vaultTotal;
    private boolean vaultPageLoading;
    private boolean vaultRenderLoading;
    private long vaultRenderToken;

    @Override
    public void onCreate(Bundle state) {
        super.onCreate(state);
        build();
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                    this::handleBack);
        }
        loadVaults();
    }

    private void build() {
        LinearLayout root = Ui.column(this);
        root.setBackgroundColor(Ui.BACKGROUND);
        Ui.applyNavigationInsets(root);
        title = Ui.title(this, "보안 폴더");
        root.addView(title);

        LinearLayout actions = Ui.row(this);
        Button create = Ui.button(this, "새 폴더");
        Button refresh = Ui.button(this, "새로고침");
        upload = Ui.primaryButton(this, "암호화 업로드");
        lock = Ui.button(this, "잠금");
        actions.addView(create, Ui.weight());
        actions.addView(upload, Ui.weight());
        actions.addView(lock, Ui.weight());
        actions.addView(refresh, Ui.weight());
        root.addView(actions);

        status = Ui.text(this, "");
        root.addView(status);

        list = new ListView(this);
        adapter = new ArrayAdapter<String>(this, android.R.layout.simple_list_item_2,
                android.R.id.text1, display) {
            @Override
            public View getView(int position, View convertView, ViewGroup parent) {
                View view = super.getView(position, convertView, parent);
                TextView primary = view.findViewById(android.R.id.text1);
                TextView secondary = view.findViewById(android.R.id.text2);
                String row = display.get(position);
                String[] parts = row.split("\\n", 2);
                primary.setText(parts[0]);
                secondary.setText(parts.length > 1 ? parts[1] : "");
                primary.setTextColor(Ui.INK);
                secondary.setTextColor(Ui.MUTED);
                return view;
            }
        };
        list.setAdapter(adapter);
        list.setOnItemClickListener((parent, view, position, id) -> {
            if (currentFolder == null && position < folders.size()) {
                promptUnlock(folders.get(position));
            }
        });
        list.setOnScrollListener(new AbsListView.OnScrollListener() {
            @Override
            public void onScrollStateChanged(AbsListView view, int scrollState) {
                // Paging is triggered from onScroll so a fast fling also starts
                // the next request before the user reaches the end.
            }

            @Override
            public void onScroll(AbsListView view, int firstVisibleItem, int visibleItemCount,
                                 int totalItemCount) {
                if (currentFolder == null || vaultCursor.isEmpty() || vaultPageLoading || vaultRenderLoading
                        || totalItemCount <= 0) return;
                int threshold = Math.max(0, totalItemCount - 12);
                if (firstVisibleItem + visibleItemCount >= threshold) loadNextVaultPage();
            }
        });
        root.addView(list, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(root);

        upload.setVisibility(View.GONE);
        lock.setVisibility(View.GONE);
        create.setOnClickListener(view -> createVault());
        refresh.setOnClickListener(view -> {
            if (currentFolder == null) loadVaults();
            else reloadUnlockedFirstPage();
        });
        upload.setOnClickListener(view -> pickFiles());
        lock.setOnClickListener(view -> lockFolder());
    }

    private void loadVaults() {
        lockFolderKeyOnly();
        currentFolder = null;
        vaultCursor = "";
        vaultTotal = 0;
        vaultPageLoading = false;
        vaultRenderLoading = false;
        vaultRenderToken++;
        title.setText("보안 폴더");
        upload.setVisibility(View.GONE);
        lock.setVisibility(View.GONE);
        status.setText("목록 불러오는 중...");
        io.execute(() -> {
            try {
                JSONObject data = ShnasApp.from(this).api().getJson("/api/v2/vault?summary=1");
                JSONArray array = data.optJSONArray("vaults");
                ArrayList<JSONObject> loadedFolders = new ArrayList<>();
                ArrayList<String> rows = new ArrayList<>();
                if (array != null) {
                    for (int i = 0; i < array.length(); i++) {
                        JSONObject folder = array.getJSONObject(i);
                        loadedFolders.add(folder);
                        int count = folder.has("item_count")
                                ? folder.optInt("item_count", 0)
                                : (folder.optJSONArray("items") == null
                                ? 0 : folder.optJSONArray("items").length());
                        rows.add("🔒 " + folder.optString("name", "보안 폴더")
                                + "\n" + count + "개 파일");
                    }
                }
                runOnUiThread(() -> {
                    folders.clear();
                    folders.addAll(loadedFolders);
                    display.clear();
                    display.addAll(rows);
                    adapter.notifyDataSetChanged();
                    status.setText(folders.isEmpty()
                            ? "보안 폴더가 없습니다."
                            : "폴더를 눌러 잠금을 해제하세요.");
                });
            } catch (Exception error) {
                runOnUiThread(() -> status.setText(error.getMessage()));
            }
        });
    }

    private void promptUnlock(JSONObject folder) {
        EditText pass = Ui.edit(this, "보안 폴더 비밀번호", true);
        AlertDialog dialog = new AlertDialog.Builder(this)
                .setTitle(folder.optString("name", "보안 폴더") + " 잠금 해제")
                .setView(pass)
                .setNegativeButton("취소", null)
                .setPositiveButton("해제", null)
                .create();
        dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            String passphrase = pass.getText().toString();
            if (passphrase.isEmpty()) {
                pass.setError("비밀번호를 입력하세요.");
                pass.requestFocus();
                return;
            }
            view.setEnabled(false);
            unlock(folder, passphrase, dialog);
        }));
        dialog.show();
        pass.requestFocus();
    }

    private void unlock(JSONObject summaryFolder, String passphrase, AlertDialog dialog) {
        status.setText("비밀번호 확인 중...");
        io.execute(() -> {
            byte[] key = null;
            try {
                // Password verification is purely local. Once it succeeds, enter
                // the vault immediately; a transient listing/API failure must not
                // turn a valid password into an apparent unlock failure.
                key = VaultCrypto.unlockFolder(summaryFolder, passphrase);
                byte[] readyKey = key;
                key = null;
                runOnUiThread(() -> {
                    dialog.dismiss();
                    lockFolderKeyOnly();
                    folderKey = readyKey;
                    currentFolder = summaryFolder;
                    vaultCursor = "";
                    vaultTotal = summaryFolder.optInt("item_count", itemCount(summaryFolder));
                    vaultPageLoading = false;
                    vaultRenderLoading = false;
                    title.setText("🔓 " + summaryFolder.optString("name", "보안 폴더"));
                    upload.setVisibility(View.VISIBLE);
                    lock.setVisibility(View.VISIBLE);
                    display.clear();
                    adapter.notifyDataSetChanged();
                    status.setText("잠금 해제됨 · 보안 목록 불러오는 중...");
                });

                JSONObject page = fetchVaultFirstPage(summaryFolder.getString("id"));
                JSONObject pageFolder = firstPageFolder(page);
                if (pageFolder == null || !summaryFolder.optString("id", "").equals(pageFolder.optString("id", ""))) {
                    throw new IllegalStateException("보안 폴더를 찾을 수 없습니다.");
                }
                int total = page.optInt("item_count", pageFolder.optInt("item_count", 0));
                String next = page.optString("next_cursor", "");
                runOnUiThread(() -> applyUnlockedPage(summaryFolder, pageFolder, next, total));
            } catch (Exception error) {
                if (key != null) Arrays.fill(key, (byte) 0);
                runOnUiThread(() -> {
                    if (currentFolder == summaryFolder && folderKey != null) {
                        vaultPageLoading = false;
                        vaultRenderLoading = false;
                        status.setText("잠금은 해제되었습니다. 목록을 불러오지 못했습니다: "
                                + (error.getMessage() == null ? "새로고침을 눌러 다시 시도하세요." : error.getMessage()));
                    } else {
                        if (dialog.isShowing()) dialog.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(true);
                        status.setText("잠금 해제 실패: "
                                + (error.getMessage() == null ? "다시 시도하세요." : error.getMessage()));
                    }
                });
            }
        });
    }

    private void reloadUnlockedFirstPage() {
        if (currentFolder == null || folderKey == null || vaultPageLoading) return;
        final JSONObject expectedFolder = currentFolder;
        final String vaultId = expectedFolder.optString("id", "");
        if (vaultId.isEmpty()) return;
        vaultPageLoading = true;
        status.setText("보안 목록 다시 불러오는 중...");
        io.execute(() -> {
            try {
                JSONObject page = fetchVaultFirstPage(vaultId);
                JSONObject pageFolder = firstPageFolder(page);
                if (pageFolder == null || !vaultId.equals(pageFolder.optString("id", ""))) {
                    throw new IllegalStateException("보안 폴더를 찾을 수 없습니다.");
                }
                int total = page.optInt("item_count", pageFolder.optInt("item_count", 0));
                String next = page.optString("next_cursor", "");
                runOnUiThread(() -> applyUnlockedPage(expectedFolder, pageFolder, next, total));
            } catch (Exception error) {
                runOnUiThread(() -> {
                    if (currentFolder == expectedFolder) {
                        vaultPageLoading = false;
                        status.setText("목록을 불러오지 못했습니다: "
                                + (error.getMessage() == null ? "다시 시도하세요." : error.getMessage()));
                    }
                });
            }
        });
    }

    private void applyUnlockedPage(JSONObject expectedFolder, JSONObject pageFolder, String next, int total) {
        if (currentFolder != expectedFolder || folderKey == null) return;
        currentFolder = pageFolder;
        vaultCursor = next == null ? "" : next;
        vaultTotal = Math.max(total, itemCount(pageFolder));
        vaultPageLoading = false;
        vaultRenderLoading = false;
        renderUnlocked();
    }

    private JSONObject fetchVaultPage(String vaultId, String cursor, int limit) throws Exception {
        StringBuilder path = new StringBuilder("/api/v2/vault?paged=1&vault_id=")
                .append(Uri.encode(vaultId))
                .append("&limit=").append(Math.max(1, Math.min(200, limit)));
        if (cursor != null && !cursor.isEmpty()) {
            path.append("&cursor=").append(Uri.encode(cursor));
        }
        return ShnasApp.from(this).api().getJson(path.toString());
    }

    private JSONObject fetchVaultFirstPage(String vaultId) throws Exception {
        Exception first;
        try {
            return fetchVaultPage(vaultId, "", VAULT_INITIAL_PAGE_LIMIT);
        } catch (Exception error) {
            first = error;
            if (error instanceof ApiException) {
                int status = ((ApiException) error).status;
                if (status == 401 || status == 403) throw error;
            }
        }
        // During a rolling deployment an older web service may not expose the
        // paged form yet. Keep the unlock usable while the new endpoint settles.
        try {
            JSONObject full = ShnasApp.from(this).api().getJson("/api/v2/vault");
            JSONArray folders = full.optJSONArray("vaults");
            JSONObject selected = null;
            if (folders != null) {
                for (int i = 0; i < folders.length(); i++) {
                    JSONObject candidate = folders.optJSONObject(i);
                    if (candidate != null && vaultId.equals(candidate.optString("id", ""))) {
                        selected = candidate;
                        break;
                    }
                }
            }
            if (selected == null) throw first;
            JSONObject compatible = new JSONObject();
            compatible.put("v", full.optInt("v", 1));
            compatible.put("vaults", new JSONArray().put(selected));
            compatible.put("items", new JSONArray());
            compatible.put("paged", false);
            compatible.put("next_cursor", "");
            compatible.put("item_count", itemCount(selected));
            return compatible;
        } catch (Exception ignored) {
            throw first;
        }
    }

    private static JSONObject firstPageFolder(JSONObject page) {
        JSONArray folders = page == null ? null : page.optJSONArray("vaults");
        if (folders == null || folders.length() == 0) return null;
        return folders.optJSONObject(0);
    }

    private static int itemCount(JSONObject folder) {
        JSONArray items = folder == null ? null : folder.optJSONArray("items");
        return items == null ? 0 : items.length();
    }

    private void renderUnlocked() {
        if (currentFolder == null || folderKey == null) return;
        byte[] key = folderKey.clone();
        JSONObject folder = currentFolder;
        long token = ++vaultRenderToken;
        display.clear();
        adapter.notifyDataSetChanged();
        vaultRenderLoading = true;
        status.setText("메타데이터 복호화 중... 0개 / " + Math.max(vaultTotal, itemCount(folder)));
        io.execute(() -> renderItemRange(folder, key, 0, token));
    }

    private void loadNextVaultPage() {
        if (currentFolder == null || folderCursorEmpty() || vaultPageLoading || vaultRenderLoading) return;
        final JSONObject folder = currentFolder;
        final String cursor = vaultCursor;
        final long token = vaultRenderToken;
        final byte[] key = folderKey == null ? null : folderKey.clone();
        if (key == null) return;
        vaultPageLoading = true;
        vaultRenderLoading = true;
        status.setText(display.size() + "개 표시 · 다음 파일 불러오는 중...");
        io.execute(() -> {
            try {
                JSONObject page = fetchVaultPage(folder.getString("id"), cursor, VAULT_PAGE_LIMIT);
                JSONObject pageFolder = firstPageFolder(page);
                if (pageFolder == null) throw new IllegalStateException("보안 폴더를 찾을 수 없습니다.");
                int start = appendPage(folder, pageFolder);
                String next = page.optString("next_cursor", "");
                int total = page.optInt("item_count", vaultTotal);
                runOnUiThread(() -> {
                    if (token != vaultRenderToken || currentFolder != folder) {
                        vaultPageLoading = false;
                        if (token == vaultRenderToken) vaultRenderLoading = false;
                        return;
                    }
                    vaultCursor = next;
                    vaultTotal = Math.max(total, itemCount(folder));
                    vaultPageLoading = false;
                    io.execute(() -> renderItemRange(folder, key, start, token));
                });
            } catch (Exception error) {
                Arrays.fill(key, (byte) 0);
                runOnUiThread(() -> {
                    if (token != vaultRenderToken || currentFolder != folder) {
                        vaultPageLoading = false;
                        if (token == vaultRenderToken) vaultRenderLoading = false;
                        return;
                    }
                    vaultPageLoading = false;
                    vaultRenderLoading = false;
                    status.setText(display.size() + "개 표시 · 다음 목록을 불러오지 못했습니다: "
                            + error.getMessage());
                });
            }
        });
    }

    private boolean folderCursorEmpty() {
        return vaultCursor == null || vaultCursor.isEmpty();
    }

    private static int appendPage(JSONObject folder, JSONObject pageFolder) {
        JSONArray target = folder.optJSONArray("items");
        JSONArray added = pageFolder.optJSONArray("items");
        if (target == null) {
            target = new JSONArray();
            try {
                folder.put("items", target);
            } catch (Exception error) {
                return 0;
            }
        }
        int start = target.length();
        if (added != null) {
            for (int i = 0; i < added.length(); i++) {
                JSONObject item = added.optJSONObject(i);
                if (item != null && !containsItem(target, item.optString("id", ""))) {
                    target.put(item);
                }
            }
        }
        return start;
    }

    private static boolean containsItem(JSONArray items, String id) {
        if (id == null || id.isEmpty()) return false;
        for (int i = 0; i < items.length(); i++) {
            JSONObject item = items.optJSONObject(i);
            if (item != null && id.equals(item.optString("id", ""))) return true;
        }
        return false;
    }

    private void renderItemRange(JSONObject folder, byte[] key, int start, long token) {
        try {
            JSONArray items = folder.optJSONArray("items");
            int end = items == null ? start : items.length();
            ArrayList<String> batch = new ArrayList<>();
            int publishedAt = start;
            for (int index = start; index < end; index++) {
                try {
                    JSONObject item = items.getJSONObject(index);
                    JSONObject metadata = VaultCrypto.decryptMetadata(item, key);
                    batch.add(metadata.optString("name", "알 수 없는 파일") + "\n"
                            + Ui.bytes(item.optLong("plaintext_size")) + " · "
                            + modifiedText(metadata.optLong("modified")) + " · "
                            + metadata.optString("type", ""));
                } catch (Exception error) {
                    batch.add("복호화할 수 없는 파일\nmetadata error");
                }
                int batchLimit = start == 0 ? VAULT_FIRST_RENDER_BATCH : VAULT_RENDER_BATCH;
                boolean publish = batch.size() >= batchLimit || index == end - 1;
                if (publish) {
                    ArrayList<String> rows = new ArrayList<>(batch);
                    int expectedStart = publishedAt;
                    publishedAt += rows.size();
                    batch.clear();
                    int done = publishedAt;
                    runOnUiThread(() -> publishRows(folder, token, expectedStart, rows, done));
                }
            }
        } finally {
            Arrays.fill(key, (byte) 0);
            runOnUiThread(() -> {
                if (token == vaultRenderToken) vaultRenderLoading = false;
            });
        }
    }

    private void publishRows(JSONObject folder, long token, int expectedStart,
                             ArrayList<String> rows, int done) {
        if (token != vaultRenderToken || currentFolder != folder) return;
        if (display.size() == expectedStart) {
            display.addAll(rows);
            adapter.notifyDataSetChanged();
        }
        int total = Math.max(vaultTotal, itemCount(folder));
        if (done < total || !vaultCursor.isEmpty()) {
            status.setText(done + "개 표시 · 전체 " + total + "개 (아래로 스크롤하면 계속 불러옵니다.)");
        } else {
            status.setText(display.isEmpty() ? "비어 있습니다."
                    : display.size() + "개 파일 · 암호문은 서버에 그대로 유지됩니다.");
        }
    }

    private String modifiedText(long value) {
        if (value <= 0) return "수정일 없음";
        long millis = value > 100_000_000_000L ? value : value * 1000L;
        return DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
                .format(new Date(millis));
    }

    private void pickFiles() {
        if (folderKey == null || currentFolder == null) return;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType("*/*")
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                        | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        startActivityForResult(intent, PICK_VAULT);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK_VAULT || result != RESULT_OK || data == null
                || folderKey == null || currentFolder == null) return;
        ArrayList<Uri> uris = new ArrayList<>();
        if (data.getData() != null) uris.add(data.getData());
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) uris.add(clip.getItemAt(i).getUri());
        }
        int added = 0;
        int skipped = 0;
        try {
            for (Uri uri : uris) {
                FileSource.persistReadPermission(this, uri);
                FileSource.Meta meta = FileSource.meta(this, uri);
                if (meta.size < 0) {
                    skipped++;
                    continue;
                }
                String sealed = ShnasApp.from(this).secure().seal(folderKey);
                ShnasApp.from(this).uploads().insertVault(uri.toString(), meta.name, meta.mime,
                        meta.size, meta.modified, currentFolder.getString("id"), sealed);
                added++;
            }
        } catch (Exception error) {
            status.setText(error.getMessage());
        }
        if (added > 0) {
            boolean scheduled = UploadScheduler.scheduleFromForeground(this);
            Ui.toast(this, added + "개 보안 파일을 큐에 추가했습니다."
                    + (skipped > 0 ? " · 크기를 확인할 수 없는 파일 " + skipped + "개 제외" : "")
                    + (scheduled ? "" : " 큐에서 재시도하세요."));
        } else if (skipped > 0) {
            Ui.toast(this, "파일 크기를 확인할 수 없어 업로드하지 못했습니다.");
        }
    }

    private void createVault() {
        LinearLayout form = Ui.column(this);
        EditText name = Ui.edit(this, "폴더 이름", false);
        EditText pass = Ui.edit(this, "비밀번호 (10자 이상)", true);
        EditText confirm = Ui.edit(this, "비밀번호 확인", true);
        form.addView(name);
        form.addView(pass);
        form.addView(confirm);
        new AlertDialog.Builder(this)
                .setTitle("새 보안 폴더")
                .setView(form)
                .setNegativeButton("취소", null)
                .setPositiveButton("생성", (dialog, which) -> {
                    String folderName = name.getText().toString().trim();
                    String password = pass.getText().toString();
                    if (folderName.isEmpty() || password.length() < 10
                            || !password.equals(confirm.getText().toString())) {
                        Ui.toast(this, "이름과 10자 이상 동일한 비밀번호를 확인하세요.");
                        return;
                    }
                    status.setText("보안 폴더 생성 중...");
                    io.execute(() -> {
                        try {
                            ShnasApp.from(this).api().postJson("/api/v2/vault",
                                    VaultCrypto.createFolderDto(folderName, password));
                            runOnUiThread(this::loadVaults);
                        } catch (Exception error) {
                            runOnUiThread(() -> status.setText(error.getMessage()));
                        }
                    });
                }).show();
    }

    private void lockFolder() {
        lockFolderKeyOnly();
        currentFolder = null;
        vaultCursor = "";
        vaultTotal = 0;
        vaultPageLoading = false;
        vaultRenderLoading = false;
        loadVaults();
    }

    private void lockFolderKeyOnly() {
        if (folderKey != null) {
            Arrays.fill(folderKey, (byte) 0);
            folderKey = null;
        }
    }

    private void handleBack() {
        if (currentFolder != null) lockFolder();
        else finish();
    }

    @SuppressLint("GestureBackNavigation")
    @Override
    public void onBackPressed() {
        handleBack();
    }

    @Override
    protected void onDestroy() {
        lockFolderKeyOnly();
        io.shutdownNow();
        super.onDestroy();
    }
}
