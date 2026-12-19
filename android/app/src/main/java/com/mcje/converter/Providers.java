package com.mcje.converter;

import com.mcje.converter.Models.DownloadPlan;
import com.mcje.converter.Models.JarMeta;
import com.mcje.converter.Models.Loader;
import com.mcje.converter.Models.ModEntry;
import com.mcje.converter.Models.Target;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;

import okhttp3.HttpUrl;

/**
 * 更新源抽象。仅使用真实公开 API，禁止编造下载地址。
 * - Modrinth API v2：sha512 反查 + 版本筛选（默认启用）
 * - CurseForge：MCIMirror / api.curse.tools 免 Key 公共兼容通道
 */
public final class Providers {

    public static final String MODRINTH = "https://api.modrinth.com/v2";

    private Providers() {
    }

    /** 单个 Provider 的结论。 */
    public static final class Outcome {
        public enum Kind {FOUND, NOT_UPDATED, NOT_LISTED}

        public final Kind kind;
        public final String detail;
        public final DownloadPlan plan;

        private Outcome(Kind kind, String detail, DownloadPlan plan) {
            this.kind = kind;
            this.detail = detail;
            this.plan = plan;
        }

        public static Outcome found(DownloadPlan plan) {
            return new Outcome(Kind.FOUND, "", plan);
        }

        public static Outcome notUpdated(String detail) {
            return new Outcome(Kind.NOT_UPDATED, detail, null);
        }

        public static Outcome notListed(String detail) {
            return new Outcome(Kind.NOT_LISTED, detail, null);
        }
    }

    public interface Provider {
        String name();

        Outcome resolve(ModEntry entry, Target target) throws Http.TransientException;
    }

    public static final class ResolveResult {
        public final Outcome outcome;
        /** 若同时出现临时网络错误，记录在此，用于区分“可重试”失败。 */
        public final String transientDetail;

        ResolveResult(Outcome outcome, String transientDetail) {
            this.outcome = outcome;
            this.transientDetail = transientDetail;
        }
    }

    public static List<Provider> all() {
        List<Provider> list = new ArrayList<>();
        list.add(new ModrinthProvider());
        list.add(new CurseForgeProvider());
        return list;
    }

    public static ResolveResult resolveAll(List<Provider> providers, ModEntry entry, Target target) {
        Outcome notUpdated = null;
        List<String> notListed = new ArrayList<>();
        String transientDetail = null;

        for (Provider p : providers) {
            try {
                Outcome o = p.resolve(entry, target);
                if (o.kind == Outcome.Kind.FOUND) {
                    return new ResolveResult(o, null);
                }
                if (o.kind == Outcome.Kind.NOT_UPDATED && notUpdated == null) {
                    notUpdated = Outcome.notUpdated(p.name() + "：" + o.detail);
                } else if (o.kind == Outcome.Kind.NOT_LISTED) {
                    notListed.add(p.name() + "：" + o.detail);
                }
            } catch (Http.TransientException e) {
                if (transientDetail == null) {
                    transientDetail = p.name() + "：" + e.getMessage();
                }
            }
        }

        if (notUpdated != null) {
            return new ResolveResult(notUpdated, transientDetail);
        }
        String detail = notListed.isEmpty() ? "未检测到下载途径" : join(notListed, "；");
        return new ResolveResult(Outcome.notListed(detail), transientDetail);
    }

    private static String join(List<String> items, String sep) {
        StringBuilder sb = new StringBuilder();
        for (String s : items) {
            if (sb.length() > 0) {
                sb.append(sep);
            }
            sb.append(s);
        }
        return sb.toString();
    }

    private static final String MCIMIRROR_CDN = "https://mod.mcimirror.top/";
    private static final String OFFICIAL_CDN = "https://edge.forgecdn.net/";

