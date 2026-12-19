//! 隐藏临时文件夹管理。
//!
//! 命名规则：`.` + 100000~800000 的随机数（如 `.276000`），位于程序运行目录。
//! Windows 上额外设置隐藏属性；Android 端对应实现见 Android 工程（cacheDir）。
use rand::Rng;
use std::fs;
use std::path::{Path, PathBuf};

pub struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    /// 在 base 下创建形如 `.276000` 的隐藏临时目录，重名则重新抽取。
    pub fn create(base: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(base)?;
        let mut rng = rand::thread_rng();
        for _ in 0..64 {
            let n = rng.gen_range(100_000..=800_000);
            let root = base.join(format!(".{n}"));
            match fs::create_dir(&root) {
                Ok(()) => {
                    fs::create_dir_all(root.join("mods"))?;
                    mark_hidden(&root);
                    return Ok(Self { root });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "无法创建临时目录（随机名冲突）",
        ))
    }

    #[allow(dead_code)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 存放下载好的 MOD。
    pub fn mods_dir(&self) -> PathBuf {
        self.root.join("mods")
    }

    pub fn zip_path(&self) -> PathBuf {
        self.root.join("export.zip")
    }

    pub fn cleanup(&self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        // 未显式保留时（例如程序退出）也尽量清理，避免残留。
        if self.root.exists() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

/// 程序运行目录（exe 所在目录）。
pub fn program_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 启动时清理历史残留的 `.100000` ~ `.800000` 目录。
pub fn cleanup_stale(base: &Path) -> usize {
    let mut removed = 0;
    let Ok(entries) = fs::read_dir(base) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(digits) = name.strip_prefix('.') else {
            continue;
        };
        if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(n) = digits.parse::<u32>() else {
            continue;
        };
        if (100_000..=800_000).contains(&n) && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 让目录在资源管理器中默认不显示（Windows 隐藏属性，失败忽略）。
fn mark_hidden(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("attrib")
            .arg("+h")
            .arg(path)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_and_cleanup() {
        let base = std::env::temp_dir().join("mcje-test-base");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let ws = TempWorkspace::create(&base).unwrap();
        let name = ws.root().file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with('.'));
        let n: u32 = name[1..].parse().unwrap();
        assert!((100_000..=800_000).contains(&n));
        fs::write(ws.mods_dir().join("a.jar"), b"x").unwrap();
        let root = ws.root().to_path_buf();
        ws.cleanup();
        assert!(!root.exists());

        // 残留清理
        let stale = base.join(".123456");
        fs::create_dir_all(&stale).unwrap();
        let keep = base.join("not-temp");
        fs::create_dir_all(&keep).unwrap();
        assert_eq!(cleanup_stale(&base), 1);
        assert!(keep.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
