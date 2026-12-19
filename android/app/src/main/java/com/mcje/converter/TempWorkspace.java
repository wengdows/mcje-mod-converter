package com.mcje.converter;

import java.io.File;
import java.io.IOException;
import java.util.Random;
import java.util.regex.Pattern;

/**
 * 隐藏临时目录管理（应用私有 cacheDir 下，符合 Scoped Storage）。
 * 目录名 = "." + 100000~800000 的随机数，例如 .276000。
 */
public final class TempWorkspace {

    private static final Pattern TEMP_NAME = Pattern.compile("^\\.\\d{6}$");

    private final File root;

    private TempWorkspace(File root) {
        this.root = root;
    }

    public static TempWorkspace create(File baseDir) throws IOException {
        if (!baseDir.exists() && !baseDir.mkdirs()) {
            throw new IOException("无法创建缓存根目录");
        }
        Random random = new Random();
        for (int i = 0; i < 64; i++) {
            int n = 100000 + random.nextInt(700001);
            File dir = new File(baseDir, "." + n);
            if (dir.mkdir()) {
                File mods = new File(dir, "mods");
                if (!mods.exists() && !mods.mkdir()) {
                    throw new IOException("无法创建临时 MOD 目录");
                }
                return new TempWorkspace(dir);
            }
        }
        throw new IOException("无法创建临时目录（随机名冲突）");
    }

    public File root() {
        return root;
    }

    public File modsDir() {
        return new File(root, "mods");
    }

    public File zipFile() {
        return new File(root, "export.zip");
    }

    public void cleanup() {
        deleteRecursive(root);
    }

    /** 启动时清理历史残留的 .100000~.800000 目录。 */
    public static int cleanupStale(File baseDir) {
        int removed = 0;
        File[] children = baseDir.listFiles();
        if (children == null) {
            return 0;
        }
        for (File child : children) {
            if (!child.isDirectory() || !TEMP_NAME.matcher(child.getName()).matches()) {
                continue;
            }
            try {
                int n = Integer.parseInt(child.getName().substring(1));
                if (n < 100000 || n > 800000) {
                    continue;
                }
            } catch (NumberFormatException e) {
                continue;
            }
            if (deleteRecursive(child)) {
                removed++;
            }
        }
        return removed;
    }

    public static boolean deleteRecursive(File file) {
        if (file == null || !file.exists()) {
            return false;
        }
        if (file.isDirectory()) {
            File[] children = file.listFiles();
            if (children != null) {
                for (File child : children) {
                    deleteRecursive(child);
                }
            }
        }
        return file.delete();
    }
}
