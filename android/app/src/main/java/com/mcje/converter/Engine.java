package com.mcje.converter;

import android.content.Context;
import android.net.Uri;
import android.os.Handler;

import androidx.documentfile.provider.DocumentFile;

import com.mcje.converter.Models.ConflictPolicy;
import com.mcje.converter.Models.Detection;
import com.mcje.converter.Models.DownloadPlan;
import com.mcje.converter.Models.Downloaded;
import com.mcje.converter.Models.ModEntry;
import com.mcje.converter.Models.Target;

import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import okhttp3.Request;
import okhttp3.Response;

/**
 * 后台任务：检测 / 下载 / ZIP 压缩 / 导出。
 * 全部在后台线程池执行，通过 Listener + 主线程 Handler 回到 UI。
 */
public final class Engine {

    public interface Listener {
        void onDetectProgress(int done, int total, String item);

        void onDetectDone(List<Detection> results);

        void onDownloadProgress(int done, int total, long bytesDone, long bytesTotal, String item);

        void onDownloadDone(List<Downloaded> downloaded, List<String[]> failures, boolean transientFail);

        void onZipProgress(int percent);

        void onZipDone(File zip);

        void onZipError(String message);

        void onExportDone(int copied, int renamed, int skipped, String target);

        void onExportError(String message);
    }

    private static final int DETECT_CONCURRENCY = 6;
    private static final int DOWNLOAD_CONCURRENCY = 4;

    private final Listener listener;
    private final Handler ui;

    public Engine(Listener listener, Handler ui) {
        this.listener = listener;
        this.ui = ui;
    }

    private void post(Runnable r) {
        ui.post(r);
    }

    // ---------------- 检测 ----------------

