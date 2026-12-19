//! 更新源（Provider）抽象层。
//!
//! 设计原则：只使用真实公开 API，禁止拼装虚假下载链接。
//! - Modrinth API v2：支持 sha512 文件反查项目 + 版本筛选（默认启用）
//! - CurseForge：官方 Key 通道或 MCIMirror / api.curse.tools 免 Key 公共通道
//! - Fabric Meta API：用于 MC 版本列表兜底与 Fabric 可用性探测（见 catalog.rs）
use crate::model::{DownloadPlan, JarMeta, Loader, Target};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

pub mod curseforge;
pub mod modrinth;

pub const UA: &str = "MCJE-ModConverter/1.0";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(25);

pub fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(UA)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(READ_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())
}

/// 临时性错误（断网 / 超时 / 429 / 5xx），与永久失败区分开。
#[derive(Debug)]
pub struct TransientError(pub String);

pub struct PlanRequest<'a> {
    pub meta: &'a JarMeta,
    pub sha512: &'a str,
    pub target: &'a Target,
}

#[derive(Debug)]
pub enum ProviderOutcome {
    Found(DownloadPlan),
    /// 更新源收录了该模组，但没有适配目标版本/加载器的文件。
    NotUpdated(String),
    /// 更新源没有该模组的下载途径。
    NotListed(String),
}

pub trait Provider: Send + Sync {
    fn name(&self) -> &'static str;
    fn resolve(
        &self,
        client: &reqwest::blocking::Client,
        req: &PlanRequest,
    ) -> Result<ProviderOutcome, TransientError>;
}

pub fn default_providers() -> Vec<Box<dyn Provider>> {
    vec![
        Box::new(modrinth::Modrinth),
        Box::new(curseforge::CurseForge::from_env()),
    ]
}

pub struct Resolution {
    pub outcome: ProviderOutcome,
    pub transient: Option<String>,
}

/// 依次询问所有 Provider，返回优先级最高的结论：Found > NotUpdated > NotListed。
pub fn resolve(
    providers: &[Box<dyn Provider>],
    client: &reqwest::blocking::Client,
    req: &PlanRequest,
) -> Resolution {
    let mut not_updated: Option<String> = None;
    let mut not_listed: Vec<String> = Vec::new();
    let mut transient: Option<String> = None;

    for p in providers {
        match p.resolve(client, req) {
            Ok(ProviderOutcome::Found(plan)) => {
                return Resolution {
                    outcome: ProviderOutcome::Found(plan),
                    transient: None,
                }
            }
            Ok(ProviderOutcome::NotUpdated(detail)) => {
                if not_updated.is_none() {
                    not_updated = Some(format!("{}：{}", p.name(), detail));
                }
            }
            Ok(ProviderOutcome::NotListed(detail)) => {
                not_listed.push(format!("{}：{}", p.name(), detail));
            }
            Err(TransientError(msg)) => {
                if transient.is_none() {
                    transient = Some(format!("{}：{}", p.name(), msg));
                }
            }
        }
    }

    if let Some(detail) = not_updated {
        Resolution {
            outcome: ProviderOutcome::NotUpdated(detail),
            transient,
        }
    } else {
        Resolution {
            outcome: ProviderOutcome::NotListed(if not_listed.is_empty() {
                "未检测到下载途径".to_string()
            } else {
                not_listed.join("；")
            }),
            transient,
        }
    }
}

/// 下载单个文件到 path，progress 回调参数为 (已下载字节, 总字节[可能为 0])。
pub fn download_file(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<u64, DownloadError> {
    use std::sync::atomic::Ordering;
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| DownloadError::Transient(map_reqwest_err("下载请求失败")(e).0))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        return Err(if code == 429 || code >= 500 {
            DownloadError::Transient(format!("HTTP {code}"))
        } else {
            DownloadError::Permanent(format!("HTTP {code}"))
        });
    }
    let total = resp.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    if let Some(dir) = dest.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut file = File::create(&tmp)
        .map_err(|e| DownloadError::Permanent(format!("无法写入临时文件：{e}")))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(DownloadError::Cancelled);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&tmp);
                return Err(DownloadError::Transient(format!("读取数据流失败：{e}")));
            }
        };
        file.write_all(&buf[..n])
            .map_err(|e| DownloadError::Permanent(format!("写入磁盘失败：{e}")))?;
        done += n as u64;
        progress(done, total);
    }
    file.flush().ok();
    drop(file);
    std::fs::rename(&tmp, dest)
        .map_err(|e| DownloadError::Permanent(format!("保存文件失败：{e}")))?;
    Ok(done)
}

#[derive(Debug)]
pub enum DownloadError {
    Transient(String),
    Permanent(String),
    Cancelled,
}

pub fn map_reqwest_err(prefix: &'static str) -> impl Fn(reqwest::Error) -> TransientError {
    move |e: reqwest::Error| {
        let kind = if e.is_timeout() {
            "超时"
        } else if e.is_connect() {
            "无法连接（请检查网络）"
        } else if e.is_request() {
            "请求失败"
        } else {
            "网络错误"
        };
        TransientError(format!("{prefix}：{kind}"))
    }
}

pub fn loader_matches(plan_loader: &str, target: Loader) -> bool {
    target
        .accepted()
        .iter()
        .any(|l| plan_loader.eq_ignore_ascii_case(l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// 真实网络联调：MCJE_TEST_JAR=<本地 jar 路径> cargo test -- --ignored --nocapture
    #[test]
    #[ignore = "需要网络；设置环境变量 MCJE_TEST_JAR 指向一个真实的模组 jar"]
    fn live_detect_and_catalog() {
        let jar = std::env::var("MCJE_TEST_JAR").expect("需要 MCJE_TEST_JAR");
        let parsed = crate::jar_meta::inspect(Path::new(&jar));
        println!("解析错误: {:?}", parsed.error);
        let meta = parsed.meta.expect("无法解析 jar 元数据");
        println!(
            "元数据: {} {} 加载器 {:?}",
            meta.mod_id, meta.name, meta.loaders
        );

        let client = http_client().unwrap();
        let mc = meta
            .mc_range
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .trim_start_matches('[')
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .unwrap_or("")
            .to_string();
        let mc = if mc.is_empty() {
            "1.21.1".to_string()
        } else {
            mc
        };
        println!("目标 MC 版本（取自 jar 依赖范围）: {mc}");
        let loaders = crate::catalog::fetch_loaders(&client, &mc).unwrap();
        println!("可用加载器: {:?}", loaders);
        assert!(!loaders.is_empty());

        let target = Target {
            mc: mc.clone(),
            loader: Loader::Fabric,
        };
        let req = PlanRequest {
            meta: &meta,
            sha512: &parsed.sha512,
            target: &target,
        };
        let providers = default_providers();
        let res = resolve(&providers, &client, &req);
        match res.outcome {
            ProviderOutcome::Found(plan) => {
                println!(
                    "命中: {} {} -> {}",
                    plan.provider, plan.version_number, plan.url
                );
                assert!(plan.url.starts_with("https://"));
            }
            other => panic!("未命中: {other:?}"),
        }
    }
}
