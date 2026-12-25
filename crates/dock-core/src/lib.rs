pub mod calendar;
pub mod config;
pub mod layout;
pub mod model;
pub mod spotlight;
pub mod spring;
pub mod theme;

pub use calendar::{CalendarMonth, days_in_month, is_leap_year, weekday_mon0, weekday_zh_full, weekday_zh_short};
pub use config::{
    AnimationConfig, AppearanceConfig, BehaviorConfig, CornerAction, DockConfig, HotCornersConfig,
    IconStyle, MenuBarConfig, MenuBarPosition, NotificationConfig, PinnedApp, PreviewConfig,
    SpotlightConfig, ThemeMode, WidgetConfig, WindowAnimationConfig, merge_pinned_apps,
    reconcile_windows_pin_diff,
};
pub use layout::{DockItemKind, DockLayoutFrame, ItemLayout, RectF, TooltipLayout};
pub use model::{
    AppKey, DockItemState, DockModel, RunningWindowGroup, START_BUTTON_KEY,
    parse_unread_count_from_title,
};
pub use spotlight::{
    SpotlightAction, SpotlightSourceItem, SystemCommand, builtin_commands, eval_math_expr,
    format_math_result, search_spotlight,
};
pub use spring::{BounceMode, BounceState, Spring, SpringParams};
pub use theme::{DockPalette, ResolvedTheme};
