// =====================================================================
//  app/src/ui/metrics.rs
//  ---------------------------------------------------------------------
//  「指标开关」设置页：
//    - 插件加载错误告警提示条
//    - 2 列插件卡片网格（名称、版本、作者、描述、v3 权限标签、指标复选框）
//    - 已启用指标的左右显示顺序调整（↑ / ↓）
//    - 脏检查 + 保存 / 撤销
// =====================================================================

use std::sync::Arc;

use gpui::{div, prelude::*, px, Context, FontWeight, IntoElement, SharedString};
use indexmap::IndexMap;

use crate::config::MetricEnabledState;
use crate::monitor::plugin_manager::plugin_handle::SafePluginInfo;
use crate::state::AppContext;
use crate::t;

use super::theme::Palette;
use super::widgets::{card, card_header, checkbox_row, pill_tag, primary_button, secondary_button, small_button};
use super::{SettingsApp, ToastKind};

pub struct MetricsPage {
    pub plugins: Vec<SafePluginInfo>,
    pub saved_metrics: IndexMap<String, bool>,
    pub draft_metrics: IndexMap<String, bool>,
    pub load_errors: Vec<String>,
}

impl MetricsPage {
    pub fn load(ctx: &Arc<AppContext>) -> Self {
        let plugins = ctx.get_plugins_localized();
        let saved_metrics = ctx.get_metrics();
        let draft_metrics = saved_metrics.clone();
        let load_errors = ctx.get_plugin_load_errors();
        Self {
            plugins,
            saved_metrics,
            draft_metrics,
            load_errors,
        }
    }

    /// 语言切换或错误变化时重新拉取本地化插件描述与错误列表（保留用户未保存的草稿）。
    pub fn refresh_localized(&mut self, ctx: &Arc<AppContext>) {
        self.plugins = ctx.get_plugins_localized();
        self.load_errors = ctx.get_plugin_load_errors();
    }

    pub fn is_dirty(&self) -> bool {
        if self.saved_metrics.len() != self.draft_metrics.len() {
            return true;
        }
        self.saved_metrics
            .iter()
            .zip(self.draft_metrics.iter())
            .any(|((k1, v1), (k2, v2))| k1 != k2 || v1 != v2)
    }

    pub fn is_enabled(&self, key: &str) -> bool {
        self.draft_metrics.get(key).copied().unwrap_or(false)
    }

