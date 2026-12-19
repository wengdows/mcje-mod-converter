//! 应用主体：单窗口内 8 个视图的状态机。
use crate::catalog;
use crate::jar_meta;
use crate::jobs::{self, Msg};
use crate::model::{ConflictPolicy, Detection, DownloadPlan, Downloaded, Loader, ModEntry, Target};
use crate::tempdir::{self, TempWorkspace};
use crate::ui;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Detecting,
    Error,
    Result,
    Converting,
    Done,
    Zipping,
    ZipDone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrSource {
    Detect,
    Download,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FetchState {
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportKind {
    Mods,
    Zip,
}

enum CatalogMsg {
    Versions(Result<Vec<String>, String>),
    Loaders(u64, String, Result<Vec<Loader>, String>),
}

pub struct App {
    screen: Screen,

    mods: Vec<ModEntry>,
    notice: Option<(String, bool)>,

    versions: Vec<String>,
    versions_state: FetchState,
    versions_error: String,
    selected_version: Option<String>,
    loaders: Vec<Loader>,
    loaders_state: FetchState,
    loaders_error: String,
    selected_loader: Option<Loader>,
    loader_cache: HashMap<String, Vec<Loader>>,
    loader_request_serial: u64,
    target: Option<Target>,

    catalog_tx: Sender<CatalogMsg>,
    catalog_rx: Receiver<CatalogMsg>,

    done: usize,
    total: usize,
    current_item: String,
    bytes_done: u64,
    bytes_total: u64,

    results: Vec<Detection>,
    downloads: Vec<Downloaded>,

    temp: Option<TempWorkspace>,
    error_source: ErrSource,
    error_message: String,
    zip_percent: f32,
    zip_path: Option<PathBuf>,
    export_notice: Option<(String, bool)>,
    exporting: bool,
    export_kind: ExportKind,
    conflict: ConflictPolicy,

    rx: Option<Receiver<Msg>>,
    cancel: Option<Arc<AtomicBool>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::fonts::install(&cc.egui_ctx);
        install_style(&cc.egui_ctx);
        let (catalog_tx, catalog_rx) = mpsc::channel();

        let removed = tempdir::cleanup_stale(&tempdir::program_dir());

        let mut app = Self {
            screen: Screen::Home,
            mods: Vec::new(),
            notice: if removed > 0 {
                Some((format!("启动清理：已删除 {removed} 个历史临时目录"), false))
            } else {
                None
            },
            versions: Vec::new(),
            versions_state: FetchState::Loading,
            versions_error: String::new(),
            selected_version: None,
            loaders: Vec::new(),
            loaders_state: FetchState::Ready,
            loaders_error: String::new(),
            selected_loader: None,
            loader_cache: HashMap::new(),
            loader_request_serial: 0,
            target: None,
            catalog_tx,
            catalog_rx,
            done: 0,
            total: 0,
            current_item: String::new(),
            bytes_done: 0,
            bytes_total: 0,
            results: Vec::new(),
            downloads: Vec::new(),
            temp: None,
            error_source: ErrSource::Detect,
            error_message: String::new(),
            zip_percent: 0.0,
            zip_path: None,
            export_notice: None,
            exporting: false,
            export_kind: ExportKind::Mods,
            conflict: ConflictPolicy::Rename,
            rx: None,
            cancel: None,
        };
        app.refresh_versions();
        app
    }

    // ---------------- 消息轮询 ----------------

    fn poll(&mut self) {
        let mut catalog_msgs = Vec::new();
        while let Ok(m) = self.catalog_rx.try_recv() {
            catalog_msgs.push(m);
        }
        for m in catalog_msgs {
            match m {
                CatalogMsg::Versions(Ok(list)) => {
                    self.versions_state = FetchState::Ready;
                    let keep = self.selected_version.clone();
                    let keep_valid = keep
                        .as_ref()
                        .map(|v| list.iter().any(|x| x == v))
                        .unwrap_or(false);
                    self.versions = list;
                    if !keep_valid {
                        let first = self.versions.first().cloned();
                        if let Some(v) = first {
                            self.selected_version = Some(v.clone());
                            self.refresh_loaders(v);
                        }
                    }
                }
                CatalogMsg::Versions(Err(e)) => {
                    self.versions_state = FetchState::Failed;
                    self.versions_error = e;
                    self.notice =
                        Some(("无法获取 MC 版本列表，请检查网络后重试".to_string(), true));
                }
                CatalogMsg::Loaders(serial, mc, result) => {
                    if !is_current_loader_response(
                        serial,
                        self.loader_request_serial,
                        &mc,
                        self.selected_version.as_deref(),
                    ) {
                        continue;
                    }
                    match result {
                        Ok(list) => {
                            self.loader_cache.insert(mc, list.clone());
                            self.loaders_state = FetchState::Ready;
                            self.loaders = list;
                            let still_ok = self
                                .selected_loader
                                .map(|l| self.loaders.contains(&l))
                                .unwrap_or(false);
                            if !still_ok {
                                self.selected_loader = self
                                    .loaders
                                    .iter()
                                    .copied()
                                    .find(|l| *l == Loader::Fabric)
                                    .or_else(|| self.loaders.first().copied());
                            }
                        }
                        Err(e) => {
                            self.loaders_state = FetchState::Failed;
                            self.loaders_error = e;
                            self.loaders.clear();
                            self.selected_loader = None;
                        }
                    }
                }
            }
        }

        let mut msgs = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
        }
        for m in msgs {
            self.handle_msg(m);
        }
    }

    fn handle_msg(&mut self, msg: Msg) {
        match msg {
            Msg::DetectProgress { done, total, item } => {
                self.done = done;
                self.total = total;
                self.current_item = item;
            }
            Msg::DetectDone { results } => {
                if results.is_empty() {
                    self.screen = Screen::Home;
                    self.notice = Some(("检测未产生结果，请重试".to_string(), true));
                    return;
                }
                let ok = results.iter().filter(|d| d.is_ok()).count();
                let transient_all = results.iter().all(|d| d.transient);
                self.results = results;
                self.done = self.results.len();
                self.total = self.results.len();
                if ok == 0 && transient_all {
                    self.error_source = ErrSource::Detect;
                    self.error_message = format!(
                        "检测阶段出现网络异常（如断网 / 超时 / 429 限流），未能完成任何模组的查询。\n共 {} 个 MOD 受影响。",
                        self.results.len()
                    );
                    self.screen = Screen::Error;
                } else {
                    self.screen = Screen::Result;
                }
            }
            Msg::DownloadProgress {
                done,
                total,
                bytes_done,
                bytes_total,
                item,
            } => {
                self.done = done;
                self.total = total;
                self.bytes_done = bytes_done;
                self.bytes_total = bytes_total;
                self.current_item = item;
            }
            Msg::DownloadDone {
                downloaded,
                failures,
                transient,
            } => {
                for d in downloaded {
                    let exists = self
                        .downloads
                        .iter()
                        .any(|x| x.saved.file_name() == d.saved.file_name());
                    if !exists {
                        self.downloads.push(d);
                    }
                }
                if failures.is_empty() {
                    self.done = self.downloads.len();
                    self.total = self.downloads.len();
                    self.export_notice = None;
                    self.screen = Screen::Done;
                } else {
                    let detail = failures
                        .iter()
                        .take(3)
                        .map(|(name, reason)| format!("· {name}：{reason}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let more = if failures.len() > 3 {
                        format!("\n…共 {} 个文件失败", failures.len())
                    } else {
                        String::new()
                    };
                    self.error_source = ErrSource::Download;
                    self.error_message = format!(
                        "{}转换/下载阶段有 {} 个文件未能完成：\n{detail}{more}",
                        if transient {
                            "网络异常："
                        } else {
                            "下载失败："
                        },
                        failures.len()
                    );
                    self.screen = Screen::Error;
                }
            }
            Msg::ZipProgress(pct) => {
                self.zip_percent = pct;
            }
            Msg::ZipDone(path) => {
                self.zip_percent = 100.0;
                self.zip_path = Some(path);
                self.export_notice = None;
                self.screen = Screen::ZipDone;
            }
            Msg::ZipError(e) => {
                self.export_notice = Some((format!("压缩失败：{e}"), true));
                self.screen = Screen::Done;
            }
            Msg::ExportDone {
                copied,
                renamed,
                skipped,
                target,
            } => {
                self.exporting = false;
                let msg = match self.export_kind {
                    ExportKind::Mods => {
                        let mut s = format!("已导出 {copied} 个MOD 到 {target}");
                        if renamed > 0 {
                            s.push_str(&format!("（{renamed} 个同名文件已自动重命名）"));
                        }
                        if skipped > 0 {
                            s.push_str(&format!("（跳过 {skipped} 个同名文件）"));
                        }
                        s
                    }
                    ExportKind::Zip => format!("ZIP 已保存到 {target}"),
                };
                self.export_notice = Some((msg, false));
            }
            Msg::ExportError(e) => {
                self.exporting = false;
                self.export_notice = Some((e, true));
            }
        }
    }

    // ---------------- 数据获取 ----------------

    fn refresh_versions(&mut self) {
        self.versions_state = FetchState::Loading;
        let tx = self.catalog_tx.clone();
        std::thread::spawn(move || {
            let result = match crate::providers::http_client() {
                Ok(client) => catalog::fetch_versions(&client)
                    .map(|v| v.into_iter().map(|x| x.id).collect::<Vec<String>>()),
                Err(e) => Err(format!("初始化网络客户端失败：{e}")),
            };
            let _ = tx.send(CatalogMsg::Versions(result));
        });
    }

    fn refresh_loaders(&mut self, mc: String) {
        self.loader_request_serial = self.loader_request_serial.wrapping_add(1);
        let serial = self.loader_request_serial;
        if self.selected_version.as_deref() != Some(mc.as_str()) {
            self.selected_version = Some(mc.clone());
        }
        self.loaders.clear();
        self.loaders_error.clear();
        self.selected_loader = None;
        if let Some(cached) = self.loader_cache.get(&mc) {
            self.loaders = cached.clone();
            self.loaders_state = FetchState::Ready;
            self.selected_loader = self
                .loaders
                .iter()
                .copied()
                .find(|l| *l == Loader::Fabric)
                .or_else(|| self.loaders.first().copied());
            return;
        }
        self.loaders_state = FetchState::Loading;
        let tx = self.catalog_tx.clone();
        std::thread::spawn(move || {
            let result = match crate::providers::http_client() {
                Ok(client) => catalog::fetch_loaders(&client, &mc),
                Err(e) => Err(format!("初始化网络客户端失败：{e}")),
            };
            let _ = tx.send(CatalogMsg::Loaders(serial, mc, result));
        });
    }

    // ---------------- 导入 ----------------

    fn browse_files(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("选择要转版本的 MOD（可多选）")
            .add_filter("Minecraft 模组", &["jar"])
            .pick_files();
        if let Some(paths) = picked {
            self.add_paths(paths);
        }
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0usize;
        let mut ignored = 0usize;
        let mut duplicated = 0usize;
        for path in paths {
            let is_jar = path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("jar"))
                .unwrap_or(false);
            if !is_jar {
                ignored += 1;
                continue;
            }
            if self.mods.iter().any(|m| m.path == path) {
                duplicated += 1;
                continue;
            }
            let parsed = jar_meta::inspect(&path);
            let file_name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "mod.jar".into());
            let display = parsed
                .meta
                .as_ref()
                .map(|m| m.name.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| file_name.clone());
            self.mods.push(ModEntry {
                path,
                file_name,
                display,
                sha512: parsed.sha512,
                meta: parsed.meta,
                parse_error: parsed.error,
            });
            added += 1;
        }
        if ignored > 0 {
            self.notice = Some((
                format!("已添加 {added} 个 MOD，忽略 {ignored} 个非 .jar 文件"),
                true,
            ));
        } else if added > 0 {
            self.notice = None;
        } else if duplicated > 0 {
            self.notice = Some(("这些文件已在列表中".to_string(), false));
        }
    }

    // ---------------- 任务控制 ----------------

    fn new_channel(&mut self) -> Sender<Msg> {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        tx
    }

    fn stop_worker(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::SeqCst);
        }
        self.cancel = None;
        self.rx = None;
    }

    fn can_start(&self) -> bool {
        !self.mods.is_empty() && self.selected_version.is_some() && self.selected_loader.is_some()
    }

    fn block_reason(&self) -> String {
        if self.mods.is_empty() {
            "请先导入至少一个 .jar 模组".to_string()
        } else if self.selected_version.is_none() {
            if self.versions_state == FetchState::Loading {
                "正在获取 MC 版本列表…".to_string()
            } else {
                "请选择目标 MC 版本".to_string()
            }
        } else if self.selected_loader.is_none() {
            match self.loaders_state {
                FetchState::Loading => "正在检测该版本可用加载器…".to_string(),
                FetchState::Failed => format!("加载器列表获取失败：{}", self.loaders_error),
                FetchState::Ready => "请选择目标加载器".to_string(),
            }
        } else {
            String::new()
        }
    }

    fn start_detection(&mut self) {
        let (Some(mc), Some(loader)) = (self.selected_version.clone(), self.selected_loader) else {
            return;
        };
        let target = Target { mc, loader };
        self.target = Some(target.clone());
        self.results.clear();
        self.downloads.clear();
        self.export_notice = None;
        self.zip_path = None;
        self.zip_percent = 0.0;
        self.done = 0;
        self.total = self.mods.len();
        self.current_item.clear();
        self.bytes_done = 0;
        self.bytes_total = 0;
        self.stop_worker();
        let tx = self.new_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        jobs::start_detection(
            self.mods.clone(),
            target,
            tx,
            cancel,
            tempdir::program_dir(),
        );
        self.screen = Screen::Detecting;
    }

    fn cancel_detection(&mut self) {
        self.stop_worker();
        self.screen = Screen::Home;
        self.done = 0;
        self.current_item.clear();
    }

    fn plans_to_download(&self) -> Vec<DownloadPlan> {
        let done_names: Vec<String> = self
            .downloads
            .iter()
            .filter_map(|d| d.saved.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        self.results
            .iter()
            .filter_map(|d| d.plan.clone())
            .filter(|p| !done_names.iter().any(|n| n == &p.file_name))
            .collect()
    }

    fn begin_download(&mut self, plans: Vec<DownloadPlan>) {
        if plans.is_empty() {
            self.screen = Screen::Done;
            return;
        }
        if self.temp.is_none() {
            match TempWorkspace::create(&tempdir::program_dir()) {
                Ok(t) => self.temp = Some(t),
                Err(e) => {
                    self.error_source = ErrSource::Download;
                    self.error_message = format!("无法创建隐藏临时目录：{e}");
                    self.screen = Screen::Error;
                    return;
                }
            }
        }
        let Some(dir) = self.temp.as_ref().map(|t| t.mods_dir()) else {
            return;
        };
        self.done = 0;
        self.total = plans.len();
        self.current_item.clear();
        self.bytes_done = 0;
        self.bytes_total = plans.iter().map(|p| p.size).sum();
        self.stop_worker();
        let tx = self.new_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        jobs::start_download(plans, dir, tx, cancel, true);
        self.screen = Screen::Converting;
    }

    fn cancel_download(&mut self) {
        self.stop_worker();
        self.screen = Screen::Result;
    }

    fn go_home(&mut self) {
        self.stop_worker();
        if let Some(t) = self.temp.take() {
            t.cleanup();
        }
        self.results.clear();
        self.downloads.clear();
        self.zip_path = None;
        self.zip_percent = 0.0;
        self.export_notice = None;
        self.exporting = false;
        self.done = 0;
        self.total = 0;
        self.current_item.clear();
        self.screen = Screen::Home;
    }

    fn export_mods(&mut self) {
        if self.exporting {
            return;
        }
        let Some(src) = self.temp.as_ref().map(|t| t.mods_dir()) else {
            self.export_notice = Some(("临时目录不存在，请重新转换".to_string(), true));
            return;
        };
        let Some(dir) = rfd::FileDialog::new()
            .set_title("选择导出目录")
            .pick_folder()
        else {
            return;
        };
        self.export_kind = ExportKind::Mods;
        self.exporting = true;
        self.export_notice = Some(("正在导出…".to_string(), false));
        let tx = self.new_channel();
        jobs::start_export(src, dir, self.conflict, tx);
    }

    fn start_zip(&mut self) {
        let Some((mods_dir, zip_path)) = self.temp.as_ref().map(|t| (t.mods_dir(), t.zip_path()))
        else {
            self.export_notice = Some(("临时目录不存在，请重新转换".to_string(), true));
            self.screen = Screen::Done;
            return;
        };
        self.stop_worker();
        self.zip_percent = 0.0;
        self.zip_path = None;
        self.export_notice = None;
        let tx = self.new_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        jobs::start_zip(mods_dir, zip_path, tx, cancel);
        self.screen = Screen::Zipping;
    }

    fn cancel_zip(&mut self) {
        self.stop_worker();
        if let Some(t) = &self.temp {
            let zip = t.zip_path();
            let _ = std::fs::remove_file(&zip);
        }
        self.zip_path = None;
        self.zip_percent = 0.0;
        self.screen = Screen::Done;
    }

    fn save_zip(&mut self) {
        if self.exporting {
            return;
        }
        let Some(zip) = self.zip_path.clone() else {
            self.export_notice = Some(("ZIP 文件不存在，请重新压缩".to_string(), true));
            return;
        };
        let name = format!(
            "MCJE-{}.zip",
            self.target
                .as_ref()
                .map(|t| t.label().replace(' ', "-"))
                .unwrap_or_else(|| "mods".into())
        );
        let Some(dest) = rfd::FileDialog::new()
            .set_title("保存 ZIP")
            .set_file_name(&name)
            .add_filter("ZIP 压缩包", &["zip"])
            .save_file()
        else {
            return;
        };
        self.export_kind = ExportKind::Zip;
        self.exporting = true;
        self.export_notice = Some(("正在保存 ZIP…".to_string(), false));
        let tx = self.new_channel();
        jobs::start_export_zip(zip, dest, tx);
    }

    // ---------------- 键盘 / 拖放 ----------------

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() && self.screen == Screen::Home {
            self.add_paths(dropped);
        }

        let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        let esc = pressed(egui::Key::Escape);
        match self.screen {
            Screen::Detecting => {
                if pressed(egui::Key::Z) || esc {
                    self.cancel_detection();
                }
            }
            Screen::Converting => {
                if pressed(egui::Key::C) || esc {
                    self.cancel_download();
                }
            }
            Screen::Zipping => {
                if pressed(egui::Key::I) || esc {
                    self.cancel_zip();
                }
            }
            Screen::Error => {
                if pressed(egui::Key::D) {
                    match self.error_source {
                        ErrSource::Detect => self.go_home(),
                        ErrSource::Download => {
                            self.screen = Screen::Result;
                        }
                    }
                } else if pressed(egui::Key::E) {
                    self.retry();
                }
            }
            Screen::Result => {
                if pressed(egui::Key::B) {
                    self.go_home();
                } else if pressed(egui::Key::A) {
                    let plans = self.plans_to_download();
                    self.begin_download(plans);
                }
            }
            Screen::Done => {
                if pressed(egui::Key::H) {
                    self.go_home();
                } else if pressed(egui::Key::F) {
                    self.export_mods();
                } else if pressed(egui::Key::G) {
                    self.start_zip();
                }
            }
            Screen::ZipDone => {
                if pressed(egui::Key::K) {
                    self.screen = Screen::Done;
                } else if pressed(egui::Key::J) {
                    self.save_zip();
                }
            }
            Screen::Home => {}
        }
    }

    fn retry(&mut self) {
        match self.error_source {
            ErrSource::Detect => self.start_detection(),
            ErrSource::Download => {
                let plans = self.plans_to_download();
                self.begin_download(plans);
            }
        }
    }

    // ---------------- 视图 ----------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::hover());
            draw_logo(ui.painter(), rect);
            ui.add_space(8.0);
            ui.label(
                RichText::new("MCJE模组转版本")
                    .size(17.0)
                    .strong()
                    .color(ui::TEXT),
            );
            let stage = match self.screen {
                Screen::Home => "① 主窗口",
                Screen::Detecting => "② 检测中",
                Screen::Error => "2.5 错误提示",
                Screen::Result => "③ 检测结果",
                Screen::Converting => "④ 转换中",
                Screen::Done => "⑤ 转换完成",
                Screen::Zipping => "⑥ ZIP 压缩中",
                Screen::ZipDone => "⑦ ZIP 完成",
            };
            ui.add_space(10.0);
            ui::badge(ui, stage, ui::ACCENT);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Windows 版 · v1.0")
                        .size(11.5)
                        .color(ui::MUTED),
                );
            });
        });
        ui.add_space(6.0);
        ui::divider(ui);
    }

    fn screen_home(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui::title(ui, "导入 MOD");
            ui.add_space(6.0);
            ui::subtitle(ui, "拖入 .jar 或单击浏览，然后选择目标版本");
        });
        ui.add_space(10.0);

        if let Some((msg, is_err)) = self.notice.clone() {
            banner(ui, &msg, is_err);
            ui.add_space(8.0);
        }

        self.drop_zone(ui);
        ui.add_space(12.0);
        self.target_row(ui);
        ui.add_space(12.0);
        self.mod_list(ui);
        ui.add_space(14.0);

        ui.horizontal(|ui| {
            let ready = self.can_start();
            ui.add_enabled_ui(ready, |ui| {
                if ui::primary_button(ui, "开始检测", 170.0).clicked() {
                    self.start_detection();
                }
            });
            ui.add_space(6.0);
            ui::key_hint(ui, "①");
            ui.add_space(10.0);
            if !ready {
                let reason = self.block_reason();
                if !reason.is_empty() {
                    ui.label(RichText::new(reason).size(12.0).color(ui::MUTED));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.versions_state == FetchState::Failed
                    && ui::secondary_button(ui, "重试获取版本", 120.0).clicked()
                {
                    self.refresh_versions();
                }
            });
        });
        ui.add_space(6.0);
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 104.0), egui::Sense::click());
        let hovered = resp.hovered();
        let fill = if hovered {
            Color32::from_rgb(38, 46, 61)
        } else {
            ui::CARD
        };
        ui.painter()
            .rect_filled(rect, egui::Rounding::same(12.0), fill);
        ui::dashed_rect(
            ui.painter(),
            rect.shrink(1.0),
            Stroke::new(
                1.5,
                if hovered {
                    ui::ACCENT
                } else {
                    Color32::from_rgb(76, 88, 110)
                },
            ),
        );
        ui.painter().text(
            rect.center() - Vec2::new(0.0, 11.0),
            egui::Align2::CENTER_CENTER,
            "拖需转版本的MOD到此处或单击浏览",
            egui::FontId::proportional(16.0),
            ui::TEXT,
        );
        ui.painter().text(
            rect.center() + Vec2::new(0.0, 15.0),
            egui::Align2::CENTER_CENTER,
            "支持 .jar（可多选），也可将文件拖到窗口任意位置",
            egui::FontId::proportional(12.0),
            ui::MUTED,
        );
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.browse_files();
        }
    }

    fn target_row(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "目标MC版本");
                ui.add_space(8.0);
                let ids: Vec<String> = self.versions.clone();
                let current = self.selected_version.clone();
                let mut picked: Option<String> = None;
                let selected_text = current.clone().unwrap_or_else(|| {
                    if self.versions_state == FetchState::Loading {
                        "加载中…".to_string()
                    } else {
                        "请选择".to_string()
                    }
                });
                egui::ComboBox::from_id_salt("mc_version")
                    .selected_text(selected_text)
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        if ids.is_empty() {
                            ui.label(RichText::new("暂无可选版本").color(ui::MUTED));
                        }
                        for id in &ids {
                            if ui
                                .selectable_label(current.as_deref() == Some(id.as_str()), id)
                                .clicked()
                            {
                                picked = Some(id.clone());
                            }
                        }
                    });
                if let Some(id) = picked {
                    if self.selected_version.as_deref() != Some(id.as_str()) {
                        self.refresh_loaders(id);
                    }
                }

                ui.add_space(24.0);
                ui::section(ui, "目标加载器");
                ui.add_space(8.0);
                let loaders = self.loaders.clone();
                let current_loader = self.selected_loader;
                let mut picked_loader: Option<Loader> = None;
                let loader_text = if self.selected_version.is_none() {
                    "请先选择版本".to_string()
                } else {
                    match self.loaders_state {
                        FetchState::Loading => "检测中…".to_string(),
                        FetchState::Failed => "获取失败".to_string(),
                        FetchState::Ready => current_loader
                            .map(|l| l.label().to_string())
                            .unwrap_or_else(|| "请选择".to_string()),
                    }
                };
                ui.add_enabled_ui(!loaders.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt("target_loader")
                        .selected_text(loader_text)
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for l in &loaders {
                                if ui
                                    .selectable_label(current_loader == Some(*l), l.label())
                                    .clicked()
                                {
                                    picked_loader = Some(*l);
                                }
                            }
                        });
                });
                if let Some(l) = picked_loader {
                    self.selected_loader = Some(l);
                }
                ui.add_space(10.0);
                if self.loaders_state == FetchState::Failed && !self.loaders_error.is_empty() {
                    ui.label(
                        RichText::new(format!("加载器列表获取失败：{}", self.loaders_error))
                            .size(11.5)
                            .color(ui::WARN),
                    );
                }
            });
            ui.add_space(6.0);
            let hint = if self.loaders_state == FetchState::Ready {
                format!(
                    "当前版本 {} 可用加载器：{}",
                    self.selected_version.clone().unwrap_or_default(),
                    self.loaders
                        .iter()
                        .map(|l| l.label())
                        .collect::<Vec<_>>()
                        .join(" / ")
                )
            } else if self.loaders_state == FetchState::Loading {
                format!(
                    "正在检测 {} 可用加载器…",
                    self.selected_version.clone().unwrap_or_default()
                )
            } else {
                "加载器列表会随 MC 版本自动从更新源获取".to_string()
            };
            ui::subtitle(ui, &hint);
        });
    }

    fn mod_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui::section(ui, &format!("已添加的MOD ({})", self.mods.len()));
            if !self.mods.is_empty() {
                ui.add_space(6.0);
                ui::subtitle(ui, "点击 × 可移除导错的模组");
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("mod_list")
            .max_height(220.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.mods.is_empty() {
                    ui::subtitle(ui, "还没有添加任何 MOD");
                }
                let mut remove: Option<usize> = None;
                for (i, m) in self.mods.iter().enumerate() {
                    egui::Frame::none()
                        .fill(ui::CARD)
                        .rounding(egui::Rounding::same(9.0))
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui::badge(ui, &m.subtitle(), ui::ACCENT);
                                ui.add_space(4.0);
                                ui.label(RichText::new(&m.display).size(14.0).color(ui::TEXT));
                                ui.add_space(4.0);
                                ui.label(RichText::new(&m.file_name).size(11.5).color(ui::MUTED));
                                if m.meta.is_none() {
                                    ui::badge(ui, "无法解析", ui::WARN);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let resp = ui.add(
                                            egui::Button::new(
                                                RichText::new("×").size(16.0).color(ui::MUTED),
                                            )
                                            .frame(false),
                                        );
                                        if resp.on_hover_text("移除该模组").clicked() {
                                            remove = Some(i);
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(5.0);
                }
                if let Some(i) = remove {
                    self.mods.remove(i);
                }
            });
        ui.add_space(4.0);
    }

    fn screen_detecting(&mut self, ui: &mut egui::Ui) {
        ui.add_space(56.0);
        ui.vertical_centered(|ui| {
            ui::spinner(ui, 44.0);
            ui.add_space(16.0);
            ui::title(ui, "正在检测...");
            ui::subtitle(ui, "多线程比对更新源中适配目标版本的模组");
            ui.add_space(22.0);
            let frac = if self.total == 0 {
                0.0
            } else {
                self.done as f32 / self.total as f32
            };
            ui::progress_bar(
                ui,
                frac,
                &format!("已完成 {}/{} 个MOD", self.done, self.total),
            );
            ui.add_space(10.0);
            if !self.current_item.is_empty() {
                ui::subtitle(ui, &format!("最近完成：{}", self.current_item));
            }
            ui.add_space(26.0);
            ui.horizontal(|ui| {
                let total_width = 210.0;
                ui.add_space((ui.available_width() - total_width).max(0.0) / 2.0);
                if ui::secondary_button(ui, "取消 (Z)", 130.0).clicked() {
                    self.cancel_detection();
                }
            });
        });
    }

    fn screen_converting(&mut self, ui: &mut egui::Ui) {
        ui.add_space(46.0);
        ui.vertical_centered(|ui| {
            ui::spinner(ui, 44.0);
            ui.add_space(16.0);
            ui::title(ui, "正在转换中");
            ui::subtitle(ui, "从更新源下载适配目标版本的 MOD 到隐藏临时目录");
            ui.add_space(18.0);
            let frac = if self.total == 0 {
                0.0
            } else {
                self.done as f32 / self.total as f32
            };
            ui::progress_bar(
                ui,
                frac,
                &format!("已完成 {}/{} 个mod", self.done, self.total),
            );
            ui.add_space(8.0);
            if self.bytes_total > 0 {
                let byte_frac = (self.bytes_done as f64 / self.bytes_total as f64) as f32;
                ui::progress_bar(
                    ui,
                    byte_frac,
                    &format!(
                        "下载 {:.1} MB / {:.1} MB",
                        self.bytes_done as f64 / 1_048_576.0,
                        self.bytes_total as f64 / 1_048_576.0
                    ),
                );
                ui.add_space(8.0);
            }
            if !self.current_item.is_empty() {
                ui::subtitle(ui, &format!("正在处理：{}", self.current_item));
            }
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 130.0).max(0.0) / 2.0);
                if ui::secondary_button(ui, "取消 (C)", 130.0).clicked() {
                    self.cancel_download();
                }
            });
        });
    }

    fn screen_error(&mut self, ui: &mut egui::Ui) {
        ui.add_space(46.0);
        ui.vertical_centered(|ui| {
            ui::big_icon(ui, "⚠", ui::WARN);
            ui.add_space(6.0);
            ui::title(ui, "错误！网络问题/网络异常");
            ui.add_space(6.0);
            ui::badge(
                ui,
                match self.error_source {
                    ErrSource::Detect => "来源：检测阶段",
                    ErrSource::Download => "来源：转换/下载阶段",
                },
                ui::ACCENT,
            );
            ui.add_space(14.0);
            ui.label(
                RichText::new(&self.error_message)
                    .size(13.5)
                    .color(ui::MUTED),
            );
            ui.add_space(26.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 300.0).max(0.0) / 2.0);
                if ui::secondary_button(ui, "返回 (D)", 140.0).clicked() {
                    match self.error_source {
                        ErrSource::Detect => self.go_home(),
                        ErrSource::Download => self.screen = Screen::Result,
                    }
                }
                ui.add_space(10.0);
                if ui::primary_button(ui, "重试 (E)", 140.0).clicked() {
                    self.retry();
                }
            });
        });
    }

    fn screen_result(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        let ok_list: Vec<Detection> = self.results.iter().filter(|d| d.is_ok()).cloned().collect();
        let fail_list: Vec<Detection> = self
            .results
            .iter()
            .filter(|d| !d.is_ok())
            .cloned()
            .collect();
        let target_label = self
            .target
            .as_ref()
            .map(|t| t.label())
            .unwrap_or_else(|| "-".to_string());

        ui.horizontal(|ui| {
            ui::title(ui, "已完成检测");
            ui.add_space(6.0);
            ui::badge(ui, &format!("目标 {target_label}"), ui::ACCENT);
        });
        ui.add_space(6.0);
        ui::subtitle(
            ui,
            &format!(
                "通过 {} 个 · 失败 {} 个，共 {} 个模组",
                ok_list.len(),
                fail_list.len(),
                self.results.len()
            ),
        );
        ui.add_space(12.0);

        ui::card(ui, |ui| {
            ui::section(ui, &format!("以下MOD可转版本 ({}个)", ok_list.len()));
            ui.add_space(6.0);
            if ok_list.is_empty() {
                ui::subtitle(ui, "没有可自动转版本的模组");
            }
            egui::ScrollArea::vertical()
                .id_salt("ok_list")
                .max_height(180.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for d in &ok_list {
                        let plan = d.plan.as_ref();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("✔").color(ui::OK).size(14.0));
                            ui.label(
                                RichText::new(format!("{} {}", d.source_loader, d.display))
                                    .size(13.5)
                                    .color(ui::TEXT),
                            );
                            if let Some(p) = plan {
                                ui::badge(
                                    ui,
                                    &format!("→ {} · {}", p.version_number, p.provider),
                                    ui::OK,
                                );
                                ui.label(RichText::new(&p.project).size(11.0).color(ui::MUTED));
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(&d.file_name).size(11.0).color(ui::MUTED),
                                    );
                                },
                            );
                        });
                    }
                });
        });
        ui.add_space(10.0);

        if !fail_list.is_empty() {
            ui::card(ui, |ui| {
                ui::section(
                    ui,
                    &format!("以下MOD无法使用/无法转版本 ({}个)", fail_list.len()),
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt("fail_list")
                    .max_height(190.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for d in &fail_list {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("✘").color(ui::ERR).size(14.0));
                                ui.label(RichText::new(&d.file_name).size(13.0).color(ui::TEXT));
                            });
                            ui.label(
                                RichText::new(d.fail_reason.clone().unwrap_or_default())
                                    .size(12.0)
                                    .color(ui::MUTED),
                            );
                            ui.add_space(6.0);
                        }
                    });
            });
            ui.add_space(10.0);
        }

        ui.horizontal(|ui| {
            let has_plan = !self
                .results
                .iter()
                .filter(|d| d.is_ok())
                .collect::<Vec<_>>()
                .is_empty();
            ui.add_enabled_ui(has_plan, |ui| {
                if ui::primary_button(ui, "开始转版本 (A)", 170.0).clicked() {
                    let plans = self.plans_to_download();
                    self.begin_download(plans);
                }
            });
            ui.add_space(10.0);
            if ui::secondary_button(ui, "返回 (B)", 120.0).clicked() {
                self.go_home();
            }
        });
        ui.add_space(8.0);
    }

    fn screen_done(&mut self, ui: &mut egui::Ui) {
        ui.add_space(14.0);
        let count = self.downloads.len();
        let target_label = self
            .target
            .as_ref()
            .map(|t| t.label())
            .unwrap_or_else(|| "-".to_string());
        ui.vertical_centered(|ui| {
            ui::big_icon(ui, "✔", ui::OK);
            ui.add_space(4.0);
            ui::title(
                ui,
                &format!("成功！已将 {count} 个mod转为 {target_label} 版本"),
            );
            ui.add_space(6.0);
            let bytes: u64 = self.downloads.iter().map(|d| d.bytes).sum();
            ui::subtitle(
                ui,
                &format!(
                    "文件已存入隐藏临时目录（{:.1} MB），导出后才会写入你选择的位置",
                    bytes as f64 / 1_048_576.0
                ),
            );
        });
        ui.add_space(16.0);

        if let Some((msg, is_err)) = self.export_notice.clone() {
            banner(ui, &msg, is_err);
            ui.add_space(8.0);
            if !self.exporting {
                ui.horizontal(|ui| {
                    if ui::primary_button(ui, "返回主界面", 150.0).clicked() {
                        self.go_home();
                    }
                    ui.add_space(10.0);
                    if ui::secondary_button(ui, "返回上一层", 130.0).clicked() {
                        self.screen = Screen::Result;
                    }
                });
                ui.add_space(10.0);
            }
        }

        ui::card(ui, |ui| {
            ui::section(ui, "已下载到临时目录");
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("done_list")
                .max_height(120.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for d in &self.downloads {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("·").color(ui::OK));
                            ui.label(
                                RichText::new(
                                    d.saved
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default(),
                                )
                                .size(12.5)
                                .color(ui::TEXT),
                            );
                            ui.add_space(4.0);
                            ui::badge(ui, &d.plan.version_number, ui::MUTED);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{:.2} MB",
                                            d.bytes as f64 / 1_048_576.0
                                        ))
                                        .size(11.0)
                                        .color(ui::MUTED),
                                    );
                                },
                            );
                        });
                    }
                });
        });
        ui.add_space(10.0);

        ui::card(ui, |ui| {
            ui::section(ui, "导出");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.exporting, |ui| {
                    if ui::primary_button(ui, &format!("导出{count}个MOD (F)"), 190.0).clicked()
                    {
                        self.export_mods();
                    }
                });
                ui.add_space(10.0);
                ui.add_enabled_ui(!self.exporting, |ui| {
                    if ui::secondary_button(ui, "导出为ZIP (G)", 170.0).clicked() {
                        self.start_zip();
                    }
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui::subtitle(ui, "同名文件策略");
                let mut picked = None;
                egui::ComboBox::from_id_salt("conflict")
                    .selected_text(self.conflict.label())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for p in [
                            ConflictPolicy::Rename,
                            ConflictPolicy::Skip,
                            ConflictPolicy::Overwrite,
                        ] {
                            if ui.selectable_label(self.conflict == p, p.label()).clicked() {
                                picked = Some(p);
                            }
                        }
                    });
                if let Some(p) = picked {
                    self.conflict = p;
                }
            });
            if self.exporting {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui::spinner(ui, 16.0);
                    ui::subtitle(ui, "正在写入目标位置…");
                });
            }
        });
        ui.add_space(12.0);
        if ui::secondary_button(ui, "返回 (H)", 120.0).clicked() {
            self.go_home();
        }
        ui.add_space(8.0);
    }

    fn screen_zipping(&mut self, ui: &mut egui::Ui) {
        ui.add_space(52.0);
        ui.vertical_centered(|ui| {
            ui::big_icon(ui, "🗜", ui::ACCENT);
            ui.add_space(10.0);
            ui::title(ui, &format!("正在压缩至ZIP {:.0}%", self.zip_percent));
            ui::subtitle(ui, "完成后即可导出为ZIP");
            ui.add_space(20.0);
            ui::progress_bar(
                ui,
                self.zip_percent / 100.0,
                &format!("{:.0}%", self.zip_percent),
            );
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 130.0).max(0.0) / 2.0);
                if ui::secondary_button(ui, "取消 (I)", 130.0).clicked() {
                    self.cancel_zip();
                }
            });
        });
    }

    fn screen_zip_done(&mut self, ui: &mut egui::Ui) {
        ui.add_space(16.0);
        let count = self.downloads.len();
        ui.vertical_centered(|ui| {
            ui::big_icon(ui, "✔", ui::OK);
            ui.add_space(4.0);
            ui::title(ui, "压缩完成");
            let size = self
                .zip_path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| format!("{:.2} MB", m.len() as f64 / 1_048_576.0))
                .unwrap_or_else(|| "-".to_string());
            ui::subtitle(ui, &format!("ZIP 大小 {size}，内含 {count} 个 MOD"));
        });
        ui.add_space(16.0);

        if let Some((msg, is_err)) = self.export_notice.clone() {
            banner(ui, &msg, is_err);
            ui.add_space(8.0);
            if !self.exporting {
                ui.horizontal(|ui| {
                    if ui::primary_button(ui, "返回主界面", 150.0).clicked() {
                        self.go_home();
                    }
                    ui.add_space(10.0);
                    if ui::secondary_button(ui, "返回上一层", 130.0).clicked() {
                        self.screen = Screen::Done;
                    }
                });
                ui.add_space(10.0);
            }
        }

        ui.horizontal(|ui| {
            ui.add_enabled_ui(!self.exporting, |ui| {
                if ui::primary_button(ui, &format!("导出{count}个MOD.zip (J)"), 210.0).clicked()
                {
                    self.save_zip();
                }
            });
            ui.add_space(10.0);
            if ui::secondary_button(ui, "返回 (K)", 120.0).clicked() {
                self.screen = Screen::Done;
            }
        });
        ui.add_space(8.0);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.handle_input(ctx);

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::none()
                    .fill(ui::BG)
                    .inner_margin(egui::Margin::symmetric(20.0, 10.0)),
            )
            .show(ctx, |ui| self.top_bar(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(ui::BG)
                    .inner_margin(egui::Margin::symmetric(20.0, 4.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let screen = self.screen;
                        match screen {
                            Screen::Home => self.screen_home(ui),
                            Screen::Detecting => self.screen_detecting(ui),
                            Screen::Error => self.screen_error(ui),
                            Screen::Result => self.screen_result(ui),
                            Screen::Converting => self.screen_converting(ui),
                            Screen::Done => self.screen_done(ui),
                            Screen::Zipping => self.screen_zipping(ui),
                            Screen::ZipDone => self.screen_zip_done(ui),
                        }
                        ui.add_space(12.0);
                    });
            });

        let busy = matches!(
            self.screen,
            Screen::Detecting | Screen::Converting | Screen::Zipping
        ) || self.versions_state == FetchState::Loading
            || self.loaders_state == FetchState::Loading
            || self.exporting;
        if busy {
            // 后台任务不产生输入事件，需要主动持续重绘才能及时刷新进度
            ctx.request_repaint_after(Duration::from_millis(70));
        }
    }
}

