// settings-ui/build.rs — 同步多语言目录到 <target>/<profile>/resources/lang
// 并嵌入 MateInfinitySettings 图标与版本信息
// （Windows 清单已由 gpui-ce 的 windows-manifest 特性嵌入）

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=../app/icons/icon.ico");
    println!("cargo:rerun-if-changed=../lang");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let lang_src = manifest_dir.join("..").join("lang");
    emit_rerun_recursive(&lang_src);
    if let Some(profile_dir) = target_profile_dir() {
        sync_dir_clean(&lang_src, &profile_dir.join("resources").join("lang"));
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let icon_path = manifest_dir.join("..").join("app").join("icons").join("icon.ico");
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
      VALUE "FileDescription", "MateInfinity Settings\0"
      VALUE "FileVersion", "{pkg_ver}\0"
      VALUE "InternalName", "MateInfinitySettings\0"
      VALUE "OriginalFilename", "MateInfinitySettings.exe\0"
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
    let rc_path = out_dir.join("mateinfinity_settings.rc");
    fs::write(&rc_path, rc_content).expect("写入设置界面资源脚本失败");

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("编译设置界面资源失败");
}

fn target_profile_dir() -> Option<PathBuf> {
    let out_dir = env::var_os("OUT_DIR")?;
    PathBuf::from(out_dir)
        .ancestors()
        .nth(3)
        .map(Path::to_path_buf)
}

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

fn sync_dir_clean(src: &Path, dst: &Path) {
    if !src.is_dir() {
        return;
    }
    let _ = fs::remove_dir_all(dst);
    copy_dir_recursive(src, dst);
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    if fs::create_dir_all(dst).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let dest = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &dest);
        } else {
            let _ = fs::copy(&path, &dest);
        }
    }
}
