// =====================================================================
//  app/src/ui/mod.rs
//  ---------------------------------------------------------------------
//  按需启动、关闭即彻底释放资源的官方 GPUI 0.3.0 设置窗口子进程（`--settings`）：
//    - 平时仅常驻超轻量 Win32/D2D 任务栏监控进程，完全不加载 GPUI / D3D11 / 字体图集；
//    - 用户点击「打开设置」时拉起 `MateInfinity.exe --settings`，窗口采用
//      `QuitMode::LastWindowClosed`；
//    - 窗口关闭瞬间子进程自然退出，操作系统 100% 回收所有 GPU 显存、D3D11/DirectComposition
//      对象、字体缓存与 GPUI 堆内存；
//    - 单设置窗互斥锁 + 命名事件（Focus / RefreshErrors / Close）保证不会重复弹出多个设置窗。
// =====================================================================

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod display;
mod icons;
mod metrics;
mod plugins;
mod text_input;
mod theme;
mod widgets;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, size, App, AsyncApp, Bounds, Context, FontWeight, KeyDownEvent, QuitMode,
    Render, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, WaitForMultipleObjects, INFINITE,
};

use mateinfinity_core::ipc_types::{
    pulse_named_event, SettingsClient, CLOSE_SETTINGS_EVENT, FOCUS_SETTINGS_EVENT,
    REFRESH_ERRORS_EVENT, SETTINGS_WINDOW_MUTEX,
};
use mateinfinity_core::t;

