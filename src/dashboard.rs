use super::*;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

pub const PANEL_W: i32 = 620;
pub fn panel_height()->i32 {match TAB.get(){Tab::Home=>200,Tab::Clipboard if IMAGE_PREVIEW.with_borrow(Option::is_some)=>388,Tab::Clipboard=>288,Tab::Timer=>222,Tab::Docs=>254,Tab::System if MEMORY_OPEN.get()=>316,_=>222}}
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
    static TIMER_LABEL: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    static EDIT_TIMER_LABEL: Cell<bool> = const { Cell::new(false) };
    static VOL_PCT: Cell<i32> = const { Cell::new(75) };
    static VOL_MUTED: Cell<bool> = const { Cell::new(false) };
    static SLIDER_DRAG: Cell<DragSlider> = const { Cell::new(DragSlider::None) };
    static LAST_SLIDER_PAINT: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    static TOAST: RefCell<Option<(String, std::time::Instant)>> = const { RefCell::new(None) };
    static MORPH_SNAP: Cell<Option<(HDC, HBITMAP, HGDIOBJ, i32, i32)>> = const { Cell::new(None) };
    static IMAGE_PREVIEW: RefCell<Option<std::rc::Rc<Content>>> = const { RefCell::new(None) };
    static PREVIEW_CACHE: RefCell<Option<(history::StoredImage, Vec<u8>)>> = const { RefCell::new(None) };
    static THUMB_CACHE: RefCell<Vec<(history::StoredImage, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
    static CLIP_QUERY: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    static CLIP_SEARCH: Cell<bool> = const { Cell::new(false) };
    static PAUSE_MENU: Cell<bool> = const { Cell::new(false) };
    static PAUSE_CHOICE: Cell<Option<usize>> = const { Cell::new(None) };
    static ITEM_MENU: RefCell<Option<ItemMenu>> = const { RefCell::new(None) };
    static MEMORY_OPEN: Cell<bool> = const { Cell::new(false) };
    static MEMORY_ROWS: RefCell<Option<Vec<sysctrl::MemoryApp>>> = const { RefCell::new(None) };
    static MEMORY_SCAN: RefCell<Option<std::sync::mpsc::Receiver<Vec<sysctrl::MemoryApp>>>> = const { RefCell::new(None) };
}

fn request_memory_scan() {
    if MEMORY_SCAN.with_borrow(Option::is_none) {
        let (send, receive) = std::sync::mpsc::channel();
        MEMORY_SCAN.set(Some(receive));
        std::thread::spawn(move || { let _ = send.send(sysctrl::top_memory_apps()); });
    }
}

pub unsafe fn memory_tick(tick: u32) {
    if !active() || !MEMORY_OPEN.get() {
        return;
    }
    match MEMORY_SCAN.with_borrow(|scan| scan.as_ref().map(|scan| scan.try_recv())) {
        Some(Ok(rows)) => {
            MEMORY_SCAN.set(None);
            MEMORY_ROWS.set(Some(rows));
            InvalidateRect(PANEL.get(), null(), 0);
        }
        Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => MEMORY_SCAN.set(None),
        _ => {}
    }
    if tick % 40 == 0 {
        request_memory_scan();
    }
}

pub unsafe fn close_memory_view() -> bool {
    if !MEMORY_OPEN.replace(false) {
        return false;
    }
    MEMORY_ROWS.set(None);
    MEMORY_SCAN.set(None);
    layout(PANEL.get(), false);
    InvalidateRect(PANEL.get(), null(), 0);
    true
}

struct ItemMenu {
    item: history::Item,
    shelf: bool,
    left: i32,
    top: i32,
    selected: Option<usize>,
}

impl ItemMenu {
    const WIDTH: i32 = 164;
    const ROW: i32 = 28;
    const INSET: i32 = 5;

    fn option_count(&self) -> usize {
        if self.shelf { 3 } else { 2 }
    }

    fn options(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        [
            ("\u{E8C8}", if self.shelf {"Copy file"} else {"Copy"}),
            if self.item.pin { ("\u{E77A}", "Unpin") } else { ("\u{E718}", "Pin to top") },
            ("\u{E838}", "Open in Explorer"),
        ].into_iter().take(self.option_count())
    }

    fn height(&self) -> i32 {
        Self::INSET * 2 + Self::ROW * self.option_count() as i32
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let top = self.top + Self::INSET;
        if (self.left+Self::INSET..self.left+Self::WIDTH-Self::INSET).contains(&x)
            && (top..top+Self::ROW*self.option_count() as i32).contains(&y)
        {
            Some(((y-top)/Self::ROW) as usize)
        } else {
            None
        }
    }
}

const PAUSE_MINUTES: [u64; 4] = [5, 15, 30, 60];
const PAUSE_OPTIONS: [(i32, i32); 4] = [(120, 125), (201, 125), (120, 156), (201, 156)];

fn pause_choice_at(x: i32, y: i32) -> Option<usize> {
    PAUSE_OPTIONS.iter().position(|&(left, top)| {
        (left..left+75).contains(&x) && (top..top+27).contains(&y)
    })
}

unsafe fn finish_pause_menu(h: HWND, choice: Option<usize>) {
    PAUSE_MENU.set(false);
    PAUSE_CHOICE.set(None);
    if let Some(choice) = choice
        && pause_capture(PAUSE_MINUTES[choice])
    {
        toast("Clipboard capture paused");
    }
    InvalidateRect(h, null(), 0);
}

#[test]
fn pause_menu_hits_only_the_duration_buttons() {
    for (index, (x, y)) in PAUSE_OPTIONS.into_iter().enumerate() {
        assert_eq!(pause_choice_at(x+1,y+1), Some(index));
    }
    assert_eq!(pause_choice_at(197,140), None);
    assert_eq!(pause_choice_at(150,100), None);
}

fn clipboard_items(his: &History, shelf: bool) -> impl Iterator<Item = (usize, &history::Item)> {
    let query = CLIP_QUERY.with_borrow(|q| String::from_utf16_lossy(q).trim().to_lowercase());
    let items = his.list.iter().enumerate();
    items.clone().filter(|(_, item)| item.pin)
        .chain(items.filter(|(_, item)| !item.pin)).filter(move |(_, item)| {
        file(&item.value) == shelf && (query.is_empty() || match &*item.value {
            Content::Text(text) => text.to_lowercase().contains(&query),
            value => value.title().to_lowercase().contains(&query),
        })
    })
}

#[test]
fn clipboard_search_matches_full_text_and_shelf_names() {
    let mut history = History::default();
    history.add(Content::Text(format!("{}invoice", "x".repeat(130))));
    history.add(Content::Path(wide(r"C:\Temp\Invoice.pdf")));
    history.add(Content::Text("other".into()));
    CLIP_QUERY.set("INVOICE".encode_utf16().collect());
    assert_eq!(clipboard_items(&history, false).count(), 1);
    assert_eq!(clipboard_items(&history, true).count(), 1);
    CLIP_QUERY.with_borrow_mut(Vec::clear);
}

#[test]
fn pins_stay_first_in_both_columns() {
    let mut history = History::default();
    history.add(Content::Path(wide(r"C:\Temp\pinned.pdf")));
    history.list[0].pin = true;
    history.add(Content::Path(wide(r"C:\Temp\new.pdf")));
    history.add(Content::Text("Pinned text".into()));
    history.list[0].pin = true;
    history.add(Content::Text("New text".into()));
    assert_eq!(clipboard_items(&history, true).next().unwrap().1.value.title(), "pinned.pdf");
    assert_eq!(clipboard_items(&history, false).next().unwrap().1.value.title(), "Pinned text");
}

