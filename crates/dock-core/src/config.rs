use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub appearance: AppearanceConfig,
    pub animation: AnimationConfig,
    pub behavior: BehaviorConfig,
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
        cfg.behavior.auto_hide = true;
        cfg.pinned.push(PinnedApp {
            name: "Explorer".into(),
            target: r"C:\Windows\explorer.exe".into(),
            args: None,
            icon: None,
        });

        let text = cfg.to_toml_string().expect("serialize");
        let parsed = DockConfig::from_toml_str(&text).expect("deserialize");
        assert_eq!(parsed.appearance.theme, ThemeMode::Dark);
        assert!(parsed.behavior.auto_hide);
        assert_eq!(parsed.pinned.len(), 1);
        assert_eq!(parsed.pinned[0].name, "Explorer");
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
"#;
        let cfg = DockConfig::from_toml_str(raw).expect("parse");
        assert_eq!(cfg.appearance.icon_size, 96.0);
        assert_eq!(cfg.appearance.glass_opacity, 0.85);
        assert_eq!(cfg.animation.max_scale, 1.0);
        assert_eq!(cfg.animation.bounce_height, 0.0);
        assert_eq!(cfg.behavior.edge_reveal_px, 24.0);
    }

    #[test]
    fn empty_toml_uses_defaults() {
        let cfg = DockConfig::from_toml_str("").expect("parse empty");
        assert_eq!(cfg.appearance.icon_size, 50.0);
        assert_eq!(cfg.appearance.theme, ThemeMode::Auto);
        assert!(cfg.behavior.hide_native_taskbar);
        assert!(!cfg.behavior.auto_hide);
    }
}
