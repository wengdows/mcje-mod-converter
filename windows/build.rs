// 仅在目标平台为 Windows 时嵌入图标与应用程序清单（DPI 感知）。
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res_obj = out_dir.join("app_res.o");
    let candidates = ["x86_64-w64-mingw32-windres", "windres"];
    for tool in candidates {
        let status = Command::new(tool)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "-i",
                "assets/app.rc",
                "-o",
                res_obj.to_str().unwrap(),
                "-O",
                "coff",
            ])
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bins={}", res_obj.display());
                return;
            }
        }
    }
    println!("cargo:warning=未找到 windres，图标资源未嵌入（可用 rc.exe 手动嵌入 assets/app.rc）");
}
