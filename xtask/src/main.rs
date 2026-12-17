// =====================================================================
//  xtask/src/main.rs
//  ---------------------------------------------------------------------
//  纯 Rust 构建 / 插件同步校验 / 便携发行包打包工具（零 Node.js 依赖）。
//
//  用法：
//    cargo xtask plugins list [--all]
//    cargo xtask plugins build  <debug|release> [--all]
//    cargo xtask plugins sync   <debug|release> [--all]
//    cargo xtask plugins verify <debug|release> [--all]
//    cargo xtask package [--skip-build] [--all]
// =====================================================================

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const MANIFEST_NAME: &str = "plugins.json";
const DEFAULT_EXCLUDED_PLUGINS: &[&str] = &["email_monitor_plugin", "smzdm_plugin"];

#[derive(Debug, Clone)]
struct PluginSpec {
    crate_name: String,
    lib_name: String,
    version: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct ManifestEntry {
    #[serde(rename = "crate")]
    crate_name: String,
    file: String,
    version: String,
    size: u64,
    sha256: String,
    built_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PluginManifest {
    schema: u32,
    generated_at: String,
    profile: String,
    plugins: Vec<ManifestEntry>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("\n[xtask] 错误：{msg}\n");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let include_all = raw_args.iter().any(|a| a == "--all");
    let skip_build = raw_args.iter().any(|a| a == "--skip-build");
    let skip_installer = raw_args.iter().any(|a| a == "--skip-installer");
    let pos: Vec<&str> = raw_args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .map(String::as_str)
        .collect();

    let root = workspace_root()?;

    match pos.as_slice() {
        ["plugins", "list"] => cmd_plugins_list(&root, include_all),
        ["plugins", "build", profile] => {
            validate_profile(profile)?;
            cmd_plugins_build(&root, profile, include_all)
        }
        ["plugins", "sync", profile] => {
            validate_profile(profile)?;
            cmd_plugins_sync(&root, profile, include_all)
        }
        ["plugins", "verify", profile] => {
            validate_profile(profile)?;
            cmd_plugins_verify(&root, profile, include_all)
        }
        ["package"] => cmd_package(&root, skip_build, skip_installer, include_all),
        _ => Err(usage_text()),
    }
}

fn usage_text() -> String {
    [
        "用法：",
        "  cargo xtask plugins list [--all]",
        "  cargo xtask plugins build  <debug|release> [--all]",
        "  cargo xtask plugins sync   <debug|release> [--all]",
        "  cargo xtask plugins verify <debug|release> [--all]",
        "  cargo xtask package [--skip-build] [--skip-installer] [--all]",
    ]
    .join("\n")
}

fn validate_profile(profile: &str) -> Result<(), String> {
    if matches!(profile, "debug" | "release") {
        Ok(())
    } else {
        Err(format!("无效 profile `{profile}`，仅支持 debug 或 release"))
    }
}

fn workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "无法推导工作区根目录".to_string())
}

fn cargo_bin() -> String {
    env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}

fn run_cmd_inherit(root: &Path, program: &str, args: &[&str]) -> Result<(), String> {
    println!("[xtask] > {} {}", program, args.join(" "));
    let status = Command::new(program)
        .current_dir(root)
        .args(args)
        .status()
        .map_err(|e| format!("启动 `{program}` 失败：{e}"))?;
    if !status.success() {
        return Err(format!("命令 `{program} {}` 退出失败（{status}）", args.join(" ")));
    }
    Ok(())
}

