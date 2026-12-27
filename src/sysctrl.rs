//! Lightweight native Windows controls:
//! - Real master volume (Core Audio COM vtable, sub-ms, zero external crates)
//! - Real laptop brightness (debounced WMI background thread)
//! - Connected Bluetooth device discovery (native SetupAPI query)
//! - Shelf file-path persistence (%LOCALAPPDATA%\DynoPill\shelf.txt — never clipboard text)
//! - Native dark mode for Win32 popup menus (uxtheme ordinals 135/136)
use super::*;
use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicI32, Ordering},
    },
};

pub const WM_SYS_REFRESH: u32 = WM_APP + 3;

static BT_CACHE: Mutex<Option<Vec<String>>> = Mutex::new(None);
static BT_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static BRIGHT_TARGET: AtomicI32 = AtomicI32::new(-1);
static BRIGHT_ACTUAL: AtomicI32 = AtomicI32::new(-1);
static BRIGHT_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ---------------- Dark popup menus (Windows 10 1903+ / Windows 11) ----------------

pub unsafe fn enable_dark_menus() {
    let lib = LoadLibraryExW(wide("uxtheme.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if lib.is_null() {
        return;
    }
    if let Some(f) = GetProcAddress(lib, 135usize as *const u8) {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
        let _ = set_mode(1);
    }
    if let Some(f) = GetProcAddress(lib, 136usize as *const u8) {
        let flush: unsafe extern "system" fn() = std::mem::transmute(f);
        flush();
    }
}

// ---------------- Windows 11 DWM rounded corners & shadow (cached to eliminate flicker) ----------------

type DwmSetAttr = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
static DWM_FN: std::sync::OnceLock<Option<DwmSetAttr>> = std::sync::OnceLock::new();
thread_local! {
    static DWM_STATE: Cell<Option<(HWND, bool)>> = const { Cell::new(None) };
}

fn dwm_set_attr() -> Option<DwmSetAttr> {
    *DWM_FN.get_or_init(|| unsafe {
        let lib = LoadLibraryExW(wide("dwmapi.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return None;
        }
        let f = GetProcAddress(lib, c"DwmSetWindowAttribute".as_ptr() as *const u8)?;
        Some(std::mem::transmute::<_, DwmSetAttr>(f))
    })
}

pub unsafe fn apply_dwm_pill(hwnd: HWND, rounded: bool) -> bool {
    let Some(set_attr) = dwm_set_attr() else {
        return false;
    };
    if DWM_STATE.get() == Some((hwnd, rounded)) {
        return true; // Skip redundant DWM frame recomposition every animation frame!
    }
    DWM_STATE.set(Some((hwnd, rounded)));
    let dark: i32 = 1;
    let _ = set_attr(hwnd, 20, &dark as *const _ as *const c_void, 4);
    let corner: i32 = if rounded { 2 } else { 1 }; // DWMWCP_ROUND / DWMWCP_DONOTROUND
    let hr = set_attr(hwnd, 33, &corner as *const _ as *const c_void, 4);
    let border: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE for both rounded and non-rounded
    let _ = set_attr(hwnd, 34, &border as *const _ as *const c_void, 4);
    hr == 0
}

// ---------------- GDI+ anti-aliased shape helper ----------------

#[repr(C)]
struct GdiplusStartupInput {
    version: u32,
    debug_cb: usize,
    suppress_bg: i32,
    suppress_codecs: i32,
}

type GpStartup = unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut c_void) -> i32;
type GpCreateFromHDC = unsafe extern "system" fn(HDC, *mut *mut c_void) -> i32;
type GpSetSmooth = unsafe extern "system" fn(*mut c_void, i32) -> i32;
type GpCreateFill = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type GpCreateLineBrush = unsafe extern "system" fn(*const GpPointF, *const GpPointF, u32, u32, i32, *mut *mut c_void) -> i32;
type GpCreatePen = unsafe extern "system" fn(u32, f32, i32, *mut *mut c_void) -> i32;
type GpSetLineCap = unsafe extern "system" fn(*mut c_void, i32, i32, i32) -> i32;

#[repr(C)]
struct GpPointF {
    x: f32,
    y: f32,
}
type GpFillEllipse = unsafe extern "system" fn(*mut c_void, *mut c_void, f32, f32, f32, f32) -> i32;
type GpCreatePath = unsafe extern "system" fn(i32, *mut *mut c_void) -> i32;
type GpAddArc = unsafe extern "system" fn(*mut c_void, f32, f32, f32, f32, f32, f32) -> i32;
type GpClosePath = unsafe extern "system" fn(*mut c_void) -> i32;
type GpFillPath = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
type GpDrawPath = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
type GpDrawLine = unsafe extern "system" fn(*mut c_void, *mut c_void, f32, f32, f32, f32) -> i32;
type GpDel = unsafe extern "system" fn(*mut c_void) -> i32;

struct GpApi {
    create_from_hdc: GpCreateFromHDC,
    set_smooth: GpSetSmooth,
    create_fill: GpCreateFill,
    create_line_brush: GpCreateLineBrush,
    create_pen: GpCreatePen,
    set_line_cap: GpSetLineCap,
    fill_ellipse: GpFillEllipse,
    create_path: GpCreatePath,
    add_arc: GpAddArc,
    close_path: GpClosePath,
    fill_path: GpFillPath,
    draw_path: GpDrawPath,
    draw_line: GpDrawLine,
    del_path: GpDel,
    del_brush: GpDel,
    del_pen: GpDel,
    del_graphics: GpDel,
}

static GP_TOKEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static GP_API: std::sync::OnceLock<Option<GpApi>> = std::sync::OnceLock::new();

fn gp() -> Option<&'static GpApi> {
    GP_API
        .get_or_init(|| unsafe {
            let lib = LoadLibraryExW(wide("gdiplus.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if lib.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal, $t:ty) => {{
                    let p = GetProcAddress(lib, concat!($name, "\0").as_ptr())?;
                    std::mem::transmute::<_, $t>(p)
                }};
            }
            let startup: GpStartup = sym!("GdiplusStartup", GpStartup);
            let mut token = 0usize;
            let input = GdiplusStartupInput { version: 1, debug_cb: 0, suppress_bg: 0, suppress_codecs: 0 };
            if startup(&mut token, &input, null_mut()) != 0 {
                return None;
            }
            GP_TOKEN.store(token, Ordering::SeqCst);
            Some(GpApi {
                create_from_hdc: sym!("GdipCreateFromHDC", GpCreateFromHDC),
                set_smooth: sym!("GdipSetSmoothingMode", GpSetSmooth),
                create_fill: sym!("GdipCreateSolidFill", GpCreateFill),
                create_line_brush: sym!("GdipCreateLineBrush", GpCreateLineBrush),
                create_pen: sym!("GdipCreatePen1", GpCreatePen),
                set_line_cap: sym!("GdipSetPenLineCap197819", GpSetLineCap),
                fill_ellipse: sym!("GdipFillEllipse", GpFillEllipse),
                create_path: sym!("GdipCreatePath", GpCreatePath),
                add_arc: sym!("GdipAddPathArc", GpAddArc),
                close_path: sym!("GdipClosePathFigure", GpClosePath),
                fill_path: sym!("GdipFillPath", GpFillPath),
                draw_path: sym!("GdipDrawPath", GpDrawPath),
                draw_line: sym!("GdipDrawLine", GpDrawLine),
                del_path: sym!("GdipDeletePath", GpDel),
                del_brush: sym!("GdipDeleteBrush", GpDel),
                del_pen: sym!("GdipDeletePen", GpDel),
                del_graphics: sym!("GdipDeleteGraphics", GpDel),
            })
        })
        .as_ref()
}

pub struct AaCanvas {
    api: &'static GpApi,
    g: *mut c_void,
}

impl AaCanvas {
    pub unsafe fn new(dc: HDC) -> Option<Self> {
        let api = gp()?;
        let mut g = null_mut();
        if (api.create_from_hdc)(dc, &mut g) != 0 || g.is_null() {
            return None;
        }
        let _ = (api.set_smooth)(g, 4); // SmoothingModeAntiAlias
        Some(Self { api, g })
    }

