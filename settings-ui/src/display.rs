// =====================================================================
//  app/src/ui/display.rs
//  ---------------------------------------------------------------------
//  「窗口调整」设置页：
//    - 定位模式（图标区左侧 / 托盘区左侧 + 场景提示）
//    - 位置偏移（X / Y）
//    - 单元格布局（标签宽 + 间距 + 数值宽 = 只读总宽、行高、水平/垂直间距）
//    - 字体（10 种 Windows 字体下拉 + 字号）
//    - 颜色与告警阈值（4 种 hex 颜色预览+输入+快捷色板 + 告警/危险百分比阈值）
//    - 脏检查 + 实时保存 / 撤销
// =====================================================================

use std::sync::Arc;

use gpui::{div, prelude::*, px, Context, Entity, FontWeight, IntoElement, Subscription};
use gpui_ce_elements::editable_text::{EditableTextState, StringStorage, TextChanged};

use mateinfinity_core::config::DisplayState;
use mateinfinity_core::ipc_types::SettingsClient;
use mateinfinity_core::t;

use crate::icons::{self, svg_icon};
use crate::theme::{parse_hex_color, Palette};
use crate::widgets::{
    card, card_header, primary_button, secondary_button, small_icon_button, styled_text_input,
};
use crate::{SettingsApp, ToastKind};

const COLOR_PRESETS: &[&str] = &[
    "#FFFFFF", "#CCCCCC", "#1F2328", "#63E2B7", "#38BDF8", "#FFA500", "#FF4D4F", "#FF0000",
];

fn font_options() -> Vec<(String, String)> {
    vec![
        ("Microsoft YaHei".into(), t!("font.yahei")),
        ("Microsoft YaHei UI".into(), t!("font.yahei_ui")),
        ("SimSun".into(), t!("font.simsun")),
        ("SimHei".into(), t!("font.simhei")),
        ("KaiTi".into(), t!("font.kaiti")),
        ("DengXian".into(), t!("font.dengxian")),
        ("Consolas".into(), "Consolas".into()),
        ("Courier New".into(), "Courier New".into()),
        ("Segoe UI".into(), "Segoe UI".into()),
        ("Arial".into(), "Arial".into()),
    ]
}

pub struct DisplayPage {
    pub saved: DisplayState,
    pub draft: DisplayState,
    pub font_dropdown_open: bool,
    pub text_color_input: Entity<EditableTextState>,
    pub label_color_input: Entity<EditableTextState>,
    pub warn_color_input: Entity<EditableTextState>,
    pub danger_color_input: Entity<EditableTextState>,
    _subscriptions: Vec<Subscription>,
}