    static String mirrorDownloadUrl(String url) {
        if (url != null && url.startsWith(OFFICIAL_CDN)) {
            return MCIMIRROR_CDN + url.substring(OFFICIAL_CDN.length());
        }
        return url;
    }

    /** 兼容 CurseForge 常见的“加载器后缀”slug 与带括号限定的标题。 */
    static boolean projectMatches(String wantId, String wantName, String slug, String title) {
        String s = normalize(slug);
        String t = normalize(stripQualifiers(title));
        boolean idOk = wantId != null && !wantId.isEmpty()
                && (s.equals(wantId) || slugVariant(s, wantId));
        boolean nameOk = wantName != null && !wantName.isEmpty() && t.equals(wantName);
        return idOk || nameOk;
    }

    private static boolean slugVariant(String slug, String wantId) {
        String[] suffixes = {"fabric", "forge", "neoforge", "quilt", "legacy", "legacyforge"};
        for (String suffix : suffixes) {
            if (slug.equals(wantId + suffix)) {
                return true;
            }
        }
        return false;
    }

    /** 去掉标题里的括号限定，如 “FTB Library (Fabric)” → “FTB Library”。 */
    static String stripQualifiers(String title) {
        if (title == null) {
            return "";
        }
        int cut = title.length();
        for (int i = 0; i < title.length(); i++) {
            char c = title.charAt(i);
            if (c == '(' || c == '[') {
                cut = i;
                break;
            }
        }
        return title.substring(0, cut).trim();
    }

    private static String normalize(String s) {
        if (s == null) {
            return "";
        }
        return s.replaceAll("[^A-Za-z0-9]", "").toLowerCase(Locale.ROOT);
    }

    private static boolean contains(JSONArray arr, String value) {
        if (arr == null) {
            return false;
        }
        for (int i = 0; i < arr.length(); i++) {
            if (value.equals(arr.optString(i))) {
                return true;
            }
        }
        return false;
    }

    /** Modrinth 实现。 */
    private static final class ModrinthProvider implements Provider {

        @Override
        public String name() {
            return "Modrinth";
        }

        @Override
        public Outcome resolve(ModEntry entry, Target target) throws Http.TransientException {
            JSONObject version = versionByHash(entry.sha512);
            String projectId;
            String title;

            if (version != null) {
                projectId = version.optString("project_id");
                title = entry.display;
            } else {
                JSONObject hit = searchProject(entry.meta);
                if (hit == null) {
                    return Outcome.notListed("未收录该文件（哈希未匹配，按 modid/名称也未找到同名项目）");
                }
                projectId = hit.optString("project_id");
                title = hit.optString("title", entry.display);
            }
            if (projectId.isEmpty()) {
                return Outcome.notListed("未找到对应的项目 ID");
            }

            List<JSONObject> candidates = projectVersions(projectId, target);
            if (candidates.isEmpty()) {
                return Outcome.notUpdated("项目「" + title + "」未提供 " + target.loader.label + " " + target.mc + " 的版本");
            }

            final String exactId = target.loader.id;
            candidates.sort(Comparator
                    .comparing((JSONObject v) -> contains(v.optJSONArray("loaders"), exactId) ? 1 : 0)
                    .thenComparing(v -> v.optString("date_published"))
                    .reversed());

            for (JSONObject v : candidates) {
                JSONObject file = pickFile(v);
                if (file == null) {
                    continue;
                }
                DownloadPlan plan = new DownloadPlan();
                plan.provider = "Modrinth";
                plan.project = title;
                plan.versionNumber = v.optString("version_number");
                plan.fileName = file.optString("filename");
                plan.url = file.optString("url");
                plan.size = file.optLong("size");
                JSONObject hashes = file.optJSONObject("hashes");
                if (hashes != null) {
                    String sha = hashes.optString("sha512");
                    plan.sha512 = sha == null || sha.isEmpty() ? null : sha;
                }
                if (plan.url.startsWith("https://")) {
                    return Outcome.found(plan);
                }
            }
            return Outcome.notListed("Modrinth 版本中没有可用文件");
        }

