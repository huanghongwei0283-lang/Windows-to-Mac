use std::time::{Duration, Instant};

use dock_core::{CornerAction, HotCornersConfig};

use crate::win_util::MonitorMetrics;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub struct HotCornersTracker {
    active_corner: Option<Corner>,
    entered_at: Option<Instant>,
    armed: bool,
}

impl HotCornersTracker {
    pub fn new() -> Self {
        Self {
            active_corner: None,
            entered_at: None,
            armed: true,
        }
    }

    /// Returns a `CornerAction` once when the cursor dwells in an active corner for `dwell_ms`.
    /// Completely suppressed during fullscreen apps, active mouse drags, and shared multi-monitor seams.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        cursor_phys: (i32, i32),
        monitor: &MonitorMetrics,
        all_monitors: &[MonitorMetrics],
        config: &HotCornersConfig,
        in_fullscreen: bool,
        lbutton_down: bool,
        now: Instant,
    ) -> Option<CornerAction> {
        if !config.enabled || in_fullscreen || lbutton_down {
            self.active_corner = None;
            self.entered_at = None;
            self.armed = true;
            return None;
        }

        let (x, y) = cursor_phys;
        let left = monitor.left;
        let top = monitor.top;
        let right = monitor.left + monitor.width - 1;
        let bottom = monitor.top + monitor.height - 1;
        let zone = 6;
        let reset_margin = 44;

        let in_corner = if x <= left + zone && y <= top + zone {
            Some(Corner::TopLeft)
        } else if x >= right - zone && y <= top + zone {
            Some(Corner::TopRight)
        } else if x <= left + zone && y >= bottom - zone {
            Some(Corner::BottomLeft)
        } else if x >= right - zone && y >= bottom - zone {
            Some(Corner::BottomRight)
        } else {
            None
        };

        let in_corner = in_corner.filter(|&corner| !is_shared_seam(corner, monitor, all_monitors));

        if let Some(corner) = in_corner {
            if self.active_corner != Some(corner) {
                self.active_corner = Some(corner);
                self.entered_at = Some(now);
            }
            if self.armed
                && let Some(start) = self.entered_at
                && now.duration_since(start) >= Duration::from_millis(config.dwell_ms as u64)
            {
                let action = match corner {
                    Corner::TopLeft => config.top_left,
                    Corner::TopRight => config.top_right,
                    Corner::BottomLeft => config.bottom_left,
                    Corner::BottomRight => config.bottom_right,
                };
                self.armed = false;
                if action != CornerAction::None {
                    return Some(action);
                }
            }
        } else {
            // Re-arm only after cursor pulls cleanly away from the screen corner.
            let near_any_corner = (x <= left + reset_margin || x >= right - reset_margin)
                && (y <= top + reset_margin || y >= bottom - reset_margin);
            if !near_any_corner {
                self.active_corner = None;
                self.entered_at = None;
                self.armed = true;
            }
        }

        None
    }
}

fn is_shared_seam(corner: Corner, mon: &MonitorMetrics, all: &[MonitorMetrics]) -> bool {
    let m_left = mon.left;
    let m_top = mon.top;
    let m_right = mon.left + mon.width;
    let m_bottom = mon.top + mon.height;

    all.iter().any(|other| {
        if other.hmonitor == mon.hmonitor {
            return false;
        }
        let o_left = other.left;
        let o_top = other.top;
        let o_right = other.left + other.width;
        let o_bottom = other.top + other.height;

        let vert_overlap = o_top < m_bottom && o_bottom > m_top;
        let horiz_overlap = o_left < m_right && o_right > m_left;

        let touches_left = (o_right - m_left).abs() <= 2 && vert_overlap;
        let touches_right = (o_left - m_right).abs() <= 2 && vert_overlap;
        let touches_top = (o_bottom - m_top).abs() <= 2 && horiz_overlap;
        let touches_bottom = (o_top - m_bottom).abs() <= 2 && horiz_overlap;

        match corner {
            Corner::TopLeft => touches_left || touches_top,
            Corner::TopRight => touches_right || touches_top,
            Corner::BottomLeft => touches_left || touches_bottom,
            Corner::BottomRight => touches_right || touches_bottom,
        }
    })
}
