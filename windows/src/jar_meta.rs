//! 解析 .jar 内常见模组元数据：fabric.mod.json / quilt.mod.json /
//! META-INF/mods.toml / META-INF/neoforge.mods.toml / mcmod.info。
use crate::model::{JarMeta, Loader};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

pub struct ParsedJar {
    pub meta: Option<JarMeta>,
    pub sha512: String,
    pub error: Option<String>,
}

pub fn inspect(path: &Path) -> ParsedJar {
    let sha512 = match file_sha512(path) {
        Ok(h) => h,
        Err(e) => {
            return ParsedJar {
                meta: None,
                sha512: String::new(),
                error: Some(format!("读取文件失败：{e}")),
            }
        }
    };

    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            return ParsedJar {
                meta: None,
                sha512,
                error: Some(format!("无法打开文件：{e}")),
            }
        }
    };
    let mut zip = match ZipArchive::new(file) {
        Ok(z) => z,
        Err(_) => {
            return ParsedJar {
                meta: None,
                sha512,
                error: Some("不是有效的 .jar / zip 文件".to_string()),
            }
        }
    };

    let fabric = read_entry(&mut zip, "fabric.mod.json");
    let quilt = read_entry(&mut zip, "quilt.mod.json");
    let neoforge_toml = read_entry(&mut zip, "META-INF/neoforge.mods.toml");
    let forge_toml = read_entry(&mut zip, "META-INF/mods.toml");
    let mcmod_info = read_entry(&mut zip, "mcmod.info");

    let mut metas: Vec<JarMeta> = Vec::new();
    if let Some(t) = fabric.as_deref().and_then(parse_fabric_json) {
        metas.push(t);
    }
    if let Some(t) = quilt.as_deref().and_then(parse_quilt_json) {
        metas.push(t);
    }
    if let Some(t) = neoforge_toml
        .as_deref()
        .and_then(|s| parse_mods_toml(s, Loader::NeoForge))
    {
        metas.push(t);
    }
    if let Some(t) = forge_toml
        .as_deref()
        .and_then(|s| parse_mods_toml(s, Loader::Forge))
    {
        metas.push(t);
    }
    if let Some(t) = mcmod_info.as_deref().and_then(parse_mcmod_info) {
        metas.push(t);
    }

    if metas.is_empty() {
        return ParsedJar {
            meta: None,
            sha512,
            error: Some("未在 jar 内找到模组元数据（可能不是模组文件）".to_string()),
        };
    }

    let meta = merge_metas(metas, &path.to_string_lossy());
    ParsedJar {
        meta: Some(meta),
        sha512,
        error: None,
    }
}

fn merge_metas(metas: Vec<JarMeta>, file_stem: &str) -> JarMeta {
    let mut out = JarMeta::default();
    for m in metas {
        for l in m.loaders {
            if !out.loaders.contains(&l) {
                out.loaders.push(l);
            }
        }
        if out.mod_id.is_empty() && !m.mod_id.is_empty() {
            out.mod_id = m.mod_id.clone();
        }
        if out.name.is_empty() && !m.name.is_empty() {
            out.name = m.name.clone();
        }
        if out.version.is_empty() && !m.version.is_empty() {
            out.version = m.version.clone();
        }
        if out.authors.is_empty() && !m.authors.is_empty() {
            out.authors = m.authors.clone();
        }
        if out.description.is_empty() && !m.description.is_empty() {
            out.description = m.description.clone();
        }
        if out.mc_range.is_empty() && !m.mc_range.is_empty() {
            out.mc_range = m.mc_range.clone();
        }
    }
    if out.name.is_empty() {
        out.name = if out.mod_id.is_empty() {
            file_stem.to_string()
        } else {
            out.mod_id.clone()
        };
    }
    if out.mod_id.is_empty() {
        out.mod_id = sanitize_id(&out.name);
    }
    out
}

