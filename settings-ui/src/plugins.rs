// =====================================================================
//  app/src/ui/plugins.rs
//  ---------------------------------------------------------------------
//  「插件配置」设置页（v2 / v3 插件）：
//    - v2 插件文字对齐（左对齐 / 居中 / 右对齐）
//    - 6 种插件配置项：
//        0 文本输入（支持中文 IME）
//        1 数字输入（文本框 + −/+ 步进）
//        2 下拉选择（options 机器值 + option_labels 译文）
//        3 目录选择（Windows 原生 IFileOpenDialog 后台线程弹出）
//        4 快捷键录入器（捕获 Ctrl/Shift/Alt/Win 组合键，Esc 取消）
//        5 复选框（"1" / "0"）
//    - 单项未保存黄点 + 脏计数 Save (N) + 撤销
// =====================================================================

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use gpui::{
    div, prelude::*, px, Context, Entity, FontWeight, IntoElement, KeyDownEvent, SharedString,
    Subscription,
};

use mateinfinity_core::ipc_types::{SafeConfigItem, SafePluginInfo, SettingsClient};
use mateinfinity_core::t;

use crate::icons::{self, svg_icon};
use crate::text_input::{EditableTextState, TextChanged};
use crate::theme::Palette;
use crate::widgets::{
    card, dirty_dot, pill_tag, primary_button, secondary_button, small_icon_button,
    styled_text_input, toggle_switch,
};
use crate::{SettingsApp, ToastKind};

type CfgKey = (String, String);

/// `CONFIG_KIND_URL_LIST`（kind=6）的单项结构。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct UrlListEntry {
    url: String,
    #[serde(default = "default_url_enabled")]
    enabled: bool,
}

fn default_url_enabled() -> bool {
    true
}

fn parse_url_list(raw: &str) -> Vec<UrlListEntry> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(list) = serde_json::from_str::<Vec<UrlListEntry>>(trimmed) {
        return list
            .into_iter()
            .filter(|item| !item.url.trim().is_empty())
            .collect();
    }
    // 兼容按换行/分号分隔的纯文本
    trimmed
        .lines()
        .flat_map(|line| line.split(';'))
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(|s| UrlListEntry {
            url: s.to_string(),
            enabled: true,
        })
        .collect()
}

fn serialize_url_list(items: &[UrlListEntry]) -> String {
    serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string())
}

/// 规范化用户输入：识别 B 站链接或裸 BV 号，去冗余查询参数，保持可读与可去重。
fn normalize_playlist_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // 提取 BV 号（固定前缀 BV + 10 位字母数字）
    if let Some(bv) = extract_bvid_str(trimmed) {
        return format!("https://www.bilibili.com/video/{bv}/");
    }
    trimmed.to_string()
}

fn extract_bvid_str(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if i + 12 <= bytes.len() && bytes[i] == b'B' && bytes[i + 1] == b'V' {
            let cand = &s[i..i + 12];
            if cand[2..].bytes().all(|b| b.is_ascii_alphanumeric()) {
                let after_ok = i + 12 == bytes.len()
                    || !bytes[i + 12].is_ascii_alphanumeric();
                if after_ok {
                    return Some(cand.to_string());
                }
            }
        }
    }
    None
}

pub struct PluginsPage {
    pub plugins: Vec<SafePluginInfo>,
    pub saved_configs: HashMap<String, HashMap<String, String>>,
    pub drafts: HashMap<CfgKey, String>,
    pub saved_alignments: HashMap<String, String>,
    pub align_drafts: HashMap<String, String>,
    pub text_inputs: HashMap<CfgKey, Entity<EditableTextState>>,
    pub url_list_inputs: HashMap<CfgKey, Entity<EditableTextState>>,
    pub open_select: Option<CfgKey>,
    pub recording_key: Option<CfgKey>,
    _subscriptions: Vec<Subscription>,
}

