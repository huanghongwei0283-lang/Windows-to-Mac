use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IconStyle {
    #[default]
    MacosGloss,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CornerAction {
    #[default]
    None,
    MissionControl,
    ShowDesktop,
    Spotlight,
    LockScreen,
    StartMenu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub icon_size: f32,
    pub icon_gap: f32,
    pub pill_padding_x: f32,
    pub pill_padding_y: f32,
    pub pill_corner_radius: f32,
    pub bottom_margin: f32,
    pub theme: ThemeMode,
    pub glass_opacity: f32,
    pub icon_style: IconStyle,
    pub apple_builtin_icons: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            icon_size: 50.0,
            icon_gap: 8.0,
            pill_padding_x: 12.0,
            pill_padding_y: 8.0,
            pill_corner_radius: 18.0,
            bottom_margin: 8.0,
            theme: ThemeMode::Auto,
            glass_opacity: 0.42,
            icon_style: IconStyle::MacosGloss,
            apple_builtin_icons: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationConfig {
    pub magnification_enabled: bool,
    pub max_scale: f32,
    pub magnification_radius_icons: f32,
    pub scale_stiffness: f32,
    pub scale_damping: f32,
    pub layout_stiffness: f32,
    pub layout_damping: f32,
    pub hide_stiffness: f32,
    pub hide_damping: f32,
    pub bounce_enabled: bool,
    pub bounce_height: f32,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            magnification_enabled: true,
            max_scale: 1.62,
            magnification_radius_icons: 2.5,
            scale_stiffness: 420.0,
            scale_damping: 30.0,
            layout_stiffness: 380.0,
            layout_damping: 32.0,
            hide_stiffness: 280.0,
            hide_damping: 26.0,
            bounce_enabled: true,
            bounce_height: 18.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub hide_native_taskbar: bool,
    pub auto_hide: bool,
    pub hide_on_fullscreen: bool,
    pub edge_reveal_px: f32,
    pub show_running_unpinned: bool,
    pub show_tooltip: bool,
    pub show_start_button: bool,
    pub restore_desktop_icons_on_exit: bool,
    pub expand_work_area: bool,
    pub maximized_dock_opacity: f32,
    pub disable_os_window_anim: bool,
    pub sync_windows_pinned: bool,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            hide_native_taskbar: true,
            auto_hide: false,
            hide_on_fullscreen: true,
            edge_reveal_px: 4.0,
            show_running_unpinned: true,
            show_tooltip: true,
            show_start_button: true,
            restore_desktop_icons_on_exit: true,
            expand_work_area: true,
            maximized_dock_opacity: 0.16,
            disable_os_window_anim: false,
            sync_windows_pinned: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MenuBarPosition {
    #[default]
    Right,
    Top,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarConfig {
    pub enabled: bool,
    pub position: MenuBarPosition,
    pub side_width: f32,
    pub height: f32,
    pub hide_on_fullscreen: bool,
    pub show_battery: bool,
    pub maximized_opacity: f32,
    pub show_control_center: bool,
    pub show_usb_eject: bool,
}

impl Default for MenuBarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: MenuBarPosition::Right,
            side_width: 46.0,
            height: 28.0,
            hide_on_fullscreen: true,
            show_battery: true,
            maximized_opacity: 0.06,
            show_control_center: true,
            show_usb_eject: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub enabled: bool,
    pub bounce_on_message: bool,
    pub menubar_toast_secs: u32,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bounce_on_message: true,
            menubar_toast_secs: 6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PreviewConfig {
    pub enabled: bool,
    pub hover_delay_ms: u32,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hover_delay_ms: 240,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowAnimationConfig {
    pub enabled: bool,
    pub duration_ms: u32,
}

impl Default for WindowAnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 210,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotlightConfig {
    pub enabled: bool,
    pub hotkey_alt_space: bool,
}

impl Default for SpotlightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey_alt_space: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotCornersConfig {
    pub enabled: bool,
    pub dwell_ms: u32,
    pub top_left: CornerAction,
    pub top_right: CornerAction,
    pub bottom_left: CornerAction,
    pub bottom_right: CornerAction,
}

impl Default for HotCornersConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dwell_ms: 180,
            top_left: CornerAction::MissionControl,
            top_right: CornerAction::None,
            bottom_left: CornerAction::None,
            bottom_right: CornerAction::ShowDesktop,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetConfig {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    pub hide_desktop_icons: bool,
    pub apple_desktop_icons: bool,
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            x: None,
            y: None,
            hide_desktop_icons: false,
            apple_desktop_icons: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedApp {
    pub name: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// Merges Windows 11 taskbar pinned apps (first, in taskbar order) with user
/// config pinned apps while deduplicating by normalized executable/shortcut key
/// and excluding any keys listed in `unpinned_keys`.
pub fn merge_pinned_apps(
    win_pinned: &[PinnedApp],
    config_pinned: &[PinnedApp],
    unpinned_keys: &[String],
) -> Vec<PinnedApp> {
    let norm_key = |target: &str| crate::model::AppKey::from_target(target).0;
    let is_unpinned = |k: &str| unpinned_keys.iter().any(|u| u.eq_ignore_ascii_case(k));

    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<PinnedApp> = Vec::with_capacity(win_pinned.len() + config_pinned.len());

    for app in win_pinned.iter().chain(config_pinned.iter()) {
        let key = norm_key(&app.target);
        if key.is_empty() || is_unpinned(&key) || seen.iter().any(|s| s == &key) {
            continue;
        }
        seen.push(key);
        out.push(app.clone());
    }
    out
}

/// Reconciles live Windows 11 taskbar pin additions/removals against `config.pinned`
/// and `config.unpinned_keys`, leaving custom Dock-only pins untouched.
/// Returns `true` if `config.pinned` or `config.unpinned_keys` changed.
pub fn reconcile_windows_pin_diff(
    config: &mut DockConfig,
    prev_win_keys: &[String],
    next_win_keys: &[String],
) -> bool {
    let mut changed = false;

    for key in next_win_keys {
        if !prev_win_keys.iter().any(|p| p.eq_ignore_ascii_case(key)) {
            let before = config.unpinned_keys.len();
            config.unpinned_keys.retain(|u| !u.eq_ignore_ascii_case(key));
            if config.unpinned_keys.len() != before {
                changed = true;
            }
        }
    }

    for key in prev_win_keys {
        if !next_win_keys.iter().any(|n| n.eq_ignore_ascii_case(key)) {
            let before_pinned = config.pinned.len();
            config
                .pinned
                .retain(|p| !crate::model::AppKey::from_target(&p.target).0.eq_ignore_ascii_case(key));
            if config.pinned.len() != before_pinned {
                changed = true;
            }

            let before_unpinned = config.unpinned_keys.len();
            config.unpinned_keys.retain(|u| !u.eq_ignore_ascii_case(key));
            if config.unpinned_keys.len() != before_unpinned {
                changed = true;
            }
        }
    }

    changed
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub appearance: AppearanceConfig,
    pub animation: AnimationConfig,
    pub behavior: BehaviorConfig,
    pub menubar: MenuBarConfig,
    pub notifications: NotificationConfig,
    pub preview: PreviewConfig,
    pub window_animation: WindowAnimationConfig,
    pub spotlight: SpotlightConfig,
    pub hot_corners: HotCornersConfig,
    pub widgets: WidgetConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpinned_keys: Vec<String>,
    pub pinned: Vec<PinnedApp>,
}

fn clamp_finite(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

impl DockConfig {
    pub fn from_toml_str(input: &str) -> Result<Self, toml::de::Error> {
        let cfg: Self = toml::from_str(input)?;
        Ok(cfg.sanitized())
    }

    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    pub fn sanitized(mut self) -> Self {
        let da = AppearanceConfig::default();
        self.appearance.icon_size = clamp_finite(self.appearance.icon_size, da.icon_size, 28.0, 96.0);
        self.appearance.icon_gap = clamp_finite(self.appearance.icon_gap, da.icon_gap, 2.0, 28.0);
        self.appearance.pill_padding_x =
            clamp_finite(self.appearance.pill_padding_x, da.pill_padding_x, 4.0, 40.0);
        self.appearance.pill_padding_y =
            clamp_finite(self.appearance.pill_padding_y, da.pill_padding_y, 2.0, 24.0);
        self.appearance.pill_corner_radius = clamp_finite(
            self.appearance.pill_corner_radius,
            da.pill_corner_radius,
            0.0,
            40.0,
        );
        self.appearance.bottom_margin =
            clamp_finite(self.appearance.bottom_margin, da.bottom_margin, 0.0, 40.0);
        self.appearance.glass_opacity =
            clamp_finite(self.appearance.glass_opacity, da.glass_opacity, 0.1, 0.85);

        let dn = AnimationConfig::default();
        self.animation.max_scale = clamp_finite(self.animation.max_scale, dn.max_scale, 1.0, 2.2);
        self.animation.magnification_radius_icons = clamp_finite(
            self.animation.magnification_radius_icons,
            dn.magnification_radius_icons,
            0.8,
            6.0,
        );
        self.animation.scale_stiffness =
            clamp_finite(self.animation.scale_stiffness, dn.scale_stiffness, 60.0, 1200.0);
        self.animation.scale_damping =
            clamp_finite(self.animation.scale_damping, dn.scale_damping, 5.0, 120.0);
        self.animation.layout_stiffness =
            clamp_finite(self.animation.layout_stiffness, dn.layout_stiffness, 60.0, 1200.0);
        self.animation.layout_damping =
            clamp_finite(self.animation.layout_damping, dn.layout_damping, 5.0, 120.0);
        self.animation.hide_stiffness =
            clamp_finite(self.animation.hide_stiffness, dn.hide_stiffness, 60.0, 1200.0);
        self.animation.hide_damping =
            clamp_finite(self.animation.hide_damping, dn.hide_damping, 5.0, 120.0);
        self.animation.bounce_height =
            clamp_finite(self.animation.bounce_height, dn.bounce_height, 0.0, 48.0);

        let db = BehaviorConfig::default();
        self.behavior.edge_reveal_px =
            clamp_finite(self.behavior.edge_reveal_px, db.edge_reveal_px, 1.0, 24.0);
        self.behavior.maximized_dock_opacity = clamp_finite(
            self.behavior.maximized_dock_opacity,
            db.maximized_dock_opacity,
            0.0,
            1.0,
        );

        let dm = MenuBarConfig::default();
        self.menubar.side_width =
            clamp_finite(self.menubar.side_width, dm.side_width, 36.0, 64.0);
        self.menubar.height = clamp_finite(self.menubar.height, dm.height, 22.0, 44.0);
        self.menubar.maximized_opacity =
            clamp_finite(self.menubar.maximized_opacity, dm.maximized_opacity, 0.0, 1.0);

        self.notifications.menubar_toast_secs = self.notifications.menubar_toast_secs.clamp(1, 30);

        self.preview.hover_delay_ms = self.preview.hover_delay_ms.clamp(0, 1200);
        self.window_animation.duration_ms = self.window_animation.duration_ms.clamp(120, 700);
        self.hot_corners.dwell_ms = self.hot_corners.dwell_ms.clamp(50, 800);

        if let Some(x) = self.widgets.x
            && !x.is_finite()
        {
            self.widgets.x = None;
        }
        if let Some(y) = self.widgets.y
            && !y.is_finite()
        {
            self.widgets.y = None;
        }

        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_toml() {
        let mut cfg = DockConfig::default();
        cfg.appearance.theme = ThemeMode::Dark;
        cfg.appearance.icon_style = IconStyle::Raw;
        cfg.behavior.auto_hide = true;
        cfg.hot_corners.top_left = CornerAction::Spotlight;
        cfg.pinned.push(PinnedApp {
            name: "Explorer".into(),
            target: r"C:\Windows\explorer.exe".into(),
            args: None,
            icon: None,
        });

        let text = cfg.to_toml_string().expect("serialize");
        let parsed = DockConfig::from_toml_str(&text).expect("deserialize");
        assert_eq!(parsed.appearance.theme, ThemeMode::Dark);
        assert_eq!(parsed.appearance.icon_style, IconStyle::Raw);
        assert!(parsed.behavior.auto_hide);
        assert_eq!(parsed.hot_corners.top_left, CornerAction::Spotlight);
        assert_eq!(parsed.pinned.len(), 1);
        assert_eq!(parsed.pinned[0].name, "Explorer");
    }

    #[test]
    fn v1_config_upgrades_with_v2_defaults() {
        let v1_raw = r#"
[appearance]
icon_size = 52.0
theme = "light"

[behavior]
hide_native_taskbar = true
auto_hide = false

[[pinned]]
name = "Explorer"
target = 'C:\Windows\explorer.exe'
"#;
        let cfg = DockConfig::from_toml_str(v1_raw).expect("parse v1 config");
        assert_eq!(cfg.appearance.icon_size, 52.0);
        assert_eq!(cfg.appearance.icon_style, IconStyle::MacosGloss);
        assert!(cfg.behavior.show_start_button);
        assert!(cfg.behavior.restore_desktop_icons_on_exit);
        assert!(cfg.behavior.expand_work_area);
        assert!(!cfg.behavior.disable_os_window_anim);
        assert!(cfg.behavior.sync_windows_pinned);
        assert!(cfg.appearance.apple_builtin_icons);
        assert!(cfg.menubar.enabled);
        assert!(cfg.menubar.show_control_center);
        assert!(cfg.menubar.show_usb_eject);
        assert!(cfg.notifications.enabled);
        assert!(cfg.notifications.bounce_on_message);
        assert!(cfg.preview.enabled);
        assert!(cfg.window_animation.enabled);
        assert!(cfg.spotlight.enabled);
        assert!(cfg.hot_corners.enabled);
        assert!(cfg.widgets.enabled);
        assert!(cfg.widgets.apple_desktop_icons);
    }

    #[test]
    fn merge_pinned_apps_preserves_windows_order_deduplicates_and_respects_unpinned() {
        let win = vec![
            PinnedApp {
                name: "Antigravity".into(),
                target: r"C:\Users\u\AppData\Local\Programs\Antigravity\Antigravity.exe".into(),
                args: None,
                icon: None,
            },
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
        ];
        let cfg = vec![
            PinnedApp {
                name: "Explorer Dup".into(),
                target: r"C:\Windows\explorer.exe".into(),
                args: None,
                icon: None,
            },
            PinnedApp {
                name: "Terminal".into(),
                target: "wt.exe".into(),
                args: None,
                icon: None,
            },
        ];
        let unpinned = vec!["chrome.exe".to_string()];
        let merged = merge_pinned_apps(&win, &cfg, &unpinned);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].name, "Antigravity");
        assert_eq!(merged[1].name, "Explorer");
        assert_eq!(merged[2].name, "Terminal");
    }

    #[test]
    fn clamps_invalid_values() {
        let raw = r#"
[appearance]
icon_size = 500.0
glass_opacity = 0.99
[animation]
max_scale = 0.2
bounce_height = -10.0
[behavior]
edge_reveal_px = 100.0
maximized_dock_opacity = 2.5
[menubar]
height = 120.0
maximized_opacity = -0.3
[notifications]
menubar_toast_secs = 999
[preview]
hover_delay_ms = 5000
[window_animation]
duration_ms = 20
[hot_corners]
dwell_ms = 9999
"#;
        let cfg = DockConfig::from_toml_str(raw).expect("parse");
        assert_eq!(cfg.appearance.icon_size, 96.0);
        assert_eq!(cfg.appearance.glass_opacity, 0.85);
        assert_eq!(cfg.animation.max_scale, 1.0);
        assert_eq!(cfg.animation.bounce_height, 0.0);
        assert_eq!(cfg.behavior.edge_reveal_px, 24.0);
        assert_eq!(cfg.behavior.maximized_dock_opacity, 1.0);
        assert_eq!(cfg.menubar.height, 44.0);
        assert_eq!(cfg.menubar.maximized_opacity, 0.0);
        assert_eq!(cfg.notifications.menubar_toast_secs, 30);
        assert_eq!(cfg.preview.hover_delay_ms, 1200);
        assert_eq!(cfg.window_animation.duration_ms, 120);
        assert_eq!(cfg.hot_corners.dwell_ms, 800);
    }

    #[test]
    fn empty_toml_uses_defaults() {
        let cfg = DockConfig::from_toml_str("").expect("parse empty");
        assert_eq!(cfg.appearance.icon_size, 50.0);
        assert_eq!(cfg.appearance.theme, ThemeMode::Auto);
        assert_eq!(cfg.appearance.icon_style, IconStyle::MacosGloss);
        assert!(cfg.behavior.hide_native_taskbar);
        assert!(cfg.behavior.show_start_button);
        assert!(!cfg.behavior.auto_hide);
        assert_eq!(cfg.hot_corners.top_right, CornerAction::None);
        assert_eq!(cfg.window_animation.duration_ms, 210);
    }

    #[test]
    fn reconcile_windows_pin_diff_handles_add_remove_repin_and_custom_pins() {
        let mut cfg = DockConfig {
            pinned: vec![
                PinnedApp {
                    name: "Edge".into(),
                    target: r"C:\Program Files\Edge\msedge.exe".into(),
                    args: None,
                    icon: None,
                },
                PinnedApp {
                    name: "CustomTool".into(),
                    target: r"C:\Tools\custom.exe".into(),
                    args: None,
                    icon: None,
                },
            ],
            unpinned_keys: vec!["notepad.exe".into(), "calc.exe".into()],
            ..Default::default()
        };

        // No-op diff returns false.
        let prev = vec!["msedge.exe".into(), "calc.exe".into()];
        assert!(!reconcile_windows_pin_diff(&mut cfg, &prev, &prev));

        // Newly pinned notepad.exe clears unpinned_keys; removed msedge.exe removes legacy copy;
        // removed calc.exe clears stale unpinned entry; custom.exe stays untouched.
        let next = vec!["notepad.exe".into()];
        assert!(reconcile_windows_pin_diff(&mut cfg, &prev, &next));
        assert!(cfg.unpinned_keys.is_empty());
        assert_eq!(cfg.pinned.len(), 1);
        assert_eq!(cfg.pinned[0].name, "CustomTool");
    }

    #[test]
    fn menubar_position_defaults_to_right_and_supports_top_override() {
        let def = DockConfig::default();
        assert_eq!(def.menubar.position, MenuBarPosition::Right);
        assert_eq!(def.menubar.side_width, 46.0);

        let legacy_v06 = r#"
[menubar]
enabled = true
height = 28.0
"#;
        let upgraded = DockConfig::from_toml_str(legacy_v06).expect("parse v0.6 menubar");
        assert_eq!(upgraded.menubar.position, MenuBarPosition::Right);
        assert_eq!(upgraded.menubar.side_width, 46.0);

        let top_cfg = DockConfig::from_toml_str(
            r#"
[menubar]
position = "top"
side_width = 999.0
"#,
        )
        .expect("parse top menubar");
        assert_eq!(top_cfg.menubar.position, MenuBarPosition::Top);
        assert_eq!(top_cfg.menubar.side_width, 64.0);
    }
}