    pub unsafe fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, argb: u32) {
        let d = (r * 2.0).min(w).min(h).max(0.5);
        let mut path = null_mut();
        if (self.api.create_path)(0, &mut path) != 0 {
            return;
        }
        let _ = (self.api.add_arc)(path, x, y, d, d, 180.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y, d, d, 270.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        let _ = (self.api.add_arc)(path, x, y + h - d, d, d, 90.0, 90.0);
        let _ = (self.api.close_path)(path);
        let mut brush = null_mut();
        if (self.api.create_fill)(argb, &mut brush) == 0 {
            let _ = (self.api.fill_path)(self.g, brush, path);
            let _ = (self.api.del_brush)(brush);
        }
        let _ = (self.api.del_path)(path);
    }

    /// Liquid-glass vertical gradient rounded rect with optional subtle top specular edge.
    pub unsafe fn fill_glass_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        top_argb: u32,
        bot_argb: u32,
        stroke_argb: Option<u32>,
    ) {
        let d = (r * 2.0).min(w).min(h).max(0.5);
        let mut path = null_mut();
        if (self.api.create_path)(0, &mut path) != 0 {
            return;
        }
        let _ = (self.api.add_arc)(path, x, y, d, d, 180.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y, d, d, 270.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        let _ = (self.api.add_arc)(path, x, y + h - d, d, d, 90.0, 90.0);
        let _ = (self.api.close_path)(path);
        let p1 = GpPointF { x, y };
        let p2 = GpPointF { x, y: y + h.max(1.0) };
        let mut brush = null_mut();
        // WrapModeTileFlipX = 1 prevents seam artifacts at top/bottom edge
        if (self.api.create_line_brush)(&p1, &p2, top_argb, bot_argb, 1, &mut brush) == 0 {
            let _ = (self.api.fill_path)(self.g, brush, path);
            let _ = (self.api.del_brush)(brush);
        }
        if let Some(sc) = stroke_argb {
            let mut pen = null_mut();
            if (self.api.create_pen)(sc, 1.0, 2, &mut pen) == 0 {
                let _ = (self.api.draw_path)(self.g, pen, path);
                let _ = (self.api.del_pen)(pen);
            }
        }
        let _ = (self.api.del_path)(path);
    }

    pub unsafe fn stroke_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, argb: u32) {
        let d = (r * 2.0).min(w).min(h).max(0.5);
        let mut path = null_mut();
        if (self.api.create_path)(0, &mut path) != 0 {
            return;
        }
        let _ = (self.api.add_arc)(path, x, y, d, d, 180.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y, d, d, 270.0, 90.0);
        let _ = (self.api.add_arc)(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        let _ = (self.api.add_arc)(path, x, y + h - d, d, d, 90.0, 90.0);
        let _ = (self.api.close_path)(path);
        let mut pen = null_mut();
        if (self.api.create_pen)(argb, width, 2 /* UnitPixel */, &mut pen) == 0 {
            let _ = (self.api.draw_path)(self.g, pen, path);
            let _ = (self.api.del_pen)(pen);
        }
        let _ = (self.api.del_path)(path);
    }

    pub unsafe fn fill_circle(&self, cx: f32, cy: f32, r: f32, argb: u32) {
        let mut brush = null_mut();
        if (self.api.create_fill)(argb, &mut brush) == 0 {
            let _ = (self.api.fill_ellipse)(self.g, brush, cx - r, cy - r, r * 2.0, r * 2.0);
            let _ = (self.api.del_brush)(brush);
        }
    }

    pub unsafe fn stroke_arc(
        &self,
        cx: f32,
        cy: f32,
        r: f32,
        start_deg: f32,
        sweep_deg: f32,
        width: f32,
        argb: u32,
    ) {
        self.draw_arc((cx, cy), r, (start_deg, sweep_deg), width, argb, false);
    }

    pub unsafe fn stroke_round_arc(
        &self,
        center: (f32, f32),
        r: f32,
        angles: (f32, f32),
        width: f32,
        argb: u32,
    ) {
        self.draw_arc(center, r, angles, width, argb, true);
    }

    unsafe fn draw_arc(
        &self,
        (cx, cy): (f32, f32),
        r: f32,
        (start_deg, sweep_deg): (f32, f32),
        width: f32,
        argb: u32,
        round: bool,
    ) {
        if sweep_deg.abs() < 0.5 || r < 1.0 {
            return;
        }
        let mut path = null_mut();
        if (self.api.create_path)(0, &mut path) != 0 {
            return;
        }
        let d = r * 2.0;
        let _ = (self.api.add_arc)(path, cx - r, cy - r, d, d, start_deg, sweep_deg);
        let mut pen = null_mut();
        if (self.api.create_pen)(argb, width, 2, &mut pen) == 0 {
            if round {
                let _ = (self.api.set_line_cap)(pen, 2, 2, 0);
            }
            let _ = (self.api.draw_path)(self.g, pen, path);
            let _ = (self.api.del_pen)(pen);
        }
        let _ = (self.api.del_path)(path);
    }

    pub unsafe fn hline(&self, x1: f32, x2: f32, y: f32, width: f32, argb: u32) {
        self.stroke_line((x1, y), (x2, y), width, argb);
    }

    pub unsafe fn stroke_line(&self, from: (f32, f32), to: (f32, f32), width: f32, argb: u32) {
        let mut pen = null_mut();
        if (self.api.create_pen)(argb, width, 2, &mut pen) == 0 {
            let _ = (self.api.draw_line)(self.g, pen, from.0, from.1, to.0, to.1);
            let _ = (self.api.del_pen)(pen);
        }
    }
}

impl Drop for AaCanvas {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.api.del_graphics)(self.g);
        }
    }
}

/// Prefer Windows 11 Segoe Fluent Icons (closer to Apple SF Symbols), fall back to MDL2.
pub fn icon_font_name() -> &'static str {
    static FONT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let fluent = std::env::var_os("WINDIR")
            .map(|d| PathBuf::from(d).join("Fonts").join("SegoeIcons.ttf"))
            .is_some_and(|p| p.is_file());
        if fluent { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }
    })
}

pub unsafe fn ui_font(dpi: i32, size: i32, weight: i32, face: &[u16]) -> HFONT {
    native_font(dpi, size, weight, face, CLEARTYPE_QUALITY as u32)
}

unsafe fn native_font(dpi: i32, size: i32, weight: i32, face: &[u16], quality: u32) -> HFONT {
    let height = ((size * dpi + 48) / 96).max(1);
    CreateFontW(
        -height, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32,
        OUT_TT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, quality,
        0, face.as_ptr(),
    )
}

fn adjusted_text(size: i32, weight: i32, scale: i32, style: i32) -> (i32, i32) {
    let offset = [-100, 0, 100, 200][style as usize];
    ((size * scale + 50) / 100, (weight + offset).clamp(300, 800))
}

pub unsafe fn notch_text_font(dpi: i32, size: i32, weight: i32) -> HFONT {
    let scale = settings::number("notch_font_size", 100, 85, 130);
    let style = settings::number("notch_font_weight", 1, 0, 3);
    let (size, weight) = adjusted_text(size, weight, scale, style);
    native_font(dpi, size, weight, &wide(notch_font_name()), CLEARTYPE_QUALITY as u32)
}

pub unsafe fn menu_text_font(dpi: i32, size: i32, weight: i32, face: &[u16]) -> HFONT {
    let scale = settings::number("menu_font_size", 100, 85, 115);
    let style = settings::number("menu_font_weight", 1, 0, 3);
    let (size, weight) = adjusted_text(size, weight, scale, style);
    native_font(dpi, size, weight, face, CLEARTYPE_QUALITY as u32)
}

fn installed_face(candidates: &[&'static str], fallback: &'static str) -> &'static str {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return fallback;
        }
        let found = candidates.iter().copied().find(|name| {
            let font = ui_font(96, 14, 400, &wide(name));
            if font.is_null() {
                return false;
            }
            let previous = SelectObject(dc, font);
            let mut face = [0u16; 64];
            let len = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
            SelectObject(dc, previous);
            DeleteObject(font);
            len > 0 && String::from_utf16_lossy(&face[..len as usize])
                .trim_end_matches('\0').eq_ignore_ascii_case(name)
        });
        DeleteDC(dc);
        found.unwrap_or(fallback)
    }
}