impl PluginsPage {
    pub fn load(ctx: &Arc<SettingsClient>, cx: &mut Context<SettingsApp>) -> Self {
        let plugins: Vec<SafePluginInfo> = ctx
            .get_plugins_localized()
            .into_iter()
            .filter(|p| p.abi_version >= 2)
            .collect();
        let saved_configs = ctx.get_plugin_configs();
        let saved_alignments = ctx.get_plugin_alignments();

        let mut page = Self {
            plugins,
            saved_configs,
            drafts: HashMap::new(),
            saved_alignments,
            align_drafts: HashMap::new(),
            text_inputs: HashMap::new(),
            url_list_inputs: HashMap::new(),
            open_select: None,
            recording_key: None,
            _subscriptions: Vec::new(),
        };
        page.ensure_text_inputs(cx);
        page
    }

    /// 为所有 kind=0（文本）、kind=1（数字）与 kind=6（URL 列表新增输入框）创建 `EditableTextState`。
    fn ensure_text_inputs(&mut self, cx: &mut Context<SettingsApp>) {
        let mut to_create: Vec<(CfgKey, String)> = Vec::new();
        let mut to_create_url: Vec<CfgKey> = Vec::new();
        for p in &self.plugins {
            for item in &p.config_items {
                let key = (p.id.clone(), item.key.clone());
                if item.kind == 0 || item.kind == 1 {
                    if !self.text_inputs.contains_key(&key) {
                        let initial = self.get_value(&p.id, item);
                        to_create.push((key, initial));
                    }
                } else if item.kind == 6 && !self.url_list_inputs.contains_key(&key) {
                    to_create_url.push(key);
                }
            }
        }

        for (key, initial) in to_create {
            let init_val = initial.clone();
            let entity = cx.new(move |cx| {
                let mut st = EditableTextState::new(cx);
                st.emplace(&init_val, cx);
                st
            });
            let sub_key = key.clone();
            let sub = cx.subscribe(&entity, move |this, ent, _: &TextChanged, cx| {
                let val = ent.read(cx).as_str().to_string();
                this.plugins.drafts.insert(sub_key.clone(), val);
                cx.notify();
            });
            self.text_inputs.insert(key, entity);
            self._subscriptions.push(sub);
        }

        for key in to_create_url {
            let entity = cx.new(EditableTextState::new);
            let sub = cx.subscribe(&entity, move |_, _, _: &TextChanged, cx| {
                cx.notify();
            });
            self.url_list_inputs.insert(key, entity);
            self._subscriptions.push(sub);
        }
    }

    pub fn refresh_localized(&mut self, ctx: &Arc<SettingsClient>, cx: &mut Context<SettingsApp>) {
        self.plugins = ctx
            .get_plugins_localized()
            .into_iter()
            .filter(|p| p.abi_version >= 2)
            .collect();
        self.ensure_text_inputs(cx);
    }

    pub fn saved_value(&self, plugin_id: &str, item: &SafeConfigItem) -> String {
        self.saved_configs
            .get(plugin_id)
            .and_then(|m| m.get(&item.key))
            .cloned()
            .unwrap_or_else(|| item.default_value.clone())
    }

    pub fn get_value(&self, plugin_id: &str, item: &SafeConfigItem) -> String {
        self.drafts
            .get(&(plugin_id.to_string(), item.key.clone()))
            .cloned()
            .unwrap_or_else(|| self.saved_value(plugin_id, item))
    }

    pub fn set_draft(&mut self, plugin_id: String, key: String, value: String) {
        self.drafts.insert((plugin_id, key), value);
    }

    pub fn is_item_dirty(&self, plugin_id: &str, item: &SafeConfigItem) -> bool {
        self.get_value(plugin_id, item) != self.saved_value(plugin_id, item)
    }

    pub fn saved_align(&self, plugin_id: &str) -> String {
        self.saved_alignments
            .get(plugin_id)
            .cloned()
            .unwrap_or_else(|| "center".to_string())
    }

