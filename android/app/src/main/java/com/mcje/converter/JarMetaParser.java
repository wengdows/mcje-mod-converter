package com.mcje.converter;

import com.mcje.converter.Models.JarMeta;
import com.mcje.converter.Models.Loader;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Enumeration;
import java.util.List;
import java.util.Locale;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * 解析 .jar 内常见模组元数据：
 * fabric.mod.json / quilt.mod.json / META-INF/mods.toml /
 * META-INF/neoforge.mods.toml / mcmod.info。
 */
public final class JarMetaParser {

    private JarMetaParser() {
    }

    public static final class Parsed {
        public JarMeta meta;
        public String sha512 = "";
        public String error;
    }

    public static Parsed inspect(File jar) {
        Parsed out = new Parsed();
        try {
            out.sha512 = sha512(jar);
        } catch (IOException e) {
            out.error = "读取文件失败：" + e.getMessage();
            return out;
        }

        JarMeta meta = null;
        try (ZipFile zip = new ZipFile(jar)) {
            String fabric = readEntry(zip, "fabric.mod.json");
            String quilt = readEntry(zip, "quilt.mod.json");
            String neoforgeToml = readEntry(zip, "META-INF/neoforge.mods.toml");
            String forgeToml = readEntry(zip, "META-INF/mods.toml");
            String mcmodInfo = readEntry(zip, "mcmod.info");

            List<JarMeta> metas = new ArrayList<>();
            JarMeta m;
            if (fabric != null && (m = parseFabric(fabric)) != null) {
                metas.add(m);
            }
            if (quilt != null && (m = parseQuilt(quilt)) != null) {
                metas.add(m);
            }
            if (neoforgeToml != null && (m = parseModsToml(neoforgeToml, Loader.NEOFORGE)) != null) {
                metas.add(m);
            }
            if (forgeToml != null && (m = parseModsToml(forgeToml, Loader.FORGE)) != null) {
                metas.add(m);
            }
            if (mcmodInfo != null && (m = parseMcmodInfo(mcmodInfo)) != null) {
                metas.add(m);
            }
            if (!metas.isEmpty()) {
                meta = merge(metas, jar.getName());
            }
        } catch (IOException e) {
            out.error = "不是有效的 .jar / zip 文件";
            return out;
        }

        if (meta == null) {
            out.error = "未在 jar 内找到模组元数据（可能不是模组文件）";
        } else {
            out.meta = meta;
        }
        return out;
    }

    private static JarMeta merge(List<JarMeta> metas, String fileName) {
        JarMeta out = new JarMeta();
        for (JarMeta m : metas) {
            for (Loader l : m.loaders) {
                if (!out.loaders.contains(l)) {
                    out.loaders.add(l);
                }
            }
            if (out.modId.isEmpty() && !m.modId.isEmpty()) {
                out.modId = m.modId;
            }
            if (out.name.isEmpty() && !m.name.isEmpty()) {
                out.name = m.name;
            }
            if (out.version.isEmpty() && !m.version.isEmpty()) {
                out.version = m.version;
            }
            if (out.authors.isEmpty() && !m.authors.isEmpty()) {
                out.authors = m.authors;
            }
            if (out.description.isEmpty() && !m.description.isEmpty()) {
                out.description = m.description;
            }
            if (out.mcRange.isEmpty() && !m.mcRange.isEmpty()) {
                out.mcRange = m.mcRange;
            }
        }
        if (out.name.isEmpty()) {
            out.name = out.modId.isEmpty() ? stripExtension(fileName) : out.modId;
        }
        if (out.modId.isEmpty()) {
            out.modId = out.name.toLowerCase(Locale.ROOT).replaceAll("[^a-z0-9_-]", "-");
        }
        return out;
    }

    private static String stripExtension(String name) {
        int i = name.lastIndexOf('.');
        return i > 0 ? name.substring(0, i) : name;
    }

