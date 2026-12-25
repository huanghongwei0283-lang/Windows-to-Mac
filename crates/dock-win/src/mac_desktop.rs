use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dock_core::{PinnedApp, RectF, Spring, SpringParams};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT,
    SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW, SHFileOperationW,
    SHGetKnownFolderPath, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, HTCLIENT, HTTRANSPARENT, HWND_BOTTOM, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    MF_SEPARATOR, MF_STRING, RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu, WINDOWPOS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_RBUTTONDOWN, WM_WINDOWPOSCHANGING, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, GUID, HSTRING, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GraphicsCore, OverlaySurface, best_ui_font_family};
use crate::icons::IconCache;
use crate::win_util::{MonitorMetrics, default_config_path, resolve_lnk_target};
use crate::window_anim::draw_apple_folder_vector;

const CELL_W: f32 = 94.0;
const CELL_H: f32 = 104.0;
const GRID_PAD_X: f32 = 16.0;
const GRID_PAD_Y: f32 = 14.0;
const ICON_SIZE: f32 = 54.0;
const RESCAN_INTERVAL: Duration = Duration::from_millis(2500);
const DOUBLE_CLICK_MS: u64 = 480;

const MENU_OPEN: usize = 4001;
const MENU_REVEAL: usize = 4002;
const MENU_PIN_DOCK: usize = 4003;
const MENU_PROPERTIES: usize = 4004;
const MENU_DELETE: usize = 4005;

const MENU_BG_REFRESH: usize = 4010;
const MENU_BG_NEW_FOLDER: usize = 4011;
const MENU_BG_SORT: usize = 4012;
const MENU_BG_HIDE: usize = 4013;
const MENU_BG_NATIVE: usize = 4014;
const MENU_BG_PERSONALIZE: usize = 4015;

pub enum DesktopAction {
    LaunchItem {
        path: String,
        target_path: String,
        args: Option<String>,
        is_folder: bool,
        icon_screen_rect: RectF,
        bitmap: Option<ID2D1Bitmap1>,
        is_full_bleed: bool,
    },
    PinToDock(PinnedApp),
    ToggleHideIcons,
    SwitchToNativeDesktop,
}

#[derive(Clone)]
enum DesktopKind {
    Folder,
    Shortcut,
    App,
    Document { ext_badge: String, badge_rgb: [f32; 3] },
}

struct DesktopItem {
    id_key: String,
    label: String,
    path: PathBuf,
    kind: DesktopKind,
    grid_col: i32,
    grid_row: i32,
    scale_spring: Spring,
    cached_icon_key: String,
}

#[derive(Default)]
struct DesktopInput {
    left_down: Option<(i32, i32)>,
    left_up: Option<(i32, i32)>,
    mouse_move: Option<(i32, i32)>,
    right_click: Option<(i32, i32)>,
}

thread_local! {
    static INPUT: RefCell<DesktopInput> = RefCell::new(DesktopInput::default());
    static WIDGET_EXCLUSION_RECT: RefCell<Option<RECT>> = const { RefCell::new(None) };
}

type DragState = (usize, (f32, f32), (f32, f32), bool);

pub struct MacDesktopIcons {
    hwnd: HWND,
    surface: OverlaySurface,
    d2d_factory: ID2D1Factory1,
    dwrite_factory: IDWriteFactory,
    label_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    monitor: MonitorMetrics,
    origin_phys: (i32, i32),
    size_phys: (i32, i32),
    menubar_h: f32,
    menubar_right_w: f32,
    dock_safe_h: f32,
    visible: bool,
    items: Vec<DesktopItem>,
    saved_positions: HashMap<String, [i32; 2]>,
    selected_idx: Option<usize>,
    hovered_idx: Option<usize>,
    last_click: Option<(usize, Instant)>,
    dragging: Option<DragState>,
    last_scan: Instant,
    needs_redraw: bool,
}