pub const BUNDLED_FONTS: &[(&str, &[u8])] = &[
    ("Basteleur-Moonlight.ttf", include_bytes!("../assets/fonts/Basteleur-Moonlight.ttf")),
    ("Basteleur-Bold.ttf", include_bytes!("../assets/fonts/Basteleur-Bold.ttf")),
    ("HeptaSlab.ttf", include_bytes!("../assets/fonts/HeptaSlab.ttf")),
    ("Gelasio.ttf", include_bytes!("../assets/fonts/Gelasio.ttf")),
    ("Sligoil-Micro.ttf", include_bytes!("../assets/fonts/Sligoil-Micro.ttf")),
    ("Sligoil-MicroMedium.ttf", include_bytes!("../assets/fonts/Sligoil-MicroMedium.ttf")),
    ("Sligoil-MicroBold.ttf", include_bytes!("../assets/fonts/Sligoil-MicroBold.ttf")),
    ("FamiljenGrotesk.ttf", include_bytes!("../assets/fonts/FamiljenGrotesk.ttf")),
];

fn register_bundled_fonts() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        for (_, bytes) in BUNDLED_FONTS {
            let mut count = 0;
            AddFontMemResourceEx(bytes.as_ptr().cast(), bytes.len() as u32, null(), &mut count);
        }
    });
}

#[test]
fn bundled_font_faces_resolve_in_gdi() {
    register_bundled_fonts();
    for face in ["Basteleur Moonlight", "Hepta Slab", "Gelasio", "Sligoil Micro", "Familjen Grotesk"] {
        assert_eq!(installed_face(&[face], ""), face, "{face}");
    }
}

// Keep choice indices in sync with Appearance in settings.cs.
fn font_choice(setting: &str) -> Option<&'static str> {
    const FACES: &[&str] = &[
        "Segoe UI", "Arial", "Bahnschrift", "Tahoma", "Consolas",
        "Times New Roman", "Georgia", "Verdana", "Calibri",
        "Basteleur Moonlight", "Hepta Slab", "Gelasio", "Sligoil Micro", "Familjen Grotesk",
    ];
    let index = settings::number(setting, 0, 0, FACES.len() as i32);
    if (10..=14).contains(&index) {
        register_bundled_fonts();
    }
    (index > 0).then(|| FACES[index as usize - 1])
}

fn automatic_display_font() -> &'static str {
    static FACE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FACE.get_or_init(|| installed_face(&["SF Pro Display", "SF Pro", "Segoe UI Variable Display"], "Segoe UI"))
}

pub fn notch_font_name() -> &'static str {
    font_choice("notch_font").unwrap_or_else(automatic_display_font)
}

pub fn display_font_name() -> &'static str {
    font_choice("menu_font").unwrap_or_else(automatic_display_font)
}

pub fn ui_font_name() -> &'static str {
    static FACE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    font_choice("menu_font").unwrap_or_else(|| {
        FACE.get_or_init(|| installed_face(&["SF Pro Text", "SF Pro", "Segoe UI Variable Text"], "Segoe UI"))
    })
}

/// Detect whether the foreground window is a true fullscreen video/game (NOT a maximized app/tab!).
pub unsafe fn is_fullscreen_app() -> bool {
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == CLOCK.get() || fg == PANEL.get() {
        return false;
    }
    if IsWindowVisible(fg) == 0 || IsIconic(fg) != 0 || IsZoomed(fg) != 0 {
        return false;
    }
    // Maximized browser/editor/app windows have WS_CAPTION; real fullscreen videos/games are borderless
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    if (style & WS_CAPTION) == WS_CAPTION {
        return false;
    }
    // Skip desktop / shell background windows
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, cls.as_mut_ptr(), cls.len() as i32);
    if n > 0 {
        let name = String::from_utf16_lossy(&cls[..n as usize]);
        if matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
    }
    let mut wr = RECT::default();
    if GetWindowRect(fg, &mut wr) == 0 {
        return false;
    }
    let (mon, _) = desktop::display();
    wr.left <= mon.left && wr.top <= mon.top && wr.right >= mon.right && wr.bottom >= mon.bottom
}

pub struct SysMetrics {
    pub ram_pct: u32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub disk_free_gb: f32,
    pub disk_total_gb: f32,
    pub disk_used_pct: u32,
    pub battery_pct: Option<u8>,
    pub charging: bool,
}

pub struct MemoryApp {
    pub name: String,
    pub bytes: u64,
    pub executable: Option<PathBuf>,
}

impl MemoryApp {
    pub fn display_name(&self) -> &str {
        match self.name.as_str() {
            "chatgpt.exe" => "ChatGPT",
            "chrome.exe" => "Google Chrome",
            "codex.exe" => "Codex",
            "explorer.exe" => "File Explorer",
            "firefox.exe" => "Firefox",
            "msedge.exe" => "Microsoft Edge",
            "dynopill.exe" => "DynoPill",
            _ => self.name.strip_suffix(".exe").unwrap_or(&self.name),
        }
    }
}

pub fn top_memory_apps() -> Vec<MemoryApp> {
    use std::collections::HashMap;
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    };

    let mut totals: HashMap<String, (u64, Option<PathBuf>)> = HashMap::new();
    let mut image_path = vec![0u16; 32768];
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut available = Process32FirstW(snapshot, &mut entry);
        while available != 0 {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !process.is_null() {
                let mut counters = PROCESS_MEMORY_COUNTERS {
                    cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    ..Default::default()
                };
                if K32GetProcessMemoryInfo(process, &mut counters, counters.cb) != 0
                    && counters.WorkingSetSize > 0
                {
                    let end = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
                    let (bytes, path) = totals.entry(name).or_default();
                    *bytes += counters.WorkingSetSize as u64;
                    if path.is_none() {
                        let mut length = image_path.len() as u32;
                        if QueryFullProcessImageNameW(process, 0, image_path.as_mut_ptr(), &mut length) != 0 {
                            *path = Some(PathBuf::from(OsString::from_wide(&image_path[..length as usize])));
                        }
                    }
                }
                CloseHandle(process);
            }
            available = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    let mut ranked: Vec<_> = totals.into_iter()
        .map(|(name, (bytes, executable))| MemoryApp { name, bytes, executable }).collect();
    ranked.sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    ranked.truncate(5);
    ranked
}

#[test]
fn memory_snapshot_ranks_at_most_five_running_apps() {
    let apps = top_memory_apps();
    assert!(!apps.is_empty() && apps.len() <= 5);
    assert!(apps.windows(2).all(|pair| pair[0].bytes >= pair[1].bytes));
    assert!(apps.iter().all(|app| !app.name.is_empty() && app.bytes > 0));
}

pub unsafe fn system_snapshot() -> SysMetrics {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemInformation::{
        GlobalMemoryStatusEx, MEMORYSTATUSEX,
    };

    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let (ram_pct, ram_used_gb, ram_total_gb) = if GlobalMemoryStatusEx(&mut mem) != 0 && mem.ullTotalPhys > 0 {
        let total = mem.ullTotalPhys as f64 / 1_073_741_824.0;
        let avail = mem.ullAvailPhys as f64 / 1_073_741_824.0;
        (mem.dwMemoryLoad, (total - avail).max(0.0) as f32, total as f32)
    } else {
        (0, 0.0, 0.0)
    };

    let mut free_avail: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;
    let (disk_free_gb, disk_total_gb, disk_used_pct) = if GetDiskFreeSpaceExW(
        wide("C:\\").as_ptr(),
        &mut free_avail,
        &mut total_bytes,
        &mut total_free,
    ) != 0
        && total_bytes > 0
    {
        let free = free_avail as f64 / 1_073_741_824.0;
        let total = total_bytes as f64 / 1_073_741_824.0;
        let used_pct = (((total_bytes.saturating_sub(free_avail)) as f64 / total_bytes as f64) * 100.0).round() as u32;
        (free as f32, total as f32, used_pct.clamp(0, 100))
    } else {
        (0.0, 0.0, 0)
    };

    let mut pwr = SYSTEM_POWER_STATUS::default();
    let (battery_pct, charging) = if GetSystemPowerStatus(&mut pwr) != 0 && pwr.BatteryLifePercent <= 100 {
        (Some(pwr.BatteryLifePercent), pwr.ACLineStatus == 1)
    } else {
        (None, false)
    };

    SysMetrics {
        ram_pct,
        ram_used_gb,
        ram_total_gb,
        disk_free_gb,
        disk_total_gb,
        disk_used_pct,
        battery_pct,
        charging,
    }
}