fn is_current_loader_response(
    serial: u64,
    current_serial: u64,
    mc: &str,
    selected_version: Option<&str>,
) -> bool {
    serial == current_serial && selected_version == Some(mc)
}

fn banner(ui: &mut egui::Ui, text: &str, is_error: bool) {
    let color = if is_error { ui::ERR } else { ui::OK };
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            26,
        ))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(12.0, 9.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.5).color(color));
        });
}

fn install_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = ui::BG;
    style.visuals.window_fill = ui::BG;
    style.visuals.extreme_bg_color = Color32::from_rgb(24, 28, 37);
    style.visuals.faint_bg_color = Color32::from_rgb(27, 31, 40);
    style.visuals.override_text_color = Some(ui::TEXT);
    style.visuals.selection.bg_fill = ui::ACCENT.gamma_multiply(0.55);
    style.visuals.widgets.noninteractive.bg_stroke =
        Stroke::new(1.0, Color32::from_rgb(48, 55, 70));
    style.visuals.widgets.inactive.bg_fill = ui::CARD_SOFT;
    style.visuals.widgets.inactive.weak_bg_fill = ui::CARD_SOFT;
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 56, 72);
    style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 56, 72);
    style.visuals.widgets.active.bg_fill = ui::ACCENT;
    style.visuals.widgets.active.weak_bg_fill = ui::ACCENT;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    ctx.set_style(style);
}