use about::{render_about_page, render_licenses_modal, AboutPage};
use display::{render_display_page, DisplayPage};
use icons::svg_icon;
use metrics::{render_metrics_page, MetricsPage};
use plugins::{render_plugins_page, PluginsPage};
use theme::{Palette, ThemeMode};
use widgets::secondary_button;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPage {
    Metrics,
    Plugins,
    Display,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub kind: ToastKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
enum SubprocessSignal {
    Focus,
    RefreshErrors,
    Close,
}

/// GPUI 根设置视图（运行在按需启停的 `--settings` 子进程中）。
pub struct SettingsApp {
    pub ctx: Arc<SettingsClient>,
    pub active_page: NavPage,
    pub theme_mode: ThemeMode,
    pub metrics: MetricsPage,
    pub plugins: PluginsPage,
    pub display: DisplayPage,
    pub about: AboutPage,
    pub toast: Option<ToastMessage>,
    toast_timer: Option<Task<()>>,
    pub error_modal: Option<Vec<String>>,
    last_error_count: usize,
}

impl SettingsApp {
    pub fn new(ctx: Arc<SettingsClient>, cx: &mut Context<Self>) -> Self {
        let theme_mode = ThemeMode::from_saved(&ctx.get_theme());
        let metrics = MetricsPage::load(&ctx);
        let plugins = PluginsPage::load(&ctx, cx);
        let display = DisplayPage::load(&ctx, cx);
        let about = AboutPage::load(&ctx);

        let initial_errors = ctx.get_plugin_load_errors();
        let last_error_count = initial_errors.len();
        let error_modal = if initial_errors.is_empty() {
            None
        } else {
            Some(initial_errors)
        };

        Self {
            ctx,
            active_page: NavPage::Metrics,
            theme_mode,
            metrics,
            plugins,
            display,
            about,
            toast: None,
            toast_timer: None,
            error_modal,
            last_error_count,
        }
    }

    /// 显示自动消失的轻提示条（2.6 秒后自动关闭）。
    pub fn show_toast(&mut self, kind: ToastKind, text: String, cx: &mut Context<Self>) {
        self.toast = Some(ToastMessage { kind, text });
        self.toast_timer = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2600))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// 切换语言时立即刷新所有子页的本地化快照（统一 Rust I18n，当帧重绘）。
    pub fn refresh_all_localized(&mut self, cx: &mut Context<Self>) {
        self.metrics.refresh_localized(&self.ctx);
        self.plugins.refresh_localized(&self.ctx, cx);
        self.about.refresh_localized(&self.ctx);
        cx.notify();
    }

    /// 收到插件运行期错误通知时刷新告警与弹窗。
    pub fn sync_plugin_errors(&mut self, cx: &mut Context<Self>) {
        let errors = self.ctx.get_plugin_load_errors();
        self.metrics.load_errors = errors.clone();
        if errors.len() > self.last_error_count {
            self.last_error_count = errors.len();
            self.error_modal = Some(errors);
        }
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_mode = self.theme_mode.toggled();
        let _ = self.ctx.set_theme(self.theme_mode.as_str());
        cx.notify();
    }

    fn render_sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_items = [
            (NavPage::Metrics, icons::METRICS, t!("menu.metrics")),
            (NavPage::Plugins, icons::PLUGINS, t!("menu.plugins")),
            (NavPage::Display, icons::DISPLAY, t!("menu.display")),
            (NavPage::About, icons::ABOUT, t!("menu.about")),
        ];

        let mut nav_list = div().flex_1().flex().flex_col().gap_1().p_2();
        for (page, icon_data, label) in nav_items {
            let active = self.active_page == page;
            let hover_bg = p.surface_hover;
            let fg = if active { p.accent } else { p.text };
            nav_list = nav_list.child(
                div()
                    .id(("nav-item", page as usize))
                    .px_3()
                    .py(px(9.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(if active { p.accent_soft } else { p.sidebar_bg })
                    .text_color(fg)
                    .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                    .child(svg_icon(icon_data, 16., fg))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_page = page;
                        this.plugins.recording_key = None;
                        this.plugins.open_select = None;
                        this.display.font_dropdown_open = false;
                        this.about.lang_dropdown_open = false;
                        if page == NavPage::Plugins {
                            this.plugins.refresh_localized(&this.ctx, cx);
                        } else if page == NavPage::Metrics {
                            this.metrics.refresh_localized(&this.ctx);
                        } else if page == NavPage::About {
                            this.about.refresh_localized(&this.ctx);
                        }
                        cx.notify();
                    })),
            );
        }

        let (theme_icon, theme_label) = match self.theme_mode {
            ThemeMode::Dark => (icons::MOON, t!("theme.dark")),
            ThemeMode::Light => (icons::SUN, t!("theme.light")),
        };
        let hover_bg = p.surface_hover;

        div()
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .bg(p.sidebar_bg)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_5()
                    .border_b_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child("Mate∞"),
            )
            .child(nav_list)
            .child(
                div()
                    .p_3()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .id("theme-toggle-btn")
                            .w_full()
                            .py_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .text_sm()
                            .text_color(p.text)
                            .child(svg_icon(theme_icon, 15., p.text))
                            .child(theme_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_theme(cx);
                            })),
                    ),
            )
    }

    fn render_toast(&self, toast: &ToastMessage, p: &Palette) -> impl IntoElement {
        let (bg, border, fg) = match toast.kind {
            ToastKind::Success => (p.surface, p.success, p.success),
            ToastKind::Info => (p.surface, p.info_text, p.info_text),
            ToastKind::Warning => (p.surface, p.warn, p.warn_text),
            ToastKind::Error => (p.surface, p.danger, p.danger_text),
        };
        div()
            .absolute()
            .top(px(16.))
            .right(px(24.))
            .px_4()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .child(toast.text.clone())
    }

    fn render_error_modal(
        &self,
        errors: &[String],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_2();
        for (i, err) in errors.iter().enumerate() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(p.text)
                    .child(format!("{}. {}", i + 1, err)),
            );
        }

        div()
            .id("plugin-error-overlay")
            .absolute()
            .inset_0()
            .bg(p.overlay)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_click(cx.listener(|this, _, _, cx| {
                this.error_modal = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("plugin-error-dialog")
                    .w(px(640.))
                    .max_h(px(460.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(p.danger)
                    .bg(p.surface)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_click(|_, _, _| {})
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pb_3()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.danger_text)
                                    .child(t!("dialog.plugin_error_title", errors.len())),
                            )
                            .child(
                                secondary_button("err-modal-ok", t!("common.confirm"), true, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.error_modal = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("err-modal-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .child(list),
                    ),
            )
    }
}

impl Render for SettingsApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_mode(self.theme_mode);

        let content = match self.active_page {
            NavPage::Metrics => render_metrics_page(self, &p, cx).into_any_element(),
            NavPage::Plugins => render_plugins_page(self, &p, cx).into_any_element(),
            NavPage::Display => render_display_page(self, &p, cx).into_any_element(),
            NavPage::About => render_about_page(self, &p, cx).into_any_element(),
        };

        let mut root = div()
            .size_full()
            .relative()
            .flex()
            .bg(p.bg)
            .text_color(p.text)
            .font_family("Microsoft YaHei UI")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if this.plugins.handle_key_down(event) {
                    cx.notify();
                }
            }))
            .child(self.render_sidebar(&p, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_6()
                    .overflow_hidden()
                    .child(content),
            );

        if let Some(ref toast) = self.toast {
            root = root.child(self.render_toast(toast, &p));
        }
        if self.about.show_licenses {
            root = root.child(render_licenses_modal(&p, cx));
        } else if let Some(ref errors) = self.error_modal {
            root = root.child(self.render_error_modal(errors, &p, cx));
        }

        root
    }
}

