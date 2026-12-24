use super::*;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

pub const PANEL_W: i32 = 620;
pub fn panel_height()->i32 {match TAB.get(){Tab::Home=>200,Tab::Clipboard=>240,Tab::Timer=>288,Tab::Docs=>296,_=>316}}
pub fn panel_dpi(base:i32,width:i32)->i32{
    let menu_width = settings::number("menu_width", 100, 85, 125);
    (base * 570 * menu_width / (PANEL_W * 100)).min((width - 16) * 96 / PANEL_W).max(1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home = 0,
    Clipboard = 1,
    Docs = 2,
    Timer = 3,
    System = 4,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSlider {
    None,
    Volume,
    Brightness,
}

const TABS: [(Tab, &str, &str, i32, i32, i32, i32); 5] = [
    (Tab::Home, "\u{E80F}", "Home", 16, 18, 56, 24),
    (Tab::Clipboard, "\u{E77F}", "Clipboard", 74, 18, 70, 24),
    (Tab::Docs, "\u{E8A5}", "Documents", 146, 18, 82, 24),
    (Tab::Timer, "\u{E916}", "Timer", 230, 18, 54, 24),
    (Tab::System, "\u{E9D9}", "System", 286, 18, 62, 24),
];

thread_local! {
    pub static OPEN: Cell<bool> = const { Cell::new(false) };
    pub static PINNED: Cell<bool> = const { Cell::new(false) };
    static TAB: Cell<Tab> = const { Cell::new(Tab::Home) };
    static TAB_SLIDE: Cell<Option<TabSlide>> = const { Cell::new(None) };
    static HOT_TAB: Cell<usize> = const { Cell::new(usize::MAX) };
    static HOT_COL_ROW: Cell<(usize, usize)> = const { Cell::new((usize::MAX, usize::MAX)) };
    static CLIP_SCROLL: Cell<usize> = const { Cell::new(0) };
    static SHELF_SCROLL: Cell<usize> = const { Cell::new(0) };
    static CUSTOM_MINS: Cell<u64> = const { Cell::new(10) };
    static CUSTOM_ENTRY: RefCell<Option<String>> = const { RefCell::new(None) };
    static VOL_PCT: Cell<i32> = const { Cell::new(75) };
    static VOL_MUTED: Cell<bool> = const { Cell::new(false) };
    static SLIDER_DRAG: Cell<DragSlider> = const { Cell::new(DragSlider::None) };
    static LAST_SLIDER_PAINT: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    static TOAST: RefCell<Option<(String, std::time::Instant)>> = const { RefCell::new(None) };
    static MORPH_SNAP: Cell<Option<(HDC, HBITMAP, HGDIOBJ, i32, i32)>> = const { Cell::new(None) };
    static IMAGE_PREVIEW: Cell<Option<usize>> = const { Cell::new(None) };
}

pub unsafe fn prepare_morph_snapshot(h: HWND) {
    release_morph_snapshot();
    let dpi = desktop::dpi(h);
    let fw = PANEL_W * dpi / 96;
    let fh = panel_height() * dpi / 96;
    let screen_dc = GetDC(h);
    let dc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, fw, fh);
    let old = SelectObject(dc, bmp);
    ReleaseDC(h, screen_dc);
    draw_contents(h, dc, RECT { left: 0, top: 0, right: fw, bottom: fh });
    MORPH_SNAP.set(Some((dc, bmp, old, fw, fh)));
}

pub unsafe fn release_morph_snapshot() {
    if let Some((dc, bmp, old, _, _)) = MORPH_SNAP.replace(None) {
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}

pub fn active() -> bool {
    OPEN.get() && !PRIVATE.get()
}

pub fn pinned() -> bool {
    PINNED.get()
}

pub fn editing_custom_timer() -> bool {
    active() && TAB.get() == Tab::Timer && CUSTOM_ENTRY.with_borrow(Option::is_some)
}

pub fn is_system_tab() -> bool {
    TAB.get() == Tab::System
}

pub fn is_clipboard_tab() -> bool {
    TAB.get() == Tab::Clipboard
}

pub unsafe fn toggle_image_preview() {
    if IMAGE_PREVIEW.get().is_some() {
        IMAGE_PREVIEW.set(None);
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    }
    if TAB.get() != Tab::Clipboard {
        return;
    }
    let (col, row) = HOT_COL_ROW.get();
    if col != 0 || row == usize::MAX {
        return;
    }
    let target = CLIP_SCROLL.get() + row;
    let found = HISTORY.with_borrow(|his| {
        let mut seen = 0usize;
        for (idx, it) in his.list.iter().enumerate() {
            if !file(&it.value) {
                if seen == target {
                    return matches!(&*it.value, Content::Image(_)).then_some(idx);
                }
                seen += 1;
            }
        }
        None
    });
    if let Some(idx) = found {
        IMAGE_PREVIEW.set(Some(idx));
        InvalidateRect(PANEL.get(), null(), 0);
    }
}

pub fn toast(msg: &str) {
    if !settings::yes("alerts"){return}
    TOAST.set(Some((msg.to_string(), std::time::Instant::now())));
}

fn current_toast() -> Option<String> {
    TOAST.with_borrow_mut(|t| {
        if let Some((msg, at)) = t.as_ref() {
            if at.elapsed().as_millis() < 1800 {
                return Some(msg.clone());
            }
            *t = None;
        }
        None
    })
}

pub fn clear_expired_toast() -> bool {
    TOAST.with_borrow_mut(|t| {
        if let Some((_, at)) = t.as_ref()
            && at.elapsed().as_millis() >= 1800
        {
            *t = None;
            return true;
        }
        false
    })
}

fn sync_volume() {
    if let Some((v, m)) = sysctrl::get_volume() {
        VOL_PCT.set(v);
        VOL_MUTED.set(m);
    }
}

#[derive(Clone, Copy)]
struct TabSlide {
    from: (f32, f32),
    to: (f32, f32),
    start: std::time::Instant,
    duration: f32,
}

pub fn tab_duration() -> f32 {
    28.0 / settings::number("speed", 100, 50, 200) as f32
}

pub fn tab_ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn tab_position(tab: Tab) -> (f32, f32) {
    let (_, _, _, x, _, w, _) = TABS[tab as usize];
    (x as f32, w as f32)
}

fn pill_position(tab: Tab, now: std::time::Instant) -> (f32, f32) {
    let Some(slide) = TAB_SLIDE.get() else { return tab_position(tab) };
    let eased = tab_ease(now.duration_since(slide.start).as_secs_f32() / slide.duration);
    (
        slide.from.0 + (slide.to.0 - slide.from.0) * eased,
        slide.from.1 + (slide.to.1 - slide.from.1) * eased,
    )
}

pub unsafe fn tab_slide_tick() {
    if !active() || !settings::yes("motion")
        || TAB_SLIDE.get().is_none_or(|s| s.start.elapsed().as_secs_f32() >= s.duration)
    {
        TAB_SLIDE.set(None);
        KillTimer(CLOCK.get(), 9);
    }
    InvalidateRect(PANEL.get(), null(), 0);
}

pub unsafe fn open_tab(tab: Tab) {
    if PRIVATE.get() {
        return;
    }
    let old_tab = TAB.get();
    let switching = active() && IsWindowVisible(PANEL.get()) != 0;
    if switching && old_tab == tab {
        return;
    }
    CUSTOM_ENTRY.set(None);
    TAB.set(tab);
    OPEN.set(true);
    PEEK.set(false);
    IMAGE_PREVIEW.set(None);
    docs::OPEN.set(tab == Tab::Docs);
    incoming::reset();
    let panel = PANEL.get();
    if tab == Tab::Home {
        sync_volume();
        desktop::media(60);
        sysctrl::refresh_brightness(panel);
        sysctrl::refresh_bt(panel, false);
    }
    if switching && settings::yes("motion") {
        let start = std::time::Instant::now();
        TAB_SLIDE.set(Some(TabSlide {
            from: pill_position(old_tab, start),
            to: tab_position(tab),
            start,
            duration: tab_duration(),
        }));
        if SetTimer(CLOCK.get(), 9, 15, None) == 0 {
            TAB_SLIDE.set(None);
        }
    } else {
        TAB_SLIDE.set(None);
        KillTimer(CLOCK.get(), 9);
    }
    crate::morph_open();
}

pub unsafe fn open_home() {
    open_tab(Tab::Home);
}

pub unsafe fn close() {
    TAB_SLIDE.set(None);
    CUSTOM_ENTRY.set(None);
    KillTimer(CLOCK.get(), 9);
    OPEN.set(false);
    docs::OPEN.set(false);
    HOT_TAB.set(usize::MAX);
    HOT_COL_ROW.set((usize::MAX, usize::MAX));
    SLIDER_DRAG.set(DragSlider::None);
    IMAGE_PREVIEW.set(None);
}

pub unsafe fn mouse_up() {
    SLIDER_DRAG.set(DragSlider::None);
}

fn tab_at(x: i32, y: i32) -> usize {
    for (i, (_, _, _, tx, ty, tw, th)) in TABS.iter().enumerate() {
        if x >= *tx && x <= tx + tw && y >= *ty && y <= ty + th {
            return i;
        }
    }
    usize::MAX
}


fn battery_info() -> Option<(u8, bool)> {
    if !settings::yes("battery"){return None}
    let mut p = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut p) } != 0 && p.BatteryLifePercent <= 100 {
        Some((p.BatteryLifePercent, p.ACLineStatus == 1))
    } else {
        None
    }
}