/// 从 `cargo metadata` 自动推导工作区全部插件 crate（仅含 cdylib、不含 bin）。
fn derive_plugins(root: &Path, include_all: bool) -> Result<(Vec<PluginSpec>, PathBuf), String> {
    let output = Command::new(cargo_bin())
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .map_err(|e| format!("执行 cargo metadata 失败：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("解析 metadata 失败：{e}"))?;

    let target_dir = PathBuf::from(
        meta.get("target_directory")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "metadata 缺少 target_directory".to_string())?,
    );

    let members: HashSet<&str> = meta
        .get("workspace_members")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    let mut plugins = Vec::new();
    if let Some(packages) = meta.get("packages").and_then(|v| v.as_array()) {
        for pkg in packages {
            let Some(id) = pkg.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            if !members.contains(id) {
                continue;
            }
            let Some(targets) = pkg.get("targets").and_then(|v| v.as_array()) else {
                continue;
            };
            let has_bin = targets.iter().any(|t| {
                t.get("kind")
                    .and_then(|k| k.as_array())
                    .is_some_and(|kinds| kinds.iter().any(|k| k.as_str() == Some("bin")))
            });
            if has_bin {
                continue;
            }
            let cdylib = targets.iter().find(|t| {
                t.get("crate_types")
                    .and_then(|c| c.as_array())
                    .is_some_and(|types| types.iter().any(|k| k.as_str() == Some("cdylib")))
            });
            let Some(lib) = cdylib else {
                continue;
            };
            let crate_name = pkg
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if !include_all && DEFAULT_EXCLUDED_PLUGINS.contains(&crate_name.as_str()) {
                continue;
            }
            let lib_name = lib
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&crate_name)
                .to_string();
            let version = pkg
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("0.1.0")
                .to_string();
            plugins.push(PluginSpec {
                crate_name,
                lib_name,
                version,
            });
        }
    }

    plugins.sort_by(|a, b| a.crate_name.cmp(&b.crate_name));
    Ok((plugins, target_dir))
}

fn artifact_name(lib_name: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{lib_name}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{lib_name}.dylib")
    } else {
        format!("lib{lib_name}.so")
    }
}

fn is_artifact_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll") || lower.ends_with(".so") || lower.ends_with(".dylib")
}

