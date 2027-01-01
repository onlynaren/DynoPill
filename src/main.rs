#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn)]
mod dashboard;
mod desktop;
mod docs;
mod history;
mod incoming;
mod layered;
mod notch;
mod settings;
mod sysctrl;
mod status_pill;
mod tools;
use history::*;
use tools::*;
const DRIVE_FIXED: u32 = 3;
use std::{
    cell::{Cell, RefCell},
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Globalization::*,
        Graphics::Gdi::*,
        Storage::FileSystem::*,
        System::{Com::*, LibraryLoader::*, Ole::*, SystemInformation::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{GUID, w},
};

// Only the STA window thread owns these. Never borrow across the nested shell drag loop.
thread_local! {
static CLOCK:Cell<HWND>=const{Cell::new(null_mut())};
static PANEL:Cell<HWND>=const{Cell::new(null_mut())};
static DRAG:Cell<bool>=const{Cell::new(false)};
static STATUS:Cell<&'static str>=const{Cell::new("Wheel to browse   ·   Click the header for tools")};
static HOVER:Cell<Option<std::time::Instant>>=const{Cell::new(None)};
static PEEK:Cell<bool>=const{Cell::new(false)};
static PASS_THROUGH:Cell<bool>=const{Cell::new(false)};
static SPACE_DOWN:Cell<bool>=const{Cell::new(false)};
static HIDDEN_FOR_FS:Cell<bool>=const{Cell::new(false)};
static FS_CHECK_TICK:Cell<u32>=const{Cell::new(0)};
pub static CHARGING:Cell<bool>=const{Cell::new(false)};
static STATUS_PILL: Cell<Option<status_pill::Status>> = const { Cell::new(None) };
static NOTCH_ALERT:RefCell<Option<(String, std::time::Instant, f32)>>=const{RefCell::new(None)};
static PREV_BT:RefCell<Option<Vec<String>>>=const{RefCell::new(None)};
// Smooth Dynamic Island pill morph state: (expanding, start, from_w, from_h, to_w, to_h)
static MORPH:Cell<Option<(bool, std::time::Instant, i32, i32, i32, i32)>>=const{Cell::new(None)};
static MORPH_PROGRESS:Cell<(bool, f32)>=const{Cell::new((true, 1.0))};
}

const POP_IN_MS: f32 = 290.0;
const POP_OUT_MS: f32 = 220.0;

pub fn morph_active() -> bool {
    MORPH.get().is_some()
}

pub fn morph_progress() -> Option<(bool, f32)> {
    MORPH.get().map(|_| MORPH_PROGRESS.get())
}

pub fn morph_is_tab_switch() -> bool {
    matches!(MORPH.get(), Some((true, _, fw, _, tw, _)) if fw == tw)
}

fn ripple_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let raw = 1.0 - (-5.0 * t).exp() * (6.8 * t).cos();
    let norm = 1.0 - (-5.0_f32).exp() * 6.8_f32.cos();
    raw / norm
}

/// Returns (alert_text, size_factor_0_to_1_plus, text_alpha_0_to_1, ripple_ring_0_to_1)
fn notch_alert_state() -> Option<(String, f32, f32, f32)> {
    NOTCH_ALERT.with_borrow(|o| {
        let (msg, start, hold_ms) = o.as_ref()?;
        let elapsed = start.elapsed().as_secs_f32() * 1000.0;
        let total = POP_IN_MS + hold_ms + POP_OUT_MS;
        if elapsed >= total {
            return None;
        }
        if elapsed < POP_IN_MS {
            let t = elapsed / POP_IN_MS;
            let s = ripple_ease(t);
            let alpha = ((t - 0.22) / 0.65).clamp(0.0, 1.0);
            let alpha = alpha * alpha * (3.0 - 2.0 * alpha);
            Some((msg.clone(), s, alpha, t))
        } else if elapsed < POP_IN_MS + hold_ms {
            Some((msg.clone(), 1.0, 1.0, 1.0))
        } else {
            let t = ((elapsed - POP_IN_MS - hold_ms) / POP_OUT_MS).clamp(0.0, 1.0);
            let ease_out = (1.0 - t).powi(3);
            let alpha = (1.0 - t / 0.55).clamp(0.0, 1.0);
            let alpha = alpha * alpha * (3.0 - 2.0 * alpha);
            Some((msg.clone(), ease_out, alpha, 1.0))
        }
    })
}

fn document_alert(lower: &str) -> bool {
    lower.starts_with("pdf ready") || lower.starts_with("word ready") || lower.starts_with("saved ·")
}

pub unsafe fn notch_notify(msg: &str, ms: u64) {
    show_notch_alert(msg, ms, None);
}

unsafe fn show_notch_alert(msg: &str, ms: u64, status: Option<status_pill::Status>) {
    let clock = CLOCK.get();
    if clock.is_null() || PRIVATE.get() {
        return;
    }
    let previous = STATUS_PILL.replace(status);
    let now = std::time::Instant::now();
    status_pill::Status::update_meter(
        previous.filter(|_| notch_alert_state().is_some()),
        status,
    );
    NOTCH_ALERT.with_borrow_mut(|alert| {
        if let (Some(previous), Some(status), Some((_, start, hold))) =
            (previous, status, alert.as_mut())
            && previous.same_meter(status)
        {
            let elapsed = now.duration_since(*start).as_secs_f32() * 1000.0;
            if elapsed < POP_IN_MS + *hold {
                // Update the level in place while the pill is opening or visible.
                let opening = std::time::Duration::from_secs_f32(POP_IN_MS / 1000.0);
                if elapsed >= POP_IN_MS {
                    *start = now - opening;
                }
                *hold = ms as f32;
                return;
            }
        }
        *alert = Some((msg.to_string(), now, ms as f32));
    });
    if IsWindowVisible(PANEL.get()) == 0 {
        layout(clock, true);
        InvalidateRect(clock, null(), 0);
        SetTimer(clock, 8, 12, None);
    }
}

unsafe fn notch_alert_tick() {
    let clock = CLOCK.get();
    if notch_alert_state().is_none() {
        NOTCH_ALERT.set(None);
        STATUS_PILL.set(None);
        KillTimer(clock, 8);
    }
    if IsWindowVisible(PANEL.get()) == 0 {
        layout(clock, true);
        InvalidateRect(clock, null(), 0);
    }
}

unsafe fn set_panel_size(w_log: i32, h_log: i32, _capsule: bool) {
    let (monitor, base) = desktop::display();
    let dpi = base * desktop::SCALE.get() / 100;
    let dpi=if dashboard::active(){dashboard::panel_dpi(dpi,monitor.right-monitor.left)}else{dpi};
    let scale = |n: i32| n * dpi / 96;
    let (a, b) = (scale(w_log).max(1), scale(h_log).max(1));
    SetWindowPos(
        PANEL.get(),
        null_mut(),
        monitor.left + (monitor.right - monitor.left - a) * POS.get() / 2,
        monitor.top + settings::gap()*base*desktop::SCALE.get()/9600,
        a,
        b,
        SWP_NOACTIVATE | SWP_NOZORDER,
    );
    repaint_window_size(PANEL.get());
}