fn ext_badge(p: &[u16]) -> String {
    let pb = history::path(p);
    if pb.is_dir() {
        return "DIR".into();
    }
    pb.extension()
        .and_then(|e| e.to_str())
        .map(|s| {
            let u = s.to_ascii_uppercase();
            if u.len() > 4 { u[..4].to_string() } else { u }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "FILE".into())
}

pub unsafe fn hover(x_px: i32, y_px: i32) {
    let h = PANEL.get();
    let dpi = desktop::dpi(h);
    let x = x_px * 96 / dpi;
    let y = y_px * 96 / dpi;

    // Live slider scrubbing while holding left mouse button
    if SLIDER_DRAG.get() != DragSlider::None {
        let held = GetAsyncKeyState(VK_LBUTTON as i32) < 0;
        if !held {
            SLIDER_DRAG.set(DragSlider::None);
        } else {
            match SLIDER_DRAG.get() {
                DragSlider::Volume => {
                    let pct = slider_value(2,x);
                    if VOL_PCT.replace(pct) != pct {
                        sysctrl::set_volume(pct);
                        VOL_MUTED.set(false);
                        let now = std::time::Instant::now();
                        let ok = LAST_SLIDER_PAINT.get().is_none_or(|t| now.duration_since(t).as_millis() >= 14);
                        if ok {
                            LAST_SLIDER_PAINT.set(Some(now));
                            InvalidateRect(h, null(), 0);
                        }
                    }
                    return;
                }
                DragSlider::Brightness => {
                    let pct = slider_value(3,x);
                    if sysctrl::brightness_cached() != pct {
                        sysctrl::set_brightness(pct, h);
                        let now = std::time::Instant::now();
                        let ok = LAST_SLIDER_PAINT.get().is_none_or(|t| now.duration_since(t).as_millis() >= 14);
                        if ok {
                            LAST_SLIDER_PAINT.set(Some(now));
                            InvalidateRect(h, null(), 0);
                        }
                    }
                    return;
                }
                DragSlider::None => {}
            }
        }
    }

    let hit = tab_at(x, y);
    let mut dirty = HOT_TAB.replace(hit) != hit;

    if TAB.get() == Tab::Clipboard {
        let cr = if y >= 96 && y < 224 && (26..=294).contains(&x) {
            let row = ((y - 96) / 32) as usize;
            if row < 5 { (0, row) } else { (usize::MAX, usize::MAX) }
        } else if (328..=594).contains(&x) && (96..=216).contains(&y) {
            // 3×2 large-icon Shelf grid
            let col = ((x - 328) / 90).clamp(0, 2) as usize;
            let row = ((y - 96) / 62).clamp(0, 1) as usize;
            (1, row * 3 + col)
        } else {
            (usize::MAX, usize::MAX)
        };
        if HOT_COL_ROW.replace(cr) != cr {
            dirty = true;
        }
    } else if HOT_COL_ROW.replace((usize::MAX, usize::MAX)) != (usize::MAX, usize::MAX) {
        dirty = true;
    }

    if TAB.get() == Tab::Docs {
        if docs::hover_embedded(x, y) {
            dirty = true;
        }
    }
    if dirty {
        InvalidateRect(h, null(), 0);
    }
}

pub unsafe fn wheel(delta: i16) {
    let h = PANEL.get();
    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    let mut r = RECT::default();
    GetWindowRect(h, &mut r);
    let dpi = desktop::dpi(h);
    let x = (pt.x - r.left) * 96 / dpi;
    let y = (pt.y - r.top) * 96 / dpi;
    let step: isize = if delta > 0 { -1 } else { 1 };

    match TAB.get() {
        Tab::Clipboard => {
            let (clips_len, files_len) = HISTORY.with_borrow(|his| {
                let c = his.list.iter().filter(|it| !file(&it.value)).count();
                let f = his.list.iter().filter(|it| file(&it.value)).count();
                (c, f)
            });
            if (14..=304).contains(&x) {
                let max_s = clips_len.saturating_sub(4);
                let next = (CLIP_SCROLL.get() as isize + step).clamp(0, max_s as isize) as usize;
                CLIP_SCROLL.set(next);
                InvalidateRect(h, null(), 0);
            } else if (316..=606).contains(&x) {
                let max_s = files_len.saturating_sub(6);
                let next = (SHELF_SCROLL.get() as isize + step * 3).clamp(0, max_s as isize) as usize;
                SHELF_SCROLL.set(next);
                InvalidateRect(h, null(), 0);
            }
        }
        Tab::Timer if (TIMER_CUSTOM_TOP..=TIMER_CUSTOM_BOTTOM).contains(&y)
            && (TIMER_STEPPER.0..=TIMER_STEPPER.1).contains(&x)
            && timer_status().is_none() && !editing_custom_timer() => {
            adjust_custom_minutes(if delta > 0 { 1 } else { -1 });
            InvalidateRect(h, null(), 0);
        }
        Tab::Home => {
            let max=cards().iter().map(|c|c.row+c.height).max().unwrap_or(2).saturating_sub(2);
            if max>0{SCROLL.set((SCROLL.get()+step as i32).clamp(0,max));}
            else if let Some(card)=at(x,y){match card.id{
                2=>{let next=(VOL_PCT.get()-step as i32*4).clamp(0,100);sysctrl::set_volume(next);VOL_PCT.set(next);VOL_MUTED.set(false);},
                3=>sysctrl::set_brightness((sysctrl::brightness_cached()-step as i32*5).clamp(0,100),h),
                _=>()
            }}
            InvalidateRect(h,null(),0);
        }
        _ => {}
    }
}

pub unsafe fn receive(drop: HDROP) {
    if TAB.get() == Tab::Docs {
        docs::receive_embedded(drop);
        return;
    }
    crate::receive(drop);
    sysctrl::save_shelf();
    toast("Added to Shelf");
    open_tab(Tab::Clipboard);
    InvalidateRect(PANEL.get(), null(), 0);
}

pub unsafe fn click(h: HWND, x_px: i32, y_px: i32) {
    if IMAGE_PREVIEW.get().is_some() {
        IMAGE_PREVIEW.set(None);
        InvalidateRect(h, null(), 0);
        return;
    }
    let dpi = desktop::dpi(h);
    let x = x_px * 96 / dpi;
    let y = y_px * 96 / dpi;

    let ti = tab_at(x, y);
    if ti != usize::MAX {
        let next = TABS[ti].0;
        open_tab(next);
        return;
    }

    // Header right action pill (Pin + Settings)
    if (12..=48).contains(&y) {
        if (534..=570).contains(&x) {
            let p = !PINNED.get();
            PINNED.set(p);
            toast(if p { "Pinned open" } else { "Unpinned" });
            InvalidateRect(h, null(), 0);
            return;
        }
        if (571..=608).contains(&x) {
            settings::launch();
            return;
        }
    }

    match TAB.get() {
        Tab::Home => click_home(h, x, y),
        Tab::Docs => docs::click_embedded(h, x, y),
        Tab::Clipboard => click_clipboard(h, x, y, POINT { x: x_px, y: y_px }),
        Tab::Timer => click_timer(h, x, y),
        Tab::System => {
            if (184..=296).contains(&y) && (316..=606).contains(&x) {
                open("ms-settings:system");
            }
        }
    }
}

const TIMER_FOOTER_TOP: i32 = 248;
const TIMER_FOOTER_BOTTOM: i32 = 280;
const TIMER_CUSTOM_TOP: i32 = 218;
const TIMER_CUSTOM_BOTTOM: i32 = 258;
const TIMER_STEPPER: (i32, i32) = (106, 228);
const TIMER_CUSTOM: (i32, i32) = (248, 370);
const MAX_CUSTOM_MINUTES: u64 = 1440;

fn parse_custom_minutes(text: &str) -> Option<u64> {
    text.parse().ok().filter(|minutes| (1..=MAX_CUSTOM_MINUTES).contains(minutes))
}

#[test]
fn typed_timer_duration_sets_the_countdown() {
    unsafe {
        // Use an already saved value so the test never writes user preferences.
        CUSTOM_MINS.set(17);
        CUSTOM_ENTRY.set(Some(String::new()));
        custom_timer_key(null_mut(), 13);
        assert!(timer_status().is_none(), "an empty field must not start the saved duration");
        custom_timer_char(null_mut(), b'1' as usize);
        custom_timer_char(null_mut(), b'7' as usize);
        assert_eq!(CUSTOM_ENTRY.with_borrow(Clone::clone).as_deref(), Some("17"));
        custom_timer_key(null_mut(), 13);
        let (label, remaining, running) = timer_status().unwrap();
        assert_eq!(label, "Custom");
        assert!(remaining == "17:00" || remaining == "16:59");
        assert!(running);
        assert!(CUSTOM_ENTRY.with_borrow(Option::is_none));
        timer_cancel_first();
    }
}

fn custom_minutes_path() -> Option<std::path::PathBuf> {
    Some(settings::data_dir()?.join("timer-minutes.txt"))
}

pub fn load_custom_minutes() {
    if let Some(minutes) = custom_minutes_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| parse_custom_minutes(text.trim()))
    {
        CUSTOM_MINS.set(minutes);
    }
}

