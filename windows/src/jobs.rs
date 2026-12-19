//! 多线程任务：检测 / 下载 / ZIP 压缩 / 导出。
//! 统一使用 `Msg` 通道回传主线程，使用 `AtomicBool` 取消令牌。
use crate::model::{ConflictPolicy, Detection, DownloadPlan, Downloaded, ModEntry, Target};
use crate::providers::{
    self, download_file, DownloadError, PlanRequest, Provider, ProviderOutcome,
};
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DETECT_CONCURRENCY: usize = 6;
pub const DOWNLOAD_CONCURRENCY: usize = 4;

pub enum Msg {
    DetectProgress {
        done: usize,
        total: usize,
        item: String,
    },
    DetectDone {
        results: Vec<Detection>,
    },
    DownloadProgress {
        done: usize,
        total: usize,
        bytes_done: u64,
        bytes_total: u64,
        item: String,
    },
    DownloadDone {
        downloaded: Vec<Downloaded>,
        failures: Vec<(String, String)>,
        transient: bool,
    },
    ZipProgress(f32),
    ZipDone(PathBuf),
    ZipError(String),
    ExportDone {
        copied: usize,
        renamed: usize,
        skipped: usize,
        target: String,
    },
    ExportError(String),
}

/// 检测阶段。
pub fn start_detection(
    entries: Vec<ModEntry>,
    target: Target,
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    base_dir: PathBuf,
) {
    std::thread::spawn(move || {
        // 清理历史残留的隐藏临时目录
        crate::tempdir::cleanup_stale(&base_dir);

        let client = match providers::http_client() {
            Ok(c) => c,
            Err(e) => {
                let mut results = Vec::new();
                for entry in &entries {
                    results.push(Detection {
                        file_name: entry.file_name.clone(),
                        display: entry.display.clone(),
                        source_loader: entry
                            .meta
                            .as_ref()
                            .map(|m| m.loader_label())
                            .unwrap_or_default(),
                        plan: None,
                        fail_reason: Some(format!("初始化网络客户端失败：{e}")),
                        transient: true,
                    });
                }
                let _ = tx.send(Msg::DetectDone { results });
                return;
            }
        };

        let total = entries.len();
        if total == 0 {
            let _ = tx.send(Msg::DetectDone {
                results: Vec::new(),
            });
            return;
        }

        let providers: Arc<Vec<Box<dyn Provider>>> = Arc::new(providers::default_providers());
        let queue = Arc::new(Mutex::new(
            entries
                .into_iter()
                .enumerate()
                .collect::<VecDeque<(usize, ModEntry)>>(),
        ));
        let results: Arc<Mutex<Vec<Option<Detection>>>> =
            Arc::new(Mutex::new((0..total).map(|_| None).collect()));
        let done = Arc::new(AtomicUsize::new(0));

        let worker_count = DETECT_CONCURRENCY.min(total);
        let mut handles = Vec::new();
        for _ in 0..worker_count {
            let client = client.clone();
            let providers = providers.clone();
            let queue = queue.clone();
            let results = results.clone();
            let done = done.clone();
            let cancel = cancel.clone();
            let target = target.clone();
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let next = { queue.lock().unwrap().pop_front() };
                let Some((idx, entry)) = next else { break };
                let det = detect_one(&client, providers.as_slice(), &entry, &target, &cancel);
                let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                if let Ok(mut guard) = results.lock() {
                    guard[idx] = Some(det);
                }
                let _ = tx.send(Msg::DetectProgress {
                    done: finished,
                    total,
                    item: entry.file_name.clone(),
                });
            }));
        }
        for h in handles {
            let _ = h.join();
        }

        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let guard = match results.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let collected: Vec<Detection> = guard.iter().flatten().cloned().collect();
        let _ = tx.send(Msg::DetectDone { results: collected });
    });
}

