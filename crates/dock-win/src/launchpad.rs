use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dock_core::{
    AppKey, DockConfig, DockPalette, PinnedApp, RectF, ResolvedTheme, START_BUTTON_KEY, Spring,
    SpringParams,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteTextFormat,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MF_SEPARATOR, MF_STRING, RegisterClassW,
    SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TrackPopupMenu, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::icons::{CachedIcon, IconCache};
use crate::win_util::{MonitorMetrics, resolve_lnk_target};

const PANEL_RADIUS: f32 = 26.0;
const HEADER_H: f32 = 72.0;
const FOOTER_H: f32 = 58.0;
const GRID_PAD_X: f32 = 34.0;
const GRID_PAD_TOP: f32 = 8.0;
const ICON_BASE_SIZE: f32 = 54.0;
const ROWS: usize = 4;

const CTX_OPEN: usize = 5001;
const CTX_PIN: usize = 5002;
const CTX_REVEAL: usize = 5003;

const PWR_SLEEP: usize = 5101;
const PWR_RESTART: usize = 5102;
const PWR_SHUTDOWN: usize = 5103;

pub enum LaunchpadAction {
    LaunchApp {
        target: String,
        args: Option<String>,
        exe_key: String,
        icon_screen_rect: RectF,
        bitmap: Option<ID2D1Bitmap1>,
        is_full_bleed: bool,
    },
    PinToDock(PinnedApp),
    RevealInExplorer(String),
    OpenSettings,
    OpenExplorer,
    OpenNativeStart,
    LockScreen,
    Sleep,
    Restart,
    Shutdown,
}

#[derive(Clone)]
struct LaunchpadApp {
    title: String,
    title_lower: String,
    target: String,
    args: Option<String>,
    exe_key: String,
    icon_source: String,
}

#[derive(Default)]
struct LaunchpadEvents {
    chars: Vec<char>,
    backspace: bool,
    escape: bool,
    enter: bool,
    page_delta: i32,
    wheel_delta: i32,
    dismiss: bool,
    mouse_pos: Option<(i32, i32)>,
    left_click: Option<(i32, i32)>,
    right_click: Option<(i32, i32)>,
}

thread_local! {
    static LP_EVENTS: RefCell<LaunchpadEvents> = RefCell::new(LaunchpadEvents::default());
}

struct FooterButtons {
    settings: RectF,
    explorer: RectF,
    native_start: RectF,
    lock: RectF,
    power: RectF,
    prev_arrow: RectF,
    next_arrow: RectF,
    clear_search: RectF,
    page_dots: Vec<RectF>,
}

pub struct LaunchpadOverlay {
    hwnd: HWND,
    surface: GlassSurface,
    d2d_factory: ID2D1Factory1,
    search_fmt: IDWriteTextFormat,
    label_fmt: IDWriteTextFormat,
    pill_fmt: IDWriteTextFormat,
    hint_fmt: IDWriteTextFormat,
    monitor: MonitorMetrics,
    panel_w: f32,
    panel_h: f32,
    pos_phys: (i32, i32),
    open: bool,
    window_shown: bool,
    in_popup_menu: bool,
    open_spring: Spring,
    page_spring: Spring,
    hover_spring: Spring,
    hovered_slot: Option<usize>,
    current_page: usize,
    query: String,
    all_apps: Vec<LaunchpadApp>,
    filtered_indices: Vec<usize>,
    catalog_dirty: bool,
    opened_at: Instant,
    last_wheel_at: Instant,
    last_render_key: u64,
}

impl LaunchpadOverlay {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
    ) -> Result<Self> {
        let class_name = w!("SilkDockLaunchpadClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(launchpad_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let (panel_w, panel_h, x, y, w_px, h_px) = compute_panel_geometry(monitor);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name,
                w!("SilkDock Launchpad"),
                WS_POPUP,
                x,
                y,
                w_px,
                h_px,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let surface = GlassSurface::new(core, hwnd, w_px as u32, h_px as u32, monitor.scale)?;
        let search_fmt = make_fmt(
            core,
            14.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?;
        let label_fmt = make_fmt(
            core,
            11.8,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            true,
        )?;
        let pill_fmt = make_fmt(
            core,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?;
        let hint_fmt = make_fmt(
            core,
            11.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?;

        Ok(Self {
            hwnd,
            surface,
            d2d_factory: core.d2d_factory.clone(),
            search_fmt,
            label_fmt,
            pill_fmt,
            hint_fmt,
            monitor,
            panel_w,
            panel_h,
            pos_phys: (x, y),
            open: false,
            window_shown: false,
            in_popup_menu: false,
            open_spring: Spring::new(0.0),
            page_spring: Spring::new(0.0),
            hover_spring: Spring::new(0.0),
            hovered_slot: None,
            current_page: 0,
            query: String::new(),
            all_apps: Vec::new(),
            filtered_indices: Vec::new(),
            catalog_dirty: true,
            opened_at: Instant::now(),
            last_wheel_at: Instant::now() - Duration::from_secs(1),
            last_render_key: 0,
        })
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn invalidate_app_cache(&mut self) {
        self.catalog_dirty = true;
    }

    pub fn set_monitor(&mut self, monitor: MonitorMetrics) {
        if self.monitor == monitor {
            return;
        }
        self.monitor = monitor;
        let (pw, ph, x, y, w_px, h_px) = compute_panel_geometry(monitor);
        self.panel_w = pw;
        self.panel_h = ph;
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
        }
        let _ = self.surface.resize(w_px as u32, h_px as u32, monitor.scale);
        self.last_render_key = 0;
    }

    pub fn toggle(&mut self, config: &DockConfig, now: Instant) {
        if self.open {
            self.close();
        } else {
            self.open(config, now);
        }
    }

    pub fn open(&mut self, config: &DockConfig, now: Instant) {
        if self.catalog_dirty || self.all_apps.is_empty() {
            self.all_apps = scan_launchpad_apps(config);
            self.catalog_dirty = false;
        }
        self.query.clear();
        self.apply_filter();
        self.current_page = 0;
        self.page_spring.snap(0.0);
        self.hovered_slot = None;
        self.hover_spring.snap(0.0);

        self.open = true;
        self.window_shown = true;
        self.opened_at = now;
        self.open_spring.snap(0.0);
        self.open_spring.set_target(1.0);
        self.last_render_key = 0;
        LP_EVENTS.with(|e| *e.borrow_mut() = LaunchpadEvents::default());

        let (pw, ph, x, y, w_px, h_px) = compute_panel_geometry(self.monitor);
        self.panel_w = pw;
        self.panel_h = ph;
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w_px,
                h_px,
                SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.open_spring.set_target(0.0);
        LP_EVENTS.with(|e| *e.borrow_mut() = LaunchpadEvents::default());
    }

    pub fn hide_immediately(&mut self) {
        self.open = false;
        self.open_spring.snap(0.0);
        LP_EVENTS.with(|e| *e.borrow_mut() = LaunchpadEvents::default());
        if self.window_shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.window_shown = false;
        }
    }

    fn cols(&self) -> usize {
        if self.panel_w < 740.0 { 5 } else { 6 }
    }

    fn per_page(&self) -> usize {
        self.cols() * ROWS
    }

    fn page_count(&self) -> usize {
        let per = self.per_page();
        if self.filtered_indices.is_empty() {
            1
        } else {
            self.filtered_indices.len().div_ceil(per)
        }
    }

    fn apply_filter(&mut self) {
        let q = self.query.trim().to_lowercase();
        self.filtered_indices.clear();
        for (idx, app) in self.all_apps.iter().enumerate() {
            if q.is_empty()
                || app.title_lower.contains(&q)
                || app.exe_key.contains(&q)
            {
                self.filtered_indices.push(idx);
            }
        }
        let max_page = self.page_count().saturating_sub(1);
        if self.current_page > max_page {
            self.current_page = max_page;
            self.page_spring.set_target(max_page as f32);
        }
    }

    fn layout_footer_and_nav(&self) -> FooterButtons {
        let pw = self.panel_w;
        let ph = self.panel_h;
        let btn_y = ph - 43.0;
        let btn_h = 28.0;

        let settings = RectF::new(28.0, btn_y, 56.0, btn_h);
        let explorer = RectF::new(92.0, btn_y, 56.0, btn_h);

        let power = RectF::new(pw - 92.0, btn_y, 64.0, btn_h);
        let lock = RectF::new(pw - 154.0, btn_y, 54.0, btn_h);
        let native_start = RectF::new(pw - 234.0, btn_y, 72.0, btn_h);

        let grid_mid_y = HEADER_H + (ph - HEADER_H - FOOTER_H) * 0.5;
        let prev_arrow = RectF::new(6.0, grid_mid_y - 24.0, 26.0, 48.0);
        let next_arrow = RectF::new(pw - 32.0, grid_mid_y - 24.0, 26.0, 48.0);

        let search_w = (pw * 0.36).clamp(240.0, 320.0);
        let search_x = (pw - search_w) * 0.5;
        let clear_search = RectF::new(search_x + search_w - 30.0, 18.0, 26.0, 36.0);

        let pages = self.page_count();
        let mut page_dots = Vec::with_capacity(pages);
        if pages > 1 {
            let gap = 10.0;
            let active_w = 18.0;
            let dot_w = 7.0;
            let total_w = active_w + (pages - 1) as f32 * dot_w + (pages - 1) as f32 * gap;
            let mut x = (pw - total_w) * 0.5;
            let cy = btn_y + btn_h * 0.5;
            for p in 0..pages {
                let w = if p == self.current_page { active_w } else { dot_w };
                page_dots.push(RectF::new(x - 4.0, cy - 10.0, w + 8.0, 20.0));
                x += w + gap;
            }
        }

        FooterButtons {
            settings,
            explorer,
            native_start,
            lock,
            power,
            prev_arrow,
            next_arrow,
            clear_search,
            page_dots,
        }
    }

    fn cell_rect(&self, slot: usize) -> RectF {
        let cols = self.cols();
        let col = slot % cols;
        let row = slot / cols;
        let grid_w = self.panel_w - GRID_PAD_X * 2.0;
        let grid_h = self.panel_h - HEADER_H - FOOTER_H - GRID_PAD_TOP;
        let cell_w = grid_w / cols as f32;
        let cell_h = grid_h / ROWS as f32;
        RectF::new(
            GRID_PAD_X + col as f32 * cell_w,
            HEADER_H + GRID_PAD_TOP + row as f32 * cell_h,
            cell_w,
            cell_h,
        )
    }

    fn hit_test_slot(&self, lx: f32, ly: f32) -> Option<(usize /* slot */, usize /* app_idx */)> {
        if ly < HEADER_H || ly > self.panel_h - FOOTER_H {
            return None;
        }
        let cols = self.cols();
        let grid_w = self.panel_w - GRID_PAD_X * 2.0;
        let grid_h = self.panel_h - HEADER_H - FOOTER_H - GRID_PAD_TOP;
        if lx < GRID_PAD_X || lx >= GRID_PAD_X + grid_w {
            return None;
        }
        let col = ((lx - GRID_PAD_X) / (grid_w / cols as f32)) as usize;
        let row = ((ly - HEADER_H - GRID_PAD_TOP) / (grid_h / ROWS as f32)) as usize;
        if col >= cols || row >= ROWS {
            return None;
        }
        let slot = row * cols + col;
        let global_pos = self.current_page * self.per_page() + slot;
        let app_idx = *self.filtered_indices.get(global_pos)?;
        Some((slot, app_idx))
    }

    fn screen_rect_for_icon(&self, cell: RectF) -> RectF {
        let icon_x = cell.x + (cell.w - ICON_BASE_SIZE) * 0.5;
        let icon_y = cell.y + (cell.h - ICON_BASE_SIZE - 20.0) * 0.5;
        let dx = (self.pos_phys.0 - self.monitor.left) as f32 / self.monitor.scale;
        let dy = (self.pos_phys.1 - self.monitor.top) as f32 / self.monitor.scale;
        RectF::new(dx + icon_x, dy + icon_y, ICON_BASE_SIZE, ICON_BASE_SIZE)
    }

    fn show_tile_context_menu(&mut self, sx: i32, sy: i32) -> Option<usize> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        self.in_popup_menu = true;
        let cmd = unsafe {
            let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN, w!("打开应用"));
            let _ = AppendMenuW(menu, MF_STRING, CTX_PIN, w!("固定到 Dock"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, CTX_REVEAL, w!("打开文件所在位置"));
            let _ = SetForegroundWindow(self.hwnd);
            let res = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                sx,
                sy,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            res
        };
        self.in_popup_menu = false;
        (cmd.0 > 0).then_some(cmd.0 as usize)
    }

    fn show_power_menu(&mut self, btn: RectF) -> Option<LaunchpadAction> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        let s = self.monitor.scale;
        let sx = self.pos_phys.0 + ((btn.x + btn.w) * s) as i32;
        let sy = self.pos_phys.1 + (btn.y * s) as i32 - 4;
        self.in_popup_menu = true;
        let cmd = unsafe {
            let _ = AppendMenuW(menu, MF_STRING, PWR_SLEEP, w!("睡眠"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, PWR_RESTART, w!("重新启动"));
            let _ = AppendMenuW(menu, MF_STRING, PWR_SHUTDOWN, w!("关机"));
            let _ = SetForegroundWindow(self.hwnd);
            let res = TrackPopupMenu(
                menu,
                TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                sx,
                sy,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            res
        };
        self.in_popup_menu = false;
        match cmd.0 as usize {
            PWR_SLEEP => Some(LaunchpadAction::Sleep),
            PWR_RESTART => Some(LaunchpadAction::Restart),
            PWR_SHUTDOWN => Some(LaunchpadAction::Shutdown),
            _ => None,
        }
    }

    pub fn tick(
        &mut self,
        dt: f32,
        now: Instant,
        _config: &DockConfig,
        palette: &DockPalette,
        icons: &mut IconCache,
    ) -> (bool /* animating */, Option<LaunchpadAction>) {
        if !self.open && !self.window_shown {
            return (false, None);
        }

        let ev = LP_EVENTS.with(|c| std::mem::take(&mut *c.borrow_mut()));
        let mut action: Option<LaunchpadAction> = None;

        if self.open {
            if ev.escape
                || (ev.dismiss
                    && !self.in_popup_menu
                    && now.duration_since(self.opened_at) > Duration::from_millis(180))
            {
                self.close();
            }

            let mut query_changed = false;
            for ch in ev.chars {
                if !ch.is_control() {
                    self.query.push(ch);
                    query_changed = true;
                }
            }
            if ev.backspace && self.query.pop().is_some() {
                query_changed = true;
            }
            if query_changed {
                self.current_page = 0;
                self.apply_filter();
                self.page_spring.set_target(0.0);
                self.hovered_slot = None;
                self.last_render_key = 0;
            }

            let pages = self.page_count();
            let mut page_step = ev.page_delta;
            if ev.wheel_delta != 0 && now.duration_since(self.last_wheel_at) >= Duration::from_millis(110) {
                page_step += if ev.wheel_delta < 0 { 1 } else { -1 };
                self.last_wheel_at = now;
            }
            if page_step != 0 && pages > 1 {
                let next = (self.current_page as i32 + page_step).clamp(0, (pages - 1) as i32) as usize;
                if next != self.current_page {
                    self.current_page = next;
                    self.page_spring.set_target(next as f32);
                    self.hovered_slot = None;
                    self.last_render_key = 0;
                }
            }

            if let Some((sx, sy)) = ev.mouse_pos {
                let lx = (sx - self.pos_phys.0) as f32 / self.monitor.scale;
                let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
                let next_hover = self.hit_test_slot(lx, ly).map(|(slot, _)| slot);
                if next_hover != self.hovered_slot {
                    self.hovered_slot = next_hover;
                    self.hover_spring.snap(0.0);
                    self.hover_spring.set_target(if next_hover.is_some() { 1.0 } else { 0.0 });
                    self.last_render_key = 0;
                }
            }

            if ev.enter
                && let Some(app_idx) = self
                    .hovered_slot
                    .and_then(|slot| self.filtered_indices.get(self.current_page * self.per_page() + slot).copied())
                    .or_else(|| self.filtered_indices.get(self.current_page * self.per_page()).copied())
            {
                let slot = self.hovered_slot.unwrap_or(0);
                let cell = self.cell_rect(slot);
                let app = self.all_apps[app_idx].clone();
                let icon_rect = self.screen_rect_for_icon(cell);
                let ctx = self.surface.d2d().clone();
                let cached = icons.get_or_load(&ctx, &format!("lp:{}", app.exe_key), &app.icon_source, None);
                action = Some(LaunchpadAction::LaunchApp {
                    target: app.target,
                    args: app.args,
                    exe_key: app.exe_key,
                    icon_screen_rect: icon_rect,
                    bitmap: cached.bitmap,
                    is_full_bleed: cached.is_full_bleed,
                });
                self.close();
            }

            let buttons = self.layout_footer_and_nav();
            if let Some((sx, sy)) = ev.left_click {
                let lx = (sx - self.pos_phys.0) as f32 / self.monitor.scale;
                let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
                if !self.query.is_empty() && buttons.clear_search.contains(lx, ly) {
                    self.query.clear();
                    self.current_page = 0;
                    self.apply_filter();
                    self.page_spring.set_target(0.0);
                    self.last_render_key = 0;
                } else if buttons.settings.contains(lx, ly) {
                    action = Some(LaunchpadAction::OpenSettings);
                    self.close();
                } else if buttons.explorer.contains(lx, ly) {
                    action = Some(LaunchpadAction::OpenExplorer);
                    self.close();
                } else if buttons.native_start.contains(lx, ly) {
                    action = Some(LaunchpadAction::OpenNativeStart);
                    self.hide_immediately();
                } else if buttons.lock.contains(lx, ly) {
                    action = Some(LaunchpadAction::LockScreen);
                    self.hide_immediately();
                } else if buttons.power.contains(lx, ly) {
                    if let Some(p_act) = self.show_power_menu(buttons.power) {
                        action = Some(p_act);
                        self.hide_immediately();
                    }
                } else if pages > 1 && buttons.prev_arrow.contains(lx, ly) && self.current_page > 0 {
                    self.current_page -= 1;
                    self.page_spring.set_target(self.current_page as f32);
                    self.hovered_slot = None;
                    self.last_render_key = 0;
                } else if pages > 1
                    && buttons.next_arrow.contains(lx, ly)
                    && self.current_page + 1 < pages
                {
                    self.current_page += 1;
                    self.page_spring.set_target(self.current_page as f32);
                    self.hovered_slot = None;
                    self.last_render_key = 0;
                } else if let Some((dot_idx, _)) = buttons
                    .page_dots
                    .iter()
                    .enumerate()
                    .find(|(_, r)| r.contains(lx, ly))
                {
                    self.current_page = dot_idx;
                    self.page_spring.set_target(dot_idx as f32);
                    self.hovered_slot = None;
                    self.last_render_key = 0;
                } else if let Some((slot, app_idx)) = self.hit_test_slot(lx, ly) {
                    let cell = self.cell_rect(slot);
                    let app = self.all_apps[app_idx].clone();
                    let icon_rect = self.screen_rect_for_icon(cell);
                    let ctx = self.surface.d2d().clone();
                    let cached = icons.get_or_load(
                        &ctx,
                        &format!("lp:{}", app.exe_key),
                        &app.icon_source,
                        None,
                    );
                    action = Some(LaunchpadAction::LaunchApp {
                        target: app.target,
                        args: app.args,
                        exe_key: app.exe_key,
                        icon_screen_rect: icon_rect,
                        bitmap: cached.bitmap,
                        is_full_bleed: cached.is_full_bleed,
                    });
                    self.close();
                }
            }

            if let Some((sx, sy)) = ev.right_click {
                let lx = (sx - self.pos_phys.0) as f32 / self.monitor.scale;
                let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
                if let Some((slot, app_idx)) = self.hit_test_slot(lx, ly) {
                    let app = self.all_apps[app_idx].clone();
                    let cell = self.cell_rect(slot);
                    if let Some(cmd) = self.show_tile_context_menu(sx, sy) {
                        match cmd {
                            CTX_OPEN => {
                                let icon_rect = self.screen_rect_for_icon(cell);
                                let ctx = self.surface.d2d().clone();
                                let cached = icons.get_or_load(
                                    &ctx,
                                    &format!("lp:{}", app.exe_key),
                                    &app.icon_source,
                                    None,
                                );
                                action = Some(LaunchpadAction::LaunchApp {
                                    target: app.target,
                                    args: app.args,
                                    exe_key: app.exe_key,
                                    icon_screen_rect: icon_rect,
                                    bitmap: cached.bitmap,
                                    is_full_bleed: cached.is_full_bleed,
                                });
                                self.close();
                            }
                            CTX_PIN => {
                                action = Some(LaunchpadAction::PinToDock(PinnedApp {
                                    name: app.title,
                                    target: app.target,
                                    args: app.args,
                                    icon: None,
                                }));
                            }
                            CTX_REVEAL => {
                                action = Some(LaunchpadAction::RevealInExplorer(app.icon_source));
                                self.close();
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        let open_anim = self.open_spring.step(dt, SpringParams::new(360.0, 28.0));
        let page_anim = self.page_spring.step(dt, SpringParams::new(300.0, 30.0));
        let hover_anim = self.hover_spring.step(dt, SpringParams::new(420.0, 26.0));
        let animating = open_anim || page_anim || hover_anim;

        let alpha = self.open_spring.value.clamp(0.0, 1.0);
        if !self.open && alpha <= 0.02 {
            if self.window_shown {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.window_shown = false;
            }
            return (false, action);
        }

        let render_key = compute_render_key(
            (alpha * 200.0) as u64,
            (self.page_spring.value * 100.0) as u64,
            (self.hover_spring.value * 100.0) as u64,
            self.hovered_slot,
            self.current_page,
            &self.query,
            self.filtered_indices.len(),
            palette.theme == ResolvedTheme::Light,
        );
        if animating || render_key != self.last_render_key {
            self.last_render_key = render_key;
            self.render(alpha, palette, icons);
        }

        (animating, action)
    }

    fn render(&mut self, alpha: f32, palette: &DockPalette, icons: &mut IconCache) {
        let s = self.monitor.scale;
        let pw = self.panel_w;
        let ph = self.panel_h;
        let is_light = palette.theme == ResolvedTheme::Light;

        let slide_y = (1.0 - alpha) * 18.0;
        let scale = 0.92 + 0.08 * alpha;
        let draw_w = pw * scale;
        let draw_h = ph * scale;
        let ox = (pw - draw_w) * 0.5;
        let oy = (ph - draw_h) * 0.5 + slide_y;

        let glass_bg = if is_light {
            [0.95, 0.96, 0.985, 0.62 * alpha]
        } else {
            [0.10, 0.11, 0.14, 0.64 * alpha]
        };

        let _ = self.surface.set_opacity(alpha);
        let _ = self.surface.update_glass_rect(
            ox * s,
            oy * s,
            draw_w * s,
            draw_h * s,
            PANEL_RADIUS * scale * s,
            glass_bg,
            alpha,
        );

        let fg = if is_light {
            [0.09, 0.10, 0.13, 0.96 * alpha]
        } else {
            [0.96, 0.97, 0.99, 0.96 * alpha]
        };
        let muted = if is_light {
            [0.24, 0.27, 0.34, 0.68 * alpha]
        } else {
            [0.84, 0.87, 0.94, 0.66 * alpha]
        };
        let border_col = if is_light {
            [1.0, 1.0, 1.0, 0.62 * alpha]
        } else {
            [1.0, 1.0, 1.0, 0.16 * alpha]
        };
        let pill_bg = if is_light {
            [1.0, 1.0, 1.0, 0.50 * alpha]
        } else {
            [1.0, 1.0, 1.0, 0.11 * alpha]
        };

        self.surface.begin_draw();
        let ctx = self.surface.d2d();
        unsafe {
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        // Apply gentle zoom+slide transform centered on the panel.
        let mat = windows_numerics::Matrix3x2 {
            m11: scale,
            m12: 0.0,
            m21: 0.0,
            m22: scale,
            m31: ox,
            m32: oy,
        };
        unsafe {
            ctx.SetTransform(&mat);
        }

        let panel_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: pw - 0.5,
                bottom: ph - 0.5,
            },
            radiusX: PANEL_RADIUS,
            radiusY: PANEL_RADIUS,
        };
        if let Ok(br) = make_brush(ctx, border_col) {
            unsafe {
                ctx.DrawRoundedRectangle(&panel_rr, &br, 1.0, None);
            }
        }
        // Subtle top specular highlight rim.
        if let Ok(spec) = make_vertical_gradient(
            ctx,
            0.0,
            40.0,
            [1.0, 1.0, 1.0, if is_light { 0.45 } else { 0.14 } * alpha],
            [1.0, 1.0, 1.0, 0.0],
        ) {
            let rim = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: pw - 1.0,
                    bottom: 42.0,
                },
                radiusX: PANEL_RADIUS,
                radiusY: PANEL_RADIUS,
            };
            unsafe {
                ctx.FillRoundedRectangle(&rim, &spec);
            }
        }

        // Header: Centered Apple frosted search pill.
        let search_w = (pw * 0.36).clamp(240.0, 320.0);
        let search_x = (pw - search_w) * 0.5;
        let search_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: search_x,
                top: 18.0,
                right: search_x + search_w,
                bottom: 54.0,
            },
            radiusX: 18.0,
            radiusY: 18.0,
        };
        if let Ok(sb) = make_brush(ctx, pill_bg) {
            unsafe {
                ctx.FillRoundedRectangle(&search_rr, &sb);
            }
        }
        if let Ok(sr) = make_brush(ctx, border_col) {
            unsafe {
                ctx.DrawRoundedRectangle(&search_rr, &sr, 0.85, None);
            }
        }
        // Magnifying glass glyph.
        if let Ok(mb) = make_brush(ctx, muted) {
            let gx = search_x + 19.0;
            let gy = 35.0;
            let lens = D2D1_ELLIPSE {
                point: Vector2 { x: gx, y: gy },
                radiusX: 5.5,
                radiusY: 5.5,
            };
            unsafe {
                ctx.DrawEllipse(&lens, &mb, 1.4, None);
                ctx.DrawLine(
                    Vector2 {
                        x: gx + 4.0,
                        y: gy + 4.0,
                    },
                    Vector2 {
                        x: gx + 8.0,
                        y: gy + 8.0,
                    },
                    &mb,
                    1.5,
                    None,
                );
            }
        }
        let search_text = if self.query.is_empty() {
            "搜索应用…"
        } else {
            self.query.as_str()
        };
        let search_color = if self.query.is_empty() { muted } else { fg };
        if let Ok(stb) = make_brush(ctx, search_color) {
            let wide: Vec<u16> = search_text.encode_utf16().collect();
            let tr = D2D_RECT_F {
                left: search_x + 36.0,
                top: 18.0,
                right: search_x + search_w - 32.0,
                bottom: 54.0,
            };
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.search_fmt,
                    &tr,
                    &stb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        if !self.query.is_empty()
            && let Ok(cb) = make_brush(ctx, muted)
        {
            let clear_wide: Vec<u16> = "×".encode_utf16().collect();
            let cr = D2D_RECT_F {
                left: search_x + search_w - 30.0,
                top: 18.0,
                right: search_x + search_w - 4.0,
                bottom: 54.0,
            };
            unsafe {
                ctx.DrawText(
                    &clear_wide,
                    &self.hint_fmt,
                    &cr,
                    &cb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // App Grid viewport with smooth horizontal spring pagination.
        let grid_clip = D2D_RECT_F {
            left: 24.0,
            top: HEADER_H,
            right: pw - 24.0,
            bottom: ph - FOOTER_H,
        };
        unsafe {
            ctx.PushAxisAlignedClip(&grid_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let per_page = self.per_page();
        let pages = self.page_count();
        let cur_f = self.page_spring.value;
        let first_p = (cur_f.floor() as isize - 1).max(0) as usize;
        let last_p = (cur_f.ceil() as isize + 1).min((pages.saturating_sub(1)) as isize) as usize;

        if self.filtered_indices.is_empty() {
            if let Ok(mb) = make_brush(ctx, muted) {
                let empty_wide: Vec<u16> = "没有找到匹配的应用".encode_utf16().collect();
                let er = D2D_RECT_F {
                    left: 0.0,
                    top: HEADER_H + 60.0,
                    right: pw,
                    bottom: ph - FOOTER_H - 60.0,
                };
                unsafe {
                    ctx.DrawText(
                        &empty_wide,
                        &self.search_fmt,
                        &er,
                        &mb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        } else {
            for p in first_p..=last_p {
                let page_dx = (p as f32 - cur_f) * (pw - 40.0);
                let start = p * per_page;
                let end = (start + per_page).min(self.filtered_indices.len());
                for (slot, &app_idx) in self.filtered_indices[start..end].iter().enumerate() {
                    let app = &self.all_apps[app_idx];
                    let base = self.cell_rect(slot);
                    let cell = RectF::new(base.x + page_dx, base.y, base.w, base.h);
                    let is_hovered = p == self.current_page && self.hovered_slot == Some(slot);
                    let hover_t = if is_hovered {
                        self.hover_spring.value.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };

                    if hover_t > 0.01 {
                        let hover_bg = if is_light {
                            [1.0, 1.0, 1.0, 0.42 * hover_t * alpha]
                        } else {
                            [1.0, 1.0, 1.0, 0.13 * hover_t * alpha]
                        };
                        if let Ok(hb) = make_brush(ctx, hover_bg) {
                            let hrr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cell.x + 8.0,
                                    top: cell.y + 4.0,
                                    right: cell.x + cell.w - 8.0,
                                    bottom: cell.y + cell.h - 4.0,
                                },
                                radiusX: 16.0,
                                radiusY: 16.0,
                            };
                            unsafe {
                                ctx.FillRoundedRectangle(&hrr, &hb);
                            }
                        }
                    }

                    let icon_size = ICON_BASE_SIZE * (1.0 + 0.09 * hover_t);
                    let icon_rect = RectF::new(
                        cell.x + (cell.w - icon_size) * 0.5,
                        cell.y + (cell.h - ICON_BASE_SIZE - 20.0) * 0.5
                            - (icon_size - ICON_BASE_SIZE) * 0.5,
                        icon_size,
                        icon_size,
                    );
                    let cached = icons.get_or_load(
                        ctx,
                        &format!("lp:{}", app.exe_key),
                        &app.icon_source,
                        None,
                    );
                    draw_launchpad_squircle(
                        &self.d2d_factory,
                        ctx,
                        icon_rect,
                        &cached,
                        is_light,
                        alpha,
                    );

                    if let Ok(tb) = make_brush(ctx, fg) {
                        let label_wide: Vec<u16> = app.title.encode_utf16().collect();
                        let lr = D2D_RECT_F {
                            left: cell.x + 6.0,
                            top: cell.y + cell.h - 27.0,
                            right: cell.x + cell.w - 6.0,
                            bottom: cell.y + cell.h - 5.0,
                        };
                        unsafe {
                            ctx.DrawText(
                                &label_wide,
                                &self.label_fmt,
                                &lr,
                                &tb,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
            }
        }

        unsafe {
            ctx.PopAxisAlignedClip();
        }

        // Page navigation arrows on sides when > 1 page.
        let buttons = self.layout_footer_and_nav();
        if pages > 1 {
            if self.current_page > 0 {
                draw_pill_label(ctx, &self.hint_fmt, buttons.prev_arrow, "‹", pill_bg, fg, 12.0);
            }
            if self.current_page + 1 < pages {
                draw_pill_label(ctx, &self.hint_fmt, buttons.next_arrow, "›", pill_bg, fg, 12.0);
            }
        }

        // Footer separator & utility controls.
        let sep_y = ph - FOOTER_H;
        if let Ok(sb) = make_brush(
            ctx,
            if is_light {
                [0.0, 0.0, 0.0, 0.07 * alpha]
            } else {
                [1.0, 1.0, 1.0, 0.09 * alpha]
            },
        ) {
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: 24.0,
                        y: sep_y,
                    },
                    Vector2 {
                        x: pw - 24.0,
                        y: sep_y,
                    },
                    &sb,
                    1.0,
                    None,
                );
            }
        }

        draw_pill_label(ctx, &self.pill_fmt, buttons.settings, "设置", pill_bg, fg, 10.0);
        draw_pill_label(ctx, &self.pill_fmt, buttons.explorer, "访达", pill_bg, fg, 10.0);
        draw_pill_label(
            ctx,
            &self.pill_fmt,
            buttons.native_start,
            "原生开始",
            pill_bg,
            muted,
            10.0,
        );
        draw_pill_label(ctx, &self.pill_fmt, buttons.lock, "锁定", pill_bg, fg, 10.0);
        draw_pill_label(
            ctx,
            &self.pill_fmt,
            buttons.power,
            "电源 ▾",
            [0.95, 0.30, 0.26, if is_light { 0.16 } else { 0.24 } * alpha],
            fg,
            10.0,
        );

        // Centered macOS page indicator dots.
        if pages > 1 {
            for (p, r) in buttons.page_dots.iter().enumerate() {
                let active = p == self.current_page;
                let dot_color = if active {
                    [0.12, 0.50, 0.98, 0.92 * alpha]
                } else if is_light {
                    [0.18, 0.22, 0.30, 0.28 * alpha]
                } else {
                    [1.0, 1.0, 1.0, 0.32 * alpha]
                };
                if let Ok(db) = make_brush(ctx, dot_color) {
                    let dr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: r.x + 4.0,
                            top: r.y + 6.5,
                            right: r.x + r.w - 4.0,
                            bottom: r.y + r.h - 6.5,
                        },
                        radiusX: 3.5,
                        radiusY: 3.5,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&dr, &db);
                    }
                }
            }
        }

        unsafe {
            ctx.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for LaunchpadOverlay {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn compute_panel_geometry(monitor: MonitorMetrics) -> (f32, f32, i32, i32, i32, i32) {
    let s = monitor.scale.max(0.5);
    let lw = monitor.width as f32 / s;
    let lh = monitor.height as f32 / s;
    let pw = (lw * 0.86).clamp(560.0, 900.0);
    let ph = (lh * 0.78).clamp(440.0, 600.0);
    let w_px = (pw * s).ceil() as i32;
    let h_px = (ph * s).ceil() as i32;
    let x = monitor.left + (monitor.width - w_px) / 2;
    let y = monitor.top + (monitor.height - h_px) / 2;
    (pw, ph, x, y, w_px, h_px)
}

fn draw_pill_label(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    rect: RectF,
    label: &str,
    bg: [f32; 4],
    fg: [f32; 4],
    radius: f32,
) {
    if let Ok(b) = make_brush(ctx, bg) {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.x,
                top: rect.y,
                right: rect.x + rect.w,
                bottom: rect.y + rect.h,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            ctx.FillRoundedRectangle(&rr, &b);
        }
    }
    if let Ok(tb) = make_brush(ctx, fg) {
        let wide: Vec<u16> = label.encode_utf16().collect();
        let tr = D2D_RECT_F {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.w,
            bottom: rect.y + rect.h,
        };
        unsafe {
            ctx.DrawText(
                &wide,
                fmt,
                &tr,
                &tb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn draw_launchpad_squircle(
    factory: &ID2D1Factory1,
    ctx: &ID2D1DeviceContext,
    ir: RectF,
    cached: &CachedIcon,
    is_light: bool,
    alpha: f32,
) {
    let radius = ir.w * 0.23;
    let rect = D2D_RECT_F {
        left: ir.x,
        top: ir.y,
        right: ir.x + ir.w,
        bottom: ir.y + ir.h,
    };
    // Soft drop shadow beneath squircle.
    if let Ok(sh) = make_brush(ctx, [0.0, 0.0, 0.0, 0.18 * alpha]) {
        let srr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.left + 1.0,
                top: rect.top + 3.0,
                right: rect.right - 1.0,
                bottom: rect.bottom + 3.0,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            ctx.FillRoundedRectangle(&srr, &sh);
        }
    }

    let tile_rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    let pushed = unsafe {
        if let Ok(geom) = factory.CreateRoundedRectangleGeometry(&tile_rr)
            && let Ok(layer) = ctx.CreateLayer(None)
        {
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(geom.into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: windows_numerics::Matrix3x2::identity(),
                opacity: alpha,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            ctx.PushLayer(&params, &layer);
            true
        } else {
            false
        }
    };

    if let Some(ref bmp) = cached.bitmap {
        if cached.is_full_bleed {
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&rect),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        } else {
            let (top_c, bot_c) = if is_light {
                ([1.0, 1.0, 1.0, 0.96], [0.92, 0.94, 0.97, 0.96])
            } else {
                ([0.22, 0.24, 0.29, 0.94], [0.14, 0.16, 0.20, 0.94])
            };
            if let Ok(bg) = make_vertical_gradient(ctx, rect.top, rect.bottom, top_c, bot_c) {
                unsafe {
                    ctx.FillRoundedRectangle(&tile_rr, &bg);
                }
            }
            let inset = ir.w * 0.08;
            let dst = D2D_RECT_F {
                left: rect.left + inset,
                top: rect.top + inset,
                right: rect.right - inset,
                bottom: rect.bottom - inset,
            };
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        }
    } else if let Ok(bg) = make_vertical_gradient(
        ctx,
        rect.top,
        rect.bottom,
        [0.26, 0.62, 0.99, 0.96],
        [0.10, 0.38, 0.88, 0.96],
    ) {
        unsafe {
            ctx.FillRoundedRectangle(&tile_rr, &bg);
        }
    }

    // Glossy top sheen.
    if let Ok(sheen) = make_vertical_gradient(
        ctx,
        rect.top,
        rect.top + ir.h * 0.42,
        [1.0, 1.0, 1.0, 0.24],
        [1.0, 1.0, 1.0, 0.0],
    ) {
        let srect = D2D_RECT_F {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.top + ir.h * 0.42,
        };
        unsafe {
            ctx.FillRectangle(&srect, &sheen);
        }
    }

    if pushed {
        unsafe {
            ctx.PopLayer();
        }
    }
    if let Ok(rim) = make_brush(ctx, [1.0, 1.0, 1.0, 0.42 * alpha]) {
        unsafe {
            ctx.DrawRoundedRectangle(&tile_rr, &rim, 0.8, None);
        }
    }
}

fn scan_launchpad_apps(config: &DockConfig) -> Vec<LaunchpadApp> {
    let mut out: Vec<LaunchpadApp> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut seen_titles: HashSet<String> = HashSet::new();

    for pin in &config.pinned {
        let key = AppKey::from_target(&pin.target).0;
        if key.is_empty() || key == START_BUTTON_KEY {
            continue;
        }
        let title_lower = pin.name.trim().to_lowercase();
        if seen_keys.insert(key.clone()) {
            seen_titles.insert(title_lower.clone());
            out.push(LaunchpadApp {
                title: pin.name.clone(),
                title_lower,
                target: pin.target.clone(),
                args: pin.args.clone(),
                exe_key: key,
                icon_source: pin.icon.clone().unwrap_or_else(|| pin.target.clone()),
            });
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    for root in roots {
        collect_start_menu_lnks(&root, 0, &mut out, &mut seen_keys, &mut seen_titles);
    }
    out
}

fn collect_start_menu_lnks(
    dir: &Path,
    depth: usize,
    out: &mut Vec<LaunchpadApp>,
    seen_keys: &mut HashSet<String>,
    seen_titles: &mut HashSet<String>,
) {
    if depth > 4 || out.len() >= 240 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if out.len() >= 240 {
            return;
        }
        if path.is_dir() {
            collect_start_menu_lnks(&path, depth + 1, out, seen_keys, seen_titles);
            continue;
        }
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let title_lower = stem.trim().to_lowercase();
        if title_lower.is_empty()
            || [
                "uninstall",
                "卸载",
                "readme",
                "help",
                "帮助",
                "manual",
                "license",
                "website",
                "更新日志",
            ]
            .iter()
            .any(|bad| title_lower.contains(bad))
        {
            continue;
        }
        if seen_titles.contains(&title_lower) {
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        let (resolved_target, resolved_args) =
            resolve_lnk_target(&path).unwrap_or_else(|| (path_str.clone(), None));
        let exe_key = AppKey::from_target(&resolved_target).0;
        if exe_key.is_empty() || seen_keys.contains(&exe_key) {
            continue;
        }
        seen_keys.insert(exe_key.clone());
        seen_titles.insert(title_lower.clone());
        out.push(LaunchpadApp {
            title: stem.trim().to_string(),
            title_lower,
            target: path_str.clone(),
            args: resolved_args,
            exe_key,
            icon_source: if Path::new(&resolved_target).exists() {
                resolved_target
            } else {
                path_str
            },
        });
    }
}

fn make_fmt(
    core: &GraphicsCore,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
) -> Result<IDWriteTextFormat> {
    let ui_font = HSTRING::from(best_ui_font_family(core));
    let fmt = unsafe {
        core.dwrite_factory.CreateTextFormat(
            PCWSTR(ui_font.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?
    };
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if ellipsis {
            let sign = core.dwrite_factory.CreateEllipsisTrimmingSign(&fmt).ok();
            let _ = fmt.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                sign.as_ref(),
            );
        }
    }
    Ok(fmt)
}

#[allow(clippy::too_many_arguments)]
fn compute_render_key(
    alpha_q: u64,
    page_q: u64,
    hover_q: u64,
    hovered_slot: Option<usize>,
    cur_page: usize,
    query: &str,
    filtered_len: usize,
    is_light: bool,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    alpha_q.hash(&mut h);
    page_q.hash(&mut h);
    hover_q.hash(&mut h);
    hovered_slot.hash(&mut h);
    cur_page.hash(&mut h);
    query.hash(&mut h);
    filtered_len.hash(&mut h);
    is_light.hash(&mut h);
    h.finish()
}

unsafe extern "system" fn launchpad_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                LP_EVENTS.with(|e| e.borrow_mut().chars.push(ch));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            LP_EVENTS.with(|e| {
                let mut ev = e.borrow_mut();
                if vk == VK_ESCAPE.0 {
                    ev.escape = true;
                } else if vk == VK_RETURN.0 {
                    ev.enter = true;
                } else if vk == VK_BACK.0 {
                    ev.backspace = true;
                } else if vk == VK_LEFT.0 || vk == VK_PRIOR.0 {
                    ev.page_delta -= 1;
                } else if vk == VK_RIGHT.0 || vk == VK_NEXT.0 {
                    ev.page_delta += 1;
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
            LP_EVENTS.with(|e| e.borrow_mut().wheel_delta += delta);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                LP_EVENTS.with(|e| e.borrow_mut().mouse_pos = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                LP_EVENTS.with(|e| e.borrow_mut().left_click = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                LP_EVENTS.with(|e| e.borrow_mut().right_click = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                LP_EVENTS.with(|e| e.borrow_mut().dismiss = true);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