fn remember_custom_minutes(minutes: u64) {
    if CUSTOM_MINS.replace(minutes) != minutes
        && let Some(path) = custom_minutes_path()
        && let Some(folder) = path.parent()
        && std::fs::create_dir_all(folder).is_ok()
    {
        let _ = std::fs::write(path, minutes.to_string());
    }
}

fn adjust_custom_minutes(step: i64) {
    let current = CUSTOM_ENTRY.replace(None)
        .and_then(|text| parse_custom_minutes(&text))
        .unwrap_or_else(|| CUSTOM_MINS.get());
    remember_custom_minutes((current as i64 + step).clamp(1, MAX_CUSTOM_MINUTES as i64) as u64);
}

unsafe fn start_custom_timer(h: HWND) {
    let entry = CUSTOM_ENTRY.with_borrow(Clone::clone);
    let minutes = match entry.as_deref() {
        Some(text) => match parse_custom_minutes(text) {
            Some(minutes) => minutes,
            None => {
                toast("Enter 1–1440 minutes");
                InvalidateRect(h, null(), 0);
                return;
            }
        },
        None => CUSTOM_MINS.get(),
    };
    remember_custom_minutes(minutes);
    CUSTOM_ENTRY.set(None);
    if custom_timer(&format!("/{minutes} Custom")) {
        SetTimer(CLOCK.get(), 3, 1000, None);
        toast(&format!("{minutes} minute timer started"));
    } else {
        toast("Timer limit reached");
    }
    InvalidateRect(h, null(), 0);
}

pub unsafe fn custom_timer_key(h: HWND, key: usize) {
    match key {
        13 => start_custom_timer(h),
        27 => {
            CUSTOM_ENTRY.set(None);
            InvalidateRect(h, null(), 0);
        }
        _ => {}
    }
}

pub unsafe fn custom_timer_char(h: HWND, key: usize) {
    CUSTOM_ENTRY.with_borrow_mut(|entry| {
        let Some(text) = entry else { return };
        match key {
            8 => { text.pop(); }
            48..=57 if text.len() < 4 => text.push(key as u8 as char),
            _ => {}
        }
    });
    InvalidateRect(h, null(), 0);
}

fn stopwatch_buttons(timer_active: bool, has_elapsed: bool) -> ((i32, i32), Option<(i32, i32)>) {
    match (timer_active, has_elapsed) {
        (true, true) => ((486, 600), Some((448, 480))),
        (true, false) => ((486, 600), None),
        (false, true) => ((390, 476), Some((480, 512))),
        (false, false) => ((390, 512), None),
    }
}

unsafe fn click_timer(h: HWND, x: i32, y: i32) {
    let timer_active = timer_status().is_some();
    let (watch_top, watch_bottom) = if timer_active {
        (TIMER_FOOTER_TOP, TIMER_FOOTER_BOTTOM)
    } else {
        (TIMER_CUSTOM_TOP, TIMER_CUSTOM_BOTTOM)
    };
    if (watch_top..=watch_bottom).contains(&y) {
        let ((left, right), reset) = stopwatch_buttons(timer_active, stopwatch_label() != "Stopwatch");
        if (left..=right).contains(&x) {
            stopwatch_toggle(false);
            return;
        }
        if reset.is_some_and(|(left, right)| (left..=right).contains(&x)) {
            stopwatch_toggle(true);
            return;
        }
        if (264..=350).contains(&x)&&timer_active{
            start_custom_timer(h);
            return
        }
    }
    if timer_active {
        // Circular Pause/Resume (cx=412,cy=160,r=28), Cancel (cx=472,cy=160,r=24), +5m pill (504..564,138..182)
        if (130..=190).contains(&y) {
            if (384..=440).contains(&x) {
                timer_toggle_first();
            } else if (448..=496).contains(&x) {
                timer_cancel_first();
                toast("Timer cancelled");
            } else if (504..=564).contains(&x) {
                timer_add_minutes(5);
                toast("+5 minutes added");
            }
            InvalidateRect(h, null(), 0);
        } else if (TIMER_FOOTER_TOP..=TIMER_FOOTER_BOTTOM).contains(&y) {
            let q = if (28..=94).contains(&x) {
                Some("/5 Break")
            } else if (102..=174).contains(&x) {
                Some("/15 Focus")
            } else if (182..=254).contains(&x) {
                Some("/25 Pomodoro")
            } else {
                None
            };
            if let Some(cmd) = q
                && custom_timer(cmd)
            {
                SetTimer(CLOCK.get(), 3, 1000, None);
                toast("Timer started");
                InvalidateRect(h, null(), 0);
            }
        }
        return;
    }
    if (162..=202).contains(&y) {
        let q = if (106..=228).contains(&x) {
            Some("/5 Break")
        } else if (248..=370).contains(&x) {
            Some("/15 Focus")
        } else if (390..=512).contains(&x) {
            Some("/25 Pomodoro")
        } else {
            None
        };
        if let Some(cmd) = q
            && custom_timer(cmd)
        {
            CUSTOM_ENTRY.set(None);
            SetTimer(CLOCK.get(), 3, 1000, None);
            toast("Timer started");
        }
        InvalidateRect(h, null(), 0);
        return;
    }
    // Custom Timer stepper row: [ - ] [ MM minutes ] [ + ]  [ Start ]
    if (TIMER_CUSTOM_TOP..=TIMER_CUSTOM_BOTTOM).contains(&y) {
        if (TIMER_STEPPER.0..=TIMER_STEPPER.0 + 32).contains(&x) {
            adjust_custom_minutes(-1);
            InvalidateRect(h, null(), 0);
        } else if (TIMER_STEPPER.1 - 32..=TIMER_STEPPER.1).contains(&x) {
            adjust_custom_minutes(1);
            InvalidateRect(h, null(), 0);
        } else if (TIMER_STEPPER.0..=TIMER_STEPPER.1).contains(&x) {
            CUSTOM_ENTRY.set(Some(String::new()));
            SetForegroundWindow(h);
            SetFocus(h);
            InvalidateRect(h, null(), 0);
        } else if (TIMER_CUSTOM.0..=TIMER_CUSTOM.1).contains(&x) {
            start_custom_timer(h);
        }
    }
}

