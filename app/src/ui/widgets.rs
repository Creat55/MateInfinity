// =====================================================================
//  app/src/ui/widgets.rs
//  ---------------------------------------------------------------------
//  基于 GPUI-CE 0.3.0 的轻量级通用桌面控件原语：
//  卡片、按钮、标签、复选框、开关、分段单选、数值步进器、输入框、下拉选择器。
// =====================================================================

use gpui::{
    div, prelude::*, px, rgb, rgb_to_hsla, Div, ElementId, Entity, FontWeight, Rgba, SharedString,
    Stateful,
};
use gpui_ce_elements::editable_text::{text_input, EditableTextState};

use super::theme::Palette;

/// 通用卡片容器。
pub fn card(p: &Palette) -> Div {
    div()
        .w_full()
        .rounded(px(10.))
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
}

/// 卡片标题栏（可选右侧副说明）。
pub fn card_header(title: impl Into<SharedString>, extra: Option<String>, p: &Palette) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .justify_between()
        .pb_2()
        .border_b_1()
        .border_color(p.border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(title.into()),
        );
    if let Some(ex) = extra {
        row = row.child(div().text_xs().text_color(p.text_subtle).child(ex));
    }
    row
}

/// 主操作按钮（绿色强调）。
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &Palette,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px_3()
        .py(px(6.))
        .rounded(px(6.))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into());

    if enabled {
        let hover_bg = p.accent_hover;
        base.bg(p.accent)
            .text_color(p.accent_text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
    } else {
        base.bg(p.surface_muted)
            .text_color(p.text_subtle)
            .border_1()
            .border_color(p.border)
    }
}

/// 次要操作按钮（带边框）。
pub fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &Palette,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px_3()
        .py(px(6.))
        .rounded(px(6.))
        .text_sm()
        .border_1()
        .border_color(p.border_strong)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into());

    if enabled {
        let hover_bg = p.surface_hover;
        base.bg(p.surface)
            .text_color(p.text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
    } else {
        base.bg(p.surface_muted)
            .text_color(p.text_subtle)
            .border_color(p.border)
    }
}

/// 紧凑图标/文字小按钮（用于 ↑/↓ 排序、-/+ 步进等）。
pub fn small_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &Palette,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(26.))
        .min_w(px(26.))
        .px_2()
        .rounded(px(5.))
        .text_xs()
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .child(label.into());

    if enabled {
        let hover_bg = p.surface_hover;
        base.bg(p.surface)
            .border_color(p.border_strong)
            .text_color(p.text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
    } else {
        base.bg(p.surface_muted)
            .border_color(p.border)
            .text_color(p.text_subtle)
    }
}

/// 胶囊标签（版本号、权限标注、许可标注等）。
pub fn pill_tag(label: impl Into<SharedString>, bg: Rgba, fg: Rgba) -> Div {
    div()
        .px_2()
        .py(px(2.))
        .rounded(px(999.))
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

/// 胶囊开关（Switch）。
pub fn toggle_switch(id: impl Into<ElementId>, checked: bool, p: &Palette) -> Stateful<Div> {
    let track_bg = if checked { p.accent } else { p.border_strong };
    let knob_bg = rgb(0xffffff);

    div()
        .id(id)
        .w(px(40.))
        .h(px(22.))
        .p(px(2.))
        .rounded(px(999.))
        .bg(track_bg)
        .cursor_pointer()
        .flex()
        .items_center()
        .when(checked, |d| d.justify_end())
        .when(!checked, |d| d.justify_start())
        .child(div().size(px(18.)).rounded(px(999.)).bg(knob_bg))
}

/// 复选框视觉元素（不含事件，由调用方挂 `.on_click`）。
pub fn checkbox_row(
    id: impl Into<ElementId>,
    checked: bool,
    title: impl Into<SharedString>,
    desc: Option<String>,
    p: &Palette,
) -> Stateful<Div> {
    let hover_bg = p.surface_hover;
    let box_el = if checked {
        div()
            .size(px(16.))
            .rounded(px(4.))
            .bg(p.accent)
            .text_color(p.accent_text)
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child("✓")
    } else {
        div()
            .size(px(16.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.input_bg)
    };

    let mut text_col = div().flex().flex_col().gap(px(2.)).flex_1().min_w_0().child(
        div()
            .text_sm()
            .text_color(p.text)
            .child(title.into()),
    );
    if let Some(d) = desc.filter(|s| !s.is_empty()) {
        text_col = text_col.child(div().text_xs().text_color(p.text_subtle).child(d));
    }

    div()
        .id(id)
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_start()
        .gap_2()
        .child(div().pt(px(2.)).child(box_el))
        .child(text_col)
}

/// 单行文本输入框（封装 `gpui_ce_elements::editable_text::text_input`，原生支持 IME/中文/剪贴板/选区）。
pub fn styled_text_input(
    id: impl Into<ElementId>,
    state: &Entity<EditableTextState>,
    placeholder: impl Into<SharedString>,
    p: &Palette,
) -> impl IntoElement {
    text_input(id)
        .state(state.downgrade())
        .placeholder(placeholder.into())
        .placeholder_color(p.text_subtle)
        .caret_color(rgb_to_hsla(p.text))
        .caret_blink_interval_500ms()
        .w_full()
        .min_h(px(28.))
        .max_h(px(28.))
        .whitespace_nowrap()
        .px_2()
        .py(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(p.border_strong)
        .bg(p.input_bg)
        .text_sm()
        .text_color(p.text)
}

/// 未保存提示小黄点。
pub fn dirty_dot(p: &Palette) -> Div {
    div().size(px(6.)).rounded(px(999.)).bg(p.warn)
}
