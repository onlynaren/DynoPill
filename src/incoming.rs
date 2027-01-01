//! Temporary floating pill drop target shown when dragging a file toward the notch.
//! Stage 1: two big cards — Clipboard/Shelf (left) and Doc Converter (right).
//! Stage 2 (hovering near Doc Converter): expands to Word → PDF, PDF → Word, Edit PDF.
use super::*;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    TwoCards,
    Converter,
}

#[derive(Clone, Copy, Default)]
struct Gesture {
    origin: Option<(i32, i32)>,
    revealed: bool,
    restore: bool,
    released: bool,
    cancelled: bool,
    stage: Stage,
    hot: usize,
    hover_since: Option<std::time::Instant>,
    back_area: Option<RECT>,
    outside_since: Option<std::time::Instant>,
}

thread_local! {
    static STATE: Cell<Gesture> = Cell::default();
}

pub fn active() -> bool {
    STATE.get().revealed
}

pub fn panel_dpi(base:i32,width:i32)->i32{
    let w=panel_size().0;
    (base*90/100).min((width-16)*96/w).max(1)
}
pub fn panel_size() -> (i32, i32) {
    match STATE.get().stage {
        Stage::TwoCards => (420, 128),
        Stage::Converter => (560, 144),
    }
}

pub unsafe fn reset() {
    if STATE.replace(Gesture::default()).revealed {
        layout(PANEL.get(), false);
        InvalidateRect(PANEL.get(), null(), 0);
    }
}

fn approaching(start: (i32, i32), point: POINT, clock: RECT, margin: i32) -> bool {
    let moved = point.x.abs_diff(start.0).max(point.y.abs_diff(start.1)) >= 6;
    moved
        && point.x >= clock.left - margin
        && point.x < clock.right + margin
        && point.y >= clock.top
        && point.y < clock.bottom + margin * 2
}

unsafe fn cancel(g: Gesture, held: bool) {
    STATE.set(Gesture {
        cancelled: held,
        ..Default::default()
    });
    show(g.restore);
}

fn two_card_hit(x: i32) -> usize {
    if (12..=204).contains(&x) {
        0 // Clipboard / Shelf
    } else if (216..=408).contains(&x) {
        1 // Doc Converter
    } else {
        usize::MAX
    }
}

fn converter_hit(x: i32, y: i32) -> usize {
    if !(42..=98).contains(&y) {
        return usize::MAX;
    }
    if (12..=184).contains(&x) {
        0 // Word → PDF
    } else if (194..=366).contains(&x) {
        1 // PDF → Word
    } else if (376..=548).contains(&x) {
        2 // PDF → .md
    } else {
        usize::MAX
    }
}

const BACK: RECT = RECT { left: 88, top: 102, right: 154, bottom: 126 };

pub unsafe fn update() -> bool {
    if DRAG.get() {
        return true;
    }
    let g = STATE.get();
    if !g.revealed {
        // Real file drags are detected via OLE IDropTarget (CF_HDROP) on PANEL —
        // zero false positives from holding empty Desktop/Explorer space.
        return false;
    }
    let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
    let held = GetAsyncKeyState(if swapped { VK_RBUTTON } else { VK_LBUTTON } as i32) < 0;
    let mut pt = POINT::default();
    if held && GetCursorPos(&mut pt) == 0 {
        return true;
    }
    sample(pt, held, held && GetAsyncKeyState(VK_ESCAPE as i32) < 0)
}

#[windows::core::implement(windows::Win32::System::Ole::IDropTarget)]
struct FileDropTarget;