pub unsafe fn morph_open() {
    let panel = PANEL.get();
    let (from_w, from_h) = if IsWindowVisible(panel) != 0 {
        let mut r = RECT::default();
        GetWindowRect(panel, &mut r);
        let (monitor, base) = desktop::display();
        let dpi = dashboard::panel_dpi(base * desktop::SCALE.get() / 100, monitor.right - monitor.left);
        let logical = |pixels| (pixels * 96 + dpi / 2) / dpi;
        let width = logical(r.right - r.left);
        let width = if (width - dashboard::PANEL_W).abs() < 4 { dashboard::PANEL_W } else { width };
        (width, logical(r.bottom - r.top))
    } else {
        notch_morph_size()
    };
    if !settings::yes("motion") || (from_w - dashboard::PANEL_W).abs() < 4 && (from_h - dashboard::panel_height()).abs() < 4 {
        MORPH.set(None);
        MORPH_PROGRESS.set((true, 1.0));
        KillTimer(CLOCK.get(), 7);
        dashboard::release_morph_snapshot();
        layout(panel, false);
        ShowWindow(CLOCK.get(), SW_HIDE);
        ShowWindow(panel, SW_SHOWNOACTIVATE);
        InvalidateRect(panel, null(), 0);
        return;
    }
    if from_w == dashboard::PANEL_W {
        dashboard::release_morph_snapshot();
    } else {
        dashboard::prepare_morph_snapshot(panel);
    }
    let _ = sysctrl::apply_dwm_pill(panel, false);
    let already_visible = IsWindowVisible(panel) != 0;
    MORPH.set(Some((true, std::time::Instant::now(), from_w, from_h, dashboard::PANEL_W, dashboard::panel_height())));
    MORPH_PROGRESS.set((true, 0.0));
    set_panel_size(from_w, from_h, false);
    ShowWindow(CLOCK.get(), SW_HIDE);
    if !already_visible {
        ShowWindow(panel, SW_SHOWNOACTIVATE);
        SetWindowPos(panel, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    SetTimer(CLOCK.get(), 7, 12, None);
    InvalidateRect(panel, null(), 0);
}

pub unsafe fn morph_close() {
    let panel = PANEL.get();
    if !settings::yes("motion") || IsWindowVisible(panel) == 0 {
        show(false);
        return;
    }
    dashboard::prepare_morph_snapshot(panel);
    let _ = sysctrl::apply_dwm_pill(panel, true);
    let mut r = RECT::default();
    GetWindowRect(panel, &mut r);
    let dpi = desktop::dpi(panel);
    let from_w = ((r.right - r.left) * 96 + dpi / 2) / dpi;
    let from_h = ((r.bottom - r.top) * 96 + dpi / 2) / dpi;
    let (to_w, to_h) = notch_morph_size();
    MORPH.set(Some((false, std::time::Instant::now(), from_w, from_h, to_w, to_h)));
    MORPH_PROGRESS.set((false, 0.0));
    SetTimer(CLOCK.get(), 7, 12, None);
}

unsafe fn morph_tick() {
    let Some((expanding, start, fw, fh, tw, th)) = MORPH.get() else {
        KillTimer(CLOCK.get(), 7);
        return;
    };
    let dur = if expanding && fw == tw {
        dashboard::tab_duration()
    } else {
        (if expanding { 32.0 } else { 21.0 }) / settings::number("speed", 100, 50, 200) as f32
    };
    let t = (start.elapsed().as_secs_f32() / dur).clamp(0.0, 1.0);
    MORPH_PROGRESS.set((expanding, t));
    if t >= 1.0 {
        MORPH.set(None);
        MORPH_PROGRESS.set((expanding, 1.0));
        KillTimer(CLOCK.get(), 7);
        dashboard::release_morph_snapshot();
        if expanding {
            layout(PANEL.get(), false);
            InvalidateRect(PANEL.get(), null(), 0);
        } else {
            show(false);
        }
    } else {
        let ease_w = if expanding {
            if fw == tw {
                1.0
            } else {
                let raw = 1.0 - (-6.2 * t).exp() * (3.8 * t).cos();
                let norm = 1.0 - (-6.2_f32).exp() * 3.8_f32.cos();
                raw / norm
            }
        } else {
            1.0 - (1.0 - t).powi(4)
        };
        let ease_h = if expanding {
            if fw == tw {
                dashboard::tab_ease(t)
            } else {
                1.0 - (1.0 - t).powi(4)
            }
        } else {
            1.0 - (1.0 - t).powi(4)
        };
        let cw = (fw as f32 + (tw - fw) as f32 * ease_w).round() as i32;
        let ch = (fh as f32 + (th - fh) as f32 * ease_h).round() as i32;
        set_panel_size(cw, ch, false);
        InvalidateRect(PANEL.get(), null(), 0);
    }
}

unsafe fn toggle_pass_through() {
    let next = !PASS_THROUGH.get();
    PASS_THROUGH.set(next);
    HOVER.set(None);
    let clock = CLOCK.get();
    let style = GetWindowLongW(clock, GWL_EXSTYLE);
    let next_style = if next {
        style | WS_EX_TRANSPARENT as i32
    } else {
        style & !(WS_EX_TRANSPARENT as i32)
    };
    SetWindowLongW(clock, GWL_EXSTYLE, next_style);
    if next {
        show(false);
    } else {
        if !PRIVATE.get() && !HIDDEN_FOR_FS.get() {
            ShowWindow(clock, SW_SHOWNOACTIVATE);
            SetWindowPos(clock, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    InvalidateRect(clock, null(), 0);
}
const TRAY: u32 = WM_APP + 1;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn local(p: &[u16]) -> bool {
    matches!(p,[d,58,92,..] if *d<=127 && (*d as u8).is_ascii_alphabetic())
}
fn notch_width() -> i32 {
    let width = if settings::seconds() {
        166
    } else if CHARGING.get() && !PRIVATE.get() {
        152
    } else {
        132
    };
    width * settings::number("notch_width", 100, 80, 150) / 100
}

unsafe fn notch_morph_size() -> (i32, i32) {
    let (monitor, base) = desktop::display();
    let base = base * desktop::SCALE.get() / 100;
    let panel = dashboard::panel_dpi(base, monitor.right - monitor.left);
    ((notch_width() * base + panel / 2) / panel, (28 * base + panel / 2) / panel)
}

unsafe fn layout(h: HWND, clock: bool) {
    let (monitor, base) = desktop::display();
    let dpi = base * desktop::SCALE.get() / 100;
    let dpi=if !clock && incoming::active(){incoming::panel_dpi(dpi,monitor.right-monitor.left)}else if !clock && dashboard::active(){dashboard::panel_dpi(dpi,monitor.right-monitor.left)}else{dpi};
    let scale = |n: i32| n * dpi / 96;
    let (width, height, y) = if clock {
        let base_w = notch_width();
        if let Some((alert, size_f, _, _)) = notch_alert_state() {
            let (target_w, target_h) = if document_alert(&alert.to_lowercase()) {
                (440.0, 52.0)
            } else if STATUS_PILL.get().is_some() {
                (284.0, 42.0)
            } else {
                (284.0, 36.0)
            };
            let w = (base_w as f32 + (target_w - base_w as f32) * size_f).round() as i32;
            let h = (28.0 + (target_h - 28.0) * size_f).round() as i32;
            (w.max(base_w), h.max(28), 8)
        } else {
            (base_w, 28, 8)
        }
    } else if incoming::active() {
        let (iw, ih) = incoming::panel_size();
        (iw, ih, 8)
    } else if PEEK.get() {
        (392, 58, 8)
    } else if dashboard::active() {
        (dashboard::PANEL_W, dashboard::panel_height(), 8)
    } else if docs::active() {
        (560, 248, 8)
    } else {
        (380, 196, 8)
    };
    let (a, b) = (scale(width), scale(height));
    let x = monitor.left + (monitor.right - monitor.left - a) * POS.get() / 2;
    let top = monitor.top + (y - 8 + settings::gap()) * base * desktop::SCALE.get() / 9600;
    if clock {
        let mut bounds = RECT::default();
        if GetWindowRect(h, &mut bounds) != 0 && bounds.left == x && bounds.top == top
            && bounds.right - bounds.left == a && bounds.bottom - bounds.top == b
        {
            return;
        }
    }
    SetWindowPos(
        h,
        HWND_TOPMOST,
        x,
        top,
        a,
        b,
        SWP_NOACTIVATE,
    );
    repaint_window_size(h);
}
unsafe fn repaint_window_size(h: HWND) {
    if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_LAYERED != 0 {
        let mut rect = RECT::default();
        if GetClientRect(h, &mut rect) != 0 {
            layered::present(h, rect);
        }
    } else {
        InvalidateRect(h, null(), 0);
    }
}
unsafe fn show(on: bool) {
    MORPH.set(None);
    KillTimer(CLOCK.get(), 7);
    dashboard::release_morph_snapshot();
    incoming::reset();
    let on = on && !PRIVATE.get();
    let reset = PEEK.replace(false) || docs::OPEN.replace(false) || dashboard::OPEN.replace(false);
    if reset {
        dashboard::close();
        docs::close();
        layout(PANEL.get(), false);
        InvalidateRect(PANEL.get(), null(), 1);
    }
    ShowWindow(PANEL.get(), if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
    if !PRIVATE.get() {
        if !on {
            layout(CLOCK.get(), true);
        }
        ShowWindow(CLOCK.get(), if on { SW_HIDE } else { SW_SHOWNOACTIVATE });
        if !on {
            SetWindowPos(CLOCK.get(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            repaint_window_size(CLOCK.get());
        }
    }
    if on && SYSTEM.get() {
        SetTimer(CLOCK.get(), 3, 1000, None);
    }
    if !on {
        docs::close();
        desktop::clear();
        HOVER.set(None);
    }
}
unsafe fn toggle() {
    if IsWindowVisible(PANEL.get()) == 0 {
        dashboard::open_home();
    } else {
        show(false);
    }
}
unsafe fn tick() {
    if PRIVATE.get() {
        return;
    }
    // Check fullscreen video/game state every ~500ms (10 ticks × 50ms) and keep notch on top otherwise
    let n = FS_CHECK_TICK.get().wrapping_add(1);
    FS_CHECK_TICK.set(n);
    // Poll battery every ~5s for 40% / 100% notifications
    if n % 100 == 0 {
        battery();
    }
    // Poll live network speed every ~1s while System tab is visible
    if n % 20 == 0 && dashboard::active() && dashboard::is_system_tab() {
        let _ = sysctrl::sample_net();
        InvalidateRect(PANEL.get(), null(), 0);
    }
    dashboard::memory_tick(n);
    // Poll Bluetooth devices every ~6s for connect/disconnect notch alerts
    if n % 120 == 0 && !DRAG.get() {
        sysctrl::refresh_bt(PANEL.get(), true);
    }
    if n % 10 == 0 && !DRAG.get() {
        let fs = desktop::AWARE.get() && sysctrl::is_fullscreen_app();
        if fs && !HIDDEN_FOR_FS.get() {
            HIDDEN_FOR_FS.set(true);
            show(false);
            ShowWindow(CLOCK.get(), SW_HIDE);
            return;
        } else if !fs && HIDDEN_FOR_FS.get() {
            HIDDEN_FOR_FS.set(false);
            ShowWindow(CLOCK.get(), SW_SHOWNOACTIVATE);
            SetWindowPos(CLOCK.get(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else if !fs && n % 80 == 0 {
            let target = if IsWindowVisible(PANEL.get()) != 0 { PANEL.get() } else { CLOCK.get() };
            SetWindowPos(target, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    if HIDDEN_FOR_FS.get() || PASS_THROUGH.get() {
        return;
    }
    status_pill::poll(n);
    if n % 100 == 0 && !DRAG.get() && (settings::yes("media_pill") || dashboard::showing_home()) {
        desktop::media(60);
    }
    if n % 20 == 0 && desktop::playback().2 && (settings::yes("media_pill") || dashboard::showing_home()) {
        refresh();
    }
    if dashboard::active() && dashboard::clear_expired_toast() {
        InvalidateRect(PANEL.get(), null(), 0);
    }
    if dashboard::active() && dashboard::is_clipboard_tab() {
        let down = GetAsyncKeyState(VK_SPACE as i32) < 0
            && GetAsyncKeyState(VK_CONTROL as i32) >= 0
            && GetAsyncKeyState(VK_MENU as i32) >= 0;
        let prev = SPACE_DOWN.replace(down);
        if down && !prev {
            dashboard::toggle_image_preview();
        }
    } else {
        SPACE_DOWN.set(false);
    }
    if settings::yes("drops") && incoming::update() {
        return;
    }
    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    let mut r = RECT::default();
    GetWindowRect(CLOCK.get(), &mut r);
    let over = PtInRect(&r, pt) != 0;
    if IsWindowVisible(PANEL.get()) != 0 {
        if PEEK.get() && !DRAG.get() {
            GetWindowRect(PANEL.get(), &mut r);
            notch::highlight(pt.x - r.left, r.right - r.left);
            if PtInRect(&r, pt) == 0 {
                show(false);
            }
        } else if dashboard::active() && !dashboard::pinned() && !dashboard::editing_custom_timer() && !DRAG.get() {
            if let Some((false, _, _, _, _, _)) = MORPH.get() {
                // Reverse smoothly back open if user hovers back onto the shrinking pill!
                GetWindowRect(PANEL.get(), &mut r);
                if PtInRect(&r, pt) != 0 {
                    HOVER.set(None);
                    morph_open();
                }
                return;
            }
            if MORPH.get().is_some() {
                return;
            }
            GetWindowRect(PANEL.get(), &mut r);
            if PtInRect(&r, pt) == 0 && !over {
                let t = HOVER.get().unwrap_or_else(std::time::Instant::now);
                HOVER.set(Some(t));
                if t.elapsed().as_millis() >= settings::number("leave",250,100,2000) as u128 {
                    HOVER.set(None);
                    morph_close();
                }
            } else {
                HOVER.set(None);
            }
        }
    } else if over && ENABLE_HOVER.get() {
        let t = HOVER.get().unwrap_or_else(std::time::Instant::now);
        HOVER.set(Some(t));
        if t.elapsed().as_millis() >= DELAY.get() {
            HOVER.set(None);
            dashboard::open_home();
        }
    } else {
        HOVER.set(None);
    }
}
unsafe fn paint(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(h, &mut ps);
    let mut rect = RECT::default();
    GetClientRect(h, &mut rect);
    if rect.right > 0 && rect.bottom > 0 {
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_LAYERED != 0 {
            layered::present(h, rect);
        } else {
            paint_contents(h, dc, rect);
        }
    }
    EndPaint(h, &ps);
}

unsafe fn paint_contents(h: HWND, dc: HDC, rect: RECT) {
    let brush = CreateSolidBrush(settings::bgr(settings::bg()));
    FillRect(dc, &rect, brush);
    DeleteObject(brush);
    SetBkMode(dc, TRANSPARENT as i32);
    let line = |s: &str, top: i32, bottom: i32, size: i32, color: u32| {
        let dpi = desktop::dpi(h);
        let font = sysctrl::notch_text_font(dpi, size, if size > 13 { 600 } else { 400 });
        let old = SelectObject(dc, font);
        SetTextColor(dc, color);
        let mut area = RECT {
            left: 10,
            right: rect.right - 10,
            top: top * dpi / 96,
            bottom: bottom * dpi / 96,
        };
        let mut buf = wide(s);
        DrawTextW(
            dc,
            buf.as_mut_ptr(),
            -1,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        DeleteObject(font);
    };
    if h == CLOCK.get() {
        if let Some((alert, _, alpha, ring_t)) = notch_alert_state() {
            // Subtle fading monochrome water-ripple halo expanding inside the pill rim
            if STATUS_PILL.get().is_none() && ring_t > 0.0 && ring_t < 1.0 {
                let fade = (1.0 - ring_t).max(0.0);
                let g = (18.0 + 78.0 * fade * fade).round() as u32;
                let pen_col = g | (g << 8) | (g << 16);
                let rpen = CreatePen(PS_SOLID as i32, 1, pen_col);
                let op = SelectObject(dc, rpen);
                let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
                let inset = (6.0 * (1.0 - ring_t)).round() as i32;
                RoundRect(
                    dc,
                    inset,
                    inset,
                    rect.right - inset,
                    rect.bottom - inset,
                    rect.bottom,
                    rect.bottom,
                );
                SelectObject(dc, op);
                SelectObject(dc, ob);
                DeleteObject(rpen);
            }
            let lum = (242.0 * alpha).round().clamp(0.0, 255.0) as u32;
            let text_col = lum | (lum << 8) | (lum << 16);
            if alpha > 0.05 {
                let dpi = desktop::dpi(h).max(96);
                let s = |v: i32| v * dpi / 96;
                let lower = alert.to_ascii_lowercase();
                let (glyph, gcol, show_bt_ring): (&str, u32, bool) = if lower.contains("charger connected") {
                    ("\u{E945}", 0x4BE05A, false)
                } else if lower.contains("charger removed") {
                    ("\u{E945}", 0x9E9898, false)
                } else if lower.contains("100%") {
                    ("\u{E83F}", 0xFFFFFF, false)
                } else if lower.contains("low battery") {
                    ("\u{E851}", 0x5555FF, false)
                } else if lower.contains("bt connected") {
                    ("\u{E702}", 0xFFB577, true)
                } else if lower.contains("bt disconnected") {
                    ("\u{E702}", 0x9E9898, false)
                } else {
                    ("", text_col, false)
                };
                let scale_col = |c: u32| -> u32 {
                    let r = (((c & 0xFF) as f32) * alpha).round() as u32;
                    let g = ((((c >> 8) & 0xFF) as f32) * alpha).round() as u32;
                    let b = ((((c >> 16) & 0xFF) as f32) * alpha).round() as u32;
                    r | (g << 8) | (b << 16)
                };
                let is_full_bat = lower.contains("100%");
                let is_low_bat = lower.contains("low battery");
                let is_muted_alert = lower.contains("charger removed") || lower.contains("bt disconnected");
                let alert_text_col = if lower.contains("charger removed") {
                    scale_col(0xC8C8C8)
                } else if is_muted_alert {
                    scale_col(0xAAAAAA)
                } else {
                    text_col
                };
                if let Some(status) = STATUS_PILL.get() {
                    status.draw(dc, rect, dpi, alpha);
                } else if document_alert(&lower) {
                    let cy = rect.bottom / 2;
                    let cx = s(22);
                    let page_color = if lower.starts_with("word ready") {
                        0x8EBEFF
                    } else if lower.starts_with("pdf ready") {
                        0xFFA099
                    } else {
                        0xD8C0FF
                    };
                    if let Some(canvas) = sysctrl::AaCanvas::new(dc) {
                        let tint = |rgb| (((alpha * 255.0).round() as u32) << 24) | rgb;
                        let unit = dpi as f32 / 96.0;
                        canvas.fill_circle(cx as f32, cy as f32, 11.5 * unit, ((alpha * 32.0) as u32) << 24 | 0x64E09D);
                        canvas.fill_circle(cx as f32, cy as f32, 7.5 * unit, tint(0x64E09D));
                        let point = |x, y| (cx as f32 + x * unit, cy as f32 + y * unit);
                        canvas.stroke_line(point(-3.4, 0.0), point(-1.1, 2.3), 1.5 * unit, tint(0x10271B));
                        canvas.stroke_line(point(-1.1, 2.3), point(3.8, -2.7), 1.5 * unit, tint(0x10271B));

                        let badge_width = s(37);
                        canvas.fill_round_rect(
                            (rect.right - s(12) - badge_width) as f32,
                            (cy - s(9)) as f32,
                            badge_width as f32,
                            s(18) as f32,
                            s(9) as f32,
                            ((alpha * 44.0) as u32) << 24 | page_color,
                        );
                    }
                    let (title, filename) = alert.split_once(" · ").unwrap_or((&alert, ""));

                    let draw_label = |label: &str, size, weight, color, mut bounds, flags| {
                        let font = sysctrl::menu_text_font(dpi, size, weight, &wide(sysctrl::ui_font_name()));
                        let old = SelectObject(dc, font);
                        SetTextColor(dc, scale_col(color));
                        DrawTextW(dc, wide(label).as_mut_ptr(), -1, &mut bounds, flags | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        SelectObject(dc, old);
                        DeleteObject(font);
                    };
                    let badge = if lower.starts_with("word ready") { "Word" } else if lower.starts_with("pdf ready") { "PDF" } else { "MD" };
                    let badge_text = ((page_color & 0xff) << 16) | (page_color & 0xff00) | (page_color >> 16);
                    draw_label(badge, 9, 600, badge_text, RECT {
                        left: rect.right - s(49), right: rect.right - s(12), top: cy - s(9), bottom: cy + s(9),
                    }, DT_CENTER);
                    draw_label(title, 13, 600, 0xFFFFFF, RECT {
                        left: s(44), right: rect.right - s(60), top: cy - s(16), bottom: cy,
                    }, DT_LEFT);
                    draw_label(filename, 10, 400, 0xBEB8B4, RECT {
                        left: s(44), right: rect.right - s(60), top: cy, bottom: cy + s(16),
                    }, DT_LEFT);
                } else if is_full_bat || is_low_bat {
                    // Clean vector battery pill icon (matches header battery, never wrong font glyph)
                    let cy = rect.bottom / 2;
                    let (bx, by, bw, bh) = (s(14), cy - s(6), s(20), s(12));
                    if is_full_bat && let Some(canvas) = sysctrl::AaCanvas::new(dc) {
                        canvas.fill_round_rect(
                            (bx - s(5)) as f32,
                            (by - s(4)) as f32,
                            (bw + s(12)) as f32,
                            (bh + s(8)) as f32,
                            s(9) as f32,
                            ((alpha * 48.0) as u32) << 24 | 0x64E09D,
                        );
                    }
                    let stroke = scale_col(if is_full_bat { 0x79AC8A } else { 0xCCCCCC });
                    let rpen = CreatePen(PS_SOLID as i32, 1, stroke);
                    let op = SelectObject(dc, rpen);
                    let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
                    RoundRect(dc, bx, by, bx + bw, by + bh, s(4), s(4));
                    SelectObject(dc, op);
                    SelectObject(dc, ob);
                    DeleteObject(rpen);
                    let fill_col = if is_low_bat { scale_col(0x453AFF) } else { scale_col(0x9DE064) };
                    let fill_w = if is_low_bat { s(7) } else { bw - s(4) };
                    let fbr = CreateSolidBrush(fill_col);
                    let fpen = GetStockObject(NULL_PEN);
                    let ob2 = SelectObject(dc, fbr);
                    let op2 = SelectObject(dc, fpen);
                    RoundRect(dc, bx + s(2), by + s(2), bx + s(2) + fill_w, by + bh - s(2), s(2), s(2));
                    // Terminal nub
                    RoundRect(dc, bx + bw, cy - s(3), bx + bw + s(2), cy + s(3), s(1), s(1));
                    SelectObject(dc, ob2);
                    SelectObject(dc, op2);
                    DeleteObject(fbr);
                    let font = sysctrl::notch_text_font(dpi, 13, 600);
                    let old = SelectObject(dc, font);
                    SetTextColor(dc, text_col);
                    if is_low_bat {
                        let mut left_area = RECT { left: s(42), right: rect.right - s(52), top: 0, bottom: rect.bottom };
                        let mut left_buf = wide("Low Battery");
                        DrawTextW(dc, left_buf.as_mut_ptr(), -1, &mut left_area, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        let mut right_area = RECT { left: rect.right - s(52), right: rect.right - s(14), top: 0, bottom: rect.bottom };
                        let mut right_buf = wide("40%");
                        DrawTextW(dc, right_buf.as_mut_ptr(), -1, &mut right_area, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    } else {
                        let mut area = RECT { left: s(40), right: rect.right - s(14), top: 0, bottom: rect.bottom };
                        let mut buf = wide(&alert);
                        DrawTextW(dc, buf.as_mut_ptr(), -1, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                    }
                    SelectObject(dc, old);
                    DeleteObject(font);
                } else if !glyph.is_empty() {
                    let icon_font = sysctrl::ui_font(dpi, 14, 400, &wide(sysctrl::icon_font_name()));
                    let oi = SelectObject(dc, icon_font);
                    SetTextColor(dc, scale_col(gcol));
                    let mut ir = RECT { left: s(12), right: s(34), top: 0, bottom: rect.bottom };
                    let mut iw = wide(glyph);
                    DrawTextW(dc, iw.as_mut_ptr(), -1, &mut ir, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    SelectObject(dc, oi);
                    DeleteObject(icon_font);
                    let font = sysctrl::notch_text_font(dpi, 13, 600);
                    let old = SelectObject(dc, font);
                    SetTextColor(dc, alert_text_col);
                    let right_pad = if show_bt_ring { s(32) } else { s(14) };
                    let mut area = RECT { left: s(36), right: rect.right - right_pad, top: 0, bottom: rect.bottom };
                    let mut buf = wide(&alert);
                    DrawTextW(dc, buf.as_mut_ptr(), -1, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                    SelectObject(dc, old);
                    DeleteObject(font);
                    if show_bt_ring {
                        let rr = s(7);
                        let cx = rect.right - s(18);
                        let cy = rect.bottom / 2;
                        let rpen = CreatePen(PS_SOLID as i32, s(2).max(1), scale_col(0x4BE05A));
                        let op = SelectObject(dc, rpen);
                        let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
                        Ellipse(dc, cx - rr, cy - rr, cx + rr, cy + rr);
                        SelectObject(dc, op);
                        SelectObject(dc, ob);
                        DeleteObject(rpen);
                    }
                } else {
                    line(&alert, 0, (rect.bottom * 96 / dpi).max(30), 13, text_col);
                }
            }
        } else {
            let text=summary();
            let has_summary = !text.is_empty();
            let clock_txt = if has_summary{text}else{settings::time()};
            let (pos,len,playing)=desktop::playback();
            let show_media = settings::yes("media_pill") && playing;
            if (CHARGING.get() || timer_status().is_some() || show_media) && !PRIVATE.get() {
                let timer=timer_status().is_some();
                let clock_txt=if show_media && len>0 && !timer && !has_summary{format!("{:02}:{:02}",pos/60,pos%60)}else{clock_txt};
                let dpi = desktop::dpi(h);
                let s = |v: i32| v * dpi / 96;
                // Crisp anti-aliased native Fluent/MDL2 lightning bolt glyph
                let icon_font = CreateFontW(
                    -13 * dpi / 96, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0,
                    wide(sysctrl::icon_font_name()).as_ptr(),
                );
                let oi = SelectObject(dc, icon_font);
                SetTextColor(dc, if timer{0x0a9fff}else{settings::text_color()});
                let mut ir = RECT { left: s(8), right: s(28), top: 0, bottom: rect.bottom };
                let mut iw=wide(if timer{"\u{E916}"}else if show_media{"\u{E8D6}"}else{"\u{E945}"});
                DrawTextW(dc, iw.as_mut_ptr(), -1, &mut ir, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(dc, oi);
                DeleteObject(icon_font);
                let font = sysctrl::notch_text_font(dpi, 14, 400);
                let old = SelectObject(dc, font);
                SetTextColor(dc, settings::text_color());
                let mut area = RECT { left: s(26), right: rect.right - if show_media && !timer { s(24) } else { s(10) }, top: 0, bottom: rect.bottom };
                let mut buf = wide(&clock_txt);
                DrawTextW(dc, buf.as_mut_ptr(), -1, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                SelectObject(dc, old);
                DeleteObject(font);
                if let Some(canvas) = sysctrl::AaCanvas::new(dc) {
                    let cy = rect.bottom as f32 / 2.0;
                    if timer {
                        let frac = tools::countdown_fraction().clamp(0.0, 1.0);
                        let cx = s(18) as f32;
                        let r = s(9) as f32;
                        let steps = 20usize;
                        let end = (steps as f32 * frac).round().max(1.0) as usize;
                        for seg in 0..end {
                            let a0 = -std::f32::consts::FRAC_PI_2 + seg as f32 * std::f32::consts::TAU / steps as f32;
                            let a1 = -std::f32::consts::FRAC_PI_2 + (seg + 1) as f32 * std::f32::consts::TAU / steps as f32;
                            canvas.stroke_line(
                                (cx + r * a0.cos(), cy + r * a0.sin()),
                                (cx + r * a1.cos(), cy + r * a1.sin()),
                                (1.4 * dpi as f32 / 96.0).max(1.0),
                                0xff_ff_9f_0a,
                            );
                        }
                    } else if show_media {
                        let t = GetTickCount64() as f32 / 220.0;
                        let base_x = (rect.right - s(19)) as f32;
                        for b in 0..3 {
                            let wave = (t + b as f32 * 1.15).sin() * 0.5 + 0.5;
                            let bh = (s(3) as f32 + wave * s(7) as f32).max(2.0);
                            canvas.fill_round_rect(
                                base_x + (b * s(4)) as f32,
                                cy - bh / 2.0,
                                (2.2 * dpi as f32 / 96.0).max(1.5),
                                bh,
                                1.0,
                                0xd8_f5_f5_f7,
                            );
                        }
                    }
                }
            } else {
                let dpi = desktop::dpi(h).max(96);
                let font = sysctrl::notch_text_font(dpi, 14, 400);
                let old = SelectObject(dc, font);
                SetTextColor(dc, settings::text_color());
                let mut area = RECT { left: 0, right: rect.right, top: 0, bottom: rect.bottom };
                let mut buf = wide(&clock_txt);
                DrawTextW(dc, buf.as_mut_ptr(), -1, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                SelectObject(dc, old);
                DeleteObject(font);
            }
        }
    } else if incoming::active() && !PRIVATE.get() {
        incoming::draw(h, dc, rect);
    } else if PEEK.get() && !PRIVATE.get() {
        notch::draw(h, dc, rect);
    } else if dashboard::active() {
        dashboard::draw(h, dc, rect);
    } else if docs::active() {
        docs::draw(h, dc, rect);
    }
}
unsafe fn receive(drop: HDROP) {
    let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
    let mut added = 0;
    if !DRAG.get() && !PRIVATE.get() {
        for i in (0..n.min(50)).rev() {
            let mut p = vec![0; 32768];
            let len = DragQueryFileW(drop, i, p.as_mut_ptr(), 32768) as usize;
            p.truncate(len + 1);
            if valid(&p) && HISTORY.with_borrow_mut(|x| x.add(Content::Path(p))) {
                added += 1;
            }
        }
    }
    DragFinish(drop);
    STATUS.set(if added == n {
        "Wheel to browse   ·   Right-click for tools"
    } else {
        "Some items skipped • local files only"
    });
}
unsafe fn shelf_data_object(p: &[u16]) -> Option<*mut c_void> {
    let mut id = null_mut();
    if SHParseDisplayName(p.as_ptr(), null_mut(), &mut id, 0, null_mut()) < 0 {
        return None;
    }
    let parent = ILClone(id);
    let mut obj = null_mut();
    let iid = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
    if !parent.is_null() {
        if ILRemoveLastID(parent) != 0 {
            let child = ILFindLastID(id).cast_const();
            let _ = SHCreateDataObject(parent, 1, &child, null_mut(), &iid, &mut obj);
        }
        ILFree(parent);
    }
    CoTaskMemFree(id.cast());
    (!obj.is_null()).then_some(obj)
}

unsafe fn show_in_explorer(path: &[u16]) -> bool {
    if !valid(path) {
        return false;
    }
    let mut item = null_mut();
    if SHParseDisplayName(path.as_ptr(), null_mut(), &mut item, 0, null_mut()) < 0 {
        return false;
    }
    let result = SHOpenFolderAndSelectItems(item, 0, null(), 0);
    CoTaskMemFree(item.cast());
    result >= 0
}

unsafe fn release_data_object(obj: *mut c_void) {
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    let table = *(obj as *const *const Release);
    (*table.add(2))(obj);
}

// The Shell owns the copy operation and supplies the file formats to the target.
unsafe fn drag(h: HWND, p: &[u16]) -> bool {
    let Some(obj) = shelf_data_object(p) else {
        return false;
    };
    let mut effect = 0;
    let result = SHDoDragDrop(h, obj, null_mut(), DROPEFFECT_COPY, &mut effect);
    release_data_object(obj);
    result >= 0 && effect == DROPEFFECT_COPY
}

#[test]
fn pinned_shelf_file_exposes_a_native_file_drop() {
    use std::io::Write;
    let file = std::env::temp_dir().join(format!(
        "dynopill-shelf-{}-{}.png",
        std::process::id(),
        unsafe { GetTickCount64() },
    ));
    std::fs::File::create_new(&file).unwrap().write_all(b"test file").unwrap();
    unsafe {
        assert!(OleInitialize(null()) >= 0);
        let mut history = History::default();
        assert!(history.add(Content::Path(wide(&file.to_string_lossy()))));
        history.list[0].pin = true;
        let Content::Path(path) = &*history.list[0].value else { unreachable!() };
        let obj = shelf_data_object(path).expect("pinned file data object");
        type GetData = unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> i32;
        let table = *(obj as *const *const *const c_void);
        let get_data: GetData = std::mem::transmute(*table.add(3));
        let format = FORMATETC {
            cfFormat: CF_HDROP,
            ptd: null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut medium = STGMEDIUM::default();
        assert!(get_data(obj, &format, &mut medium) >= 0);
        assert_eq!(medium.tymed, TYMED_HGLOBAL as u32);
        let drop = medium.u.hGlobal.cast();
        assert_eq!(DragQueryFileW(drop, u32::MAX, null_mut(), 0), 1);
        let mut received = vec![0; path.len()];
        let len = DragQueryFileW(drop, 0, received.as_mut_ptr(), received.len() as u32);
        assert_eq!(len as usize + 1, path.len());
        assert!(String::from_utf16_lossy(&received).eq_ignore_ascii_case(&String::from_utf16_lossy(&path)));
        ReleaseStgMedium(&mut medium);
        release_data_object(obj);
        OleUninitialize();
    }
    std::fs::remove_file(file).unwrap();
}
unsafe fn app_icon(want: u8) -> HICON {
    let icon = LoadImageW(
        GetModuleHandleW(null()),
        1 as *const u16,
        IMAGE_ICON,
        i32::from(want),
        i32::from(want),
        LR_SHARED,
    ) as HICON;
    if !icon.is_null() {
        return icon;
    }
    LoadIconW(null_mut(), IDI_APPLICATION)
}

unsafe fn tray(h: HWND, op: u32) -> bool {
    let icon = app_icon(32);
    let _ = SendMessageW(h, WM_SETICON, 0, icon as LPARAM);
    let _ = SendMessageW(h, WM_SETICON, 1, app_icon(48) as LPARAM);
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as _,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip = wide("DynoPill  ·  Ctrl+Alt+I");
    data.szTip[..tip.len()].copy_from_slice(&tip);
    Shell_NotifyIconW(op, &data) != 0
}
unsafe fn minute(h: HWND) {
    battery();
    let mut t = SYSTEMTIME::default();
    GetLocalTime(&mut t);
    SetTimer(
        h,
        1,
        if settings::seconds(){1000-t.wMilliseconds as u32}else{60000 - t.wSecond as u32 * 1000 - t.wMilliseconds as u32},
        None,
    );
    refresh();
}
unsafe extern "system" fn proc(h: HWND, msg: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    match msg {
        settings::APPLY if h==CLOCK.get()=>settings::apply(h),
        WM_HOTKEY if a==5=>settings::launch(),
        WM_POWERBROADCAST if a as u32 == PBT_POWERSETTINGCHANGE && h == CLOCK.get() => {
            status_pill::power_setting(b);
            return 1;
        }
        WM_POWERBROADCAST => {
            battery();
            if IsWindowVisible(PANEL.get()) == 0 {
                layout(CLOCK.get(), true);
            }
            refresh();
            return 1;
        }
        WM_ERASEBKGND if h == PANEL.get() || h == CLOCK.get() => return 1,
        WM_PAINT => paint(h),
        docs::WM_DOCS_DONE => docs::on_done(),
        sysctrl::WM_SYS_REFRESH => {
            let cur = sysctrl::bt_devices();
            let change = PREV_BT.with_borrow_mut(|prev| {
                let msg = match prev.as_ref() {
                    Some(old) if old != &cur => {
                        if let Some(added) = cur.iter().find(|d| !old.contains(d)) {
                            Some(format!("BT connected · {added}"))
                        } else if cur.len() < old.len() {
                            Some("BT disconnected".to_string())
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                *prev = Some(cur);
                msg
            });
            if let Some(msg) = change {
                notch_notify(&msg, 2000);
            }
            if dashboard::active() {
                InvalidateRect(PANEL.get(), null(), 0);
            }
        }
        WM_LBUTTONUP if h == PANEL.get() => dashboard::mouse_up(),
        WM_MOUSEMOVE if h == PANEL.get() && dashboard::active() => {
            dashboard::hover((b & 65535) as i32, (b >> 16) as i32);
        }
        WM_MOUSEMOVE if h == PANEL.get() && docs::active() => {
            docs::hover((b & 65535) as i32, (b >> 16) as i32);
        }
        WM_TIMER if a == 9 => dashboard::tab_slide_tick(),
        WM_TIMER if a == 8 => notch_alert_tick(),
        WM_TIMER if a == 7 => morph_tick(),
        WM_TIMER if a == 6 => desktop::poll(),
        WM_TIMER if a == 2 => tick(),
        WM_TIMER if a == 3 => pulse(),
        WM_TIMER if a == 4 => {
            update_capture_pause();
            expire();
        }
        WM_CLIPBOARDUPDATE => clipboard(),
        WM_WTSSESSION_CHANGE if a == 7 => {
            LOCKED.set(true);
            if settings::yes("privacy_on_lock") {
                status_pill::reset();
                EndMenu();
                privacy(true);
            }
        }
        WM_WTSSESSION_CHANGE if a == 8 => LOCKED.set(false),
        WM_HOTKEY if a == 2 => {
            EndMenu();
            status_pill::reset();
            privacy(!PRIVATE.get());
        }
        WM_HOTKEY if a == 3 => studio(),
        WM_HOTKEY if a == 4 => toggle_pass_through(),
        WM_MOUSEWHEEL if h == PANEL.get() => {
            if dashboard::active() {
                dashboard::wheel((a >> 16) as i16);
            }
        }
        WM_TIMER | WM_TIMECHANGE if h == CLOCK.get() => minute(h),
        WM_DISPLAYCHANGE if h == CLOCK.get() => {
            // Ignore brightness WMI display notifications while dashboard is open to prevent flicker.
            if IsWindowVisible(PANEL.get()) == 0 {
                layout(h, true);
            }
        }
        WM_HOTKEY => {
            if IsWindowVisible(PANEL.get()) != 0 {
                escape()
            } else {
                keyboard()
            }
        }
        WM_KEYDOWN if h == PANEL.get() && !PRIVATE.get() => {
            if a == 27 && dashboard::close_memory_view() {
                return 0;
            }
            if dashboard::clipboard_key(h, a) {
                return 0;
            }
            if dashboard::editing_custom_timer() {
                dashboard::custom_timer_key(h, a);
                return 0;
            }
            match a {
                27 => escape(),
                37 | 38 => select(-1),
                39 | 40 => select(1),
                46 => HISTORY.with_borrow_mut(|x| {
                    if x.index < x.list.len() {
                        x.remove(x.index);
                    }
                }),
                13 => {
                    let q = desktop::SEARCH.with_borrow(Clone::clone);
                    if q.starts_with('/') {
                        if custom_timer(&q) {
                            SetTimer(CLOCK.get(), 3, 1000, None);
                            desktop::SEARCH.set(String::new());
                            STATUS.set("Timer started");
                        } else {
                            STATUS.set("Use /25 Study • 1 to 1440 min, up to 12 timers");
                        }
                    } else if let Some(item) = current()
                        && !file(&item.value)
                    {
                        history::copy(CLOCK.get(), &item.value);
                    }
                }
                93 => menu(CLOCK.get()),
                _ => (),
            }
            refresh()
        }
        WM_CHAR if h == PANEL.get() && !PRIVATE.get() => {
            if dashboard::clipboard_char(h, a as u16) {
                return 0;
            }
            if dashboard::editing_custom_timer() {
                dashboard::custom_timer_char(h, a);
                return 0;
            }
            desktop::SEARCH.with_borrow_mut(|q| {
                if a == 8 {
                    q.pop();
                } else if let Some(c) = char::from_u32(a as u32)
                    && !c.is_control()
                    && q.len() < 40
                {
                    q.push(c)
                }
                if q.starts_with('/') {
                    STATUS.set("Type minutes and a name, then press Enter");
                    return;
                }
                HISTORY.with_borrow_mut(|x| {
                    if let Some(i) = x
                        .list
                        .iter()
                        .position(|v| v.value.title().to_lowercase().contains(&q.to_lowercase()))
                    {
                        x.index = i;
                        STATUS.set("Matching item")
                    } else {
                        STATUS.set("No matches")
                    }
                })
            });
            refresh()
        }

        TRAY if b as u32 == WM_LBUTTONUP => toggle(),
        TRAY if b as u32 == WM_RBUTTONUP => menu(h),
        WM_RBUTTONUP => {
            if h == PANEL.get() && dashboard::clipboard_menu(h, b as i16 as i32, (b >> 16) as i16 as i32) {
                return 0;
            }
            if PEEK.get() {
                show(false)
            }
            menu(CLOCK.get())
        }
        WM_DROPFILES => {
            if incoming::active() {
                incoming::route_drop(a as _);
            } else if dashboard::active() {
                dashboard::receive(a as _);
            } else if docs::active() {
                docs::receive(a as _);
            } else {
                receive(a as _);
                if !PRIVATE.get() && !DRAG.get() {
                    dashboard::open_tab(dashboard::Tab::Clipboard);
                }
            }
            InvalidateRect(h, null(), 0);
        }
        WM_LBUTTONDOWN if h == PANEL.get() && !DRAG.get() && !incoming::active() => {
            if PRIVATE.get() {
                return 0;
            }
            if PEEK.get() {
                notch::activate(h, (b & 65535) as i32);
                return 0;
            }
            if dashboard::active() {
                dashboard::click(h, (b & 65535) as i32, (b >> 16) as i32);
                return 0;
            }
            if docs::active() {
                docs::click(h, (b & 65535) as i32, (b >> 16) as i32);
                return 0;
            }
            return 0;
        }
        WM_CLOSE => PostQuitMessage(0),
        _ => return DefWindowProcW(h, msg, a, b),
    }
    0
}
fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut cli = std::env::args().skip(1);
        match cli.next().as_deref() {
            Some("--settings") => {
                if let Some(args) = cli.next() {
                    settings::run_settings_helper(&args);
                }
                return;
            }
            Some("--word") => {
                let code = cli.next().map(|args| settings::run_word_helper(&args)).unwrap_or(-1);
                std::process::exit(code);
            }
            _ => {}
        }
        if OleInitialize(null()) < 0 {
            return;
        }
        let existing = FindWindowW(w!("DynoPillM0"), w!("DynoPill"));
        if !existing.is_null() {
            PostMessageW(existing, WM_HOTKEY, 1, 0);
            return;
        }
        history::cleanup_stale_images();
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: w!("DynoPillM0"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
        let create = |extra| {
            CreateWindowExW(
                (if extra & WS_EX_ACCEPTFILES != 0 { WS_EX_APPWINDOW } else { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE }) | WS_EX_TOPMOST | extra,
                class.lpszClassName,
                w!("DynoPill"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        let h = create(WS_EX_LAYERED);
        let panel = create(WS_EX_ACCEPTFILES | WS_EX_LAYERED);
        CLOCK.set(h);
        PANEL.set(panel);
        if !h.is_null() {
            incoming::register(h);
        }
        if !panel.is_null() {
            DragAcceptFiles(panel, 1);
            incoming::register(panel);
        }
        let hotkey =
            !h.is_null() && RegisterHotKey(h, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 73) != 0;
        // Register Ctrl+Space (ID 4) to toggle click-through / hover-off mode (fallback Ctrl+Alt+Space)
        let _pt_hk = !h.is_null()
            && (RegisterHotKey(h, 4, MOD_CONTROL | MOD_NOREPEAT, 0x20) != 0
                || RegisterHotKey(h, 4, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x20) != 0);
        let icon = !h.is_null() && tray(h, NIM_ADD);
        if h.is_null()
            || panel.is_null()
            || (!hotkey && !icon)
        {
            MessageBoxW(
                null_mut(),
                w!("Check the tray and whether Ctrl+Alt+I is already in use."),
                w!("DynoPill could not start"),
                MB_ICONERROR,
            );
            return;
        }
        settings::migrate_data_dir();
        init(h);
        dashboard::load_custom_minutes();
        let brightness_notifications = status_pill::register_brightness(h);
        settings::CAN_HIDE.set(hotkey && RegisterHotKey(h,5,MOD_CONTROL|MOD_ALT|MOD_NOREPEAT,0xBC)!=0);
        settings::apply(h);
        if !PRIVATE.get() && !CAPTURE.get() {
            let _ = toggle_capture();
        }
        sysctrl::enable_dark_menus();
        sysctrl::load_shelf();
        layout(h, true);
        layout(panel, false);
        minute(h);
        ShowWindow(h, SW_SHOWNOACTIVATE);
        repaint_window_size(h);
        desktop::awareness(true);
        if !hotkey || !icon {
            dashboard::open_home();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        status_pill::unregister_brightness(brightness_notifications);
        desktop::awareness(false);
        windows_sys::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification(h);
        windows_sys::Win32::System::DataExchange::RemoveClipboardFormatListener(h);
        tray(h, NIM_DELETE);
        UnregisterHotKey(h, 1);
        UnregisterHotKey(h, 4);
        DestroyWindow(panel);
        DestroyWindow(h);
        OleUninitialize();
    }
}
#[test]
fn paths() {
    assert!(local(&wide(r"C:\example.txt")));
    for s in [r"\\host\file", r"\\?\C:\example", "C:relative", ""] {
        assert!(!local(&wide(s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::DataExchange::AddClipboardFormatListener;
    use windows_sys::Win32::System::Memory::*;
    #[test]
    fn window_messages() {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: w!("DynoPillTests"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let create = || {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class.lpszClassName,
                    w!("Test"),
                    WS_POPUP,
                    0,
                    0,
                    380,
                    196,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                )
            };
            let clock = create();
            let panel = create();
            assert!(!clock.is_null() && !panel.is_null());
            CLOCK.set(clock);
            PANEL.set(panel);
            SESSION.set(true);
            CAPTURE.set(AddClipboardFormatListener(clock) != 0);
            assert!(pause_capture(15));
            assert!(!CAPTURE.get());
            assert!(capture_pause_seconds().is_some_and(|seconds| (899..=900).contains(&seconds)));
            assert_eq!(toggle_capture(), "Capture resumed");
            assert!(CAPTURE.get() && capture_pause_seconds().is_none());
            assert!(pause_capture(0));
            SendMessageW(clock, WM_TIMER, 4, 0);
            assert!(CAPTURE.get() && capture_pause_seconds().is_none());
            desktop::AWARE.set(false);
            DragAcceptFiles(panel, 1);
            layout(clock, true);
            layout(panel, false);
            notch::reveal();
            assert!(PEEK.get());
            let mut bar = RECT::default();
            GetWindowRect(panel, &mut bar);
            let (_, base) = desktop::display();
            assert_eq!(bar.top, desktop::display().0.top + 8 * base / 96);
            SendMessageW(panel, WM_LBUTTONDOWN, 1, 20 | (15 << 16));
            assert!(!PEEK.get());
            assert_ne!(IsWindowVisible(panel), 0);
            show(false);
            let mut r = RECT::default();
            GetWindowRect(clock, &mut r);
            let target = POINT {
                x: (r.left + r.right) / 2,
                y: r.top + 2,
            };
            let start = POINT {
                x: target.x,
                y: r.bottom + 300,
            };
            ShowWindow(clock,SW_SHOWNOACTIVATE);
            let approach = || {
                incoming::sample(start, true, false);
                incoming::sample(target, true, false);
                assert!(incoming::active());
                let mut zone = RECT::default();
                GetWindowRect(panel, &mut zone);
                assert_ne!(PtInRect(&zone, target), 0);
                assert_ne!(IsWindowVisible(panel), 0);
            };
            approach();
            incoming::sample(start, true, false);
            assert!(incoming::active());
            assert_ne!(IsWindowVisible(panel), 0);
            incoming::sample(start, false, false);
            incoming::sample(start, false, false);
            assert_eq!(IsWindowVisible(panel), 0);
            show(true);
            approach();
            incoming::sample(target, true, true);
            assert!(!incoming::active());
            assert_ne!(IsWindowVisible(panel), 0);
            show(false);
            approach();
            let drop_point = |x, y| {
                let mut bounds = RECT::default();
                GetWindowRect(panel, &mut bounds);
                let dpi = desktop::dpi(panel);
                POINT { x: bounds.left + x * dpi / 96, y: bounds.top + y * dpi / 96 }
            };
            let converter = drop_point(315, 80);
            incoming::sample(converter, true, false);
            std::thread::sleep(std::time::Duration::from_millis(400));
            incoming::sample(converter, true, false);
            assert_eq!(incoming::panel_size(), (560, 144));
            let back = drop_point(120, 114);
            incoming::sample(back, true, false);
            assert_eq!(incoming::panel_size(), (420, 128));
            incoming::sample(drop_point(110, 115), true, false);
            assert!(incoming::active());
            incoming::sample(drop_point(110, 80), true, false);
            incoming::sample(target, false, false);
            let mut data = wide(&std::env::current_exe().unwrap().to_string_lossy());
            data.push(0);
            let offset = std::mem::size_of::<DROPFILES>();
            let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, offset + data.len() * 2);
            let p = GlobalLock(mem);
            assert!(!p.is_null());
            p.cast::<DROPFILES>().write_unaligned(DROPFILES {
                pFiles: offset as u32,
                fWide: 1,
                ..Default::default()
            });
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                p.cast::<u8>().add(offset).cast(),
                data.len(),
            );
            GlobalUnlock(mem);
            SendMessageW(panel, WM_DROPFILES, mem as usize, 0);
            assert!(!incoming::active());
            assert_ne!(IsWindowVisible(panel), 0);
            assert!(current().is_some_and(|v| file(&v.value)));
            HISTORY.with_borrow_mut(|v| v.add(Content::Text("Synthetic".into())));
            SendMessageW(panel, WM_KEYDOWN, 39, 0);
            assert!(current().is_some_and(|v| file(&v.value)));
            SendMessageW(panel, WM_CHAR, 83, 0);
            SendMessageW(clock, WM_WTSSESSION_CHANGE, 7, 0);
            assert!(
                PRIVATE.get()
                    && LOCKED.get()
                    && current().is_none()
                    && desktop::SEARCH.with_borrow(String::is_empty)
            );
            SendMessageW(clock, WM_HOTKEY, 2, 0);
            assert!(PRIVATE.get());
            SendMessageW(clock, WM_WTSSESSION_CHANGE, 8, 0);
            assert!(PRIVATE.get());
            SendMessageW(clock, WM_HOTKEY, 2, 0);
            assert!(!PRIVATE.get() && !CAPTURE.get());
            settings::set_test_value("privacy_on_lock", "0");
            HISTORY.with_borrow_mut(|v| v.add(Content::Text("Synthetic".into())));
            SendMessageW(clock, WM_WTSSESSION_CHANGE, 7, 0);
            assert!(LOCKED.get() && !PRIVATE.get() && current().is_some());
            SendMessageW(clock, WM_WTSSESSION_CHANGE, 8, 0);
            settings::set_test_value("privacy_on_lock", "1");
            DestroyWindow(panel);
            DestroyWindow(clock);
            UnregisterClassW(class.lpszClassName, instance);
        }
    }
    #[test]
    fn never_overwrite() {
        let f =
            std::env::temp_dir().join(format!("island-{}-{}.txt", std::process::id(), unsafe {
                GetTickCount64()
            }));
        history::save(&Content::Text("Original".into()), &f).unwrap();
        assert!(history::save(&Content::Text("Replacement".into()), &f).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "Original");
        std::fs::remove_file(f).unwrap();
    }
}
