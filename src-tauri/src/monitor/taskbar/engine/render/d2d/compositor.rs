// =====================================================================
//  d2d/compositor.rs
//  ---------------------------------------------------------------------
//  P2-1 职责拆分：Compositor
//  管理内存 DC + DIB section + UpdateLayeredWindow 上屏。
//
//  职责：
//    - 创建/重建 DIB section（backing bitmap，32-bit BGRA premultiplied）
//    - UpdateLayeredWindow(ULW_ALPHA) 把 DIB 推到分层窗口
//
//  mem_dc 在 Compositor 创建时建立，整个生命周期复用。
//  DIB section 在 resize 时释放旧值，在 ensure_dib 时延迟创建。
// =====================================================================

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::error::AppError;

pub struct Compositor {
    /// 内存 DC：DIB section 的容器，render target 绑定到此 DC。
    /// 暴露为 pub，供 D2dRenderer 的 ensure_target 中 BindDC 使用。
    pub mem_dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    /// CreateDIBSection 返回的 32-bit BGRA 像素缓冲指针（随 dib 生命周期有效）。
    pixels: *mut u8,
    width: i32,
    height: i32,
    /// 上一次成功提交给 DWM 的帧状态，用于像素级脏跳过（零冗余 UpdateLayeredWindow）。
    last_presented: Vec<u8>,
    last_presented_pos: Option<(i32, i32)>,
    last_presented_hwnd: isize,
}

impl Compositor {
    pub fn new() -> Result<Self, AppError> {
        let mem_dc = unsafe { CreateCompatibleDC(HDC::default()) };
        if mem_dc.is_invalid() {
            return Err(AppError::BusinessLogic(crate::t!("error.create_dc")));
        }
        Ok(Self {
            mem_dc,
            dib: HBITMAP::default(),
            old_bmp: HGDIOBJ::default(),
            pixels: null_mut(),
            width: 0,
            height: 0,
            last_presented: Vec::new(),
            last_presented_pos: None,
            last_presented_hwnd: 0,
        })
    }

    /// 当前 DIB 尺寸（物理像素）。0 表示未创建。
    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    /// 失效已提交帧缓存（例如 Explorer 重启重建子窗口后强制提交首帧）。
    pub fn invalidate_presented(&mut self) {
        self.last_presented.clear();
        self.last_presented_pos = None;
        self.last_presented_hwnd = 0;
    }

    /// 尺寸变化时释放旧 DIB，标记需要重建。
    /// 实际 DIB 重建在 ensure_dib 中完成（延迟到 render 时）。
    pub fn resize(&mut self, width: i32, height: i32) {
        if self.width == width && self.height == height && self.dib.0 != 0 {
            return;
        }
        self.width = width;
        self.height = height;
        self.release_dib();
        self.invalidate_presented();
    }

    /// 释放当前 DIB（如有）。
    fn release_dib(&mut self) {
        if self.dib.0 != 0 {
            unsafe {
                let _ = SelectObject(self.mem_dc, self.old_bmp);
                let _ = DeleteObject(self.dib);
            }
            self.dib = HBITMAP::default();
            self.pixels = null_mut();
        }
    }

    /// 确保 DIB section 已创建（延迟创建）。
    /// DIB 是 32-bit top-down BGRA premultiplied，与 D2D 输出格式一致。
    pub fn ensure_dib(&mut self) -> Result<(), AppError> {
        if self.width <= 0 || self.height <= 0 {
            return Ok(());
        }
        if self.dib.0 != 0 {
            return Ok(());
        }

        let bmi: BITMAPINFO = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width,
                biHeight: -self.height, // 负值 = top-down（D2D 输出方向一致）
                biPlanes: 1,
                biBitCount: 32, // 32-bit BGRA
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD::default(); 1],
        };

        let mut pixels: *mut c_void = null_mut();
        let dib = unsafe { CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut pixels, None, 0)? };
        self.old_bmp = unsafe { SelectObject(self.mem_dc, dib) };
        self.dib = dib;
        self.pixels = pixels as *mut u8;
        Ok(())
    }

    /// UpdateLayeredWindow：把 DIB（premultiplied BGRA）原子推到分层子窗口。
    ///
    /// - `at`：`Some(POINT)`（父窗口客户坐标）表示随本帧一起原子移动/缩放；
    ///   `None` 表示仅刷新像素内容（不改动位置）。
    /// - `hdcDst` 必须传屏幕 DC（`GetDC(None)`），不能把 `mem_dc` 同时传给 `hdcDst` 和 `hdcSrc`。
    /// - 若目标 HWND、位置、像素字节均与上一帧完全一致，跳过 `UpdateLayeredWindow` 避免无意义 DWM 合成。
    /// - 返回 `Ok(true)` 表示执行了上屏，`Ok(false)` 表示因内容无变化跳过。
    pub fn present(&mut self, hwnd: HWND, at: Option<POINT>) -> Result<bool, AppError> {
        if hwnd.0 == 0 || self.width <= 0 || self.height <= 0 || self.pixels.is_null() {
            return Ok(false);
        }

        let byte_len = (self.width as usize).saturating_mul(self.height as usize).saturating_mul(4);
        let cur_pixels = unsafe { std::slice::from_raw_parts(self.pixels, byte_len) };

        let same_hwnd = self.last_presented_hwnd == hwnd.0;
        let same_pos = match at {
            Some(p) => self.last_presented_pos == Some((p.x, p.y)),
            None => self.last_presented_pos.is_some(),
        };
        if same_hwnd && same_pos && self.last_presented.as_slice() == cur_pixels {
            return Ok(false);
        }

        unsafe {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let size = SIZE { cx: self.width, cy: self.height };
            let pt_src = POINT { x: 0, y: 0 };
            let pt_dst_opt = at.as_ref().map(|p| p as *const POINT);

            let screen_dc = GetDC(None);
            let result = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                pt_dst_opt,
                Some(&size),
                self.mem_dc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if !screen_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
            }
            result.map_err(|e| AppError::BusinessLogic(crate::t!("error.update_layered", e)))?;
        }

        self.last_presented.clear();
        self.last_presented.extend_from_slice(cur_pixels);
        self.last_presented_hwnd = hwnd.0;
        if let Some(p) = at {
            self.last_presented_pos = Some((p.x, p.y));
        }
        Ok(true)
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.release_dib();
        if !self.mem_dc.is_invalid() {
            unsafe { let _ = DeleteDC(self.mem_dc); }
        }
    }
}
