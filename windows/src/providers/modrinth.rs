//! Modrinth API v2 Provider（真实公开 API，无需 Key）。
//!
//! 流程：
//! 1. 用本地 jar 的 sha512 调用 `POST /v2/version_files` 精确反查项目（最可靠）；
//! 2. 未命中则用元数据里的 modid / 名称搜索 `GET /v2/search`，仅接受 slug 或标题严格匹配；
//! 3. `GET /v2/project/{id}/version?loaders=[...]&game_versions=[...]` 取适配版本；
//! 4. 选择发布日期最新的版本的主文件，返回下载方案。
use super::{
    loader_matches, map_reqwest_err, PlanRequest, Provider, ProviderOutcome, TransientError, UA,
};
use crate::model::{DownloadPlan, Loader};
use serde::Deserialize;
use std::collections::HashMap;

const BASE: &str = "https://api.modrinth.com/v2";

pub struct Modrinth;

#[derive(Debug, Deserialize)]
struct VersionFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    hashes: FileHashes,
}

#[derive(Debug, Default, Deserialize)]
struct FileHashes {
    #[serde(default)]
    sha512: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Version {
    project_id: String,
    version_number: String,
    #[serde(default)]
    date_published: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    files: Vec<VersionFile>,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<SearchHit>,
}

#[derive(Debug, Deserialize)]
struct SearchHit {
    project_id: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    title: String,
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

impl Modrinth {
    fn version_by_hash(
        &self,
        client: &reqwest::blocking::Client,
        sha512: &str,
    ) -> Result<Option<Version>, TransientError> {
        if sha512.len() != 128 {
            return Ok(None);
        }
        let body = serde_json::json!({ "hashes": [sha512], "algorithm": "sha512" });
        let resp = client
            .post(format!("{BASE}/version_files"))
            .header("User-Agent", UA)
            .json(&body)
            .send()
            .map_err(map_reqwest_err("Modrinth 哈希反查失败"))?;
        if !resp.status().is_success() {
            return Err(TransientError(format!(
                "Modrinth 哈希反查返回 HTTP {}",
                resp.status().as_u16()
            )));
        }
        let map: HashMap<String, Version> = resp
            .json()
            .map_err(|e| TransientError(format!("Modrinth 响应解析失败：{e}")))?;
        Ok(map.into_values().next())
    }

    fn search_project(
        &self,
        client: &reqwest::blocking::Client,
        req: &PlanRequest,
    ) -> Result<Option<SearchHit>, TransientError> {
        let facets = r#"[["project_type:mod"]]"#.to_string();
        for term in req.meta.search_terms() {
            let resp = client
                .get(format!("{BASE}/search"))
                .header("User-Agent", UA)
                .query(&[
                    ("query", term.as_str()),
                    ("limit", "10"),
                    ("facets", facets.as_str()),
                ])
                .send()
                .map_err(map_reqwest_err("Modrinth 搜索失败"))?;
            if !resp.status().is_success() {
                return Err(TransientError(format!(
                    "Modrinth 搜索返回 HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let parsed: SearchResponse = resp
                .json()
                .map_err(|e| TransientError(format!("Modrinth 搜索响应解析失败：{e}")))?;
            let want_id = normalize(&req.meta.mod_id);
            let want_name = normalize(&req.meta.name);
            if let Some(hit) = parsed.hits.into_iter().find(|h| {
                (!want_id.is_empty() && normalize(&h.slug) == want_id)
                    || (!want_name.is_empty() && normalize(&h.title) == want_name)
            }) {
                return Ok(Some(hit));
            }
        }
        Ok(None)
    }

    fn project_versions(
        &self,
        client: &reqwest::blocking::Client,
        project_id: &str,
        target_loader: Loader,
        mc: &str,
    ) -> Result<Vec<Version>, TransientError> {
        let loaders: Vec<&str> = target_loader.accepted().to_vec();
        let loaders_param = serde_json::to_string(&loaders).unwrap_or_else(|_| "[]".into());
        let game_param = serde_json::to_string(&[mc]).unwrap_or_else(|_| "[]".into());
        let resp = client
            .get(format!("{BASE}/project/{project_id}/version"))
            .header("User-Agent", UA)
            .query(&[
                ("loaders", loaders_param.as_str()),
                ("game_versions", game_param.as_str()),
            ])
            .send()
            .map_err(map_reqwest_err("Modrinth 版本查询失败"))?;
        if !resp.status().is_success() {
            return Err(TransientError(format!(
                "Modrinth 版本查询返回 HTTP {}",
                resp.status().as_u16()
            )));
        }
        resp.json()
            .map_err(|e| TransientError(format!("Modrinth 版本响应解析失败：{e}")))
    }
}

impl Provider for Modrinth {
    fn name(&self) -> &'static str {
        "Modrinth"
    }

    fn resolve(
        &self,
        client: &reqwest::blocking::Client,
        req: &PlanRequest,
    ) -> Result<ProviderOutcome, TransientError> {
        let by_hash = self.version_by_hash(client, req.sha512)?;
        let (project_id, project_title) = match by_hash {
            Some(v) => (v.project_id, String::new()),
            None => match self.search_project(client, req)? {
                Some(hit) => (hit.project_id, hit.title),
                None => {
                    return Ok(ProviderOutcome::NotListed(
                        "未收录该文件（哈希未匹配，按 modid/名称也未找到同名项目）".to_string(),
                    ))
                }
            },
        };

        let title = if project_title.is_empty() {
            req.meta.name.clone()
        } else {
            project_title
        };

        let mut versions =
            self.project_versions(client, &project_id, req.target.loader, &req.target.mc)?;
        versions.retain(|v| {
            v.game_versions.iter().any(|g| g == &req.target.mc)
                && v.loaders
                    .iter()
                    .any(|l| loader_matches(l, req.target.loader))
                && !v.files.is_empty()
        });
        if versions.is_empty() {
            return Ok(ProviderOutcome::NotUpdated(format!(
                "项目「{title}」未提供 {} {} 的版本",
                req.target.loader.label(),
                req.target.mc
            )));
        }

        // 优先精确加载器标签，其次按发布日期倒序。
        versions.sort_by(|a, b| {
            let a_exact = a
                .loaders
                .iter()
                .any(|l| l.eq_ignore_ascii_case(req.target.loader.id()));
            let b_exact = b
                .loaders
                .iter()
                .any(|l| l.eq_ignore_ascii_case(req.target.loader.id()));
            b_exact
                .cmp(&a_exact)
                .then_with(|| b.date_published.cmp(&a.date_published))
        });

        for v in versions {
            if let Some(file) = v
                .files
                .iter()
                .find(|f| f.primary)
                .or_else(|| v.files.first())
            {
                return Ok(ProviderOutcome::Found(DownloadPlan {
                    provider: "Modrinth".to_string(),
                    project: title,
                    version_number: v.version_number,
                    file_name: file.filename.clone(),
                    url: file.url.clone(),
                    size: file.size,
                    sha512: file.hashes.sha512.clone(),
                }));
            }
        }
        Ok(ProviderOutcome::NotListed(
            "Modrinth 版本中没有可用文件".to_string(),
        ))
    }
}
