// =====================================================================
//  app/src/ui/about.rs
//  ---------------------------------------------------------------------
//  「关于」设置页：
//    - 应用图标（内嵌 icons/icon.png）与元信息卡片
//    - 偏好设置卡片：
//        * Windows 注册表开机自启
//        * 统一 Rust i18n 即时切换语言
//        * 只读 PawnIO 硬件传感器服务（一次 UAC 安装，终身免管理员运行）
//    - 配置文件目录（打开资源管理器）
//    - 开源致谢卡片 + 致谢弹窗
//    - 页脚
// =====================================================================

use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, Context, FontWeight, Image, ImageFormat, IntoElement, ObjectFit,
};

use crate::autostart;
use crate::i18n::{locale_native_name, I18nManager};
use crate::ipc::SettingsClient;
use crate::sensor_service::{self, ServiceStatus};
use crate::state::AppInfo;
use crate::t;

use super::icons::{self, svg_icon};
use super::theme::Palette;
use super::widgets::{card, card_header, pill_tag, primary_button, secondary_button, toggle_switch};
use super::{SettingsApp, ToastKind};

const APP_ICON_PNG: &[u8] = include_bytes!("../../icons/icon.png");

const MPL_COMPONENTS: &[(&str, &str, &str)] = &[
    ("symphonia", "0.5.5", "Rust audio decoding library"),
];

const PERMISSIVE_COMPONENTS: &[&str] = &[
    "GPUI-CE",
    "serde",
    "serde_json",
    "indexmap",
    "thiserror",
    "windows-rs",
    "libloading",
    "sys-locale",
    "sysinfo",
    "wmi",
    "cpal",
    "rustfft",
    "rand",
    "base64",
    "charset",
    "quoted_printable",
    "chrono",
    "urlencoding",
    "native-tls",
    "PawnIO (LGPL-2.1 modules)",
];

pub struct AboutPage {
    pub info: AppInfo,
    pub autostart_enabled: bool,
    pub current_locale: String,
    pub available_locales: Vec<String>,
    pub lang_dropdown_open: bool,
    pub sensor_status: ServiceStatus,
    pub sensor_busy: bool,
    pub show_licenses: bool,
    pub app_icon: Arc<Image>,
}

impl AboutPage {
    pub fn load(ctx: &Arc<SettingsClient>) -> Self {
        let info = ctx.app_info();
        let autostart_enabled = autostart::is_enabled().unwrap_or(false);
        let current_locale = I18nManager::current_locale();
        let available_locales = I18nManager::available_locales();
        let sensor_status = sensor_service::query_status();
        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON_PNG.to_vec()));

        Self {
            info,
            autostart_enabled,
            current_locale,
            available_locales,
            lang_dropdown_open: false,
            sensor_status,
            sensor_busy: false,
            show_licenses: false,
            app_icon,
        }
    }

    pub fn refresh_localized(&mut self, ctx: &Arc<SettingsClient>) {
        self.info = ctx.app_info();
        self.current_locale = I18nManager::current_locale();
        self.available_locales = I18nManager::available_locales();
        self.sensor_status = sensor_service::query_status();
    }
}

