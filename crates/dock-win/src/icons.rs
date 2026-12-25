use std::collections::HashMap;
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_PROPERTIES1, ID2D1Bitmap1, ID2D1DeviceContext};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_SYSICONINDEX,
    SHGetFileInfoW, SHGetImageList, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetIconInfo, HICON, ICON_BIG,
    ICON_SMALL2, ICONINFO, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::{HSTRING, PCWSTR};

const SHIL_EXTRALARGE: i32 = 2;
const SHIL_JUMBO: i32 = 4;
const MAX_CACHED_ICONS: usize = 64;

struct IconPixels {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

#[derive(Clone)]
pub struct CachedIcon {
    pub bitmap: Option<ID2D1Bitmap1>,
    pub is_full_bleed: bool,
    pub is_mostly_light: bool,
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct OwnedGdiObj(HGDIOBJ);
impl Drop for OwnedGdiObj {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

struct CacheEntry {
    icon: CachedIcon,
    last_used: u64,
}

pub struct IconCache {
    entries: HashMap<String, CacheEntry>,
    tick: u64,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn get_or_load(
        &mut self,
        ctx: &ID2D1DeviceContext,
        key: &str,
        exe_path: &str,
        fallback_hwnd: Option<usize>,
    ) -> CachedIcon {
        self.tick = self.tick.wrapping_add(1);
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_used = self.tick;
            return entry.icon.clone();
        }

        let icon = if let Some(pixels) = extract_best_icon_pixels(exe_path, fallback_hwnd) {
            let (is_full_bleed, is_mostly_light) = analyze_icon_pixels(&pixels);
            let bitmap = create_d2d_bitmap(ctx, &pixels);
            CachedIcon {
                bitmap,
                is_full_bleed,
                is_mostly_light,
            }
        } else {
            CachedIcon {
                bitmap: None,
                is_full_bleed: false,
                is_mostly_light: false,
            }
        };

        if self.entries.len() >= MAX_CACHED_ICONS
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }

        self.entries.insert(
            key.to_string(),
            CacheEntry {
                icon: icon.clone(),
                last_used: self.tick,
            },
        );
        icon
    }
}

fn create_d2d_bitmap(ctx: &ID2D1DeviceContext, pixels: &IconPixels) -> Option<ID2D1Bitmap1> {
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let size = D2D_SIZE_U {
        width: pixels.width,
        height: pixels.height,
    };
    let pitch = pixels.width.saturating_mul(4);
    unsafe {
        ctx.CreateBitmap(size, Some(pixels.bgra.as_ptr().cast()), pitch, &props)
            .ok()
    }
}

fn extract_best_icon_pixels(exe_path: &str, fallback_hwnd: Option<usize>) -> Option<IconPixels> {
    if !exe_path.is_empty() && Path::new(exe_path).exists() {
        // 1. Prefer Windows 11 modern IShellItemImageFactory (256x256 crisp alpha icons).
        if let Some(pixels) = extract_shell_item_factory_icon(exe_path) {
            return Some(trim_transparent_padding(crop_legacy_jumbo_padding(pixels)));
        }
        // 2. Fallback to SHGetImageList (SHIL_JUMBO / SHIL_EXTRALARGE).
        if let Some(icon) = extract_shell_icon(exe_path)
            && let Some(pixels) = hicon_to_premultiplied_bgra(icon.0)
        {
            return Some(trim_transparent_padding(crop_legacy_jumbo_padding(pixels)));
        }
    }

    // 3. Fallback to live window icon.
    if let Some(hwnd_raw) = fallback_hwnd {
        let hwnd = HWND(hwnd_raw as *mut _);
        if let Some(hicon) = get_window_icon(hwnd)
            && let Some(pixels) = hicon_to_premultiplied_bgra(hicon)
        {
            return Some(trim_transparent_padding(crop_legacy_jumbo_padding(pixels)));
        }
    }

    None
}

fn extract_shell_item_factory_icon(path: &str) -> Option<IconPixels> {
    let hpath = HSTRING::from(path);
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(hpath.as_ptr()), None).ok()? };
    let hbmp = unsafe {
        factory
            .GetImage(SIZE { cx: 256, cy: 256 }, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)
            .ok()?
    };
    let guard = OwnedGdiObj(hbmp.into());
    if guard.0.is_invalid() {
        return None;
    }
    hbitmap_to_premultiplied_bgra(hbmp)
}

