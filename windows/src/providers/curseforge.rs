//! CurseForge Provider。
//!
//! - 设置 CURSEFORGE_API_KEY 时使用官方 api.curseforge.com；
//! - 未设置时使用 Lightning-Craft-Launcher 同类的公开兼容通道：
//!   MCIMirror 优先，api.curse.tools 兜底。
//!
//! 下载路径和文件名来自接口的 downloadUrl / download-url；免 Key 时按 MCIMirror
//! 官方规则替换 CDN 主机，不猜测文件路径。
use super::{PlanRequest, Provider, ProviderOutcome, TransientError};
use crate::model::{DownloadPlan, Loader};
use serde_json::Value;

const OFFICIAL: &str = "https://api.curseforge.com/v1";
const MCIMIRROR: &str = "https://mod.mcimirror.top/curseforge/v1";
const MCIMIRROR_CDN: &str = "https://mod.mcimirror.top/";
const OFFICIAL_CDN: &str = "https://edge.forgecdn.net/";
const CURSE_TOOLS: &str = "https://api.curse.tools/v1/cf";
const GAME_ID: &str = "432";
const CLASS_MOD: &str = "6";

pub struct CurseForge {
    api_key: Option<String>,
}

impl CurseForge {
    pub fn from_env() -> Self {
        let key = std::env::var("CURSEFORGE_API_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self { api_key: key }
    }

    fn get_json(
        &self,
        client: &reqwest::blocking::Client,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Value, TransientError> {
        if let Some(key) = &self.api_key {
            return Self::request_base(client, OFFICIAL, path, params, Some(key));
        }

        // MCIMirror 当前实测可用；curse.tools 作为兼容兜底，失败不影响主通道。
        let mut last_error = None;
        for base in [MCIMIRROR, CURSE_TOOLS] {
            match Self::request_base(client, base, path, params, None) {
                Ok(value) => return Ok(value),
                Err(e) => last_error = Some(e),
            }
        }
        Err(last_error.unwrap_or_else(|| TransientError("CurseForge 公共通道不可用".into())))
    }

    fn request_base(
        client: &reqwest::blocking::Client,
        base: &str,
        path: &str,
        params: &[(&str, String)],
        api_key: Option<&String>,
    ) -> Result<Value, TransientError> {
        let mut request = client.get(format!("{base}{path}")).query(params);
        if let Some(key) = api_key {
            request = request.header("x-api-key", key);
        }
        let response = request
            .send()
            .map_err(|e| TransientError(format!("CurseForge 请求失败：{e}")))?;
        if !response.status().is_success() {
            return Err(TransientError(format!(
                "CurseForge 返回 HTTP {}",
                response.status().as_u16()
            )));
        }
        response
            .json()
            .map_err(|e| TransientError(format!("CurseForge 响应解析失败：{e}")))
    }

    /// 收集所有与本地元数据匹配的项目（Fabric/Forge/NeoForge 常分为多个条目）。
    fn search_projects(
        &self,
        client: &reqwest::blocking::Client,
        req: &PlanRequest,
    ) -> Result<Vec<Value>, TransientError> {
        let want_id = normalize(&req.meta.mod_id);
        let want_name = normalize(&req.meta.name);
        let mut out: Vec<Value> = Vec::new();

        // 优先用 slug 精确查询，避免短 modid 被热门但无关的项目挤出头几条。
        if !req.meta.mod_id.trim().is_empty() {
            let value = self.get_json(
                client,
                "/mods/search",
                &[
                    ("gameId", GAME_ID.into()),
                    ("classId", CLASS_MOD.into()),
                    ("slug", req.meta.mod_id.trim().to_string()),
                    ("pageSize", "10".into()),
                ],
            )?;
            collect_projects(&mut out, &value, &want_id, &want_name);
        }

        for term in req.meta.search_terms() {
            let value = self.get_json(
                client,
                "/mods/search",
                &[
                    ("gameId", GAME_ID.into()),
                    ("classId", CLASS_MOD.into()),
                    ("searchFilter", term),
                    ("pageSize", "10".into()),
                    ("index", "0".into()),
                    // 1 = Featured；比 2 = Popularity 更容易让精确项目进入前 10。
                    ("sortField", "1".into()),
                    ("sortOrder", "desc".into()),
                ],
            )?;
            collect_projects(&mut out, &value, &want_id, &want_name);
        }
        Ok(out)
    }

    fn download_url(
        &self,
        client: &reqwest::blocking::Client,
        mod_id: &str,
        file: &Value,
    ) -> Result<Option<String>, TransientError> {
        if let Some(url) = file.get("downloadUrl").and_then(Value::as_str) {
            if url.starts_with("https://") {
                return Ok(Some(url.to_string()));
            }
        }
        let file_id = file.get("id").and_then(Value::as_u64).unwrap_or(0);
        if file_id == 0 {
            return Ok(None);
        }
        let value = self.get_json(
            client,
            &format!("/mods/{mod_id}/files/{file_id}/download-url"),
            &[],
        )?;
        Ok(value
            .get("data")
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("https://"))
            .map(str::to_string))
    }
}

impl Provider for CurseForge {
    fn name(&self) -> &'static str {
        "CurseForge"
    }