fn sanitize_id(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn strip_placeholder(s: &str) -> String {
    let t = s.trim();
    if t.starts_with("${") || t == "0.0.0" {
        String::new()
    } else {
        t.to_string()
    }
}

fn read_entry(zip: &mut ZipArchive<File>, name: &str) -> Option<String> {
    // 注意：ZipArchive::file_names() 的顺序与 by_index 的索引并不一致，
    // 必须按索引逐个比较条目名，否则会读到错误的文件内容。
    for i in 0..zip.len() {
        let mut f = match zip.by_index(i) {
            Ok(f) => f,
            Err(_) => continue,
        };
        if !f.name().eq_ignore_ascii_case(name) {
            continue;
        }
        let mut raw = Vec::new();
        return match f.read_to_end(&mut raw) {
            Ok(_) => Some(String::from_utf8_lossy(&raw).into_owned()),
            Err(_) => None,
        };
    }
    None
}

pub fn file_sha512(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(strip_placeholder)
        .unwrap_or_default()
}

fn authors_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(items)) => items
            .iter()
            .map(|it| match it {
                Value::String(s) => s.clone(),
                Value::Object(o) => o
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(", "),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o
            .values()
            .filter_map(|x| x.as_str())
            .take(3)
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

pub fn parse_fabric_json(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let id = json_str(&v, "id");
    let name = json_str(&v, "name");
    let version = json_str(&v, "version");
    if id.is_empty() && name.is_empty() {
        return None;
    }
    let mc_range = v
        .get("depends")
        .and_then(|d| d.get("minecraft"))
        .map(|x| x.as_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let mut loaders = vec![Loader::Fabric];
    // 少数 jar 同时带 quilt_loader 段的情况下由 quilt.mod.json 单独处理
    if let Some(q) = v.get("quilt_loader") {
        if q.is_object() {
            loaders.push(Loader::Quilt);
        }
    }
    Some(JarMeta {
        mod_id: id,
        name,
        version,
        loaders,
        authors: authors_to_string(v.get("authors")),
        description: json_str(&v, "description"),
        mc_range,
    })
}

pub fn parse_quilt_json(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let loader = v.get("quilt_loader")?;
    let id = json_str(loader, "id");
    let version = json_str(loader, "version");
    let metadata = loader.get("metadata");
    let name = metadata.map(|m| json_str(m, "name")).unwrap_or_default();
    if id.is_empty() && name.is_empty() {
        return None;
    }
    let description = metadata
        .map(|m| json_str(m, "description"))
        .unwrap_or_default();
    let authors = metadata.and_then(|m| m.get("contributors")).map(|c| {
        if let Some(o) = c.as_object() {
            o.keys().take(3).cloned().collect::<Vec<_>>().join(", ")
        } else {
            authors_to_string(Some(c))
        }
    });
    Some(JarMeta {
        mod_id: id,
        name,
        version,
        loaders: vec![Loader::Quilt],
        authors: authors.unwrap_or_default(),
        description,
        mc_range: String::new(),
    })
}

pub fn parse_mods_toml(text: &str, loader: Loader) -> Option<JarMeta> {
    let doc: toml::Value = toml::from_str(text).ok()?;
    let mods = doc.get("mods")?.as_array()?;
    let first = mods.first()?;
    let mod_id = first
        .get("modId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let display = first
        .get("displayName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let version = first
        .get("version")
        .and_then(|v| v.as_str())
        .map(strip_placeholder)
        .unwrap_or_default();
    let description = first
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let authors = first
        .get("authors")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if mod_id.is_empty() && display.is_empty() {
        return None;
    }
    let mut mc_range = String::new();
    if let Some(deps) = doc.get("dependencies").and_then(|d| d.as_table()) {
        for (_, arr) in deps {
            if let Some(list) = arr.as_array() {
                for dep in list {
                    let is_mc = dep
                        .get("modId")
                        .and_then(|v| v.as_str())
                        .map(|s| s.eq_ignore_ascii_case("minecraft"))
                        .unwrap_or(false);
                    if is_mc {
                        mc_range = dep
                            .get("versionRange")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        break;
                    }
                }
            }
        }
    }
    Some(JarMeta {
        mod_id,
        name: display,
        version,
        loaders: vec![loader],
        authors,
        description,
        mc_range,
    })
}

/// 旧版 Forge（1.12 及更早）的 mcmod.info，兼容解析。
pub fn parse_mcmod_info(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let first = match &v {
        Value::Array(items) => items.first()?.clone(),
        Value::Object(_) => v,
        _ => return None,
    };
    let id = json_str(&first, "modid");
    let name = json_str(&first, "name");
    let version = json_str(&first, "version");
    if id.is_empty() && name.is_empty() {
        return None;
    }
    Some(JarMeta {
        mod_id: id,
        name,
        version,
        loaders: vec![Loader::Forge],
        authors: json_str(&first, "authorList"),
        description: json_str(&first, "description"),
        mc_range: json_str(&first, "mcversion"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fabric_meta() {
        let txt = r#"{"schemaVersion":1,"id":"jade","version":"11.0.0","name":"Jade",
            "description":"Waila fork","authors":["Snownee"],"depends":{"minecraft":">=1.20.1"}}"#;
        let m = parse_fabric_json(txt).unwrap();
        assert_eq!(m.mod_id, "jade");
        assert_eq!(m.name, "Jade");
        assert_eq!(m.version, "11.0.0");
        assert_eq!(m.authors, "Snownee");
        assert_eq!(m.loaders, vec![Loader::Fabric]);
    }

    #[test]
    fn forge_toml() {
        let txt = r#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"
[[mods]]
modId="examplemod"
version="1.2.3"
displayName="Example Mod"
description='''demo'''
authors="someone"
[[dependencies.examplemod]]
    modId="minecraft"
    mandatory=true
    versionRange="[1.20.1,1.21)"
"#;
        let m = parse_mods_toml(txt, Loader::Forge).unwrap();
        assert_eq!(m.mod_id, "examplemod");
        assert_eq!(m.version, "1.2.3");
        assert_eq!(m.mc_range, "[1.20.1,1.21)");
    }

    #[test]
    fn quilt_meta() {
        let txt = r#"{"schema_version":1,"quilt_loader":{"id":"qmod","version":"2.0.0",
            "metadata":{"name":"Quilt Mod","description":"d","contributors":{"A":"OWNER"}}}}"#;
        let m = parse_quilt_json(txt).unwrap();
        assert_eq!(m.mod_id, "qmod");
        assert_eq!(m.name, "Quilt Mod");
        assert_eq!(m.loaders, vec![Loader::Quilt]);
    }

    #[test]
    fn mcmod_info_legacy() {
        let txt = r#"[{"modid":"oldmod","name":"Old","version":"1.0","mcversion":"1.12.2"}]"#;
        let m = parse_mcmod_info(txt).unwrap();
        assert_eq!(m.mod_id, "oldmod");
        assert_eq!(m.loaders, vec![Loader::Forge]);
    }
}