// ---------------- Core Audio Master Volume (COM vtable) ----------------

const CLSID_MMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_IAUDIO_ENDPOINT_VOLUME: GUID = GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);

type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type GetDefaultFn = unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32;
type ActivateFn = unsafe extern "system" fn(*mut c_void, *const GUID, u32, *mut c_void, *mut *mut c_void) -> i32;
type GetScalarFn = unsafe extern "system" fn(*mut c_void, *mut f32) -> i32;
type SetScalarFn = unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32;
type GetMuteFn = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type SetMuteFn = unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> i32;

unsafe fn release(ptr: *mut c_void) {
    if !ptr.is_null() {
        let vt = *(ptr as *const *const ReleaseFn);
        (*vt.add(2))(ptr);
    }
}

unsafe fn with_endpoint_volume<R>(f: impl FnOnce(*mut c_void) -> Option<R>) -> Option<R> {
    let mut enumerator: *mut c_void = null_mut();
    let hr = CoCreateInstance(
        &CLSID_MMDEVICE_ENUMERATOR,
        null_mut(),
        CLSCTX_INPROC_SERVER,
        &IID_IMMDEVICE_ENUMERATOR,
        &mut enumerator,
    );
    if hr < 0 || enumerator.is_null() {
        return None;
    }
    let mut device: *mut c_void = null_mut();
    let vt_enum = *(enumerator as *const *const GetDefaultFn);
    // eRender = 0, eMultimedia = 1
    let hr = (*vt_enum.add(4))(enumerator, 0, 1, &mut device);
    release(enumerator);
    if hr < 0 || device.is_null() {
        return None;
    }
    let mut epv: *mut c_void = null_mut();
    let vt_dev = *(device as *const *const ActivateFn);
    let hr = (*vt_dev.add(3))(device, &IID_IAUDIO_ENDPOINT_VOLUME, CLSCTX_INPROC_SERVER, null_mut(), &mut epv);
    release(device);
    if hr < 0 || epv.is_null() {
        return None;
    }
    let out = f(epv);
    release(epv);
    out
}

pub fn get_volume() -> Option<(i32, bool)> {
    unsafe {
        with_endpoint_volume(|epv| {
            let mut level = 0.0f32;
            let vt_get = *(epv as *const *const GetScalarFn);
            if (*vt_get.add(9))(epv, &mut level) < 0 {
                return None;
            }
            let mut muted = 0i32;
            let vt_m = *(epv as *const *const GetMuteFn);
            if (*vt_m.add(15))(epv, &mut muted) < 0 {
                return None;
            }
            Some(((level * 100.0).round().clamp(0.0, 100.0) as i32, muted != 0))
        })
    }
}

pub fn set_volume(pct: i32) {
    let v = (pct.clamp(0, 100) as f32) / 100.0;
    unsafe {
        let _ = with_endpoint_volume(|epv| {
            let vt_set = *(epv as *const *const SetScalarFn);
            let _ = (*vt_set.add(7))(epv, v, null());
            if pct > 0 {
                let vt_m = *(epv as *const *const SetMuteFn);
                let _ = (*vt_m.add(14))(epv, 0, null());
            }
            Some(())
        });
    }
}

pub fn toggle_mute() -> Option<bool> {
    unsafe {
        with_endpoint_volume(|epv| {
            let mut muted = 0i32;
            let vt_gm = *(epv as *const *const GetMuteFn);
            if (*vt_gm.add(15))(epv, &mut muted) < 0 {
                return None;
            }
            let next = if muted == 0 { 1 } else { 0 };
            let vt_sm = *(epv as *const *const SetMuteFn);
            let _ = (*vt_sm.add(14))(epv, next, null());
            Some(next != 0)
        })
    }
}

/// Cycle the default Windows audio output (e.g. speakers <-> Bluetooth earbuds).
/// Returns the new device's friendly name, or `None` if fewer than 2 active outputs exist.
pub fn cycle_audio_output() -> Option<String> {
    use windows::core::{PCWSTR, PWSTR};
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    // PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, pid = 14
    const PKEY_FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    type EnumEndpointsFn = unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32;
    type GetCountFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type ItemFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type GetIdFn = unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> i32;
    type OpenPropFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type GetPropValFn = unsafe extern "system" fn(*mut c_void, *const DEVPROPKEY, *mut [u8; 24]) -> i32;
    type SetDefaultFn = unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> i32;

    unsafe fn device_id(dev: *mut c_void) -> Option<String> {
        let mut raw = PWSTR::null();
        let vt = *(dev as *const *const GetIdFn);
        if (*vt.add(5))(dev, &mut raw) < 0 || raw.is_null() {
            return None;
        }
        let s = raw.to_string().ok();
        CoTaskMemFree(raw.0.cast());
        s
    }

    unsafe fn device_name(dev: *mut c_void) -> String {
        let mut store: *mut c_void = null_mut();
        let vt = *(dev as *const *const OpenPropFn);
        if (*vt.add(4))(dev, 0, &mut store) < 0 || store.is_null() {
            return "Audio Output".into();
        }
        let mut pv = [0u8; 24]; // PROPVARIANT
        let vt_p = *(store as *const *const GetPropValFn);
        let ok = (*vt_p.add(5))(store, &PKEY_FRIENDLY_NAME, &mut pv) >= 0;
        let name = if ok && u16::from_le_bytes([pv[0], pv[1]]) == 31 {
            // VT_LPWSTR (31)
            let ptr = usize::from_le_bytes(pv[8..16].try_into().unwrap_or([0; 8])) as *mut u16;
            if !ptr.is_null() {
                let s = PWSTR(ptr).to_string().ok();
                CoTaskMemFree(ptr.cast());
                s
            } else {
                None
            }
        } else {
            None
        };
        release(store);
        name.unwrap_or_else(|| "Audio Output".into())
    }

    unsafe {
        let mut enumerator: *mut c_void = null_mut();
        if CoCreateInstance(
            &CLSID_MMDEVICE_ENUMERATOR,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IMMDEVICE_ENUMERATOR,
            &mut enumerator,
        ) < 0
            || enumerator.is_null()
        {
            return None;
        }
        // Current default endpoint id
        let mut def_dev: *mut c_void = null_mut();
        let vt_def = *(enumerator as *const *const GetDefaultFn);
        let cur_id = if (*vt_def.add(4))(enumerator, 0, 1, &mut def_dev) >= 0 && !def_dev.is_null() {
            let id = device_id(def_dev);
            release(def_dev);
            id
        } else {
            None
        };
        // Enumerate active render endpoints (eRender = 0, DEVICE_STATE_ACTIVE = 1)
        let mut col: *mut c_void = null_mut();
        let vt_en = *(enumerator as *const *const EnumEndpointsFn);
        if (*vt_en.add(3))(enumerator, 0, 1, &mut col) < 0 || col.is_null() {
            release(enumerator);
            return None;
        }
        let mut count = 0u32;
        let vt_cnt = *(col as *const *const GetCountFn);
        let _ = (*vt_cnt.add(3))(col, &mut count);
        let mut list = Vec::new();
        let vt_it = *(col as *const *const ItemFn);
        for i in 0..count {
            let mut d: *mut c_void = null_mut();
            if (*vt_it.add(4))(col, i, &mut d) >= 0 && !d.is_null() {
                if let Some(id) = device_id(d) {
                    list.push((id, device_name(d)));
                }
                release(d);
            }
        }
        release(col);
        release(enumerator);
        if list.len() < 2 {
            return None;
        }
        let next_idx = cur_id
            .and_then(|c| list.iter().position(|(id, _)| id == &c))
            .map(|i| (i + 1) % list.len())
            .unwrap_or(0);
        let (target_id, target_name) = &list[next_idx];
        let mut policy: *mut c_void = null_mut();
        if CoCreateInstance(
            &CLSID_POLICY_CONFIG,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IPOLICY_CONFIG,
            &mut policy,
        ) < 0
            || policy.is_null()
        {
            return None;
        }
        let id_w = wide(target_id);
        let vt_set = *(policy as *const *const SetDefaultFn);
        for role in [0u32, 1, 2] {
            let _ = (*vt_set.add(13))(policy, PCWSTR(id_w.as_ptr()), role);
        }
        release(policy);
        Some(target_name.clone())
    }
}