fn has_file_drop(data: Option<&windows::Win32::System::Com::IDataObject>) -> bool {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    let Some(data) = data else { return false };
    let fmt = FORMATETC {
        cfFormat: 15, // CF_HDROP
        ptd: null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe { data.QueryGetData(&fmt).is_ok() }
}

unsafe fn reveal_two_cards() {
    let mut g = STATE.get();
    if !g.revealed {
        let panel = PANEL.get();
        g.restore = IsWindowVisible(panel) != 0 && !PEEK.get();
        show(true);
        STATE.set(Gesture {
            revealed: true,
            restore: g.restore,
            hot: usize::MAX,
            ..Default::default()
        });
        layout(panel, false);
        InvalidateRect(panel, null(), 0);
    }
}

impl windows::Win32::System::Ole::IDropTarget_Impl for FileDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: windows::core::Ref<'_, windows::Win32::System::Com::IDataObject>,
        _grfkeystate: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE};
        unsafe {
            if !settings::yes("drops") || PRIVATE.get() || !has_file_drop(pdataobj.as_ref()) {
                *pdweffect = DROPEFFECT_NONE;
                return Ok(());
            }
            reveal_two_cards();
            sample(POINT { x: pt.x, y: pt.y }, true, false);
            *pdweffect = DROPEFFECT_COPY;
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE};
        unsafe {
            if !STATE.get().revealed {
                *pdweffect = DROPEFFECT_NONE;
                return Ok(());
            }
            let _ = sample(POINT { x: pt.x, y: pt.y }, true, false);
            *pdweffect = DROPEFFECT_COPY;
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        // Resizing or switching from CLOCK to PANEL can cause a DragLeave
        // within the same gesture. The pointer sampler handles dismissal.
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: windows::core::Ref<'_, windows::Win32::System::Com::IDataObject>,
        _grfkeystate: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        use windows::Win32::System::{
            Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE, ReleaseStgMedium},
        };
        unsafe {
            let Some(data) = pdataobj.as_ref() else {
                *pdweffect = DROPEFFECT_NONE;
                return Ok(());
            };
            let fmt = FORMATETC {
                cfFormat: 15, // CF_HDROP
                ptd: null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let Ok(mut med) = data.GetData(&fmt) else {
                *pdweffect = DROPEFFECT_NONE;
                cancel(STATE.get(), false);
                return Ok(());
            };
            if med.tymed != TYMED_HGLOBAL.0 as u32 || med.u.hGlobal.0.is_null() {
                ReleaseStgMedium(&mut med);
                *pdweffect = DROPEFFECT_NONE;
                cancel(STATE.get(), false);
                return Ok(());
            }
            let hdrop = med.u.hGlobal.0 as HDROP;
            let mut r = RECT::default();
            GetWindowRect(PANEL.get(), &mut r);
            let dpi = desktop::dpi(PANEL.get());
            let lx = (pt.x - r.left) * 96 / dpi;
            let ly = (pt.y - r.top) * 96 / dpi;
            let n = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0);
            let mut paths_raw: Vec<Vec<u16>> = Vec::new();
            if n > 0 && !PRIVATE.get() {
                for i in 0..n.min(50) {
                    let mut p = vec![0u16; 32768];
                    let len = DragQueryFileW(hdrop, i, p.as_mut_ptr(), 32768) as usize;
                    p.truncate(len + 1);
                    paths_raw.push(p);
                }
            }
            ReleaseStgMedium(&mut med);
            route_paths(paths_raw, lx, ly);
            *pdweffect = DROPEFFECT_COPY;
        }
        Ok(())
    }
}

pub unsafe fn register(hwnd: HWND) {
    use windows::Win32::{Foundation::HWND as WinHwnd, System::Ole::{IDropTarget, RegisterDragDrop}};
    let target: IDropTarget = FileDropTarget.into();
    let _ = RegisterDragDrop(WinHwnd(hwnd), &target);
}

