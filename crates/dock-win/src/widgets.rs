use dock_core::{CalendarMonth, DockPalette, WidgetConfig, weekday_zh_full};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteTextFormat,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_BOTTOM, IDC_ARROW,
    LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOSIZE,
    SetWindowPos, ShowWindow, WINDOWPOS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::compositor::{make_brush, make_vertical_gradient};
use crate::graphics::{GlassSurface, GraphicsCore, best_ui_font_family};
use crate::win_util::MonitorMetrics;

const WIDGET_W: f32 = 256.0;
const WIDGET_H: f32 = 276.0;
const WIDGET_RADIUS: f32 = 22.0;

#[derive(Default)]
struct DragState {
    dragging: bool,
    start_cursor: (i32, i32),
    start_pos: (i32, i32),
    moved_to: Option<(i32, i32)>,
    drop_finished: bool,
}

thread_local! {
    static DRAG_STATE: std::cell::RefCell<DragState> = std::cell::RefCell::new(DragState::default());
}

pub struct DesktopWidget {
    hwnd: HWND,
    surface: GlassSurface,
    time_format: IDWriteTextFormat,
    date_format: IDWriteTextFormat,
    month_format: IDWriteTextFormat,
    day_format: IDWriteTextFormat,
    day_bold_format: IDWriteTextFormat,
    pos_phys: (i32, i32),
    monitor: MonitorMetrics,
    visible: bool,
    last_minute_key: u32,
    last_theme_light: bool,
}

impl DesktopWidget {
    pub fn new(
        core: &GraphicsCore,
        hinstance: HINSTANCE,
        monitor: MonitorMetrics,
        config: &WidgetConfig,
        menubar_top_h: f32,
        menubar_right_w: f32,
    ) -> Result<Self> {
        let class_name = w!("SilkDockWidgetClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(widget_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let w_px = (WIDGET_W * monitor.scale).ceil() as i32;
        let h_px = (WIDGET_H * monitor.scale).ceil() as i32;
        let default_x =
            monitor.left + monitor.width - w_px - ((menubar_right_w + 24.0) * monitor.scale) as i32;
        let default_y = monitor.top + ((menubar_top_h + 24.0) * monitor.scale) as i32;
        let x = config
            .x
            .map(|lx| monitor.left + (lx * monitor.scale) as i32)
            .unwrap_or(default_x)
            .clamp(monitor.left, monitor.left + monitor.width - w_px);
        let y = config
            .y
            .map(|ly| monitor.top + (ly * monitor.scale) as i32)
            .unwrap_or(default_y)
            .clamp(monitor.top, monitor.top + monitor.height - h_px);

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
                class_name,
                w!("SilkDock Widget"),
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
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
        }

        let surface = GlassSurface::new(core, hwnd, w_px as u32, h_px as u32, monitor.scale)?;

        let time_format = make_fmt(core, 42.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let date_format = make_fmt(core, 13.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let month_format = make_fmt(core, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let day_format = make_fmt(core, 11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let day_bold_format = make_fmt(core, 11.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;

        if config.enabled {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            }
        }

        Ok(Self {
            hwnd,
            surface,
            time_format,
            date_format,
            month_format,
            day_format,
            day_bold_format,
            pos_phys: (x, y),
            monitor,
            visible: config.enabled,
            last_minute_key: u32::MAX,
            last_theme_light: true,
        })
    }

    pub fn screen_rect_phys(&self) -> Option<RECT> {
        if !self.visible {
            return None;
        }
        let w_px = (WIDGET_W * self.monitor.scale).ceil() as i32;
        let h_px = (WIDGET_H * self.monitor.scale).ceil() as i32;
        Some(RECT {
            left: self.pos_phys.0,
            top: self.pos_phys.1,
            right: self.pos_phys.0 + w_px,
            bottom: self.pos_phys.1 + h_px,
        })
    }

    pub fn update_layout(
        &mut self,
        monitor: MonitorMetrics,
        config: &WidgetConfig,
        menubar_top_h: f32,
        menubar_right_w: f32,
    ) {
        self.monitor = monitor;
        let w_px = (WIDGET_W * monitor.scale).ceil() as i32;
        let h_px = (WIDGET_H * monitor.scale).ceil() as i32;
        let default_x =
            monitor.left + monitor.width - w_px - ((menubar_right_w + 24.0) * monitor.scale) as i32;
        let default_y = monitor.top + ((menubar_top_h + 24.0) * monitor.scale) as i32;
        let x = config
            .x
            .map(|lx| monitor.left + (lx * monitor.scale) as i32)
            .unwrap_or(default_x)
            .clamp(monitor.left, monitor.left + monitor.width - w_px);
        let y = config
            .y
            .map(|ly| monitor.top + (ly * monitor.scale) as i32)
            .unwrap_or(default_y)
            .clamp(monitor.top, monitor.top + monitor.height - h_px);
        self.pos_phys = (x, y);
        unsafe {
            let _ = SetWindowPos(hwnd_val(self.hwnd), Some(HWND_BOTTOM), x, y, w_px, h_px, SWP_NOACTIVATE);
        }
        let _ = self.surface.resize(w_px as u32, h_px as u32, monitor.scale);
        self.last_minute_key = u32::MAX;
    }

    /// Returns updated logical `(x, y)` whenever the user finishes dragging the widget.
    pub fn tick(
        &mut self,
        config: &WidgetConfig,
        palette: &DockPalette,
        force_redraw: bool,
    ) -> Option<(f32, f32)> {
        if !config.enabled {
            if self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
            return None;
        } else if !self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    self.pos_phys.0,
                    self.pos_phys.1,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE,
                );
            }
            self.visible = true;
            self.last_minute_key = u32::MAX;
        }

        let mut persisted_pos = None;
        let (moved_to, dropped) = DRAG_STATE.with(|d| {
            let mut st = d.borrow_mut();
            let mv = st.moved_to.take();
            let dr = st.drop_finished;
            st.drop_finished = false;
            (mv, dr)
        });
        if let Some((nx, ny)) = moved_to {
            let w_px = (WIDGET_W * self.monitor.scale).ceil() as i32;
            let h_px = (WIDGET_H * self.monitor.scale).ceil() as i32;
            let cx = nx.clamp(self.monitor.left, self.monitor.left + self.monitor.width - w_px);
            let cy = ny.clamp(self.monitor.top, self.monitor.top + self.monitor.height - h_px);
            self.pos_phys = (cx, cy);
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    cx,
                    cy,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE,
                );
            }
        }
        if dropped {
            persisted_pos = Some((
                (self.pos_phys.0 - self.monitor.left) as f32 / self.monitor.scale,
                (self.pos_phys.1 - self.monitor.top) as f32 / self.monitor.scale,
            ));
        }