fn extract_shell_icon(path: &str) -> Option<OwnedIcon> {
    let hpath = HSTRING::from(path);
    let mut sfi = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(hpath.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        )
    };
    if res == 0 {
        return None;
    }

    for &list_id in &[SHIL_JUMBO, SHIL_EXTRALARGE] {
        if let Ok(image_list) = unsafe { SHGetImageList::<IImageList>(list_id) }
            && let Ok(hicon) = unsafe { image_list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) }
            && !hicon.is_invalid()
        {
            return Some(OwnedIcon(hicon));
        }
    }
    None
}

fn get_window_icon(hwnd: HWND) -> Option<HICON> {
    for &kind in &[ICON_BIG, ICON_SMALL2] {
        let mut out: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut out),
            )
        };
        if ok.0 != 0 && out != 0 {
            return Some(HICON(out as *mut _));
        }
    }
    for index in [GCLP_HICON, GCLP_HICONSM] {
        let raw = unsafe { GetClassLongPtrW(hwnd, index) };
        if raw != 0 {
            return Some(HICON(raw as *mut _));
        }
    }
    None
}

fn hbitmap_to_premultiplied_bgra(hbmp: HBITMAP) -> Option<IconPixels> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            hbmp.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast()),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }
    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight as u32;
    let dc = ScreenDc(unsafe { GetDC(None) });
    if dc.0.is_invalid() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bmp.bmWidth,
            biHeight: -bmp.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let lines = unsafe {
        GetDIBits(
            dc.0,
            hbmp,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    if !has_alpha {
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
    }
    Some(IconPixels {
        width,
        height,
        bgra,
    })
}

fn hicon_to_premultiplied_bgra(hicon: HICON) -> Option<IconPixels> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let color_guard = OwnedGdiObj(info.hbmColor.into());
    let mask_guard = OwnedGdiObj(info.hbmMask.into());

    if info.hbmColor.is_invalid() {
        return None;
    }

    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            color_guard.0,
            size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast()),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }

    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight as u32;
    let dc = ScreenDc(unsafe { GetDC(None) });
    if dc.0.is_invalid() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bmp.bmWidth,
            biHeight: -bmp.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let lines = unsafe {
        GetDIBits(
            dc.0,
            info.hbmColor,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    if !has_alpha && !mask_guard.0.is_invalid() {
        let mut mask_bgra = vec![0u8; (width * height * 4) as usize];
        let mut mask_bmi = bmi;
        let mask_lines = unsafe {
            GetDIBits(
                dc.0,
                info.hbmMask,
                0,
                height,
                Some(mask_bgra.as_mut_ptr().cast()),
                &mut mask_bmi,
                DIB_RGB_COLORS,
            )
        };
        if mask_lines != 0 {
            for (dst, mask_px) in bgra
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask_bgra.as_chunks::<4>().0.iter())
            {
                dst[3] = if mask_px[0] == 0 { 255 } else { 0 };
            }
        } else {
            for dst in bgra.as_chunks_mut::<4>().0 {
                dst[3] = 255;
            }
        }
    }

    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
    }

    Some(IconPixels {
        width,
        height,
        bgra,
    })
}

