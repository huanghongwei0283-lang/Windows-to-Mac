use crate::config::ThemeMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedTheme {
    Light,
    Dark,
}

impl ResolvedTheme {
    pub fn resolve(mode: ThemeMode, system_is_light: bool) -> Self {
        match mode {
            ThemeMode::Auto => {
                if system_is_light {
                    Self::Light
                } else {
                    Self::Dark
                }
            }
            ThemeMode::Light => Self::Light,
            ThemeMode::Dark => Self::Dark,
        }
    }
}

/// Straight-alpha RGBA palette values in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockPalette {
    pub theme: ResolvedTheme,
    pub pill_tint_rgba: [f32; 4],
    pub pill_border_outer: [f32; 4],
    pub pill_border_inner_highlight: [f32; 4],
    pub pill_shadow: [f32; 4],
    pub separator_color: [f32; 4],
    pub dot_running: [f32; 4],
    pub dot_focused: [f32; 4],
    pub tooltip_bg: [f32; 4],
    pub tooltip_border: [f32; 4],
    pub tooltip_text: [f32; 4],
    pub fallback_tile_bg: [f32; 4],
    pub fallback_tile_text: [f32; 4],
    // Menu bar
    pub menubar_bg: [f32; 4],
    pub menubar_border: [f32; 4],
    pub menubar_text: [f32; 4],
    pub menubar_muted_text: [f32; 4],
    // Spotlight
    pub spotlight_bg: [f32; 4],
    pub spotlight_input_bg: [f32; 4],
    pub spotlight_selection_bg: [f32; 4],
    // Hover Preview
    pub preview_bg: [f32; 4],
    pub preview_hover_border: [f32; 4],
    pub preview_close_bg: [f32; 4],
    // Desktop Widget
    pub widget_bg: [f32; 4],
    pub widget_accent: [f32; 4],
    pub widget_muted_text: [f32; 4],
}

impl DockPalette {
    pub fn for_theme(theme: ResolvedTheme, glass_opacity: f32) -> Self {
        let opacity = glass_opacity.clamp(0.1, 0.85);
        match theme {
            ResolvedTheme::Light => Self {
                theme,
                pill_tint_rgba: [0.96, 0.97, 0.99, opacity],
                pill_border_outer: [0.0, 0.0, 0.0, 0.14],
                pill_border_inner_highlight: [1.0, 1.0, 1.0, 0.68],
                pill_shadow: [0.0, 0.0, 0.0, 0.18],
                separator_color: [0.0, 0.0, 0.0, 0.18],
                dot_running: [0.18, 0.20, 0.24, 0.65],
                dot_focused: [0.06, 0.08, 0.12, 0.95],
                tooltip_bg: [0.96, 0.97, 0.99, 0.90],
                tooltip_border: [0.0, 0.0, 0.0, 0.12],
                tooltip_text: [0.10, 0.11, 0.14, 0.96],
                fallback_tile_bg: [0.85, 0.88, 0.94, 0.92],
                fallback_tile_text: [0.16, 0.22, 0.34, 0.95],
                menubar_bg: [0.96, 0.97, 0.99, (opacity + 0.08).min(0.76)],
                menubar_border: [0.0, 0.0, 0.0, 0.10],
                menubar_text: [0.09, 0.10, 0.14, 0.95],
                menubar_muted_text: [0.22, 0.25, 0.32, 0.72],
                spotlight_bg: [0.96, 0.97, 0.99, (opacity + 0.28).min(0.84)],
                spotlight_input_bg: [1.0, 1.0, 1.0, 0.45],
                spotlight_selection_bg: [0.12, 0.48, 0.96, 0.86],
                preview_bg: [0.96, 0.97, 0.99, (opacity + 0.22).min(0.82)],
                preview_hover_border: [0.15, 0.50, 0.98, 0.85],
                preview_close_bg: [0.0, 0.0, 0.0, 0.14],
                widget_bg: [0.96, 0.97, 0.99, (opacity + 0.12).min(0.72)],
                widget_accent: [0.92, 0.24, 0.28, 0.96],
                widget_muted_text: [0.22, 0.25, 0.32, 0.65],
            },
            ResolvedTheme::Dark => Self {
                theme,
                pill_tint_rgba: [0.11, 0.12, 0.15, (opacity + 0.08).min(0.88)],
                pill_border_outer: [0.0, 0.0, 0.0, 0.44],
                pill_border_inner_highlight: [1.0, 1.0, 1.0, 0.24],
                pill_shadow: [0.0, 0.0, 0.0, 0.38],
                separator_color: [1.0, 1.0, 1.0, 0.22],
                dot_running: [0.82, 0.85, 0.92, 0.68],
                dot_focused: [1.0, 1.0, 1.0, 0.98],
                tooltip_bg: [0.15, 0.16, 0.19, 0.90],
                tooltip_border: [1.0, 1.0, 1.0, 0.18],
                tooltip_text: [0.95, 0.96, 0.99, 0.96],
                fallback_tile_bg: [0.24, 0.27, 0.34, 0.94],
                fallback_tile_text: [0.92, 0.94, 0.98, 0.96],
                menubar_bg: [0.10, 0.11, 0.14, (opacity + 0.12).min(0.78)],
                menubar_border: [1.0, 1.0, 1.0, 0.12],
                menubar_text: [0.95, 0.96, 0.99, 0.95],
                menubar_muted_text: [0.80, 0.84, 0.92, 0.68],
                spotlight_bg: [0.11, 0.12, 0.15, (opacity + 0.30).min(0.86)],
                spotlight_input_bg: [1.0, 1.0, 1.0, 0.08],
                spotlight_selection_bg: [0.16, 0.52, 0.98, 0.88],
                preview_bg: [0.12, 0.13, 0.16, (opacity + 0.24).min(0.84)],
                preview_hover_border: [0.32, 0.64, 1.0, 0.88],
                preview_close_bg: [1.0, 1.0, 1.0, 0.16],
                widget_bg: [0.10, 0.11, 0.15, (opacity + 0.14).min(0.76)],
                widget_accent: [1.0, 0.32, 0.34, 0.96],
                widget_muted_text: [0.80, 0.84, 0.92, 0.60],
            },
        }
    }
}