    fn resolve(
        &self,
        client: &reqwest::blocking::Client,
        req: &PlanRequest,
    ) -> Result<ProviderOutcome, TransientError> {
        let projects = self.search_projects(client, req)?;
        if projects.is_empty() {
            return Ok(ProviderOutcome::NotListed(
                "未找到 slug 或名称与本地元数据兼容的项目".into(),
            ));
        }

        let loader_label = req.target.loader.label().to_lowercase();
        let mut not_updated: Vec<(String, bool)> = Vec::new();
        let mut missing_url = false;

        for project in projects {
            let Some(mod_id) = project.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let mod_id = mod_id.to_string();
            let title = project
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&req.meta.name)
                .to_string();

            let mut candidates = Vec::new();
            for loader_type in loader_types(req.target.loader) {
                let value = self.get_json(
                    client,
                    &format!("/mods/{mod_id}/files"),
                    &[
                        ("gameVersion", req.target.mc.clone()),
                        ("modLoaderType", loader_type.to_string()),
                        ("pageSize", "50".into()),
                        ("index", "0".into()),
                    ],
                )?;
                for file in value
                    .get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    if file_matches(&file, req.target.loader, &req.target.mc) {
                        candidates.push(file);
                    }
                }
            }

            if candidates.is_empty() {
                not_updated.push((
                    format!(
                        "项目「{title}」未提供 {} {} 的版本",
                        req.target.loader.label(),
                        req.target.mc
                    ),
                    title.to_lowercase().contains(&loader_label),
                ));
                continue;
            }
            candidates.sort_by(|a, b| {
                b.get("fileDate")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(a.get("fileDate").and_then(Value::as_str).unwrap_or(""))
            });

            for file in candidates {
                let Some(url) = self.download_url(client, &mod_id, &file)? else {
                    missing_url = true;
                    continue;
                };
                let url = if self.api_key.is_none() {
                    mirror_download_url(&url)
                } else {
                    url
                };
                let file_name = file
                    .get("fileName")
                    .and_then(Value::as_str)
                    .unwrap_or("mod.jar")
                    .to_string();
                let version_number = file
                    .get("displayName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&file_name)
                    .to_string();
                return Ok(ProviderOutcome::Found(DownloadPlan {
                    provider: if self.api_key.is_some() {
                        "CurseForge".into()
                    } else {
                        "CurseForge·公共通道".into()
                    },
                    project: title,
                    version_number,
                    file_name,
                    url,
                    size: file.get("fileLength").and_then(Value::as_u64).unwrap_or(0),
                    sha512: None,
                }));
            }
        }

        if let Some((detail, _)) = not_updated
            .iter()
            .find(|(_, preferred)| *preferred)
            .or_else(|| not_updated.first())
        {
            return Ok(ProviderOutcome::NotUpdated(detail.clone()));
        }
        if missing_url {
            return Ok(ProviderOutcome::NotListed(
                "适配文件未返回可用的官方 CDN 下载地址".into(),
            ));
        }
        Ok(ProviderOutcome::NotListed(
            "未找到 slug 或名称与本地元数据兼容的项目".into(),
        ))
    }
}