    private static String readEntry(ZipFile zip, String name) {
        Enumeration<? extends ZipEntry> entries = zip.entries();
        while (entries.hasMoreElements()) {
            ZipEntry e = entries.nextElement();
            if (!e.getName().equalsIgnoreCase(name)) {
                continue;
            }
            try (InputStream in = zip.getInputStream(e)) {
                ByteArrayOutputStream bos = new ByteArrayOutputStream();
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) > 0) {
                    bos.write(buf, 0, n);
                }
                return new String(bos.toByteArray(), StandardCharsets.UTF_8);
            } catch (IOException ex) {
                return null;
            }
        }
        return null;
    }

    public static String sha512(File file) throws IOException {
        MessageDigest md;
        try {
            md = MessageDigest.getInstance("SHA-512");
        } catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
        try (InputStream in = new FileInputStream(file)) {
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) {
                md.update(buf, 0, n);
            }
        }
        StringBuilder sb = new StringBuilder(128);
        for (byte b : md.digest()) {
            sb.append(String.format("%02x", b & 0xff));
        }
        return sb.toString();
    }

    private static String clean(String s) {
        if (s == null) {
            return "";
        }
        String t = s.trim();
        if (t.startsWith("${") || t.equals("0.0.0")) {
            return "";
        }
        return t;
    }

    public static JarMeta parseFabric(String text) {
        try {
            JSONObject o = new JSONObject(text);
            String id = clean(o.optString("id"));
            String name = clean(o.optString("name"));
            if (id.isEmpty() && name.isEmpty()) {
                return null;
            }
            JarMeta m = new JarMeta();
            m.modId = id;
            m.name = name;
            m.version = clean(o.optString("version"));
            m.description = clean(o.optString("description"));
            m.authors = authors(o.opt("authors"));
            JSONObject depends = o.optJSONObject("depends");
            if (depends != null) {
                m.mcRange = clean(depends.optString("minecraft"));
            }
            m.loaders.add(Loader.FABRIC);
            if (o.optJSONObject("quilt_loader") != null) {
                m.loaders.add(Loader.QUILT);
            }
            return m;
        } catch (Exception e) {
            return null;
        }
    }

    public static JarMeta parseQuilt(String text) {
        try {
            JSONObject root = new JSONObject(text);
            JSONObject q = root.optJSONObject("quilt_loader");
            if (q == null) {
                return null;
            }
            JarMeta m = new JarMeta();
            m.modId = clean(q.optString("id"));
            m.version = clean(q.optString("version"));
            JSONObject metadata = q.optJSONObject("metadata");
            if (metadata != null) {
                m.name = clean(metadata.optString("name"));
                m.description = clean(metadata.optString("description"));
                JSONObject contributors = metadata.optJSONObject("contributors");
                if (contributors != null) {
                    StringBuilder sb = new StringBuilder();
                    for (int i = 0; i < contributors.names().length() && i < 3; i++) {
                        if (sb.length() > 0) {
                            sb.append(", ");
                        }
                        sb.append(contributors.names().optString(i));
                    }
                    m.authors = sb.toString();
                }
            }
            if (m.modId.isEmpty() && m.name.isEmpty()) {
                return null;
            }
            m.loaders.add(Loader.QUILT);
            return m;
        } catch (Exception e) {
            return null;
        }
    }

    private static String authors(Object value) {
        if (value == null) {
            return "";
        }
        if (value instanceof String) {
            return (String) value;
        }
        if (value instanceof JSONObject) {
            JSONObject o = (JSONObject) value;
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < o.names().length() && i < 3; i++) {
                if (sb.length() > 0) {
                    sb.append(", ");
                }
                sb.append(o.optString(o.names().optString(i)));
            }
            return sb.toString();
        }
        if (value instanceof JSONArray) {
            JSONArray arr = (JSONArray) value;
            List<String> names = new ArrayList<>();
            for (int i = 0; i < arr.length() && names.size() < 3; i++) {
                Object item = arr.opt(i);
                if (item instanceof String) {
                    names.add((String) item);
                } else if (item instanceof JSONObject) {
                    String n = ((JSONObject) item).optString("name");
                    if (!n.isEmpty()) {
                        names.add(n);
                    }
                }
            }
            return String.join(", ", names);
        }
        return "";
    }

    /** 面向 mods.toml / neoforge.mods.toml 的轻量 TOML 解析（只取需要的字段）。 */
    public static JarMeta parseModsToml(String text, Loader loader) {
        String modId = "";
        String name = "";
        String version = "";
        String authors = "";
        String description = "";
        String mcRange = "";
        String section = "";
        boolean depIsMinecraft = false;
        boolean collectingDescription = false;
        StringBuilder descBuf = new StringBuilder();

        for (String raw : text.split("\n", -1)) {
            String line = raw.trim();
            if (collectingDescription) {
                if (line.endsWith("'''")) {
                    descBuf.append('\n').append(line, 0, line.length() - 3);
                    description = descBuf.toString().trim();
                    collectingDescription = false;
                } else {
                    descBuf.append('\n').append(line);
                }
                continue;
            }
            if (line.isEmpty() || line.startsWith("#")) {
                continue;
            }
            if (line.startsWith("[[")) {
                if (line.startsWith("[[mods")) {
                    section = "mods";
                } else if (line.startsWith("[[dependencies")) {
                    section = "deps";
                    depIsMinecraft = false;
                } else {
                    section = "other";
                }
                continue;
            }
            if (line.startsWith("[")) {
                section = "other";
                continue;
            }
            int eq = line.indexOf('=');
            if (eq < 0) {
                continue;
            }
            String key = line.substring(0, eq).trim();
            String val = line.substring(eq + 1).trim();

            if (val.startsWith("'''")) {
                String rest = val.substring(3);
                if (rest.endsWith("'''")) {
                    if (description.isEmpty()) {
                        description = rest.substring(0, rest.length() - 3).trim();
                    }
                } else {
                    descBuf.setLength(0);
                    descBuf.append(rest);
                    collectingDescription = true;
                }
                continue;
            }
            val = unquote(val);

            if ("mods".equals(section)) {
                switch (key) {
                    case "modId":
                        if (modId.isEmpty()) {
                            modId = clean(val);
                        }
                        break;
                    case "displayName":
                        if (name.isEmpty()) {
                            name = clean(val);
                        }
                        break;
                    case "version":
                        if (version.isEmpty()) {
                            version = clean(val);
                        }
                        break;
                    case "authors":
                        if (authors.isEmpty()) {
                            authors = val;
                        }
                        break;
                    case "description":
                        if (description.isEmpty()) {
                            description = val;
                        }
                        break;
                    default:
                        break;
                }
            } else if ("deps".equals(section)) {
                if ("modId".equals(key)) {
                    depIsMinecraft = val.equalsIgnoreCase("minecraft");
                } else if ("versionRange".equals(key) && depIsMinecraft && mcRange.isEmpty()) {
                    mcRange = val;
                }
            }
        }

        if (modId.isEmpty() && name.isEmpty()) {
            return null;
        }
        JarMeta m = new JarMeta();
        m.modId = modId;
        m.name = name;
        m.version = version;
        m.authors = authors;
        m.description = description;
        m.mcRange = mcRange;
        m.loaders.add(loader);
        return m;
    }

    private static String unquote(String v) {
        String s = v.trim();
        if (s.length() >= 2) {
            char first = s.charAt(0);
            char last = s.charAt(s.length() - 1);
            if ((first == '\'' && last == '\'') || (first == '"' && last == '"')) {
                return s.substring(1, s.length() - 1).replace("\\\"", "\"").trim();
            }
        }
        return s;
    }

    /** 旧版 Forge（1.12 及更早）的 mcmod.info。 */
    public static JarMeta parseMcmodInfo(String text) {
        try {
            Object root = new org.json.JSONTokener(text).nextValue();
            JSONObject first;
            if (root instanceof JSONArray) {
                JSONArray arr = (JSONArray) root;
                if (arr.length() == 0) {
                    return null;
                }
                first = arr.optJSONObject(0);
            } else if (root instanceof JSONObject) {
                first = (JSONObject) root;
            } else {
                return null;
            }
            if (first == null) {
                return null;
            }
            JarMeta m = new JarMeta();
            m.modId = clean(first.optString("modid"));
            m.name = clean(first.optString("name"));
            m.version = clean(first.optString("version"));
            m.description = clean(first.optString("description"));
            m.mcRange = clean(first.optString("mcversion"));
            m.authors = clean(first.optString("authorList"));
            if (m.modId.isEmpty() && m.name.isEmpty()) {
                return null;
            }
            m.loaders.add(Loader.FORGE);
            return m;
        } catch (Exception e) {
            return null;
        }
    }
}
