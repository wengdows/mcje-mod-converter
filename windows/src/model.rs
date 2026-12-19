//! 公共数据模型：加载器、模组元数据、检测结果、下载计划。
use std::path::PathBuf;

/// 支持的目标模组加载器。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Loader {
    Fabric,
    Forge,
    NeoForge,
    Quilt,
}

impl Loader {
    pub const ALL: [Loader; 4] = [
        Loader::Fabric,
        Loader::Forge,
        Loader::NeoForge,
        Loader::Quilt,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Loader::Fabric => "fabric",
            Loader::Forge => "forge",
            Loader::NeoForge => "neoforge",
            Loader::Quilt => "quilt",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Loader::Fabric => "Fabric",
            Loader::Forge => "Forge",
            Loader::NeoForge => "NeoForge",
            Loader::Quilt => "Quilt",
        }
    }

    /// 目标加载器在更新源中可接受的标签集合。
    /// Quilt 官方声明兼容 Fabric 模组，因此同时接受 quilt / fabric 标签。
    pub fn accepted(self) -> &'static [&'static str] {
        match self {
            Loader::Fabric => &["fabric"],
            Loader::Forge => &["forge"],
            Loader::NeoForge => &["neoforge"],
            Loader::Quilt => &["quilt", "fabric"],
        }
    }
}

/// 从 .jar 中解析出的模组元数据。
#[derive(Clone, Debug, Default)]
pub struct JarMeta {
    pub mod_id: String,
    pub name: String,
    pub version: String,
    pub loaders: Vec<Loader>,
    pub authors: String,
    pub description: String,
    pub mc_range: String,
}

impl JarMeta {
    pub fn loader_label(&self) -> String {
        if self.loaders.is_empty() {
            "未知".to_string()
        } else {
            self.loaders
                .iter()
                .map(|l| l.label())
                .collect::<Vec<_>>()
                .join("/")
        }
    }

    /// 用于搜索更新源的名称候选（去重、去空）。
    pub fn search_terms(&self) -> Vec<String> {
        let mut v = Vec::new();
        for raw in [&self.mod_id, &self.name] {
            let t = raw.trim().to_string();
            if !t.is_empty() && !v.iter().any(|x: &String| x.eq_ignore_ascii_case(&t)) {
                v.push(t);
            }
        }
        v
    }
}

/// 导入列表中的一个 .jar。
#[derive(Clone, Debug)]
pub struct ModEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub display: String,
    pub sha512: String,
    pub meta: Option<JarMeta>,
    pub parse_error: Option<String>,
}

impl ModEntry {
    pub fn subtitle(&self) -> String {
        match &self.meta {
            Some(m) => {
                let mut s = m.loader_label();
                if !m.version.is_empty() {
                    s.push_str(" · ");
                    s.push_str(&m.version);
                }
                s
            }
            None => "无法解析元数据".to_string(),
        }
    }
}

/// 目标平台（MC 版本 + 加载器）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub mc: String,
    pub loader: Loader,
}

impl Target {
    pub fn label(&self) -> String {
        format!("{}-{}", self.loader.label(), self.mc)
    }
}

/// 更新源给出的适配下载方案。
#[derive(Clone, Debug)]
pub struct DownloadPlan {
    pub provider: String,
    pub project: String,
    pub version_number: String,
    pub file_name: String,
    pub url: String,
    pub size: u64,
    pub sha512: Option<String>,
}

/// 单个模组的检测结论。
#[derive(Clone, Debug)]
pub struct Detection {
    pub file_name: String,
    pub display: String,
    pub source_loader: String,
    pub plan: Option<DownloadPlan>,
    pub fail_reason: Option<String>,
    /// 是否属于临时失败（断网 / 超时 / 429），可通过“重试”恢复。
    pub transient: bool,
}

impl Detection {
    pub fn is_ok(&self) -> bool {
        self.plan.is_some()
    }
}

/// 下载完成的文件。
#[derive(Clone, Debug)]
pub struct Downloaded {
    pub plan: DownloadPlan,
    pub saved: PathBuf,
    pub bytes: u64,
}

/// 导出时的同名文件策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    Rename,
    Skip,
    Overwrite,
}

impl ConflictPolicy {
    pub fn label(self) -> &'static str {
        match self {
            ConflictPolicy::Rename => "自动重命名",
            ConflictPolicy::Skip => "跳过同名",
            ConflictPolicy::Overwrite => "覆盖同名",
        }
    }
}

/// MC 版本条目（来自真实版本列表 API）。
#[derive(Clone, Debug)]
pub struct McVersion {
    pub id: String,
    pub date: String,
}