        private JSONObject pickFile(JSONObject version) {
            JSONArray files = version.optJSONArray("files");
            if (files == null || files.length() == 0) {
                return null;
            }
            JSONObject first = files.optJSONObject(0);
            for (int i = 0; i < files.length(); i++) {
                JSONObject f = files.optJSONObject(i);
                if (f != null && f.optBoolean("primary")) {
                    return f;
                }
            }
            return first;
        }

        private JSONObject versionByHash(String sha512) throws Http.TransientException {
            if (sha512 == null || sha512.length() != 128) {
                return null;
            }
            String body;
            try {
                body = Http.postJson(MODRINTH + "/version_files",
                        new JSONObject().put("hashes", new JSONArray().put(sha512))
                                .put("algorithm", "sha512").toString());
                JSONObject map = new JSONObject(body);
                return map.optJSONObject(sha512);
            } catch (org.json.JSONException e) {
                throw new Http.TransientException("Modrinth 哈希反查响应解析失败：" + e.getMessage());
            }
        }

        private JSONObject searchProject(JarMeta meta) throws Http.TransientException {
            if (meta == null) {
                return null;
            }
            String wantId = normalize(meta.modId);
            String wantName = normalize(meta.name);
            for (String term : meta.searchTerms()) {
                HttpUrl url = HttpUrl.parse(MODRINTH + "/search").newBuilder()
                        .addQueryParameter("query", term)
                        .addQueryParameter("limit", "10")
                        .addQueryParameter("facets", "[[\"project_type:mod\"]]")
                        .build();
                try {
                    JSONObject resp = new JSONObject(Http.get(url));
                    JSONArray hits = resp.optJSONArray("hits");
                    if (hits == null) {
                        continue;
                    }
                    for (int i = 0; i < hits.length(); i++) {
                        JSONObject hit = hits.optJSONObject(i);
                        if (hit == null) {
                            continue;
                        }
                        String slug = normalize(hit.optString("slug"));
                        String title = normalize(hit.optString("title"));
                        if ((!wantId.isEmpty() && slug.equals(wantId))
                                || (!wantName.isEmpty() && title.equals(wantName))) {
                            return hit;
                        }
                    }
                } catch (org.json.JSONException e) {
                    throw new Http.TransientException("Modrinth 搜索响应解析失败：" + e.getMessage());
                }
            }
            return null;
        }

        private List<JSONObject> projectVersions(String projectId, Target target) throws Http.TransientException {
            List<JSONObject> out = new ArrayList<>();
            try {
                JSONArray loaders = new JSONArray();
                for (String l : target.loader.accepted()) {
                    loaders.put(l);
                }
                JSONArray gameVersions = new JSONArray().put(target.mc);
                HttpUrl url = HttpUrl.parse(MODRINTH + "/project/" + projectId + "/version")
                        .newBuilder()
                        .addQueryParameter("loaders", loaders.toString())
                        .addQueryParameter("game_versions", gameVersions.toString())
                        .build();
                JSONArray arr = new JSONArray(Http.get(url));
                for (int i = 0; i < arr.length(); i++) {
                    JSONObject v = arr.optJSONObject(i);
                    if (v == null) {
                        continue;
                    }
                    if (!contains(v.optJSONArray("game_versions"), target.mc)) {
                        continue;
                    }
                    boolean matches = false;
                    JSONArray vl = v.optJSONArray("loaders");
                    if (vl != null) {
                        for (String accepted : target.loader.accepted()) {
                            if (contains(vl, accepted)) {
                                matches = true;
                                break;
                            }
                        }
                    }
                    if (!matches) {
                        continue;
                    }
                    JSONArray files = v.optJSONArray("files");
                    if (files == null || files.length() == 0) {
                        continue;
                    }
                    out.add(v);
                }
            } catch (org.json.JSONException e) {
                throw new Http.TransientException("Modrinth 版本响应解析失败：" + e.getMessage());
            }
            return out;
        }
    }

