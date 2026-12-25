use std::path::{Path, PathBuf};
use std::time::Instant;

use dock_core::{
    DockConfig, DockPalette, SpotlightAction, SpotlightSourceItem, Spring, SpringParams,
    SystemCommand, builtin_commands, search_spotlight,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteTextFormat,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST, IDC_ARROW,
    LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::win_util::MonitorMetrics;

const MODAL_W: f32 = 600.0;
const INPUT_H: f32 = 58.0;
const ROW_H: f32 = 46.0;
const MAX_RESULTS: usize = 7;
const RADIUS: f32 = 18.0;

#[derive(Default)]
struct SpotlightEvents {
    chars: Vec<char>,
    backspace: bool,
    escape: bool,
    enter: bool,
    move_sel: i32,
    dismiss: bool,
    click_pos: Option<(i32, i32)>,
    mouse_pos: Option<(i32, i32)>,
}

thread_local! {
    static EVENTS: std::cell::RefCell<SpotlightEvents> = std::cell::RefCell::new(SpotlightEvents::default());
}

pub struct SpotlightModal {
    hwnd: HWND,
    surface: GlassSurface,
    input_format: IDWriteTextFormat,
    title_format: IDWriteTextFormat,
    sub_format: IDWriteTextFormat,
    badge_format: IDWriteTextFormat,
    monitor: MonitorMetrics,
    open: bool,
    open_spring: Spring,
    query: String,
    cached_apps: Option<Vec<SpotlightSourceItem>>,
    results: Vec<SpotlightSourceItem>,
    selected: usize,
    pos_phys: (i32, i32),
    last_draw_hash: u64,
    opened_at: Instant,
}

impl SpotlightModal {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
    ) -> Result<Self> {
        let class_name = w!("SilkDockSpotlightClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(spotlight_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let max_h = (INPUT_H + ROW_H * MAX_RESULTS as f32 + 12.0) * monitor.scale;
        let w_px = (MODAL_W * monitor.scale).ceil() as i32;
        let h_px = max_h.ceil() as i32;
        let x = monitor.left + (monitor.width - w_px) / 2;
        let y = monitor.top + (monitor.height as f32 * 0.22) as i32;

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name,
                w!("SilkDock Spotlight"),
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

        let input_format = make_fmt(core, 19.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let title_format = make_fmt(core, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let sub_format = make_fmt(core, 11.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let badge_format = make_fmt(core, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;

        Ok(Self {
            hwnd,
            surface,
            input_format,
            title_format,
            sub_format,
            badge_format,
            monitor,
            open: false,
            open_spring: Spring::new(0.0),
            query: String::new(),
            cached_apps: None,
            results: Vec::new(),
            selected: 0,
            pos_phys: (x, y),
            last_draw_hash: 0,
            opened_at: Instant::now(),
        })
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn invalidate_app_cache(&mut self) {
        self.cached_apps = None;
    }

    pub fn set_monitor(&mut self, monitor: MonitorMetrics) {
        self.monitor = monitor;
        let max_h = (INPUT_H + ROW_H * MAX_RESULTS as f32 + 12.0) * monitor.scale;
        let w_px = (MODAL_W * monitor.scale).ceil() as i32;
        let h_px = max_h.ceil() as i32;
        let x = monitor.left + (monitor.width - w_px) / 2;
        let y = monitor.top + (monitor.height as f32 * 0.22) as i32;
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
        }
        let _ = self.surface.resize(w_px as u32, h_px as u32, monitor.scale);
        self.last_draw_hash = 0;
    }

    pub fn toggle(&mut self, config: &DockConfig, running_windows: &[(String, usize)], now: Instant) {
        if self.open {
            self.close();
        } else {
            self.open(config, running_windows, now);
        }
    }

    pub fn open(&mut self, config: &DockConfig, running_windows: &[(String, usize)], now: Instant) {
        self.open = true;
        self.opened_at = now;
        self.query.clear();
        self.selected = 0;
        self.open_spring.snap(0.0);
        self.open_spring.set_target(1.0);
        EVENTS.with(|e| *e.borrow_mut() = SpotlightEvents::default());

        self.refresh_results(config, running_windows);
        self.last_draw_hash = 0;

        let max_h = (INPUT_H + ROW_H * MAX_RESULTS as f32 + 12.0) * self.monitor.scale;
        let w_px = (MODAL_W * self.monitor.scale).ceil() as i32;
        let h_px = max_h.ceil() as i32;
        let x = self.monitor.left + (self.monitor.width - w_px) / 2;
        let y = self.monitor.top + (self.monitor.height as f32 * 0.22) as i32;
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_SHOWWINDOW);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.open_spring.snap(0.0);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn tick(
        &mut self,
        dt: f32,
        now: Instant,
        config: &DockConfig,
        running_windows: &[(String, usize)],
        palette: &DockPalette,
    ) -> (bool /* animating */, Option<SpotlightAction>) {
        if !self.open {
            return (false, None);
        }

        let ev = EVENTS.with(|c| {
            let mut e = c.borrow_mut();
            std::mem::take(&mut *e)
        });

        if ev.escape || ev.dismiss {
            self.close();
            return (false, None);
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
            self.selected = 0;
            self.refresh_results(config, running_windows);
        }

        if ev.move_sel != 0 && !self.results.is_empty() {
            let len = self.results.len() as i32;
            self.selected = (self.selected as i32 + ev.move_sel).rem_euclid(len) as usize;
        }

        if let Some((sx, sy)) = ev.mouse_pos {
            let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
            let lx = (sx - self.pos_phys.0) as f32 / self.monitor.scale;
            if (0.0..=MODAL_W).contains(&lx) && ly >= INPUT_H + 4.0 {
                let row = ((ly - INPUT_H - 4.0) / ROW_H) as usize;
                if row < self.results.len() {
                    self.selected = row;
                }
            }
        }

        let mut executed = None;
        if let Some((_sx, sy)) = ev.click_pos {
            let ly = (sy - self.pos_phys.1) as f32 / self.monitor.scale;
            if ly >= INPUT_H + 4.0 {
                let row = ((ly - INPUT_H - 4.0) / ROW_H) as usize;
                if let Some(item) = self.results.get(row) {
                    executed = Some(item.action.clone());
                }
            }
        } else if ev.enter
            && let Some(item) = self.results.get(self.selected)
        {
            executed = Some(item.action.clone());
        }

        if executed.is_some() {
            self.close();
            return (false, executed);
        }

        let animating = self
            .open_spring
            .step(dt, SpringParams::new(460.0, 34.0));
        let alpha = self.open_spring.value.clamp(0.0, 1.0);
        let caret_on = (now.duration_since(self.opened_at).as_millis() / 520).is_multiple_of(2);

        let hash = self.query.len() as u64
            ^ ((self.selected as u64) << 16)
            ^ ((self.results.len() as u64) << 24)
            ^ (u64::from(caret_on) << 32)
            ^ (((alpha * 1000.0) as u64) << 33)
            ^ ((palette.theme == dock_core::ResolvedTheme::Light) as u64);

        if animating || hash != self.last_draw_hash {
            self.last_draw_hash = hash;
            self.render(alpha, caret_on, palette);
        }

        (animating, None)
    }

    fn refresh_results(&mut self, config: &DockConfig, running_windows: &[(String, usize)]) {
        if self.cached_apps.is_none() {
            self.cached_apps = Some(scan_installed_apps(config));
        }
        let mut pool = Vec::new();
        for (title, hwnd) in running_windows {
            pool.push(SpotlightSourceItem {
                title: title.clone(),
                subtitle: "已打开窗口 · 切换".to_string(),
                action: SpotlightAction::FocusWindow { hwnd: *hwnd },
            });
        }
        if let Some(ref apps) = self.cached_apps {
            pool.extend(apps.iter().cloned());
        }
        pool.extend(builtin_commands());
        self.results = search_spotlight(&self.query, &pool, MAX_RESULTS);
        if self.selected >= self.results.len() {
            self.selected = 0;
        }
    }

    fn render(&mut self, alpha: f32, caret_on: bool, palette: &DockPalette) {
        let s = self.monitor.scale;
        let row_area_h = if self.results.is_empty() {
            0.0
        } else {
            6.0 + self.results.len() as f32 * ROW_H + 6.0
        };
        let box_h = INPUT_H + row_area_h;
        let y_offset = (1.0 - alpha) * -12.0;

        let _ = self.surface.update_glass_rect(
            0.0,
            y_offset * s,
            MODAL_W * s,
            box_h * s,
            RADIUS * s,
            palette.spotlight_bg,
            alpha,
        );

        self.surface.begin_draw();
        let ctx = self.surface.d2d();

        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: y_offset + 0.5,
                right: MODAL_W - 0.5,
                bottom: y_offset + box_h - 0.5,
            },
            radiusX: RADIUS,
            radiusY: RADIUS,
        };
        let mut bcol = palette.pill_border_outer;
        bcol[3] *= alpha;
        if let Ok(b) = make_brush(ctx, bcol) {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &b, 1.0, None);
            }
        }
        let hi = palette.pill_border_inner_highlight;
        if let Ok(rim) = make_vertical_gradient(
            ctx,
            y_offset,
            y_offset + box_h,
            [hi[0], hi[1], hi[2], hi[3] * alpha],
            [hi[0], hi[1], hi[2], hi[3] * 0.18 * alpha],
        ) {
            let inner = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.25,
                    top: y_offset + 1.25,
                    right: MODAL_W - 1.25,
                    bottom: y_offset + box_h - 1.25,
                },
                radiusX: RADIUS - 1.0,
                radiusY: RADIUS - 1.0,
            };
            unsafe {
                ctx.DrawRoundedRectangle(&inner, &rim, 1.0, None);
            }
        }

        // Magnifying glass vector icon on left.
        let mut tc = palette.menubar_text;
        tc[3] *= alpha;
        let mut mc = palette.menubar_muted_text;
        mc[3] *= alpha;
        if let Ok(tb) = make_brush(ctx, tc) {
            let cx = 29.0;
            let cy = y_offset + INPUT_H * 0.5 - 1.0;
            let lens = D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: 7.5,
                radiusY: 7.5,
            };
            unsafe {
                ctx.DrawEllipse(&lens, &tb, 2.0, None);
                ctx.DrawLine(
                    Vector2 {
                        x: cx + 5.5,
                        y: cy + 5.5,
                    },
                    Vector2 {
                        x: cx + 10.5,
                        y: cy + 10.5,
                    },
                    &tb,
                    2.0,
                    None,
                );
            }
        }

        // Query text or placeholder.
        let display = if self.query.is_empty() {
            "Spotlight 搜索应用、窗口或算式…"
        } else {
            self.query.as_str()
        };
        let text_col = if self.query.is_empty() { mc } else { tc };
        if let Ok(br) = make_brush(ctx, text_col) {
            let shown = if !self.query.is_empty() && caret_on {
                format!("{display}|")
            } else {
                display.to_string()
            };
            let wide: Vec<u16> = shown.encode_utf16().collect();
            let tr = D2D_RECT_F {
                left: 52.0,
                top: y_offset,
                right: MODAL_W - 22.0,
                bottom: y_offset + INPUT_H,
            };
            unsafe {
                ctx.DrawText(
                    &wide,
                    &self.input_format,
                    &tr,
                    &br,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        if !self.results.is_empty() {
            let mut sep = palette.separator_color;
            sep[3] *= alpha;
            if let Ok(sb) = make_brush(ctx, sep) {
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: 16.0,
                            y: y_offset + INPUT_H,
                        },
                        Vector2 {
                            x: MODAL_W - 16.0,
                            y: y_offset + INPUT_H,
                        },
                        &sb,
                        0.8,
                        None,
                    );
                }
            }

            for (i, item) in self.results.iter().enumerate() {
                let top = y_offset + INPUT_H + 6.0 + i as f32 * ROW_H;
                let selected = i == self.selected;
                if selected {
                    let mut sel_bg = palette.spotlight_selection_bg;
                    sel_bg[3] *= alpha;
                    if let Ok(sbr) = make_brush(ctx, sel_bg) {
                        let srr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 8.0,
                                top: top + 2.0,
                                right: MODAL_W - 8.0,
                                bottom: top + ROW_H - 2.0,
                            },
                            radiusX: 10.0,
                            radiusY: 10.0,
                        };
                        unsafe {
                            ctx.FillRoundedRectangle(&srr, &sbr);
                        }
                    }
                }

                // Icon badge.
                let (badge_txt, badge_bg) = match item.action {
                    SpotlightAction::CopyText(_) => ("=", [0.96, 0.56, 0.14, 0.92 * alpha]),
                    SpotlightAction::FocusWindow { .. } => ("▣", [0.18, 0.72, 0.45, 0.88 * alpha]),
                    SpotlightAction::Command(SystemCommand::LockScreen) => {
                        ("🔒", [0.46, 0.36, 0.90, 0.88 * alpha])
                    }
                    SpotlightAction::Command(_) => ("⌘", [0.22, 0.56, 0.96, 0.88 * alpha]),
                    SpotlightAction::Launch { .. } => ("◆", [0.32, 0.42, 0.58, 0.78 * alpha]),
                };
                if let Ok(bb) = make_brush(ctx, badge_bg) {
                    let brr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 20.0,
                            top: top + 9.0,
                            right: 48.0,
                            bottom: top + 37.0,
                        },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&brr, &bb);
                    }
                }
                if let Ok(wb) = make_brush(ctx, [1.0, 1.0, 1.0, 0.98 * alpha]) {
                    let bw: Vec<u16> = badge_txt.encode_utf16().collect();
                    let br = D2D_RECT_F {
                        left: 20.0,
                        top: top + 9.0,
                        right: 48.0,
                        bottom: top + 37.0,
                    };
                    unsafe {
                        ctx.DrawText(
                            &bw,
                            &self.badge_format,
                            &br,
                            &wb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }

                let row_fg = if selected {
                    [1.0, 1.0, 1.0, 0.98 * alpha]
                } else {
                    tc
                };
                let row_sub = if selected {
                    [1.0, 1.0, 1.0, 0.80 * alpha]
                } else {
                    mc
                };
                if let Ok(tbr) = make_brush(ctx, row_fg) {
                    let tw: Vec<u16> = item.title.encode_utf16().collect();
                    let tr = D2D_RECT_F {
                        left: 60.0,
                        top: top + 5.0,
                        right: MODAL_W - 22.0,
                        bottom: top + 25.0,
                    };
                    unsafe {
                        ctx.DrawText(
                            &tw,
                            &self.title_format,
                            &tr,
                            &tbr,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                if let Ok(sbr) = make_brush(ctx, row_sub) {
                    let sw: Vec<u16> = item.subtitle.encode_utf16().collect();
                    let sr = D2D_RECT_F {
                        left: 60.0,
                        top: top + 24.0,
                        right: MODAL_W - 22.0,
                        bottom: top + 41.0,
                    };
                    unsafe {
                        ctx.DrawText(
                            &sw,
                            &self.sub_format,
                            &sr,
                            &sbr,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
        }

        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for SpotlightModal {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn scan_installed_apps(config: &DockConfig) -> Vec<SpotlightSourceItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for pin in &config.pinned {
        if seen.insert(pin.name.to_lowercase()) {
            items.push(SpotlightSourceItem {
                title: pin.name.clone(),
                subtitle: "已固定应用 · Enter 启动".to_string(),
                action: SpotlightAction::Launch {
                    target: pin.target.clone(),
                    args: pin.args.clone(),
                },
            });
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    for root in roots {
        collect_lnk_files(&root, 0, &mut items, &mut seen);
    }
    items
}

fn collect_lnk_files(
    dir: &Path,
    depth: usize,
    out: &mut Vec<SpotlightSourceItem>,
    seen: &mut std::collections::HashSet<String>,
) {
    if depth > 4 || out.len() > 260 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk_files(&path, depth + 1, out, seen);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let lower = stem.to_lowercase();
            if lower.contains("uninstall") || lower.contains("卸载") {
                continue;
            }
            if seen.insert(lower) {
                out.push(SpotlightSourceItem {
                    title: stem.to_string(),
                    subtitle: "应用程序 · 开始菜单".to_string(),
                    action: SpotlightAction::Launch {
                        target: path.to_string_lossy().to_string(),
                        args: None,
                    },
                });
            }
        }
    }
}

fn make_fmt(
    core: &GraphicsCore,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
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
    }
    Ok(fmt)
}

unsafe extern "system" fn spotlight_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                EVENTS.with(|e| e.borrow_mut().chars.push(ch));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            EVENTS.with(|e| {
                let mut ev = e.borrow_mut();
                if vk == VK_ESCAPE.0 {
                    ev.escape = true;
                } else if vk == VK_RETURN.0 {
                    ev.enter = true;
                } else if vk == VK_BACK.0 {
                    ev.backspace = true;
                } else if vk == VK_UP.0 {
                    ev.move_sel -= 1;
                } else if vk == VK_DOWN.0 {
                    ev.move_sel += 1;
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                EVENTS.with(|e| e.borrow_mut().mouse_pos = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                EVENTS.with(|e| e.borrow_mut().click_pos = Some((pt.x, pt.y)));
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                EVENTS.with(|e| e.borrow_mut().dismiss = true);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