    pub fn get_align(&self, plugin_id: &str) -> String {
        self.align_drafts
            .get(plugin_id)
            .cloned()
            .unwrap_or_else(|| self.saved_align(plugin_id))
    }

    pub fn is_align_dirty(&self, plugin_id: &str) -> bool {
        self.get_align(plugin_id) != self.saved_align(plugin_id)
    }

    pub fn dirty_count(&self) -> usize {
        let mut count = 0;
        for p in &self.plugins {
            if p.abi_version == 2 && self.is_align_dirty(&p.id) {
                count += 1;
            }
            for item in &p.config_items {
                if self.is_item_dirty(&p.id, item) {
                    count += 1;
                }
            }
        }
        count
    }

    pub fn undo(&mut self, cx: &mut Context<SettingsApp>) {
        self.drafts.clear();
        self.align_drafts.clear();
        self.recording_key = None;
        self.open_select = None;
        // 同步还原文本/数字输入框显示值并清空 URL 列表临时输入框
        for p in &self.plugins {
            for item in &p.config_items {
                let k = (p.id.clone(), item.key.clone());
                if let Some(ent) = self.text_inputs.get(&k) {
                    let saved = self.saved_value(&p.id, item);
                    ent.update(cx, |s, cx| s.emplace(&saved, cx));
                }
                if let Some(ent) = self.url_list_inputs.get(&k) {
                    ent.update(cx, |s, cx| s.emplace("", cx));
                }
            }
        }
    }

    /// 批量保存所有脏项，返回 `(成功数, 失败数)`。
    pub fn save_all(&mut self, ctx: &Arc<SettingsClient>) -> (usize, usize) {
        let mut align_tasks: Vec<(String, String)> = Vec::new();
        let mut cfg_tasks: Vec<(String, String, String)> = Vec::new();

        for p in &self.plugins {
            if p.abi_version == 2 && self.is_align_dirty(&p.id) {
                align_tasks.push((p.id.clone(), self.get_align(&p.id)));
            }
            for item in &p.config_items {
                let v = self.get_value(&p.id, item);
                if self.is_item_dirty(&p.id, item) {
                    cfg_tasks.push((p.id.clone(), item.key.clone(), v));
                }
            }
        }

        let mut success = 0usize;
        let mut fail = 0usize;

        for (pid, align) in align_tasks {
            match ctx.set_plugin_alignment(&pid, &align) {
                Ok(()) => {
                    self.saved_alignments.insert(pid.clone(), align);
                    self.align_drafts.remove(&pid);
                    success += 1;
                }
                Err(_) => fail += 1,
            }
        }

        for (pid, key, val) in cfg_tasks {
            match ctx.set_plugin_config(&pid, &key, &val) {
                Ok(()) => {
                    self.saved_configs
                        .entry(pid.clone())
                        .or_default()
                        .insert(key.clone(), val);
                    self.drafts.remove(&(pid, key));
                    success += 1;
                }
                Err(_) => fail += 1,
            }
        }

        self.recording_key = None;
        self.open_select = None;
        (success, fail)
    }

    /// 快捷键录入模式处理按键事件；返回 true 表示事件已被消费。
    pub fn handle_key_down(&mut self, event: &KeyDownEvent) -> bool {
        let Some(rec_key) = self.recording_key.clone() else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.recording_key = None;
            return true;
        }
        if let Some(formatted) = format_gpui_hotkey(event) {
            self.drafts.insert(rec_key, formatted);
            self.recording_key = None;
            return true;
        }
        false
    }
}