// ---------------- Screen Brightness (async WMI) ----------------

pub fn brightness_cached() -> i32 {
    let t = BRIGHT_TARGET.load(Ordering::Relaxed);
    if t >= 0 {
        return t;
    }
    let a = BRIGHT_ACTUAL.load(Ordering::Relaxed);
    if a >= 0 { a } else { 60 }
}

fn native_brightness(target: Option<i32>) -> Option<i32> {
    use windows::{
        Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Win32::System::Variant::{VARIANT, VT_BSTR},
        Win32::System::Wmi::{
            IWbemClassObject, IWbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
            WBEM_INFINITE, WbemLocator,
        },
        core::{BSTR, w},
    };
    const RPC_C_AUTHN_WINNT: u32 = 10;
    const RPC_C_AUTHZ_NONE: u32 = 0;
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let need_uninit = init.is_ok();
        let result = (|| -> Option<i32> {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let services = locator
                .ConnectServer(
                    &BSTR::from("ROOT\\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .ok()?;
            let _ = CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            );
            let query = if target.is_some() {
                "SELECT * FROM WmiMonitorBrightnessMethods"
            } else {
                "SELECT * FROM WmiMonitorBrightness"
            };
            let enumerator = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(query),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .ok()?;
            let mut objects: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            while enumerator
                .Next(WBEM_INFINITE, &mut objects, &mut returned)
                .is_ok()
                && returned > 0
            {
                let Some(obj) = objects[0].take() else {
                    continue;
                };
                if let Some(level) = target {
                    let level = level.clamp(0, 100);
                    let mut path_var = VARIANT::default();
                    obj.Get(w!("__PATH"), 0, &mut path_var, None, None).ok()?;
                    if path_var.Anonymous.Anonymous.vt != VT_BSTR {
                        continue;
                    }
                    let path_str = (*path_var.Anonymous.Anonymous.Anonymous.bstrVal).clone();
                    let mut class_obj = None;
                    services
                        .GetObject(
                            &BSTR::from("WmiMonitorBrightnessMethods"),
                            Default::default(),
                            None,
                            Some(&mut class_obj),
                            None,
                        )
                        .ok()?;
                    let class_obj = class_obj?;
                    let mut in_def = None;
                    class_obj
                        .GetMethod(w!("WmiSetBrightness"), 0, &mut in_def, std::ptr::null_mut())
                        .ok()?;
                    let in_params = in_def?.SpawnInstance(0).ok()?;
                    let timeout = VARIANT::from(0i32);
                    let brightness = VARIANT::from(level as u8);
                    in_params.Put(w!("Timeout"), 0, &timeout, 0).ok()?;
                    in_params
                        .Put(w!("Brightness"), 0, &brightness, 0)
                        .ok()?;
                    services
                        .ExecMethod(
                            &path_str,
                            &BSTR::from("WmiSetBrightness"),
                            Default::default(),
                            None,
                            &in_params,
                            None,
                            None,
                        )
                        .ok()?;
                    return Some(level);
                } else {
                    let mut active = VARIANT::default();
                    if obj.Get(w!("Active"), 0, &mut active, None, None).is_ok()
                        && bool::try_from(&active).unwrap_or(false)
                    {
                        let mut cur = VARIANT::default();
                        if obj
                            .Get(w!("CurrentBrightness"), 0, &mut cur, None, None)
                            .is_ok()
                        {
                            if let Ok(v) = u32::try_from(&cur) {
                                return Some((v as i32).clamp(0, 100));
                            }
                            if let Ok(v) = i32::try_from(&cur) {
                                return Some(v.clamp(0, 100));
                            }
                        }
                    }
                }
            }
            None
        })();
        if need_uninit {
            CoUninitialize();
        }
        result
    }
}

pub fn refresh_brightness(panel: HWND) {
    brightness_worker(panel);
}

pub fn set_brightness(pct: i32, panel: HWND) {
    BRIGHT_TARGET.store(pct.clamp(0, 100), Ordering::SeqCst);
    brightness_worker(panel);
}

fn brightness_worker(panel: HWND) {
    if BRIGHT_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let hwnd = panel as usize;
    std::thread::spawn(move || {
        loop {
            let mut target = BRIGHT_TARGET.load(Ordering::SeqCst);
            if target >= 0 {
                std::thread::sleep(std::time::Duration::from_millis(120));
                target = BRIGHT_TARGET.load(Ordering::SeqCst);
            }
            if let Some(level) = native_brightness((target >= 0).then_some(target))
                .or_else(|| (target >= 0).then(|| native_brightness(None)).flatten())
            {
                BRIGHT_ACTUAL.store(level, Ordering::Relaxed);
            }
            if target >= 0 {
                let _ = BRIGHT_TARGET.compare_exchange(target, -1, Ordering::SeqCst, Ordering::SeqCst);
            }
            BRIGHT_BUSY.store(false, Ordering::SeqCst);
            unsafe { PostMessageW(hwnd as HWND, WM_SYS_REFRESH, 0, 0); }
            if BRIGHT_TARGET.load(Ordering::SeqCst) < 0 || BRIGHT_BUSY.swap(true, Ordering::SeqCst) {
                break;
            }
        }
    });
}

// ---------------- Bluetooth Connected Devices (async PnP query) ----------------

pub fn bt_devices() -> Vec<String> {
    BT_CACHE
        .lock()
        .ok()
        .and_then(|c| c.clone())
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct NearbyBluetooth {
    pub name: String,
    id: windows::core::HSTRING,
    pub paired: bool,
    pub connected: bool,
    container: Option<windows::core::GUID>,
}

static NEARBY_BT: Mutex<Vec<NearbyBluetooth>> = Mutex::new(Vec::new());
static BT_HINT: Mutex<&'static str> = Mutex::new("Refresh to scan");
static BT_STATS: Mutex<Option<std::collections::HashMap<String, (u32, u64)>>> = Mutex::new(None);
static BT_DISCOVERING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static BT_PAIRING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn nearby_bluetooth() -> (Vec<NearbyBluetooth>, &'static str) {
    (NEARBY_BT.lock().map(|devices|devices.clone()).unwrap_or_default(),
        BT_HINT.lock().map(|text|*text).unwrap_or("Bluetooth unavailable"))
}

fn bluetooth_winrt<T>(action: impl FnOnce()->windows::core::Result<T>) -> windows::core::Result<T> {
    use windows::Win32::System::WinRT::{RoInitialize,RoUninitialize,RO_INIT_MULTITHREADED};
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    let result=action();
    unsafe { RoUninitialize(); }
    result
}

fn bt_stats_path() -> Option<std::path::PathBuf> {
    settings::data_dir().map(|dir| dir.join("bt_history.tsv"))
}

fn parse_bt_stats(text: &str) -> std::collections::HashMap<String, (u32, u64)> {
    let mut map = std::collections::HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(c), Some(t), Some(name)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (Ok(count), Ok(ts)) = (c.parse::<u32>(), t.parse::<u64>()) else { continue };
        if !name.is_empty() {
            map.insert(name.to_lowercase(), (count, ts));
        }
    }
    map
}

fn format_bt_stats(map: &std::collections::HashMap<String, (u32, u64)>) -> String {
    let mut rows: Vec<_> = map.iter().collect();
    rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| b.1.1.cmp(&a.1.1)));
    rows.into_iter()
        .take(64)
        .map(|(name, (count, ts))| format!("{count}\t{ts}\t{name}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn bt_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_bt_stats() -> std::collections::HashMap<String, (u32, u64)> {
    if let Ok(mut guard) = BT_STATS.lock() {
        if let Some(ref cached) = *guard {
            return cached.clone();
        }
        let loaded = bt_stats_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| parse_bt_stats(&text))
            .unwrap_or_default();
        *guard = Some(loaded.clone());
        return loaded;
    }
    std::collections::HashMap::new()
}