fn collect_projects(out: &mut Vec<Value>, response: &Value, want_id: &str, want_name: &str) {
    for hit in response
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let slug = hit.get("slug").and_then(Value::as_str).unwrap_or("");
        let title = hit.get("name").and_then(Value::as_str).unwrap_or("");
        if !project_matches(want_id, want_name, slug, title) {
            continue;
        }
        let id = hit.get("id").and_then(Value::as_u64);
        if !out
            .iter()
            .any(|x| x.get("id").and_then(Value::as_u64) == id)
        {
            out.push(hit);
        }
    }
}

/// 兼容 CurseForge 常见的“加载器后缀”slug 与带括号限定的标题。
fn project_matches(want_id: &str, want_name: &str, slug: &str, title: &str) -> bool {
    let slug = normalize(slug);
    let title = normalize(strip_qualifiers(title));
    let id_ok = !want_id.is_empty() && (slug == want_id || slug_variant(&slug, want_id));
    let name_ok = !want_name.is_empty() && title == want_name;
    id_ok || name_ok
}

fn slug_variant(slug: &str, want_id: &str) -> bool {
    const SUFFIXES: [&str; 6] = [
        "fabric",
        "forge",
        "neoforge",
        "quilt",
        "legacy",
        "legacyforge",
    ];
    SUFFIXES
        .iter()
        .any(|suffix| slug == format!("{want_id}{suffix}"))
}

/// 去掉标题里的括号限定，如 “FTB Library (Fabric)” → “FTB Library”。
fn strip_qualifiers(title: &str) -> &str {
    let cut = title
        .char_indices()
        .find(|(_, c)| *c == '(' || *c == '[')
        .map(|(i, _)| i)
        .unwrap_or(title.len());
    title[..cut].trim()
}

fn mirror_download_url(url: &str) -> String {
    url.strip_prefix(OFFICIAL_CDN)
        .map(|path| format!("{MCIMIRROR_CDN}{path}"))
        .unwrap_or_else(|| url.to_string())
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

/// CurseForge ModLoaderType：Forge=1、Fabric=4、Quilt=5、NeoForge=6。
fn loader_types(loader: Loader) -> &'static [u8] {
    match loader {
        Loader::Forge => &[1],
        Loader::Fabric => &[4],
        Loader::Quilt => &[5, 4],
        Loader::NeoForge => &[6],
    }
}