impl MacDesktopIcons {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
        enabled: bool,
        menubar_h: f32,
        menubar_right_w: f32,
        dock_safe_h: f32,
    ) -> Result<Self> {
        let class_name = w!("SilkDockMacDesktopClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(mac_desktop_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let (ox, oy, ow, oh) = compute_area(monitor, menubar_h, menubar_right_w, dock_safe_h);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("SilkDock Mac Desktop"),
                WS_POPUP,
                ox,
                oy,
                ow,
                oh,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                ox,
                oy,
                ow,
                oh,
                SWP_NOACTIVATE,
            );
        }

        let surface = OverlaySurface::new(core, hwnd, ow as u32, oh as u32, monitor.scale)?;

        let ui_font = HSTRING::from(best_ui_font_family(core));
        let label_fmt = unsafe {
            core.dwrite_factory.CreateTextFormat(
                PCWSTR(ui_font.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!("zh-CN"),
            )?
        };
        unsafe {
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = label_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = label_fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 15.5, 12.5);
            let ellipsis = core
                .dwrite_factory
                .CreateEllipsisTrimmingSign(&label_fmt)
                .ok();
            let _ = label_fmt.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                ellipsis.as_ref(),
            );
        }

        let badge_family = HSTRING::from(font_or_fallback(
            core,
            "Segoe UI Variable Text",
            "Segoe UI",
        ));
        let badge_fmt = unsafe {
            core.dwrite_factory.CreateTextFormat(
                PCWSTR(badge_family.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                9.0,
                w!("en-US"),
            )?
        };
        unsafe {
            let _ = badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }

        if enabled {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            }
        }

        let saved_positions = load_positions();
        let mut this = Self {
            hwnd,
            surface,
            d2d_factory: core.d2d_factory.clone(),
            dwrite_factory: core.dwrite_factory.clone(),
            label_fmt,
            badge_fmt,
            monitor,
            origin_phys: (ox, oy),
            size_phys: (ow, oh),
            menubar_h,
            menubar_right_w,
            dock_safe_h,
            visible: enabled,
            items: Vec::new(),
            saved_positions,
            selected_idx: None,
            hovered_idx: None,
            last_click: None,
            dragging: None,
            last_scan: Instant::now() - RESCAN_INTERVAL,
            needs_redraw: true,
        };
        this.rescan_desktop();
        Ok(this)
    }

    pub fn set_widget_exclusion_rect(&self, rect: Option<RECT>) {
        WIDGET_EXCLUSION_RECT.with(|slot| *slot.borrow_mut() = rect);
    }

    pub fn ensure_desktop_layer(&self) {
        if self.visible && !self.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    self.origin_phys.0,
                    self.origin_phys.1,
                    self.size_phys.0,
                    self.size_phys.1,
                    SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn update_layout(
        &mut self,
        monitor: MonitorMetrics,
        menubar_h: f32,
        menubar_right_w: f32,
        dock_safe_h: f32,
    ) {
        self.monitor = monitor;
        self.menubar_h = menubar_h;
        self.menubar_right_w = menubar_right_w;
        self.dock_safe_h = dock_safe_h;
        let (ox, oy, ow, oh) = compute_area(monitor, menubar_h, menubar_right_w, dock_safe_h);
        self.origin_phys = (ox, oy);
        self.size_phys = (ow, oh);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_BOTTOM),
                ox,
                oy,
                ow,
                oh,
                SWP_NOACTIVATE,
            );
        }
        let _ = self.surface.resize(ow as u32, oh as u32, monitor.scale);
        self.assign_grid_positions(false);
        self.needs_redraw = true;
    }

    pub fn rescan_desktop(&mut self) {
        let mut entries: Vec<(String, String, PathBuf, DesktopKind)> = Vec::new();
        let mut seen: HashMap<String, ()> = HashMap::new();

        for dir in desktop_directories() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in read.flatten() {
                let path = entry.path();
                let raw_name = entry.file_name().to_string_lossy().to_string();
                let lower = raw_name.to_ascii_lowercase();
                if lower == "desktop.ini" || raw_name.starts_with('.') {
                    continue;
                }
                if seen.contains_key(&lower) {
                    continue;
                }
                seen.insert(lower.clone(), ());

                let (label, kind) = classify_entry(&path, &raw_name);
                entries.push((lower, label, path, kind));
            }
        }

        // Folders first, then apps/shortcuts, then documents (clean macOS Finder ordering).
        entries.sort_by(|a, b| {
            let rank = |k: &DesktopKind| match k {
                DesktopKind::Folder => 0,
                DesktopKind::Shortcut | DesktopKind::App => 1,
                DesktopKind::Document { .. } => 2,
            };
            rank(&a.3)
                .cmp(&rank(&b.3))
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });

        let mut old_scales: HashMap<String, Spring> = HashMap::new();
        for it in self.items.drain(..) {
            old_scales.insert(it.id_key, it.scale_spring);
        }

        for (id_key, label, path, kind) in entries {
            let cached_icon_key = format!("desk::{id_key}");
            let scale_spring = old_scales
                .remove(&id_key)
                .unwrap_or_else(|| Spring::new(1.0));
            self.items.push(DesktopItem {
                id_key,
                label,
                path,
                kind,
                grid_col: 0,
                grid_row: 0,
                scale_spring,
                cached_icon_key,
            });
        }

        self.assign_grid_positions(false);
        self.last_scan = Instant::now();
        self.needs_redraw = true;
    }

    fn grid_rows(&self) -> i32 {
        let logical_h = self.size_phys.1 as f32 / self.monitor.scale.max(0.5);
        ((logical_h - GRID_PAD_Y * 2.0) / CELL_H).floor().max(2.0) as i32
    }

    fn assign_grid_positions(&mut self, reset_saved: bool) {
        if reset_saved {
            self.saved_positions.clear();
        }
        let max_rows = self.grid_rows();
        let mut occupied: HashMap<(i32, i32), ()> = HashMap::new();

        for item in &mut self.items {
            if let Some(&[c, r]) = self.saved_positions.get(&item.id_key)
                && c >= 0
                && r >= 0
                && r < max_rows
                && !occupied.contains_key(&(c, r))
            {
                item.grid_col = c;
                item.grid_row = r;
                occupied.insert((c, r), ());
            } else {
                item.grid_col = -1;
                item.grid_row = -1;
            }
        }

        let mut next_col = 0;
        let mut next_row = 0;
        for item in &mut self.items {
            if item.grid_col >= 0 {
                continue;
            }
            while occupied.contains_key(&(next_col, next_row)) {
                next_row += 1;
                if next_row >= max_rows {
                    next_row = 0;
                    next_col += 1;
                }
            }
            item.grid_col = next_col;
            item.grid_row = next_row;
            occupied.insert((next_col, next_row), ());
            next_row += 1;
            if next_row >= max_rows {
                next_row = 0;
                next_col += 1;
            }
        }
    }

    fn item_cell_rect(&self, item: &DesktopItem) -> RectF {
        RectF::new(
            GRID_PAD_X + item.grid_col as f32 * CELL_W,
            GRID_PAD_Y + item.grid_row as f32 * CELL_H,
            CELL_W,
            CELL_H,
        )
    }

    fn item_icon_rect(&self, cell: RectF, scale: f32) -> RectF {
        let base_x = cell.x + (CELL_W - ICON_SIZE) * 0.5;
        let base_y = cell.y + 6.0;
        let s = ICON_SIZE * scale;
        RectF::new(
            base_x + (ICON_SIZE - s) * 0.5,
            base_y + (ICON_SIZE - s) * 0.5,
            s,
            s,
        )
    }

    fn hit_test(&self, lx: f32, ly: f32) -> Option<usize> {
        self.items
            .iter()
            .position(|it| self.item_cell_rect(it).contains(lx, ly))
    }

    pub fn tick(
        &mut self,
        dt: f32,
        now: Instant,
        enabled: bool,
        icons: &mut IconCache,
    ) -> (bool /* animating */, Option<DesktopAction>) {
        if !enabled {
            if self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
            INPUT.with(|i| *i.borrow_mut() = DesktopInput::default());
            return (false, None);
        } else if !self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    self.origin_phys.0,
                    self.origin_phys.1,
                    self.size_phys.0,
                    self.size_phys.1,
                    SWP_NOACTIVATE,
                );
            }
            self.visible = true;
            self.rescan_desktop();
        }

        if now.duration_since(self.last_scan) >= RESCAN_INTERVAL && self.dragging.is_none() {
            self.rescan_desktop();
        }

        let input = INPUT.with(|i| std::mem::take(&mut *i.borrow_mut()));
        let s = self.monitor.scale.max(0.5);
        let to_local = |pt: (i32, i32)| -> (f32, f32) {
            (
                (pt.0 - self.origin_phys.0) as f32 / s,
                (pt.1 - self.origin_phys.1) as f32 / s,
            )
        };

        let mut action = None;

        if let Some(pt) = input.mouse_move {
            let (lx, ly) = to_local(pt);
            let prev_hover = self.hovered_idx;
            self.hovered_idx = self.hit_test(lx, ly);
            if prev_hover != self.hovered_idx {
                self.needs_redraw = true;
            }
            if let Some((idx, start_pt, _, mut moved)) = self.dragging {
                let dx = lx - start_pt.0;
                let dy = ly - start_pt.1;
                if dx * dx + dy * dy > 36.0 {
                    moved = true;
                }
                self.dragging = Some((idx, start_pt, (lx, ly), moved));
                if moved {
                    self.needs_redraw = true;
                }
            }
        }

        if let Some(pt) = input.left_down {
            let (lx, ly) = to_local(pt);
            if let Some(idx) = self.hit_test(lx, ly) {
                self.selected_idx = Some(idx);
                self.dragging = Some((idx, (lx, ly), (lx, ly), false));
                if let Some((prev_idx, t)) = self.last_click
                    && prev_idx == idx
                    && now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS)
                {
                    self.last_click = None;
                    self.dragging = None;
                    self.items[idx].scale_spring.snap(0.90);
                    action = Some(self.build_launch_action(idx, icons));
                } else {
                    self.last_click = Some((idx, now));
                }
            } else {
                self.selected_idx = None;
                self.last_click = None;
            }
            self.needs_redraw = true;
        }

        if let Some(pt) = input.left_up {
            let (lx, ly) = to_local(pt);
            if let Some((idx, _, _, moved)) = self.dragging.take()
                && moved
                && idx < self.items.len()
            {
                let max_rows = self.grid_rows();
                let target_col = ((lx - GRID_PAD_X) / CELL_W).floor().max(0.0) as i32;
                let target_row = ((ly - GRID_PAD_Y) / CELL_H)
                    .floor()
                    .clamp(0.0, (max_rows - 1) as f32) as i32;
                let taken = self
                    .items
                    .iter()
                    .enumerate()
                    .any(|(i, it)| i != idx && it.grid_col == target_col && it.grid_row == target_row);
                if !taken {
                    self.items[idx].grid_col = target_col;
                    self.items[idx].grid_row = target_row;
                    self.saved_positions
                        .insert(self.items[idx].id_key.clone(), [target_col, target_row]);
                    save_positions(&self.saved_positions);
                }
                self.needs_redraw = true;
            }
        }

        if let Some(pt) = input.right_click {
            let (lx, ly) = to_local(pt);
            if let Some(idx) = self.hit_test(lx, ly) {
                self.selected_idx = Some(idx);
                self.needs_redraw = true;
                if let Some(act) = self.show_item_context_menu(idx, pt.0, pt.1, icons) {
                    action = Some(act);
                }
            } else if let Some(act) = self.show_bg_context_menu(pt.0, pt.1) {
                action = Some(act);
            }
        }

        let mut animating = false;
        let spring_params = SpringParams::new(420.0, 28.0);
        for (i, item) in self.items.iter_mut().enumerate() {
            let target = if self.hovered_idx == Some(i) {
                1.07
            } else {
                1.0
            };
            item.scale_spring.set_target(target);
            animating |= item.scale_spring.step(dt, spring_params);
        }

        if animating || self.needs_redraw {
            self.render(icons);
            self.needs_redraw = false;
        }

        (animating, action)
    }

    fn build_launch_action(&self, idx: usize, icons: &mut IconCache) -> DesktopAction {
        let item = &self.items[idx];
        let is_folder = matches!(item.kind, DesktopKind::Folder);
        let path_str = item.path.to_string_lossy().to_string();
        let (target_path, args) = if matches!(item.kind, DesktopKind::Shortcut) {
            resolve_lnk_target(&item.path).unwrap_or_else(|| (path_str.clone(), None))
        } else {
            (path_str.clone(), None)
        };
        let cell = self.item_cell_rect(item);
        let ir = self.item_icon_rect(cell, 1.0);
        let dy = (self.origin_phys.1 - self.monitor.top) as f32 / self.monitor.scale.max(0.5);
        let icon_screen_rect = RectF::new(ir.x, ir.y + dy, ir.w, ir.h);

        let (bitmap, is_full_bleed) = if is_folder || matches!(item.kind, DesktopKind::Document { .. }) {
            (None, false)
        } else {
            let cached = icons.get_or_load(self.surface.d2d(), &item.cached_icon_key, &path_str, None);
            (cached.bitmap, cached.is_full_bleed)
        };

        DesktopAction::LaunchItem {
            path: path_str,
            target_path,
            args,
            is_folder,
            icon_screen_rect,
            bitmap,
            is_full_bleed,
        }
    }

    fn show_item_context_menu(
        &mut self,
        idx: usize,
        sx: i32,
        sy: i32,
        icons: &mut IconCache,
    ) -> Option<DesktopAction> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        let can_pin = matches!(self.items[idx].kind, DesktopKind::Shortcut | DesktopKind::App);
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("打开"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_REVEAL, w!("在资源管理器中显示位置"));
            if can_pin {
                let _ = AppendMenuW(menu, MF_STRING, MENU_PIN_DOCK, w!("固定到 Dock"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, MENU_PROPERTIES, w!("属性"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_DELETE, w!("移到废纸篓（回收站）"));
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                sx,
                sy,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            let path = self.items[idx].path.clone();
            let path_str = path.to_string_lossy().to_string();
            match cmd.0 as usize {
                MENU_OPEN => Some(self.build_launch_action(idx, icons)),
                MENU_REVEAL => {
                    let arg = HSTRING::from(format!("/select,\"{path_str}\""));
                    let _ = ShellExecuteW(
                        None,
                        w!("open"),
                        w!("explorer.exe"),
                        PCWSTR(arg.as_ptr()),
                        None,
                        SW_SHOW,
                    );
                    None
                }
                MENU_PIN_DOCK => {
                    let name = self.items[idx].label.clone();
                    let (target, args) = resolve_lnk_target(&path)
                        .filter(|(t, _)| Path::new(t).exists())
                        .unwrap_or_else(|| (path_str.clone(), None));
                    let icon = if target.to_ascii_lowercase().ends_with("update.exe") {
                        Some(path_str)
                    } else {
                        None
                    };
                    Some(DesktopAction::PinToDock(PinnedApp {
                        name,
                        target,
                        args,
                        icon,
                    }))
                }
                MENU_PROPERTIES => {
                    let file_h = HSTRING::from(path_str.as_str());
                    let mut sei = SHELLEXECUTEINFOW {
                        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                        fMask: SEE_MASK_INVOKEIDLIST,
                        hwnd: HWND::default(),
                        lpVerb: w!("properties"),
                        lpFile: PCWSTR(file_h.as_ptr()),
                        nShow: SW_SHOW.0,
                        ..Default::default()
                    };
                    let _ = ShellExecuteExW(&mut sei);
                    None
                }
                MENU_DELETE => {
                    let mut from_wide: Vec<u16> = path_str
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .chain(std::iter::once(0))
                        .collect();
                    let mut op = SHFILEOPSTRUCTW {
                        hwnd: HWND::default(),
                        wFunc: FO_DELETE,
                        pFrom: PCWSTR(from_wide.as_mut_ptr()),
                        fFlags: FOF_ALLOWUNDO.0 as u16,
                        ..Default::default()
                    };
                    let _ = SHFileOperationW(&mut op);
                    self.selected_idx = None;
                    self.rescan_desktop();
                    None
                }
                _ => None,
            }
        }
    }

    fn show_bg_context_menu(&mut self, sx: i32, sy: i32) -> Option<DesktopAction> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, MENU_BG_REFRESH, w!("刷新桌面"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_BG_NEW_FOLDER, w!("新建文件夹"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_BG_SORT, w!("自动整理图标"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, MENU_BG_HIDE, w!("隐藏桌面图标"));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                MENU_BG_NATIVE,
                w!("切换为 Windows 原生桌面图标"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, MENU_BG_PERSONALIZE, w!("个性化 / 壁纸设置…"));
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                sx,
                sy,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                MENU_BG_REFRESH => {
                    self.rescan_desktop();
                    None
                }
                MENU_BG_NEW_FOLDER => {
                    create_new_desktop_folder();
                    self.rescan_desktop();
                    None
                }
                MENU_BG_SORT => {
                    self.assign_grid_positions(true);
                    save_positions(&self.saved_positions);
                    self.needs_redraw = true;
                    None
                }
                MENU_BG_HIDE => Some(DesktopAction::ToggleHideIcons),
                MENU_BG_NATIVE => Some(DesktopAction::SwitchToNativeDesktop),
                MENU_BG_PERSONALIZE => {
                    let _ = ShellExecuteW(
                        None,
                        w!("open"),
                        w!("ms-settings:personalization"),
                        None,
                        None,
                        SW_SHOW,
                    );
                    None
                }
                _ => None,
            }
        }
    }

    fn render(&mut self, icons: &mut IconCache) {
        self.surface.begin_draw();
        let ctx = self.surface.d2d();

        let drag_info = self.dragging;
        for idx in 0..self.items.len() {
            let is_drag_ghost = drag_info.is_some_and(|(di, _, _, moved)| moved && di == idx);
            let alpha = if is_drag_ghost { 0.35 } else { 1.0 };
            let cell = self.item_cell_rect(&self.items[idx]);
            self.draw_desktop_item(ctx, idx, cell, alpha, icons);
        }

        if let Some((drag_idx, start_pt, cur_pt, true)) = drag_info
            && drag_idx < self.items.len()
        {
            let base = self.item_cell_rect(&self.items[drag_idx]);
            let ghost_cell = RectF::new(
                base.x + (cur_pt.0 - start_pt.0),
                base.y + (cur_pt.1 - start_pt.1),
                base.w,
                base.h,
            );
            self.draw_desktop_item(ctx, drag_idx, ghost_cell, 0.85, icons);
        }

        let _ = self.surface.end_draw_and_present();
    }

    fn draw_desktop_item(
        &self,
        ctx: &ID2D1DeviceContext,
        idx: usize,
        cell: RectF,
        alpha: f32,
        icons: &mut IconCache,
    ) {
        let item = &self.items[idx];
        let is_selected = self.selected_idx == Some(idx);
        let scale = item.scale_spring.value.clamp(0.85, 1.15);
        let ir = self.item_icon_rect(cell, scale);

        // macOS Finder translucent icon selection box.
        if is_selected {
            let sel_box = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cell.x + (CELL_W - ICON_SIZE) * 0.5 - 6.0,
                    top: cell.y + 2.0,
                    right: cell.x + (CELL_W + ICON_SIZE) * 0.5 + 6.0,
                    bottom: cell.y + ICON_SIZE + 12.0,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            if let Ok(bg) = make_brush(ctx, [1.0, 1.0, 1.0, 0.22 * alpha]) {
                unsafe {
                    ctx.FillRoundedRectangle(&sel_box, &bg);
                }
            }
            if let Ok(bd) = make_brush(ctx, [1.0, 1.0, 1.0, 0.36 * alpha]) {
                unsafe {
                    ctx.DrawRoundedRectangle(&sel_box, &bd, 1.0, None);
                }
            }
        }

        // Soft drop shadow beneath desktop icon.
        if let Ok(shadow) = make_brush(ctx, [0.0, 0.0, 0.0, 0.22 * alpha]) {
            let sr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ir.x + 2.0,
                    top: ir.y + 4.0,
                    right: ir.right() - 2.0,
                    bottom: ir.bottom() + 3.0,
                },
                radiusX: ir.w * 0.20,
                radiusY: ir.w * 0.20,
            };
            unsafe {
                ctx.FillRoundedRectangle(&sr, &shadow);
            }
        }

        match &item.kind {
            DesktopKind::Folder => draw_apple_folder_vector(ctx, ir, alpha),
            DesktopKind::Document {
                ext_badge,
                badge_rgb,
            } => self.draw_apple_document_card(ctx, ir, ext_badge, *badge_rgb, alpha),
            DesktopKind::Shortcut | DesktopKind::App => {
                let path_str = item.path.to_string_lossy();
                let cached = icons.get_or_load(ctx, &item.cached_icon_key, &path_str, None);
                self.draw_apple_squircle_app(ctx, ir, &cached, alpha);
            }
        }

        // Crisp macOS Finder label below icon using DirectWrite TextLayout metrics.
        let label_max_w = cell.w - 6.0;
        let label_x = cell.x + 3.0;
        let label_y = cell.y + ICON_SIZE + 12.0;
        let label_max_h = 34.0;
        let wide: Vec<u16> = item.label.encode_utf16().collect();
        let draw_opts = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        let origin = Vector2 {
            x: label_x,
            y: label_y,
        };

        if let Ok(layout) = unsafe {
            self.dwrite_factory
                .CreateTextLayout(&wide, &self.label_fmt, label_max_w, label_max_h)
        } {
            if is_selected {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
                    let pad_x = 6.5;
                    let pad_y = 2.5;
                    let left = (label_x + metrics.left - pad_x).max(cell.x + 1.0);
                    let right =
                        (label_x + metrics.left + metrics.width + pad_x).min(cell.right() - 1.0);
                    let top = (label_y + metrics.top - pad_y).max(cell.y + ICON_SIZE + 8.0);
                    let bottom =
                        (label_y + metrics.top + metrics.height + pad_y).min(cell.bottom() - 1.0);
                    let pill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left,
                            top,
                            right,
                            bottom,
                        },
                        radiusX: 5.5,
                        radiusY: 5.5,
                    };
                    if let Ok(blue) = make_brush(ctx, [0.04, 0.52, 1.0, 0.94 * alpha]) {
                        unsafe {
                            ctx.FillRoundedRectangle(&pill_rr, &blue);
                        }
                    }
                }
            } else {
                // Soft macOS Finder ambient shadow (no harsh double-printed offset).
                for (ox, oy, op) in [
                    (0.0_f32, 1.2_f32, 0.42_f32),
                    (0.0, 2.2, 0.20),
                    (0.0, 0.4, 0.22),
                ] {
                    if let Ok(sh_br) = make_brush(ctx, [0.0, 0.0, 0.0, op * alpha]) {
                        unsafe {
                            ctx.DrawTextLayout(
                                Vector2 {
                                    x: origin.x + ox,
                                    y: origin.y + oy,
                                },
                                &layout,
                                &sh_br,
                                draw_opts,
                            );
                        }
                    }
                }
            }

            if let Ok(fg) = make_brush(ctx, [1.0, 1.0, 1.0, 0.98 * alpha]) {
                unsafe {
                    ctx.DrawTextLayout(origin, &layout, &fg, draw_opts);
                }
            }
        }
    }

    fn draw_apple_squircle_app(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        cached: &crate::icons::CachedIcon,
        alpha: f32,
    ) {
        let rect = D2D_RECT_F {
            left: ir.x,
            top: ir.y,
            right: ir.right(),
            bottom: ir.bottom(),
        };
        let radius = ir.w * 0.224;
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        let geom = unsafe { self.d2d_factory.CreateRoundedRectangleGeometry(&rr) }.ok();
        let pushed = if let Some(ref g) = geom {
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(g.clone().into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            unsafe {
                ctx.PushLayer(&params, None);
            }
            true
        } else {
            false
        };

        if let Some(ref bmp) = cached.bitmap {
            if cached.is_full_bleed {
                unsafe {
                    ctx.DrawBitmap(
                        bmp,
                        Some(&rect),
                        alpha,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }
            } else {
                let (top_c, bot_c) = if cached.is_mostly_light {
                    ([0.18, 0.20, 0.24, 0.99 * alpha], [0.11, 0.12, 0.15, 0.99 * alpha])
                } else {
                    ([1.0, 1.0, 1.0, 0.99 * alpha], [0.94, 0.955, 0.975, 0.99 * alpha])
                };
                if let Ok(plate) = make_vertical_gradient(ctx, rect.top, rect.bottom, top_c, bot_c) {
                    unsafe {
                        ctx.FillRoundedRectangle(&rr, &plate);
                    }
                }
                let inset = ir.w * 0.075;
                let dest = D2D_RECT_F {
                    left: rect.left + inset,
                    top: rect.top + inset,
                    right: rect.right - inset,
                    bottom: rect.bottom - inset,
                };
                unsafe {
                    ctx.DrawBitmap(
                        bmp,
                        Some(&dest),
                        alpha,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }
            }
        } else if let Ok(fallback) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.bottom,
            [0.34, 0.62, 0.98, 0.95 * alpha],
            [0.14, 0.42, 0.90, 0.95 * alpha],
        ) {
            unsafe {
                ctx.FillRoundedRectangle(&rr, &fallback);
            }
        }

        if pushed {
            unsafe {
                ctx.PopLayer();
            }
        }

        // Crisp 1px top bevel specular highlight.
        if let Ok(rim) = make_vertical_gradient(
            ctx,
            rect.top,
            rect.top + ir.h * 0.38,
            [1.0, 1.0, 1.0, 0.72 * alpha],
            [1.0, 1.0, 1.0, 0.0],
        ) {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &rim, 0.9, None);
            }
        }
        if let Ok(edge) = make_brush(ctx, [0.0, 0.0, 0.0, 0.16 * alpha]) {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &edge, 0.6, None);
            }
        }
    }

    /// Iconic Apple folded-corner white document sheet with bold color extension badge.
    fn draw_apple_document_card(
        &self,
        ctx: &ID2D1DeviceContext,
        ir: RectF,
        ext_badge: &str,
        badge_rgb: [f32; 3],
        alpha: f32,
    ) {
        let x = ir.x + ir.w * 0.12;
        let y = ir.y + ir.h * 0.04;
        let w = ir.w * 0.76;
        let h = ir.h * 0.92;
        let fold = w * 0.28;

        if let Ok(path) = unsafe { self.d2d_factory.CreatePathGeometry() }
            && let Ok(sink) = unsafe { path.Open() }
        {
            unsafe {
                sink.BeginFigure(Vector2 { x, y }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(Vector2 { x: x + w - fold, y });
                sink.AddLine(Vector2 { x: x + w, y: y + fold });
                sink.AddLine(Vector2 { x: x + w, y: y + h });
                sink.AddLine(Vector2 { x, y: y + h });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
            }
            if let Ok(paper) = make_vertical_gradient(
                ctx,
                y,
                y + h,
                [1.0, 1.0, 1.0, 0.99 * alpha],
                [0.925, 0.94, 0.965, 0.99 * alpha],
            ) {
                unsafe {
                    ctx.FillGeometry(&path, &paper, None);
                }
            }
            if let Ok(outline) = make_brush(ctx, [0.0, 0.0, 0.0, 0.14 * alpha]) {
                unsafe {
                    ctx.DrawGeometry(&path, &outline, 0.7, None);
                }
            }
        }

        // Dog-ear folded corner triangle.
        if let Ok(ear) = unsafe { self.d2d_factory.CreatePathGeometry() }
            && let Ok(sink) = unsafe { ear.Open() }
        {
            unsafe {
                sink.BeginFigure(Vector2 { x: x + w - fold, y }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(Vector2 { x: x + w, y: y + fold });
                sink.AddLine(Vector2 { x: x + w - fold, y: y + fold });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
            }
            if let Ok(ear_br) = make_brush(ctx, [0.82, 0.85, 0.90, 0.95 * alpha]) {
                unsafe {
                    ctx.FillGeometry(&ear, &ear_br, None);
                }
            }
        }

        // Subtle ruled lines representing document content.
        if let Ok(line_br) = make_brush(ctx, [0.68, 0.71, 0.76, 0.45 * alpha]) {
            for r in [0.34_f32, 0.44_f32, 0.54_f32] {
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: x + w * 0.16,
                            y: y + h * r,
                        },
                        Vector2 {
                            x: x + w * 0.82,
                            y: y + h * r,
                        },
                        &line_br,
                        1.0,
                        None,
                    );
                }
            }
        }

        // Bold colored extension pill badge.
        let pill_rect = D2D_RECT_F {
            left: x + w * 0.12,
            top: y + h * 0.65,
            right: x + w * 0.88,
            bottom: y + h * 0.89,
        };
        let pill_rr = D2D1_ROUNDED_RECT {
            rect: pill_rect,
            radiusX: 3.5,
            radiusY: 3.5,
        };
        if let Ok(bg) = make_brush(ctx, [badge_rgb[0], badge_rgb[1], badge_rgb[2], 0.96 * alpha]) {
            unsafe {
                ctx.FillRoundedRectangle(&pill_rr, &bg);
            }
        }
        if let Ok(fg) = make_brush(ctx, [1.0, 1.0, 1.0, 0.99 * alpha]) {
            let wide: Vec<u16> = ext_badge.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.badge_fmt,
                    &pill_rect,
                    &fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

impl Drop for MacDesktopIcons {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn compute_area(
    monitor: MonitorMetrics,
    menubar_h: f32,
    menubar_right_w: f32,
    dock_safe_h: f32,
) -> (i32, i32, i32, i32) {
    let top_off = (menubar_h * monitor.scale).ceil() as i32;
    let right_off = (menubar_right_w * monitor.scale).ceil() as i32;
    let bot_off = (dock_safe_h * monitor.scale).ceil() as i32;
    (
        monitor.left,
        monitor.top + top_off,
        (monitor.width - right_off).max(200),
        (monitor.height - top_off - bot_off).max(200),
    )
}

fn font_or_fallback(core: &GraphicsCore, preferred: &str, fallback: &str) -> String {
    let mut collection: Option<IDWriteFontCollection> = None;
    let got = unsafe {
        core.dwrite_factory
            .GetSystemFontCollection(&mut collection, false)
    };
    if got.is_ok()
        && let Some(col) = collection
    {
        let wide = HSTRING::from(preferred);
        let mut idx: u32 = 0;
        let mut exists = BOOL(0);
        if unsafe { col.FindFamilyName(PCWSTR(wide.as_ptr()), &mut idx, &mut exists) }.is_ok()
            && exists.as_bool()
        {
            return preferred.to_string();
        }
    }
    fallback.to_string()
}

fn known_folder_path(id: &GUID) -> Option<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    let path_str = unsafe { raw.to_string() }.ok();
    unsafe {
        CoTaskMemFree(Some(raw.0.cast()));
    }
    path_str.map(PathBuf::from).filter(|p| p.is_dir())
}

fn desktop_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let user_dir = known_folder_path(&FOLDERID_Desktop).or_else(|| {
        std::env::var("USERPROFILE")
            .ok()
            .map(|p| PathBuf::from(p).join("Desktop"))
            .filter(|p| p.is_dir())
    });
    if let Some(p) = user_dir {
        dirs.push(p);
    }
    let public_dir = known_folder_path(&FOLDERID_PublicDesktop).or_else(|| {
        std::env::var("PUBLIC")
            .ok()
            .map(|p| PathBuf::from(p).join("Desktop"))
            .filter(|p| p.is_dir())
    });
    if let Some(p) = public_dir
        && !dirs.iter().any(|existing| existing == &p)
    {
        dirs.push(p);
    }
    dirs
}

