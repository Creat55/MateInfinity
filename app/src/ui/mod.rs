// =====================================================================
//  app/src/ui/mod.rs
//  ---------------------------------------------------------------------
//  基于最新社区版 GPUI（GPUI-CE 0.3.0）的纯 Rust 设置界面：
//    - QuitMode::Explicit：启动时不创建设置窗口（零 GPU/显存常驻），
//      关闭设置窗口后继续在任务栏与系统托盘静默运行；
//    - 后台零轮询唤醒通道（mpsc + background_spawn）：托盘左键、任务栏右键、
//      重复启动单实例均即时打开或置前唯一设置窗口；
//    - 4 个完整页面（指标开关 / 插件配置 / 窗口调整 / 关于），
//      全部文案直接走唯一 Rust I18nManager（t!()），切换语言当帧生效；
//    - 浅色 / 深色主题一键无闪烁切换，支持插件加载错误弹窗与 Toast 提示。
// =====================================================================

mod about;
mod display;
mod metrics;
mod plugins;
mod theme;
mod widgets;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, size, App, AsyncApp, Bounds, Context, FontWeight, KeyDownEvent, QuitMode,
    Render, Task, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use gpui_ce_elements::editable_text::actions::{default_bindings, DEFAULT_INPUT_CONTEXT};

use crate::state::{AppContext, UiCommand};
use crate::t;

use about::{render_about_page, render_licenses_modal, AboutPage};
use display::{render_display_page, DisplayPage};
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

/// GPUI 根设置视图。
pub struct SettingsApp {
    pub ctx: Arc<AppContext>,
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
    pub fn new(ctx: Arc<AppContext>, cx: &mut Context<Self>) -> Self {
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

    /// 切换语言时立即刷新所有子页的本地化快照（统一 Rust I18n，零 IPC、零延迟）。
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
            (NavPage::Metrics, "⊞", t!("menu.metrics")),
            (NavPage::Plugins, "⚙", t!("menu.plugins")),
            (NavPage::Display, "▭", t!("menu.display")),
            (NavPage::About, "ⓘ", t!("menu.about")),
        ];

        let mut nav_list = div().flex_1().flex().flex_col().gap_1().p_2();
        for (page, icon, label) in nav_items {
            let active = self.active_page == page;
            let hover_bg = p.surface_hover;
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
                    .text_color(if active { p.accent } else { p.text })
                    .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                    .child(div().w(px(18.)).child(icon))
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

        let theme_label = match self.theme_mode {
            ThemeMode::Dark => format!("☾  {}", t!("theme.dark")),
            ThemeMode::Light => format!("☀  {}", t!("theme.light")),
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
                            .text_sm()
                            .text_color(p.text)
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

/// 启动 GPUI Community Edition 主线程循环。
///
/// 使用 `QuitMode::Explicit`：启动时不自动打开设置窗，关闭设置窗仅销毁 GPU 窗口，
/// 保持进程静默驻留任务栏与系统托盘，直到用户从菜单主动退出。
pub fn run_gpui_app(ctx: Arc<AppContext>) {
    let (tx, rx) = mpsc::channel::<UiCommand>();
    ctx.bind_ui_channel(tx);

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));

            let active_window: Arc<Mutex<Option<WindowHandle<SettingsApp>>>> =
                Arc::new(Mutex::new(None));
            let active_for_close = active_window.clone();
            cx.on_window_closed(move |_cx, closed_id| {
                if let Ok(mut slot) = active_for_close.lock() {
                    if slot.is_some_and(|h| h.window_id() == closed_id) {
                        *slot = None;
                    }
                }
            })
            .detach();

            let rx = Arc::new(Mutex::new(rx));
            let ctx_loop = ctx.clone();
            let win_slot = active_window.clone();

            cx.spawn(async move |cx: &mut AsyncApp| loop {
                let rx_bg = rx.clone();
                let cmd = cx
                    .background_spawn(async move { rx_bg.lock().ok().and_then(|r| r.recv().ok()) })
                    .await;

                match cmd {
                    Some(UiCommand::ShowSettings) => {
                        let ctx_open = ctx_loop.clone();
                        let slot = win_slot.clone();
                        cx.update(|cx| open_or_focus_settings(ctx_open, &slot, cx));
                    }
                    Some(UiCommand::PluginErrorsUpdated) => {
                        let slot = win_slot.clone();
                        cx.update(|cx| {
                            let handle = slot.lock().ok().and_then(|g| *g);
                            if let Some(h) = handle {
                                let _ = h.update(cx, |view, _, cx| {
                                    view.sync_plugin_errors(cx);
                                });
                            }
                        });
                    }
                    Some(UiCommand::Quit) | None => {
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
            })
            .detach();
        });
}

fn open_or_focus_settings(
    ctx: Arc<AppContext>,
    slot: &Arc<Mutex<Option<WindowHandle<SettingsApp>>>>,
    cx: &mut App,
) {
    let existing = slot.lock().ok().and_then(|g| *g);
    if let Some(handle) = existing {
        if handle
            .update(cx, |view, window, cx| {
                view.refresh_all_localized(cx);
                window.activate();
            })
            .is_ok()
        {
            cx.activate(true);
            return;
        }
    }

    let bounds = Bounds::centered(None, size(px(980.), px(680.)), cx);
    let options = WindowOptions::default()
        .window_bounds(WindowBounds::Windowed(bounds))
        .window_min_size(size(px(780.), px(540.)))
        .titlebar(Some(TitlebarOptions {
            title: Some("Mate∞".into()),
            ..Default::default()
        }));

    match cx.open_window(options, |_window, cx| cx.new(|cx| SettingsApp::new(ctx, cx))) {
        Ok(handle) => {
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(handle);
            }
            cx.activate(true);
        }
        Err(e) => {
            eprintln!("[ui] 打开 GPUI 设置窗口失败: {e}");
        }
    }
}