unsafe fn click_clipboard(h: HWND, x: i32, y: i32, mut press: POINT) {
    // Left column: COPIED (x = 14..304)
    if (14..=304).contains(&x) {
        if (68..=92).contains(&y) {
            if (192..=236).contains(&x) {
                let msg = toggle_capture();
                toast(msg);
                InvalidateRect(h, null(), 0);
                return;
            }
            if (242..=294).contains(&x) {
                HISTORY.with_borrow_mut(History::clear_clips);
                CLIP_SCROLL.set(0);
                toast("Copied cleared");
                InvalidateRect(h, null(), 0);
                return;
            }
        }
        if y >= 96 {
            let vis_row = ((y - 96) / 32) as usize;
            if vis_row >= 4 {
                return;
            }
            let target_row = CLIP_SCROLL.get() + vis_row;
            let hit = HISTORY.with_borrow(|his| {
                his.list
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| !file(&it.value))
                    .nth(target_row)
                    .map(|(idx, it)| (idx, it.clone()))
            });
            if let Some((idx, item)) = hit {
                if (272..=296).contains(&x) {
                    HISTORY.with_borrow_mut(|his| {
                        his.list.remove(idx);
                        his.index = 0;
                    });
                    toast("Removed");
                } else if history::copy(CLOCK.get(), &item.value) {
                    toast("Copied!");
                } else {
                    toast("Clipboard busy");
                }
                InvalidateRect(h, null(), 0);
            }
        }
        return;
    }
    // Right column: SHELF (x = 316..606)
    if (316..=606).contains(&x) {
        if (68..=92).contains(&y) && (544..=596).contains(&x) {
            HISTORY.with_borrow_mut(|his| {
                his.list.retain(|it| !file(&it.value));
                his.index = 0;
            });
            SHELF_SCROLL.set(0);
            sysctrl::save_shelf();
            toast("Shelf cleared");
            InvalidateRect(h, null(), 0);
            return;
        }
        if (96..=216).contains(&y) && (328..=594).contains(&x) {
            let col = ((x - 328) / 90).clamp(0, 2) as usize;
            let row = ((y - 96) / 62).clamp(0, 1) as usize;
            let lx = (x - 328) % 90;
            let ly = (y - 96) % 62;
            let tile_idx = row * 3 + col;
            let target_row = SHELF_SCROLL.get() + tile_idx;
            let hit = HISTORY.with_borrow(|his| {
                his.list
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| file(&it.value))
                    .nth(target_row)
                    .map(|(idx, it)| (idx, it.clone()))
            });
            if let Some((idx, item)) = hit {
                // Top-right × remove corner on tile
                if lx >= 62 && ly <= 22 {
                    HISTORY.with_borrow_mut(|his| {
                        his.list.remove(idx);
                        his.index = 0;
                    });
                    sysctrl::save_shelf();
                    toast("Removed");
                    InvalidateRect(h, null(), 0);
                    return;
                }
                if let Content::Path(p) = &*item.value {
                    if !valid(p) {
                        HISTORY.with_borrow_mut(|his| {
                            his.list.remove(idx);
                            his.index = 0;
                        });
                        sysctrl::save_shelf();
                        toast("File missing — removed");
                        InvalidateRect(h, null(), 0);
                        return;
                    }
                    if ClientToScreen(h, &mut press) == 0 {
                        return;
                    }
                    DRAG.set(true);
                    let dragged = DragDetect(h, press) != 0;
                    if dragged {
                        if !crate::drag(h, p) {
                            toast("File not dropped");
                        }
                    } else {
                        let s = history::path(p).to_string_lossy().to_string();
                        open(&s);
                    }
                    DRAG.set(false);
                    InvalidateRect(h, null(), 0);
                }
            }
        }
    }
}

include!("home.rs");
const fn bgr(r: u32, g: u32, b: u32) -> u32 {
    (b << 16) | (g << 8) | r
}

const fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    (a << 24) | (r << 16) | (g << 8) | b
}

pub unsafe fn draw(h: HWND, screen_dc: HDC, rect: RECT) {
    let w = (rect.right - rect.left).max(1);
    let hh = (rect.bottom - rect.top).max(1);

    let dc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, w, hh);
    let old_bmp = SelectObject(dc, bmp);

    if crate::morph_active() && !crate::morph_is_tab_switch() {
        // Ultra-fast frame: pure black pill shell + smoothly alpha-faded cached snapshot
        let b_bg = CreateSolidBrush(settings::bgr(settings::bg()));
        FillRect(dc, &rect, b_bg);
        DeleteObject(b_bg);
        if let (Some((snap_dc, _, _, fw, fh)), Some((expanding, t))) = (MORPH_SNAP.get(), crate::morph_progress()) {
            // Never render a completely blank black panel while expanding
            let s = if expanding {
                (t / 0.72).clamp(0.0, 1.0)
            } else {
                (1.0 - t / 0.60).clamp(0.0, 1.0)
            };
            let smooth = s * s * (3.0 - 2.0 * s);
            let alpha = if expanding {
                (64.0 + smooth * 191.0).round() as u8
            } else {
                (smooth * 255.0).round() as u8
            };
            if alpha > 0 {
                let dw = w.min(fw);
                let dh = hh.min(fh);
                let sx = ((fw - dw) / 2).max(0);
                let dx = ((w - dw) / 2).max(0);
                if alpha >= 254 {
                    BitBlt(dc, dx, 0, dw, dh, snap_dc, sx, 0, SRCCOPY);
                } else {
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: alpha,
                        AlphaFormat: 0,
                    };
                    let _ = GdiAlphaBlend(dc, dx, 0, dw, dh, snap_dc, sx, 0, dw, dh, blend);
                }
            }
        }
    } else {
        draw_contents(h, dc, rect);
    }

    BitBlt(screen_dc, 0, 0, w, hh, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_bmp);
    DeleteObject(bmp);
    DeleteDC(dc);
}