    /// 返回所有已启用指标的有序 key 列表。
    pub fn enabled_order(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .draft_metrics
            .iter()
            .filter_map(|(k, &v)| if v { Some(k.clone()) } else { None })
            .collect();
        // 兜底补充插件里有但草稿里暂未写入的项（理论上初始化时已合并）
        for p in &self.plugins {
            for m in &p.metrics {
                let k = MetricEnabledState::to_metric_key(&p.id, &m.id);
                if self.is_enabled(&k) && !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        keys
    }

    pub fn toggle_metric(&mut self, key: String) {
        let next = !self.is_enabled(&key);
        if next {
            // 开启时插入到末尾（或原位更新）
            self.draft_metrics.insert(key, true);
            self.normalize_order();
        } else {
            self.draft_metrics.insert(key, false);
            self.normalize_order();
        }
    }

    pub fn move_enabled(&mut self, key: &str, delta: isize) {
        let mut order = self.enabled_order();
        let Some(idx) = order.iter().position(|k| k == key) else {
            return;
        };
        let target = idx as isize + delta;
        if target < 0 || target >= order.len() as isize {
            return;
        }
        order.swap(idx, target as usize);
        self.rebuild_from_order(&order);
    }

    fn normalize_order(&mut self) {
        let order = self.enabled_order();
        self.rebuild_from_order(&order);
    }

    /// 按「已启用项（用户排序）→ 未启用项」重建 IndexMap（与渲染顺序语义完全一致）。
    fn rebuild_from_order(&mut self, enabled_order: &[String]) {
        let mut rebuilt = IndexMap::new();
        for k in enabled_order {
            rebuilt.insert(k.clone(), true);
        }
        for (k, &v) in &self.draft_metrics {
            if !v && !rebuilt.contains_key(k) {
                rebuilt.insert(k.clone(), false);
            }
        }
        for p in &self.plugins {
            for m in &p.metrics {
                let k = MetricEnabledState::to_metric_key(&p.id, &m.id);
                if !rebuilt.contains_key(&k) {
                    rebuilt.insert(k, false);
                }
            }
        }
        self.draft_metrics = rebuilt;
    }

    pub fn metric_display_name(&self, key: &str) -> String {
        if let Some((pid, mid)) = MetricEnabledState::parse_key(key) {
            if let Some(plugin) = self.plugins.iter().find(|p| p.id == pid) {
                if let Some(metric) = plugin.metrics.iter().find(|m| m.id == mid) {
                    if plugin.metrics.len() == 1 {
                        return plugin.name.clone();
                    }
                    return format!("{} · {}", plugin.name, metric.name);
                }
            }
        }
        key.to_string()
    }

    pub fn undo(&mut self) {
        self.draft_metrics = self.saved_metrics.clone();
    }

    pub fn save(&mut self, ctx: &Arc<AppContext>) -> Result<(), String> {
        self.normalize_order();
        ctx.save_metrics(self.draft_metrics.clone())
            .map_err(|e| e.localized_message())?;
        self.saved_metrics = self.draft_metrics.clone();
        Ok(())
    }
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

pub fn render_metrics_page(
    app: &SettingsApp,
    p: &Palette,
    cx: &mut Context<SettingsApp>,
) -> impl IntoElement {
    let page = &app.metrics;
    let dirty = page.is_dirty();

    // 顶部标题 + 撤销 / 保存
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
                        .child(t!("metrics.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(t!("metrics.subtitle")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    secondary_button("metrics-undo", t!("common.undo"), dirty, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.metrics.is_dirty() {
                                this.metrics.undo();
                                this.show_toast(ToastKind::Info, t!("toast.undone"), cx);
                            }
                        }),
                    ),
                )
                .child(
                    primary_button("metrics-save", t!("common.save"), dirty, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            if !this.metrics.is_dirty() {
                                return;
                            }
                            match this.metrics.save(&this.ctx) {
                                Ok(()) => this.show_toast(ToastKind::Success, t!("toast.saved"), cx),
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

    // 可滚动内容体
    let mut body = div().flex().flex_col().gap_4();

    // 插件加载错误告警条
    if !page.load_errors.is_empty() {
        let mut alert = div()
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(p.danger)
            .bg(p.danger_soft)
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.danger_text)
                    .child(t!("metrics.partial_failed")),
            );
        for (i, err) in page.load_errors.iter().enumerate() {
            alert = alert.child(
                div()
                    .text_xs()
                    .text_color(p.text)
                    .child(format!("{}. {}", i + 1, err)),
            );
        }
        body = body.child(alert);
    }

    // 插件卡片区（两列网格）
    if page.plugins.is_empty() {
        body = body.child(
            card(p).items_center().justify_center().py_12().child(
                div()
                    .text_sm()
                    .text_color(p.text_subtle)
                    .child(t!("metrics.no_plugins")),
            ),
        );
    } else {
        let mut rows = div().flex().flex_col().gap_3();
        for pair in page.plugins.chunks(2) {
            let mut row = div().flex().gap_3().w_full();
            for plugin in pair {
                let mut header_left = div().flex().items_center().flex_wrap().gap_2().child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(plugin.name.clone()),
                );
                for tag in input_tags(plugin) {
                    header_left = header_left.child(pill_tag(tag, p.warn_soft, p.warn_text));
                }
                header_left = header_left.child(pill_tag(
                    format!("v{}", plugin.version),
                    p.info_soft,
                    p.info_text,
                ));

                let mut card_head = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pb_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(header_left);

                if !plugin.author.is_empty() {
                    card_head = card_head.child(
                        div()
                            .text_xs()
                            .text_color(p.text_subtle)
                            .child(t!("metrics.by_author", &plugin.author)),
                    );
                }

                let mut plugin_card = card(p).flex_1().min_w_0().child(card_head);

                if !plugin.description.is_empty() {
                    plugin_card = plugin_card.child(
                        div()
                            .text_xs()
                            .text_color(p.text_muted)
                            .child(plugin.description.clone()),
                    );
                }

                let mut metric_list = div().flex().flex_col().gap_1();
                for m in &plugin.metrics {
                    let key = MetricEnabledState::to_metric_key(&plugin.id, &m.id);
                    let checked = page.is_enabled(&key);
                    let click_key = key.clone();
                    metric_list = metric_list.child(
                        checkbox_row(
                            SharedString::from(format!("metric-cb:{click_key}")),
                            checked,
                            m.name.clone(),
                            Some(m.description.clone()),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.metrics.toggle_metric(click_key.clone());
                            cx.notify();
                        })),
                    );
                }
                plugin_card = plugin_card.child(metric_list);
                row = row.child(plugin_card);
            }
            if pair.len() == 1 {
                row = row.child(div().flex_1().min_w_0());
            }
            rows = rows.child(row);
        }
        body = body.child(rows);
    }

    // 显示顺序卡片
    let enabled_order = page.enabled_order();
    let mut order_card = card(p).child(card_header(
        t!("metrics.display_order"),
        Some(t!("metrics.order_desc")),
        p,
    ));

    if enabled_order.is_empty() {
        order_card = order_card.child(
            div()
                .py_4()
                .text_xs()
                .text_color(p.text_subtle)
                .child(t!("metrics.no_selection")),
        );
    } else {
        let total = enabled_order.len();
        let mut list = div().flex().flex_col().gap_1();
        for (idx, key) in enabled_order.iter().enumerate() {
            let label = page.metric_display_name(key);
            let up_key = key.clone();
            let down_key = key.clone();
            let can_up = idx > 0;
            let can_down = idx + 1 < total;

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(p.surface_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(22.))
                                    .text_xs()
                                    .text_color(p.text_subtle)
                                    .child(format!("{}.", idx + 1)),
                            )
                            .child(div().text_sm().text_color(p.text).child(label)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                small_button(("ord-up", idx), "↑", can_up, p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.metrics.move_enabled(&up_key, -1);
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                small_button(("ord-dn", idx), "↓", can_down, p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.metrics.move_enabled(&down_key, 1);
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            );
        }
        order_card = order_card.child(list);
    }
    body = body.child(order_card);

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .id("metrics-scroll")
                .flex_1()
                .overflow_y_scroll()
                .pr_2()
                .pb_4()
                .child(body),
        )
}