fn classify_entry(path: &Path, raw_name: &str) -> (String, DesktopKind) {
    if path.is_dir() {
        return (raw_name.to_string(), DesktopKind::Folder);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "lnk" | "url" => {
            let label = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(raw_name)
                .to_string();
            (label, DesktopKind::Shortcut)
        }
        "exe" => {
            let label = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(raw_name)
                .to_string();
            (label, DesktopKind::App)
        }
        "pdf" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: "PDF".into(),
                badge_rgb: [1.0, 0.23, 0.19],
            },
        ),
        "doc" | "docx" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: "DOC".into(),
                badge_rgb: [0.04, 0.52, 1.0],
            },
        ),
        "xls" | "xlsx" | "csv" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: "XLS".into(),
                badge_rgb: [0.20, 0.78, 0.35],
            },
        ),
        "ppt" | "pptx" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: "PPT".into(),
                badge_rgb: [1.0, 0.58, 0.0],
            },
        ),
        "zip" | "rar" | "7z" | "tar" | "gz" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: "ZIP".into(),
                badge_rgb: [0.39, 0.39, 0.42],
            },
        ),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: ext.to_ascii_uppercase(),
                badge_rgb: [0.35, 0.34, 0.84],
            },
        ),
        "mp4" | "mkv" | "mov" | "avi" | "mp3" | "wav" | "flac" => (
            raw_name.to_string(),
            DesktopKind::Document {
                ext_badge: ext.to_ascii_uppercase(),
                badge_rgb: [1.0, 0.18, 0.33],
            },
        ),
        _ => {
            let badge = if ext.is_empty() {
                "FILE".into()
            } else {
                ext.chars().take(4).collect::<String>().to_ascii_uppercase()
            };
            (
                raw_name.to_string(),
                DesktopKind::Document {
                    ext_badge: badge,
                    badge_rgb: [0.36, 0.40, 0.47],
                },
            )
        }
    }
}