pub(super) unsafe fn sample(pt: POINT, held: bool, escape: bool) -> bool {
    let mut g = STATE.get();
    if !held {
        if g.revealed {
            // Give Explorer a tick to deliver WM_DROPFILES after button-up.
            if g.released {
                cancel(g, false);
            } else {
                g.released = true;
                STATE.set(g);
            }
            return true;
        }
        STATE.set(Gesture::default());
        return false;
    }
    if g.cancelled {
        return true;
    }
    if escape {
        if g.revealed {
            cancel(g, true);
        } else {
            g.cancelled = true;
            STATE.set(g);
        }
        return true;
    }
    let mut rect = RECT::default();
    if g.revealed {
        GetWindowRect(PANEL.get(), &mut rect);
        let dpi = desktop::dpi(PANEL.get());
        if PtInRect(&rect, pt) == 0 {
            let mut corridor = rect;
            if let Some(back) = g.back_area {
                corridor.left = corridor.left.min(back.left);
                corridor.right = corridor.right.max(back.right);
                corridor.bottom = corridor.bottom.max(back.bottom);
            }
            let margin = (32 * dpi / 96).max(1);
            InflateRect(&mut corridor, margin, margin);
            if PtInRect(&corridor, pt) == 0 {
                let since = g.outside_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed().as_millis() >= 350 {
                    cancel(g, false);
                    return true;
                }
            } else {
                g.outside_since = None;
            }
            g.hot = usize::MAX;
            g.hover_since = None;
            STATE.set(g);
            InvalidateRect(PANEL.get(), null(), 0);
            return true;
        }
        g.outside_since = None;
        g.back_area = None;
        let lx = (pt.x - rect.left) * 96 / dpi;
        let ly = (pt.y - rect.top) * 96 / dpi;
        let mut dirty = false;

        match g.stage {
            Stage::TwoCards => {
                let hit = if (51..109).contains(&ly) { two_card_hit(lx) } else { usize::MAX };
                if g.hot != hit {
                    g.hot = hit;
                    g.hover_since = (hit == 1).then(std::time::Instant::now);
                    dirty = true;
                }
                // Require 380ms dwell over Doc Converter so brushing past it never triggers prematurely
                if hit == 1
                    && let Some(t) = g.hover_since
                    && t.elapsed().as_millis() >= 380
                {
                    g.stage = Stage::Converter;
                    g.hot = usize::MAX;
                    g.hover_since = None;
                    STATE.set(g);
                    layout(PANEL.get(), false);
                    InvalidateRect(PANEL.get(), null(), 0);
                    return true;
                }
            }
            Stage::Converter => {
                if PtInRect(&BACK, POINT { x: lx, y: ly }) != 0 {
                    // The menu shrinks under the cursor. Keep tracking while
                    // the pointer is still over the former Back control.
                    let scale = |v| (v * dpi + 95) / 96;
                    g.back_area = Some(RECT {
                        left: rect.left + scale(BACK.left),
                        top: rect.top + scale(BACK.top),
                        right: rect.left + scale(BACK.right),
                        bottom: rect.top + scale(BACK.bottom),
                    });
                    g.stage = Stage::TwoCards;
                    g.hot = usize::MAX;
                    g.hover_since = None;
                    STATE.set(g);
                    layout(PANEL.get(), false);
                    InvalidateRect(PANEL.get(), null(), 0);
                    return true;
                }
                let hit = converter_hit(lx, ly);
                if g.hot != hit {
                    g.hot = hit;
                    dirty = true;
                }
            }
        }
        STATE.set(g);
        if dirty {
            InvalidateRect(PANEL.get(), null(), 0);
        }
    } else {
        let start = *g.origin.get_or_insert((pt.x, pt.y));
        // Only trigger drag-overlay when approaching top clock/pill zone (not if dragging inside dashboard)
        GetWindowRect(CLOCK.get(), &mut rect);
        if IsWindowVisible(CLOCK.get()) == 0 {
            GetWindowRect(PANEL.get(), &mut rect);
            rect.bottom = rect.top + desktop::dpi(PANEL.get()) * 32 / 96;
        }
        if approaching(start, pt, rect, desktop::dpi(PANEL.get()) * 36 / 96) {
            g.revealed = true;
            g.restore = IsWindowVisible(PANEL.get()) != 0 && !PEEK.get();
            g.stage = Stage::TwoCards;
            g.hot = usize::MAX;
            STATE.set(g);
            PEEK.set(false);
            HOVER.set(None);
            ShowWindow(CLOCK.get(), SW_HIDE);
            layout(PANEL.get(), false);
            ShowWindow(PANEL.get(), SW_SHOWNOACTIVATE);
            SetWindowPos(
                PANEL.get(),
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            InvalidateRect(PANEL.get(), null(), 0);
        } else {
            STATE.set(g);
        }
    }
    true
}

pub unsafe fn route_drop(drop: HDROP) {
    let mut pt = POINT::default();
    DragQueryPoint(drop, &mut pt);
    let dpi = desktop::dpi(PANEL.get());
    let lx = pt.x * 96 / dpi;
    let ly = pt.y * 96 / dpi;

    let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
    let mut paths_raw: Vec<Vec<u16>> = Vec::new();
    if n > 0 && !PRIVATE.get() {
        for i in 0..n.min(50) {
            let mut p = vec![0u16; 32768];
            let len = DragQueryFileW(drop, i, p.as_mut_ptr(), 32768) as usize;
            p.truncate(len + 1);
            paths_raw.push(p);
        }
    }
    DragFinish(drop);
    route_paths(paths_raw, lx, ly);
}

unsafe fn route_paths(paths_raw: Vec<Vec<u16>>, lx: i32, ly: i32) {
    let g = STATE.get();
    STATE.set(Gesture::default());
    if paths_raw.is_empty()
        || (g.stage == Stage::Converter && PtInRect(&BACK, POINT { x: lx, y: ly }) != 0)
    {
        show(false);
        return;
    }

    match g.stage {
        Stage::TwoCards => {
            if two_card_hit(lx) == 1 {
                // Dropped straight onto Doc Converter → open Docs tab and auto-route first file
                let first = to_pathbuf(&paths_raw[0]);
                dashboard::open_tab(dashboard::Tab::Docs);
                let is_pdf = first
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.eq_ignore_ascii_case("pdf"))
                    .unwrap_or(false);
                docs::start_convert(first, !is_pdf);
            } else {
                // Dropped onto Clipboard / Shelf → save all valid files to Shelf and show Clipboard tab
                add_to_shelf(&paths_raw);
                dashboard::open_tab(dashboard::Tab::Clipboard);
            }
        }
        Stage::Converter => {
            let first = to_pathbuf(&paths_raw[0]);
            if ly >= 98 && lx <= 210 {
                add_to_shelf(&paths_raw);
                dashboard::open_tab(dashboard::Tab::Clipboard);
                return;
            }
            let hit = converter_hit(lx, ly);
            dashboard::open_tab(dashboard::Tab::Docs);
            match hit {
                0 => docs::start_convert(first, true),  // Word → PDF
                1 => docs::start_convert(first, false), // PDF → Word
                2 => docs::start_pdf_to_md(first), // PDF → .md
                _ => {
                    let is_pdf = first
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.eq_ignore_ascii_case("pdf"))
                        .unwrap_or(false);
                    docs::start_convert(first, !is_pdf);
                }
            }
        }
    }
}