fn detect_one(
    client: &reqwest::blocking::Client,
    providers: &[Box<dyn Provider>],
    entry: &ModEntry,
    target: &Target,
    cancel: &AtomicBool,
) -> Detection {
    let mut det = Detection {
        file_name: entry.file_name.clone(),
        display: entry.display.clone(),
        source_loader: entry
            .meta
            .as_ref()
            .map(|m| m.loader_label())
            .unwrap_or_default(),
        plan: None,
        fail_reason: None,
        transient: false,
    };
    if cancel.load(Ordering::Relaxed) {
        det.fail_reason = Some("已取消".to_string());
        return det;
    }
    let Some(meta) = entry.meta.as_ref() else {
        det.fail_reason = Some(
            entry
                .parse_error
                .clone()
                .unwrap_or_else(|| "无法解析模组元数据".to_string()),
        );
        return det;
    };

    let req = PlanRequest {
        meta,
        sha512: &entry.sha512,
        target,
    };
    let resolution = providers::resolve(providers, client, &req);
    match resolution.outcome {
        ProviderOutcome::Found(plan) => det.plan = Some(plan),
        ProviderOutcome::NotUpdated(detail) => {
            let mut reason = format!("模组未更新：{detail}");
            if let Some(t) = &resolution.transient {
                reason = format!("{reason}；{t}");
            }
            det.fail_reason = Some(reason);
            det.transient = resolution.transient.is_some();
        }
        ProviderOutcome::NotListed(detail) => {
            let mut reason = format!("未检测到下载途径：{detail}");
            if let Some(t) = &resolution.transient {
                reason = format!("{reason}；{t}");
            }
            det.fail_reason = Some(reason);
            det.transient = resolution.transient.is_some();
        }
    }
    det
}

/// 下载阶段：把检测得到的方案下载到临时目录。
pub fn start_download(
    plans: Vec<DownloadPlan>,
    out_dir: PathBuf,
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    skip_existing: bool,
) {
    std::thread::spawn(move || {
        let client = match providers::http_client() {
            Ok(c) => c,
            Err(e) => {
                let failures = plans
                    .iter()
                    .map(|p| (p.file_name.clone(), format!("初始化网络客户端失败：{e}")))
                    .collect();
                let _ = tx.send(Msg::DownloadDone {
                    downloaded: Vec::new(),
                    failures,
                    transient: true,
                });
                return;
            }
        };
        let _ = fs::create_dir_all(&out_dir);

        let total = plans.len();
        let bytes_total: u64 = plans.iter().map(|p| p.size).sum();
        let queue = Arc::new(Mutex::new(
            plans.into_iter().enumerate().collect::<VecDeque<_>>(),
        ));
        let downloaded: Arc<Mutex<Vec<Downloaded>>> = Arc::new(Mutex::new(Vec::new()));
        let failures: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let transient = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let bytes_done = Arc::new(AtomicU64::new(0));
        let worker_count = DOWNLOAD_CONCURRENCY.min(total.max(1));
        let mut handles = Vec::new();

        for _ in 0..worker_count {
            let client = client.clone();
            let out_dir = out_dir.clone();
            let queue = queue.clone();
            let downloaded = downloaded.clone();
            let failures = failures.clone();
            let transient = transient.clone();
            let done = done.clone();
            let bytes_done = bytes_done.clone();
            let cancel = cancel.clone();
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let next = { queue.lock().unwrap().pop_front() };
                let Some((_idx, plan)) = next else { break };

                let dest_name = safe_file_name(&plan.file_name);
                let dest = out_dir.join(&dest_name);

                if skip_existing {
                    if let Ok(meta) = fs::metadata(&dest) {
                        if plan.size == 0 || meta.len() == plan.size {
                            let bytes = meta.len();
                            bytes_done.fetch_add(bytes, Ordering::Relaxed);
                            downloaded.lock().unwrap().push(Downloaded {
                                plan,
                                saved: dest,
                                bytes,
                            });
                            let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                            let _ = tx.send(Msg::DownloadProgress {
                                done: finished,
                                total,
                                bytes_done: bytes_done.load(Ordering::Relaxed),
                                bytes_total,
                                item: dest_name,
                            });
                            continue;
                        }
                    }
                }

                let mut last_report = Instant::now() - Duration::from_secs(1);
                let base = bytes_done.load(Ordering::Relaxed);
                let result = download_file(&client, &plan.url, &dest, &cancel, |cur, _total| {
                    let reported = base + cur;
                    if last_report.elapsed() >= Duration::from_millis(150) {
                        last_report = Instant::now();
                        let _ = tx.send(Msg::DownloadProgress {
                            done: done.load(Ordering::SeqCst),
                            total,
                            bytes_done: reported,
                            bytes_total,
                            item: dest_name.clone(),
                        });
                    }
                });

                match result {
                    Ok(bytes) => {
                        // 校验更新源提供的 sha512，避免拿到损坏 / 被篡改的文件
                        let verified = match plan.sha512.as_deref() {
                            Some(expected) if !expected.is_empty() => {
                                match crate::jar_meta::file_sha512(&dest) {
                                    Ok(actual) => actual.eq_ignore_ascii_case(expected),
                                    Err(_) => false,
                                }
                            }
                            _ => true,
                        };
                        if verified {
                            bytes_done.fetch_add(bytes, Ordering::Relaxed);
                            downloaded.lock().unwrap().push(Downloaded {
                                plan,
                                saved: dest,
                                bytes,
                            });
                        } else {
                            let _ = fs::remove_file(&dest);
                            failures.lock().unwrap().push((
                                dest_name.clone(),
                                "SHA512 校验不一致，已删除损坏文件".to_string(),
                            ));
                        }
                    }
                    Err(DownloadError::Cancelled) => break,
                    Err(DownloadError::Transient(e)) => {
                        transient.store(true, Ordering::Relaxed);
                        failures
                            .lock()
                            .unwrap()
                            .push((dest_name.clone(), format!("网络临时错误：{e}")));
                    }
                    Err(DownloadError::Permanent(e)) => {
                        failures.lock().unwrap().push((dest_name.clone(), e));
                    }
                }
                let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = tx.send(Msg::DownloadProgress {
                    done: finished,
                    total,
                    bytes_done: bytes_done.load(Ordering::Relaxed),
                    bytes_total,
                    item: dest_name,
                });
            }));
        }
        for h in handles {
            let _ = h.join();
        }

        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let downloaded = std::mem::take(&mut *downloaded.lock().unwrap());
        let failures = std::mem::take(&mut *failures.lock().unwrap());
        let _ = tx.send(Msg::DownloadDone {
            downloaded,
            failures,
            transient: transient.load(Ordering::Relaxed),
        });
    });
}