#[test]
fn named_timer_uses_the_entered_label() {
    TIMER_LABEL.set("Laundry & drying".encode_utf16().collect());
    assert!(start_named_timer("/5 Break"));
    assert_eq!(timer_status().unwrap().0, "Laundry & drying");
    assert!(TIMER_LABEL.with_borrow(Vec::is_empty));
    unsafe { timer_cancel_first() };
}

fn reset_clip_scroll() {
    CLIP_SCROLL.set(0);
    SHELF_SCROLL.set(0);
    HOT_COL_ROW.set((usize::MAX, usize::MAX));
}

unsafe fn clipboard_undo(h: HWND) {
    let restored = HISTORY.with_borrow_mut(|history| history.undo(DURATION.get()));
    if restored > 0 {
        sysctrl::save_shelf();
        toast("Restored");
    } else {
        toast("Nothing to restore");
    }
    InvalidateRect(h, null(), 0);
}

pub unsafe fn clipboard_key(h: HWND, key: usize) -> bool {
    if !active() || !is_clipboard_tab() {
        return false;
    }
    if ITEM_MENU.with_borrow(Option::is_some) {
        match key {
            27 => finish_item_menu(h, None),
            13 | 32 => {
                let selected = ITEM_MENU.with_borrow(|menu| menu.as_ref().and_then(|menu| menu.selected));
                finish_item_menu(h, selected);
            }
            38 | 40 => {
                ITEM_MENU.with_borrow_mut(|menu| {
                    if let Some(menu) = menu {
                        let count = menu.option_count();
                        let step = if key == 38 { count-1 } else { 1 };
                        menu.selected = Some(menu.selected.map_or(0, |i| (i+step)%count));
                    }
                });
                InvalidateRect(h, null(), 0);
            }
            _ => {}
        }
        return true;
    }
    if PAUSE_MENU.get() {
        let selected = PAUSE_CHOICE.get();
        match key {
            27 => finish_pause_menu(h, None),
            13 | 32 => finish_pause_menu(h, selected),
            9 | 37..=40 => {
                let delta = match key { 37 => 3, 38 | 40 => 2, _ => 1 };
                PAUSE_CHOICE.set(Some(selected.map_or(0, |choice| (choice+delta)%4)));
                InvalidateRect(h, null(), 0);
            }
            _ => {}
        }
        return true;
    }
    let control = GetKeyState(VK_CONTROL as i32) < 0;
    match key {
        70 if control => CLIP_SEARCH.set(true),
        90 if control => clipboard_undo(h),
        27 | 13 if CLIP_SEARCH.get() => CLIP_SEARCH.set(false),
        _ => return CLIP_SEARCH.get() || matches!(key, 13 | 46),
    }
    InvalidateRect(h, null(), 0);
    true
}

pub unsafe fn clipboard_char(h: HWND, unit: u16) -> bool {
    if !active() || !is_clipboard_tab() {
        return false;
    }
    if CLIP_SEARCH.get() {
        CLIP_QUERY.with_borrow_mut(|query| {
            if unit == 8 {
                if query.pop().is_some_and(|c| (0xdc00..=0xdfff).contains(&c))
                    && query.last().is_some_and(|c| (0xd800..=0xdbff).contains(c))
                {
                    query.pop();
                }
            } else if unit >= 32 && query.len() < 120 {
                query.push(unit);
            }
        });
        reset_clip_scroll();
        InvalidateRect(h, null(), 0);
    }
    true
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
    active() && TAB.get() == Tab::Timer && (EDIT_TIMER_LABEL.get() || CUSTOM_ENTRY.with_borrow(Option::is_some))
}

pub fn is_system_tab() -> bool {
    TAB.get() == Tab::System
}

pub fn is_clipboard_tab() -> bool {
    TAB.get() == Tab::Clipboard
}

pub fn showing_home() -> bool {
    active() && TAB.get() == Tab::Home
}

fn clear_image_preview() {
    IMAGE_PREVIEW.set(None);
    PREVIEW_CACHE.set(None);
}
pub unsafe fn toggle_image_preview() {
    if CLIP_SEARCH.get() || PAUSE_MENU.get() || ITEM_MENU.with_borrow(Option::is_some) {
        return;
    }
    if IMAGE_PREVIEW.with_borrow(Option::is_some) {
        clear_image_preview();
        layout(PANEL.get(), false);
        refresh();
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
    let found = HISTORY.with_borrow(|his| clipboard_items(his, false).nth(target)
        .filter(|(_, item)| matches!(&*item.value, Content::Image(_)))
        .map(|(_, item)| item.value.clone()));
    if let Some(image) = found {
        IMAGE_PREVIEW.set(Some(image));
        layout(PANEL.get(), false);
        refresh();
    }
}

pub unsafe fn dismiss_expired_preview() {
    let expired = IMAGE_PREVIEW.with_borrow(|preview| preview.as_ref().is_some_and(|image| {
        HISTORY.with_borrow(|history| !history.list.iter().any(|item| std::rc::Rc::ptr_eq(&item.value, image)))
    }));
    if expired {
        clear_image_preview();
        layout(PANEL.get(), false);
    }
}

pub fn toast(_msg: &str) {
    // In-dashboard toast pills disabled globally per user preference.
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
    EDIT_TIMER_LABEL.set(false);
    TAB.set(tab);
    close_memory_view();
    ITEM_MENU.set(None);
    PAUSE_MENU.set(false);
    CLIP_SEARCH.set(false);
    OPEN.set(true);
    PEEK.set(false);
    clear_image_preview();
    docs::OPEN.set(tab == Tab::Docs);
    incoming::reset();
    let panel = PANEL.get();
    if tab == Tab::Home { sync_volume(); }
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
    if tab == Tab::Home {
        desktop::media(60);
        sysctrl::refresh_brightness(panel);
        sysctrl::refresh_bt(panel, false);
    }
}

pub unsafe fn open_home() {
    open_tab(Tab::Home);
}

pub unsafe fn close() {
    close_memory_view();
    TAB_SLIDE.set(None);
    PAUSE_MENU.set(false);
    ITEM_MENU.set(None);
    CUSTOM_ENTRY.set(None);
    EDIT_TIMER_LABEL.set(false);
    TIMER_LABEL.with_borrow_mut(Vec::clear);
    KillTimer(CLOCK.get(), 9);
    OPEN.set(false);
    docs::OPEN.set(false);
    HOT_TAB.set(usize::MAX);
    HOT_COL_ROW.set((usize::MAX, usize::MAX));
    SLIDER_DRAG.set(DragSlider::None);
    clear_image_preview();
    CLIP_QUERY.with_borrow_mut(Vec::clear);
    CLIP_SEARCH.set(false);
    reset_clip_scroll();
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
    if ITEM_MENU.with_borrow_mut(|menu| {
        let Some(menu) = menu else { return false };
        let selected = menu.hit(x,y);
        if selected != menu.selected {
            menu.selected = selected;
            InvalidateRect(h, null(), 0);
        }
        true
    }) {
        return;
    }
    if PAUSE_MENU.get() {
        let choice = pause_choice_at(x, y);
        if PAUSE_CHOICE.replace(choice) != choice {
            InvalidateRect(h, null(), 0);
        }
        return;
    }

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
    if PAUSE_MENU.get() || ITEM_MENU.with_borrow(Option::is_some) {
        return;
    }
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
                let c = clipboard_items(his, false).count();
                let f = clipboard_items(his, true).count();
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
    if IMAGE_PREVIEW.with_borrow(Option::is_some) {
        clear_image_preview();
        layout(h, false);
        InvalidateRect(h, null(), 0);
        return;
    }
    let dpi = desktop::dpi(h);
    let x = x_px * 96 / dpi;
    let y = y_px * 96 / dpi;
    if let Some(choice) = ITEM_MENU.with_borrow(|menu| menu.as_ref().map(|menu| menu.hit(x,y))) {
        finish_item_menu(h, choice);
        return;
    }
    if PAUSE_MENU.get() {
        finish_pause_menu(h, pause_choice_at(x,y));
        return;
    }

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
            if MEMORY_OPEN.get() {
                if (26..=62).contains(&x) && (68..=98).contains(&y) {
                    close_memory_view();
                }
            } else if (14..=304).contains(&x) && (58..=130).contains(&y) {
                MEMORY_OPEN.set(true);
                layout(h, false);
                request_memory_scan();
                SetForegroundWindow(h);
                SetFocus(h);
                InvalidateRect(h, null(), 0);
            } else if (184..=296).contains(&y) && (316..=606).contains(&x) {
                open("ms-settings:system");
            }
        }
    }
}