fn record_bt_connected(names: &[String], bump_count: bool) {
    if names.is_empty() {
        return;
    }
    let now = bt_now_secs();
    let mut snapshot = None;
    if let Ok(mut guard) = BT_STATS.lock() {
        let map = guard.get_or_insert_with(|| {
            bt_stats_path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|text| parse_bt_stats(&text))
                .unwrap_or_default()
        });
        for raw in names {
            let key = raw.trim().replace(['\t', '\r', '\n'], " ").to_lowercase();
            if key.is_empty() {
                continue;
            }
            let entry = map.entry(key).or_insert((0, 0));
            if bump_count || entry.0 == 0 {
                entry.0 = entry.0.saturating_add(1);
            }
            entry.1 = now;
        }
        snapshot = Some(format_bt_stats(map));
    }
    if let (Some(path), Some(data)) = (bt_stats_path(), snapshot) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, data);
    }
}

fn sort_nearby_bluetooth(nearby: &mut [NearbyBluetooth], stats: &std::collections::HashMap<String, (u32, u64)>) {
    nearby.sort_by(|a, b| {
        let (ac, at) = stats.get(&a.name.to_lowercase()).copied().unwrap_or((0, 0));
        let (bc, bt) = stats.get(&b.name.to_lowercase()).copied().unwrap_or((0, 0));
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| bc.cmp(&ac))
            .then_with(|| bt.cmp(&at))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

fn discover_nearby() -> windows::core::Result<Vec<NearbyBluetooth>> {
    use windows::{Devices::Enumeration::{DeviceInformation,DeviceInformationKind},core::HSTRING};
    let selector=HSTRING::from(concat!(
        "(System.Devices.Aep.ProtocolId:={e0cbf06c-cd8b-4647-bb8a-263b43f0f974}",
        " OR System.Devices.Aep.ProtocolId:={bb7bb05e-5972-42b5-94fc-76eaa7084d49})",
        " AND (System.Devices.Aep.IsPresent:=System.StructuredQueryType.Boolean#True",
        " OR System.Devices.Aep.IsConnected:=System.StructuredQueryType.Boolean#True)"
    ));
    use windows::{Devices::Enumeration::{DeviceInformationUpdate,DeviceWatcher},Foundation::TypedEventHandler};
    let container_key=HSTRING::from("System.Devices.Aep.ContainerId");
    let connected_key=HSTRING::from("System.Devices.Aep.IsConnected");
    let properties=windows_collections::IIterable::from(vec![container_key.clone(),connected_key.clone()]);
    let watcher=DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &selector,&properties,DeviceInformationKind::AssociationEndpoint)?;
    let (send,recv)=std::sync::mpsc::channel();
    let added_sender=send.clone();
    let added=watcher.Added(&TypedEventHandler::<DeviceWatcher,DeviceInformation>::new(move |_,device|{
        let Some(device)=device.as_ref() else{return Ok(())};
        let (Ok(id),Ok(name),Ok(pairing))=(device.Id(),device.Name(),device.Pairing()) else{return Ok(())};
        let name=name.to_string();
        let paired=pairing.IsPaired().unwrap_or(false);
        if !name.trim().is_empty() && (paired || pairing.CanPair().unwrap_or(false)){
            use windows::{core::Interface,Foundation::IPropertyValue};
            let props=device.Properties().ok();
            let read=|key| props.as_ref()?.Lookup(key).ok()?.cast::<IPropertyValue>().ok();
            let container=read(&container_key).and_then(|value|value.GetGuid().ok());
            let connected=read(&connected_key).and_then(|value|value.GetBoolean().ok()).unwrap_or(false);
            let _=added_sender.send((id.clone(),Some(NearbyBluetooth{name,id,paired,connected,container})));
        }
        Ok(())
    }))?;
    let removed=watcher.Removed(&TypedEventHandler::<DeviceWatcher,DeviceInformationUpdate>::new(move |_,device|{
        if let Some(device)=device.as_ref() && let Ok(id)=device.Id(){
            let _=send.send((id,None));
        }
        Ok(())
    }))?;
    watcher.Start()?;
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(7);
    let mut nearby:Vec<NearbyBluetooth>=Vec::new();
    while let Ok((id,entry))=recv.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())){
        nearby.retain(|device|device.id!=id);
        if let Some(entry)=entry{nearby.push(entry);}
        if std::time::Instant::now()>=deadline{break}
    }
    let _=watcher.Stop();
    let _=watcher.RemoveAdded(added);
    let _=watcher.RemoveRemoved(removed);
    let connected_names: Vec<String> = nearby.iter().filter(|d| d.connected).map(|d| d.name.clone()).collect();
    if !connected_names.is_empty() {
        record_bt_connected(&connected_names, false);
    }
    let stats = load_bt_stats();
    sort_nearby_bluetooth(&mut nearby, &stats);
    // A dual-mode accessory can report a classic and an LE endpoint.
    let mut names=std::collections::HashSet::new();
    nearby.retain(|device|names.insert(device.name.to_lowercase()));
    Ok(nearby)
}

fn bluetooth_hint(text:&'static str, hwnd:usize) {
    if let Ok(mut hint)=BT_HINT.lock(){*hint=text;}
    unsafe{PostMessageW(hwnd as HWND,WM_SYS_REFRESH,0,0);}
}

pub fn discover_bluetooth(panel:HWND) {
    if BT_DISCOVERING.swap(true,Ordering::SeqCst){return}
    let hwnd=panel as usize;
    if let Ok(mut devices)=NEARBY_BT.lock(){devices.clear();}
    bluetooth_hint("Scanning…",hwnd);
    std::thread::spawn(move||{
        let hint=match bluetooth_winrt(discover_nearby){
            Ok(devices)=>{
                let hint=if devices.is_empty(){"No devices nearby"}else{"Select a device"};
                if let Ok(mut cache)=NEARBY_BT.lock(){*cache=devices;}
                hint
            }
            Err(_)=>"Scan failed · try Refresh",
        };
        bluetooth_hint(hint,hwnd);
        BT_DISCOVERING.store(false,Ordering::SeqCst);
    });
}

pub fn pair_bluetooth(device:NearbyBluetooth,panel:HWND) {
    if BT_PAIRING.swap(true,Ordering::SeqCst){return}
    let hwnd=panel as usize;
    if device.paired {
        bluetooth_hint(if device.connected {"Disconnecting…"}else{"Connecting…"},hwnd);
        std::thread::spawn(move||{
            let connected=bluetooth_winrt(||toggle_bluetooth_audio(&device)).ok().flatten();
            if let Some(connected)=connected {
                if connected {
                    record_bt_connected(std::slice::from_ref(&device.name), true);
                }
                let stats = load_bt_stats();
                if let Ok(mut devices)=NEARBY_BT.lock(){
                    if let Some(row)=devices.iter_mut().find(|row|row.id==device.id){row.connected=connected;}
                    sort_nearby_bluetooth(&mut devices, &stats);
                }
                bluetooth_hint(if connected {"Connected"}else{"Disconnected"},hwnd);
            } else {
                bluetooth_hint("Connection unavailable",hwnd);
            }
            BT_PAIRING.store(false,Ordering::SeqCst);
        });
        return;
    }
    bluetooth_hint("Pairing…",hwnd);
    std::thread::spawn(move||{
        use windows::Devices::Enumeration::{DeviceInformation,DeviceInformationKind,DevicePairingResultStatus};
        let result=bluetooth_winrt(||{
            let endpoint=DeviceInformation::CreateFromIdAsyncWithKindAndAdditionalProperties(
                &device.id,None,
                DeviceInformationKind::AssociationEndpoint)?.join()?;
            endpoint.Pairing()?.PairAsync()?.join()?.Status()
        });
        let hint=match result {
            Ok(DevicePairingResultStatus::Paired|DevicePairingResultStatus::AlreadyPaired)=>{
                if let Ok(mut devices)=NEARBY_BT.lock(){
                    if let Some(row)=devices.iter_mut().find(|row|row.id==device.id){row.paired=true;}
                }
                "Paired"
            }
            Ok(DevicePairingResultStatus::PairingCanceled)=>"Pairing canceled",
            _=>"Could not pair · try Refresh",
        };
        bluetooth_hint(hint,hwnd);
        BT_PAIRING.store(false,Ordering::SeqCst);
    });
}