fn main() {
    let settings = mateinfinity_core::config::load_settings();
    let _ = mateinfinity_core::i18n::init_from_saved_language(&settings.language);
    run_settings_subprocess();
}

/// 启动独立的按需 GPUI 设置窗口进程（`MateInfinitySettings.exe`）。
///
/// 使用 `QuitMode::LastWindowClosed`：关闭设置窗口即退出进程，
/// 彻底释放 GPUI / Direct3D 11 / DirectComposition / 字体图集与所有堆内存。
pub fn run_settings_subprocess() {
    // 1. 防止短时间连点拉起多个设置窗口：已有设置窗时仅置前并立刻退出
    let mutex = unsafe { CreateMutexW(None, false, SETTINGS_WINDOW_MUTEX) };
    let Ok(mutex_handle) = mutex else {
        return;
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(mutex_handle);
        }
        let _ = pulse_named_event(FOCUS_SETTINGS_EVENT);
        return;
    }

    // 2. 创建跨进程控制事件（Focus / RefreshErrors / Close），供常驻进程零轮询唤醒
    let (tx, rx) = mpsc::channel::<SubprocessSignal>();
    let events = unsafe {
        let ev_focus = CreateEventW(None, false, false, FOCUS_SETTINGS_EVENT).ok();
        let ev_err = CreateEventW(None, false, false, REFRESH_ERRORS_EVENT).ok();
        let ev_close = CreateEventW(None, false, false, CLOSE_SETTINGS_EVENT).ok();
        (ev_focus, ev_err, ev_close)
    };

    if let (Some(h_focus), Some(h_err), Some(h_close)) = events {
        let raw = [h_focus.0 as usize, h_err.0 as usize, h_close.0 as usize];
        std::thread::Builder::new()
            .name("settings-signal-waiter".into())
            .spawn(move || {
                let handles = [
                    HANDLE(raw[0] as isize),
                    HANDLE(raw[1] as isize),
                    HANDLE(raw[2] as isize),
                ];
                loop {
                    let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                    match wait.0 {
                        0 => {
                            let _ = tx.send(SubprocessSignal::Focus);
                        }
                        1 => {
                            let _ = tx.send(SubprocessSignal::RefreshErrors);
                        }
                        2 => {
                            let _ = tx.send(SubprocessSignal::Close);
                            break;
                        }
                        _ => break,
                    }
                }
            })
            .ok();
    }

    let client = SettingsClient::new();

    // 3. 运行官方 GPUI 窗口循环，关闭窗口即自然退出并释放全部资源
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(980.), px(680.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(780.), px(540.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Mate∞".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            let opening = cx.open_window(options, move |_window, cx| {
                cx.new(|cx| SettingsApp::new(client.clone(), cx))
            });
            cx.activate(true);

            let rx = Arc::new(Mutex::new(rx));
            cx.spawn(async move |cx: &mut AsyncApp| {
                let Ok(win_handle) = opening.await else {
                    cx.update(|cx| cx.quit());
                    return;
                };
                loop {
                    let rx_bg = rx.clone();
                    let sig = cx
                        .background_spawn(async move { rx_bg.lock().ok().and_then(|r| r.recv().ok()) })
                        .await;
                    match sig {
                        Some(SubprocessSignal::Focus) => {
                            cx.update(|cx| {
                                let _ = win_handle.update(cx, |view, window, cx| {
                                    view.refresh_all_localized(cx);
                                    window.activate_window();
                                });
                                cx.activate(true);
                            });
                        }
                        Some(SubprocessSignal::RefreshErrors) => {
                            cx.update(|cx| {
                                let _ = win_handle.update(cx, |view, _, cx| {
                                    view.sync_plugin_errors(cx);
                                });
                            });
                        }
                        Some(SubprocessSignal::Close) | None => {
                            cx.update(|cx| cx.quit());
                            break;
                        }
                    }
                }
            })
            .detach();
        });

    unsafe {
        let _ = CloseHandle(mutex_handle);
    }
}
