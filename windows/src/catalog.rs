//! MC 版本 / 加载器目录：全部来自真实 API（Modrinth 标签接口 + Fabric Meta）。
use crate::model::{Loader, McVersion};
use crate::providers::UA;

const MODRINTH: &str = "https://api.modrinth.com/v2";
const FABRIC_META: &str = "https://meta.fabricmc.net/v2";

pub fn fetch_versions(client: &reqwest::blocking::Client) -> Result<Vec<McVersion>, String> {
    match fetch_versions_modrinth(client) {
        Ok(v) if !v.is_empty() => Ok(v),
        Ok(_) => fetch_versions_fabric(client),
        Err(e) => {
            fetch_versions_fabric(client).map_err(|f| format!("{e}；Fabric Meta 兜底同样失败：{f}"))
        }
    }
}

fn fetch_versions_modrinth(client: &reqwest::blocking::Client) -> Result<Vec<McVersion>, String> {
    let resp = client
        .get(format!("{MODRINTH}/tag/game_version"))
        .header("User-Agent", UA)
        .send()
        .map_err(|e| format!("获取 MC 版本列表失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "获取 MC 版本列表失败：HTTP {}",
            resp.status().as_u16()
        ));
    }
    let list: Vec<serde_json::Value> = resp.json().map_err(|e| format!("版本列表解析失败：{e}"))?;
    let mut out: Vec<McVersion> = Vec::new();
    for item in list {
        let version_type = item
            .get("version_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if version_type != "release" {
            continue;
        }
        let Some(id) = item.get("version").and_then(|v| v.as_str()) else {
            continue;
        };
        let date = item
            .get("date")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        out.push(McVersion {
            id: id.to_string(),
            date,
        });
    }
    out.sort_by(|a, b| b.date.cmp(&a.date));
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

fn fetch_versions_fabric(client: &reqwest::blocking::Client) -> Result<Vec<McVersion>, String> {
    let resp = client
        .get(format!("{FABRIC_META}/versions/game"))
        .header("User-Agent", UA)
        .send()
        .map_err(|e| format!("Fabric Meta 请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Fabric Meta 返回 HTTP {}", resp.status().as_u16()));
    }
    let list: Vec<serde_json::Value> = resp
        .json()
        .map_err(|e| format!("Fabric Meta 响应解析失败：{e}"))?;
    let mut out = Vec::new();
    for item in list {
        let stable = item
            .get("stable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !stable {
            continue;
        }
        if let Some(id) = item.get("version").and_then(|v| v.as_str()) {
            out.push(McVersion {
                id: id.to_string(),
                date: String::new(),
            });
        }
    }
    if out.is_empty() {
        return Err("没有拿到任何稳定的 MC 版本".to_string());
    }
    Ok(out)
}

/// 探测某个 MC 版本实际可用的加载器：
/// 对每个加载器查询 Modrinth 该版本下的模组总数，Fabric 额外用 Fabric Meta 校验。
pub fn fetch_loaders(client: &reqwest::blocking::Client, mc: &str) -> Result<Vec<Loader>, String> {
    let mut available = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for loader in Loader::ALL {
        if loader == Loader::Fabric {
            match fabric_supports(client, mc) {
                Ok(true) => available.push(loader),
                Ok(false) => {}
                Err(e) => errors.push(e),
            }
        }
        match mod_count(client, mc, loader) {
            Ok(n) => {
                if n > 0 && !available.contains(&loader) {
                    available.push(loader);
                }
            }
            Err(e) => errors.push(e),
        }
    }

    if available.is_empty() {
        Err(if errors.is_empty() {
            format!("{mc} 没有检测到可用加载器")
        } else {
            format!("无法获取 {mc} 的加载器列表：{}", errors.join("；"))
        })
    } else {
        available.sort_by_key(|l| {
            Loader::ALL
                .iter()
                .position(|x| x == l)
                .unwrap_or(usize::MAX)
        });
        Ok(available)
    }
}

fn fabric_supports(client: &reqwest::blocking::Client, mc: &str) -> Result<bool, String> {
    let resp = client
        .get(format!("{FABRIC_META}/versions/loader/{mc}"))
        .header("User-Agent", UA)
        .send()
        .map_err(|e| format!("Fabric Meta 探测失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Fabric Meta 返回 HTTP {}", resp.status().as_u16()));
    }
    let list: Vec<serde_json::Value> = resp
        .json()
        .map_err(|e| format!("Fabric Meta 响应解析失败：{e}"))?;
    Ok(!list.is_empty())
}

fn mod_count(client: &reqwest::blocking::Client, mc: &str, loader: Loader) -> Result<u64, String> {
    let facets = format!(
        r#"[["project_type:mod"],["versions:{mc}"],["categories:{}"]]"#,
        loader.id()
    );
    let resp = client
        .get(format!("{MODRINTH}/search"))
        .header("User-Agent", UA)
        .query(&[("limit", "1"), ("facets", facets.as_str())])
        .send()
        .map_err(|e| format!("Modrinth 搜索失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Modrinth 搜索返回 HTTP {}", resp.status().as_u16()));
    }
    let v: serde_json::Value = resp
        .json()
        .map_err(|e| format!("Modrinth 搜索响应解析失败：{e}"))?;
    Ok(v.get("total_hits").and_then(|x| x.as_u64()).unwrap_or(0))
}