fn toggle_bluetooth_audio(device:&NearbyBluetooth)->windows::core::Result<Option<bool>> {
    use windows::Win32::{
        Devices::FunctionDiscovery::PKEY_Device_ContainerId,
        Media::{
            Audio::{DEVICE_STATE,DEVICE_STATE_ACTIVE,DEVICE_STATEMASK_ALL,IDeviceTopology,IMMDeviceEnumerator,IPart,MMDeviceEnumerator,eAll},
            KernelStreaming::{IKsControl,KSIDENTIFIER,KSIDENTIFIER_0,KSIDENTIFIER_0_0,KSPROPERTY_ONESHOT_DISCONNECT,
                KSPROPERTY_ONESHOT_RECONNECT,KSPROPERTY_TYPE_GET,KSPROPSETID_BtAudio},
        },
        System::Com::{CLSCTX_ALL,CoCreateInstance,CoTaskMemFree,STGM_READ,StructuredStorage::{PropVariantClear,PropVariantToGUID}},
    };
    use windows::core::{Interface,PCWSTR};
    let Some(container)=device.container else{return Ok(None)};
    unsafe {
        let enumerator:IMMDeviceEnumerator=CoCreateInstance(&MMDeviceEnumerator,None,CLSCTX_ALL)?;
        let endpoints=enumerator.EnumAudioEndpoints(eAll,DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let mut controls=Vec::new();
        let mut matched=Vec::new();
        let mut filters=std::collections::HashSet::new();
        for index in 0..endpoints.GetCount()?{
            let Ok(endpoint)=endpoints.Item(index) else{continue};
            let Ok(store)=endpoint.OpenPropertyStore(STGM_READ) else{continue};
            let Ok(mut value)=store.GetValue(&PKEY_Device_ContainerId) else{continue};
            let id=PropVariantToGUID(&value);
            let _=PropVariantClear(&mut value);
            if id.ok()!=Some(container){continue}
            let filter=(||->windows::core::Result<_>{
                let topology=endpoint.Activate::<IDeviceTopology>(CLSCTX_ALL,None)?;
                let remote=topology.GetConnector(0)?.GetConnectedTo()?.cast::<IPart>()?;
                let id=remote.GetTopologyObject()?.GetDeviceId()?;
                let name=id.to_string();
                let filter=enumerator.GetDevice(PCWSTR(id.0));
                CoTaskMemFree(Some(id.0.cast()));
                Ok((name?,filter?))
            })();
            let Ok((name,filter))=filter else{continue};
            let name=name.to_ascii_uppercase();
            if !(name.contains("BTHENUM")||name.contains("BTHHFENUM")){continue}
            matched.push(endpoint);
            if filters.insert(name) && let Ok(control)=filter.Activate::<IKsControl>(CLSCTX_ALL,None){
                controls.push(control);
            }
        }
        if controls.is_empty(){return Ok(None)}
        let active=||matched.iter().any(|endpoint|endpoint.GetState().ok()==Some(DEVICE_STATE_ACTIVE));
        let connect=!active();
        let property=KSIDENTIFIER{Anonymous:KSIDENTIFIER_0{Anonymous:KSIDENTIFIER_0_0{
            Set:KSPROPSETID_BtAudio,
            Id:if connect{KSPROPERTY_ONESHOT_RECONNECT.0}else{KSPROPERTY_ONESHOT_DISCONNECT.0} as u32,
            Flags:KSPROPERTY_TYPE_GET,
        }}};
        let mut accepted=false;
        for control in controls{
            let mut written=0;
            accepted|=control.KsProperty(&property,std::mem::size_of_val(&property) as u32,
                null_mut(),0,&mut written).is_ok();
        }
        if accepted {
            for _ in 0..20{
                if active()==connect{return Ok(Some(connect))}
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        Ok(None)
    }
}

fn native_bluetooth() -> std::io::Result<Vec<String>> {
    use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*};
    const BLUETOOTH: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    const CONNECTED: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
        pid: 15,
    };
    let mut connected_names = Vec::new();
    let mut paired_names = Vec::new();
    unsafe {
        let devices = SetupDiGetClassDevsW(&BLUETOOTH, null(), null_mut(), DIGCF_PRESENT);
        if devices == INVALID_HANDLE_VALUE as _ {
            return Err(std::io::Error::last_os_error());
        }
        for index in 0.. {
            let mut device = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(devices, index, &mut device) == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_NO_MORE_ITEMS as i32) {
                    SetupDiDestroyDeviceInfoList(devices);
                    return Err(error);
                }
                break;
            }
            let mut property_type = 0;
            let mut connected = 0u8;
            let is_connected = SetupDiGetDevicePropertyW(
                devices,
                &device,
                &CONNECTED,
                &mut property_type,
                &mut connected,
                1,
                null_mut(),
                0,
            ) != 0
                && property_type == DEVPROP_TYPE_BOOLEAN
                && connected != 0;
            let mut name = [0u16; 512];
            if SetupDiGetDevicePropertyW(devices, &device, &DEVPKEY_Device_FriendlyName,
                &mut property_type, name.as_mut_ptr().cast(), std::mem::size_of_val(&name) as u32,
                null_mut(), 0) == 0 || property_type != DEVPROP_TYPE_STRING {
                continue;
            }
            let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
            let name = String::from_utf16_lossy(&name[..end]);
            let lower = name.to_lowercase();
            if !name.is_empty() && !["enumerator","adapter","radio","bluetooth device","le generic",
                "avrcp","rfcomm","service","protocol","network","tdi","hid"].iter().any(|word| lower.contains(word))
            {
                if is_connected {
                    if !connected_names.contains(&name) {
                        connected_names.push(name);
                    }
                } else if !paired_names.contains(&name) && !connected_names.contains(&name) {
                    paired_names.push(name);
                }
            }
        }
        SetupDiDestroyDeviceInfoList(devices);
    }
    let mut names = connected_names;
    for p in paired_names {
        if names.len() >= 3 {
            break;
        }
        if !names.contains(&p) {
            names.push(p);
        }
    }
    names.truncate(3);
    Ok(names)
}

#[test]
#[ignore = "Requires interactive Windows hardware"]
fn native_controls_on_this_pc() {
    let devices = native_bluetooth().expect("Native Bluetooth enumeration");
    println!("Native Bluetooth query found {} connected device(s)", devices.len());
    let original = native_brightness(None).expect("Active WMI brightness provider");
    let target = if original <= 95 { original + 5 } else { original - 5 };
    let applied = native_brightness(Some(target));
    std::thread::sleep(std::time::Duration::from_millis(700));
    let observed = native_brightness(None);
    let restored = native_brightness(Some(original));
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert_eq!(restored, Some(original), "Could not restore original brightness");
    assert_eq!(native_brightness(None), Some(original));
    assert_eq!(applied, Some(target));
    assert_ne!(observed, Some(original), "Brightness did not change");
    let nearby=bluetooth_winrt(discover_nearby).expect("Nearby Bluetooth discovery");
    println!("Windows reported {} nearby Bluetooth endpoint(s)",nearby.len());
}

pub fn refresh_bt(panel: HWND, force: bool) {
    if !force && BT_CACHE.lock().map(|c| c.is_some()).unwrap_or(false) {
        return;
    }
    if BT_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    if force && let Ok(mut c) = BT_CACHE.lock() {
        *c = None;
    }
    let hwnd = panel as usize;
    std::thread::spawn(move || {
        if let Ok(list) = native_bluetooth()
            && let Ok(mut c) = BT_CACHE.lock()
        {
            *c = Some(list);
        }
        BT_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            PostMessageW(hwnd as HWND, WM_SYS_REFRESH, 0, 0);
        }
    });
}

// ---------------- Shelf Path Persistence (file paths only — never clipboard) ----------------