fn safe_file_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "mod.jar".to_string());
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    if cleaned.trim().is_empty() {
        "mod.jar".to_string()
    } else {
        cleaned
    }
}

/// 把 mods 目录压缩为 zip（后台线程，实时百分比，可取消）。
pub fn start_zip(mods_dir: PathBuf, zip_path: PathBuf, tx: Sender<Msg>, cancel: Arc<AtomicBool>) {
    std::thread::spawn(
        move || match build_zip(&mods_dir, &zip_path, &tx, &cancel) {
            Ok(_) => {
                if !cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(Msg::ZipDone(zip_path));
                }
            }
            Err(ZipFailure::Cancelled) => {
                let _ = fs::remove_file(&zip_path);
            }
            Err(ZipFailure::Other(e)) => {
                let _ = fs::remove_file(&zip_path);
                let _ = tx.send(Msg::ZipError(e));
            }
        },
    );
}

enum ZipFailure {
    Cancelled,
    Other(String),
}

fn build_zip(
    mods_dir: &Path,
    zip_path: &Path,
    tx: &Sender<Msg>,
    cancel: &AtomicBool,
) -> Result<u64, ZipFailure> {
    let mut files: Vec<PathBuf> = fs::read_dir(mods_dir)
        .map_err(|e| ZipFailure::Other(format!("读取临时目录失败：{e}")))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(ZipFailure::Other("临时目录中没有可压缩的 MOD".to_string()));
    }
    let total: u64 = files
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum();

    let file =
        fs::File::create(zip_path).map_err(|e| ZipFailure::Other(format!("创建 ZIP 失败：{e}")))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);

    let mut done: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    let mut last_pct: i32 = -1;

    for path in &files {
        if cancel.load(Ordering::Relaxed) {
            return Err(ZipFailure::Cancelled);
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "mod.jar".into());
        zip.start_file(name, options)
            .map_err(|e| ZipFailure::Other(format!("写入 ZIP 条目失败：{e}")))?;
        let mut f =
            fs::File::open(path).map_err(|e| ZipFailure::Other(format!("打开文件失败：{e}")))?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ZipFailure::Cancelled);
            }
            let n = f
                .read(&mut buf)
                .map_err(|e| ZipFailure::Other(format!("读取文件失败：{e}")))?;
            if n == 0 {
                break;
            }
            use std::io::Write;
            zip.write_all(&buf[..n])
                .map_err(|e| ZipFailure::Other(format!("写入 ZIP 失败：{e}")))?;
            done += n as u64;
            let pct = if total == 0 {
                100
            } else {
                ((done as f64 / total as f64) * 100.0) as i32
            };
            if pct != last_pct {
                last_pct = pct;
                let _ = tx.send(Msg::ZipProgress(pct as f32));
            }
        }
    }
    zip.finish()
        .map_err(|e| ZipFailure::Other(format!("完成 ZIP 失败：{e}")))?;
    let _ = tx.send(Msg::ZipProgress(100.0));
    Ok(done)
}

