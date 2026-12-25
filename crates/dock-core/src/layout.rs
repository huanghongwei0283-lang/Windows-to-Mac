use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.w * 0.5
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    pub fn inflate(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x - dx,
            y: self.y - dy,
            w: (self.w + dx * 2.0).max(0.0),
            h: (self.h + dy * 2.0).max(0.0),
        }
    }

    pub fn union(&self, other: Self) -> Self {
        if self.w <= 0.0 || self.h <= 0.0 {
            return other;
        }
        if other.w <= 0.0 || other.h <= 0.0 {
            return *self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockItemKind {
    StartButton,
    #[default]
    App,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemLayout {
    pub id: u64,
    pub kind: DockItemKind,
    pub key: String,
    pub label: String,
    pub icon_rect: RectF,
    pub dot_center: (f32, f32),
    pub running: bool,
    pub focused: bool,
    pub scale: f32,
    pub presence: f32,
    pub bounce_offset_y: f32,
    pub unread_badge: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TooltipLayout {
    pub text: String,
    pub anchor_x: f32,
    pub bottom_y: f32,
    pub alpha: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockLayoutFrame {
    pub strip_width: f32,
    pub strip_height: f32,
    pub pill_rect: RectF,
    pub pill_corner_radius: f32,
    pub separator_x: Option<f32>,
    pub items: Vec<ItemLayout>,
    pub hovered_index: Option<usize>,
    pub tooltip: Option<TooltipLayout>,
    pub interactive_bounds: RectF,
    pub visibility: f32,
    pub opacity: f32,
}

impl Default for DockLayoutFrame {
    fn default() -> Self {
        Self {
            strip_width: 0.0,
            strip_height: 0.0,
            pill_rect: RectF::default(),
            pill_corner_radius: 0.0,
            separator_x: None,
            items: Vec::new(),
            hovered_index: None,
            tooltip: None,
            interactive_bounds: RectF::default(),
            visibility: 0.0,
            opacity: 1.0,
        }
    }
}

impl DockLayoutFrame {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        if self.visibility < 0.25 || self.opacity < 0.45 {
            return None;
        }
        let bottom = (self.strip_height + 2.0).max(self.pill_rect.bottom() + 4.0);
        for (idx, item) in self.items.iter().enumerate() {
            let slot_rect = RectF::new(
                item.icon_rect.x - 4.0,
                item.icon_rect.y - 4.0,
                item.icon_rect.w + 8.0,
                (bottom - item.icon_rect.y + 4.0).max(item.icon_rect.h + 8.0),
            );
            if slot_rect.contains(x, y) {
                return Some(idx);
            }
        }
        None
    }
}

/// Computes the raised-cosine magnification curve (smooth C1 bell from `max_scale` to `1.0`).
pub fn raised_cosine_scale(
    distance_px: f32,
    radius_px: f32,
    max_scale: f32,
    hover_intensity: f32,
) -> f32 {
    if radius_px <= 0.0 || max_scale <= 1.0 || hover_intensity <= 0.0 {
        return 1.0;
    }
    let t = (distance_px.abs() / radius_px).clamp(0.0, 1.0);
    let w = 0.5 * (1.0 + (PI * t).cos());
    1.0 + (max_scale - 1.0) * w * hover_intensity.clamp(0.0, 1.0)
}

/// Computes effective base icon size so the resting pill fits inside the monitor width.
pub fn compute_effective_icon_size(
    base_icon_size: f32,
    base_gap: f32,
    padding_x: f32,
    separator_total_width: f32,
    item_count: usize,
    monitor_logical_width: f32,
) -> f32 {
    if item_count == 0 || monitor_logical_width <= 64.0 {
        return base_icon_size;
    }
    let available = (monitor_logical_width - 32.0).max(160.0);
    let fixed_extra = padding_x * 2.0 + separator_total_width;
    let unit_per_item = base_icon_size + base_gap;
    let resting_width = fixed_extra + unit_per_item * item_count as f32 - base_gap;
    if resting_width <= available {
        return base_icon_size;
    }
    let items_span = unit_per_item * item_count as f32 - base_gap;
    let target_items_width = (available - fixed_extra).max(40.0);
    let ratio = (target_items_width / items_span).clamp(0.45, 1.0);
    base_icon_size * ratio
}

/// Computes the recommended logical height of the fixed bottom overlay strip window.
pub fn compute_strip_logical_height(
    icon_size: f32,
    max_scale: f32,
    pill_padding_y: f32,
    bottom_margin: f32,
    bounce_height: f32,
) -> f32 {
    let max_icon_h = icon_size * max_scale;
    let tooltip_headroom = 42.0;
    let shadow_and_dot = 14.0;
    (bottom_margin + pill_padding_y + max_icon_h + bounce_height + tooltip_headroom + shadow_and_dot)
        .ceil()
}