/// 顶部小 logo：循环箭头 + 红色 MOD 点
fn draw_logo(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(
        rect,
        egui::Rounding::same(7.0),
        Color32::from_rgb(34, 40, 52),
    );
    let c = rect.center();
    let r = rect.width() * 0.28;
    for (start, end) in [(0.35_f32, 2.55_f32), (3.49, 5.69)] {
        let mut pts = Vec::new();
        for i in 0..=18 {
            let a = start + (end - start) * (i as f32 / 18.0);
            pts.push(c + Vec2::angled(a) * r);
        }
        painter.add(egui::Shape::line(pts, Stroke::new(1.8, ui::ACCENT)));
    }
    painter.circle_filled(c, rect.width() * 0.13, ui::ERR);
}

#[cfg(test)]
mod loader_request_tests {
    use super::is_current_loader_response;

    #[test]
    fn switching_version_rejects_previous_response() {
        assert!(!is_current_loader_response(1, 2, "26.3", Some("26.4")));
        assert!(!is_current_loader_response(2, 2, "26.3", Some("26.4")));
        assert!(is_current_loader_response(2, 2, "26.4", Some("26.4")));
    }

    #[test]
    fn aba_switch_rejects_earlier_request_for_same_version() {
        assert!(!is_current_loader_response(1, 3, "26.4", Some("26.4")));
        assert!(!is_current_loader_response(2, 3, "26.3", Some("26.4")));
        assert!(is_current_loader_response(3, 3, "26.4", Some("26.4")));
    }

    #[test]
    fn response_requires_a_selected_version() {
        assert!(!is_current_loader_response(1, 1, "26.4", None));
    }
}
