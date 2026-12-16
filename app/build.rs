// build.rs — 构建脚本：同步 lang / pawnio / 插件资源到 app/resources 与 target/<profile>/resources，
//            并嵌入 Windows 应用图标与版本信息（MateInfinity）。
//
// 职责边界：
//   1) 递归监听根目录 `lang/` 下的全部语言文件，同步到 `app/resources/lang/` 与 `<target>/<profile>/resources/lang/`。
//   2) 将 `app/resources/pawnio/` 同步到 `<target>/<profile>/resources/pawnio/`。
//   3) IDE 里单独跑 `cargo check` 时，如果 `app/resources/` 没有任何清单 DLL，做一次兜底复制；
//      若 `app/resources/plugins.json` 的 profile 与当前构建 profile 一致，将其同步到 `<target>/<profile>/resources/`，
//      避免 `<target>/<profile>/resources/` 残留旧版 DLL 或旧版语言文件。
//   4) 嵌入 Windows 应用图标（ID = 1）与版本信息（任务管理器显示 MateInfinity / MateInfinity.exe）。

use std::{
    env, fs,
    path::{Path, PathBuf},
};

const MANIFEST_FILE: &str = "plugins.json";

fn main() {
    println!("cargo:rerun-if-changed=../lang");
    println!("cargo:rerun-if-changed=icons/icon.ico");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置"));
    let app_resources = manifest_dir.join("resources");
    fs::create_dir_all(&app_resources).ok();

    println!(
        "cargo:rerun-if-changed={}",
        app_resources.join(MANIFEST_FILE).display()
    );

    // 1. 兜底复制插件 DLL 到 app/resources（仅空目录时补缺，不覆盖 release 产物）
    fallback_copy_plugins(&app_resources);

    // 2. 递归同步 lang/ → app/resources/lang/（并为每个子目录与 JSON 文件登记 rerun-if-changed）
    let lang_src = manifest_dir.join("..").join("lang");
    emit_rerun_recursive(&lang_src);
    sync_dir_clean(&lang_src, &app_resources.join("lang"));

    // 3. 同步到 <target>/<profile>/resources/，确保直接运行 target/{debug,release}/MateInfinity.exe
    //    时始终加载最新多语言、PawnIO 模块与对应 profile 的插件 DLL（彻底杜绝旧版残留）。
    if let Some(profile_dir) = target_profile_dir() {
        let target_res = profile_dir.join("resources");
        fs::create_dir_all(&target_res).ok();

        // 清理历史 Tauri 遗留的嵌套 resources/resources 目录
        let bogus_nested = target_res.join("resources");
        if bogus_nested.is_dir() {
            let _ = fs::remove_dir_all(&bogus_nested);
        }

        sync_dir_clean(&lang_src, &target_res.join("lang"));

        let pawnio_src = app_resources.join("pawnio");
        if pawnio_src.is_dir() {
            emit_rerun_recursive(&pawnio_src);
            sync_dir_clean(&pawnio_src, &target_res.join("pawnio"));
        }

        sync_matching_profile_plugins(&app_resources, &target_res);
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon(&manifest_dir);
    }
}

const WINDOWS_APP_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
      <supportedOS Id="{35138b9a-5d96-4fbd-8e2d-a2440225f93a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#;

/// 嵌入 Windows 清单（Win8+ WS_CHILD|WS_EX_LAYERED + PerMonitorV2）、应用图标与版本信息。
fn embed_windows_icon(manifest_dir: &Path) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR 未设置"));
    let manifest_path = out_dir.join("MateInfinity.manifest");
    fs::write(&manifest_path, WINDOWS_APP_MANIFEST).expect("写入 Windows 清单失败");

    let icon_path = manifest_dir.join("icons").join("icon.ico");
    let icon_escaped = icon_path.to_string_lossy().replace('\\', "\\\\");
    let manifest_escaped = manifest_path.to_string_lossy().replace('\\', "\\\\");

    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let mut nums = pkg_ver.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    let v_maj = nums.next().unwrap_or(0);
    let v_min = nums.next().unwrap_or(1);
    let v_pat = nums.next().unwrap_or(0);

    let rc_content = format!(
        r#"1 ICON "{icon_escaped}"
1 24 "{manifest_escaped}"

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

/// 若 `app/resources/plugins.json` 与当前 Cargo `PROFILE` 一致，将清单与插件 DLL 同步到
/// `<target>/<profile>/resources/`，确保与刚编译的 `MateInfinity.exe` 始终配套。
fn sync_matching_profile_plugins(app_resources: &Path, target_res: &Path) {
    let cur_profile = env::var("PROFILE").unwrap_or_default();
    let manifest_path = app_resources.join(MANIFEST_FILE);
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let manifest_profile = json.get("profile").and_then(|v| v.as_str()).unwrap_or("");
    if !manifest_profile.eq_ignore_ascii_case(&cur_profile) {
        return;
    }

    let _ = fs::copy(&manifest_path, target_res.join(MANIFEST_FILE));
    let mut expected_dlls = std::collections::HashSet::new();
    if let Some(plugins) = json.get("plugins").and_then(|v| v.as_array()) {
        for p in plugins {
            if let Some(file) = p.get("file").and_then(|f| f.as_str()) {
                expected_dlls.insert(file.to_ascii_lowercase());
                let src = app_resources.join(file);
                if src.is_file() {
                    let _ = fs::copy(&src, target_res.join(file));
                }
            }
        }
    }
    // 清理 target/<profile>/resources/ 下已不在清单内的历史/被剔除 DLL
    if let Ok(entries) = fs::read_dir(target_res) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.to_ascii_lowercase().ends_with(".dll")
                && !expected_dlls.contains(&name.to_ascii_lowercase())
            {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// 插件 DLL 的「兜底复制」：只在 resources/ 一个清单 DLL 都没有时执行。
fn fallback_copy_plugins(out: &Path) {
    let manifest_path = out.join(MANIFEST_FILE);
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        println!(
            "cargo:warning=未找到插件清单 resources/{MANIFEST_FILE}，跳过插件兜底复制（打包时由 cargo xtask plugins build 生成）"
        );
        return;
    };

    let files: Vec<String> = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .map_or_else(Vec::new, |manifest| {
            manifest
                .get("plugins")
                .and_then(|plugins| plugins.as_array())
                .map(|plugins| {
                    plugins
                        .iter()
                        .filter_map(|p| p.get("file").and_then(|f| f.as_str()).map(str::to_string))
                        .collect()
                })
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
            println!("cargo:warning=兜底复制跳过 {}：产物不存在，请先运行 cargo xtask plugins build <profile>", src.display());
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
    PathBuf::from(out_dir)
        .ancestors()
        .nth(3)
        .map(Path::to_path_buf)
}

/// 递归登记 `cargo:rerun-if-changed`，确保修改嵌套子目录内的 JSON 也能触发重跑 build.rs。
fn emit_rerun_recursive(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            emit_rerun_recursive(&path);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

/// 清空旧目标目录后递归复制。
fn sync_dir_clean(src: &Path, dst: &Path) {
    if !src.is_dir() {
        return;
    }
    fs::remove_dir_all(dst).ok();
    copy_dir_recursive(src, dst);
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    if let Err(e) = fs::create_dir_all(dst) {
        eprintln!("[build] 创建目录失败 {}: {}", dst.display(), e);
        return;
    }
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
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