fn cmd_plugins_list(root: &Path, include_all: bool) -> Result<(), String> {
    let (plugins, target_dir) = derive_plugins(root, include_all)?;
    let list: Vec<serde_json::Value> = plugins
        .iter()
        .map(|p| {
            serde_json::json!({
                "crate": p.crate_name,
                "file": artifact_name(&p.lib_name),
                "version": p.version,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "targetDir": target_dir.to_string_lossy(),
        "plugins": list,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_plugins_build(root: &Path, profile: &str, include_all: bool) -> Result<(), String> {
    let (plugins, _) = derive_plugins(root, include_all)?;
    if plugins.is_empty() {
        return Err("cargo metadata 未推导出任何插件 crate".to_string());
    }
    let mut args: Vec<String> = vec!["build".to_string()];
    if profile == "release" {
        args.push("--release".to_string());
    }
    for p in &plugins {
        args.push("-p".to_string());
        args.push(p.crate_name.clone());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_cmd_inherit(root, &cargo_bin(), &arg_refs)?;
    cmd_plugins_sync(root, profile, include_all)
}

fn cmd_plugins_sync(root: &Path, profile: &str, include_all: bool) -> Result<(), String> {
    let (plugins, target_dir) = derive_plugins(root, include_all)?;
    if plugins.is_empty() {
        return Err("cargo metadata 未推导出任何插件 crate".to_string());
    }
    let names: Vec<&str> = plugins.iter().map(|p| p.crate_name.as_str()).collect();
    println!(
        "[plugins] profile={profile}，共 {} 个插件：{}",
        plugins.len(),
        names.join(", ")
    );

    let resources_dir = root.join("app").join("resources");
    fs::create_dir_all(&resources_dir).map_err(|e| format!("创建 resources 目录失败：{e}"))?;

    let src_dir = target_dir.join(profile);
    let mut missing = Vec::new();
    let mut entries = Vec::new();
    for p in &plugins {
        let file = artifact_name(&p.lib_name);
        let src = src_dir.join(&file);
        if !src.is_file() {
            missing.push(src.display().to_string());
            continue;
        }
        let meta = fs::metadata(&src).map_err(|e| format!("读取元数据失败 {}: {e}", src.display()))?;
        let built_at = format_unix_iso(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        entries.push(ManifestEntry {
            crate_name: p.crate_name.clone(),
            file,
            version: p.version.clone(),
            size: meta.len(),
            sha256: sha256_file(&src)?,
            built_at,
        });
    }
    if !missing.is_empty() {
        return Err(format!(
            "以下插件产物不存在：\n  {}\n请先执行 cargo xtask plugins build {profile}",
            missing.join("\n  ")
        ));
    }

    let expected_files: HashSet<&str> = entries.iter().map(|e| e.file.as_str()).collect();
    clean_stale_dlls(&resources_dir, &expected_files)?;
    for entry in &entries {
        fs::copy(src_dir.join(&entry.file), resources_dir.join(&entry.file))
            .map_err(|e| format!("复制 {} 失败：{e}", entry.file))?;
    }

    verify_entries(&resources_dir, &entries, profile, &plugins)?;

    let manifest = PluginManifest {
        schema: 1,
        generated_at: format_unix_iso(SystemTime::now()),
        profile: profile.to_string(),
        plugins: entries.clone(),
    };
    let manifest_path = resources_dir.join(MANIFEST_NAME);
    let manifest_json = format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?
    );
    fs::write(&manifest_path, &manifest_json)
        .map_err(|e| format!("写入 {} 失败：{e}", manifest_path.display()))?;

    // 同步一份到 <target>/<profile>/resources/，确保直接运行 target/<profile>/MateInfinity.exe 时配套最新
    // 若该目录正被运行中的 MateInfinity.exe 锁定，跳过已一致的 DLL，不阻断 app/resources 与 dist 打包。
    let profile_res_dir = target_dir.join(profile).join("resources");
    fs::create_dir_all(&profile_res_dir)
        .map_err(|e| format!("创建 {} 失败：{e}", profile_res_dir.display()))?;
    clean_stale_dlls(&profile_res_dir, &expected_files)?;
    for entry in &entries {
        let dst = profile_res_dir.join(&entry.file);
        if dst.is_file() && sha256_file(&dst).ok().as_deref() == Some(entry.sha256.as_str()) {
            continue;
        }
        if let Err(e) = fs::copy(resources_dir.join(&entry.file), &dst) {
            eprintln!(
                "[plugins] 提示：同步 {} 到 {} 被占用跳过（退出运行中的 MateInfinity.exe 后再同步即可）：{e}",
                entry.file,
                profile_res_dir.display()
            );
        }
    }
    let _ = fs::copy(&manifest_path, profile_res_dir.join(MANIFEST_NAME));

    // 同步多语言目录到 app/resources/lang 与 <target>/<profile>/resources/lang，
    // 避免只重编插件或设置页时目标目录残留旧版 JSON 导致新配置项显示原始 i18n key。
    let lang_src = root.join("lang");
    if lang_src.is_dir() {
        sync_dir_clean(&lang_src, &resources_dir.join("lang"))?;
        sync_dir_clean(&lang_src, &profile_res_dir.join("lang"))?;
    }

    println!(
        "[plugins] 已同步 {} 个 DLL 并写入 resources/{MANIFEST_NAME}（profile={profile}）",
        entries.len()
    );
    for e in &entries {
        println!(
            "[plugins]   {}  {}  {} B  sha256={}…",
            e.file,
            e.version,
            e.size,
            &e.sha256[..12]
        );
    }
    Ok(())
}

fn cmd_plugins_verify(root: &Path, profile: &str, include_all: bool) -> Result<(), String> {
    let (plugins, _) = derive_plugins(root, include_all)?;
    let resources_dir = root.join("app").join("resources");
    let manifest_path = resources_dir.join(MANIFEST_NAME);
    if !manifest_path.is_file() {
        return Err(format!(
            "未找到插件清单 {}，请先执行 cargo xtask plugins build {profile}",
            manifest_path.display()
        ));
    }
    let text = fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
    let manifest: PluginManifest =
        serde_json::from_str(&text).map_err(|e| format!("解析清单失败：{e}"))?;
    if manifest.profile != profile {
        return Err(format!(
            "插件清单 profile={} 与期望的 {profile} 不一致",
            manifest.profile
        ));
    }
    verify_entries(&resources_dir, &manifest.plugins, profile, &plugins)?;
    println!(
        "[plugins] 校验通过：{} 个插件，profile={profile}，与 cargo metadata 一致",
        manifest.plugins.len()
    );
    Ok(())
}

fn clean_stale_dlls(dir: &Path, expected_files: &HashSet<&str>) -> Result<(), String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_artifact_file(name) && !expected_files.contains(name) {
            let _ = fs::remove_file(&path);
        }
    }
    Ok(())
}

fn verify_entries(
    resources_dir: &Path,
    entries: &[ManifestEntry],
    profile: &str,
    plugins: &[PluginSpec],
) -> Result<(), String> {
    let mut problems = Vec::new();
    let expected: HashSet<&str> = entries.iter().map(|e| e.file.as_str()).collect();
    let mut present = Vec::new();
    if let Ok(rd) = fs::read_dir(resources_dir) {
        for item in rd.flatten() {
            if let Some(name) = item.file_name().to_str() {
                if is_artifact_file(name) {
                    present.push(name.to_string());
                }
            }
        }
    }

    if entries.len() != plugins.len()
        || plugins
            .iter()
            .any(|p| !expected.contains(artifact_name(&p.lib_name).as_str()))
    {
        problems.push("清单与 cargo metadata 推导插件不一致".to_string());
    }
    for file in &expected {
        if !present.iter().any(|p| p == file) {
            problems.push(format!("缺少插件 DLL：{file}"));
        }
    }
    for file in &present {
        if !expected.contains(file.as_str()) {
            problems.push(format!("resources/ 中存在清单之外的 DLL：{file}"));
        }
    }
    for entry in entries {
        let dst = resources_dir.join(&entry.file);
        if !dst.is_file() {
            continue;
        }
        let size = fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        if size != entry.size {
            problems.push(format!(
                "{} 大小不一致：清单 {} 字节，实际 {} 字节",
                entry.file, entry.size, size
            ));
        } else if sha256_file(&dst)? != entry.sha256 {
            problems.push(format!("{} sha256 校验不一致", entry.file));
        }
    }

    if !problems.is_empty() {
        return Err(format!(
            "插件产物校验失败（profile={profile}）：\n  {}",
            problems.join("\n  ")
        ));
    }
    Ok(())
}

fn read_app_version(root: &Path) -> Result<String, String> {
    let cargo_toml =
        fs::read_to_string(root.join("app").join("Cargo.toml")).map_err(|e| e.to_string())?;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("version") {
            let rest = rest.trim();
            if let Some(val) = rest.strip_prefix('=') {
                let ver = val.trim().trim_matches('"');
                if !ver.is_empty() {
                    return Ok(ver.to_string());
                }
            }
        }
    }
    Err("无法从 app/Cargo.toml 解析版本号".to_string())
}

fn cmd_package(
    root: &Path,
    skip_build: bool,
    skip_installer: bool,
    include_all: bool,
) -> Result<(), String> {
    let version = read_app_version(root)?;
    let pkg_name = format!("MateInfinity-v{version}-windows-x64");
    let setup_base = format!("{pkg_name}-setup");
    let dist_root = root.join("dist");
    let stage_dir = dist_root.join(&pkg_name);
    let zip_path = dist_root.join(format!("{pkg_name}.zip"));
    let setup_path = dist_root.join(format!("{setup_base}.exe"));

    if !skip_build {
        cmd_plugins_build(root, "release", include_all)?;
        run_cmd_inherit(
            root,
            &cargo_bin(),
            &[
                "build",
                "--release",
                "-p",
                "mateinfinity",
                "-p",
                "mateinfinity_settings",
            ],
        )?;
    }

    let (_, target_dir) = derive_plugins(root, include_all)?;
    let release_dir = target_dir.join("release");
    let monitor_exe = release_dir.join("MateInfinity.exe");
    let settings_exe = release_dir.join("MateInfinitySettings.exe");
    let app_res_dir = root.join("app").join("resources");
    let manifest_path = app_res_dir.join(MANIFEST_NAME);

    for req in [&monitor_exe, &settings_exe, &manifest_path] {
        if !req.is_file() {
            return Err(format!("缺少构建产物：{}", req.display()));
        }
    }

    let manifest: PluginManifest = serde_json::from_str(
        &fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("解析清单失败：{e}"))?;
    if manifest.profile != "release" {
        return Err(format!(
            "resources/plugins.json 的 profile={} 不是 release",
            manifest.profile
        ));
    }

    if stage_dir.exists() {
        fs::remove_dir_all(&stage_dir).map_err(|e| e.to_string())?;
    }
    if zip_path.exists() {
        fs::remove_file(&zip_path).map_err(|e| e.to_string())?;
    }
    let stage_res = stage_dir.join("resources");
    fs::create_dir_all(&stage_res).map_err(|e| e.to_string())?;

    fs::copy(&monitor_exe, stage_dir.join("MateInfinity.exe")).map_err(|e| e.to_string())?;
    fs::copy(&settings_exe, stage_dir.join("MateInfinitySettings.exe"))
        .map_err(|e| e.to_string())?;
    fs::copy(root.join("README.md"), stage_dir.join("README.md")).map_err(|e| e.to_string())?;
    fs::copy(&manifest_path, stage_res.join(MANIFEST_NAME)).map_err(|e| e.to_string())?;

    for entry in &manifest.plugins {
        let src = app_res_dir.join(&entry.file);
        if !src.is_file() {
            return Err(format!("缺少插件 DLL：{}", src.display()));
        }
        fs::copy(&src, stage_res.join(&entry.file)).map_err(|e| e.to_string())?;
    }

    copy_dir_recursive(&root.join("lang"), &stage_res.join("lang"))?;
    let pawnio_dir = app_res_dir.join("pawnio");
    if pawnio_dir.is_dir() {
        copy_dir_recursive(&pawnio_dir, &stage_res.join("pawnio"))?;
    }

    let ps_cmd = format!(
        "Compress-Archive -Path '{}\\*' -DestinationPath '{}' -CompressionLevel Optimal",
        stage_dir.display(),
        zip_path.display()
    );
    run_cmd_inherit(root, "powershell", &["-NoProfile", "-Command", &ps_cmd])?;

    let zip_size = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
    let zip_mb = zip_size as f64 / (1024.0 * 1024.0);
    let zip_hash = sha256_file(&zip_path)?;
    let plugin_files: Vec<&str> = manifest.plugins.iter().map(|p| p.file.as_str()).collect();

    // 使用 Inno Setup 6（ISCC.exe）生成图形化安装版 .exe（默认与便携版 ZIP 双包并行）
    let mut setup_info: Option<(u64, f64, String)> = None;
    let iss_script = root.join("installer").join("MateInfinity.iss");
    if !skip_installer && iss_script.is_file() {
        if let Some(iscc) = find_iscc() {
            if setup_path.exists() {
                let _ = fs::remove_file(&setup_path);
            }
            let icon_path = root.join("app").join("icons").join("icon.ico");
            let d_ver = format!("/DAppVersion={version}");
            let d_stage = format!("/DStageDir={}", stage_dir.display());
            let d_out = format!("/DOutputDir={}", dist_root.display());
            let d_base = format!("/DOutputBaseFilename={setup_base}");
            let d_icon = format!("/DIconPath={}", icon_path.display());
            let iss_str = iss_script.to_string_lossy().into_owned();
            let iscc_str = iscc.to_string_lossy().into_owned();
            run_cmd_inherit(
                root,
                &iscc_str,
                &["/Q", &d_ver, &d_stage, &d_out, &d_base, &d_icon, &iss_str],
            )?;
            if !setup_path.is_file() {
                return Err(format!("ISCC 执行成功但未找到输出文件：{}", setup_path.display()));
            }
            let sz = fs::metadata(&setup_path).map(|m| m.len()).unwrap_or(0);
            let mb = sz as f64 / (1024.0 * 1024.0);
            let h = sha256_file(&setup_path)?;
            setup_info = Some((sz, mb, h));
        } else {
            eprintln!(
                "[package] 提示：未检测到 Inno Setup 6 (ISCC.exe)，已跳过生成 setup.exe。\n\
                 [package] 可执行 `winget install JRSoftware.InnoSetup --scope user` 安装后重跑 `cargo xtask package`。"
            );
        }
    }

    println!("\n============================================================");
    println!("[package] 便携版生成完成：{}", zip_path.display());
    println!("[package]   体积：{zip_mb:.2} MiB ({zip_size} bytes)");
    println!("[package]   SHA-256：{zip_hash}");
    if let Some((sz, mb, h)) = setup_info {
        println!("[package] 安装版生成完成：{}", setup_path.display());
        println!("[package]   体积：{mb:.2} MiB ({sz} bytes)");
        println!("[package]   SHA-256：{h}");
    }
    println!(
        "[package] 包含插件 ({})：{}",
        plugin_files.len(),
        plugin_files.join(", ")
    );
    println!("============================================================\n");
    Ok(())
}

/// 自动定位 Inno Setup 6 编译器 `ISCC.exe`（支持环境变量 `ISCC`、PATH 与标准用户/系统安装路径）。
fn find_iscc() -> Option<PathBuf> {
    if let Ok(custom) = env::var("ISCC") {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let cand = dir.join("ISCC.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let mut candidates = Vec::new();
    if let Ok(local) = env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\Inno Setup 6\ISCC.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe"));
    candidates.push(PathBuf::from(r"C:\Program Files\Inno Setup 6\ISCC.exe"));
    candidates.into_iter().find(|p| p.is_file())
}

fn sync_dir_clean(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        let _ = fs::remove_dir_all(dst);
    }
    copy_dir_recursive(src, dst)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败 {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target).map_err(|e| format!("复制失败 {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn format_unix_iso(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date from Unix timestamp (Howard Hinnant algorithm)
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// 纯 Rust FIPS 180-4 SHA-256（零外部加密依赖）
fn sha256_file(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(&data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{word:08x}");
    }
    Ok(hex)
}
