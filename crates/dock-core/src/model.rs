use crate::config::{DockConfig, PinnedApp};
use crate::layout::{
    DockItemKind, DockLayoutFrame, ItemLayout, RectF, TooltipLayout, compute_effective_icon_size,
    compute_strip_logical_height, raised_cosine_scale,
};
use crate::spring::{BounceMode, BounceState, Spring, SpringParams};

pub const START_BUTTON_KEY: &str = "__silkdock_start__";
const SEPARATOR_WIDTH: f32 = 1.0;
const SEPARATOR_SIDE_GAP: f32 = 9.0;
const DOT_BOTTOM_OFFSET: f32 = 4.0;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppKey(pub String);

impl AppKey {
    pub fn from_target(target: &str) -> Self {
        let trimmed = target.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Self(String::new());
        }
        let file_name = trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed);
        Self(file_name.to_ascii_lowercase())
    }

    pub fn from_exe_path(exe_path: &str) -> Self {
        Self::from_target(exe_path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub struct RunningWindowGroup {
    pub key: AppKey,
    pub label: String,
    pub exe_path: String,
    pub hwnds: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct DockItemState {
    pub id: u64,
    pub kind: DockItemKind,
    pub key: AppKey,
    pub label: String,
    pub target: String,
    pub args: Option<String>,
    pub icon_override: Option<String>,
    pub pinned: bool,
    pub window_handles: Vec<usize>,
    pub focused: bool,
    pub scale_spring: Spring,
    pub center_x_spring: Spring,
    pub presence_spring: Spring,
    pub bounce: BounceState,
    pub tooltip_alpha: Spring,
    pub has_positioned: bool,
    pub unread_badge: Option<u32>,
}

impl DockItemState {
    pub fn is_running(&self) -> bool {
        !self.window_handles.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct DockModel {
    pub config: DockConfig,
    pub items: Vec<DockItemState>,
    next_id: u64,
    cursor: Option<(f32, f32)>,
    in_fullscreen: bool,
    has_maximized: bool,
    dock_revealed_over_max: bool,
    monitor_logical_size: (f32, f32),
    hover_intensity: Spring,
    visibility_spring: Spring,
    fade_spring: Spring,
    hovered_index: Option<usize>,
    last_frame: DockLayoutFrame,
    edge_revealed: bool,
}

impl DockModel {
    pub fn new(config: DockConfig, monitor_logical_size: (f32, f32)) -> Self {
        let sanitized = config.sanitized();
        let initial_vis = if sanitized.behavior.auto_hide { 0.0 } else { 1.0 };
        let mut model = Self {
            config: sanitized,
            items: Vec::new(),
            next_id: 1,
            cursor: None,
            in_fullscreen: false,
            has_maximized: false,
            dock_revealed_over_max: false,
            monitor_logical_size,
            hover_intensity: Spring::new(0.0),
            visibility_spring: Spring::new(initial_vis),
            fade_spring: Spring::new(1.0),
            hovered_index: None,
            last_frame: DockLayoutFrame::default(),
            edge_revealed: false,
        };
        model.rebuild_pinned();
        let (frame, _) = model.step(0.0);
        model.last_frame = frame;
        model
    }

    pub fn set_config(&mut self, config: DockConfig) {
        let sanitized = config.sanitized();
        let running_groups: Vec<RunningWindowGroup> = self
            .items
            .iter()
            .filter(|i| i.is_running())
            .map(|i| RunningWindowGroup {
                key: i.key.clone(),
                label: i.label.clone(),
                exe_path: i.target.clone(),
                hwnds: i.window_handles.clone(),
            })
            .collect();
        let focused_hwnd = self
            .items
            .iter()
            .find(|i| i.focused)
            .and_then(|i| i.window_handles.first().copied());

        self.config = sanitized;
        self.items.retain(|i| !i.pinned);
        self.rebuild_pinned();
        self.sync_running_windows(&running_groups, focused_hwnd);
    }

    pub fn set_monitor_logical_size(&mut self, size: (f32, f32)) {
        self.monitor_logical_size = (size.0.max(320.0), size.1.max(240.0));
    }

    pub fn strip_logical_height(&self) -> f32 {
        compute_strip_logical_height(
            self.config.appearance.icon_size,
            self.config.animation.max_scale,
            self.config.appearance.pill_padding_y,
            self.config.appearance.bottom_margin,
            self.config.animation.bounce_height,
        )
    }

    fn rebuild_pinned(&mut self) {
        let pinned_apps: Vec<PinnedApp> = self.config.pinned.clone();
        let extra = usize::from(self.config.behavior.show_start_button);
        let mut new_items = Vec::with_capacity(extra + pinned_apps.len() + self.items.len());
        if self.config.behavior.show_start_button {
            let id = self.next_id;
            self.next_id += 1;
            new_items.push(DockItemState {
                id,
                kind: DockItemKind::StartButton,
                key: AppKey(START_BUTTON_KEY.to_string()),
                label: "开始".to_string(),
                target: String::new(),
                args: None,
                icon_override: None,
                pinned: true,
                window_handles: Vec::new(),
                focused: false,
                scale_spring: Spring::new(1.0),
                center_x_spring: Spring::new(0.0),
                presence_spring: Spring::new(1.0),
                bounce: BounceState::default(),
                tooltip_alpha: Spring::new(0.0),
                has_positioned: false,
                unread_badge: None,
            });
        }
        for app in pinned_apps {
            let key = AppKey::from_target(&app.target);
            let id = self.next_id;
            self.next_id += 1;
            new_items.push(DockItemState {
                id,
                kind: DockItemKind::App,
                key,
                label: app.name,
                target: app.target,
                args: app.args,
                icon_override: app.icon,
                pinned: true,
                window_handles: Vec::new(),
                focused: false,
                scale_spring: Spring::new(1.0),
                center_x_spring: Spring::new(0.0),
                presence_spring: Spring::new(1.0),
                bounce: BounceState::default(),
                tooltip_alpha: Spring::new(0.0),
                has_positioned: false,
                unread_badge: None,
            });
        }
        // Keep any existing unpinned running items after the pinned section.
        for item in self.items.drain(..) {
            if !item.pinned && !new_items.iter().any(|p| p.key == item.key) {
                new_items.push(item);
            }
        }
        self.items = new_items;
    }

    pub fn sync_running_windows(
        &mut self,
        running: &[RunningWindowGroup],
        focused_hwnd: Option<usize>,
    ) {
        for item in &mut self.items {
            item.window_handles.clear();
            item.focused = false;
        }

        for group in running {
            if group.hwnds.is_empty() {
                continue;
            }
            if let Some(existing) = self
                .items
                .iter_mut()
                .find(|i| i.kind == DockItemKind::App && i.key == group.key)
            {
                let was_waiting_launch = existing.bounce.mode() == Some(BounceMode::Launch);
                existing.window_handles = group.hwnds.clone();
                if let Some(fh) = focused_hwnd
                    && existing.window_handles.contains(&fh)
                {
                    existing.focused = true;
                    existing.unread_badge = None;
                }
                if was_waiting_launch {
                    existing.bounce.cancel_launch();
                }
                if existing.presence_spring.target < 1.0 {
                    existing.presence_spring.set_target(1.0);
                }
            } else if self.config.behavior.show_running_unpinned {
                let id = self.next_id;
                self.next_id += 1;
                let focused = focused_hwnd.is_some_and(|fh| group.hwnds.contains(&fh));
                let mut presence = Spring::new(0.0);
                presence.set_target(1.0);
                self.items.push(DockItemState {
                    id,
                    kind: DockItemKind::App,
                    key: group.key.clone(),
                    label: group.label.clone(),
                    target: group.exe_path.clone(),
                    args: None,
                    icon_override: None,
                    pinned: false,
                    window_handles: group.hwnds.clone(),
                    focused,
                    scale_spring: Spring::new(1.0),
                    center_x_spring: Spring::new(self.monitor_logical_size.0 * 0.5),
                    presence_spring: presence,
                    bounce: BounceState::default(),
                    tooltip_alpha: Spring::new(0.0),
                    has_positioned: false,
                    unread_badge: None,
                });
            }
        }

        // Trigger smooth exit animation for closed unpinned apps.
        for item in &mut self.items {
            if !item.pinned && item.window_handles.is_empty() {
                item.presence_spring.set_target(0.0);
                item.unread_badge = None;
            }
        }
    }

    pub fn set_unread_badge(&mut self, key: &AppKey, count: Option<u32>) {
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|i| i.kind == DockItemKind::App && i.key == *key)
        {
            item.unread_badge = count;
        }
    }

    pub fn clear_unread_badge(&mut self, key: &AppKey) {
        self.set_unread_badge(key, None);
    }

    pub fn trigger_attention_bounce_by_key(&mut self, key: &AppKey) {
        if !self.config.animation.bounce_enabled || !self.config.notifications.bounce_on_message {
            return;
        }
        let height = self.config.animation.bounce_height;
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|i| i.kind == DockItemKind::App && i.key == *key)
        {
            item.bounce.trigger(BounceMode::Attention, height);
        }
    }

    pub fn item_rect_by_id(&self, id: u64) -> Option<RectF> {
        self.last_frame
            .items
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.icon_rect)
    }

    pub fn item_rect_by_hwnd(&self, hwnd: usize) -> Option<RectF> {
        let item_id = self
            .items
            .iter()
            .find(|item| item.window_handles.contains(&hwnd))
            .map(|item| item.id)?;
        self.item_rect_by_id(item_id)
    }

    pub fn item_rect_by_key(&self, key: &AppKey) -> Option<RectF> {
        let item_id = self
            .items
            .iter()
            .find(|item| item.key == *key)
            .map(|item| item.id)?;
        self.item_rect_by_id(item_id)
    }

    pub fn trigger_bounce(&mut self, index: usize, mode: BounceMode) {
        if !self.config.animation.bounce_enabled {
            return;
        }
        let height = self.config.animation.bounce_height;
        if let Some(item) = self.items.get_mut(index) {
            item.bounce.trigger(mode, height);
        }
    }

    /// Updates cursor coordinates in strip-local logical pixels.
    pub fn update_cursor(
        &mut self,
        cursor: Option<(f32, f32)>,
        in_fullscreen: bool,
        has_maximized: bool,
    ) {
        self.in_fullscreen = in_fullscreen;
        self.has_maximized = has_maximized;
        self.cursor = cursor;

        let strip_h = self.strip_logical_height();
        let hide_for_fullscreen = in_fullscreen && self.config.behavior.hide_on_fullscreen;
        let auto_hide = self.config.behavior.auto_hide;

        if hide_for_fullscreen {
            self.dock_revealed_over_max = false;
            self.fade_spring.set_target(1.0);
            let at_bottom_edge = cursor.is_some_and(|(_, y)| {
                y >= strip_h - self.config.behavior.edge_reveal_px && y <= strip_h + 2.0
            });
            if at_bottom_edge {
                self.edge_revealed = true;
            } else if self.edge_revealed {
                let inside_dock = cursor.is_some_and(|(x, y)| {
                    self.last_frame
                        .interactive_bounds
                        .inflate(10.0, 14.0)
                        .contains(x, y)
                });
                if !inside_dock {
                    self.edge_revealed = false;
                }
            }
            self.visibility_spring
                .set_target(if self.edge_revealed { 1.0 } else { 0.0 });
        } else if auto_hide {
            self.dock_revealed_over_max = false;
            self.fade_spring.set_target(1.0);
            let at_bottom_edge = cursor.is_some_and(|(_, y)| {
                y >= strip_h - self.config.behavior.edge_reveal_px && y <= strip_h + 2.0
            });
            if at_bottom_edge {
                self.edge_revealed = true;
            } else if self.edge_revealed {
                let inside_dock = cursor.is_some_and(|(x, y)| {
                    self.last_frame
                        .interactive_bounds
                        .inflate(10.0, 14.0)
                        .contains(x, y)
                });
                if !inside_dock {
                    self.edge_revealed = false;
                }
            }
            self.visibility_spring
                .set_target(if self.edge_revealed { 1.0 } else { 0.0 });
        } else {
            self.edge_revealed = true;
            self.visibility_spring.set_target(1.0);
            if has_maximized {
                let pill = self.last_frame.pill_rect;
                let pill_left = pill.x - 8.0;
                let pill_right = pill.right() + 8.0;
                let at_pill_bottom_edge = cursor.is_some_and(|(x, y)| {
                    x >= pill_left
                        && x <= pill_right
                        && y >= strip_h - 8.0
                        && y <= strip_h + 2.0
                });
                if at_pill_bottom_edge {
                    self.dock_revealed_over_max = true;
                } else if self.dock_revealed_over_max {
                    let inside_dock = cursor.is_some_and(|(x, y)| {
                        self.last_frame
                            .interactive_bounds
                            .inflate(14.0, 18.0)
                            .contains(x, y)
                    });
                    if !inside_dock {
                        self.dock_revealed_over_max = false;
                    }
                }
                self.fade_spring.set_target(if self.dock_revealed_over_max {
                    1.0
                } else {
                    self.config.behavior.maximized_dock_opacity
                });
            } else {
                self.dock_revealed_over_max = false;
                self.fade_spring.set_target(1.0);
            }
        }
    }

    pub fn last_frame(&self) -> &DockLayoutFrame {
        &self.last_frame
    }

    pub fn is_cursor_interactive(&self, cursor: Option<(f32, f32)>) -> bool {
        let Some((x, y)) = cursor else {
            return false;
        };
        if self.has_maximized && !self.dock_revealed_over_max && self.fade_spring.value < 0.55 {
            return false;
        }
        let strip_h = self.strip_logical_height();
        let should_allow_reveal = (self.config.behavior.auto_hide
            || (self.in_fullscreen && self.config.behavior.hide_on_fullscreen))
            && self.visibility_spring.value < 0.25;
        if should_allow_reveal {
            return y >= strip_h - self.config.behavior.edge_reveal_px && y <= strip_h + 2.0;
        }
        self.visibility_spring.value >= 0.25 && self.last_frame.interactive_bounds.contains(x, y)
    }

    pub fn step(&mut self, dt: f32) -> (DockLayoutFrame, bool) {
        let scale_params = SpringParams::new(
            self.config.animation.scale_stiffness,
            self.config.animation.scale_damping,
        );
        let layout_params = SpringParams::new(
            self.config.animation.layout_stiffness,
            self.config.animation.layout_damping,
        );
        let hide_params = SpringParams::new(
            self.config.animation.hide_stiffness,
            self.config.animation.hide_damping,
        );
        let hover_params = SpringParams::new(360.0, 30.0);
        let tooltip_params = SpringParams::new(500.0, 36.0);

        let mut active = false;
        active |= self.visibility_spring.step(dt, hide_params);
        active |= self.fade_spring.step(dt, SpringParams::new(300.0, 28.0));

        let strip_w = self.monitor_logical_size.0;
        let strip_h = self.strip_logical_height();

        // Advance presence springs and prune exited unpinned items.
        for item in &mut self.items {
            active |= item.presence_spring.step(dt, layout_params);
        }
        self.items
            .retain(|item| item.pinned || item.presence_spring.target > 0.0 || item.presence_spring.value > 0.005);

        let visible_pinned = self.items.iter().filter(|i| i.pinned && i.presence_spring.value > 0.01).count();
        let visible_unpinned = self.items.iter().filter(|i| !i.pinned && i.presence_spring.value > 0.01).count();
        let show_separator = visible_pinned > 0 && visible_unpinned > 0;
        let sep_total_w = if show_separator {
            SEPARATOR_WIDTH + SEPARATOR_SIDE_GAP * 2.0
        } else {
            0.0
        };

        let visible_count = visible_pinned + visible_unpinned;
        let effective_icon = compute_effective_icon_size(
            self.config.appearance.icon_size,
            self.config.appearance.icon_gap,
            self.config.appearance.pill_padding_x,
            sep_total_w,
            visible_count,
            strip_w,
        );
        let effective_gap = self.config.appearance.icon_gap * (effective_icon / self.config.appearance.icon_size);
        let pad_x = self.config.appearance.pill_padding_x;
        let pad_y = self.config.appearance.pill_padding_y;

        // Compute resting slot centers for magnification distance lookup.
        let mut rest_widths = Vec::with_capacity(self.items.len());
        let mut total_rest_inner = 0.0_f32;
        let mut passed_separator = false;
        let mut seen_any_visible = false;
        for item in &self.items {
            let p = item.presence_spring.value.clamp(0.0, 1.0);
            if p <= 0.01 {
                rest_widths.push(0.0);
                continue;
            }
            if seen_any_visible {
                total_rest_inner += effective_gap * p;
            }
            if show_separator && !item.pinned && !passed_separator {
                total_rest_inner += sep_total_w - effective_gap * p;
                passed_separator = true;
            }
            let w = effective_icon * p;
            rest_widths.push(w);
            total_rest_inner += w;
            seen_any_visible = true;
        }

        let mut rest_cursor_x = (strip_w - total_rest_inner) * 0.5;
        let mut rest_centers = Vec::with_capacity(self.items.len());
        let mut rest_sep_passed = false;
        let mut rest_seen_visible = false;
        for (idx, item) in self.items.iter().enumerate() {
            let p = item.presence_spring.value.clamp(0.0, 1.0);
            if p <= 0.01 {
                rest_centers.push(strip_w * 0.5);
                continue;
            }
            if rest_seen_visible {
                rest_cursor_x += effective_gap * p;
            }
            if show_separator && !item.pinned && !rest_sep_passed {
                rest_cursor_x += sep_total_w - effective_gap * p;
                rest_sep_passed = true;
            }
            let w = rest_widths[idx];
            rest_centers.push(rest_cursor_x + w * 0.5);
            rest_cursor_x += w;
            rest_seen_visible = true;
        }

        // Determine if cursor is currently hovering inside the dock interaction zone.
        let hover_zone_top =
            strip_h - self.config.appearance.bottom_margin - pad_y * 2.0 - effective_icon * 1.12;
        let hover_zone_left = (strip_w - total_rest_inner) * 0.5 - pad_x - 16.0;
        let hover_zone_right = (strip_w + total_rest_inner) * 0.5 + pad_x + 16.0;
        let cursor_in_dock = self.visibility_spring.value > 0.35
            && self.cursor.is_some_and(|(cx, cy)| {
                cx >= hover_zone_left
                    && cx <= hover_zone_right
                    && cy >= hover_zone_top
                    && cy <= strip_h + 2.0
            });

        self.hover_intensity
            .set_target(if cursor_in_dock && self.config.animation.magnification_enabled {
                1.0
            } else {
                0.0
            });
        active |= self.hover_intensity.step(dt, hover_params);

        let mag_radius = self.config.animation.magnification_radius_icons * effective_icon;
        let max_scale = self.config.animation.max_scale;
        let hover_intensity = self.hover_intensity.value.clamp(0.0, 1.0);

        for (idx, item) in self.items.iter_mut().enumerate() {
            let target_scale = if let Some((cx, _)) = self.cursor
                && cursor_in_dock
                && self.config.animation.magnification_enabled
            {
                let dist = (cx - rest_centers[idx]).abs();
                raised_cosine_scale(dist, mag_radius, max_scale, hover_intensity)
            } else {
                1.0
            };
            item.scale_spring.set_target(target_scale);
            active |= item.scale_spring.step(dt, scale_params);
            active |= item.bounce.step(dt);
        }

        // Compute dynamic magnified width and horizontal target centers.
        let mut total_mag_inner = 0.0_f32;
        let mut mag_sep_passed = false;
        let mut mag_seen_visible = false;
        for item in &self.items {
            let p = item.presence_spring.value.clamp(0.0, 1.0);
            if p <= 0.01 {
                continue;
            }
            let s = item.scale_spring.value.max(0.5);
            if mag_seen_visible {
                total_mag_inner += effective_gap * p;
            }
            if show_separator && !item.pinned && !mag_sep_passed {
                total_mag_inner += sep_total_w - effective_gap * p;
                mag_sep_passed = true;
            }
            total_mag_inner += effective_icon * s * p;
            mag_seen_visible = true;
        }

        // Clamp horizontal expansion cleanly within monitor edges.
        let max_pill_w = (strip_w - 16.0).max(160.0);
        let pill_w = (total_mag_inner + pad_x * 2.0).min(max_pill_w);
        let pill_h = effective_icon + pad_y * 2.0;
        let hide_offset_y = (1.0 - self.visibility_spring.value.clamp(0.0, 1.2))
            * (pill_h + self.config.appearance.bottom_margin + 18.0);
        let pill_x = (strip_w - pill_w) * 0.5;
        let pill_y = strip_h - self.config.appearance.bottom_margin - pill_h + hide_offset_y;
        let pill_rect = RectF::new(pill_x, pill_y, pill_w, pill_h);

        let mut cursor_x = pill_x + (pill_w - total_mag_inner) * 0.5;
        let mut separator_x = None;
        let mut sep_passed = false;
        let mut seen_visible = false;
        let icon_baseline_y = pill_y + pill_h - pad_y;

        let mut laid_out_items = Vec::with_capacity(self.items.len());
        for item in &mut self.items {
            let p = item.presence_spring.value.clamp(0.0, 1.0);
            if p <= 0.01 {
                item.tooltip_alpha.set_target(0.0);
                active |= item.tooltip_alpha.step(dt, tooltip_params);
                continue;
            }
            let s = item.scale_spring.value.max(0.5);
            let slot_w = effective_icon * s * p;
            if seen_visible {
                cursor_x += effective_gap * p;
            }
            if show_separator && !item.pinned && !sep_passed {
                let sep_slot_start = cursor_x - effective_gap * p;
                separator_x = Some(sep_slot_start + SEPARATOR_SIDE_GAP);
                cursor_x = sep_slot_start + sep_total_w;
                sep_passed = true;
            }
            let target_cx = cursor_x + slot_w * 0.5;
            if !item.has_positioned {
                item.center_x_spring.snap(target_cx);
                item.has_positioned = true;
            } else {
                item.center_x_spring.set_target(target_cx);
                active |= item.center_x_spring.step(dt, layout_params);
            }
            let cx = item.center_x_spring.value;
            let draw_size = effective_icon * s * p;
            let bounce_y = item.bounce.offset_y();
            let icon_rect = RectF::new(
                cx - draw_size * 0.5,
                icon_baseline_y - draw_size - bounce_y,
                draw_size,
                draw_size,
            );
            let dot_center = (cx, pill_rect.bottom() - DOT_BOTTOM_OFFSET);
            laid_out_items.push(ItemLayout {
                id: item.id,
                kind: item.kind,
                key: item.key.0.clone(),
                label: item.label.clone(),
                icon_rect,
                dot_center,
                running: item.is_running(),
                focused: item.focused,
                scale: s,
                presence: p,
                bounce_offset_y: bounce_y,
                unread_badge: item.unread_badge,
            });

            cursor_x += slot_w;
            seen_visible = true;
        }

        // Compute tight interactive union bounds (bottom extended to strip bottom only within pill span).
        let mut interactive_bounds = pill_rect;
        for item in &laid_out_items {
            interactive_bounds = interactive_bounds.union(item.icon_rect);
        }
        interactive_bounds = interactive_bounds.inflate(2.0, 2.0);
        let max_bottom = (strip_h + 2.0).max(interactive_bounds.bottom());
        interactive_bounds.h = max_bottom - interactive_bounds.y;

        // Determine hovered item and update tooltip alpha springs.
        let mut hovered_layout_idx = None;
        if let Some((cx, cy)) = self.cursor
            && self.visibility_spring.value > 0.35
        {
            let hit_bottom = (strip_h + 2.0).max(pill_rect.bottom() + 4.0);
            for (li, item) in laid_out_items.iter().enumerate() {
                let hit = RectF::new(
                    item.icon_rect.x - 4.0,
                    item.icon_rect.y - 4.0,
                    item.icon_rect.w + 8.0,
                    (hit_bottom - item.icon_rect.y + 4.0).max(item.icon_rect.h + 8.0),
                );
                if hit.contains(cx, cy) {
                    hovered_layout_idx = Some(li);
                    break;
                }
            }
        }

        let hovered_item_id = hovered_layout_idx.map(|i| laid_out_items[i].id);
        self.hovered_index = hovered_item_id.and_then(|id| self.items.iter().position(|i| i.id == id));

        let mut tooltip = None;
        if self.config.behavior.show_tooltip {
            for item in &mut self.items {
                let is_hovered = hovered_item_id == Some(item.id);
                item.tooltip_alpha.set_target(if is_hovered { 1.0 } else { 0.0 });
                active |= item.tooltip_alpha.step(dt, tooltip_params);
                if is_hovered && item.tooltip_alpha.value > 0.02
                    && let Some(layout_item) = laid_out_items.iter().find(|l| l.id == item.id)
                {
                    tooltip = Some(TooltipLayout {
                        text: layout_item.label.clone(),
                        anchor_x: layout_item.icon_rect.center_x(),
                        bottom_y: layout_item.icon_rect.y - 10.0,
                        alpha: item.tooltip_alpha.value.clamp(0.0, 1.0),
                    });
                }
            }
        }

        let frame = DockLayoutFrame {
            strip_width: strip_w,
            strip_height: strip_h,
            pill_rect,
            pill_corner_radius: self.config.appearance.pill_corner_radius,
            separator_x,
            items: laid_out_items,
            hovered_index: self.hovered_index,
            tooltip,
            interactive_bounds,
            visibility: self.visibility_spring.value.clamp(0.0, 1.0),
            opacity: self.fade_spring.value.clamp(0.0, 1.0),
        };
        self.last_frame = frame.clone();
        (frame, active)
    }
}

/// Extracts unread message counts from chat app window titles (e.g. `(3) 微信`, `QQ (12)`, `[5条新消息]`).
/// Ignores values outside `1..=999` so years like `(2026)` do not trigger false badges.
pub fn parse_unread_count_from_title(title: &str) -> Option<u32> {
    let parse_valid = |s: &str| -> Option<u32> {
        let trimmed = s.trim();
        if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let n = trimmed.parse::<u32>().ok()?;
        (1..=999).contains(&n).then_some(n)
    };

    // Pattern 1: Chinese unread phrasing such as "5条新消息", "3条未读", "12 条未读".
    for keyword in ["条新消息", "条未读", "条消息"] {
        if let Some(idx) = title.find(keyword) {
            let prefix = title[..idx].trim_end();
            let digits: String = prefix
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if let Some(n) = parse_valid(&digits) {
                return Some(n);
            }
        }
    }

    // Pattern 2: Bracketed numbers like (3), （3）, [12], 【5】.
    for (open, close) in [('(', ')'), ('（', '）'), ('[', ']'), ('【', '】')] {
        let mut rest = title;
        while let Some(start) = rest.find(open) {
            let after_open = &rest[start + open.len_utf8()..];
            if let Some(end) = after_open.find(close) {
                let inner = &after_open[..end];
                if let Some(n) = parse_valid(inner) {
                    return Some(n);
                }
                rest = &after_open[end + close.len_utf8()..];
            } else {
                break;
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> DockConfig {
        DockConfig {
            behavior: crate::config::BehaviorConfig {
                show_start_button: false,
                ..Default::default()
            },
            pinned: vec![
                PinnedApp {
                    name: "Explorer".into(),
                    target: r"C:\Windows\explorer.exe".into(),
                    args: None,
                    icon: None,
                },
                PinnedApp {
                    name: "Chrome".into(),
                    target: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
                    args: None,
                    icon: None,
                },
                PinnedApp {
                    name: "Terminal".into(),
                    target: "wt.exe".into(),
                    args: None,
                    icon: None,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn start_button_inserted_first_and_hwnd_lookup_works() {
        let mut cfg = sample_config();
        cfg.behavior.show_start_button = true;
        let mut model = DockModel::new(cfg, (1920.0, 1080.0));
        assert_eq!(model.items[0].kind, DockItemKind::StartButton);
        assert_eq!(model.items[0].key.as_str(), START_BUTTON_KEY);

        let running = vec![RunningWindowGroup {
            key: AppKey::from_exe_path(r"C:\Windows\explorer.exe"),
            label: "Explorer".into(),
            exe_path: r"C:\Windows\explorer.exe".into(),
            hwnds: vec![42],
        }];
        model.sync_running_windows(&running, Some(42));
        model.step(0.0);
        assert!(!model.items[0].is_running());
        assert!(model.items[1].is_running());
        assert!(model.item_rect_by_hwnd(42).is_some());
        assert!(model.item_rect_by_hwnd(999).is_none());
    }

    #[test]
    fn magnification_curve_symmetry_and_decay() {
        let r = 125.0;
        let max_s = 1.62;
        assert!((raised_cosine_scale(0.0, r, max_s, 1.0) - max_s).abs() < 1e-5);
        assert_eq!(raised_cosine_scale(r, r, max_s, 1.0), 1.0);
        assert_eq!(raised_cosine_scale(r + 50.0, r, max_s, 1.0), 1.0);
        let left = raised_cosine_scale(-40.0, r, max_s, 1.0);
        let right = raised_cosine_scale(40.0, r, max_s, 1.0);
        assert!((left - right).abs() < 1e-6);
        assert!(left > 1.0 && left < max_s);
    }

    #[test]
    fn overflow_compression_fits_narrow_screen() {
        let icon = compute_effective_icon_size(50.0, 8.0, 12.0, 19.0, 20, 640.0);
        assert!(icon < 50.0);
        let ratio = icon / 50.0;
        let width = 12.0 * 2.0 + 19.0 + (icon + 8.0 * ratio) * 20.0 - 8.0 * ratio;
        assert!(width <= 640.0 - 30.0);
    }

    #[test]
    fn sync_windows_groups_pinned_unpinned_and_separator() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        let running = vec![
            RunningWindowGroup {
                key: AppKey::from_exe_path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
                label: "Google Chrome".into(),
                exe_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
                hwnds: vec![101, 102],
            },
            RunningWindowGroup {
                key: AppKey::from_exe_path(r"C:\Windows\System32\notepad.exe"),
                label: "Notepad".into(),
                exe_path: r"C:\Windows\System32\notepad.exe".into(),
                hwnds: vec![201],
            },
        ];

        model.sync_running_windows(&running, Some(201));
        let mut frame = DockLayoutFrame::default();
        for _ in 0..120 {
            let (f, _) = model.step(1.0 / 60.0);
            frame = f;
        }

        assert_eq!(frame.items.len(), 4);
        assert!(frame.separator_x.is_some(), "separator should show between pinned and unpinned");
        assert!(frame.items[1].running);
        assert!(!frame.items[1].focused);
        assert!(frame.items[3].running);
        assert!(frame.items[3].focused);
    }

    #[test]
    fn launch_bounce_cancels_when_window_appears() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        model.trigger_bounce(1, BounceMode::Launch);
        assert_eq!(model.items[1].bounce.mode(), Some(BounceMode::Launch));

        let running = vec![RunningWindowGroup {
            key: AppKey::from_exe_path("chrome.exe"),
            label: "Chrome".into(),
            exe_path: "chrome.exe".into(),
            hwnds: vec![555],
        }];
        model.sync_running_windows(&running, Some(555));
        assert!(!model.items[1].bounce.is_active());
    }

    #[test]
    fn hover_magnifies_center_item_above_pill() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        let (rest_frame, _) = model.step(0.0);
        let center_item = &rest_frame.items[1];
        let cx = center_item.icon_rect.center_x();
        let cy = center_item.icon_rect.y + center_item.icon_rect.h * 0.5;
        let rest_w = center_item.icon_rect.w;

        model.update_cursor(Some((cx, cy)), false, false);
        let mut hover_frame = rest_frame.clone();
        for _ in 0..120 {
            let (f, _) = model.step(1.0 / 60.0);
            hover_frame = f;
        }
        assert!(hover_frame.items[1].scale > 1.45);
        assert!(hover_frame.items[1].icon_rect.w > rest_w * 1.4);
        assert!(hover_frame.items[1].icon_rect.y < hover_frame.pill_rect.y);
        assert!(hover_frame.tooltip.is_some());
    }

    #[test]
    fn parse_unread_title_patterns() {
        assert_eq!(parse_unread_count_from_title("(3) 微信"), Some(3));
        assert_eq!(parse_unread_count_from_title("QQ (12)"), Some(12));
        assert_eq!(parse_unread_count_from_title("微信 [5条新消息]"), Some(5));
        assert_eq!(parse_unread_count_from_title("飞书 7 条未读"), Some(7));
        assert_eq!(parse_unread_count_from_title("（9）钉钉"), Some(9));
        assert_eq!(parse_unread_count_from_title("【4】消息"), Some(4));
        assert_eq!(parse_unread_count_from_title("Report (2026)"), None);
        assert_eq!(parse_unread_count_from_title("Explorer"), None);
        assert_eq!(parse_unread_count_from_title("(0) Empty"), None);
    }

    #[test]
    fn fitts_law_bottom_edge_hits_icon_and_side_stays_clear() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        let (frame, _) = model.step(0.0);
        let item = &frame.items[1];
        assert_eq!(
            frame.hit_test(item.icon_rect.center_x(), frame.strip_height - 0.5),
            Some(1)
        );
        // Far away from the pill stays completely click-through.
        assert!(!model.is_cursor_interactive(Some((100.0, frame.strip_height - 10.0))));
    }

    #[test]
    fn maximized_window_fades_dock_and_bottom_edge_reveals() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        let (frame0, _) = model.step(0.0);
        let cx = frame0.items[1].icon_rect.center_x();
        let strip_h = model.strip_logical_height();

        // Cursor away from bottom edge with a maximized window fades dock and disables interaction.
        model.update_cursor(Some((cx, 0.0)), false, true);
        let mut faded = frame0.clone();
        for _ in 0..120 {
            let (f, _) = model.step(1.0 / 60.0);
            faded = f;
        }
        assert!(faded.opacity < 0.25);
        assert!(!model.is_cursor_interactive(Some((cx, frame0.pill_rect.y + 10.0))));
        assert_eq!(faded.hit_test(cx, frame0.pill_rect.y + 10.0), None);

        // Touching the bottom edge within the pill span reveals it cleanly.
        model.update_cursor(Some((cx, strip_h - 1.0)), false, true);
        let mut revealed = faded;
        for _ in 0..120 {
            let (f, _) = model.step(1.0 / 60.0);
            revealed = f;
        }
        assert!(revealed.opacity > 0.95);
        assert!(model.is_cursor_interactive(Some((cx, strip_h - 1.0))));
        assert_eq!(revealed.hit_test(cx, strip_h - 1.0), Some(1));
    }

    #[test]
    fn focusing_app_clears_unread_badge() {
        let mut model = DockModel::new(sample_config(), (1920.0, 1080.0));
        let running = vec![RunningWindowGroup {
            key: AppKey::from_exe_path("chrome.exe"),
            label: "Chrome".into(),
            exe_path: "chrome.exe".into(),
            hwnds: vec![77],
        }];
        model.sync_running_windows(&running, None);
        model.set_unread_badge(&AppKey::from_exe_path("chrome.exe"), Some(4));
        assert_eq!(model.items[1].unread_badge, Some(4));

        model.sync_running_windows(&running, Some(77));
        assert_eq!(model.items[1].unread_badge, None);
    }
}