unsafe fn draw_contents(h: HWND, dc: HDC, rect: RECT) {
    let dpi = desktop::dpi(h);
    let px = |v: i32| v * dpi / 96;
    let pxf = |v: f32| v * dpi as f32 / 96.0;
    let _ = (bgr(10, 132, 255), argb(255, 10, 132, 255));

    // Pure black canvas (#000000)
    let b_bg = CreateSolidBrush(settings::bgr(settings::bg()));
    FillRect(dc, &rect, b_bg);
    SetBkMode(dc, TRANSPARENT as i32);

    // Pure black & darkest grey monochrome palette
    let c_card = argb(255, 14, 14, 14);
    let c_inner = argb(255, 28, 28, 32);
    let c_inner_hot = argb(255, 36, 36, 36);
    let c_active_tab = argb(255, 36, 36, 36);
    let c_active_ring = argb(64, 255, 255, 255);
    let c_pill = argb(255, 29, 29, 32);
    let c_track = argb(255, 43, 43, 48);
    let c_white = argb(255, 236, 236, 236);
    let c_toast = argb(242, 22, 22, 22);
    let c_spec = argb(settings::number("rim",35,0,100) as u32,255,255,255);

    let c_red = argb(255, 190, 190, 190);
    let c_bat_outline = argb(115, 255, 255, 255);
    let c_bat_white = argb(255, 236, 236, 236);
    let blue=settings::visible_accent();
    let blue_argb=0xff000000|settings::bgr(settings::visible_accent());

    let aa = sysctrl::AaCanvas::new(dc);

    let rrect = |x: i32, y: i32, r_x: i32, b_y: i32, rad: f32, fill: u32, stroke: Option<u32>| {
        if let Some(a) = aa.as_ref() {
            a.fill_round_rect(pxf(x as f32), pxf(y as f32), pxf((r_x - x) as f32), pxf((b_y - y) as f32), pxf(rad), fill);
            if let Some(sc) = stroke {
                a.stroke_round_rect(pxf(x as f32) + 0.5, pxf(y as f32) + 0.5, pxf((r_x - x) as f32) - 1.0, pxf((b_y - y) as f32) - 1.0, pxf(rad), 1.0, sc);
            }
        }
    };

    // Pure black & darkest grey card sheen
    let glass = |x: i32, y: i32, r_x: i32, b_y: i32, rad: f32| {
        if let Some(a) = aa.as_ref() {
            a.fill_glass_rect(
                pxf(x as f32), pxf(y as f32),
                pxf((r_x - x) as f32), pxf((b_y - y) as f32),
                pxf(rad),
                settings::card(true),settings::card(false),Some(c_spec),
            );
        }
    };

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

    let f_icon_sm = mkfont(14, 400, &icon_face);
    let f_tab = mkfont(10, 500, &ui_face);
    let f_header = mkfont(10, 400, &ui_face);
    let f_clock_big = mkfont(36, 600, &disp_face);

    let f_hero = mkfont(24, 600, &disp_face);
    let f_card_title = mkfont(11, 600, &ui_face);
    let f_body = mkfont(12, 600, &ui_face);
    let f_sub = mkfont(11, 400, &ui_face);
    let f_sub_sm = mkfont(11, 400, &ui_face);
    let f_badge = mkfont(10, 700, &disp_face);

    let old_font = SelectObject(dc, f_body);

    // ---- Single-row inline pill tab switcher (1:1 sliding pill) ----
    rrect(13, 15, 351, 45, 15.0, argb(255, 29, 29, 32), Some(argb(26, 255, 255, 255)));
    let active_tab = TAB.get();
    let (pill_x, pill_w) = pill_position(active_tab, std::time::Instant::now());
    if let Some(a) = aa.as_ref() {
        a.fill_round_rect(pxf(pill_x), pxf(17.0), pxf(pill_w), pxf(26.0), pxf(13.0), argb(255, 51, 51, 56));
        a.stroke_round_rect(pxf(pill_x), pxf(17.0), pxf(pill_w), pxf(26.0), pxf(13.0), 1.0, argb(40, 255, 255, 255));
    }
    for (i, (tab, glyph, label, tx, ty, tw, th)) in TABS.iter().enumerate() {
        let is_active = *tab == active_tab;
        let is_hot = HOT_TAB.get() == i;
        if !is_active && is_hot && TAB_SLIDE.get().is_none() {
            rrect(*tx, *ty, tx + tw, ty + th, 14.0, argb(255, 26, 26, 30), None);
        }
        let icon_fg = if is_active { bgr(255, 255, 255) } else { bgr(162, 162, 170) };
        let text_fg = if is_active { bgr(255, 255, 255) } else { bgr(162, 162, 170) };

        SelectObject(dc, f_icon_sm);
        SetTextColor(dc, icon_fg);
        let mut r_g = RECT { left: px(*tx + 4), right: px(*tx + 20), top: px(*ty), bottom: px(ty + th) };
        let mut gw = wide(glyph);
        DrawTextW(dc, gw.as_mut_ptr(), -1, &mut r_g, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        SelectObject(dc, f_tab);
        SetTextColor(dc, text_fg);
        let mut r_l = RECT { left: px(*tx + 18), right: px(tx + tw - 2), top: px(*ty), bottom: px(ty + th) };
        let mut lw = wide(label);
        DrawTextW(dc, lw.as_mut_ptr(), -1, &mut r_l, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    // ---- Header right: concise status + Apple battery ----
    let mut parts=vec![settings::date()];
    if settings::yes("header"){parts.push(settings::time());}
    if let Some((pct,_))=battery_info(){parts.push(format!("{pct}%"))}
    let header_status=parts.into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>().join("  ·  ");
    SelectObject(dc, f_header);
    SetTextColor(dc, if settings::text_color()==0xffffff{0xb6b4b2}else{0x151515});
    let mut r_hs = RECT { left: px(354), right: px(498), top: px(14), bottom: px(46) };
    let mut hsw = wide(&header_status);
    DrawTextW(dc, hsw.as_mut_ptr(), -1, &mut r_hs, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

    if let Some((pct, charging)) = battery_info()
        && let Some(a) = aa.as_ref()
    {
        let show_bolt = charging && pct < 100;
        // Clean Apple white battery icon (crisp Fluent/MDL2 bolt while charging below 100%)
        a.stroke_round_rect(pxf(503.0), pxf(24.0), pxf(20.0), pxf(12.0), pxf(3.2), 1.0, c_bat_outline);
        let fill_w = (15.5 * (pct as f32) / 100.0).max(2.5);
        let fill_c = if charging { argb(255, 100, 224, 157) } else if pct <= 15 { c_red } else { c_bat_white };
        if charging {
            a.fill_round_rect(pxf(500.0), pxf(21.0), pxf(27.0), pxf(18.0), pxf(8.0), argb(40, 77, 222, 146));
        }
        a.fill_round_rect(pxf(505.2), pxf(26.2), pxf(fill_w), pxf(7.6), pxf(1.8), fill_c);
        a.fill_round_rect(pxf(523.8), pxf(27.5), pxf(2.2), pxf(5.0), pxf(1.0), c_bat_outline);
        if show_bolt {
            let f_bolt = CreateFontW(
                -px(11), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0,
                icon_face.as_ptr(),
            );
            let ob = SelectObject(dc, f_bolt);
            SetTextColor(dc, bgr(20, 20, 22));
            let mut rb = RECT { left: px(503), right: px(523), top: px(23), bottom: px(37) };
            let mut bw = wide("\u{E945}");
            DrawTextW(dc, bw.as_mut_ptr(), -1, &mut rb, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, ob);
            DeleteObject(f_bolt);
        }
    }

    rrect(534, 14, 606, 46, 16.0, c_pill, None);

    SelectObject(dc, f_icon_sm);
    SetTextColor(dc, if PINNED.get() { blue } else { bgr(230, 230, 238) });
    let mut r_pin = RECT { left: px(536), right: px(570), top: px(14), bottom: px(46) };
    let mut pinw = wide("\u{E840}");
    DrawTextW(dc, pinw.as_mut_ptr(), -1, &mut r_pin, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    SetTextColor(dc, bgr(230, 230, 238));
    let mut r_set = RECT { left: px(570), right: px(604), top: px(14), bottom: px(46) };
    let mut setw = wide("\u{E713}");
    DrawTextW(dc, setw.as_mut_ptr(), -1, &mut r_set, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // ---- Active tab body ----
    let _ = c_card;
    match active_tab {
        Tab::Docs=>docs::draw_embedded(h,dc,aa.as_ref()),
        Tab::Home=>draw_home(dc,dpi,aa.as_ref(),&glass,blue_argb,c_track,c_white),
        Tab::Clipboard => {
            let (clip_total, shelf_total) = HISTORY.with_borrow(|his| {
                (
                    his.list.iter().filter(|it| !file(&it.value)).count(),
                    his.list.iter().filter(|it| file(&it.value)).count(),
                )
            });

            glass(14, 60, 304, 224, 11.0);
            SelectObject(dc, f_card_title);
            SetTextColor(dc, bgr(185, 185, 185));
            let mut r_cl = RECT { left: px(28), right: px(184), top: px(70), bottom: px(92) };
            let mut clw = wide(&format!("COPIED  ·  {clip_total}"));
            DrawTextW(dc, clw.as_mut_ptr(), -1, &mut r_cl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            let cap_on = CAPTURE.get();
            rrect(192, 70, 236, 90, 10.0, if cap_on { c_active_tab } else { c_inner }, cap_on.then_some(c_active_ring));
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, if cap_on { blue } else { bgr(178, 178, 190) });
            let mut r_cap = RECT { left: px(192), right: px(236), top: px(70), bottom: px(90) };
            let mut capw = wide(if cap_on { "●  On" } else { "Off" });
            DrawTextW(dc, capw.as_mut_ptr(), -1, &mut r_cap, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            rrect(242, 70, 294, 90, 10.0, c_inner, None);
            SetTextColor(dc, bgr(206, 206, 214));
            let mut r_cc = RECT { left: px(242), right: px(294), top: px(70), bottom: px(90) };
            let mut ccw = wide("Clear");
            DrawTextW(dc, ccw.as_mut_ptr(), -1, &mut r_cc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            glass(316, 60, 606, 224, 11.0);
            SelectObject(dc, f_card_title);
            SetTextColor(dc, bgr(185, 185, 185));
            let mut r_sl = RECT { left: px(330), right: px(530), top: px(70), bottom: px(92) };
            let mut slw = wide(&format!("SHELF  ·  {shelf_total}"));
            DrawTextW(dc, slw.as_mut_ptr(), -1, &mut r_sl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            r_sl.right=px(534); SelectObject(dc,f_sub_sm); DrawTextW(dc,wide("Drag to share").as_mut_ptr(),-1,&mut r_sl,DT_RIGHT|DT_VCENTER|DT_SINGLELINE);
            rrect(544, 70, 596, 90, 10.0, c_inner, None);
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, bgr(206, 206, 214));
            let mut r_sc = RECT { left: px(544), right: px(596), top: px(70), bottom: px(90) };
            let mut scw = wide("Clear");
            DrawTextW(dc, scw.as_mut_ptr(), -1, &mut r_sc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let hot_cr = HOT_COL_ROW.get();
            HISTORY.with_borrow(|his| {
                let c_skip = CLIP_SCROLL.get().min(clip_total.saturating_sub(4));
                CLIP_SCROLL.set(c_skip);
                let clips: Vec<_> = his.list.iter().filter(|it| !file(&it.value)).skip(c_skip).take(4).collect();
                if clips.is_empty() {
                    SelectObject(dc, f_sub_sm);
                    SetTextColor(dc, bgr(185, 185, 185));
                    let mut r = RECT { left: px(28), right: px(290), top: px(150), bottom: px(226) };
                    let mut w = wide(if cap_on { "Copy text or an image\nto see it here." } else { "Toggle 'On' above to\nsave copied items." });
                    DrawTextW(dc, w.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_WORDBREAK);
                } else {
                    for (i, item) in clips.iter().enumerate() {
                        let y0 = 96 + i as i32 * 32;
                        rrect(26, y0, 294, y0 + 26, 10.0, if hot_cr == (0, i) { c_inner_hot } else { c_inner }, Some(0x21ffffff));
                        SelectObject(dc, f_sub_sm);
                        SetTextColor(dc, bgr(238, 238, 244));
                        let mut r = RECT { left: px(50), right: px(235), top: px(y0), bottom: px(y0 + 26) };
                        let title=item.value.title();
                        let glyph=match &*item.value{Content::Image(_)=>"\u{EB9F}",_ if title.starts_with("http")=>"\u{E71B}",_ if title.contains('=')=>"\u{E943}",_=>"\u{E8E4}"};
                        SelectObject(dc,f_icon_sm);SetTextColor(dc,0xd5b99c);
                        let mut icon=RECT{left:px(28),right:px(49),..r};
                        DrawTextW(dc,wide(glyph).as_mut_ptr(),-1,&mut icon,DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                        SelectObject(dc,f_sub);SetTextColor(dc,0xf4eeee);
                        let mut tw=wide(&title);
                        DrawTextW(dc, tw.as_mut_ptr(), -1, &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        SetTextColor(dc, bgr(185, 185, 185));
                        let mut rx = RECT { left: px(236), right: px(292), top: px(y0), bottom: px(y0 + 26) };
                        let mut xw = if hot_cr==(0,i){rx.left=px(272);wide("×")}else{wide(&format!("{}m ago",item.created.elapsed().as_secs()/60))};
                        DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                }

                let s_skip = SHELF_SCROLL.get().min(shelf_total.saturating_sub(6));
                SHELF_SCROLL.set(s_skip);
                let files: Vec<_> = his.list.iter().filter(|it| file(&it.value)).skip(s_skip).take(6).collect();
                { // Large Icon View: 3 columns × 2 rows (filled icons + subtle dashed '+' slots)
                    for i in 0..6 {
                        let col = (i % 3) as i32;
                        let row = (i / 3) as i32;
                        let tx = 328 + col * 90;
                        let ty = 96 + row * 62;
                        if let Some(item) = files.get(i) {
                            let is_hot = hot_cr == (1, i);
                            rrect(tx, ty, tx + 82, ty + 55, 12.0, if is_hot { c_inner_hot } else { c_inner }, Some(if is_hot{0x55ffffff}else{0x21ffffff}));

                            if let Content::Path(p) = &*item.value {
                                let full = history::path(p);
                                if !sysctrl::draw_shell_icon(dc, &full, px(tx + 29), px(ty + 8), px(24)) {
                                    let badge = ext_badge(p);
                                    if let Some(a) = aa.as_ref() {
                                        a.fill_round_rect(pxf((tx + 17) as f32), pxf((ty + 6) as f32), pxf(48.0), pxf(18.0), pxf(12.0), argb(255, 34, 34, 34));
                                    }
                                    SelectObject(dc, f_badge);
                                    SetTextColor(dc, bgr(230, 230, 230));
                                    let mut rb = RECT { left: px(tx + 17), right: px(tx + 65), top: px(ty + 14), bottom: px(ty + 32) };
                                    let mut bw = wide(&badge);
                                    DrawTextW(dc, bw.as_mut_ptr(), -1, &mut rb, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                                }
                            }
                            if is_hot {
                                SelectObject(dc, f_sub_sm);
                                SetTextColor(dc, bgr(200, 200, 212));
                                let mut rx = RECT { left: px(tx + 62), right: px(tx + 80), top: px(ty + 2), bottom: px(ty + 20) };
                                let mut xw = wide("\u{00D7}");
                                DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            }
                            SelectObject(dc, f_sub_sm);
                            SetTextColor(dc, bgr(220, 220, 230));
                            let mut rn = RECT { left: px(tx + 4), right: px(tx + 78), top: px(ty + 34), bottom: px(ty + 53) };
                            let mut nw = wide(&item.value.title());
                            DrawTextW(dc, nw.as_mut_ptr(), -1, &mut rn, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        } else {
                            // Subtle empty drop slot (1:1 mockup_03 style)
                            if let Some(a) = aa.as_ref() {
                                a.stroke_round_rect(pxf(tx as f32), pxf(ty as f32), pxf(82.0), pxf(55.0), pxf(12.0), 1.0, argb(34, 255, 255, 255));
                            }
                            SelectObject(dc, f_hero);
                            SetTextColor(dc, bgr(72, 72, 78));
                            let mut rp = RECT { left: px(tx), right: px(tx + 82), top: px(ty), bottom: px(ty + 55) };
                            let mut pw = wide("+");
                            DrawTextW(dc, pw.as_mut_ptr(), -1, &mut rp, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        }
                    }
                }
            });
            if let Some(idx) = IMAGE_PREVIEW.get() {
                HISTORY.with_borrow(|his| {
                    if let Some(item) = his.list.get(idx)
                        && let Content::Image(b) = &*item.value
                    {
                        rrect(14, 54, 626, 232, 16.0, argb(255, 8, 8, 10), Some(argb(40, 255, 255, 255)));
                        let preview_rect = RECT { left: px(22), top: px(62), right: px(618), bottom: px(208) };
                        history::preview(dc, b, preview_rect);
                        SelectObject(dc, f_sub_sm);
                        SetTextColor(dc, bgr(165, 165, 174));
                        let mut rc = RECT { left: px(22), right: px(618), top: px(208), bottom: px(230) };
                        let mut cw = wide("Space or click to close");
                        DrawTextW(dc, cw.as_mut_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                });
            }
        }
        Tab::Timer => {
            let timer = timer_status();
            glass(20,60,600,if timer.is_some(){232}else{272},16.0);
            let (top,bottom)=if timer.is_some(){(TIMER_FOOTER_TOP,TIMER_FOOTER_BOTTOM)}else{(TIMER_CUSTOM_TOP,TIMER_CUSTOM_BOTTOM)};
            let icon_label = |mut bounds: RECT, icon: &str, label: &str, font: HFONT, icon_color: u32| {
                const FLAGS: u32 = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
                let mut glyph = wide(icon);
                let mut text = wide(label);
                let icon_width = px(17);
                let gap = px(5);
                let mut measured = RECT::default();
                SelectObject(dc, font);
                DrawTextW(dc, text.as_mut_ptr(), -1, &mut measured, DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT);
                let left = bounds.left + px(5);
                let right = bounds.right - px(5);
                let text_width = (measured.right - measured.left).min((right - left - icon_width - gap).max(0));
                let x = left + (right - left - icon_width - if label.is_empty() { 0 } else { gap + text_width }).max(0) / 2;
                let mut icon_bounds = RECT { left: x, right: x + icon_width, ..bounds };
                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, icon_color);
                DrawTextW(dc, glyph.as_mut_ptr(), -1, &mut icon_bounds, FLAGS | DT_CENTER);
                if !label.is_empty() {
                    SelectObject(dc, font);
                    SetTextColor(dc, bgr(245, 245, 248));
                    bounds.left = icon_bounds.right + gap;
                    bounds.right = right;
                    DrawTextW(dc, text.as_mut_ptr(), -1, &mut bounds, FLAGS | DT_LEFT | DT_END_ELLIPSIS);
                }
            };
            let timer_icon = bgr(174, 174, 182);
            let timer_surface = argb(255, 28, 28, 30);
            let timer_action = bgr(255, 180, 103);
            let button=|l:i32,r:i32,icon:&str,label:&str|{
                rrect(l,top,r,bottom,13.,timer_surface,None);
                let bounds=RECT{left:px(l),right:px(r),top:px(top),bottom:px(bottom)};
                icon_label(bounds,icon,label,f_sub,timer_icon);
            };
            let watch=stopwatch_label();
            let ((left, right), reset) = stopwatch_buttons(timer.is_some(), watch != "Stopwatch");
            let (watch_icon, watch_text) = if let Some(elapsed) = watch.strip_prefix("Pause ") {
                ("\u{E769}", elapsed)
            } else if let Some(elapsed) = watch.strip_prefix("Start ") {
                ("\u{E768}", elapsed)
            } else {
                ("\u{E916}", watch.as_str())
            };
            button(left,right,watch_icon,watch_text);
            if let Some((left,right))=reset{button(left,right,"\u{E72C}","");}
            if timer.is_some(){button(264,350,"\u{E768}",&format!("{} min",CUSTOM_MINS.get()));}
            if let Some((label, left_str, running)) = timer {
                let ring_col = if running { argb(255, 255, 181, 78) } else { argb(255, 156, 156, 164) };
                let sweep=(360.0*countdown_fraction()).clamp(0.5,359.5);
                if let Some(a) = aa.as_ref() {
                    let center = (pxf(128.0), pxf(160.0));
                    let radius = pxf(58.0);
                    let progress = (-90.0, sweep);
                    a.stroke_round_arc(center, radius, (0.0, 359.5), pxf(6.0), argb(255, 49, 44, 39));
                    if running {
                        for (width, opacity) in [(29.0, 3), (24.0, 4), (20.0, 6), (16.0, 9), (12.0, 15), (9.0, 22)] {
                            a.stroke_round_arc(center, radius, progress, pxf(width), argb(opacity, 255, 145, 45));
                        }
                    }
                    a.stroke_round_arc(center, radius, progress, pxf(6.0), ring_col);
                    for (radius, opacity) in [(35.0, 4), (32.0, 7), (29.5, 12)] {
                        a.fill_circle(pxf(412.0), pxf(160.0), pxf(radius), argb(opacity, 255, 145, 45));
                    }
                    a.fill_glass_rect(pxf(384.0), pxf(132.0), pxf(56.0), pxf(56.0), pxf(28.0),
                        argb(255, 66, 45, 28), argb(255, 42, 30, 22), Some(argb(100, 255, 169, 82)));
                    a.fill_glass_rect(pxf(450.0), pxf(138.0), pxf(44.0), pxf(44.0), pxf(22.0),
                        argb(255, 40, 40, 43), argb(255, 31, 31, 34), Some(argb(28, 255, 255, 255)));
                }

                // Centered time & label inside ring
                SelectObject(dc, f_hero);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rt = RECT { left: px(64), right: px(192), top: px(136), bottom: px(168) };
                let mut tw = wide(&left_str);
                DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub_sm);
                SetTextColor(dc, bgr(165, 165, 174));
                let mut rs = RECT { left: px(72), right: px(184), top: px(166), bottom: px(188) };
                let mut sw = wide(if label.is_empty() { if running { "Focus" } else { "Paused" } } else { &label });
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

                // Pause/Resume glyph
                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, timer_action);
                let mut rp = RECT { left: px(384), right: px(440), top: px(132), bottom: px(188) };
                let mut pw = wide(if running { "\u{E769}" } else { "\u{E768}" });
                DrawTextW(dc, pw.as_mut_ptr(), -1, &mut rp, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // Cancel glyph
                SetTextColor(dc, bgr(220, 220, 228));
                let mut rx = RECT { left: px(450), right: px(494), top: px(138), bottom: px(182) };
                let mut xw = wide("\u{E711}");
                DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // +5m pill
                rrect(504, 138, 564, 182, 22.0, argb(255, 42, 34, 27), Some(argb(65, 255, 169, 82)));
                SelectObject(dc, f_body);
                SetTextColor(dc, timer_action);
                let mut r5 = RECT { left: px(504), right: px(564), top: px(138), bottom: px(182) };
                let mut w5 = wide("+5m");
                DrawTextW(dc, w5.as_mut_ptr(), -1, &mut r5, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // Bottom quick-start pills
                for (l, r_x, txt) in [(28, 94, "5 min"), (102, 174, "15 min"), (182, 254, "25 min")] {
                    rrect(l, TIMER_FOOTER_TOP, r_x, TIMER_FOOTER_BOTTOM, 16.0, c_inner, Some(argb(24, 255, 255, 255)));
                    SelectObject(dc, f_sub);
                    SetTextColor(dc, bgr(220, 220, 228));
                    let mut rb = RECT { left: px(l), right: px(r_x), top: px(TIMER_FOOTER_TOP), bottom: px(TIMER_FOOTER_BOTTOM) };
                    let mut bw = wide(txt);
                    DrawTextW(dc, bw.as_mut_ptr(), -1, &mut rb, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
            } else {
                SelectObject(dc, f_hero);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rt = RECT { left: px(28), right: px(592), top: px(84), bottom: px(124) };
                let mut tw = wide("No active timers");
                DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub);
                SetTextColor(dc, bgr(185, 185, 185));
                let mut rs = RECT { left: px(28), right: px(592), top: px(126), bottom: px(148) };
                let mut sw = wide(if editing_custom_timer() {
                    "Type 1–1440 minutes, then press Enter"
                } else {
                    "Pick a preset or click the duration to type"
                });
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                for (i, txt) in ["5 minutes", "15 minutes", "25 minutes"].into_iter().enumerate() {
                    let bx = 106 + i as i32 * 142;
                    rrect(bx, 162, bx + 122, 202, 13.0, timer_surface, None);
                    let bounds = RECT { left: px(bx), right: px(bx + 122), top: px(162), bottom: px(202) };
                    icon_label(bounds, "\u{E916}", txt, f_body, timer_icon);
                }

                // Custom timer stepper row: [ - ] [ MM minutes ] [ + ]  [ Start ]
                rrect(TIMER_STEPPER.0, TIMER_CUSTOM_TOP, TIMER_STEPPER.1, TIMER_CUSTOM_BOTTOM, 13.0, timer_surface, None);
                SelectObject(dc, f_body);
                SetTextColor(dc, bgr(220, 220, 232));
                let mut rm = RECT { left: px(TIMER_STEPPER.0), right: px(TIMER_STEPPER.0 + 32), top: px(TIMER_CUSTOM_TOP), bottom: px(TIMER_CUSTOM_BOTTOM) };
                let mut mw = wide("\u{2212}");
                DrawTextW(dc, mw.as_mut_ptr(), -1, &mut rm, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SetTextColor(dc, bgr(255, 255, 255));
                let mut rv = RECT { left: px(TIMER_STEPPER.0 + 32), right: px(TIMER_STEPPER.1 - 32), top: px(TIMER_CUSTOM_TOP), bottom: px(TIMER_CUSTOM_BOTTOM) };
                let value = CUSTOM_ENTRY.with_borrow(|entry| match entry {
                    Some(text) if text.is_empty() => "—".into(),
                    Some(text) => text.clone(),
                    None => format!("{} min", CUSTOM_MINS.get()),
                });
                let mut vw = wide(&value);
                DrawTextW(dc, vw.as_mut_ptr(), -1, &mut rv, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SetTextColor(dc, bgr(220, 220, 232));
                let mut rp = RECT { left: px(TIMER_STEPPER.1 - 32), right: px(TIMER_STEPPER.1), top: px(TIMER_CUSTOM_TOP), bottom: px(TIMER_CUSTOM_BOTTOM) };
                let mut pw = wide("+");
                DrawTextW(dc, pw.as_mut_ptr(), -1, &mut rp, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                rrect(TIMER_CUSTOM.0, TIMER_CUSTOM_TOP, TIMER_CUSTOM.1, TIMER_CUSTOM_BOTTOM, 13.0, argb(255, 50, 36, 24), None);
                let bounds = RECT { left: px(TIMER_CUSTOM.0), right: px(TIMER_CUSTOM.1), top: px(TIMER_CUSTOM_TOP), bottom: px(TIMER_CUSTOM_BOTTOM) };
                icon_label(bounds, "\u{E768}", "Start Custom", f_body, timer_action);
            }

            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, bgr(185, 185, 185));

        }
        Tab::System => {
            let m = sysctrl::system_snapshot();
            // 2×2 aesthetic dark black glass metric cards with progress bars & tinted icons
            let draw_metric = |lx: i32, ty: i32, rx: i32, by: i32, glyph: &str, _badge_bg: u32, icon_fg: u32, label: &str, val: &str, sub: &str, bar_pct: Option<(i32, u32)>| {
                glass(lx, ty, rx, by, 16.0);

                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, icon_fg);
                let mut ri = RECT { left: px(lx + 16), right: px(lx + 30), top: px(ty + 16), bottom: px(ty + 30) };
                let mut iw = wide(glyph);
                DrawTextW(dc, iw.as_mut_ptr(), -1, &mut ri, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_card_title);
                SetTextColor(dc, bgr(185, 185, 185));
                let mut rl = RECT { left: px(lx + 34), right: px(rx - 14), top: px(ty + 15), bottom: px(ty + 33) };
                let mut lw = wide(label);
                DrawTextW(dc, lw.as_mut_ptr(), -1, &mut rl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub_sm);
                SetTextColor(dc, bgr(185, 185, 185));
                let mut rs = RECT { left: px(lx + 56), right: px(rx - 14), top: px(ty + 67), bottom: px(ty + 83) };
                let mut sw = wide(sub);
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

                SelectObject(dc, f_hero);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rv = RECT { left: px(lx + 16), right: px(rx - 16), top: px(ty + 34), bottom: px(ty + 64) };
                let mut vw = wide(val);
                DrawTextW(dc, vw.as_mut_ptr(), -1, &mut rv, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

                if let Some((pct, fill_c)) = bar_pct
                    && let Some(a) = aa.as_ref()
                {
                    let bw = (rx - lx - 32) as f32;
                    a.fill_round_rect(pxf((lx + 16) as f32), pxf((by - 20) as f32), pxf(bw), pxf(6.0), pxf(3.0), c_track);
                    let fw = (bw * pct.clamp(0, 100) as f32 / 100.0).max(6.0);
                    a.fill_round_rect(pxf((lx + 16) as f32), pxf((by - 20) as f32), pxf(fw), pxf(6.0), pxf(3.0), fill_c);
                }
            };

            draw_metric(
                14, 60, 304, 174, "\u{E950}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "MEMORY", &format!("{}%", m.ram_pct),
                &format!("{:.1} / {:.1} GB used", m.ram_used_gb, m.ram_total_gb),
                Some((m.ram_pct as i32, blue_argb)),
            );

            draw_metric(
                316, 60, 606, 174, "\u{EDA2}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "STORAGE  C:", &format!("{:.0} GB free", m.disk_free_gb),
                &format!("{}% used of {:.0} GB", m.disk_used_pct, m.disk_total_gb),
                Some((m.disk_used_pct as i32, argb(255, 180, 180, 180))),
            );

            let (b_val, b_sub, b_bar) = if let Some(bp) = m.battery_pct {
                let c = if m.charging { argb(255, 100, 224, 157) } else if bp <= 15 { c_red } else { c_bat_white };
                (format!("{bp}%"), if m.charging { "Charging · Plugged in" } else { "On battery" }, Some((bp as i32, c)))
            } else {
                ("AC Power".into(), "Desktop / No battery", None)
            };
            draw_metric(
                14, 186, 304, 302, "\u{E83E}",
                argb(255, 32, 32, 32), bgr(236, 236, 236),
                "BATTERY", &b_val, b_sub, b_bar,
            );

            let (down, up, hist) = sysctrl::net_snapshot();
            draw_metric(
                316, 186, 606, 302, "\u{E774}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "NETWORK", &sysctrl::format_rate(down + up),
                &format!("\u{2193} {}  \u{00B7}  \u{2191} {}", sysctrl::format_rate(down), sysctrl::format_rate(up)),
                None,
            );
            // Sparkline inside the bottom of the Network card
            let (gx0, gx1, gy0, gy1) = (px(332), px(590), px(258), px(290));
            let base_pen = CreatePen(PS_SOLID as i32, 1, bgr(52, 52, 56));
            let op0 = SelectObject(dc, base_pen);
            MoveToEx(dc, gx0, gy1, null_mut());
            LineTo(dc, gx1, gy1);
            SelectObject(dc, op0);
            DeleteObject(base_pen);
            if hist.len() >= 2 {
                let max_v = hist.iter().copied().fold(50.0_f32, f32::max);
                let step = (gx1 - gx0) as f32 / (hist.len() - 1) as f32;
                let mut pts: Vec<POINT> = Vec::with_capacity(hist.len() + 2);
                for (i, &val) in hist.iter().enumerate() {
                    let x = gx0 + (i as f32 * step).round() as i32;
                    let y = gy1 - ((val / max_v).clamp(0.0, 1.0) * (gy1 - gy0) as f32).round() as i32;
                    pts.push(POINT { x, y });
                }
                // Subtle filled area under the sparkline (mockup 6 style)
                let mut area_pts = pts.clone();
                area_pts.push(POINT { x: gx1, y: gy1 });
                area_pts.push(POINT { x: gx0, y: gy1 });
                let abr = CreateSolidBrush(bgr(23, 51, 44));
                let ob = SelectObject(dc, abr);
                let onp = SelectObject(dc, GetStockObject(NULL_PEN));
                Polygon(dc, area_pts.as_ptr(), area_pts.len() as i32);
                SelectObject(dc, ob);
                SelectObject(dc, onp);
                DeleteObject(abr);

                let line_pen = CreatePen(PS_SOLID as i32, (2 * dpi / 96).max(1), bgr(106, 227, 176));
                let opl = SelectObject(dc, line_pen);
                Polyline(dc, pts.as_ptr(), pts.len() as i32);
                SelectObject(dc, opl);
                DeleteObject(line_pen);
            }
        }
    }

    if let Some(msg) = current_toast() {
        rrect(214, panel_height()-32, 406, panel_height()-8, 12.0, c_toast, Some(c_active_ring));
        SelectObject(dc, f_sub_sm);
        SetTextColor(dc, bgr(236, 244, 255));
        let mut r_to = RECT { left: px(220), right: px(400), top: px(panel_height()-32), bottom: px(panel_height()-8) };
        let mut tow = wide(&msg);
        DrawTextW(dc, tow.as_mut_ptr(), -1, &mut r_to, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    SelectObject(dc, old_font);
    for obj in [
        f_icon_sm as HGDIOBJ, f_tab as HGDIOBJ, f_header as HGDIOBJ, f_clock_big as HGDIOBJ,
        f_hero as HGDIOBJ, f_card_title as HGDIOBJ, f_body as HGDIOBJ,
        f_sub as HGDIOBJ, f_sub_sm as HGDIOBJ, f_badge as HGDIOBJ, b_bg as HGDIOBJ,
    ] {
        DeleteObject(obj);
    }
}

unsafe fn draw_aa_slider(
    aa: Option<&sysctrl::AaCanvas>,
    x: f32, y: f32, w: f32, h: f32, pct: i32,
    c_track: u32, c_fill: u32, c_knob: u32,
) {
    let Some(a) = aa else { return };
    let r = h / 2.0;
    a.fill_round_rect(x, y, w, h, r, c_track);
    let fill = (w * pct.clamp(0, 100) as f32 / 100.0).max(h);
    a.fill_round_rect(x, y, fill, h, r, c_fill);
    let kx = (x + fill).clamp(x + r, x + w - r);
    a.fill_circle(kx, y + r, h * 0.8, c_knob);
}

#[test]
fn tabs_hit_test() {
    assert_eq!(tab_at(35, 30), 0); // Home
    assert_eq!(tab_at(105, 30), 1); // Clipboard
    assert_eq!(tab_at(170, 30), 2); // Docs
    assert_eq!(tab_at(230, 30), 3); // Timer
    assert_eq!(tab_at(310, 30), 4); // System
    assert_eq!(tab_at(450, 30), usize::MAX);
}

#[test]
fn tab_slide_retargets_from_its_current_position() {
    use std::time::{Duration, Instant};

    let start = Instant::now();
    TAB_SLIDE.set(Some(TabSlide {
        from: tab_position(Tab::Home),
        to: tab_position(Tab::Clipboard),
        start,
        duration: 0.25,
    }));
    let retarget = start + Duration::from_millis(125);
    let current = pill_position(Tab::Clipboard, retarget);
    assert!(current.0 > tab_position(Tab::Home).0);
    assert!(current.0 < tab_position(Tab::Clipboard).0);
    TAB_SLIDE.set(Some(TabSlide {
        from: current,
        to: tab_position(Tab::System),
        start: retarget,
        duration: 0.25,
    }));
    assert_eq!(pill_position(Tab::System, retarget), current);
    assert_eq!(
        pill_position(Tab::System, retarget + Duration::from_millis(250)),
        tab_position(Tab::System)
    );
    TAB_SLIDE.set(None);
}



#[test]
fn preview_frames(){unsafe{
    OPEN.set(true);
    for tab in [Tab::Home,Tab::Clipboard,Tab::Docs,Tab::Timer,Tab::System]{
        TAB.set(tab);
        if tab==Tab::Timer{custom_timer("/15 Focus Session");}
        prepare_morph_snapshot(null_mut());
        let (dc,bmp,old,w,h)=MORPH_SNAP.get().unwrap();
        SelectObject(dc,old);
        let mut info=BITMAPINFO::default();
        info.bmiHeader.biSize=std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth=w;info.bmiHeader.biHeight=-h;info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;
        let mut pixels=vec![0u8;(w*h*4) as usize];
        assert_eq!(GetDIBits(dc,bmp,0,h as u32,pixels.as_mut_ptr().cast(),&mut info,DIB_RGB_COLORS),h);
        for p in pixels.chunks_exact_mut(4){p.swap(0,2);p[3]=255;}
        let mut png=png::Encoder::new(std::fs::File::create(format!("target/frame{}.png",tab as usize)).unwrap(),w as u32,h as u32);
        png.set_color(png::ColorType::Rgba);png.write_header().unwrap().write_image_data(&pixels).unwrap();
        release_morph_snapshot();
    }
    OPEN.set(false);timer_cancel_first();
}}
