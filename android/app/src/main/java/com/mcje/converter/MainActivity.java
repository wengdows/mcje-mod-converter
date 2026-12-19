package com.mcje.converter;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.ProgressBar;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import androidx.documentfile.provider.DocumentFile;
import androidx.recyclerview.widget.LinearLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.mcje.converter.Models.ConflictPolicy;
import com.mcje.converter.Models.Detection;
import com.mcje.converter.Models.DownloadPlan;
import com.mcje.converter.Models.Downloaded;
import com.mcje.converter.Models.Loader;
import com.mcje.converter.Models.ModEntry;
import com.mcje.converter.Models.Target;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * 单 Activity + 8 个视图的界面与状态机。
 * 视图：①主窗口 ②检测 2.5错误 ③结果 ④转换 ⑤完成 ⑥压缩 ⑦压缩完成
 */
public class MainActivity extends Activity implements Engine.Listener {

    private enum Screen {HOME, DETECTING, ERROR, RESULT, CONVERTING, DONE, ZIPPING, ZIP_DONE}

    private enum ErrSource {DETECT, DOWNLOAD}

    private static final int REQ_IMPORT = 1001;
    private static final int REQ_EXPORT_DIR = 1002;
    private static final int REQ_SAVE_ZIP = 1003;
    private static final int REQ_IMPORT_DIR = 1004;

    private final Handler ui = new Handler(Looper.getMainLooper());
    private final ExecutorService io = Executors.newFixedThreadPool(4);

    private final List<ModEntry> mods = new ArrayList<>();
    private final List<String> versions = new ArrayList<>();
    private final List<Loader> loaders = new ArrayList<>();
    private final Map<String, List<Loader>> loaderCache = new HashMap<>();
    private final List<Detection> results = new ArrayList<>();
    private final List<Downloaded> downloads = new ArrayList<>();

    private Engine engine;
    private Screen screen = Screen.HOME;
    private String selectedVersion;
    private Loader selectedLoader;
    private Target target;
    private TempWorkspace temp;
    private AtomicBoolean cancel;
    private ConflictPolicy conflict = ConflictPolicy.RENAME;
    private ErrSource errorSource = ErrSource.DETECT;
    private String errorMessage = "";
    private File zipFile;
    private boolean exporting;
    private String exportNotice;
    private boolean exportNoticeError;
    private int zipPercent;
    private boolean suppressSpinner;
    private long loaderRequestSerial;
    private ModAdapterHolder homeAdapterHolder;
    private boolean importRunning;

    /** 简单包装，避免内部类持有 Activity 以外的问题。 */
    private static final class ModAdapterHolder {
        final Adapters.ModAdapter adapter;

        ModAdapterHolder(Adapters.ModAdapter adapter) {
            this.adapter = adapter;
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        engine = new Engine(this, ui);
        TempWorkspace.cleanupStale(getCacheDir());
        showHome();
        loadVersions();
        handleIntent(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    @Override
    protected void onDestroy() {
        io.shutdownNow();
        super.onDestroy();
    }

    // ---------------- ① 主窗口 ----------------

    private void showHome() {
        screen = Screen.HOME;
        setContentView(R.layout.screen_home);

        Adapters.ModAdapter adapter = new Adapters.ModAdapter(mods, position -> {
            if (position >= 0 && position < mods.size()) {
                mods.remove(position);
                if (homeAdapterHolder != null) {
                    homeAdapterHolder.adapter.notifyItemRemoved(position);
                }
                updateModCount();
                updateStartButton();
            }
        });
        homeAdapterHolder = new ModAdapterHolder(adapter);

        RecyclerView rv = findViewById(R.id.modList);
        rv.setLayoutManager(new LinearLayoutManager(this));
        rv.setAdapter(adapter);

        findViewById(R.id.dropZone).setOnClickListener(v -> pickJars());
        findViewById(R.id.importFolderButton).setOnClickListener(v -> pickJarFolder());
        findViewById(R.id.startButton).setOnClickListener(v -> startDetection());

        Spinner versionSpinner = findViewById(R.id.versionSpinner);
        Spinner loaderSpinner = findViewById(R.id.loaderSpinner);
        versionSpinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (suppressSpinner) {
                    return;
                }
                if (position < 0 || position >= versions.size()) {
                    return;
                }
                String mc = versions.get(position);
                if (!mc.equals(selectedVersion)) {
                    selectedVersion = mc;
                    selectedLoader = null;
                    loaders.clear();
                    refreshLoaderSpinner();
                    loadLoaders(mc);
                    updateStartButton();
                }
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {
            }
        });
        loaderSpinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (suppressSpinner) {
                    return;
                }
                if (position >= 0 && position < loaders.size()) {
                    selectedLoader = loaders.get(position);
                    updateStartButton();
                }
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {
            }
        });