        let st = unsafe { GetLocalTime() };
        let minute_key = (st.wYear as u32) * 1000000
            + (st.wMonth as u32) * 10000
            + (st.wDay as u32) * 1000
            + (st.wHour as u32) * 60
            + st.wMinute as u32;
        let theme_light = palette.theme == dock_core::ResolvedTheme::Light;
        if force_redraw || minute_key != self.last_minute_key || theme_light != self.last_theme_light {
            self.last_minute_key = minute_key;
            self.last_theme_light = theme_light;
            self.render(palette, st);
        }

        persisted_pos
    }

    fn render(&mut self, palette: &DockPalette, st: windows::Win32::Foundation::SYSTEMTIME) {
        let s = self.monitor.scale;
        let _ = self.surface.update_glass_rect(
            0.0,
            0.0,
            WIDGET_W * s,
            WIDGET_H * s,
            WIDGET_RADIUS * s,
            palette.widget_bg,
            1.0,
        );

        self.surface.begin_draw();
        let ctx = self.surface.d2d();

        // Outer border + top specular rim.
        let inner_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.75,
                top: 0.75,
                right: WIDGET_W - 0.75,
                bottom: WIDGET_H - 0.75,
            },
            radiusX: WIDGET_RADIUS - 0.75,
            radiusY: WIDGET_RADIUS - 0.75,
        };
        let hi = palette.pill_border_inner_highlight;
        if let Ok(rim) = make_vertical_gradient(
            ctx,
            0.0,
            WIDGET_H,
            hi,
            [hi[0], hi[1], hi[2], hi[3] * 0.2],
        ) {
            unsafe {
                ctx.DrawRoundedRectangle(&inner_rr, &rim, 1.0, None);
            }
        }
        if let Ok(outer) = make_brush(ctx, palette.pill_border_outer) {
            let outer_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.25,
                    top: 0.25,
                    right: WIDGET_W - 0.25,
                    bottom: WIDGET_H - 0.25,
                },
                radiusX: WIDGET_RADIUS,
                radiusY: WIDGET_RADIUS,
            };
            unsafe {
                ctx.DrawRoundedRectangle(&outer_rr, &outer, 0.75, None);
            }
        }

        // Large Apple-style clock.
        let time_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        if let Ok(text_brush) = make_brush(ctx, palette.menubar_text) {
            let tw: Vec<u16> = time_str.encode_utf16().collect();
            let tr = D2D_RECT_F {
                left: 20.0,
                top: 14.0,
                right: WIDGET_W - 20.0,
                bottom: 66.0,
            };
            unsafe {
                ctx.DrawText(
                    &tw,
                    &self.time_format,
                    &tr,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Date + Chinese weekday.
        let wk = weekday_zh_full(st.wYear, st.wMonth as u8, st.wDay as u8);
        let date_str = format!("{}年{}月{}日 · {}", st.wYear, st.wMonth, st.wDay, wk);
        if let Ok(muted) = make_brush(ctx, palette.widget_muted_text) {
            let dw: Vec<u16> = date_str.encode_utf16().collect();
            let dr = D2D_RECT_F {
                left: 22.0,
                top: 62.0,
                right: WIDGET_W - 20.0,
                bottom: 84.0,
            };
            unsafe {
                ctx.DrawText(
                    &dw,
                    &self.date_format,
                    &dr,
                    &muted,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Subtle divider line.
        if let Ok(div) = make_brush(ctx, palette.separator_color) {
            unsafe {
                ctx.DrawLine(
                    Vector2 { x: 20.0, y: 92.0 },
                    Vector2 {
                        x: WIDGET_W - 20.0,
                        y: 92.0,
                    },
                    &div,
                    0.8,
                    None,
                );
            }
        }

        // Monthly Calendar Header.
        let month_label = format!("{} 月", st.wMonth);
        if let Ok(accent) = make_brush(ctx, palette.widget_accent) {
            let mw: Vec<u16> = month_label.encode_utf16().collect();
            let mr = D2D_RECT_F {
                left: 22.0,
                top: 98.0,
                right: WIDGET_W - 20.0,
                bottom: 118.0,
            };
            unsafe {
                ctx.DrawText(
                    &mw,
                    &self.month_format,
                    &mr,
                    &accent,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let headers = ["一", "二", "三", "四", "五", "六", "日"];
        let grid_left = 16.0;
        let cell_w = (WIDGET_W - grid_left * 2.0) / 7.0;
        let hdr_top = 120.0;
        if let Ok(muted) = make_brush(ctx, palette.widget_muted_text) {
            for (i, h) in headers.iter().enumerate() {
                let hw: Vec<u16> = h.encode_utf16().collect();
                let r = D2D_RECT_F {
                    left: grid_left + i as f32 * cell_w,
                    top: hdr_top,
                    right: grid_left + (i + 1) as f32 * cell_w,
                    bottom: hdr_top + 18.0,
                };
                unsafe {
                    ctx.DrawText(
                        &hw,
                        &self.day_format,
                        &r,
                        &muted,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let cal = CalendarMonth::from_date(st.wYear, st.wMonth as u8, st.wDay as u8);
        let grid_top = 140.0;
        let cell_h = 20.5;
        let text_brush = make_brush(ctx, palette.menubar_text).ok();
        let accent_brush = make_brush(ctx, palette.widget_accent).ok();
        let white_brush = make_brush(ctx, [1.0, 1.0, 1.0, 0.98]).ok();

        for (idx, cell) in cal.cells.iter().enumerate() {
            let Some(day) = cell else {
                continue;
            };
            let row = idx / 7;
            let col = idx % 7;
            let left = grid_left + col as f32 * cell_w;
            let top = grid_top + row as f32 * cell_h;
            let r = D2D_RECT_F {
                left,
                top,
                right: left + cell_w,
                bottom: top + cell_h,
            };
            let dw: Vec<u16> = format!("{day}").encode_utf16().collect();
            if *day == cal.today {
                if let (Some(ab), Some(wb)) = (&accent_brush, &white_brush) {
                    let badge = D2D1_ELLIPSE {
                        point: Vector2 {
                            x: left + cell_w * 0.5,
                            y: top + cell_h * 0.5,
                        },
                        radiusX: 9.5,
                        radiusY: 9.5,
                    };
                    unsafe {
                        ctx.FillEllipse(&badge, ab);
                        ctx.DrawText(
                            &dw,
                            &self.day_bold_format,
                            &r,
                            wb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            } else if let Some(tb) = &text_brush {
                unsafe {
                    ctx.DrawText(
                        &dw,
                        &self.day_format,
                        &r,
                        tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for DesktopWidget {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn hwnd_val(hwnd: HWND) -> HWND {
    hwnd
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

unsafe extern "system" fn widget_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_WINDOWPOSCHANGING => {
            if !lparam.0.eq(&0) {
                let wp = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                // Pin widget permanently to the wallpaper layer behind all normal windows.
                wp.hwndInsertAfter = HWND_BOTTOM;
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                let mut rect = windows::Win32::Foundation::RECT::default();
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect) };
                DRAG_STATE.with(|d| {
                    let mut st = d.borrow_mut();
                    st.dragging = true;
                    st.start_cursor = (pt.x, pt.y);
                    st.start_pos = (rect.left, rect.top);
                });
                unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                DRAG_STATE.with(|d| {
                    let mut st = d.borrow_mut();
                    if st.dragging {
                        st.moved_to = Some((
                            st.start_pos.0 + (pt.x - st.start_cursor.0),
                            st.start_pos.1 + (pt.y - st.start_cursor.1),
                        ));
                    }
                });
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            DRAG_STATE.with(|d| {
                let mut st = d.borrow_mut();
                if st.dragging {
                    st.dragging = false;
                    st.drop_finished = true;
                }
            });
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
