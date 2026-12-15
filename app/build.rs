// build.rs — 构建脚本：同步 lang 资源 + IDE 兜底复制插件 DLL + 嵌入应用图标
//
// 职责边界：
//   1) lang/ → resources/lang/ 同步（唯一实现）。
//   2) IDE 里单独跑 `cargo check` 时，如果 resources/ 里一个插件 DLL 都没有，
//      按 scripts/plugins.mjs 生成的 resources/plugins.json 清单做一次「兜底复制」。
//   3) 在 Windows 平台嵌入应用程序图标（资源 ID = 1，供资源管理器、窗口与系统托盘图标共用）。
//      Windows 应用程序清单（含 Win10/11 supportedOS、PerMonitorV2 DPI、SegmentHeap 与
//      Common-Controls v6）已由 gpui-ce 的 windows-manifest 特性自动嵌入，这里不重复嵌入
//      RT_MANIFEST，避免 CVT1100 资源冲突。

use std::{
    env, fs,
    path::{Path, PathBuf},
};

const MANIFEST_FILE: &str = "plugins.json";

fn main() {
    println!("cargo:rerun-if-changed=../lang");
    println!("cargo:rerun-if-changed=icons/icon.ico");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置"));
    let out = manifest_dir.join("resources");
    fs::create_dir_all(&out).ok();

    println!("cargo:rerun-if-changed={}", out.join(MANIFEST_FILE).display());
    fallback_copy_plugins(&out);
    sync_lang(&manifest_dir, &out);

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon(&manifest_dir);
    }
}

/// 嵌入 Windows 应用图标（资源 ID = 1）与版本信息（任务管理器进程/详情页统一显示 MateInfinity）。
fn embed_windows_icon(manifest_dir: &Path) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR 未设置"));
    let icon_path = manifest_dir.join("icons").join("icon.ico");
    let icon_escaped = icon_path.to_string_lossy().replace('\\', "\\\\");

    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let mut nums = pkg_ver.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    let v_maj = nums.next().unwrap_or(0);
    let v_min = nums.next().unwrap_or(1);
    let v_pat = nums.next().unwrap_or(0);

    let rc_content = format!(
        r#"1 ICON "{icon_escaped}"

1 VERSIONINFO
FILEVERSION {v_maj},{v_min},{v_pat},0
PRODUCTVERSION {v_maj},{v_min},{v_pat},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Creat.wu\0"
      VALUE "FileDescription", "MateInfinity\0"
      VALUE "FileVersion", "{pkg_ver}\0"
      VALUE "InternalName", "MateInfinity\0"
      VALUE "OriginalFilename", "MateInfinity.exe\0"
      VALUE "ProductName", "MateInfinity\0"
      VALUE "ProductVersion", "{pkg_ver}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    let rc_path = out_dir.join("mateinfinity_icon.rc");
    fs::write(&rc_path, rc_content).expect("写入 Windows 资源脚本失败");

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("编译 Windows 资源失败");
}

/// 插件 DLL 的「兜底复制」：只在 resources/ 一个清单 DLL 都没有时执行。
fn fallback_copy_plugins(out: &Path) {
    let manifest_path = out.join(MANIFEST_FILE);
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        println!(
            "cargo:warning=未找到插件清单 resources/{MANIFEST_FILE}，跳过插件兜底复制（打包时由 scripts/plugins.mjs 生成）"
        );
        return;
    };

    let files: Vec<String> = serde_json::from_str::<serde_json::Value>(&text).ok().map_or_else(Vec::new, |manifest| {
        manifest
            .get("plugins")
            .and_then(|plugins| plugins.as_array())
            .map(|plugins| plugins.iter().filter_map(|p| p.get("file").and_then(|f| f.as_str()).map(str::to_string)).collect())
            .unwrap_or_default()
    });
    if files.is_empty() {
        println!("cargo:warning=插件清单为空，跳过插件兜底复制");
        return;
    }

    if files.iter().any(|file| out.join(file).exists()) {
        return;
    }

    let Some(profile_dir) = target_profile_dir() else {
        println!("cargo:warning=无法从 OUT_DIR 推导 target profile 目录，跳过插件兜底复制");
        return;
    };

    for file in &files {
        let src = profile_dir.join(file);
        println!("cargo:rerun-if-changed={}", src.display());
        if !src.exists() {
            println!("cargo:warning=兜底复制跳过 {}：产物不存在，请先运行 node scripts/plugins.mjs build <profile>", src.display());
            continue;
        }
        match fs::copy(&src, out.join(file)) {
            Ok(_) => eprintln!("[build] 兜底复制插件 DLL（仅供 IDE 使用）：{file}"),
            Err(e) => println!("cargo:warning=兜底复制 {file} 失败：{e}"),
        }
    }
}

/// 从 OUT_DIR 推导 `<target>/<profile>` 目录。
fn target_profile_dir() -> Option<PathBuf> {
    let out_dir = env::var_os("OUT_DIR")?;
    PathBuf::from(out_dir).ancestors().nth(3).map(Path::to_path_buf)
}

/// 复制 lang/ 目录到 resources/lang/（多语言 JSON 文件）
fn sync_lang(manifest_dir: &Path, out: &Path) {
    let lang_src = manifest_dir.join("..").join("lang");
    let lang_dst = out.join("lang");
    if !lang_src.is_dir() {
        return;
    }
    fs::remove_dir_all(&lang_dst).ok();
    copy_dir_recursive(&lang_src, &lang_dst);
}

fn copy_dir_recursive(src: &PathBuf, dst: &PathBuf) {
    if let Err(e) = fs::create_dir_all(dst) {
        eprintln!("[build] 创建目录失败 {}: {}", dst.display(), e);
        return;
    }
    let Ok(entries) = fs::read_dir(src) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let dest_path = dst.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir_recursive(&path, &dest_path);
        } else {
            let _ = fs::copy(&path, &dest_path);
        }
    }
}