    public void detect(final List<ModEntry> entries, final Target target, final AtomicBoolean cancel) {
        new Thread(() -> {
            final int total = entries.size();
            final List<Providers.Provider> providers = Providers.all();
            final List<Detection> results = Collections.synchronizedList(new ArrayList<>());
            final AtomicInteger done = new AtomicInteger();
            final CountDownLatch latch = new CountDownLatch(total);
            ExecutorService workers = Executors.newFixedThreadPool(Math.max(1, Math.min(DETECT_CONCURRENCY, total)));

            for (int i = 0; i < total; i++) {
                final int index = i;
                final ModEntry entry = entries.get(i);
                workers.execute(() -> {
                    if (cancel.get()) {
                        latch.countDown();
                        return;
                    }
                    Detection detection;
                    try {
                        detection = detectOne(providers, entry, target);
                    } catch (Throwable t) {
                        detection = failure(entry, "内部错误：" + t.getMessage(), false);
                    }
                    detection.order = index;
                    results.add(detection);
                    final int finished = done.incrementAndGet();
                    post(() -> listener.onDetectProgress(finished, total, entry.fileName));
                    latch.countDown();
                });
            }

            try {
                latch.await();
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
            workers.shutdownNow();
            if (cancel.get()) {
                return;
            }
            List<Detection> ordered = new ArrayList<>(results);
            ordered.sort(Comparator.comparingInt(d -> d.order));
            post(() -> listener.onDetectDone(ordered));
        }).start();
    }

    private Detection detectOne(List<Providers.Provider> providers, ModEntry entry, Target target) {
        Detection d = new Detection();
        d.fileName = entry.fileName;
        d.display = entry.display;
        d.sourceLoader = entry.meta != null ? entry.meta.loaderLabel() : "";

        if (entry.meta == null) {
            d.failReason = entry.parseError != null ? entry.parseError : "无法解析模组元数据";
            return d;
        }

        Providers.ResolveResult r = Providers.resolveAll(providers, entry, target);
        switch (r.outcome.kind) {
            case FOUND:
                d.plan = r.outcome.plan;
                break;
            case NOT_UPDATED:
                d.failReason = "模组未更新：" + r.outcome.detail;
                break;
            case NOT_LISTED:
            default:
                d.failReason = "未检测到下载途径：" + r.outcome.detail;
                break;
        }
        if (r.transientDetail != null && d.plan == null) {
            d.failReason = d.failReason + "；" + r.transientDetail;
            d.transientFail = true;
        }
        return d;
    }

    private Detection failure(ModEntry entry, String reason, boolean transientFail) {
        Detection d = new Detection();
        d.fileName = entry.fileName;
        d.display = entry.display;
        d.sourceLoader = entry.meta != null ? entry.meta.loaderLabel() : "";
        d.failReason = reason;
        d.transientFail = transientFail;
        return d;
    }

    // ---------------- 下载 ----------------

    public void download(final List<DownloadPlan> plans, final File outDir, final AtomicBoolean cancel) {
        new Thread(() -> {
            if (!outDir.exists() && !outDir.mkdirs()) {
                post(() -> listener.onDownloadDone(new ArrayList<>(), Collections.singletonList(
                        new String[]{"临时目录", "无法创建临时目录"}), true));
                return;
            }
            final int total = plans.size();
            long sum = 0;
            for (DownloadPlan p : plans) {
                sum += Math.max(0, p.size);
            }
            final long bytesTotal = sum;
            final AtomicInteger done = new AtomicInteger();
            final AtomicLong bytesDone = new AtomicLong();
            final List<Downloaded> okList = Collections.synchronizedList(new ArrayList<>());
            final List<String[]> failures = Collections.synchronizedList(new ArrayList<>());
            final AtomicBoolean transientFail = new AtomicBoolean(false);
            final CountDownLatch latch = new CountDownLatch(total);
            ExecutorService workers = Executors.newFixedThreadPool(Math.max(1, Math.min(DOWNLOAD_CONCURRENCY, total)));

            for (final DownloadPlan plan : plans) {
                workers.execute(() -> {
                    if (cancel.get()) {
                        latch.countDown();
                        return;
                    }
                    final String name = safeFileName(plan.fileName);
                    final File dest = new File(outDir, name);
                    try {
                        if (dest.exists() && (plan.size == 0 || dest.length() == plan.size)) {
                            long bytes = dest.length();
                            bytesDone.addAndGet(bytes);
                            Downloaded dl = new Downloaded();
                            dl.plan = plan;
                            dl.file = dest;
                            dl.bytes = bytes;
                            okList.add(dl);
                        } else {
                            long bytes = fetchToFile(plan, dest, cancel, bytesDone, bytesTotal, done, total);
                            if (bytes < 0) {
                                latch.countDown();
                                return;
                            }
                            if (plan.sha512 != null && !plan.sha512.isEmpty()) {
                                String actual = JarMetaParser.sha512(dest);
                                if (!actual.equalsIgnoreCase(plan.sha512)) {
                                    //noinspection ResultOfMethodCallIgnored
                                    dest.delete();
                                    failures.add(new String[]{name, "SHA512 校验不一致，已删除损坏文件"});
                                    int finished = done.incrementAndGet();
                                    post(() -> listener.onDownloadProgress(finished, total, bytesDone.get(), bytesTotal, name));
                                    latch.countDown();
                                    return;
                                }
                            }
                            bytesDone.addAndGet(bytes);
                            Downloaded dl = new Downloaded();
                            dl.plan = plan;
                            dl.file = dest;
                            dl.bytes = bytes;
                            okList.add(dl);
                        }
                    } catch (Http.TransientException e) {
                        transientFail.set(true);
                        failures.add(new String[]{name, "网络临时错误：" + e.getMessage()});
                    } catch (IOException e) {
                        failures.add(new String[]{name, "写入失败：" + e.getMessage()});
                    }
                    int finished = done.incrementAndGet();
                    post(() -> listener.onDownloadProgress(finished, total, bytesDone.get(), bytesTotal, name));
                    latch.countDown();
                });
            }

            try {
                latch.await();
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
            workers.shutdownNow();
            if (cancel.get()) {
                return;
            }
            post(() -> listener.onDownloadDone(new ArrayList<>(okList), new ArrayList<>(failures), transientFail.get()));
        }).start();
    }

    private long fetchToFile(DownloadPlan plan, File dest, AtomicBoolean cancel,
                             AtomicLong bytesDone, long bytesTotal, AtomicInteger done, int total)
            throws IOException, Http.TransientException {
        Request request = new Request.Builder()
                .url(plan.url)
                .header("User-Agent", Http.UA)
                .build();
        try (Response response = Http.client().newCall(request).execute()) {
            if (!response.isSuccessful()) {
                int code = response.code();
                if (code == 429 || code >= 500) {
                    throw new Http.TransientException("HTTP " + code);
                }
                throw new IOException("HTTP " + code);
            }
            if (response.body() == null) {
                throw new IOException("响应内容为空");
            }
            File tmp = new File(dest.getAbsolutePath() + ".part");
            long written = 0;
            long lastReport = 0;
            try (InputStream in = response.body().byteStream();
                 FileOutputStream fos = new FileOutputStream(tmp)) {
                byte[] buf = new byte[64 * 1024];
                int n;
                while ((n = in.read(buf)) > 0) {
                    if (cancel.get()) {
                        //noinspection ResultOfMethodCallIgnored
                        tmp.delete();
                        return -1;
                    }
                    fos.write(buf, 0, n);
                    written += n;
                    long now = System.currentTimeMillis();
                    if (now - lastReport > 150) {
                        lastReport = now;
                        final long reported = bytesDone.get() + written;
                        post(() -> listener.onDownloadProgress(done.get(), total, reported, bytesTotal, dest.getName()));
                    }
                }
                fos.flush();
            }
            if (!tmp.renameTo(dest)) {
                throw new IOException("保存文件失败");
            }
            return written;
        } catch (Http.TransientException e) {
            throw e;
        } catch (IOException e) {
            String msg = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
            throw new Http.TransientException("下载失败：" + msg);
        }
    }

    private static String safeFileName(String name) {
        if (name == null) {
            return "mod.jar";
        }
        int slash = Math.max(name.lastIndexOf('/'), name.lastIndexOf('\\'));
        String base = slash >= 0 ? name.substring(slash + 1) : name;
        base = base.replaceAll("[<>:\"/\\\\|?*\\x00-\\x1f]", "_").trim();
        return base.isEmpty() ? "mod.jar" : base;
    }

    // ---------------- ZIP ----------------

    public void zip(final File modsDir, final File zipOut, final AtomicBoolean cancel) {
        new Thread(() -> {
            File[] raw = modsDir.listFiles();
            List<File> files = new ArrayList<>();
            if (raw != null) {
                for (File f : raw) {
                    if (f.isFile() && f.getName().toLowerCase(Locale.ROOT).endsWith(".jar")) {
                        files.add(f);
                    }
                }
            }
            files.sort(Comparator.comparing(File::getName));
            if (files.isEmpty()) {
                post(() -> listener.onZipError("临时目录中没有可压缩的 MOD"));
                return;
            }
            long total = 0;
            for (File f : files) {
                total += f.length();
            }
            final long totalBytes = total;
            ZipOutputStream zos = null;
            try {
                zos = new ZipOutputStream(new BufferedOutputStream(new FileOutputStream(zipOut)));
                long done = 0;
                int lastPct = -1;
                byte[] buf = new byte[64 * 1024];
                for (File f : files) {
                    if (cancel.get()) {
                        throw new CancelledException();
                    }
                    zos.putNextEntry(new ZipEntry(f.getName()));
                    try (InputStream in = new FileInputStream(f)) {
                        int n;
                        while ((n = in.read(buf)) > 0) {
                            if (cancel.get()) {
                                throw new CancelledException();
                            }
                            zos.write(buf, 0, n);
                            done += n;
                            int pct = totalBytes == 0 ? 100 : (int) (done * 100 / totalBytes);
                            if (pct != lastPct) {
                                lastPct = pct;
                                final int p = pct;
                                post(() -> listener.onZipProgress(p));
                            }
                        }
                    }
                    zos.closeEntry();
                }
                zos.finish();
                zos.close();
                zos = null;
                post(() -> listener.onZipDone(zipOut));
            } catch (CancelledException e) {
                closeQuietly(zos);
                //noinspection ResultOfMethodCallIgnored
                zipOut.delete();
            } catch (IOException e) {
                closeQuietly(zos);
                //noinspection ResultOfMethodCallIgnored
                zipOut.delete();
                final String msg = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
                post(() -> listener.onZipError("压缩失败：" + msg));
            }
        }).start();
    }

    private static final class CancelledException extends RuntimeException {
    }

    private static void closeQuietly(ZipOutputStream zos) {
        if (zos != null) {
            try {
                zos.close();
            } catch (IOException ignored) {
            }
        }
    }

    // ---------------- 导出 ----------------

    public void exportToTree(final Context ctx, final Uri treeUri, final File srcDir, final ConflictPolicy policy) {
        new Thread(() -> {
            try {
                DocumentFile root = DocumentFile.fromTreeUri(ctx, treeUri);
                if (root == null || !root.canWrite()) {
                    post(() -> listener.onExportError("无法写入所选目录，请重新选择"));
                    return;
                }
                File[] raw = srcDir.listFiles();
                List<File> files = new ArrayList<>();
                if (raw != null) {
                    for (File f : raw) {
                        if (f.isFile() && f.getName().toLowerCase(Locale.ROOT).endsWith(".jar")) {
                            files.add(f);
                        }
                    }
                }
                files.sort(Comparator.comparing(File::getName));
                if (files.isEmpty()) {
                    post(() -> listener.onExportError("临时目录中没有可导出的 MOD"));
                    return;
                }

                int copied = 0;
                int renamed = 0;
                int skipped = 0;
                for (File f : files) {
                    String name = f.getName();
                    DocumentFile existing = root.findFile(name);
                    if (existing != null) {
                        if (policy == ConflictPolicy.SKIP) {
                            skipped++;
                            continue;
                        } else if (policy == ConflictPolicy.OVERWRITE) {
                            //noinspection ResultOfMethodCallIgnored
                            existing.delete();
                        } else {
                            name = uniqueName(root, name);
                            renamed++;
                        }
                    }
                    DocumentFile doc = root.createFile("application/java-archive", name);
                    if (doc == null) {
                        throw new IOException("无法创建文件：" + name);
                    }
                    try (InputStream in = new FileInputStream(f)) {
                        OutputStream os = ctx.getContentResolver().openOutputStream(doc.getUri());
                        if (os == null) {
                            throw new IOException("无法打开输出流");
                        }
                        try (OutputStream out = os) {
                            copy(in, out);
                        }
                    }
                    copied++;
                }
                final int c = copied;
                final int r = renamed;
                final int s = skipped;
                post(() -> listener.onExportDone(c, r, s, "所选目录"));
            } catch (IOException e) {
                final String msg = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
                post(() -> listener.onExportError("导出失败：" + msg));
            }
        }).start();
    }

    private static String uniqueName(DocumentFile root, String name) {
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        for (int i = 1; i < 10000; i++) {
            String candidate = stem + " (" + i + ")" + ext;
            if (root.findFile(candidate) == null) {
                return candidate;
            }
        }
        return stem + "-" + System.currentTimeMillis() + ext;
    }

    public void exportZip(final Context ctx, final Uri targetUri, final File zipFile) {
        new Thread(() -> {
            try (InputStream in = new FileInputStream(zipFile)) {
                OutputStream os = ctx.getContentResolver().openOutputStream(targetUri);
                if (os == null) {
                    throw new IOException("无法打开输出流");
                }
                try (OutputStream out = os) {
                    copy(in, out);
                }
                post(() -> listener.onExportDone(1, 0, 0, "所选位置"));
            } catch (IOException e) {
                final String msg = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
                post(() -> listener.onExportError("保存 ZIP 失败：" + msg));
            }
        }).start();
    }

    private static void copy(InputStream in, OutputStream out) throws IOException {
        byte[] buf = new byte[64 * 1024];
        int n;
        while ((n = in.read(buf)) > 0) {
            out.write(buf, 0, n);
        }
        out.flush();
    }

    /** 供 MainActivity 在导入时复制 SAF 文件到私有缓存。 */
    public static void copyUriToFile(Context ctx, Uri uri, File dest) throws IOException {
        InputStream in = ctx.getContentResolver().openInputStream(uri);
        if (in == null) {
            throw new IOException("无法读取所选文件");
        }
        try (InputStream input = in; OutputStream out = new FileOutputStream(dest)) {
            copy(input, out);
        }
    }
}