/// Detects full-bleed square/rounded icons and flags mostly pale/white icons
/// so they receive a sleek dark graphite Apple squircle plate.
fn analyze_icon_pixels(pixels: &IconPixels) -> (bool, bool) {
    let mut opaque_count: usize = 0;
    let mut luma_sum = 0.0_f64;
    let mut sat_sum = 0.0_f64;
    let mut vis_count: usize = 0;

    let step = ((pixels.width.max(pixels.height)) / 64).max(1) as usize;
    let mut sampled: usize = 0;

    let mut y = 0usize;
    while y < pixels.height as usize {
        let mut x = 0usize;
        while x < pixels.width as usize {
            let idx = (y * pixels.width as usize + x) * 4;
            let b = pixels.bgra[idx];
            let g = pixels.bgra[idx + 1];
            let r = pixels.bgra[idx + 2];
            let a = pixels.bgra[idx + 3];
            sampled += 1;
            if a > 200 {
                opaque_count += 1;
            }
            if a > 64 {
                let af = a as f32 / 255.0;
                let rf = (r as f32 / 255.0 / af).clamp(0.0, 1.0);
                let gf = (g as f32 / 255.0 / af).clamp(0.0, 1.0);
                let bf = (b as f32 / 255.0 / af).clamp(0.0, 1.0);
                let max_c = rf.max(gf).max(bf);
                let min_c = rf.min(gf).min(bf);
                let sat = if max_c > 0.01 {
                    (max_c - min_c) / max_c
                } else {
                    0.0
                };
                let luma = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
                luma_sum += luma as f64;
                sat_sum += sat as f64;
                vis_count += 1;
            }
            x += step;
        }
        y += step;
    }

    let fill_ratio = if sampled > 0 {
        opaque_count as f32 / sampled as f32
    } else {
        0.0
    };
    let is_full_bleed = fill_ratio > 0.72;
    let avg_luma = if vis_count > 0 {
        luma_sum / vis_count as f64
    } else {
        0.5
    };
    let avg_sat = if vis_count > 0 {
        sat_sum / vis_count as f64
    } else {
        0.0
    };
    let is_mostly_light = avg_luma > 0.78 && avg_sat < 0.25;
    (is_full_bleed, is_mostly_light)
}

fn crop_legacy_jumbo_padding(pixels: IconPixels) -> IconPixels {
    if pixels.width < 128 || pixels.height < 128 {
        return pixels;
    }

    let mut max_x: u32 = 0;
    let mut max_y: u32 = 0;
    let mut any_opaque = false;

    for y in 0..pixels.height {
        let row_start = (y * pixels.width * 4) as usize;
        for x in 0..pixels.width {
            let a = pixels.bgra[row_start + (x as usize) * 4 + 3];
            if a > 8 {
                any_opaque = true;
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !any_opaque || max_x >= 72 || max_y >= 72 {
        return pixels;
    }

    let side = (max_x.max(max_y) + 1).clamp(32, 64);
    let mut cropped = vec![0u8; (side * side * 4) as usize];
    for y in 0..side {
        let src_off = (y * pixels.width * 4) as usize;
        let dst_off = (y * side * 4) as usize;
        let row_bytes = (side * 4) as usize;
        cropped[dst_off..dst_off + row_bytes]
            .copy_from_slice(&pixels.bgra[src_off..src_off + row_bytes]);
    }

    IconPixels {
        width: side,
        height: side,
        bgra: cropped,
    }
}

/// Crops excessive transparent margins into a centered square with ~6% margin so
/// small/padded Windows icons render at the same optical scale as modern app icons.
fn trim_transparent_padding(pixels: IconPixels) -> IconPixels {
    let w = pixels.width;
    let h = pixels.height;
    if w < 24 || h < 24 {
        return pixels;
    }

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for y in 0..h {
        let row_start = (y * w * 4) as usize;
        for x in 0..w {
            if pixels.bgra[row_start + (x as usize) * 4 + 3] > 16 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return pixels;
    }

    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let max_dim = bw.max(bh);
    let canvas_dim = w.max(h);
    if max_dim as f32 > canvas_dim as f32 * 0.78 {
        return pixels;
    }

    let pad = ((max_dim as f32) * 0.06).round() as u32;
    let side = (max_dim + pad * 2).max(16);
    let dst_off_x = (side - bw) / 2;
    let dst_off_y = (side - bh) / 2;

    let mut out = vec![0u8; (side * side * 4) as usize];
    for sy in 0..bh {
        let src_row = (((min_y + sy) * w + min_x) * 4) as usize;
        let dst_row = (((dst_off_y + sy) * side + dst_off_x) * 4) as usize;
        let bytes = (bw * 4) as usize;
        out[dst_row..dst_row + bytes].copy_from_slice(&pixels.bgra[src_row..src_row + bytes]);
    }

    IconPixels {
        width: side,
        height: side,
        bgra: out,
    }
}