fn create_new_desktop_folder() {
    let Some(base) = known_folder_path(&FOLDERID_Desktop)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop")))
    else {
        return;
    };
    let mut name = "新建文件夹".to_string();
    let mut idx = 2u32;
    while base.join(&name).exists() && idx < 100 {
        name = format!("新建文件夹 {idx}");
        idx += 1;
    }
    let _ = std::fs::create_dir(base.join(name));
}

fn positions_path() -> PathBuf {
    default_config_path()
        .parent()
        .map(|p| p.join("desktop_positions.toml"))
        .unwrap_or_else(|| PathBuf::from("desktop_positions.toml"))
}

fn load_positions() -> HashMap<String, [i32; 2]> {
    let path = positions_path();
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    toml::from_str(&text).unwrap_or_default()
}

fn save_positions(map: &HashMap<String, [i32; 2]>) {
    let path = positions_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = toml::to_string_pretty(map) {
        let _ = std::fs::write(path, text);
    }
}

unsafe extern "system" fn mac_desktop_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let inside_widget = WIDGET_EXCLUSION_RECT.with(|slot| {
                slot.borrow()
                    .is_some_and(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            });
            if inside_widget {
                LRESULT(HTTRANSPARENT as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                let wp = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                wp.hwndInsertAfter = HWND_BOTTOM;
                wp.flags &= !SWP_NOZORDER;
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                INPUT.with(|i| i.borrow_mut().left_down = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                INPUT.with(|i| i.borrow_mut().left_up = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                INPUT.with(|i| i.borrow_mut().mouse_move = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                INPUT.with(|i| i.borrow_mut().right_click = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