const TIMER_FOOTER_TOP: i32 = 152;
const TIMER_FOOTER_BOTTOM: i32 = 182;
const TIMER_CUSTOM_TOP: i32 = 156;
const TIMER_CUSTOM_BOTTOM: i32 = 192;
const TIMER_STEPPER: (i32, i32) = (40, 176);
const TIMER_CUSTOM: (i32, i32) = (340, 448);
const MAX_CUSTOM_MINUTES: u64 = 1440;
const TIMER_LABEL_TOP: i32 = 70;
const TIMER_LABEL_BOTTOM: i32 = 98;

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
    if start_named_timer(&format!("/{minutes} Custom")) {
        SetTimer(CLOCK.get(), 3, 1000, None);
        layout(h, false);
        toast(&format!("{minutes} minute timer started"));
    } else {
        toast("Timer limit reached");
    }
    InvalidateRect(h, null(), 0);
}

fn start_named_timer(command: &str) -> bool {
    let label = TIMER_LABEL.with_borrow(|label| String::from_utf16_lossy(label));
    let label = label.trim();
    let minutes = command.split_whitespace().next().unwrap_or(command);
    let started = if label.is_empty() {
        custom_timer(command)
    } else {
        custom_timer(&format!("{minutes} {label}"))
    };
    if started {
        TIMER_LABEL.with_borrow_mut(Vec::clear);
        EDIT_TIMER_LABEL.set(false);
    }
    started
}

pub unsafe fn custom_timer_key(h: HWND, key: usize) {
    if EDIT_TIMER_LABEL.get() {
        if matches!(key, 13 | 27) {
            EDIT_TIMER_LABEL.set(false);
            InvalidateRect(h, null(), 0);
        }
        return;
    }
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
    if EDIT_TIMER_LABEL.get() {
        TIMER_LABEL.with_borrow_mut(|label| {
            if key == 8 {
                if label.pop().is_some_and(|c| (0xdc00..=0xdfff).contains(&c))
                    && label.last().is_some_and(|c| (0xd800..=0xdbff).contains(c))
                {
                    label.pop();
                }
            } else if (32..=u16::MAX as usize).contains(&key) && label.len() < 40 {
                label.push(key as u16);
            }
        });
        InvalidateRect(h, null(), 0);
        return;
    }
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
        (true, true) => ((458, 576), Some((422, 452))),
        (true, false) => ((458, 576), None),
        (false, true) => ((460, 544), Some((548, 580))),
        (false, false) => ((460, 580), None),
    }
}