fn to_pathbuf(raw: &[u16]) -> PathBuf {
    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    PathBuf::from(OsString::from_wide(&raw[..end]))
}

unsafe fn add_to_shelf(paths_raw: &[Vec<u16>]) {
    let mut added = false;
    for raw in paths_raw.iter().rev() {
        if valid(raw) {
            HISTORY.with_borrow_mut(|x| {
                if x.add(Content::Path(raw.clone())) {
                    added = true;
                }
            });
        }
    }
    if added {
        sysctrl::save_shelf();
        dashboard::toast("Added to Shelf");
    }
}

const fn bgr(r: u32, g: u32, b: u32) -> u32 {
    (b << 16) | (g << 8) | r
}

pub unsafe fn draw(h: HWND, screen_dc: HDC, rect: RECT) {
    let w = (rect.right - rect.left).max(1);
    let hh = (rect.bottom - rect.top).max(1);
    let dc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, w, hh);
    let old_bmp = SelectObject(dc, bmp);

    draw_contents(h, dc, rect);

    BitBlt(screen_dc, 0, 0, w, hh, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_bmp);
    DeleteObject(bmp);
    DeleteDC(dc);
}

unsafe fn draw_contents(h: HWND, dc: HDC, rect: RECT) {
    let dpi = desktop::dpi(h);
    let px = |v: i32| v * dpi / 96;
    let pxf = |v: f32| v * dpi as f32 / 96.0;
    let argb = |a: u32, r: u32, g: u32, b: u32| (a << 24) | (r << 16) | (g << 8) | b;
    let g = STATE.get();

    let b_bg = CreateSolidBrush(bgr(0, 0, 0));
    FillRect(dc, &rect, b_bg);
    SetBkMode(dc, TRANSPARENT as i32);

    let aa = sysctrl::AaCanvas::new(dc);

    let icon_face = wide(sysctrl::icon_font_name());
    let disp_face = wide(sysctrl::display_font_name());
    let ui_face = wide(sysctrl::ui_font_name());
    let mkfont = |size: i32, weight: i32, name: &[u16]| {
        if name == icon_face.as_slice() {
            sysctrl::ui_font(dpi, size, weight, name)
        } else {
            sysctrl::menu_text_font(dpi, size, weight, name)
        }
    };
    let f_icon = mkfont(18, 400, &icon_face);
    let f_title = mkfont(13, 600, &disp_face);
    let f_sub = mkfont(10, 400, &ui_face);
    let old_font = SelectObject(dc, f_title);

    match g.stage {
        Stage::TwoCards => {
            let shelf_count = HISTORY.with_borrow(|his| {
                his.list.iter().filter(|it| matches!(&*it.value, Content::Path(_))).count()
            });
            let shelf_label = if shelf_count > 0 {
                format!("Clipboard / Shelf \u{00B7} {shelf_count}")
            } else {
                "Clipboard / Shelf".into()
            };
            let items: [(&str, &str, &str); 2] = [
                ("\u{E8B7}", &shelf_label, "Save for quick drag"),
                ("\u{E8A5}", "Doc Converter", "Word \u{00B7} PDF \u{00B7} Markdown"),
            ];
            for (i, (glyph, title, sub)) in items.iter().enumerate() {
                let left = 12 + i as i32 * 204;
                let right = left + 192;
                let hot = g.hot == i;
                if let Some(a) = aa.as_ref() {
                    let top_c = if hot { argb(255, 28, 28, 32) } else { argb(255, 16, 16, 18) };
                    let bot_c = if hot { argb(255, 16, 16, 18) } else { argb(255, 10, 10, 12) };
                    let rim = if hot { Some(argb(92, 255, 255, 255)) } else { Some(argb(28, 255, 255, 255)) };
                    a.fill_glass_rect(pxf(left as f32), pxf(51.0), pxf(192.0), pxf(58.0), pxf(14.0), top_c, bot_c, rim);
                }

                SelectObject(dc, f_icon);
                SetTextColor(dc, if hot { bgr(255, 255, 255) } else { bgr(210, 210, 218) });
                let mut rg = RECT { left: px(left + 12), right: px(left + 48), top: px(51), bottom: px(109) };
                let mut gw = wide(glyph);
                DrawTextW(dc, gw.as_mut_ptr(), -1, &mut rg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_title);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rt = RECT { left: px(left + 52), right: px(right - 10), top: px(62), bottom: px(82) };
                let mut tw = wide(title);
                DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub);
                SetTextColor(dc, bgr(165, 165, 174));
                let mut rs = RECT { left: px(left + 52), right: px(right - 10), top: px(80), bottom: px(98) };
                let mut sw = wide(sub);
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            }
        }
        Stage::Converter => {
            let items: [(&str, &str); 3] = [
                ("\u{E8A5}", "Word \u{2192} PDF"),
                ("\u{E70F}", "PDF \u{2192} Word"),
                ("\u{E8A1}", "PDF \u{2192} .md"),
            ];
            for (i, (glyph, title)) in items.iter().enumerate() {
                let left = 12 + i as i32 * 182;
                let right = left + 172;
                let hot = g.hot == i;
                if let Some(a) = aa.as_ref() {
                    let top_c = if hot { argb(255, 48, 52, 62) } else { argb(255, 16, 16, 18) };
                    let bot_c = if hot { argb(255, 28, 30, 38) } else { argb(255, 10, 10, 12) };
                    let rim = if hot { Some(argb(145, 255, 255, 255)) } else { Some(argb(30, 255, 255, 255)) };
                    a.fill_glass_rect(pxf(left as f32), pxf(44.0), pxf(172.0), pxf(52.0), pxf(26.0), top_c, bot_c, rim);
                }
                SelectObject(dc, f_icon);
                SetTextColor(dc, if hot { bgr(255, 255, 255) } else { bgr(188, 188, 196) });
                let mut rg = RECT { left: px(left + 16), right: px(left + 44), top: px(44), bottom: px(96) };
                let mut gw = wide(glyph);
                DrawTextW(dc, gw.as_mut_ptr(), -1, &mut rg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_title);
                SetTextColor(dc, if hot { bgr(255, 255, 255) } else { bgr(212, 212, 220) });
                let mut rt = RECT { left: px(left + 44), right: px(right - 12), top: px(44), bottom: px(96) };
                let mut tw = wide(title);
                DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            SelectObject(dc, f_sub);
            if let Some(a) = aa.as_ref() {
                a.fill_glass_rect(
                    pxf(BACK.left as f32), pxf(BACK.top as f32),
                    pxf((BACK.right - BACK.left) as f32), pxf((BACK.bottom - BACK.top) as f32),
                    pxf(12.0), argb(255, 24, 24, 27), argb(255, 14, 14, 16),
                    Some(argb(42, 255, 255, 255)),
                );
            }
            SetTextColor(dc, bgr(230, 230, 235));
            let mut back = RECT { left: px(BACK.left), top: px(BACK.top), right: px(BACK.right), bottom: px(BACK.bottom) };
            let mut label = wide("← Back");
            DrawTextW(dc, label.as_mut_ptr(), -1, &mut back, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SetTextColor(dc, bgr(185, 185, 190));
            let mut rr = RECT {left:px(166),right:px(544),top:px(102),bottom:px(126)};
            let mut rw=wide("Release to convert locally · saves next to original");
            DrawTextW(dc, rw.as_mut_ptr(), -1, &mut rr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }

    SelectObject(dc, old_font);
    for obj in [f_icon as HGDIOBJ, f_title as HGDIOBJ, f_sub as HGDIOBJ, b_bg as HGDIOBJ] {
        DeleteObject(obj);
    }
}

#[test]
fn drag_zone() {
    let clock = RECT {
        left: 900,
        right: 1020,
        top: 0,
        bottom: 28,
    };
    let point = POINT { x: 960, y: 0 };
    assert!(approaching((300, 500), point, clock, 32));
    assert!(approaching((300, 500), POINT { x: 960, y: 75 }, clock, 32));
    assert!(!approaching((960, 2), point, clock, 32));
    assert!(!approaching((300, 500), POINT { x: 300, y: 0 }, clock, 32));
    assert!(!approaching((300, 500), POINT { x: 960, y: 150 }, clock, 32));
}