    /**
     * CurseForge 免 Key 实现，查询优先 MCIMirror，api.curse.tools 兜底。
     * 下载路径和文件名来自接口，按 MCIMirror 官方规则替换 CDN 主机。
     */
    private static final class CurseForgeProvider implements Provider {
        private static final String[] BASES = {
                "https://mod.mcimirror.top/curseforge/v1",
                "https://api.curse.tools/v1/cf"
        };

        @Override
        public String name() {
            return "CurseForge";
        }

        @Override
        public Outcome resolve(ModEntry entry, Target target) throws Http.TransientException {
            List<JSONObject> projects = searchProjects(entry.meta);
            if (projects.isEmpty()) {
                return Outcome.notListed("未找到 slug 或名称与本地元数据兼容的项目");
            }
            String loaderLabel = target.loader.label.toLowerCase(Locale.ROOT);
            List<String> notUpdated = new ArrayList<>();
            String preferred = null;
            boolean missingUrl = false;

            for (JSONObject project : projects) {
                long modId = project.optLong("id");
                if (modId <= 0) {
                    continue;
                }
                String title = project.optString("name", entry.display);
                List<JSONObject> candidates = new ArrayList<>();

                for (int loaderType : loaderTypes(target.loader)) {
                    JSONObject response = getJson("/mods/" + modId + "/files", new String[][]{
                            {"gameVersion", target.mc},
                            {"modLoaderType", String.valueOf(loaderType)},
                            {"pageSize", "50"},
                            {"index", "0"}
                    });
                    JSONArray files = response.optJSONArray("data");
                    if (files == null) {
                        continue;
                    }
                    for (int i = 0; i < files.length(); i++) {
                        JSONObject file = files.optJSONObject(i);
                        if (file != null && fileMatches(file, target)) {
                            candidates.add(file);
                        }
                    }
                }

                if (candidates.isEmpty()) {
                    String detail = "项目「" + title + "」未提供 "
                            + target.loader.label + " " + target.mc + " 的版本";
                    notUpdated.add(detail);
                    if (preferred == null && title.toLowerCase(Locale.ROOT).contains(loaderLabel)) {
                        preferred = detail;
                    }
                    continue;
                }
                candidates.sort((a, b) -> b.optString("fileDate").compareTo(a.optString("fileDate")));

                for (JSONObject file : candidates) {
                    String url = downloadUrl(modId, file);
                    if (url == null) {
                        missingUrl = true;
                        continue;
                    }
                    DownloadPlan plan = new DownloadPlan();
                    plan.provider = "CurseForge·公共通道";
                    plan.project = title;
                    plan.fileName = file.optString("fileName", "mod.jar");
                    plan.versionNumber = file.optString("displayName", plan.fileName);
                    plan.url = mirrorDownloadUrl(url);
                    plan.size = file.optLong("fileLength");
                    plan.sha512 = null;
                    return Outcome.found(plan);
                }
            }

            if (preferred != null) {
                return Outcome.notUpdated(preferred);
            }
            if (!notUpdated.isEmpty()) {
                return Outcome.notUpdated(notUpdated.get(0));
            }
            if (missingUrl) {
                return Outcome.notListed("适配文件未返回可用的官方 CDN 下载地址");
            }
            return Outcome.notListed("未找到 slug 或名称与本地元数据兼容的项目");
        }