unsafe fn click_timer(h: HWND, x: i32, y: i32) {
    EDIT_TIMER_LABEL.set(false);
    let timer_active = timer_status().is_some();
    if !timer_active && (40..=580).contains(&x) && (TIMER_LABEL_TOP..=TIMER_LABEL_BOTTOM).contains(&y) {
        EDIT_TIMER_LABEL.set(true);
        SetForegroundWindow(h);
        SetFocus(h);
        InvalidateRect(h, null(), 0);
        return;
    }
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
        if (264..=350).contains(&x)&&false{
            start_custom_timer(h);
            return
        }
    }
    if timer_active {
        // Circular Pause/Resume (cx=236,cy=106,r=22), Cancel (cx=290,cy=106,r=20), +5m pill (322..382,86..126)
        if (82..=130).contains(&y) {
            if (214..=258).contains(&x) {
                timer_toggle_first();
            } else if (270..=310).contains(&x) {
                timer_cancel_first();
                layout(h, false);
                toast("Timer cancelled");
            } else if (322..=382).contains(&x) {
                timer_add_minutes(5);
                toast("+5 minutes added");
            }
            InvalidateRect(h, null(), 0);
        } else if (TIMER_FOOTER_TOP..=TIMER_FOOTER_BOTTOM).contains(&y) {
            let q = if (214..=274).contains(&x) {
                Some("/5 Break")
            } else if (282..=344).contains(&x) {
                Some("/15 Focus")
            } else if (352..=414).contains(&x) {
                Some("/25 Pomodoro")
            } else {
                None
            };
            if let Some(cmd) = q
                && start_named_timer(cmd)
            {
                SetTimer(CLOCK.get(), 3, 1000, None);
                toast("Timer started");
                InvalidateRect(h, null(), 0);
            }
        }
        return;
    }
    if (110..=146).contains(&y) {
        let q = if (40..=210).contains(&x) {
            Some("/5 Break")
        } else if (225..=395).contains(&x) {
            Some("/15 Focus")
        } else if (410..=580).contains(&x) {
            Some("/25 Pomodoro")
        } else {
            None
        };
        if let Some(cmd) = q
            && start_named_timer(cmd)
        {
            CUSTOM_ENTRY.set(None);
            SetTimer(CLOCK.get(), 3, 1000, None);
            layout(h, false);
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

pub unsafe fn clipboard_menu(h: HWND, x_px: i32, y_px: i32) -> bool {
    if ITEM_MENU.with_borrow(Option::is_some) {
        finish_item_menu(h, None);
        return true;
    }
    if PAUSE_MENU.get() {
        finish_pause_menu(h, None);
        return true;
    }
    if !active() || !is_clipboard_tab() || IMAGE_PREVIEW.with_borrow(Option::is_some) {
        return false;
    }
    let dpi = desktop::dpi(h);
    let (x, y) = (x_px * 96 / dpi, y_px * 96 / dpi);
    let (shelf, row) = if (328..598).contains(&x) && (96..220).contains(&y)
        && (x - 328) % 90 < 82 && (y - 96) % 62 < 55
    {
        (true, SHELF_SCROLL.get() + ((x - 328) / 90 + ((y - 96) / 62) * 3) as usize)
    } else if (26..294).contains(&x) && (96..218).contains(&y) && (y - 96) % 32 < 26 {
        (false, CLIP_SCROLL.get() + ((y - 96) / 32) as usize)
    } else {
        return false;
    };
    let item = HISTORY.with_borrow(|history| clipboard_items(history, shelf)
        .nth(row).map(|(_, item)| item.clone()));
    let Some(item) = item else { return false };
    let mut menu = ItemMenu { item, shelf, left: x.clamp(12, PANEL_W-12-ItemMenu::WIDTH), top:y, selected:None };
    menu.top = menu.top.clamp(54, panel_height()-12-menu.height());
    CLIP_SEARCH.set(false);
    ITEM_MENU.set(Some(menu));
    SetForegroundWindow(h);
    SetFocus(h);
    InvalidateRect(h, null(), 0);
    true
}

unsafe fn finish_item_menu(h: HWND, action: Option<usize>) {
    let Some(ItemMenu { item, shelf, .. }) = ITEM_MENU.replace(None) else { return };
    if !PRIVATE.get() && HISTORY.with_borrow(|history| history.list.iter()
        .any(|entry| std::rc::Rc::ptr_eq(&entry.value, &item.value)))
    {
        match action {
            Some(0) => toast(if matches!(&*item.value, Content::Path(path) if !valid(path)) {
                "File is no longer available"
            } else if history::copy(CLOCK.get(), &item.value) {
                if shelf { "File copied" } else { "Copied" }
            } else { "Clipboard busy" }),
            Some(1) => {
                let changed = HISTORY.with_borrow_mut(|history| {
                    let Some(entry) = history.list.iter_mut()
                        .find(|entry| std::rc::Rc::ptr_eq(&entry.value, &item.value)) else { return false };
                    entry.pin = !entry.pin;
                    true
                });
                if changed {
                    if shelf { sysctrl::save_shelf(); }
                    reset_clip_scroll();
                    toast(if item.pin { "Unpinned" } else { "Pinned to top" });
                }
            }
            Some(2) => if let Content::Path(path) = &*item.value
                && !crate::show_in_explorer(path)
            {
                toast("File is no longer available");
            },
            _ => {}
        }
    }
    InvalidateRect(h, null(), 0);
}

unsafe fn click_clipboard(h: HWND, x: i32, y: i32, mut press: POINT) {
    if (228..=258).contains(&y) {
        if (544..=574).contains(&x) && CLIP_QUERY.with_borrow(|q| !q.is_empty()) {
            CLIP_QUERY.with_borrow_mut(Vec::clear);
            reset_clip_scroll();
        } else if (14..=574).contains(&x) {
            CLIP_SEARCH.set(true);
            SetForegroundWindow(h);
            SetFocus(h);
        } else if (580..=606).contains(&x) {
            clipboard_undo(h);
        }
        InvalidateRect(h, null(), 0);
        return;
    }
    CLIP_SEARCH.set(false);
    // Left column: COPIED (x = 14..304)
    if (14..=304).contains(&x) {
        if (68..=92).contains(&y) {
            if (149..=187).contains(&x) && CAPTURE.get() {
                PAUSE_MENU.set(true);
                PAUSE_CHOICE.set(None);
                SetForegroundWindow(h);
                SetFocus(h);
                InvalidateRect(h, null(), 0);
                return;
            }
            if (192..=236).contains(&x) {
                let msg = toggle_capture();
                toast(msg);
                InvalidateRect(h, null(), 0);
                return;
            }
            if (262..=294).contains(&x) {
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
                clipboard_items(his, false)
                    .nth(target_row)
                    .map(|(idx, it)| (idx, it.clone()))
            });
            if let Some((idx, item)) = hit {
                if (272..=296).contains(&x) {
                    HISTORY.with_borrow_mut(|his| {
                        his.remove(idx);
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
        if (68..=92).contains(&y) && (568..=596).contains(&x) {
            HISTORY.with_borrow_mut(History::clear_shelf);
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
                clipboard_items(his, true)
                    .nth(target_row)
                    .map(|(idx, it)| (idx, it.clone()))
            });
            if let Some((idx, item)) = hit {
                // Top-right × remove corner on tile
                if lx >= 62 && ly <= 22 {
                    HISTORY.with_borrow_mut(|his| {
                        his.remove(idx);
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
                        toast(if crate::drag(h, p) {"File dropped"} else {"Right-click to copy file"});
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
                    clipboard_items(his, false).count(),
                    clipboard_items(his, true).count(),
                )
            });

            glass(14, 60, 304, 224, 14.0);
            SelectObject(dc, f_card_title);
            SetTextColor(dc, bgr(170, 170, 178));
            let mut r_cl = RECT { left: px(28), right: px(82), top: px(70), bottom: px(90) };
            DrawTextW(dc, wide("COPIED").as_mut_ptr(), -1, &mut r_cl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            rrect(80, 72, 102, 88, 8.0, argb(24, 255, 255, 255), None);
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, bgr(220, 220, 228));
            let mut r_cn = RECT { left: px(80), right: px(102), top: px(72), bottom: px(88) };
            DrawTextW(dc, wide(&clip_total.to_string()).as_mut_ptr(), -1, &mut r_cn, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let cap_on = CAPTURE.get();
            let pause = capture_pause_seconds();
            if cap_on || pause.is_some() {
                let left = if pause.is_some() { 124 } else { 163 };
                rrect(left, 70, 187, 90, 10.0, c_inner, None);
                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, if pause.is_some() { bgr(255,180,103) } else { bgr(206,206,214) });
                let mut icon = RECT{left:px(left),right:px(left+24),top:px(70),bottom:px(90)};
                DrawTextW(dc, wide("\u{E916}").as_mut_ptr(), -1, &mut icon, DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                if let Some(seconds) = pause {
                    SelectObject(dc, f_sub_sm);
                    let mut bounds = RECT{left:px(left+22),right:px(185),top:px(70),bottom:px(90)};
                    DrawTextW(dc, wide(&format!("{:02}:{:02}",seconds/60,seconds%60)).as_mut_ptr(),
                        -1, &mut bounds, DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                }
            }
            rrect(192, 70, 236, 90, 10.0, if cap_on { c_active_tab } else { c_inner }, cap_on.then_some(c_active_ring));
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, if cap_on { blue } else { bgr(178, 178, 190) });
            let mut r_cap = RECT { left: px(192), right: px(236), top: px(70), bottom: px(90) };
            let mut capw = wide(if pause.is_some() { "Resume" } else if cap_on { "●  On" } else { "Off" });
            DrawTextW(dc, capw.as_mut_ptr(), -1, &mut r_cap, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            rrect(266, 68, 290, 92, 12.0, argb(18, 255, 255, 255), None);
            SelectObject(dc, f_icon_sm);
            SetTextColor(dc, bgr(206, 206, 214));
            let mut r_cc = RECT { left: px(266), right: px(290), top: px(68), bottom: px(92) };
            let mut ccw = wide("\u{E74D}");
            DrawTextW(dc, ccw.as_mut_ptr(), -1, &mut r_cc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            glass(316, 60, 606, 224, 14.0);
            SelectObject(dc, f_card_title);
            SetTextColor(dc, bgr(170, 170, 178));
            let mut r_sl = RECT { left: px(330), right: px(378), top: px(70), bottom: px(90) };
            DrawTextW(dc, wide("SHELF").as_mut_ptr(), -1, &mut r_sl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            rrect(376, 72, 398, 88, 8.0, argb(24, 255, 255, 255), None);
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, bgr(220, 220, 228));
            let mut r_sn = RECT { left: px(376), right: px(398), top: px(72), bottom: px(88) };
            DrawTextW(dc, wide(&shelf_total.to_string()).as_mut_ptr(), -1, &mut r_sn, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let mut r_sl = RECT { left: px(410), right: px(560), top: px(70), bottom: px(90) };
            SetTextColor(dc, bgr(132, 132, 142));

            r_sl.right=px(534); SelectObject(dc,f_sub_sm); DrawTextW(dc,wide("Drag to share").as_mut_ptr(),-1,&mut r_sl,DT_RIGHT|DT_VCENTER|DT_SINGLELINE);
            rrect(572, 68, 596, 92, 12.0, argb(18, 255, 255, 255), None);
            SelectObject(dc, f_icon_sm);
            SetTextColor(dc, bgr(206, 206, 214));
            let mut r_sc = RECT { left: px(572), right: px(596), top: px(68), bottom: px(92) };
            let mut scw = wide("\u{E74D}");
            DrawTextW(dc, scw.as_mut_ptr(), -1, &mut r_sc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let hot_cr = HOT_COL_ROW.get();
            let filtering = CLIP_QUERY.with_borrow(|query| !query.is_empty());
            HISTORY.with_borrow(|his| {
                let c_skip = CLIP_SCROLL.get().min(clip_total.saturating_sub(4));
                CLIP_SCROLL.set(c_skip);
                let clips: Vec<_> = clipboard_items(his, false).skip(c_skip).take(4).map(|(_, it)| it).collect();
                if clips.is_empty() {
                    SelectObject(dc, f_sub_sm);
                    SetTextColor(dc, bgr(185, 185, 185));
                    let mut r = RECT { left: px(28), right: px(290), top: px(150), bottom: px(226) };
                    let mut w = wide(if filtering {
                        "No matching clipboard items"
                    } else if pause.is_some() { "Clipboard capture is paused." }
                    else if cap_on { "Copy text or an image\nto see it here." } else { "Toggle 'On' above to\nsave copied items." });
                    DrawTextW(dc, w.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_WORDBREAK);
                    if !filtering {
                        SetTextColor(dc, bgr(118, 118, 126));
                        let mut rh = RECT { left: px(28), right: px(290), top: px(198), bottom: px(222) };
                        let mut hw = wide("Space to preview  ·  Ctrl+Space click-through");
                        DrawTextW(dc, hw.as_mut_ptr(), -1, &mut rh, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                } else {
                    for (i, item) in clips.iter().enumerate() {
                        let y0 = 96 + i as i32 * 32;
                        let is_newest = i == 0 && c_skip == 0;
                        let is_hot = hot_cr == (0, i);
                        let row_bg = if is_hot || is_newest { c_inner_hot } else { c_inner };
                        let row_rim = if is_hot { Some(0x44ffffff) } else if is_newest { Some(0x28ffffff) } else { Some(0x14ffffff) };
                        rrect(26, y0, 294, y0 + 26, 10.0, row_bg, row_rim);
                        SelectObject(dc, f_sub_sm);
                        SetTextColor(dc, bgr(238, 238, 244));
                        let mut r = RECT { left: px(50), right: px(235), top: px(y0), bottom: px(y0 + 26) };
                        let title=item.value.title();
                        if let Content::Image(img) = &*item.value {
                            let thumb_rect = RECT { left: px(30), right: px(48), top: px(y0 + 4), bottom: px(y0 + 22) };
                            THUMB_CACHE.with_borrow_mut(|thumbs| {
                                let pos = thumbs.iter().position(|(k, _)| k == img);
                                let idx = match pos {
                                    Some(p) => p,
                                    None => {
                                        if let Some(bytes) = img.load_thumb() {
                                            if thumbs.len() >= 12 { thumbs.remove(0); }
                                            thumbs.push((img.clone(), bytes));
                                            thumbs.len() - 1
                                        } else {
                                            return;
                                        }
                                    }
                                };
                                let saved_t = SaveDC(dc);
                                let rgn = CreateRoundRectRgn(thumb_rect.left, thumb_rect.top, thumb_rect.right + 1, thumb_rect.bottom + 1, px(4), px(4));
                                SelectClipRgn(dc, rgn);
                                history::preview(dc, &thumbs[idx].1, thumb_rect);
                                SelectClipRgn(dc, null_mut());
                                DeleteObject(rgn);
                                RestoreDC(dc, saved_t);
                            });
                        } else {
                            let glyph=match &*item.value{_ if title.starts_with("http")=>"\u{E71B}",_ if title.contains('=')=>"\u{E943}",_=>"\u{E8E4}"};
                            SelectObject(dc,f_icon_sm);SetTextColor(dc,0xd5b99c);
                            let mut icon=RECT{left:px(28),right:px(49),..r};
                            DrawTextW(dc,wide(glyph).as_mut_ptr(),-1,&mut icon,DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                        }
                        SelectObject(dc,f_sub);
                        SetTextColor(dc, if i == 0 && c_skip == 0 { 0xffffff } else { 0xd8d8e0 });
                        let mut tw=wide(&title);
                        DrawTextW(dc, tw.as_mut_ptr(), -1, &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        SetTextColor(dc, bgr(142, 142, 152));
                        let mut rx = RECT { left: px(236), right: px(292), top: px(y0), bottom: px(y0 + 26) };
                        let mut xw = if hot_cr==(0,i){rx.left=px(272);wide("×")}
                            else if item.pin {wide("Pinned")}
                            else{wide(&format!("{}m ago",item.created.elapsed().as_secs()/60))};
                        DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                }

                let s_skip = SHELF_SCROLL.get().min(shelf_total.saturating_sub(6));
                SHELF_SCROLL.set(s_skip);
                let files: Vec<_> = clipboard_items(his, true).skip(s_skip).take(6).map(|(_, it)| it).collect();
                if filtering && files.is_empty() {
                    SelectObject(dc, f_sub_sm);
                    SetTextColor(dc, bgr(185, 185, 185));
                    let mut bounds = RECT { left: px(328), right: px(594), top: px(96), bottom: px(216) };
                    DrawTextW(dc, wide("No matching Shelf files").as_mut_ptr(), -1, &mut bounds,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    return;
                }
                { // Large Icon View: 3 columns × 2 rows (filled icons + subtle dashed '+' slots)
                    for i in 0..6 {
                        let col = (i % 3) as i32;
                        let row = (i / 3) as i32;
                        let tx = 328 + col * 90;
                        let ty = 96 + row * 62;
                        if let Some(item) = files.get(i) {
                            let is_hot = hot_cr == (1, i);
                            rrect(tx, ty, tx + 82, ty + 55, 12.0, c_inner_hot, Some(if is_hot{0x66ffffff}else{0x2effffff}));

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
                            if item.pin {
                                SelectObject(dc, f_icon_sm);
                                SetTextColor(dc, bgr(195, 195, 205));
                                let mut pin = RECT { left:px(tx+5), right:px(tx+23), top:px(ty+5), bottom:px(ty+22) };
                                DrawTextW(dc, wide("\u{E718}").as_mut_ptr(), -1, &mut pin, DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                            }
                            SelectObject(dc, f_sub_sm);
                            SetTextColor(dc, bgr(220, 220, 230));
                            let mut rn = RECT { left: px(tx + 4), right: px(tx + 78), top: px(ty + 34), bottom: px(ty + 53) };
                            let mut nw = wide(&item.value.title());
                            DrawTextW(dc, nw.as_mut_ptr(), -1, &mut rn, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                        } else if !filtering {
                            // Subtle low-contrast empty drop slot so filled files pop clearly
                            if let Some(a) = aa.as_ref() {
                                a.stroke_round_rect(pxf(tx as f32), pxf(ty as f32), pxf(82.0), pxf(55.0), pxf(12.0), 1.0, argb(18, 255, 255, 255));
                            }
                            SelectObject(dc, f_hero);
                            SetTextColor(dc, bgr(52, 52, 58));
                            let mut rp = RECT { left: px(tx), right: px(tx + 82), top: px(ty), bottom: px(ty + 55) };
                            let mut pw = wide("+");
                            DrawTextW(dc, pw.as_mut_ptr(), -1, &mut rp, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        }
                    }
                }
            });
            let query = CLIP_QUERY.with_borrow(|query| String::from_utf16_lossy(query));
            let can_undo = HISTORY.with_borrow(History::can_undo);
            // macOS Spotlight full-pill search bar with embedded clear (×) circle
            rrect(14, 230, 574, 256, 13.0, argb(22, 255, 255, 255), CLIP_SEARCH.get().then_some(c_active_ring));
            SelectObject(dc, f_icon_sm);
            SetTextColor(dc, bgr(142, 142, 150));
            let mut r_mg = RECT { left: px(21), right: px(41), top: px(230), bottom: px(256) };
            DrawTextW(dc, wide("\u{E721}").as_mut_ptr(), -1, &mut r_mg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, if query.is_empty() && !CLIP_SEARCH.get() { bgr(142, 142, 150) } else { bgr(240, 240, 246) });
            let search_label = if CLIP_SEARCH.get() { format!("{query}│") }
                else if query.is_empty() { "Search Clipboard and Shelf".into() } else { query.clone() };
            let mut r_q = RECT { left: px(42), right: px(544), top: px(230), bottom: px(256) };
            DrawTextW(dc, wide(&search_label).as_mut_ptr(), -1, &mut r_q, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            if !query.is_empty() {
                rrect(550, 235, 566, 251, 8.0, argb(56, 255, 255, 255), None);
                SelectObject(dc, f_sub_sm);
                SetTextColor(dc, bgr(16, 16, 18));
                let mut r_x = RECT { left: px(550), right: px(566), top: px(234), bottom: px(251) };
                DrawTextW(dc, wide("×").as_mut_ptr(), -1, &mut r_x, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            // Borderless circular glass Undo button beside the search pill (macOS SF arrow.uturn.backward)
            rrect(580, 230, 606, 256, 13.0, argb(if can_undo { 28 } else { 14 }, 255, 255, 255), None);
            if let Some(a) = aa.as_ref() {
                let col = if can_undo { argb(245, 238, 238, 244) } else { argb(255, 108, 108, 116) };
                let sw = pxf(1.35);
                let cx = pxf(593.0);
                let cy = pxf(243.0);
                let u = pxf(1.0);
                // Top shaft pointing left
                a.stroke_line((cx - 4.0 * u, cy - 2.2 * u), (cx + 1.4 * u, cy - 2.2 * u), sw, col);
                // Smooth U-turn semicircle on the right
                let rx = cx + 1.4 * u;
                let ry = cy + 0.8 * u;
                let rad = 3.0 * u;
                let steps = 10usize;
                for s_i in 0..steps {
                    let a0 = -std::f32::consts::FRAC_PI_2 + s_i as f32 * std::f32::consts::PI / steps as f32;
                    let a1 = -std::f32::consts::FRAC_PI_2 + (s_i + 1) as f32 * std::f32::consts::PI / steps as f32;
                    a.stroke_line(
                        (rx + rad * a0.cos(), ry + rad * a0.sin()),
                        (rx + rad * a1.cos(), ry + rad * a1.sin()),
                        sw,
                        col,
                    );
                }
                // Short bottom tail
                a.stroke_line((rx, ry + rad), (cx - 1.2 * u, ry + rad), sw, col);
                // Crisp chevron arrowhead on the left
                a.stroke_line((cx - 4.4 * u, cy - 2.2 * u), (cx - 1.8 * u, cy - 4.8 * u), sw, col);
                a.stroke_line((cx - 4.4 * u, cy - 2.2 * u), (cx - 1.8 * u, cy + 0.4 * u), sw, col);
            }
            ITEM_MENU.with_borrow(|menu| {
                let Some(menu) = menu else { return };
                let (left, right) = (menu.left, menu.left+ItemMenu::WIDTH);
                rrect(left,menu.top,right,menu.top+menu.height(),14.0,
                    argb(255,21,21,24),Some(argb(58,255,255,255)));
                for (index, (glyph, label)) in menu.options().enumerate() {
                    let y = menu.top+ItemMenu::INSET+index as i32*ItemMenu::ROW;
                    if menu.selected == Some(index) {
                        rrect(left+5,y,right-5,y+ItemMenu::ROW,9.0,c_inner_hot,Some(c_active_ring));
                    }
                    let mut bounds = RECT{left:px(left+10),right:px(left+31),top:px(y),bottom:px(y+ItemMenu::ROW)};
                    SelectObject(dc,f_icon_sm);
                    SetTextColor(dc,bgr(175,175,187));
                    DrawTextW(dc,wide(glyph).as_mut_ptr(),-1,&mut bounds,DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                    bounds.left=px(left+36);
                    bounds.right=px(right-10);
                    SelectObject(dc,f_sub);
                    SetTextColor(dc,bgr(235,235,242));
                    DrawTextW(dc,wide(label).as_mut_ptr(),-1,&mut bounds,DT_LEFT|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
                }
            });
            if PAUSE_MENU.get() {
                rrect(110, 96, 286, 193, 14.0, argb(255, 21, 21, 24), Some(argb(58, 255, 255, 255)));
                SelectObject(dc, f_card_title);
                SetTextColor(dc, bgr(237,237,242));
                let mut title = RECT{left:px(121),right:px(276),top:px(102),bottom:px(122)};
                DrawTextW(dc, wide("Pause capture").as_mut_ptr(), -1, &mut title, DT_LEFT|DT_VCENTER|DT_SINGLELINE);
                for (index, (left, top)) in PAUSE_OPTIONS.into_iter().enumerate() {
                    let selected = PAUSE_CHOICE.get() == Some(index);
                    rrect(left,top,left+75,top+27,9.0,
                        if selected { c_inner_hot } else { c_inner },
                        if selected { Some(c_active_ring) } else { None });
                    SelectObject(dc, f_sub);
                    SetTextColor(dc, bgr(235,235,242));
                    let mut bounds = RECT{left:px(left),right:px(left+75),top:px(top),bottom:px(top+27)};
                    DrawTextW(dc, wide(&format!("{} min",PAUSE_MINUTES[index])).as_mut_ptr(),
                        -1,&mut bounds,DT_CENTER|DT_VCENTER|DT_SINGLELINE);
                }
            }
            IMAGE_PREVIEW.with_borrow(|preview| {
                    PREVIEW_CACHE.with_borrow_mut(|cache| {
                        let Some(Content::Image(img)) = preview.as_deref() else {
                            *cache = None;
                            return;
                        };
                        if !cache.as_ref().is_some_and(|(k, _)| k == img) {
                            *cache = img.load().map(|b| (img.clone(), b));
                        }
                        if let Some((_, b)) = cache.as_ref() {
                            rrect(14, 54, 606, 376, 16.0, argb(255, 8, 8, 10), Some(argb(40, 255, 255, 255)));
                            let preview_rect = RECT { left: px(22), top: px(62), right: px(598), bottom: px(350) };
                            history::preview(dc, b, preview_rect);
                            SelectObject(dc, f_sub_sm);
                            SetTextColor(dc, bgr(165, 165, 174));
                            let mut rc = RECT { left: px(22), right: px(598), top: px(350), bottom: px(374) };
                            let mut cw = wide("Space or click to close");
                            DrawTextW(dc, cw.as_mut_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        }
                    });
            });
        }
        Tab::Timer => {
            let timer = timer_status();
            glass(20,56,600,208,16.0);
            let label = TIMER_LABEL.with_borrow(|label| String::from_utf16_lossy(label));
            if timer.is_none() {
                rrect(40,TIMER_LABEL_TOP,580,TIMER_LABEL_BOTTOM,14.0,c_inner,
                    EDIT_TIMER_LABEL.get().then_some(c_active_ring));
                SelectObject(dc,f_sub);
                let placeholder = label.is_empty() && !EDIT_TIMER_LABEL.get();
                let mut shown = label.clone();
                SetTextColor(dc,if placeholder {bgr(173,173,183)} else {bgr(245,245,248)});
                if placeholder {shown.push_str("Timer name (optional)");}
                if EDIT_TIMER_LABEL.get() {shown.push('│');}
                let mut name_bounds = RECT{left:px(54),right:px(566),top:px(TIMER_LABEL_TOP),bottom:px(TIMER_LABEL_BOTTOM)};
                DrawTextW(dc,wide(&shown).as_mut_ptr(),-1,&mut name_bounds,DT_LEFT|DT_VCENTER|DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
            }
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
            if let Some((label, left_str, running)) = timer {
                let ring_col = if running { argb(255, 255, 181, 78) } else { argb(255, 156, 156, 164) };
                let sweep=(360.0*countdown_fraction()).clamp(0.5,359.5);
                if let Some(a) = aa.as_ref() {
                    let center = (pxf(104.0), pxf(132.0));
                    let radius = pxf(50.0);
                    let progress = (-90.0, sweep);
                    a.stroke_round_arc(center, radius, (0.0, 359.5), pxf(5.0), argb(255, 49, 44, 39));
                    if running {
                        for (width, opacity) in [(22.0, 3), (17.0, 5), (12.0, 10), (8.0, 18)] {
                            a.stroke_round_arc(center, radius, progress, pxf(width), argb(opacity, 255, 145, 45));
                        }
                    }
                    a.stroke_round_arc(center, radius, progress, pxf(5.0), ring_col);
                    for (radius, opacity) in [(29.0, 5), (25.5, 10)] {
                        a.fill_circle(pxf(236.0), pxf(106.0), pxf(radius), argb(opacity, 255, 145, 45));
                    }
                    a.fill_glass_rect(pxf(214.0), pxf(84.0), pxf(44.0), pxf(44.0), pxf(22.0),
                        argb(255, 66, 45, 28), argb(255, 42, 30, 22), Some(argb(100, 255, 169, 82)));
                    a.fill_glass_rect(pxf(270.0), pxf(86.0), pxf(40.0), pxf(40.0), pxf(20.0),
                        argb(255, 40, 40, 43), argb(255, 31, 31, 34), Some(argb(28, 255, 255, 255)));
                }

                // Centered time & label inside ring
                SelectObject(dc, f_hero);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rt = RECT { left: px(48), right: px(160), top: px(110), bottom: px(138) };
                let mut tw = wide(&left_str);
                DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub_sm);
                SetTextColor(dc, bgr(165, 165, 174));
                let mut rs = RECT { left: px(54), right: px(154), top: px(138), bottom: px(158) };
                let mut sw = wide(if label.is_empty() { if running { "Focus" } else { "Paused" } } else { &label });
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);

                // Pause/Resume glyph
                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, timer_action);
                let mut rp = RECT { left: px(214), right: px(258), top: px(84), bottom: px(128) };
                let mut pw = wide(if running { "\u{E769}" } else { "\u{E768}" });
                DrawTextW(dc, pw.as_mut_ptr(), -1, &mut rp, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // Cancel glyph
                SetTextColor(dc, bgr(220, 220, 228));
                let mut rx = RECT { left: px(270), right: px(310), top: px(86), bottom: px(126) };
                let mut xw = wide("\u{E711}");
                DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // +5m pill
                rrect(322, 86, 382, 126, 20.0, argb(255, 42, 34, 27), Some(argb(65, 255, 169, 82)));
                SelectObject(dc, f_body);
                SetTextColor(dc, timer_action);
                let mut r5 = RECT { left: px(322), right: px(382), top: px(86), bottom: px(126) };
                let mut w5 = wide("+5m");
                DrawTextW(dc, w5.as_mut_ptr(), -1, &mut r5, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                // Quick-start pills tucked cleanly inside the card
                for (l, r_x, txt) in [(214, 274, "5 min"), (282, 344, "15 min"), (352, 414, "25 min")] {
                    rrect(l, TIMER_FOOTER_TOP, r_x, TIMER_FOOTER_BOTTOM, 15.0, c_inner, Some(argb(24, 255, 255, 255)));
                    SelectObject(dc, f_sub_sm);
                    SetTextColor(dc, bgr(220, 220, 228));
                    let mut rb = RECT { left: px(l), right: px(r_x), top: px(TIMER_FOOTER_TOP), bottom: px(TIMER_FOOTER_BOTTOM) };
                    let mut bw = wide(txt);
                    DrawTextW(dc, bw.as_mut_ptr(), -1, &mut rb, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
            } else {
                for (i, txt) in ["5 min", "15 min", "25 min"].into_iter().enumerate() {
                    let bx = 40 + i as i32 * 185;
                    rrect(bx, 110, bx + 170, 146, 12.0, timer_surface, None);
                    let bounds = RECT { left: px(bx), right: px(bx + 170), top: px(110), bottom: px(146) };
                    icon_label(bounds, "\u{E916}", txt, f_body, timer_icon);
                }

                // Custom timer stepper row: [ - ] [ MM min ] [ + ]  [ Start ]
                rrect(TIMER_STEPPER.0, TIMER_CUSTOM_TOP, TIMER_STEPPER.1, TIMER_CUSTOM_BOTTOM, 12.0, timer_surface, None);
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

                // macOS translucent amber-glass Start CTA with crisp filled play triangle
                rrect(TIMER_CUSTOM.0, TIMER_CUSTOM_TOP, TIMER_CUSTOM.1, TIMER_CUSTOM_BOTTOM, 18.0, argb(255, 58, 38, 18), Some(argb(120, 255, 179, 80)));
                let bounds = RECT { left: px(TIMER_CUSTOM.0), right: px(TIMER_CUSTOM.1), top: px(TIMER_CUSTOM_TOP), bottom: px(TIMER_CUSTOM_BOTTOM) };
                let amber = bgr(255, 185, 105);
                let cy_b = (bounds.top + bounds.bottom) / 2;
                let tx_b = bounds.left + px(28);
                let tri = [
                    POINT { x: tx_b, y: cy_b - px(5) },
                    POINT { x: tx_b + px(9), y: cy_b },
                    POINT { x: tx_b, y: cy_b + px(5) },
                ];
                let tbr = CreateSolidBrush(amber);
                let ob_t = SelectObject(dc, tbr);
                let op_t = SelectObject(dc, GetStockObject(NULL_PEN));
                Polygon(dc, tri.as_ptr(), 3);
                SelectObject(dc, ob_t);
                SelectObject(dc, op_t);
                DeleteObject(tbr);
                SelectObject(dc, f_body);
                SetTextColor(dc, amber);
                let mut rt = RECT { left: bounds.left + px(40), right: bounds.right - px(14), top: bounds.top, bottom: bounds.bottom };
                DrawTextW(dc, wide("Start").as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            SelectObject(dc, f_sub_sm);
            SetTextColor(dc, bgr(185, 185, 185));

        }
        Tab::System if MEMORY_OPEN.get() => {
            glass(14,60,606,302,16.0);
            rrect(28,69,56,97,14.0,c_inner,None);
            let label = |s: &str, mut bounds: RECT, font: HFONT, color: u32, flags: u32| {
                SelectObject(dc,font);
                SetTextColor(dc,color);
                DrawTextW(dc,wide(s).as_mut_ptr(),-1,&mut bounds,
                    flags|DT_VCENTER|DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
            };
            let bounds = |l,t,r,b| RECT{left:px(l),top:px(t),right:px(r),bottom:px(b)};
            let white = bgr(235,235,242);
            let muted = bgr(174,174,185);
            label("\u{E76B}",bounds(28,69,56,97),f_icon_sm,white,DT_CENTER);
            label("Memory usage",bounds(68,65,450,101),f_body,white,DT_LEFT);
            label("RAM in use",bounds(476,68,578,98),f_sub_sm,muted,DT_RIGHT);
            MEMORY_ROWS.with_borrow(|rows| {
                let Some(rows) = rows else {
                    label("Checking running apps…",bounds(26,115,590,260),f_sub,muted,DT_CENTER);
                    return;
                };
                let Some(highest) = rows.first() else {
                    label("Memory usage is unavailable",bounds(26,115,590,260),f_sub,muted,DT_CENTER);
                    return;
                };
                let list_bottom = 104+rows.len() as i32*34;
                rrect(27,104,593,list_bottom,13.0,argb(255,25,25,28),Some(argb(23,255,255,255)));
                for (index, app) in rows.iter().enumerate() {
                    let top = 104+index as i32*34;
                    if index > 0 && let Some(a) = aa.as_ref() {
                        a.fill_round_rect(pxf(71.0),pxf(top as f32),pxf(504.0),1.0,0.5,argb(26,255,255,255));
                    }
                    rrect(38,top+5,62,top+29,7.0,argb(255,38,38,44),None);
                    if !app.executable.as_ref().is_some_and(|path| {
                        sysctrl::draw_shell_icon(dc,path,px(40),px(top+7),px(20))
                    }) {
                        label("\u{ECAA}",bounds(38,top,62,top+34),f_icon_sm,muted,DT_CENTER);
                    }
                    label(app.display_name(),bounds(73,top,350,top+34),f_sub,white,DT_LEFT);
                    if let Some(a) = aa.as_ref() {
                        let width = 128.0*app.bytes as f32/highest.bytes as f32;
                        a.fill_round_rect(pxf(361.0),pxf((top+15) as f32),pxf(128.0),pxf(4.0),pxf(2.0),c_track);
                        let fill = if index == 0 { argb(255,120,174,239) } else { argb(255,112,132,160) };
                        a.fill_round_rect(pxf(361.0),pxf((top+15) as f32),pxf(width.max(2.0)),pxf(4.0),pxf(2.0),fill);
                    }
                    let mib = app.bytes as f64/1_048_576.0;
                    let amount = if mib >= 1024.0 {format!("{:.1} GB",mib/1024.0)} else {format!("{mib:.0} MB")};
                    label(&amount,bounds(500,top,578,top+34),f_body,white,DT_RIGHT);
                }
                label("Working set · Same-name processes grouped",bounds(40,278,580,298),f_sub_sm,muted,DT_LEFT);
            });
        }
        Tab::System => {
            let m = sysctrl::system_snapshot();
            // Compact 2×2 dark black glass metric cards (matches Home's sleek height)
            let draw_metric = |lx: i32, ty: i32, rx: i32, by: i32, glyph: &str, _badge_bg: u32, icon_fg: u32, label: &str, val: &str, sub: &str, bar_pct: Option<(i32, u32)>| {
                glass(lx, ty, rx, by, 14.0);

                SelectObject(dc, f_icon_sm);
                SetTextColor(dc, icon_fg);
                let mut ri = RECT { left: px(lx + 14), right: px(lx + 28), top: px(ty + 9), bottom: px(ty + 23) };
                let mut iw = wide(glyph);
                DrawTextW(dc, iw.as_mut_ptr(), -1, &mut ri, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_card_title);
                SetTextColor(dc, bgr(185, 185, 185));
                let mut rl = RECT { left: px(lx + 32), right: px(rx - 34), top: px(ty + 8), bottom: px(ty + 24) };
                let mut lw = wide(label);
                DrawTextW(dc, lw.as_mut_ptr(), -1, &mut rl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

                SelectObject(dc, f_sub_sm);
                SetTextColor(dc, bgr(156, 156, 166));
                let mut rs = RECT { left: px(lx + 116), right: px(rx - 14), top: px(ty + 28), bottom: px(ty + 48) };
                let mut sw = wide(sub);
                DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

                SelectObject(dc, f_hero);
                SetTextColor(dc, bgr(255, 255, 255));
                let mut rv = RECT { left: px(lx + 14), right: px(rx - 14), top: px(ty + 26), bottom: px(ty + 48) };
                let mut vw = wide(val);
                DrawTextW(dc, vw.as_mut_ptr(), -1, &mut rv, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

                if let Some((pct, fill_c)) = bar_pct
                    && let Some(a) = aa.as_ref()
                {
                    let bw = (rx - lx - 28) as f32;
                    a.fill_round_rect(pxf((lx + 14) as f32), pxf((by - 14) as f32), pxf(bw), pxf(5.0), pxf(2.5), c_track);
                    let fw = (bw * pct.clamp(0, 100) as f32 / 100.0).max(5.0);
                    a.fill_round_rect(pxf((lx + 14) as f32), pxf((by - 14) as f32), pxf(fw), pxf(5.0), pxf(2.5), fill_c);
                }
            };

            draw_metric(
                14, 58, 304, 130, "\u{E950}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "MEMORY", &format!("{}%", m.ram_pct),
                &format!("{:.1} / {:.1} GB used", m.ram_used_gb, m.ram_total_gb),
                Some((m.ram_pct as i32, blue_argb)),
            );
            rrect(272,65,292,85,10.0,c_inner,None);
            SelectObject(dc,f_icon_sm);
            SetTextColor(dc,bgr(221,221,230));
            let mut memory_link = RECT{left:px(272),right:px(292),top:px(65),bottom:px(85)};
            DrawTextW(dc,wide("\u{E76C}").as_mut_ptr(),-1,&mut memory_link,DT_CENTER|DT_VCENTER|DT_SINGLELINE);

            draw_metric(
                316, 58, 606, 130, "\u{EDA2}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "STORAGE  C:", &format!("{:.0} GB free", m.disk_free_gb),
                &format!("{}% of {:.0} GB", m.disk_used_pct, m.disk_total_gb),
                Some((m.disk_used_pct as i32, argb(255, 180, 180, 180))),
            );

            let (b_val, b_sub, b_bar) = if let Some(bp) = m.battery_pct {
                let c = if m.charging { argb(255, 100, 224, 157) } else if bp <= 15 { c_red } else { c_bat_white };
                (format!("{bp}%"), if m.charging { "Charging" } else { "On battery" }, Some((bp as i32, c)))
            } else {
                ("AC Power".into(), "No battery", None)
            };
            draw_metric(
                14, 138, 304, 210, "\u{E83E}",
                argb(255, 32, 32, 32), bgr(236, 236, 236),
                "BATTERY", &b_val, b_sub, b_bar,
            );

            let (down, up, hist) = sysctrl::net_snapshot();
            draw_metric(
                316, 138, 606, 210, "\u{E774}",
                argb(255, 32, 32, 32), bgr(230, 230, 230),
                "NETWORK", &sysctrl::format_rate(down + up),
                &format!("\u{2193} {}  \u{00B7}  \u{2191} {}", sysctrl::format_rate(down), sysctrl::format_rate(up)),
                None,
            );
            // Compact sparkline inside the bottom of the Network card
            let (gx0, gx1, gy0, gy1) = (px(330), px(592), px(185), px(201));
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