pub fn render_about_page(
    app: &SettingsApp,
    p: &Palette,
    cx: &mut Context<SettingsApp>,
) -> impl IntoElement {
    let about = &app.about;

    let header = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .mb_4()
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(t!("about.title")),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child(t!("about.subtitle")),
        );

    // 1. Hero 应用信息卡片
    let mut hero_text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(about.info.name.clone()),
                )
                .child(pill_tag(
                    format!("v{}", about.info.version),
                    p.info_soft,
                    p.info_text,
                )),
        )
        .child(
            div()
                .text_sm()
                .text_color(p.text_muted)
                .child(about.info.description.clone()),
        );
    if !about.info.authors.is_empty() {
        hero_text = hero_text.child(
            div()
                .text_xs()
                .text_color(p.text_subtle)
                .child(format!("{} · {}", t!("about.author"), about.info.authors)),
        );
    }

    let hero_card = card(p).p_5().child(
        div()
            .flex()
            .items_center()
            .gap_5()
            .child(
                img(about.app_icon.clone())
                    .size(px(68.))
                    .rounded(px(14.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(hero_text),
    );

    // 2. 偏好设置卡片（开机自启 + 界面语言 + 只读 PawnIO 传感器服务）
    let hover_bg = p.surface_hover;
    let mut pref_card = card(p)
        .child(card_header(t!("about.preferences"), None, p))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .py(px(4.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(t!("about.autostart_title")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_subtle)
                                .child(t!("about.autostart_desc")),
                        ),
                )
                .child(
                    toggle_switch("about-autostart", about.autostart_enabled, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            let target = !this.about.autostart_enabled;
                            match autostart::set_enabled(target) {
                                Ok(()) => {
                                    this.about.autostart_enabled = target;
                                    let msg = if target {
                                        t!("toast.autostart_enabled")
                                    } else {
                                        t!("toast.autostart_disabled")
                                    };
                                    this.show_toast(ToastKind::Success, msg, cx);
                                }
                                Err(e) => {
                                    this.show_toast(
                                        ToastKind::Error,
                                        t!("toast.set_failed", e.localized_message()),
                                        cx,
                                    );
                                }
                            }
                        }),
                    ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .py(px(4.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(t!("about.language_title")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_subtle)
                                .child(t!("about.language_desc")),
                        ),
                )
                .child(
                    div()
                        .id("lang-dropdown-trigger")
                        .w(px(180.))
                        .h(px(28.))
                        .px_3()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border_strong)
                        .bg(p.input_bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(p.text)
                        .child(locale_native_name(&about.current_locale))
                        .child(svg_icon(
                            if about.lang_dropdown_open {
                                icons::CHEVRON_UP
                            } else {
                                icons::CHEVRON_DOWN
                            },
                            13.,
                            p.text_subtle,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.about.lang_dropdown_open = !this.about.lang_dropdown_open;
                            cx.notify();
                        })),
                ),
        );

    if about.lang_dropdown_open {
        let mut lang_menu = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.surface_muted);

        for (idx, loc) in about.available_locales.iter().enumerate() {
            let selected = loc == &about.current_locale;
            let loc_click = loc.clone();
            let item_hover = p.surface_hover;
            lang_menu = lang_menu.child(
                div()
                    .id(("lang-opt", idx))
                    .px_3()
                    .py(px(5.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(if selected { p.accent } else { p.border })
                    .bg(if selected { p.accent_soft } else { p.surface })
                    .text_color(if selected { p.accent } else { p.text })
                    .hover(move |s| s.bg(item_hover))
                    .child(locale_native_name(loc))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.about.lang_dropdown_open = false;
                        if loc_click == this.about.current_locale {
                            cx.notify();
                            return;
                        }
                        match this.ctx.set_language(&loc_click) {
                            Ok(()) => {
                                this.refresh_all_localized(cx);
                                this.show_toast(
                                    ToastKind::Success,
                                    t!("toast.language_changed"),
                                    cx,
                                );
                            }
                            Err(e) => {
                                this.show_toast(ToastKind::Error, t!("toast.set_failed", e), cx);
                            }
                        }
                    })),
            );
        }
        pref_card = pref_card.child(lang_menu);
    }

    // 只读硬件传感器服务（PawnIO 免 UAC）行
    let (status_badge_text, status_bg, status_fg) = match about.sensor_status {
        ServiceStatus::Running => (t!("about.sensor_status_running"), p.accent_soft, p.accent),
        ServiceStatus::Stopped => (t!("about.sensor_status_stopped"), p.warn_soft, p.warn_text),
        ServiceStatus::NotInstalled => (
            t!("about.sensor_status_not_installed"),
            p.surface_muted,
            p.text_muted,
        ),
        ServiceStatus::DriverMissing => (
            t!("about.sensor_status_driver_missing"),
            p.warn_soft,
            p.warn_text,
        ),
    };

    let mut sensor_actions = div().flex().items_center().gap_2();
    let busy = about.sensor_busy;
    match about.sensor_status {
        ServiceStatus::NotInstalled => {
            sensor_actions = sensor_actions.child(
                primary_button("sensor-install", t!("about.sensor_btn_install"), !busy, p)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.about.sensor_busy {
                            return;
                        }
                        this.about.sensor_busy = true;
                        cx.notify();
                        cx.spawn(async move |weak, cx| {
                            let res = cx
                                .background_spawn(async { sensor_service::trigger_install_uac() })
                                .await;
                            let _ = weak.update(cx, |this, cx| {
                                this.about.sensor_busy = false;
                                this.about.sensor_status = sensor_service::query_status();
                                match res {
                                    Ok(()) => this.show_toast(
                                        ToastKind::Success,
                                        t!("toast.sensor_service_installed"),
                                        cx,
                                    ),
                                    Err(e) => this.show_toast(
                                        ToastKind::Error,
                                        t!("toast.set_failed", e.localized_message()),
                                        cx,
                                    ),
                                }
                            });
                        })
                        .detach();
                    })),
            );
        }
        ServiceStatus::Stopped => {
            sensor_actions = sensor_actions
                .child(
                    primary_button("sensor-start", t!("about.sensor_btn_start"), !busy, p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.about.sensor_busy {
                                return;
                            }
                            this.about.sensor_busy = true;
                            cx.notify();
                            cx.spawn(async move |weak, cx| {
                                let res = cx
                                    .background_spawn(async {
                                        sensor_service::trigger_install_uac()
                                    })
                                    .await;
                                let _ = weak.update(cx, |this, cx| {
                                    this.about.sensor_busy = false;
                                    this.about.sensor_status = sensor_service::query_status();
                                    match res {
                                        Ok(()) => this.show_toast(
                                            ToastKind::Success,
                                            t!("toast.sensor_service_installed"),
                                            cx,
                                        ),
                                        Err(e) => this.show_toast(
                                            ToastKind::Error,
                                            t!("toast.set_failed", e.localized_message()),
                                            cx,
                                        ),
                                    }
                                });
                            })
                            .detach();
                        })),
                )
                .child(
                    secondary_button(
                        "sensor-uninstall-stopped",
                        t!("about.sensor_btn_uninstall"),
                        !busy,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.about.sensor_busy {
                            return;
                        }
                        this.about.sensor_busy = true;
                        cx.notify();
                        cx.spawn(async move |weak, cx| {
                            let res = cx
                                .background_spawn(async { sensor_service::trigger_uninstall_uac() })
                                .await;
                            let _ = weak.update(cx, |this, cx| {
                                this.about.sensor_busy = false;
                                this.about.sensor_status = sensor_service::query_status();
                                match res {
                                    Ok(()) => this.show_toast(
                                        ToastKind::Info,
                                        t!("toast.sensor_service_uninstalled"),
                                        cx,
                                    ),
                                    Err(e) => this.show_toast(
                                        ToastKind::Error,
                                        t!("toast.set_failed", e.localized_message()),
                                        cx,
                                    ),
                                }
                            });
                        })
                        .detach();
                    })),
                );
        }
        ServiceStatus::Running => {
            sensor_actions = sensor_actions.child(
                secondary_button(
                    "sensor-uninstall",
                    t!("about.sensor_btn_uninstall"),
                    !busy,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.about.sensor_busy {
                        return;
                    }
                    this.about.sensor_busy = true;
                    cx.notify();
                    cx.spawn(async move |weak, cx| {
                        let res = cx
                            .background_spawn(async { sensor_service::trigger_uninstall_uac() })
                            .await;
                        let _ = weak.update(cx, |this, cx| {
                            this.about.sensor_busy = false;
                            this.about.sensor_status = sensor_service::query_status();
                            match res {
                                Ok(()) => this.show_toast(
                                    ToastKind::Info,
                                    t!("toast.sensor_service_uninstalled"),
                                    cx,
                                ),
                                Err(e) => this.show_toast(
                                    ToastKind::Error,
                                    t!("toast.set_failed", e.localized_message()),
                                    cx,
                                ),
                            }
                        });
                    })
                    .detach();
                })),
            );
        }
        ServiceStatus::DriverMissing => {}
    }

    pref_card = pref_card.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .pt_2()
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child(t!("about.sensor_service_title")),
                            )
                            .child(pill_tag(status_badge_text, status_bg, status_fg)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_subtle)
                            .child(t!("about.sensor_service_desc")),
                    ),
            )
            .child(sensor_actions),
    );

    // 3. 配置文件目录卡片
    let config_card = card(p)
        .child(card_header(t!("about.config_file"), None, p))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .py(px(4.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(t!("about.config_dir_title")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_subtle)
                                .child(t!("about.config_dir_desc")),
                        ),
                )
                .child(
                    secondary_button("about-open-dir", t!("about.open_dir"), true, p).on_click(
                        cx.listener(|this, _, _, cx| match this.ctx.open_config_dir() {
                            Ok(()) => this.show_toast(
                                ToastKind::Success,
                                t!("toast.config_dir_opened"),
                                cx,
                            ),
                            Err(e) => this.show_toast(
                                ToastKind::Error,
                                t!("toast.open_failed", e.localized_message()),
                                cx,
                            ),
                        }),
                    ),
                ),
        );

    // 4. 开源致谢卡片
    let license_card = card(p)
        .child(card_header(t!("about.licenses_title"), None, p))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .py(px(4.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(t!("about.licenses_title")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_subtle)
                                .child(t!("about.licenses_desc")),
                        ),
                )
                .child(
                    secondary_button("about-view-licenses", t!("about.licenses_view"), true, p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.about.show_licenses = true;
                            cx.notify();
                        })),
                ),
        );

    let footer = div()
        .w_full()
        .py_2()
        .flex()
        .justify_center()
        .text_xs()
        .text_color(p.text_subtle)
        .child(t!("about.footer"));

    let content = div()
        .max_w(px(680.))
        .flex()
        .flex_col()
        .gap_4()
        .child(hero_card)
        .child(pref_card)
        .child(config_card)
        .child(license_card)
        .child(footer);

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .id("about-scroll")
                .flex_1()
                .overflow_y_scroll()
                .pr_2()
                .pb_4()
                .child(content),
        )
}

