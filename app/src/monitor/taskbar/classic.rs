// =====================================================================
//  taskbar/classic.rs
//  ---------------------------------------------------------------------
//  经典任务栏（Win10 / StartAllBack 等非 XAML 桥接任务栏）的空间借用器。
//
//  为什么经典任务栏需要主动借空间：
//    - 在 Win10 / 经典模式下，MSTaskSwWClass（主屏）或 MSTaskListWClass（副屏）
//      默认占满 Start 到 TrayNotifyWnd 之间的全部水平宽度；
//    - 单纯"找空白区"会导致托盘侧宽度接近 0 或直接遮挡正在运行的应用图标。
//
//  核心保障机制：
//    1. 记录 `natural`（Explorer 原生边界）、`applied`（上次借走后的边界）、
//       `minimum`（Explorer 拒绝再缩时实际允许的最小宽度）与 `far`（头部缩窄时尾部最大范围）；
//    2. 协同避让第三方工具（如 TrafficMonitor）：若任务按钮条已被外部缩得比我们期望还窄且
//       我们并未要求变宽，保持原样不拉回，防止互相抢宽导致无限闪烁；
//    3. 仅在仍「拥有」该边界（当前边界比原生边界更接近上次施加值）时才在隐藏/退出/切换时
//       归还空间，绝不误改 Explorer 已重新布局的按钮区。
// =====================================================================

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::monitor::taskbar::positioning::AvailableZone;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Band {
    strip: HWND,
    tasks: HWND,
}

#[derive(Clone, Copy, Debug)]
struct BandBounds {
    /// strip 客户区左沿（屏幕坐标）。
    strip_origin_x: i32,
    /// tasks 相对 strip 客户区的左沿。
    start: i32,
    /// tasks 相对 strip 客户区的顶边。
    top: i32,
    /// tasks 当前物理尺寸 `(width, height)`。
    width: i32,
    height: i32,
    /// strip 客户区总宽度。
    strip_width: i32,
}

impl BandBounds {
    fn end(&self) -> i32 {
        self.start + self.width
    }

    /// 判断一次缩短请求后，Explorer 是否确实缩窄了但拒绝缩到目标值（说明命中了 Explorer 最小宽度）。
    fn kept_shorter(&self, after: &BandBounds) -> bool {
        after.strip_width == self.strip_width && after.width < self.width
    }
}

impl Band {
    fn bounds(self) -> Option<BandBounds> {
        unsafe {
            if GetParent(self.tasks) != self.strip {
                return None;
            }
            let mut info = WINDOWINFO {
                cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
                ..Default::default()
            };
            if GetWindowInfo(self.strip, &mut info).is_err() {
                return None;
            }
            let mut task_rc = RECT::default();
            if GetWindowRect(self.tasks, &mut task_rc).is_err() {
                return None;
            }
            let strip_origin_x = info.rcClient.left;
            let strip_width = info.rcClient.right - info.rcClient.left;
            if strip_width <= 0 {
                return None;
            }
            Some(BandBounds {
                strip_origin_x,
                start: task_rc.left - strip_origin_x,
                top: task_rc.top - info.rcClient.top,
                width: task_rc.right - task_rc.left,
                height: task_rc.bottom - task_rc.top,
                strip_width,
            })
        }
    }