/// 导出：把临时目录中的所有 MOD 复制到用户选择的目录。
pub fn start_export(src_dir: PathBuf, dest_dir: PathBuf, policy: ConflictPolicy, tx: Sender<Msg>) {
    std::thread::spawn(move || match copy_all(&src_dir, &dest_dir, policy) {
        Ok((copied, renamed, skipped)) => {
            let _ = tx.send(Msg::ExportDone {
                copied,
                renamed,
                skipped,
                target: dest_dir.to_string_lossy().to_string(),
            });
        }
        Err(e) => {
            let _ = tx.send(Msg::ExportError(e));
        }
    });
}

pub fn copy_all(
    src_dir: &Path,
    dest_dir: &Path,
    policy: ConflictPolicy,
) -> Result<(usize, usize, usize), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("无法创建目标目录：{e}"))?;
    let entries = fs::read_dir(src_dir).map_err(|e| format!("读取临时目录失败：{e}"))?;
    let mut copied = 0;
    let mut renamed = 0;
    let mut skipped = 0;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let name = match src.file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => continue,
        };
        if !name.to_ascii_lowercase().ends_with(".jar") {
            continue;
        }
        let mut dest = dest_dir.join(&name);
        if dest.exists() {
            match policy {
                ConflictPolicy::Skip => {
                    skipped += 1;
                    continue;
                }
                ConflictPolicy::Overwrite => {}
                ConflictPolicy::Rename => {
                    dest = unique_path(dest_dir, &name);
                    renamed += 1;
                }
            }
        }
        fs::copy(&src, &dest).map_err(|e| format!("复制 {name} 失败：{e}"))?;
        copied += 1;
    }
    Ok((copied, renamed, skipped))
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "mod".into());
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "jar".into());
    for i in 1..10_000 {
        let candidate = dir.join(format!("{stem} ({i}).{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}.{ext}", std::process::id()))
}