fn file_matches(file: &Value, loader: Loader, mc: &str) -> bool {
    let versions = file
        .get("gameVersions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_mc = versions.iter().any(|v| v.as_str() == Some(mc));
    let has_loader = versions.iter().any(|v| {
        v.as_str()
            .map(|name| {
                loader
                    .accepted()
                    .iter()
                    .any(|a| name.eq_ignore_ascii_case(a))
            })
            .unwrap_or(false)
    });
    has_mc && has_loader
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{JarMeta, Target};
    use crate::providers::http_client;

    #[test]
    fn loader_type_mapping() {
        assert_eq!(loader_types(Loader::Forge), &[1]);
        assert_eq!(loader_types(Loader::Fabric), &[4]);
        assert_eq!(loader_types(Loader::Quilt), &[5, 4]);
        assert_eq!(loader_types(Loader::NeoForge), &[6]);
    }

    #[test]
    fn project_matching_handles_loader_suffixed_slugs() {
        assert!(project_matches(
            "ftblibrary",
            "ftblibrary",
            "ftb-library-fabric",
            "FTB Library (Fabric)"
        ));
        assert!(project_matches(
            "ftbultimine",
            "ftbultimine",
            "ftb-ultimine-fabric",
            "FTB Ultimine (Fabric)"
        ));
        assert!(project_matches(
            "jei",
            "justenoughitems",
            "jei",
            "Just Enough Items (JEI)"
        ));
        assert!(!project_matches(
            "ftblibrary",
            "ftblibrary",
            "parker-ultimate-ftb-ultimine-port",
            "Parker FTB Ultimine (Fabric/Forge/NeoForge)"
        ));
    }

    #[test]
    fn collect_projects_keeps_ftb_fabric_entry() {
        let json: Value = serde_json::from_str(
            r#"{"data":[
                {"id":438495,"slug":"ftb-library-fabric","name":"FTB Library (Fabric)"},
                {"id":1,"slug":"unrelated","name":"Unrelated Mod"}]}"#,
        )
        .unwrap();
        let mut out = Vec::new();
        collect_projects(&mut out, &json, "ftblibrary", "ftblibrary");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["id"], 438495);
    }

    /// 运行：cargo test live_curseforge_ftb -- --ignored --nocapture
    #[test]
    #[ignore = "需要网络，验证 FTB 分加载器条目能被正确匹配"]
    fn live_curseforge_ftb() {
        let provider = CurseForge { api_key: None };
        let meta = JarMeta {
            mod_id: "ftblibrary".into(),
            name: "FTB Library".into(),
            ..JarMeta::default()
        };
        let target = Target {
            mc: "26.1.2".into(),
            loader: Loader::Fabric,
        };
        let req = PlanRequest {
            meta: &meta,
            sha512: "",
            target: &target,
        };
        match provider.resolve(&http_client().unwrap(), &req).unwrap() {
            ProviderOutcome::Found(plan) => {
                println!("{} {} -> {}", plan.project, plan.file_name, plan.url);
                assert!(plan.file_name.starts_with("ftb-library-fabric"));
                assert!(plan.url.starts_with("https://mod.mcimirror.top/files/"));
            }
            other => panic!("FTB Library 未命中：{other:?}"),
        }
    }

    #[test]
    fn keyless_download_uses_mcimirror_without_changing_file_path() {
        assert_eq!(
            mirror_download_url("https://edge.forgecdn.net/files/9882/487/jei.jar"),
            "https://mod.mcimirror.top/files/9882/487/jei.jar"
        );
        assert_eq!(
            mirror_download_url("https://mediafilez.forgecdn.net/files/9882/487/jei.jar"),
            "https://mediafilez.forgecdn.net/files/9882/487/jei.jar"
        );
        assert_eq!(
            mirror_download_url("https://edge.forgecdn.net.example.invalid/files/jei.jar"),
            "https://edge.forgecdn.net.example.invalid/files/jei.jar"
        );
    }

    /// 运行：cargo test live_curseforge_keyless -- --ignored --nocapture
    /// 可选 MCJE_TEST_JAR=/path/jei.jar，使用真实 jar 的元数据验证。
    #[test]
    #[ignore = "需要网络，验证 CurseForge 免 Key 公共通道"]
    fn live_curseforge_keyless() {
        let provider = CurseForge { api_key: None };
        let meta = match std::env::var("MCJE_TEST_JAR") {
            Ok(jar) => crate::jar_meta::inspect(std::path::Path::new(&jar))
                .meta
                .expect("无法解析测试 jar 元数据"),
            Err(_) => JarMeta {
                mod_id: "jei".into(),
                name: "Just Enough Items (JEI)".into(),
                ..JarMeta::default()
            },
        };
        let target = Target {
            mc: "1.20.1".into(),
            loader: Loader::Forge,
        };
        let req = PlanRequest {
            meta: &meta,
            sha512: "",
            target: &target,
        };
        let client = http_client().unwrap();
        let outcome = provider.resolve(&client, &req).unwrap();
        match outcome {
            ProviderOutcome::Found(plan) => {
                println!("{} {} -> {}", plan.project, plan.file_name, plan.url);
                assert!(plan.url.starts_with("https://mod.mcimirror.top/files/"));
                assert!(plan.file_name.ends_with(".jar"));

                let dest = std::env::temp_dir().join(format!(
                    "mcje-cf-live-{}-{}",
                    std::process::id(),
                    plan.file_name
                ));
                let bytes = crate::providers::download_file(
                    &client,
                    &plan.url,
                    &dest,
                    &std::sync::atomic::AtomicBool::new(false),
                    |_, _| {},
                )
                .unwrap();
                if plan.size > 0 {
                    assert_eq!(bytes, plan.size);
                }
                let mut magic = [0; 4];
                std::io::Read::read_exact(&mut std::fs::File::open(&dest).unwrap(), &mut magic)
                    .unwrap();
                assert_eq!(&magic, b"PK\x03\x04");
                let _ = std::fs::remove_file(dest);
                println!("MCIMirror 完整下载校验通过：{bytes} 字节");
            }
            other => panic!("CurseForge 未命中：{other:?}"),
        }
    }
}