/// 将 GPUI `KeyDownEvent` 格式化为与原前端一致的快捷键字符串（如 `Ctrl+Shift+V`）。
fn format_gpui_hotkey(event: &KeyDownEvent) -> Option<String> {
    let m = &event.keystroke.modifiers;
    let mut mods: Vec<&'static str> = Vec::new();
    if m.control {
        mods.push("Ctrl");
    }
    if m.shift {
        mods.push("Shift");
    }
    if m.alt {
        mods.push("Alt");
    }
    if m.platform {
        mods.push("Win");
    }
    if mods.is_empty() {
        return None;
    }

    let raw = event.keystroke.key.as_str();
    let key_name: String = if raw.len() == 1 && raw.chars().all(|c| c.is_ascii_alphabetic()) {
        raw.to_ascii_uppercase()
    } else {
        match raw.to_ascii_lowercase().as_str() {
            "up" => "Up".into(),
            "down" => "Down".into(),
            "left" => "Left".into(),
            "right" => "Right".into(),
            "space" | " " => "Space".into(),
            "enter" => "Enter".into(),
            "escape" => "Esc".into(),
            "tab" => "Tab".into(),
            k if k.starts_with('f')
                && k[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
            {
                k.to_ascii_uppercase()
            }
            _ => return None,
        }
    };

    let mut parts: Vec<String> = mods.into_iter().map(str::to_string).collect();
    parts.push(key_name);
    Some(parts.join("+"))
}

fn input_tags(plugin: &SafePluginInfo) -> Vec<String> {
    if plugin.abi_version != 3 || plugin.input_mask == 0 {
        return Vec::new();
    }
    let mut tags = Vec::new();
    if plugin.input_mask & 1 != 0 {
        tags.push(t!("tags.keyboard_hook"));
    }
    if plugin.input_mask & 2 != 0 {
        tags.push(t!("tags.clipboard"));
    }
    tags
}

pub fn render_plugins_page(
    app: &SettingsApp,
    p: &Palette,
    cx: &mut Context<SettingsApp>,
) -> impl IntoElement {
    let page = &app.plugins;
    let dirty_count = page.dirty_count();
    let dirty = dirty_count > 0;
    let save_label = if dirty_count > 0 {
        format!("{} ({})", t!("common.save"), dirty_count)
    } else {
        t!("common.save")
    };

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
                        .child(t!("plugins.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(t!("plugins.subtitle")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    secondary_button("plugins-undo", t!("common.undo"), dirty, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.plugins.dirty_count() > 0 {
                                this.plugins.undo(cx);
                                this.show_toast(ToastKind::Info, t!("toast.undone"), cx);
                            }
                        }),
                    ),
                )
                .child(
                    primary_button("plugins-save", save_label, dirty, p).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.plugins.dirty_count() == 0 {
                                return;
                            }
                            let (success, fail) = this.plugins.save_all(&this.ctx);
                            if fail == 0 {
                                this.show_toast(
                                    ToastKind::Success,
                                    t!("toast.plugins_saved", success),
                                    cx,
                                );
                            } else if success == 0 {
                                this.show_toast(
                                    ToastKind::Error,
                                    t!("toast.plugins_save_failed", fail),
                                    cx,
                                );
                            } else {
                                this.show_toast(
                                    ToastKind::Warning,
                                    t!("toast.plugins_partial", success, fail),
                                    cx,
                                );
                            }
                        },
                    )),
                ),
        );

    let mut body = div().flex().flex_col().gap_4();

    if page.plugins.is_empty() {
        body = body.child(
            card(p).items_center().justify_center().py_12().child(
                div()
                    .text_sm()
                    .text_color(p.text_subtle)
                    .child(t!("plugins.no_configurable")),
            ),
        );
    } else {
        for plugin in &page.plugins {
            let mut head_left = div().flex().items_center().flex_wrap().gap_2().child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(plugin.name.clone()),
            );
            for tag in input_tags(plugin) {
                head_left = head_left.child(pill_tag(tag, p.warn_soft, p.warn_text));
            }
            head_left = head_left.child(pill_tag(
                format!("v{}", plugin.version),
                p.info_soft,
                p.info_text,
            ));

            let mut plugin_card = card(p).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .pb_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(head_left)
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_subtle)
                            .child(plugin.description.clone()),
                    ),
            );

            // v2 插件文字对齐
            if plugin.abi_version == 2 {
                let cur_align = page.get_align(&plugin.id);
                let align_dirty = page.is_align_dirty(&plugin.id);
                let align_opts = [
                    ("left", t!("plugins.align_left")),
                    ("center", t!("plugins.align_center")),
                    ("right", t!("plugins.align_right")),
                ];

                let mut radio = div()
                    .flex()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border_strong)
                    .overflow_hidden();

                for (i, (val, label)) in align_opts.into_iter().enumerate() {
                    let active = cur_align == val;
                    let pid = plugin.id.clone();
                    let v_str = val.to_string();
                    let mut seg = div()
                        .id(SharedString::from(format!("align-seg:{}:{val}", plugin.id)))
                        .px_3()
                        .py(px(4.))
                        .text_xs()
                        .cursor_pointer()
                        .bg(if active { p.accent } else { p.surface })
                        .text_color(if active { p.accent_text } else { p.text })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.plugins.align_drafts.insert(pid.clone(), v_str.clone());
                            cx.notify();
                        }));
                    if i > 0 {
                        seg = seg.border_l_1().border_color(p.border_strong);
                    }
                    radio = radio.child(seg);
                }

                let mut lbl_row = div().flex().items_center().gap_2().child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(t!("plugins.text_align")),
                );
                if align_dirty {
                    lbl_row = lbl_row.child(dirty_dot(p));
                }

                plugin_card = plugin_card.child(
                    div()
                        .px_2()
                        .py_2()
                        .rounded(px(6.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(radio),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_subtle)
                                .child(t!("plugins.align_desc")),
                        ),
                );
            }

            // 插件配置项列表
            for item in &plugin.config_items {
                let k = (plugin.id.clone(), item.key.clone());
                let cur_val = page.get_value(&plugin.id, item);
                let item_dirty = page.is_item_dirty(&plugin.id, item);
                let id_str = format!("{}${}", plugin.id, item.key);

                let mut lbl_row = div().flex().items_center().gap_2().child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(item.label.clone()),
                );
                if item_dirty {
                    lbl_row = lbl_row.child(dirty_dot(p));
                }

                let mut row_box = div()
                    .px_2()
                    .py_2()
                    .rounded(px(6.))
                    .flex()
                    .flex_col()
                    .gap_1();

                match item.kind {
                    // kind=0 文本
                    0 => {
                        let ctrl = if let Some(ent) = page.text_inputs.get(&k) {
                            div()
                                .w(px(280.))
                                .child(styled_text_input(
                                    SharedString::from(format!("cfg-txt:{id_str}")),
                                    ent,
                                    item.default_value.clone(),
                                    p,
                                    cx,
                                ))
                        } else {
                            div().w(px(280.))
                        };
                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(ctrl),
                        );
                    }
                    // kind=1 数字（输入框 + -/+ 按钮）
                    1 => {
                        let num_val = cur_val.trim().parse::<i64>().unwrap_or(0);
                        let pid_m = plugin.id.clone();
                        let key_m = item.key.clone();
                        let pid_p = plugin.id.clone();
                        let key_p = item.key.clone();
                        let ctrl = div()
                            .w(px(280.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("cfg-num-m:{id_str}")),
                                    icons::MINUS,
                                    true,
                                    p,
                                )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = (num_val - 1).to_string();
                                        let kk = (pid_m.clone(), key_m.clone());
                                        this.plugins.drafts.insert(kk.clone(), next.clone());
                                        if let Some(ent) = this.plugins.text_inputs.get(&kk) {
                                            ent.update(cx, |s, cx| s.emplace(&next, cx));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(if let Some(ent) = page.text_inputs.get(&k) {
                                div().w(px(140.)).child(styled_text_input(
                                    SharedString::from(format!("cfg-num-in:{id_str}")),
                                    ent,
                                    item.default_value.clone(),
                                    p,
                                    cx,
                                ))
                            } else {
                                div().w(px(140.))
                            })
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("cfg-num-p:{id_str}")),
                                    icons::PLUS,
                                    true,
                                    p,
                                )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = (num_val + 1).to_string();
                                        let kk = (pid_p.clone(), key_p.clone());
                                        this.plugins.drafts.insert(kk.clone(), next.clone());
                                        if let Some(ent) = this.plugins.text_inputs.get(&kk) {
                                            ent.update(cx, |s, cx| s.emplace(&next, cx));
                                        }
                                        cx.notify();
                                    })),
                            );
                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(ctrl),
                        );
                    }
                    // kind=2 下拉选择
                    2 => {
                        let is_open = page.open_select.as_ref() == Some(&k);
                        let current_label = item
                            .options
                            .iter()
                            .enumerate()
                            .find(|(_, o)| **o == cur_val)
                            .map(|(i, o)| {
                                item.option_labels
                                    .get(i)
                                    .filter(|l| !l.is_empty())
                                    .cloned()
                                    .unwrap_or_else(|| o.clone())
                            })
                            .unwrap_or_else(|| cur_val.clone());

                        let toggle_k = k.clone();
                        let hover_bg = p.surface_hover;
                        let trigger = div()
                            .id(SharedString::from(format!("cfg-sel-trig:{id_str}")))
                            .w(px(280.))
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
                            .child(current_label)
                            .child(svg_icon(
                                if is_open {
                                    icons::CHEVRON_UP
                                } else {
                                    icons::CHEVRON_DOWN
                                },
                                13.,
                                p.text_subtle,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.plugins.open_select.as_ref() == Some(&toggle_k) {
                                    this.plugins.open_select = None;
                                } else {
                                    this.plugins.open_select = Some(toggle_k.clone());
                                }
                                cx.notify();
                            }));

                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(trigger),
                        );

                        if is_open {
                            let mut opts_box = div()
                                .mt_1()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border_strong)
                                .bg(p.surface_muted)
                                .flex()
                                .flex_wrap()
                                .gap_1();
                            for (oi, opt_val) in item.options.iter().enumerate() {
                                let opt_label = item
                                    .option_labels
                                    .get(oi)
                                    .filter(|l| !l.is_empty())
                                    .cloned()
                                    .unwrap_or_else(|| opt_val.clone());
                                let selected = *opt_val == cur_val;
                                let pid_c = plugin.id.clone();
                                let key_c = item.key.clone();
                                let val_c = opt_val.clone();
                                let item_hover = p.surface_hover;
                                opts_box = opts_box.child(
                                    div()
                                        .id(SharedString::from(format!("cfg-sel-opt:{id_str}:{oi}")))
                                        .px_3()
                                        .py(px(4.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .text_xs()
                                        .border_1()
                                        .border_color(if selected { p.accent } else { p.border })
                                        .bg(if selected { p.accent_soft } else { p.surface })
                                        .text_color(if selected { p.accent } else { p.text })
                                        .hover(move |s| s.bg(item_hover))
                                        .child(opt_label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.plugins.set_draft(
                                                pid_c.clone(),
                                                key_c.clone(),
                                                val_c.clone(),
                                            );
                                            this.plugins.open_select = None;
                                            cx.notify();
                                        })),
                                );
                            }
                            row_box = row_box.child(opts_box);
                        }
                    }
                    // kind=3 目录选择器（后台 STA 线程弹出原生 IFileOpenDialog）
                    3 => {
                        let pid_d = plugin.id.clone();
                        let key_d = item.key.clone();
                        let init_dir = cur_val.clone();
                        let display_text = if cur_val.is_empty() {
                            if item.default_value.is_empty() {
                                t!("plugins.dir_placeholder")
                            } else {
                                item.default_value.clone()
                            }
                        } else {
                            cur_val.clone()
                        };
                        let is_placeholder = cur_val.is_empty();

                        let ctrl = div()
                            .w(px(280.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(28.))
                                    .px_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .bg(p.input_bg)
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(if is_placeholder {
                                        p.text_subtle
                                    } else {
                                        p.text
                                    })
                                    .child(display_text),
                            )
                            .child(
                                small_icon_button(
                                    SharedString::from(format!("cfg-dir-btn:{id_str}")),
                                    icons::FOLDER,
                                    true,
                                    p,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let pid = pid_d.clone();
                                    let key = key_d.clone();
                                    let initial = init_dir.clone();
                                    let title = t!("plugins.select_dir");
                                    cx.spawn(async move |weak, cx| {
                                        let picked = cx
                                            .background_spawn(async move {
                                                mateinfinity_core::dialogs::pick_directory(
                                                    &title,
                                                    Some(initial.as_str()),
                                                )
                                            })
                                            .await;
                                        if let Some(dir) = picked {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.plugins.set_draft(pid, key, dir);
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .detach();
                                })),
                            );
                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(ctrl),
                        );
                    }
                    // kind=4 快捷键录入器
                    4 => {
                        let recording = page.recording_key.as_ref() == Some(&k);
                        let rec_k = k.clone();
                        let text = if recording {
                            t!("plugins.hotkey_placeholder")
                        } else {
                            cur_val.clone()
                        };
                        let mut ctrl = div()
                            .w(px(280.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("cfg-hk:{id_str}")))
                                    .flex_1()
                                    .h(px(28.))
                                    .px_3()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if recording {
                                        p.warn
                                    } else {
                                        p.border_strong
                                    })
                                    .bg(if recording { p.warn_soft } else { p.input_bg })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(if recording { p.warn_text } else { p.text })
                                    .child(text)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.plugins.recording_key = Some(rec_k.clone());
                                        cx.notify();
                                    })),
                            );
                        if recording {
                            ctrl = ctrl.child(
                                secondary_button(
                                    SharedString::from(format!("cfg-hk-cancel:{id_str}")),
                                    t!("common.cancel"),
                                    true,
                                    p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.plugins.recording_key = None;
                                    cx.notify();
                                })),
                            );
                        }
                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(ctrl),
                        );
                    }
                    // kind=5 复选框（开关）
                    5 => {
                        let checked = cur_val == "1";
                        let pid_b = plugin.id.clone();
                        let key_b = item.key.clone();
                        row_box = row_box.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_4()
                                .child(lbl_row)
                                .child(
                                    toggle_switch(
                                        SharedString::from(format!("cfg-bool:{id_str}")),
                                        checked,
                                        p,
                                    )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let next = if checked { "0" } else { "1" };
                                            this.plugins.set_draft(
                                                pid_b.clone(),
                                                key_b.clone(),
                                                next.to_string(),
                                            );
                                            cx.notify();
                                        })),
                                ),
                        );
                    }
                    // kind=6 播放列表 / URL 列表管理（可单条启用开关、添加与删除）
                    6 => {
                        let entries = parse_url_list(&cur_val);
                        let mut add_bar = div().w_full().flex().items_center().gap_2();
                        if let Some(ent) = page.url_list_inputs.get(&k) {
                            let ent_clone = ent.clone();
                            let pid_add = plugin.id.clone();
                            let key_add = item.key.clone();
                            let entries_add = entries.clone();
                            add_bar = add_bar
                                .child(div().flex_1().min_w_0().child(styled_text_input(
                                    SharedString::from(format!("cfg-urllist-in:{id_str}")),
                                    ent,
                                    t!("plugins.url_list_placeholder"),
                                    p,
                                    cx,
                                )))
                                .child(
                                    primary_button(
                                        SharedString::from(format!("cfg-urllist-add:{id_str}")),
                                        t!("plugins.url_list_add"),
                                        true,
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let raw = ent_clone.read(cx).as_str().to_string();
                                        let normalized = normalize_playlist_url(&raw);
                                        if normalized.is_empty() {
                                            return;
                                        }
                                        let mut list = entries_add.clone();
                                        if list
                                            .iter()
                                            .any(|e| e.url.eq_ignore_ascii_case(&normalized))
                                        {
                                            this.show_toast(
                                                ToastKind::Info,
                                                t!("plugins.url_list_exists"),
                                                cx,
                                            );
                                            return;
                                        }
                                        list.push(UrlListEntry {
                                            url: normalized,
                                            enabled: true,
                                        });
                                        this.plugins.set_draft(
                                            pid_add.clone(),
                                            key_add.clone(),
                                            serialize_url_list(&list),
                                        );
                                        ent_clone.update(cx, |s, cx| s.emplace("", cx));
                                        cx.notify();
                                    })),
                                );
                        }

                        let mut list_box = div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .mt_1()
                            .child(add_bar);

                        if entries.is_empty() {
                            list_box = list_box.child(
                                div()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.surface_muted)
                                    .text_xs()
                                    .text_color(p.text_subtle)
                                    .child(t!("plugins.url_list_empty")),
                            );
                        } else {
                            let mut items_col = div().w_full().flex().flex_col().gap(px(6.));
                            for (idx, entry) in entries.iter().enumerate() {
                                let pid_t = plugin.id.clone();
                                let key_t = item.key.clone();
                                let entries_t = entries.clone();
                                let checked = entry.enabled;

                                let pid_del = plugin.id.clone();
                                let key_del = item.key.clone();
                                let entries_del = entries.clone();

                                let row = div()
                                    .w_full()
                                    .px_3()
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.surface_muted)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(if checked {
                                                p.text
                                            } else {
                                                p.text_subtle
                                            })
                                            .child(entry.url.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .flex_shrink_0()
                                            .child(
                                                toggle_switch(
                                                    SharedString::from(format!(
                                                        "cfg-url-tog:{id_str}:{idx}"
                                                    )),
                                                    checked,
                                                    p,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let mut next = entries_t.clone();
                                                    if let Some(it) = next.get_mut(idx) {
                                                        it.enabled = !checked;
                                                    }
                                                    this.plugins.set_draft(
                                                        pid_t.clone(),
                                                        key_t.clone(),
                                                        serialize_url_list(&next),
                                                    );
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                small_icon_button(
                                                    SharedString::from(format!(
                                                        "cfg-url-del:{id_str}:{idx}"
                                                    )),
                                                    icons::TRASH,
                                                    true,
                                                    p,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let mut next = entries_del.clone();
                                                    if idx < next.len() {
                                                        next.remove(idx);
                                                    }
                                                    this.plugins.set_draft(
                                                        pid_del.clone(),
                                                        key_del.clone(),
                                                        serialize_url_list(&next),
                                                    );
                                                    cx.notify();
                                                })),
                                            ),
                                    );
                                items_col = items_col.child(row);
                            }
                            list_box = list_box.child(items_col);
                        }

                        row_box = row_box.child(lbl_row).child(list_box);
                    }
                    _ => {}
                }

                if !item.description.is_empty() {
                    row_box = row_box.child(
                        div()
                            .text_xs()
                            .text_color(p.text_subtle)
                            .child(item.description.clone()),
                    );
                }

                plugin_card = plugin_card.child(row_box);
            }

            if plugin.config_items.is_empty() {
                plugin_card = plugin_card.child(
                    div()
                        .text_xs()
                        .text_color(p.text_subtle)
                        .child(t!("plugins.no_configs")),
                );
            }

            body = body.child(plugin_card);
        }
    }

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .id("plugins-scroll")
                .flex_1()
                .overflow_y_scroll()
                .pr_2()
                .pb_4()
                .child(body),
        )
}