impl DisplayPage {
    pub fn load(ctx: &Arc<SettingsClient>, cx: &mut Context<SettingsApp>) -> Self {
        let saved = ctx.get_display_state();
        let draft = saved.clone();

        let text_color_input = make_text_state(&draft.text_color, cx);
        let label_color_input = make_text_state(&draft.label_color, cx);
        let warn_color_input = make_text_state(&draft.warn_color, cx);
        let danger_color_input = make_text_state(&draft.danger_color, cx);

        let subscriptions = vec![
            cx.subscribe(&text_color_input, |this, entity, _: &TextChanged, cx| {
                this.display.draft.text_color = entity.read(cx).as_str().trim().to_string();
                cx.notify();
            }),
            cx.subscribe(&label_color_input, |this, entity, _: &TextChanged, cx| {
                this.display.draft.label_color = entity.read(cx).as_str().trim().to_string();
                cx.notify();
            }),
            cx.subscribe(&warn_color_input, |this, entity, _: &TextChanged, cx| {
                this.display.draft.warn_color = entity.read(cx).as_str().trim().to_string();
                cx.notify();
            }),
            cx.subscribe(&danger_color_input, |this, entity, _: &TextChanged, cx| {
                this.display.draft.danger_color = entity.read(cx).as_str().trim().to_string();
                cx.notify();
            }),
        ];

        Self {
            saved,
            draft,
            font_dropdown_open: false,
            text_color_input,
            label_color_input,
            warn_color_input,
            danger_color_input,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.draft != self.saved
    }

    pub fn sync_cell_width(&mut self) {
        self.draft.cell_width =
            self.draft.label_width + self.draft.label_gap + self.draft.value_width;
    }

    pub fn set_color_preset(&mut self, slot: usize, hex: &str, cx: &mut Context<SettingsApp>) {
        match slot {
            0 => {
                self.draft.text_color = hex.to_string();
                self.text_color_input.update(cx, |s, cx| s.emplace(hex, cx));
            }
            1 => {
                self.draft.label_color = hex.to_string();
                self.label_color_input.update(cx, |s, cx| s.emplace(hex, cx));
            }
            2 => {
                self.draft.warn_color = hex.to_string();
                self.warn_color_input.update(cx, |s, cx| s.emplace(hex, cx));
            }
            _ => {
                self.draft.danger_color = hex.to_string();
                self.danger_color_input.update(cx, |s, cx| s.emplace(hex, cx));
            }
        }
    }

    pub fn undo(&mut self, cx: &mut Context<SettingsApp>) {
        self.draft = self.saved.clone();
        self.font_dropdown_open = false;
        let tc = self.draft.text_color.clone();
        let lc = self.draft.label_color.clone();
        let wc = self.draft.warn_color.clone();
        let dc = self.draft.danger_color.clone();
        self.text_color_input.update(cx, |s, cx| s.emplace(&tc, cx));
        self.label_color_input.update(cx, |s, cx| s.emplace(&lc, cx));
        self.warn_color_input.update(cx, |s, cx| s.emplace(&wc, cx));
        self.danger_color_input.update(cx, |s, cx| s.emplace(&dc, cx));
    }

    pub fn save(&mut self, ctx: &Arc<SettingsClient>) -> Result<(), String> {
        self.sync_cell_width();
        ctx.save_display_state(self.draft.clone())?;
        self.saved = self.draft.clone();
        Ok(())
    }
}

fn make_text_state(initial: &str, cx: &mut Context<SettingsApp>) -> Entity<EditableTextState> {
    let initial = initial.to_string();
    cx.new(move |cx| {
        let mut st = EditableTextState::new(StringStorage::default(), cx);
        st.emplace(&initial, cx);
        st
    })
}

fn setting_row(
    title: String,
    desc: String,
    control: impl IntoElement,
    p: &Palette,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py(px(4.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(title))
                .child(div().text_xs().text_color(p.text_subtle).child(desc)),
        )
        .child(control)
}

fn stepper_i32(
    id_base: &'static str,
    val: i32,
    min: i32,
    max: i32,
    step: i32,
    suffix: &'static str,
    p: &Palette,
    on_change: impl Fn(&mut SettingsApp, i32) + Clone + 'static,
    cx: &mut Context<SettingsApp>,
) -> impl IntoElement {
    let on_minus = on_change.clone();
    let on_plus = on_change;
    let can_minus = val > min;
    let can_plus = val < max;

    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            small_icon_button((id_base, 0usize), icons::MINUS, can_minus, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    let next = (val - step).clamp(min, max);
                    on_minus(this, next);
                    cx.notify();
                },
            )),
        )
        .child(
            div()
                .w(px(74.))
                .h(px(26.))
                .rounded(px(5.))
                .border_1()
                .border_color(p.border)
                .bg(p.surface_muted)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child(format!("{val} {suffix}")),
        )
        .child(
            small_icon_button((id_base, 1usize), icons::PLUS, can_plus, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    let next = (val + step).clamp(min, max);
                    on_plus(this, next);
                    cx.notify();
                },
            )),
        )
}