    fn resize_width(self, bounds: BandBounds, width: i32) -> Option<BandBounds> {
        if bounds.width == width {
            return Some(bounds);
        }
        unsafe {
            let _ = SetWindowPos(
                self.tasks,
                HWND(0),
                0,
                0,
                width.max(1),
                bounds.height.max(1),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.bounds()
    }

    fn set_span(self, bounds: BandBounds, start: i32, end: i32) -> Option<BandBounds> {
        if bounds.start == start && bounds.end() == end {
            return Some(bounds);
        }
        let width = (end - start).max(1);
        unsafe {
            let _ = SetWindowPos(
                self.tasks,
                HWND(0),
                start,
                bounds.top,
                width,
                bounds.height.max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.bounds()
    }
}

#[derive(Clone, Copy, Debug)]
struct Reservation {
    band: Band,
    /// true = 缩窄尾部（靠托盘侧）；false = 缩窄头部（靠开始按钮侧）。
    at_end: bool,
    /// Explorer 原始边界（相对 strip 客户区）。
    natural: i32,
    /// 上次我们施加后的边界（相对 strip 客户区）。
    applied: i32,
    /// 缩窄头部时记录的按钮尾部最大可达位置（避免反复叠加挤压其他工具的空间）。
    far: i32,
    /// 探测到的 Explorer 最小按钮区宽度。
    minimum: i32,
    /// 上一次向 Explorer 请求的目标值（用于识别第三方工具同步缩窄）。
    asked: Option<i32>,
}

impl Reservation {
    /// 判断当前边界 `edge` 是否仍归我们所有（而非已被 Explorer 重新铺满或彻底改写）。
    fn owns(&self, edge: i32) -> bool {
        edge == self.applied || (edge - self.applied).abs() < (edge - self.natural).abs()
    }

    fn edge(&self, bounds: &BandBounds) -> i32 {
        if self.at_end {
            bounds.end()
        } else {
            bounds.start
        }
    }
}

/// 经典任务栏空间借用管理器，由 `GeometryManager` 持有。
#[derive(Default)]
pub struct ClassicSpace {
    reservation: Option<Reservation>,
}

impl ClassicSpace {
    /// 计算在经典任务栏上不触发 Explorer 最小宽度冲突时，当前最大可借用的水平宽度（物理像素）。
    pub fn available_width(
        &mut self,
        strip: HWND,
        tasks: HWND,
        zone: AvailableZone,
        gap: i32,
    ) -> Option<i32> {
        let band = Band { strip, tasks };
        if self
            .reservation
            .is_some_and(|saved| saved.band.tasks != tasks || saved.at_end != zone.align_right)
        {
            self.clear();
        }
        let bounds = band.bounds()?;
        let saved = self.ensure_reservation(band, &bounds, zone.align_right);
        let avail = if zone.align_right {
            let start_screen = bounds.strip_origin_x + bounds.start;
            let end_screen = zone
                .right
                .min(bounds.strip_origin_x + saved.natural.min(bounds.strip_width));
            end_screen - zone.left.max(start_screen + saved.minimum + gap)
        } else {
            saved.far = saved.far.max(bounds.end());
            let far_screen = bounds.strip_origin_x + saved.far.min(bounds.strip_width);
            let start_screen = zone.left.max(bounds.strip_origin_x + saved.natural + gap);
            let end_screen = zone.right.min(far_screen);
            end_screen - saved.minimum - gap - start_screen
        };
        Some(avail.max(0))
    }

    /// 为宽度为 `window_width` 的监控条执行经典按钮区缩窄，返回监控条应停靠的屏幕 `x` 坐标。
    /// 若 Explorer 拒绝腾出足够空间，更新 `minimum` 并返回 `None`。
    pub fn reserve_width(
        &mut self,
        strip: HWND,
        tasks: HWND,
        zone: AvailableZone,
        window_width: i32,
        gap: i32,
    ) -> Option<i32> {
        if window_width <= 0 {
            return None;
        }
        let band = Band { strip, tasks };
        if self
            .reservation
            .is_some_and(|saved| saved.band.tasks != tasks || saved.at_end != zone.align_right)
        {
            self.clear();
        }
        if zone.align_right {
            self.narrow_end(band, zone, window_width, gap)
        } else {
            self.narrow_start(band, zone, window_width, gap)
        }
    }

    fn ensure_reservation(&mut self, band: Band, bounds: &BandBounds, at_end: bool) -> &mut Reservation {
        let fresh = Reservation {
            band,
            at_end,
            natural: 0,
            applied: 0,
            far: bounds.end(),
            minimum: 1,
            asked: None,
        };
        let edge = fresh.edge(bounds);
        let prev = self
            .reservation
            .filter(|saved| saved.band == band && saved.at_end == at_end && saved.owns(edge));
        let saved = self.reservation.insert(prev.unwrap_or(Reservation {
            natural: edge,
            ..fresh
        }));
        saved.applied = edge;
        saved
    }

    fn narrow_end(
        &mut self,
        band: Band,
        zone: AvailableZone,
        window_width: i32,
        gap: i32,
    ) -> Option<i32> {
        let mut bounds = band.bounds()?;
        let saved = self.ensure_reservation(band, &bounds, true);
        let mut retried = false;

        for _ in 0..3 {
            let start_screen = bounds.strip_origin_x + bounds.start;
            let end_screen = zone
                .right
                .min(bounds.strip_origin_x + saved.natural.min(bounds.strip_width));
            let min_left = zone.left.max(start_screen + saved.minimum + gap);
            if end_screen - min_left < window_width {
                return None;
            }
            let screen_x = end_screen - window_width;
            let wanted_width = screen_x - gap - start_screen;
            if wanted_width < 1 {
                return None;
            }

            // 第三方工具已把按钮缩得更短且本次并未要求继续缩窄：保持现状避免互抢闪烁
            let claimed_externally = bounds.width < wanted_width - gap
                && saved.asked.is_some_and(|asked| wanted_width <= asked);
            saved.asked = Some(wanted_width);

            let before = bounds;
            if !claimed_externally && !(wanted_width - gap..=wanted_width).contains(&bounds.width) {
                let prev_start = bounds.start;
                bounds = band.resize_width(bounds, wanted_width)?;
                if bounds.start != prev_start {
                    return None;
                }
                saved.applied = bounds.end();
            }

            if bounds.width <= wanted_width {
                return Some(screen_x);
            }
            if !retried && !before.kept_shorter(&bounds) {
                retried = true;
                continue;
            }
            saved.minimum = bounds.width;
        }
        None
    }

    fn narrow_start(
        &mut self,
        band: Band,
        zone: AvailableZone,
        window_width: i32,
        gap: i32,
    ) -> Option<i32> {
        let mut bounds = band.bounds()?;
        let cur_end = bounds.end();
        let saved = self.ensure_reservation(band, &bounds, false);
        saved.far = saved.far.max(cur_end);
        let mut retried = false;

        for _ in 0..3 {
            let far = saved.far.min(bounds.strip_width);
            let start_screen = zone.left.max(bounds.strip_origin_x + saved.natural + gap);
            let end_screen = zone.right.min(bounds.strip_origin_x + far);
            if end_screen - saved.minimum - gap - start_screen < window_width {
                return None;
            }
            let screen_x = start_screen;
            let wanted_start = screen_x + window_width + gap - bounds.strip_origin_x;
            if wanted_start >= far {
                return None;
            }

            let claimed_externally = bounds.start > wanted_start + gap
                && saved.asked.is_some_and(|asked| wanted_start >= asked);
            saved.asked = Some(wanted_start);

            let should_move = !claimed_externally
                && (!(wanted_start..=wanted_start + gap).contains(&bounds.start) || bounds.end() > far);
            let before = bounds;
            if should_move {
                bounds = band.set_span(bounds, wanted_start, far)?;
                saved.applied = bounds.start;
            }

            if bounds.start >= wanted_start && (!should_move || bounds.end() <= far) {
                return Some(screen_x);
            }
            if !retried && !before.kept_shorter(&bounds) {
                retried = true;
                continue;
            }
            saved.minimum = bounds.width;
        }
        None
    }

    /// 隐藏监控条时归还我们仍「拥有」的按钮区宽度，同时保留已探测的 `minimum` 防反复试探。
    pub fn restore(&mut self) {
        let Some(mut saved) = self.reservation.take() else {
            return;
        };
        if saved.applied != saved.natural {
            let Some(bounds) = saved.band.bounds() else {
                return;
            };
            let edge = saved.edge(&bounds);
            if !saved.owns(edge) {
                return;
            }
            saved.applied = edge;
            if saved.at_end {
                let target_w = saved.natural.min(bounds.strip_width) - bounds.start;
                if target_w > bounds.width {
                    let Some(restored) = saved.band.resize_width(bounds, target_w) else {
                        return;
                    };
                    if restored.start != bounds.start {
                        return;
                    }
                    saved.applied = restored.end();
                }
            } else if edge > saved.natural {
                let target_end = bounds.end().min(saved.far.min(bounds.strip_width));
                let Some(restored) = saved.band.set_span(bounds, saved.natural, target_end) else {
                    return;
                };
                saved.applied = restored.start;
            }
            saved.natural = saved.applied;
        }
        saved.asked = None;
        self.reservation = Some(saved);
    }

    /// 彻底释放借用并清空记录（切换宿主 / 退出程序 / 切至原生自由空间时调用）。
    pub fn clear(&mut self) {
        self.restore();
        self.reservation = None;
    }

    /// 显示器或系统设置变化时重置已记录的最小宽度。
    pub fn on_settings_changed(&mut self) {
        if let Some(saved) = &mut self.reservation {
            saved.minimum = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_reservation(natural: i32, applied: i32) -> Reservation {
        Reservation {
            band: Band { strip: HWND(1), tasks: HWND(2) },
            at_end: true,
            natural,
            applied,
            far: natural,
            minimum: 1,
            asked: None,
        }
    }

    #[test]
    fn ownership_distinguishes_applied_drift_from_explorer_reset() {
        let r = sample_reservation(1500, 1200);
        // 精确等于上次施加值
        assert!(r.owns(1200));
        // Explorer 轻微偏移几个像素，仍更接近 applied
        assert!(r.owns(1206));
        assert!(r.owns(1190));
        // Explorer 重置回原生边界附近，不再拥有
        assert!(!r.owns(1500));
        assert!(!r.owns(1490));
        // 中点恰好等距视为不拥有，保守避免覆盖
        assert!(!r.owns(1350));
    }

    #[test]
    fn kept_shorter_detects_explorer_minimum_floor() {
        let before = BandBounds {
            strip_origin_x: 100,
            start: 0,
            top: 0,
            width: 800,
            height: 40,
            strip_width: 1200,
        };
        let floored = BandBounds { width: 500, ..before };
        assert!(before.kept_shorter(&floored));

        let unchanged = BandBounds { width: 800, ..before };
        assert!(!before.kept_shorter(&unchanged));

        let strip_changed = BandBounds { width: 500, strip_width: 1100, ..before };
        assert!(!before.kept_shorter(&strip_changed));
    }
}