        refreshVersionSpinner();
        refreshLoaderSpinner();
        updateModCount();
        updateStartButton();
        updateLoaderHint();
        if (exportNotice != null) {
            setNotice(exportNotice, exportNoticeError);
        }
    }

    private void pickJars() {
        // GET_CONTENT 在多数国产 ROM 上比 OPEN_DOCUMENT 更容易出现多选入口。
        Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{
                "application/java-archive", "application/zip",
                "application/x-java-archive", "application/octet-stream"});
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        startActivityForResult(intent, REQ_IMPORT);
    }

    private void pickJarFolder() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        startActivityForResult(intent, REQ_IMPORT_DIR);
    }

    /** 递归收集文件夹内的 .jar，供系统选择器不支持多选时批量导入。 */
    private void importFolder(final Uri tree) {
        if (importRunning) {
            return;
        }
        importRunning = true;
        setNotice("正在扫描文件夹…", false);
        io.execute(() -> {
            List<Uri> uris = new ArrayList<>();
            try {
                collectJars(DocumentFile.fromTreeUri(this, tree), uris, 0);
            } catch (Exception ignored) {
            }
            ui.post(() -> {
                importRunning = false;
                if (uris.isEmpty()) {
                    setNotice("所选文件夹里没有 .jar 文件", true);
                    return;
                }
                importUris(uris);
            });
        });
    }

    private void collectJars(DocumentFile dir, List<Uri> out, int depth) {
        if (dir == null || depth > 3) {
            return;
        }
        DocumentFile[] children = dir.listFiles();
        for (DocumentFile child : children) {
            if (child.isDirectory()) {
                collectJars(child, out, depth + 1);
                continue;
            }
            String name = child.getName();
            if (name != null && name.toLowerCase(Locale.ROOT).endsWith(".jar")) {
                out.add(child.getUri());
            }
        }
    }

    private void handleIntent(Intent intent) {
        if (intent == null) {
            return;
        }
        String action = intent.getAction();
        if (Intent.ACTION_SEND.equals(action)) {
            Uri uri = (Uri) intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (uri != null) {
                importUris(Collections.singletonList(uri));
            }
        } else if (Intent.ACTION_VIEW.equals(action)) {
            Uri uri = intent.getData();
            if (uri != null) {
                importUris(Collections.singletonList(uri));
            }
        }
    }

    private void importUris(final List<Uri> uris) {
        if (importRunning) {
            return;
        }
        importRunning = true;
        setNotice("正在读取 " + uris.size() + " 个文件…", false);
        io.execute(() -> {
            File dir = new File(getCacheDir(), "imports");
            //noinspection ResultOfMethodCallIgnored
            dir.mkdirs();
            List<ModEntry> added = new ArrayList<>();
            int ignored = 0;
            for (Uri uri : uris) {
                String name = displayName(uri);
                if (name == null || !name.toLowerCase(Locale.ROOT).endsWith(".jar")) {
                    ignored++;
                    continue;
                }
                File dest = uniqueFile(dir, name);
                try {
                    Engine.copyUriToFile(this, uri, dest);
                } catch (IOException e) {
                    ignored++;
                    continue;
                }
                JarMetaParser.Parsed parsed = JarMetaParser.inspect(dest);
                ModEntry entry = new ModEntry(dest);
                entry.sha512 = parsed.sha512;
                entry.meta = parsed.meta;
                entry.parseError = parsed.error;
                if (parsed.meta != null && parsed.meta.name != null && !parsed.meta.name.trim().isEmpty()) {
                    entry.display = parsed.meta.name;
                }
                added.add(entry);
            }
            final int ignoredCount = ignored;
            ui.post(() -> {
                importRunning = false;
                int addedCount = 0;
                for (ModEntry entry : added) {
                    boolean dup = false;
                    for (ModEntry existing : mods) {
                        if (existing.fileName.equals(entry.fileName)) {
                            dup = true;
                            break;
                        }
                    }
                    if (!dup) {
                        mods.add(entry);
                        addedCount++;
                    }
                }
                if (screen == Screen.HOME) {
                    if (homeAdapterHolder != null) {
                        homeAdapterHolder.adapter.notifyDataSetChanged();
                    }
                    updateModCount();
                    updateStartButton();
                }
                if (ignoredCount > 0) {
                    setNotice("已添加 " + addedCount + " 个，忽略 " + ignoredCount + " 个非 .jar 文件", true);
                } else if (addedCount > 0) {
                    setNotice(null, false);
                } else {
                    setNotice("这些文件已在列表中", false);
                }
            });
        });
    }

    private String displayName(Uri uri) {
        String name = null;
        try (Cursor cursor = getContentResolver().query(uri, null, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) {
                    name = cursor.getString(idx);
                }
            }
        } catch (Exception ignored) {
        }
        if (name == null) {
            name = uri.getLastPathSegment();
        }
        return name;
    }

    private File uniqueFile(File dir, String name) {
        File candidate = new File(dir, name);
        if (!candidate.exists()) {
            return candidate;
        }
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        for (int i = 1; i < 10000; i++) {
            candidate = new File(dir, stem + " (" + i + ")" + ext);
            if (!candidate.exists()) {
                return candidate;
            }
        }
        return new File(dir, System.currentTimeMillis() + "-" + name);
    }

    private void updateModCount() {
        TextView v = findViewById(R.id.modCount);
        if (v != null) {
            v.setText("已添加的MOD (" + mods.size() + ")");
        }
    }

    private void updateStartButton() {
        View button = findViewById(R.id.startButton);
        if (button != null) {
            button.setEnabled(!mods.isEmpty() && selectedVersion != null && selectedLoader != null);
        }
    }

    private void setNotice(String text, boolean error) {
        if (screen != Screen.HOME) {
            if (text != null) {
                Toast.makeText(this, text, Toast.LENGTH_SHORT).show();
            }
            return;
        }
        TextView v = findViewById(R.id.homeNotice);
        if (v == null) {
            return;
        }
        if (text == null || text.isEmpty()) {
            v.setVisibility(View.GONE);
        } else {
            v.setText(text);
            v.setTextColor(getColor(error ? R.color.err : R.color.warn));
            v.setVisibility(View.VISIBLE);
        }
    }

    private void refreshVersionSpinner() {
        Spinner spinner = findViewById(R.id.versionSpinner);
        if (spinner == null) {
            return;
        }
        List<String> labels = new ArrayList<>(versions);
        if (labels.isEmpty()) {
            labels.add("加载中…");
        }
        suppressSpinner = true;
        ArrayAdapter<String> adapter = new ArrayAdapter<>(this, R.layout.spinner_item, labels);
        adapter.setDropDownViewResource(R.layout.spinner_dropdown_item);
        spinner.setAdapter(adapter);
        int index = selectedVersion == null ? -1 : versions.indexOf(selectedVersion);
        if (index >= 0) {
            spinner.setSelection(index, false);
        }
        suppressSpinner = false;
    }

    private void refreshLoaderSpinner() {
        Spinner spinner = findViewById(R.id.loaderSpinner);
        if (spinner == null) {
            return;
        }
        List<String> labels = new ArrayList<>();
        for (Loader l : loaders) {
            labels.add(l.label);
        }
        if (labels.isEmpty()) {
            labels.add("—");
        }
        suppressSpinner = true;
        ArrayAdapter<String> adapter = new ArrayAdapter<>(this, R.layout.spinner_item, labels);
        adapter.setDropDownViewResource(R.layout.spinner_dropdown_item);
        spinner.setAdapter(adapter);
        int index = selectedLoader == null ? -1 : loaders.indexOf(selectedLoader);
        if (index >= 0) {
            spinner.setSelection(index, false);
        }
        spinner.setEnabled(!loaders.isEmpty() && selectedVersion != null);
        suppressSpinner = false;
        updateLoaderHint();
    }

    private void updateLoaderHint() {
        TextView hint = findViewById(R.id.loaderHint);
        if (hint == null) {
            return;
        }
        if (selectedVersion == null) {
            hint.setText("请先选择目标 MC 版本，加载器列表会自动获取");
        } else if (loaders.isEmpty()) {
            hint.setText("正在检测 " + selectedVersion + " 可用加载器…");
        } else {
            StringBuilder sb = new StringBuilder("当前版本 " + selectedVersion + " 可用加载器：");
            for (int i = 0; i < loaders.size(); i++) {
                if (i > 0) {
                    sb.append(" / ");
                }
                sb.append(loaders.get(i).label);
            }
            hint.setText(sb.toString());
        }
    }

    // ---------------- 版本 / 加载器 ----------------

    private void loadVersions() {
        setNotice("正在获取 MC 版本列表…", false);
        io.execute(() -> {
            try {
                final List<String> list = Catalog.fetchVersions();
                ui.post(() -> {
                    versions.clear();
                    versions.addAll(list);
                    if (selectedVersion == null && !versions.isEmpty()) {
                        selectedVersion = versions.get(0);
                    }
                    if (screen == Screen.HOME) {
                        refreshVersionSpinner();
                        updateStartButton();
                    }
                    setNotice(null, false);
                    if (selectedVersion != null) {
                        loadLoaders(selectedVersion);
                    }
                });
            } catch (Exception e) {
                ui.post(() -> setNotice("无法获取 MC 版本列表，请检查网络后重试：" + message(e), true));
            }
        });
    }

    private void loadLoaders(final String mc) {
        final long serial = ++loaderRequestSerial;
        List<Loader> cached = loaderCache.get(mc);
        if (cached != null) {
            if (isCurrentLoaderRequest(serial, loaderRequestSerial, mc, selectedVersion)) {
                applyLoaders(cached);
            }
            return;
        }
        if (screen == Screen.HOME) {
            TextView hint = findViewById(R.id.loaderHint);
            if (hint != null) {
                hint.setText("正在检测 " + mc + " 可用加载器…");
            }
            Spinner spinner = findViewById(R.id.loaderSpinner);
            if (spinner != null) {
                spinner.setEnabled(false);
            }
        }
        io.execute(() -> {
            try {
                final List<Loader> list = Catalog.fetchLoaders(mc);
                ui.post(() -> {
                    if (isCurrentLoaderRequest(serial, loaderRequestSerial, mc, selectedVersion)) {
                        loaderCache.put(mc, list);
                        applyLoaders(list);
                    }
                });
            } catch (Exception e) {
                ui.post(() -> {
                    if (!isCurrentLoaderRequest(serial, loaderRequestSerial, mc, selectedVersion)
                            || screen != Screen.HOME) {
                        return;
                    }
                    TextView hint = findViewById(R.id.loaderHint);
                    if (hint != null) {
                        hint.setText("加载器列表获取失败：" + message(e));
                    }
                    Spinner spinner = findViewById(R.id.loaderSpinner);
                    if (spinner != null) {
                        spinner.setEnabled(false);
                    }
                });
            }
        });
    }

    static boolean isCurrentLoaderRequest(long serial, long currentSerial,
                                          String mc, String selectedVersion) {
        return serial == currentSerial && mc.equals(selectedVersion);
    }

    private void applyLoaders(List<Loader> list) {
        loaders.clear();
        loaders.addAll(list);
        if (selectedLoader == null || !loaders.contains(selectedLoader)) {
            selectedLoader = loaders.contains(Loader.FABRIC)
                    ? Loader.FABRIC
                    : (loaders.isEmpty() ? null : loaders.get(0));
        }
        if (screen == Screen.HOME) {
            refreshLoaderSpinner();
            updateStartButton();
        }
    }

    private String message(Throwable e) {
        String m = e.getMessage();
        return m == null || m.isEmpty() ? e.getClass().getSimpleName() : m;
    }

    // ---------------- ② 检测 ----------------

    private void startDetection() {
        if (mods.isEmpty() || selectedVersion == null || selectedLoader == null) {
            return;
        }
        target = new Target(selectedVersion, selectedLoader);
        results.clear();
        downloads.clear();
        zipFile = null;
        exportNotice = null;
        cancel = new AtomicBoolean(false);

        screen = Screen.DETECTING;
        setContentView(R.layout.screen_detecting);
        findViewById(R.id.cancelDetect).setOnClickListener(v -> cancelDetection());
        engine.detect(new ArrayList<>(mods), target, cancel);
    }

    private void cancelDetection() {
        if (cancel != null) {
            cancel.set(true);
        }
        showHome();
    }

    @Override
    public void onDetectProgress(int done, int total, String item) {
        if (screen != Screen.DETECTING) {
            return;
        }
        ProgressBar bar = findViewById(R.id.detectBar);
        if (bar != null) {
            bar.setProgress(total == 0 ? 0 : done * 100 / total);
        }
        TextView text = findViewById(R.id.detectCount);
        if (text != null) {
            String s = "已完成 " + done + "/" + total + " 个MOD";
            if (item != null && !item.isEmpty()) {
                s = s + "\n最近完成：" + item;
            }
            text.setText(s);
        }
    }

    @Override
    public void onDetectDone(List<Detection> list) {
        if (screen != Screen.DETECTING) {
            return;
        }
        results.clear();
        results.addAll(list);
        int okCount = 0;
        boolean allTransient = true;
        for (Detection d : results) {
            if (d.isOk()) {
                okCount++;
            }
            if (!d.transientFail) {
                allTransient = false;
            }
        }
        if (results.isEmpty()) {
            showHome();
            setNotice("检测未产生结果，请重试", true);
        } else if (okCount == 0 && allTransient) {
            errorSource = ErrSource.DETECT;
            errorMessage = "检测阶段出现网络异常（如断网 / 超时 / 429 限流），未能完成任何模组的查询。\n共 "
                    + results.size() + " 个 MOD 受影响。";
            showError();
        } else {
            showResults();
        }
    }

    // ---------------- 2.5 错误 ----------------

    private void showError() {
        screen = Screen.ERROR;
        setContentView(R.layout.screen_error);
        TextView source = findViewById(R.id.errorSource);
        source.setText(errorSource == ErrSource.DETECT ? "来源：检测阶段" : "来源：转换/下载阶段");
        TextView msg = findViewById(R.id.errorMessage);
        msg.setText(errorMessage);
        findViewById(R.id.errorBack).setOnClickListener(v -> backFromError());
        findViewById(R.id.errorRetry).setOnClickListener(v -> retryFromError());
    }

    private void backFromError() {
        if (errorSource == ErrSource.DETECT) {
            showHome();
        } else {
            showResults();
        }
    }

    private void retryFromError() {
        if (errorSource == ErrSource.DETECT) {
            startDetection();
        } else {
            beginDownload(plansToDownload());
        }
    }

    // ---------------- ③ 结果 ----------------

    private void showResults() {
        screen = Screen.RESULT;
        setContentView(R.layout.screen_result);

        List<Detection> ok = new ArrayList<>();
        List<Detection> fail = new ArrayList<>();
        for (Detection d : results) {
            if (d.isOk()) {
                ok.add(d);
            } else {
                fail.add(d);
            }
        }
        String label = target != null ? target.label() : "-";
        ((TextView) findViewById(R.id.resultSummary)).setText(
                "目标 " + label + " · 通过 " + ok.size() + " 个 · 失败 " + fail.size() + " 个");
        ((TextView) findViewById(R.id.okTitle)).setText("以下MOD可转版本 (" + ok.size() + "个)");
        ((TextView) findViewById(R.id.failTitle)).setText("以下MOD无法使用/无法转版本 (" + fail.size() + "个)");

        RecyclerView okList = findViewById(R.id.okList);
        okList.setLayoutManager(new LinearLayoutManager(this));
        okList.setAdapter(new Adapters.ResultAdapter(ok, true));

        RecyclerView failList = findViewById(R.id.failList);
        failList.setLayoutManager(new LinearLayoutManager(this));
        failList.setAdapter(new Adapters.ResultAdapter(fail, false));

        findViewById(R.id.startConvert).setEnabled(!ok.isEmpty());
        findViewById(R.id.startConvert).setOnClickListener(v -> beginDownload(plansToDownload()));
        findViewById(R.id.resultBack).setOnClickListener(v -> goHome());
    }

    // ---------------- ④ 转换 ----------------

    private List<DownloadPlan> plansToDownload() {
        List<DownloadPlan> plans = new ArrayList<>();
        for (Detection d : results) {
            if (d.plan == null) {
                continue;
            }
            boolean already = false;
            for (Downloaded dl : downloads) {
                if (dl.file.getName().equals(d.plan.fileName)) {
                    already = true;
                    break;
                }
            }
            if (!already) {
                plans.add(d.plan);
            }
        }
        return plans;
    }

    private void beginDownload(List<DownloadPlan> plans) {
        if (plans.isEmpty()) {
            showResults();
            return;
        }
        if (temp == null) {
            try {
                temp = TempWorkspace.create(getCacheDir());
            } catch (IOException e) {
                errorSource = ErrSource.DOWNLOAD;
                errorMessage = "无法创建隐藏临时目录：" + e.getMessage();
                showError();
                return;
            }
        }
        cancel = new AtomicBoolean(false);
        screen = Screen.CONVERTING;
        setContentView(R.layout.screen_converting);
        findViewById(R.id.cancelDownload).setOnClickListener(v -> cancelDownload());
        engine.download(plans, temp.modsDir(), cancel);
    }

    private void cancelDownload() {
        if (cancel != null) {
            cancel.set(true);
        }
        showResults();
    }

    @Override
    public void onDownloadProgress(int done, int total, long bytesDone, long bytesTotal, String item) {
        if (screen != Screen.CONVERTING) {
            return;
        }
        ProgressBar bar = findViewById(R.id.downloadBar);
        if (bar != null) {
            bar.setProgress(total == 0 ? 0 : done * 100 / total);
        }
        TextView text = findViewById(R.id.downloadCount);
        if (text != null) {
            String s = "已完成 " + done + "/" + total + " 个mod";
            if (item != null && !item.isEmpty()) {
                s = s + "\n正在处理：" + item;
            }
            text.setText(s);
        }
        ProgressBar byteBar = findViewById(R.id.byteBar);
        if (byteBar != null && bytesTotal > 0) {
            byteBar.setProgress((int) (bytesDone * 100 / bytesTotal));
        }
        TextView byteText = findViewById(R.id.byteText);
        if (byteText != null) {
            byteText.setText(String.format(java.util.Locale.CHINA, "下载 %.1f MB / %.1f MB",
                    bytesDone / 1048576.0, bytesTotal / 1048576.0));
        }
    }

    @Override
    public void onDownloadDone(List<Downloaded> ok, List<String[]> failures, boolean transientFail) {
        if (screen != Screen.CONVERTING) {
            return;
        }
        for (Downloaded dl : ok) {
            boolean exists = false;
            for (Downloaded existing : downloads) {
                if (existing.file.getName().equals(dl.file.getName())) {
                    exists = true;
                    break;
                }
            }
            if (!exists) {
                downloads.add(dl);
            }
        }
        if (failures.isEmpty()) {
            showDone();
        } else {
            StringBuilder sb = new StringBuilder();
            sb.append(transientFail ? "网络异常：" : "下载失败：");
            sb.append("有 ").append(failures.size()).append(" 个文件未能完成：\n");
            for (int i = 0; i < failures.size() && i < 3; i++) {
                sb.append("· ").append(failures.get(i)[0]).append("：").append(failures.get(i)[1]).append('\n');
            }
            if (failures.size() > 3) {
                sb.append("…共 ").append(failures.size()).append(" 个文件失败");
            }
            errorSource = ErrSource.DOWNLOAD;
            errorMessage = sb.toString();
            showError();
        }
    }

    // ---------------- ⑤ 完成 ----------------

    private void showDone() {
        screen = Screen.DONE;
        setContentView(R.layout.screen_done);
        int count = downloads.size();
        String label = target != null ? target.label() : "-";
        ((TextView) findViewById(R.id.doneTitle)).setText("成功！已将 " + count + " 个mod转为 " + label + " 版本");

        StringBuilder names = new StringBuilder();
        for (int i = 0; i < downloads.size() && i < 6; i++) {
            if (i > 0) {
                names.append("、");
            }
            names.append(downloads.get(i).file.getName());
        }
        if (downloads.size() > 6) {
            names.append(" 等");
        }
        ((TextView) findViewById(R.id.doneSummary)).setText(
                "文件已存入隐藏临时目录，导出后才会写入你选择的位置：\n" + names);

        findViewById(R.id.exportMods).setOnClickListener(v -> chooseExportDir());
        findViewById(R.id.exportZip).setOnClickListener(v -> startZip());
        findViewById(R.id.doneBack).setOnClickListener(v -> goHome());
        findViewById(R.id.doneNoticeHome).setOnClickListener(v -> goHome());
        findViewById(R.id.doneNoticePrev).setOnClickListener(v -> showResults());

        Spinner spinner = findViewById(R.id.conflictSpinner);
        List<String> labels = new ArrayList<>();
        for (ConflictPolicy p : ConflictPolicy.values()) {
            labels.add(p.label);
        }
        ArrayAdapter<String> adapter = new ArrayAdapter<>(this, R.layout.spinner_item, labels);
        adapter.setDropDownViewResource(R.layout.spinner_dropdown_item);
        spinner.setAdapter(adapter);
        spinner.setSelection(conflict.ordinal(), false);
        spinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (position >= 0 && position < ConflictPolicy.values().length) {
                    conflict = ConflictPolicy.values()[position];
                }
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {
            }
        });

        applyNotice(R.id.doneNotice, R.id.doneNoticeNav);
        findViewById(R.id.exportMods).setEnabled(!exporting);
        findViewById(R.id.exportZip).setEnabled(!exporting);
    }

    private void applyNotice(int noticeId, int navId) {
        TextView notice = findViewById(noticeId);
        View nav = findViewById(navId);
        if (notice == null || nav == null) {
            return;
        }
        if (exportNotice == null || exportNotice.isEmpty()) {
            notice.setVisibility(View.GONE);
            nav.setVisibility(View.GONE);
        } else {
            notice.setText(exportNotice);
            notice.setTextColor(getColor(exportNoticeError ? R.color.err : R.color.ok));
            notice.setVisibility(View.VISIBLE);
            nav.setVisibility(exporting ? View.GONE : View.VISIBLE);
        }
    }

    private void chooseExportDir() {
        if (exporting) {
            return;
        }
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        startActivityForResult(intent, REQ_EXPORT_DIR);
    }

    private void startExportMods(Uri treeUri) {
        if (temp == null) {
            exportNotice = "临时目录不存在，请重新转换";
            exportNoticeError = true;
            if (screen == Screen.DONE) {
                showDone();
            }
            return;
        }
        exporting = true;
        exportNotice = "正在导出…";
        exportNoticeError = false;
        if (screen == Screen.DONE) {
            showDone();
        }
        engine.exportToTree(this, treeUri, temp.modsDir(), conflict);
    }

    // ---------------- ⑥ 压缩 ----------------

    private void startZip() {
        if (temp == null) {
            exportNotice = "临时目录不存在，请重新转换";
            exportNoticeError = true;
            showDone();
            return;
        }
        cancel = new AtomicBoolean(false);
        zipPercent = 0;
        zipFile = null;
        exportNotice = null;
        screen = Screen.ZIPPING;
        setContentView(R.layout.screen_zipping);
        findViewById(R.id.cancelZip).setOnClickListener(v -> cancelZip());
        engine.zip(temp.modsDir(), temp.zipFile(), cancel);
    }

    private void cancelZip() {
        if (cancel != null) {
            cancel.set(true);
        }
        if (temp != null) {
            //noinspection ResultOfMethodCallIgnored
            temp.zipFile().delete();
        }
        zipFile = null;
        showDone();
    }

    @Override
    public void onZipProgress(int percent) {
        if (screen != Screen.ZIPPING) {
            return;
        }
        zipPercent = percent;
        ProgressBar bar = findViewById(R.id.zipBar);
        if (bar != null) {
            bar.setProgress(percent);
        }
        TextView text = findViewById(R.id.zipPercent);
        if (text != null) {
            text.setText("正在压缩至ZIP " + percent + "%");
        }
    }

    @Override
    public void onZipDone(File zip) {
        if (screen != Screen.ZIPPING) {
            return;
        }
        zipFile = zip;
        zipPercent = 100;
        showZipDone();
    }

    @Override
    public void onZipError(String message) {
        if (screen != Screen.ZIPPING) {
            return;
        }
        exportNotice = message;
        exportNoticeError = true;
        showDone();
    }

    // ---------------- ⑦ 压缩完成 ----------------

    private void showZipDone() {
        screen = Screen.ZIP_DONE;
        setContentView(R.layout.screen_zip_done);
        long size = zipFile != null && zipFile.exists() ? zipFile.length() : 0;
        ((TextView) findViewById(R.id.zipDoneSummary)).setText(
                String.format(java.util.Locale.CHINA, "ZIP 大小 %.2f MB，内含 %d 个 MOD",
                        size / 1048576.0, downloads.size()));
        findViewById(R.id.saveZip).setOnClickListener(v -> chooseZipTarget());
        findViewById(R.id.zipDoneBack).setOnClickListener(v -> showDone());
        findViewById(R.id.zipDoneHome).setOnClickListener(v -> goHome());
        findViewById(R.id.zipDonePrev).setOnClickListener(v -> showDone());
        applyNotice(R.id.zipDoneNotice, R.id.zipDoneNav);
        findViewById(R.id.saveZip).setEnabled(!exporting);
    }

    private void chooseZipTarget() {
        if (exporting) {
            return;
        }
        if (zipFile == null || !zipFile.exists()) {
            exportNotice = "ZIP 文件不存在，请重新压缩";
            exportNoticeError = true;
            showZipDone();
            return;
        }
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("application/zip");
        String label = target != null ? target.label() : "mods";
        intent.putExtra(Intent.EXTRA_TITLE, "MCJE-" + label + "-mods.zip");
        startActivityForResult(intent, REQ_SAVE_ZIP);
    }

    private void startExportZip(Uri targetUri) {
        exporting = true;
        exportNotice = "正在保存 ZIP…";
        exportNoticeError = false;
        showZipDone();
        engine.exportZip(this, targetUri, zipFile);
    }

    @Override
    public void onExportDone(int copied, int renamed, int skipped, String targetDesc) {
        exporting = false;
        if (screen == Screen.ZIP_DONE) {
            exportNotice = "ZIP 已保存到" + targetDesc;
        } else {
            StringBuilder sb = new StringBuilder("已导出 ").append(copied).append(" 个MOD 到").append(targetDesc);
            if (renamed > 0) {
                sb.append("（").append(renamed).append(" 个同名文件已自动重命名）");
            }
            if (skipped > 0) {
                sb.append("（跳过 ").append(skipped).append(" 个同名文件）");
            }
            exportNotice = sb.toString();
        }
        exportNoticeError = false;
        rerenderCurrent();
    }

    @Override
    public void onExportError(String message) {
        exporting = false;
        exportNotice = message;
        exportNoticeError = true;
        rerenderCurrent();
    }

    private void rerenderCurrent() {
        if (screen == Screen.DONE) {
            showDone();
        } else if (screen == Screen.ZIP_DONE) {
            showZipDone();
        }
    }

    // ---------------- 导航 ----------------

    private void goHome() {
        if (cancel != null) {
            cancel.set(true);
        }
        if (temp != null) {
            temp.cleanup();
            temp = null;
        }
        downloads.clear();
        results.clear();
        zipFile = null;
        exportNotice = null;
        exportNoticeError = false;
        exporting = false;
        showHome();
    }

    @Override
    public void onBackPressed() {
        switch (screen) {
            case DETECTING:
                cancelDetection();
                break;
            case CONVERTING:
                cancelDownload();
                break;
            case ZIPPING:
                cancelZip();
                break;
            case ERROR:
                backFromError();
                break;
            case RESULT:
            case DONE:
                goHome();
                break;
            case ZIP_DONE:
                showDone();
                break;
            default:
                super.onBackPressed();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_IMPORT) {
            if (resultCode == RESULT_OK && data != null) {
                List<Uri> uris = new ArrayList<>();
                ClipData clip = data.getClipData();
                if (clip != null) {
                    for (int i = 0; i < clip.getItemCount(); i++) {
                        Uri uri = clip.getItemAt(i).getUri();
                        if (uri != null) {
                            uris.add(uri);
                        }
                    }
                } else if (data.getData() != null) {
                    uris.add(data.getData());
                }
                if (!uris.isEmpty()) {
                    importUris(uris);
                }
            }
        } else if (requestCode == REQ_IMPORT_DIR) {
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                Uri tree = data.getData();
                try {
                    getContentResolver().takePersistableUriPermission(
                            tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
                } catch (Exception ignored) {
                }
                importFolder(tree);
            }
        } else if (requestCode == REQ_EXPORT_DIR) {
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                Uri tree = data.getData();
                try {
                    getContentResolver().takePersistableUriPermission(tree,
                            Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                } catch (Exception ignored) {
                }
                startExportMods(tree);
            }
        } else if (requestCode == REQ_SAVE_ZIP) {
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                startExportZip(data.getData());
            }
        }
    }
}