pub fn render_display_page(
    app: &SettingsApp,
    p: &Palette,
    cx: &mut Context<SettingsApp>,
) -> impl IntoElement {
    let d = &app.display.draft;
    let dirty = app.display.is_dirty();

    // 顶部标题 + 操作按钮
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .mb_4()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(t!("display.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(t!("display.subtitle")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    secondary_button("display-undo", t!("common.undo"), dirty, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.display.is_dirty() {
                                this.display.undo(cx);
                                this.show_toast(ToastKind::Info, t!("toast.undone"), cx);
                            }
                        }),
                    ),
                )
                .child(
                    primary_button("display-save", t!("common.save"), dirty, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            if !this.display.is_dirty() {
                                return;
                            }
                            match this.display.save(&this.ctx) {
                                Ok(()) => this.show_toast(
                                    ToastKind::Success,
                                    t!("toast.display_saved"),
                                    cx,
                                ),
                                Err(e) => this.show_toast(
                                    ToastKind::Error,
                                    t!("toast.save_failed", e),
                                    cx,
                                ),
                            }
                        }),
                    ),
                ),
        );

    // 1. 定位模式卡片
    let is_icons = d.position_mode != "tray";
    let mode_radio = div()
        .flex()
        .rounded(px(6.))
        .border_1()
        .border_color(p.border_strong)
        .overflow_hidden()
        .child(
            div()
                .id("pos-mode-icons")
                .px_3()
                .py(px(5.))
                .text_xs()
                .cursor_pointer()
                .bg(if is_icons { p.accent } else { p.surface })
                .text_color(if is_icons { p.accent_text } else { p.text })
                .child(t!("display.icons_left"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.display.draft.position_mode = "icons".to_string();
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("pos-mode-tray")
                .px_3()
                .py(px(5.))
                .text_xs()
                .cursor_pointer()
                .border_l_1()
                .border_color(p.border_strong)
                .bg(if !is_icons { p.accent } else { p.surface })
                .text_color(if !is_icons { p.accent_text } else { p.text })
                .child(t!("display.tray_left"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.display.draft.position_mode = "tray".to_string();
                    cx.notify();
                })),
        );

    let pos_card = card(p)
        .child(card_header(
            t!("display.positioning"),
            Some(t!("display.h_reference")),
            p,
        ))
        .child(setting_row(
            t!("display.taskbar_pos"),
            t!("display.taskbar_pos_desc"),
            mode_radio,
            p,
        ))
        .child(
            div()
                .px_3()
                .py_2()
                .rounded(px(6.))
                .bg(p.info_soft)
                .text_xs()
                .text_color(p.info_text)
                .child(if is_icons {
                    t!("display.win11_tip")
                } else {
                    t!("display.legacy_tip")
                }),
        );

    // 2. 位置偏移卡片
    let offset_card = card(p)
        .child(card_header(
            t!("display.offset"),
            Some(t!("display.offset_desc")),
            p,
        ))
        .child(setting_row(
            t!("display.x_offset"),
            t!("display.x_offset_desc"),
            stepper_i32(
                "x-offset",
                d.window_x_offset,
                -200,
                200,
                2,
                "px",
                p,
                |this, v| this.display.draft.window_x_offset = v,
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.y_offset"),
            t!("display.y_offset_desc"),
            stepper_i32(
                "y-offset",
                d.window_y_offset,
                -50,
                50,
                1,
                "px",
                p,
                |this, v| this.display.draft.window_y_offset = v,
                cx,
            ),
            p,
        ));

    // 3. 单元格布局卡片
    let cell_total = d.label_width + d.label_gap + d.value_width;
    let layout_card = card(p)
        .child(card_header(
            t!("display.cell_layout"),
            Some(t!("display.cell_layout_hint")),
            p,
        ))
        .child(setting_row(
            t!("display.label_width"),
            t!("display.label_width_desc"),
            stepper_i32(
                "label-w",
                d.label_width as i32,
                20,
                60,
                2,
                "px",
                p,
                |this, v| {
                    this.display.draft.label_width = v as u32;
                    this.display.sync_cell_width();
                },
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.label_gap"),
            t!("display.label_gap_desc"),
            stepper_i32(
                "label-gap",
                d.label_gap as i32,
                0,
                20,
                1,
                "px",
                p,
                |this, v| {
                    this.display.draft.label_gap = v as u32;
                    this.display.sync_cell_width();
                },
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.value_width"),
            t!("display.value_width_desc"),
            stepper_i32(
                "val-w",
                d.value_width as i32,
                30,
                100,
                2,
                "px",
                p,
                |this, v| {
                    this.display.draft.value_width = v as u32;
                    this.display.sync_cell_width();
                },
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.cell_total"),
            t!("display.cell_total_desc"),
            div()
                .w(px(138.))
                .h(px(26.))
                .rounded(px(5.))
                .border_1()
                .border_color(p.border)
                .bg(p.surface_muted)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(format!("{cell_total} px")),
            p,
        ))
        .child(setting_row(
            t!("display.cell_height"),
            t!("display.cell_height_desc"),
            stepper_i32(
                "cell-h",
                d.cell_height as i32,
                12,
                30,
                1,
                "px",
                p,
                |this, v| this.display.draft.cell_height = v as u32,
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.h_gap"),
            t!("display.h_gap_desc"),
            stepper_i32(
                "h-gap",
                d.cell_gap_x as i32,
                0,
                20,
                1,
                "px",
                p,
                |this, v| this.display.draft.cell_gap_x = v as u32,
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.v_gap"),
            t!("display.v_gap_desc"),
            stepper_i32(
                "v-gap",
                d.cell_gap_y as i32,
                0,
                10,
                1,
                "px",
                p,
                |this, v| this.display.draft.cell_gap_y = v as u32,
                cx,
            ),
            p,
        ));

    // 4. 字体卡片
    let fonts = font_options();
    let current_font_label = fonts
        .iter()
        .find(|(val, _)| val == &d.font_family)
        .map(|(_, lbl)| lbl.clone())
        .unwrap_or_else(|| d.font_family.clone());

    let hover_bg = p.surface_hover;
    let mut font_card = card(p)
        .child(card_header(t!("display.font"), None, p))
        .child(setting_row(
            t!("display.font_family"),
            t!("display.font_family_desc"),
            div()
                .id("font-dropdown-trigger")
                .w(px(230.))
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
                .child(current_font_label)
                .child(svg_icon(
                    if app.display.font_dropdown_open {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    13.,
                    p.text_subtle,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.display.font_dropdown_open = !this.display.font_dropdown_open;
                    cx.notify();
                })),
            p,
        ));

    if app.display.font_dropdown_open {
        let mut menu = div()
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.surface_muted)
            .p_1()
            .flex()
            .flex_wrap()
            .gap_1();
        for (idx, (val, label)) in fonts.into_iter().enumerate() {
            let selected = val == d.font_family;
            let val_click = val.clone();
            let item_hover = p.surface_hover;
            menu = menu.child(
                div()
                    .id(("font-opt", idx))
                    .px_2()
                    .py(px(5.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_xs()
                    .bg(if selected { p.accent_soft } else { p.surface })
                    .text_color(if selected { p.accent } else { p.text })
                    .border_1()
                    .border_color(if selected { p.accent } else { p.border })
                    .hover(move |s| s.bg(item_hover))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.display.draft.font_family = val_click.clone();
                        this.display.font_dropdown_open = false;
                        cx.notify();
                    })),
            );
        }
        font_card = font_card.child(menu);
    }

    font_card = font_card.child(setting_row(
        t!("display.font_size"),
        t!("display.font_size_desc"),
        stepper_i32(
            "font-size",
            d.font_size as i32,
            8,
            20,
            1,
            "px",
            p,
            |this, v| this.display.draft.font_size = v as u32,
            cx,
        ),
        p,
    ));

    // 5. 颜色与告警阈值卡片
    let color_specs = [
        (
            0usize,
            t!("display.normal_text"),
            t!("display.normal_text_desc"),
            d.text_color.clone(),
            &app.display.text_color_input,
        ),
        (
            1usize,
            t!("display.label_color"),
            t!("display.label_color_desc"),
            d.label_color.clone(),
            &app.display.label_color_input,
        ),
        (
            2usize,
            t!("display.warn_color"),
            t!("display.warn_color_desc"),
            d.warn_color.clone(),
            &app.display.warn_color_input,
        ),
        (
            3usize,
            t!("display.danger_color"),
            t!("display.danger_color_desc"),
            d.danger_color.clone(),
            &app.display.danger_color_input,
        ),
    ];

    let mut color_card = card(p).child(card_header(t!("display.color_threshold"), None, p));

    for (slot, title, desc, hex_val, input_state) in color_specs {
        let mut presets = div().flex().items_center().gap_1();
        for (pi, preset) in COLOR_PRESETS.iter().enumerate() {
            let preset_str = *preset;
            let is_cur = hex_val.eq_ignore_ascii_case(preset_str);
            presets = presets.child(
                div()
                    .id(("color-preset", slot * 16 + pi))
                    .size(px(16.))
                    .rounded(px(4.))
                    .bg(parse_hex_color(preset_str))
                    .border_1()
                    .border_color(if is_cur { p.accent } else { p.border_strong })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.display.set_color_preset(slot, preset_str, cx);
                        cx.notify();
                    })),
            );
        }

        let ctrl = div()
            .flex()
            .items_center()
            .gap_2()
            .child(presets)
            .child(
                div()
                    .size(px(24.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(parse_hex_color(&hex_val)),
            )
            .child(
                div().w(px(96.)).child(styled_text_input(
                    ("display-color-in", slot),
                    input_state,
                    "#FFFFFF",
                    p,
                )),
            );

        color_card = color_card.child(setting_row(title, desc, ctrl, p));
    }

    let warn_max = d.danger_level.saturating_sub(1) as i32;
    let danger_min = (d.warn_level + 1).min(100) as i32;

    color_card = color_card
        .child(setting_row(
            t!("display.warn_threshold"),
            t!("display.warn_threshold_desc"),
            stepper_i32(
                "warn-level",
                d.warn_level as i32,
                0,
                warn_max,
                5,
                "%",
                p,
                |this, v| this.display.draft.warn_level = v as u32,
                cx,
            ),
            p,
        ))
        .child(setting_row(
            t!("display.danger_threshold"),
            t!("display.danger_threshold_desc"),
            stepper_i32(
                "danger-level",
                d.danger_level as i32,
                danger_min,
                100,
                5,
                "%",
                p,
                |this, v| this.display.draft.danger_level = v as u32,
                cx,
            ),
            p,
        ));

    let content = div()
        .max_w(px(760.))
        .flex()
        .flex_col()
        .gap_4()
        .child(pos_card)
        .child(offset_card)
        .child(layout_card)
        .child(font_card)
        .child(color_card);

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .id("display-scroll")
                .flex_1()
                .overflow_y_scroll()
                .pr_2()
                .pb_4()
                .child(content),
        )
}