/// 导出 ZIP：复制成品 zip 到用户选择的保存路径。
pub fn start_export_zip(src_zip: PathBuf, dest: PathBuf, tx: Sender<Msg>) {
    std::thread::spawn(move || match fs::copy(&src_zip, &dest) {
        Ok(_) => {
            let _ = tx.send(Msg::ExportDone {
                copied: 1,
                renamed: 0,
                skipped: 0,
                target: dest.to_string_lossy().to_string(),
            });
        }
        Err(e) => {
            let _ = tx.send(Msg::ExportError(format!("保存 ZIP 失败：{e}")));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实网络全流程联调：检测 -> 下载 -> 压缩 -> 导出。
    /// 运行：MCJE_TEST_JAR=/path/to/mod.jar MCJE_TEST_MC=26.1.2 \
    ///       cargo test live_full_pipeline -- --ignored --nocapture
    #[test]
    #[ignore = "需要网络与一个真实模组 jar"]
    fn live_full_pipeline() {
        use std::sync::mpsc;

        let jar = std::env::var("MCJE_TEST_JAR").expect("需要 MCJE_TEST_JAR");
        let mc = std::env::var("MCJE_TEST_MC").unwrap_or_else(|_| "26.1.2".to_string());
        let path = std::path::PathBuf::from(&jar);
        let parsed = crate::jar_meta::inspect(&path);
        let entry = ModEntry {
            file_name: path.file_name().unwrap().to_string_lossy().to_string(),
            display: parsed
                .meta
                .as_ref()
                .map(|m| m.name.clone())
                .unwrap_or_default(),
            sha512: parsed.sha512,
            meta: parsed.meta,
            parse_error: None,
            path: path.clone(),
        };
        assert!(entry.meta.is_some(), "无法解析 jar 元数据");

        let base = std::env::temp_dir().join("mcje-live-base");
        std::fs::create_dir_all(&base).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));

        let (tx, rx) = mpsc::channel();
        start_detection(
            vec![entry],
            Target {
                mc: mc.clone(),
                loader: crate::model::Loader::Fabric,
            },
            tx,
            cancel.clone(),
            base.clone(),
        );
        let results = wait_detect(&rx);
        assert_eq!(results.len(), 1);
        let plan = results[0]
            .plan
            .clone()
            .unwrap_or_else(|| panic!("检测失败：{:?}", results[0].fail_reason));
        println!(
            "检测通过：{} {} -> {}",
            plan.project, plan.version_number, plan.file_name
        );

        let ws = crate::tempdir::TempWorkspace::create(&base).unwrap();
        let (tx2, rx2) = mpsc::channel();
        start_download(vec![plan], ws.mods_dir(), tx2, cancel.clone(), false);
        let (downloaded, failures, _) = wait_download(&rx2);
        assert!(failures.is_empty(), "下载失败：{failures:?}");
        assert_eq!(downloaded.len(), 1);
        println!(
            "下载完成：{:?} ({} 字节)",
            downloaded[0].saved, downloaded[0].bytes
        );
        assert!(downloaded[0].saved.exists());

        let (tx3, rx3) = mpsc::channel();
        start_zip(ws.mods_dir(), ws.zip_path(), tx3, cancel.clone());
        let zip_path = wait_zip(&rx3);
        assert!(zip_path.exists());
        let file = std::fs::File::open(&zip_path).unwrap();
        let archive = zip::ZipArchive::new(file).unwrap();
        assert!(!archive.is_empty(), "ZIP 内没有条目");
        println!("ZIP 完成：{} 个条目", archive.len());

        let out = base.join("export-out");
        let _ = std::fs::remove_dir_all(&out);
        let (copied, renamed, skipped) =
            copy_all(&ws.mods_dir(), &out, ConflictPolicy::Rename).unwrap();
        assert_eq!(copied, 1);
        assert_eq!((renamed, skipped), (0, 0));
        assert!(out.join(downloaded[0].saved.file_name().unwrap()).exists());
        println!("目录导出完成：{copied} 个文件");

        match std::env::var("MCJE_TEST_KEEP") {
            Ok(dir) => {
                // 保留产物便于人工核对（仅供联调测试使用）
                let keep = PathBuf::from(dir);
                let _ = fs::remove_dir_all(&keep);
                fs::create_dir_all(&keep).unwrap();
                fs::copy(&zip_path, keep.join("result.zip")).unwrap();
                let exported = out.join(downloaded[0].saved.file_name().unwrap());
                fs::copy(
                    &exported,
                    keep.join(downloaded[0].saved.file_name().unwrap()),
                )
                .unwrap();
                println!("产物已保留：{}", keep.display());
                ws.cleanup();
                let _ = fs::remove_dir_all(&base);
            }
            Err(_) => {
                ws.cleanup();
                let _ = fs::remove_dir_all(&base);
            }
        }
    }

    fn wait_detect(rx: &std::sync::mpsc::Receiver<Msg>) -> Vec<Detection> {
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(120)) {
                Ok(Msg::DetectDone { results }) => return results,
                Ok(_) => continue,
                Err(e) => panic!("等待检测结果超时：{e}"),
            }
        }
    }

    fn wait_download(
        rx: &std::sync::mpsc::Receiver<Msg>,
    ) -> (Vec<Downloaded>, Vec<(String, String)>, bool) {
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(300)) {
                Ok(Msg::DownloadDone {
                    downloaded,
                    failures,
                    transient,
                }) => return (downloaded, failures, transient),
                Ok(_) => continue,
                Err(e) => panic!("等待下载结果超时：{e}"),
            }
        }
    }

    fn wait_zip(rx: &std::sync::mpsc::Receiver<Msg>) -> PathBuf {
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(120)) {
                Ok(Msg::ZipDone(path)) => return path,
                Ok(Msg::ZipError(e)) => panic!("压缩失败：{e}"),
                Ok(_) => continue,
                Err(e) => panic!("等待压缩结果超时：{e}"),
            }
        }
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_file_name("a/b.jar"), "b.jar");
        assert_eq!(safe_file_name("bad:name?.jar"), "bad_name_.jar");
        assert_eq!(safe_file_name(""), "mod.jar");
    }

    #[test]
    fn copy_policies() {
        let base = std::env::temp_dir().join("mcje-export-test");
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a.jar"), b"new").unwrap();
        fs::write(dst.join("a.jar"), b"old").unwrap();

        let (c, r, s) = copy_all(&src, &dst, ConflictPolicy::Rename).unwrap();
        assert_eq!((c, r, s), (1, 1, 0));
        assert!(dst.join("a (1).jar").exists());

        let (c, r, s) = copy_all(&src, &dst, ConflictPolicy::Skip).unwrap();
        assert_eq!((c, r, s), (0, 0, 1));
        assert_eq!(fs::read(dst.join("a.jar")).unwrap(), b"old");

        copy_all(&src, &dst, ConflictPolicy::Overwrite).unwrap();
        assert_eq!(fs::read(dst.join("a.jar")).unwrap(), b"new");
        let _ = fs::remove_dir_all(&base);
    }
}