fn shelf_file() -> Option<PathBuf> {
    Some(settings::data_dir()?.join("shelf.txt"))
}

pub fn save_shelf() {
    let Some(path) = shelf_file() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = if settings::persist() {
        HISTORY.with_borrow(shelf_text)
    } else {
        String::new()
    };
    let temporary = path.with_extension("tmp");
    if std::fs::write(&temporary, text).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(temporary);
    }
}

fn shelf_text(history: &History) -> String {
    history.list.iter().filter_map(|item| match &*item.value {
        Content::Path(path) => Some(format!("{}{}", if item.pin {"pin\t"} else {""}, history::path(path).display())),
        _ => None,
    }).collect::<Vec<_>>().join("\n")
}

pub unsafe fn load_shelf() {
    if !settings::persist(){return}
    let Some(path) = shelf_file() else { return };
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for (line, pinned) in shelf_entries(&text).rev() {
        let w = wide(line);
        if valid(&w) {
            HISTORY.with_borrow_mut(|his| {
                if his.add(Content::Path(w)) {
                    his.list[0].pin = pinned;
                }
            });
        }
    }
}

fn shelf_entries(text: &str) -> impl DoubleEndedIterator<Item = (&str, bool)> {
    text.lines().filter_map(|line| {
        let (path, pinned) = line.strip_prefix("pin\t").map_or((line, false), |path| (path, true));
        (!path.trim().is_empty()).then_some((path, pinned))
    })
}

#[test]
fn shelf_entries_load_legacy_paths_and_pins() {
    let mut history = History::default();
    history.add(Content::Path(wide(r"C:\Example\pinned.pdf")));
    history.list[0].pin = true;
    history.add(Content::Path(wide(r"C:\Example\new.pdf")));
    history.add(Content::Text("Clipboard item stays in memory".into()));
    history.list[0].pin = true;
    let text = shelf_text(&history);
    assert_eq!(shelf_entries(&text).collect::<Vec<_>>(),
        [(r"C:\Example\new.pdf", false), (r"C:\Example\pinned.pdf", true)]);
}

// ---------------- Cached Windows Shell File Icons ----------------

#[repr(C)]
struct ShFileInfoW {
    h_icon: HICON,
    i_icon: i32,
    dw_attributes: u32,
    sz_display_name: [u16; 260],
    sz_type_name: [u16; 80],
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFileInfoW(
        psz_path: *const u16,
        dw_file_attributes: u32,
        psfi: *mut ShFileInfoW,
        cb_file_info: u32,
        u_flags: u32,
    ) -> usize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn DrawIconEx(
        hdc: HDC,
        x_left: i32,
        y_top: i32,
        h_icon: HICON,
        cx_width: i32,
        cy_width: i32,
        istep_if_ani_cur: u32,
        hbr_flicker_free_draw: HBRUSH,
        di_flags: u32,
    ) -> i32;
}

thread_local! {
    static SHELL_ICONS: std::cell::RefCell<std::collections::HashMap<String, usize>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn shell_icon_key(path: &std::path::Path) -> String {
    let extension = path.extension().and_then(|extension| extension.to_str());
    match extension {
        Some(extension) if !["exe", "dll", "ico", "lnk", "cpl"].iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind)) => format!(".{}", extension.to_ascii_lowercase()),
        _ => path.to_string_lossy().to_ascii_lowercase(),
    }
}

#[test]
fn executables_do_not_share_cached_icons() {
    use std::path::Path;
    assert_ne!(shell_icon_key(Path::new(r"C:\Apps\Chrome.exe")),
        shell_icon_key(Path::new(r"C:\Apps\ChatGPT.exe")));
    assert_eq!(shell_icon_key(Path::new(r"C:\Files\Note.PDF")), ".pdf");
}

pub unsafe fn draw_shell_icon(dc: HDC, path: &std::path::Path, x: i32, y: i32, size: i32) -> bool {
    const SHGFI_ICON: u32 = 0x100;
    const SHGFI_LARGEICON: u32 = 0x0;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x10;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const DI_NORMAL: u32 = 0x3;

    let key = shell_icon_key(path);

    let cached = SHELL_ICONS.with_borrow(|m| m.get(&key).copied());
    let raw = if let Some(h) = cached {
        h
    } else {
        let mut sfi: ShFileInfoW = std::mem::zeroed();
        let path_w = wide(&path.to_string_lossy());
        let ok = if path.exists() {
            SHGetFileInfoW(
                path_w.as_ptr(),
                0,
                &mut sfi,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            ) != 0
                && !sfi.h_icon.is_null()
        } else {
            false
        };
        if !ok && key.starts_with('.') {
            let ext_w = wide(&key);
            SHGetFileInfoW(
                ext_w.as_ptr(),
                FILE_ATTRIBUTE_NORMAL,
                &mut sfi,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            );
        }
        let h = sfi.h_icon as usize;
        SHELL_ICONS.with_borrow_mut(|m| {
            m.insert(key, h);
        });
        h
    };
    if raw == 0 {
        return false;
    }
    DrawIconEx(dc, x, y, raw as HICON, size, size, 0, null_mut(), DI_NORMAL) != 0
}

// ---------------- Live Network Speed Sparkline ----------------

thread_local! {
    static NET_LAST: std::cell::Cell<Option<(u64, u64, std::time::Instant)>> = const { std::cell::Cell::new(None) };
    static NET_HIST: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    static NET_RATE: std::cell::Cell<(f64, f64)> = const { std::cell::Cell::new((0.0, 0.0)) };
}

pub fn format_rate(kbps: f64) -> String {
    if kbps >= 1024.0 {
        format!("{:.1} MB/s", kbps / 1024.0)
    } else {
        format!("{:.0} KB/s", kbps.max(0.0))
    }
}

pub unsafe fn sample_net() -> (f64, f64, Vec<f32>) {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2};
    let mut table = null_mut();
    let (mut rx, mut tx) = (0u64, 0u64);
    if GetIfTable2(&mut table) == 0 && !table.is_null() {
        for row in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
            if row.Type != 24 {
                rx = rx.saturating_add(row.InOctets);
                tx = tx.saturating_add(row.OutOctets);
            }
        }
        FreeMibTable(table.cast());
    }
    let now = std::time::Instant::now();
    if let Some((prx, ptx, t0)) = NET_LAST.get() {
        let dt = t0.elapsed().as_secs_f64();
        if dt >= 0.4 {
            let down = rx.saturating_sub(prx) as f64 / dt / 1024.0;
            let up = tx.saturating_sub(ptx) as f64 / dt / 1024.0;
            NET_LAST.set(Some((rx, tx, now)));
            NET_RATE.set((down, up));
            NET_HIST.with_borrow_mut(|h| {
                h.push((down + up) as f32);
                if h.len() > 24 {
                    let drop = h.len() - 24;
                    h.drain(0..drop);
                }
            });
        }
    } else {
        NET_LAST.set(Some((rx, tx, now)));
    }
    let (d, u) = NET_RATE.get();
    (d, u, NET_HIST.with_borrow(Clone::clone))
}

pub fn net_snapshot() -> (f64, f64, Vec<f32>) {
    let (d, u) = NET_RATE.get();
    (d, u, NET_HIST.with_borrow(Clone::clone))
}

#[test]
fn bluetooth_priority_and_stats_roundtrip() {
    let dev = |name: &str, paired: bool, connected: bool| NearbyBluetooth {
        name: name.into(),
        id: windows::core::HSTRING::from(name),
        paired,
        connected,
        container: None,
    };
    let mut stats = std::collections::HashMap::new();
    stats.insert("rare".into(), (1, 900));
    stats.insert("recent".into(), (5, 800));
    stats.insert("older".into(), (5, 400));
    stats.insert("most".into(), (12, 100));
    let parsed = parse_bt_stats(&format_bt_stats(&stats));
    assert_eq!(parsed, stats);

    let mut list = vec![
        dev("Unpaired", false, false),
        dev("Rare", true, false),
        dev("Older", true, false),
        dev("Recent", true, false),
        dev("Most", true, false),
        dev("Live", true, true),
    ];
    sort_nearby_bluetooth(&mut list, &parsed);
    let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["Live", "Most", "Recent", "Older", "Rare", "Unpaired"]);
}