/// 开源致谢弹窗（由根视图叠加在最顶层）。
pub fn render_licenses_modal(p: &Palette, cx: &mut Context<SettingsApp>) -> impl IntoElement {
    let mut mpl_list = div().flex().flex_col().gap_2();
    for (name, ver, desc) in MPL_COMPONENTS {
        mpl_list = mpl_list.child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(*name),
                )
                .child(pill_tag(format!("v{ver}"), p.warn_soft, p.warn_text))
                .child(div().text_xs().text_color(p.text_muted).child(*desc)),
        );
    }

    let mut perm_tags = div().flex().flex_wrap().gap_2();
    for name in PERMISSIVE_COMPONENTS {
        perm_tags = perm_tags.child(pill_tag(*name, p.surface_muted, p.text_muted));
    }

    div()
        .id("licenses-overlay")
        .absolute()
        .inset_0()
        .bg(p.overlay)
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .on_click(cx.listener(|this, _, _, cx| {
            this.about.show_licenses = false;
            cx.notify();
        }))
        .child(
            div()
                .id("licenses-dialog")
                .w(px(580.))
                .max_h(px(520.))
                .rounded(px(12.))
                .border_1()
                .border_color(p.border_strong)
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
                                .text_color(p.text)
                                .child(t!("about.licenses_modal_title")),
                        )
                        .child(
                            secondary_button("licenses-close", t!("common.confirm"), true, p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.about.show_licenses = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("licenses-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(t!("about.licenses_mpl_section")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_muted)
                                        .child(t!("about.licenses_mpl_note")),
                                )
                                .child(mpl_list),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(t!("about.licenses_permissive_section")),
                                )
                                .child(perm_tags),
                        ),
                ),
        )
}