        /** 收集所有匹配项目，Fabric/Forge/NeoForge 常拆成多个 CurseForge 条目。 */
        private List<JSONObject> searchProjects(JarMeta meta) throws Http.TransientException {
            List<JSONObject> out = new ArrayList<>();
            if (meta == null) {
                return out;
            }
            String wantId = normalize(meta.modId);
            String wantName = normalize(meta.name);

            // 先用 slug 精确查询，避免短 modid 被热门但无关的项目挤出头几条。
            if (meta.modId != null && !meta.modId.trim().isEmpty()) {
                JSONObject exact = getJson("/mods/search", new String[][]{
                        {"gameId", "432"},
                        {"classId", "6"},
                        {"slug", meta.modId.trim()},
                        {"pageSize", "10"}
                });
                collectProjects(out, exact, wantId, wantName);
            }

            for (String term : meta.searchTerms()) {
                JSONObject response = getJson("/mods/search", new String[][]{
                        {"gameId", "432"},
                        {"classId", "6"},
                        {"searchFilter", term},
                        {"pageSize", "10"},
                        {"index", "0"},
                        {"sortField", "1"},
                        {"sortOrder", "desc"}
                });
                collectProjects(out, response, wantId, wantName);
            }
            return out;
        }

        private void collectProjects(List<JSONObject> out, JSONObject response,
                                     String wantId, String wantName) {
            JSONArray hits = response.optJSONArray("data");
            if (hits == null) {
                return;
            }
            for (int i = 0; i < hits.length(); i++) {
                JSONObject hit = hits.optJSONObject(i);
                if (hit == null) {
                    continue;
                }
                if (!projectMatches(wantId, wantName, hit.optString("slug"), hit.optString("name"))) {
                    continue;
                }
                long id = hit.optLong("id");
                boolean dup = false;
                for (JSONObject existing : out) {
                    if (existing.optLong("id") == id) {
                        dup = true;
                        break;
                    }
                }
                if (!dup) {
                    out.add(hit);
                }
            }
        }

        private JSONObject getJson(String path, String[][] params) throws Http.TransientException {
            Http.TransientException last = null;
            for (String base : BASES) {
                HttpUrl.Builder builder = HttpUrl.parse(base + path).newBuilder();
                for (String[] param : params) {
                    builder.addQueryParameter(param[0], param[1]);
                }
                try {
                    return new JSONObject(Http.get(builder.build()));
                } catch (org.json.JSONException e) {
                    last = new Http.TransientException("CurseForge 响应解析失败：" + e.getMessage());
                } catch (Http.TransientException e) {
                    last = e;
                }
            }
            throw last == null ? new Http.TransientException("CurseForge 公共通道不可用") : last;
        }

        private String downloadUrl(long modId, JSONObject file) throws Http.TransientException {
            String direct = file.optString("downloadUrl");
            if (direct.startsWith("https://")) {
                return direct;
            }
            long fileId = file.optLong("id");
            if (fileId <= 0) {
                return null;
            }
            JSONObject response = getJson("/mods/" + modId + "/files/" + fileId + "/download-url",
                    new String[][]{});
            String url = response.optString("data");
            return url.startsWith("https://") ? url : null;
        }

        private boolean fileMatches(JSONObject file, Target target) {
            JSONArray versions = file.optJSONArray("gameVersions");
            if (!contains(versions, target.mc)) {
                return false;
            }
            for (String accepted : target.loader.accepted()) {
                if (containsIgnoreCase(versions, accepted)) {
                    return true;
                }
            }
            return false;
        }

        private boolean containsIgnoreCase(JSONArray array, String value) {
            if (array == null) {
                return false;
            }
            for (int i = 0; i < array.length(); i++) {
                if (value.equalsIgnoreCase(array.optString(i))) {
                    return true;
                }
            }
            return false;
        }

        /** CurseForge ModLoaderType：Forge=1、Fabric=4、Quilt=5、NeoForge=6。 */
        private int[] loaderTypes(Loader loader) {
            switch (loader) {
                case FORGE:
                    return new int[]{1};
                case FABRIC:
                    return new int[]{4};
                case QUILT:
                    return new int[]{5, 4};
                case NEOFORGE:
                default:
                    return new int[]{6};
            }
        }
    }
}
