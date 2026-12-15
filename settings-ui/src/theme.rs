// =====================================================================
//  app/src/ui/theme.rs
//  ---------------------------------------------------------------------
//  设置界面浅色 / 深色双主题配色系统 + Windows 系统深色模式检测。
// =====================================================================

use gpui::{rgb, rgba, Rgba};
use windows::core::w;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    REG_DWORD, REG_VALUE_TYPE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    pub fn from_saved(saved: &str) -> Self {
        match saved {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => {
                if detect_windows_dark_mode() {
                    Self::Dark
                } else {
                    Self::Light
                }
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

/// 读取 Windows 注册表 `AppsUseLightTheme` 判断系统当前是否深色模式。
pub fn detect_windows_dark_mode() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_QUERY_VALUE, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let mut val_type = REG_VALUE_TYPE::default();
        let mut value: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("AppsUseLightTheme"),
            None,
            Some(&mut val_type),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        ) == ERROR_SUCCESS
            && val_type == REG_DWORD;
        let _ = RegCloseKey(hkey);
        ok && value == 0
    }
}

/// 语义化界面调色板（对齐原 Naive UI 浅/深色风格，高对比、柔和边界）。
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub sidebar_bg: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub surface_muted: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_subtle: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_soft: Rgba,
    pub accent_text: Rgba,
    pub info_soft: Rgba,
    pub info_text: Rgba,
    pub warn: Rgba,
    pub warn_soft: Rgba,
    pub warn_text: Rgba,
    pub danger: Rgba,
    pub danger_soft: Rgba,
    pub danger_text: Rgba,
    pub success: Rgba,
    pub input_bg: Rgba,
    pub overlay: Rgba,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                bg: rgba(0xf7f8faff),
                sidebar_bg: rgba(0xffffffff),
                surface: rgba(0xffffffff),
                surface_hover: rgba(0xf3f5f8ff),
                surface_muted: rgba(0xf1f3f6ff),
                border: rgba(0xe5e7ebff),
                border_strong: rgba(0xd1d5dbff),
                text: rgba(0x1f2328ff),
                text_muted: rgba(0x59636eff),
                text_subtle: rgba(0x8c959fff),
                accent: rgba(0x18a058ff),
                accent_hover: rgba(0x36ad6aff),
                accent_soft: rgba(0x18a0581f),
                accent_text: rgba(0xffffffff),
                info_soft: rgba(0x2080f01a),
                info_text: rgba(0x2080f0ff),
                warn: rgba(0xf0a020ff),
                warn_soft: rgba(0xf0a0201f),
                warn_text: rgba(0xc97b00ff),
                danger: rgba(0xd03050ff),
                danger_soft: rgba(0xd030501a),
                danger_text: rgba(0xd03050ff),
                success: rgba(0x18a058ff),
                input_bg: rgba(0xffffffff),
                overlay: rgba(0x00000066),
            },
            ThemeMode::Dark => Self {
                bg: rgba(0x101014ff),
                sidebar_bg: rgba(0x18181cff),
                surface: rgba(0x18181cff),
                surface_hover: rgba(0x24242aff),
                surface_muted: rgba(0x222228ff),
                border: rgba(0x2c2c34ff),
                border_strong: rgba(0x3e3e48ff),
                text: rgba(0xebebeeff),
                text_muted: rgba(0xa1a1aaff),
                text_subtle: rgba(0x71717aff),
                accent: rgba(0x63e2b7ff),
                accent_hover: rgba(0x7fe7c4ff),
                accent_soft: rgba(0x63e2b724),
                accent_text: rgba(0x101014ff),
                info_soft: rgba(0x70c0e824),
                info_text: rgba(0x70c0e8ff),
                warn: rgba(0xf2c97dff),
                warn_soft: rgba(0xf2c97d24),
                warn_text: rgba(0xf2c97dff),
                danger: rgba(0xe88080ff),
                danger_soft: rgba(0xe8808024),
                danger_text: rgba(0xe88080ff),
                success: rgba(0x63e2b7ff),
                input_bg: rgba(0x202026ff),
                overlay: rgba(0x00000088),
            },
        }
    }
}

/// 将 `#RRGGBB` 转为 `gpui::Rgba`（解析失败返回纯白）。
pub fn parse_hex_color(hex: &str) -> Rgba {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6 {
        if let Ok(rgb_val) = u32::from_str_radix(trimmed, 16) {
            return rgb(rgb_val);
        }
    }
    rgb(0xffffff)
}
