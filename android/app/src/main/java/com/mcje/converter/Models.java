package com.mcje.converter;

import java.io.File;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * 公共数据模型（与 Windows 端 Rust 的 model.rs 一一对应）。
 */
public final class Models {

    private Models() {
    }

    /** 目标模组加载器。 */
    public enum Loader {
        FABRIC("fabric", "Fabric"),
        FORGE("forge", "Forge"),
        NEOFORGE("neoforge", "NeoForge"),
        QUILT("quilt", "Quilt");

        public final String id;
        public final String label;

        Loader(String id, String label) {
            this.id = id;
            this.label = label;
        }

        public static final Loader[] ALL = values();

        /** 更新源中可接受的标签；Quilt 官方兼容 Fabric 模组。 */
        public String[] accepted() {
            return this == QUILT ? new String[]{"quilt", "fabric"} : new String[]{id};
        }

        public static Loader fromId(String raw) {
            if (raw == null) {
                return null;
            }
            switch (raw.trim().toLowerCase(Locale.ROOT)) {
                case "fabric":
                case "fabricloader":
                    return FABRIC;
                case "forge":
                    return FORGE;
                case "neoforge":
                    return NEOFORGE;
                case "quilt":
                case "quilt_loader":
                    return QUILT;
                default:
                    return null;
            }
        }
    }

    /** 从 jar 中解析出的模组元数据。 */
    public static final class JarMeta {
        public String modId = "";
        public String name = "";
        public String version = "";
        public String authors = "";
        public String description = "";
        public String mcRange = "";
        public final List<Loader> loaders = new ArrayList<>();

        public String loaderLabel() {
            if (loaders.isEmpty()) {
                return "未知";
            }
            StringBuilder sb = new StringBuilder();
            for (Loader l : loaders) {
                if (sb.length() > 0) {
                    sb.append('/');
                }
                sb.append(l.label);
            }
            return sb.toString();
        }

        public List<String> searchTerms() {
            List<String> out = new ArrayList<>();
            for (String s : new String[]{modId, name}) {
                String t = s == null ? "" : s.trim();
                if (!t.isEmpty() && !containsIgnoreCase(out, t)) {
                    out.add(t);
                }
            }
            return out;
        }

        private static boolean containsIgnoreCase(List<String> list, String value) {
            for (String s : list) {
                if (s.equalsIgnoreCase(value)) {
                    return true;
                }
            }
            return false;
        }
    }

    /** 导入列表中的一个 .jar。 */
    public static final class ModEntry {
        public final File file;
        public final String fileName;
        public String display;
        public String sha512 = "";
        public JarMeta meta;
        public String parseError;

        public ModEntry(File file) {
            this.file = file;
            this.fileName = file.getName();
            this.display = file.getName();
        }

        public String subtitle() {
            if (meta == null) {
                return "无法解析元数据";
            }
            String s = meta.loaderLabel();
            if (meta.version != null && !meta.version.isEmpty()) {
                s = s + " · " + meta.version;
            }
            return s;
        }
    }

    /** 目标平台。 */
    public static final class Target {
        public final String mc;
        public final Loader loader;

        public Target(String mc, Loader loader) {
            this.mc = mc;
            this.loader = loader;
        }

        public String label() {
            return loader.label + "-" + mc;
        }
    }

    /** 更新源给出的适配下载方案。 */
    public static final class DownloadPlan {
        public String provider = "";
        public String project = "";
        public String versionNumber = "";
        public String fileName = "";
        public String url = "";
        public String sha512;
        public long size;
    }

    /** 单个模组的检测结论。 */
    public static final class Detection {
        public int order;
        public String fileName = "";
        public String display = "";
        public String sourceLoader = "";
        public DownloadPlan plan;
        public String failReason;
        /** 临时失败（断网 / 超时 / 429），可重试。 */
        public boolean transientFail;

        public boolean isOk() {
            return plan != null;
        }
    }

    /** 已下载的 MOD。 */
    public static final class Downloaded {
        public DownloadPlan plan;
        public File file;
        public long bytes;
    }

    /** 同名文件策略。 */
    public enum ConflictPolicy {
        RENAME("自动重命名"),
        SKIP("跳过同名"),
        OVERWRITE("覆盖同名");

        public final String label;

        ConflictPolicy(String label) {
            this.label = label;
        }
    }
}
