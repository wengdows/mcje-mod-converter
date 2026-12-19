package com.mcje.converter;

import com.mcje.converter.Models.Loader;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

/**
 * MC 版本 / 加载器目录，全部来自真实 API（Modrinth 标签接口 + Fabric Meta）。
 */
public final class Catalog {

    private static final String MODRINTH = "https://api.modrinth.com/v2";
    private static final String FABRIC_META = "https://meta.fabricmc.net/v2";

    private Catalog() {
    }

    /** 稳定的 MC 版本列表（按发布时间倒序）。 */
    public static List<String> fetchVersions() throws Http.TransientException {
        try {
            String body = Http.get(MODRINTH + "/tag/game_version");
            JSONArray arr = new JSONArray(body);
            List<String[]> pairs = new ArrayList<>();
            for (int i = 0; i < arr.length(); i++) {
                JSONObject o = arr.optJSONObject(i);
                if (o == null) {
                    continue;
                }
                if (!"release".equals(o.optString("version_type"))) {
                    continue;
                }
                String id = o.optString("version");
                if (id.isEmpty()) {
                    continue;
                }
                pairs.add(new String[]{id, o.optString("date")});
            }
            pairs.sort((a, b) -> b[1].compareTo(a[1]));
            List<String> out = new ArrayList<>();
            for (String[] p : pairs) {
                if (!out.contains(p[0])) {
                    out.add(p[0]);
                }
            }
            if (!out.isEmpty()) {
                return out;
            }
        } catch (org.json.JSONException e) {
            // 继续尝试 Fabric Meta
        }
        return fetchVersionsFromFabric();
    }

    private static List<String> fetchVersionsFromFabric() throws Http.TransientException {
        try {
            String body = Http.get(FABRIC_META + "/versions/game");
            JSONArray arr = new JSONArray(body);
            List<String> out = new ArrayList<>();
            for (int i = 0; i < arr.length(); i++) {
                JSONObject o = arr.optJSONObject(i);
                if (o != null && o.optBoolean("stable")) {
                    String id = o.optString("version");
                    if (!id.isEmpty() && !out.contains(id)) {
                        out.add(id);
                    }
                }
            }
            if (out.isEmpty()) {
                throw new Http.TransientException("没有拿到任何稳定的 MC 版本");
            }
            return out;
        } catch (org.json.JSONException e) {
            throw new Http.TransientException("版本列表解析失败：" + e.getMessage());
        }
    }

    /**
     * 探测某个 MC 版本实际可用的加载器：
     * 每个加载器查询 Modrinth 该版本下的模组总数，Fabric 额外用 Fabric Meta 校验。
     */
    public static List<Loader> fetchLoaders(String mc) throws Http.TransientException {
        final Map<Loader, Boolean> available = new ConcurrentHashMap<>();
        final List<String> errors = Collections.synchronizedList(new ArrayList<>());
        ExecutorService pool = Executors.newFixedThreadPool(Loader.ALL.length);
        List<Future<?>> futures = new ArrayList<>();

        for (final Loader loader : Loader.ALL) {
            futures.add(pool.submit(new Callable<Void>() {
                @Override
                public Void call() {
                    try {
                        boolean ok = false;
                        if (loader == Loader.FABRIC) {
                            ok = fabricSupports(mc);
                        }
                        if (!ok) {
                            ok = modCount(mc, loader) > 0;
                        }
                        if (ok) {
                            available.put(loader, Boolean.TRUE);
                        }
                    } catch (Http.TransientException e) {
                        errors.add(loader.label + "：" + e.getMessage());
                    }
                    return null;
                }
            }));
        }
        for (Future<?> f : futures) {
            try {
                f.get(60, TimeUnit.SECONDS);
            } catch (Exception ignored) {
                // 单个加载器探测失败不影响其他结果
            }
        }
        pool.shutdownNow();

        List<Loader> out = new ArrayList<>();
        for (Loader l : Loader.ALL) {
            if (available.containsKey(l)) {
                out.add(l);
            }
        }
        if (out.isEmpty()) {
            throw new Http.TransientException(errors.isEmpty()
                    ? mc + " 没有检测到可用加载器"
                    : "无法获取 " + mc + " 的加载器列表：" + errors.get(0));
        }
        return out;
    }

    private static boolean fabricSupports(String mc) throws Http.TransientException {
        try {
            JSONArray arr = new JSONArray(Http.get(FABRIC_META + "/versions/loader/" + mc));
            return arr.length() > 0;
        } catch (org.json.JSONException e) {
            throw new Http.TransientException("Fabric Meta 响应解析失败：" + e.getMessage());
        }
    }

    private static long modCount(String mc, Loader loader) throws Http.TransientException {
        String facets = "[[\"project_type:mod\"],[\"versions:" + mc + "\"],[\"categories:" + loader.id + "\"]]";
        okhttp3.HttpUrl url = okhttp3.HttpUrl.parse(MODRINTH + "/search").newBuilder()
                .addQueryParameter("limit", "1")
                .addQueryParameter("facets", facets)
                .build();
        try {
            JSONObject o = new JSONObject(Http.get(url));
            return o.optLong("total_hits");
        } catch (org.json.JSONException e) {
            throw new Http.TransientException("Modrinth 搜索响应解析失败：" + e.getMessage());
        }
    }
}
