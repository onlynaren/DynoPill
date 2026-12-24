use super::*;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    System::{DataExchange::*, Power::*, RemoteDesktop::*, Threading::*},
    UI::Controls::Dialogs::*,
};
pub struct Timer {
    pub label: String,
    total: Duration,
    remaining: Duration,
    since: Option<Instant>,
}
impl Timer {
    fn left(&self) -> Duration {
        self.remaining
            .saturating_sub(self.since.map(|s| s.elapsed()).unwrap_or_default())
    }
    fn toggle(&mut self) {
        self.remaining = self.left();
        self.since = if self.since.is_some() {
            None
        } else {
            Some(Instant::now())
        }
    }
}
thread_local! {
pub static HISTORY:RefCell<History>=RefCell::default();
pub static PRIVATE:Cell<bool>=const{Cell::new(false)};
pub static LOCKED:Cell<bool>=const{Cell::new(false)};
pub static CAPTURE:Cell<bool>=const{Cell::new(false)};
static CAPTURE_PAUSED_UNTIL:Cell<Option<Instant>>=const{Cell::new(None)};
pub static SESSION:Cell<bool>=const{Cell::new(false)};
pub static ENABLE_HOVER:Cell<bool>=const{Cell::new(true)};
pub static EXCLUDE:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
pub static DURATION:Cell<u64>=const{Cell::new(172800)};
pub static POS:Cell<i32>=const{Cell::new(1)};
pub static ALPHA:Cell<u8>=const{Cell::new(255)};
pub static DELAY:Cell<u128>=const{Cell::new(180)};
pub static SYSTEM:Cell<bool>=const{Cell::new(false)};
static TIMERS:RefCell<Vec<Timer>>=const{RefCell::new(Vec::new())};
static WATCH:Cell<(Duration,Option<Instant>)>=const{Cell::new((Duration::ZERO,None))};
static DONE:Cell<usize>=const{Cell::new(0)};
static SEQUENCE:Cell<u32>=const{Cell::new(0)};
}
fn prefs() -> Option<PathBuf> {
    Some(settings::data_dir()?.join("settings.txt"))
}
fn store() {
    if let Some(p) = prefs() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(
            p,
            format!(
                "{} {} {} {} {} {} {} {}\n{}",
                POS.get(),
                ALPHA.get(),
                DELAY.get(),
                DURATION.get(),
                ENABLE_HOVER.get(),
                desktop::SCREEN.get(),
                desktop::SCALE.get(),
                desktop::ACCENT.get(),
                EXCLUDE.with_borrow(|v| v.join("\n"))
            ),
        );
    }
}
pub unsafe fn init(h: HWND) {
    SESSION.set(WTSRegisterSessionNotification(h, 0) != 0);
    RegisterHotKey(h, 2, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 80);
    RegisterHotKey(h, 3, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 79);
    if let Some(text) = prefs().and_then(|p| std::fs::read_to_string(p).ok()) {
        let mut lines = text.lines();
        let mut fields = lines.next().unwrap_or_default().split_whitespace();
        POS.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1i32)
                .clamp(0, 2),
        );
        ALPHA.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(255u8)
                .max(140),
        );
        DELAY.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(350u128)
                .clamp(200, 1500),
        );
        DURATION.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(172800u64)
                .clamp(60, 172800),
        );
        ENABLE_HOVER.set(fields.next() == Some("true"));
        desktop::SCREEN.set(fields.next().and_then(|v| v.parse().ok()).unwrap_or(0));
        desktop::SCALE.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(100i32)
                .clamp(85, 150),
        );
        desktop::ACCENT.set(
            fields
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0xe6dca1),
        );
        EXCLUDE.set(lines.take(64).map(str::to_lowercase).collect());
    }
    SetTimer(h, 2, 50, None);
}
pub unsafe fn source(h: HWND) -> Option<String> {
    if h.is_null() {
        return None;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if proc.is_null() {
        return None;
    }
    let mut name = [0; 2048];
    let mut n = 2048;
    let ok = QueryFullProcessImageNameW(proc, 0, name.as_mut_ptr(), &mut n);
    CloseHandle(proc);
    if ok == 0 {
        return None;
    }
    Some(
        String::from_utf16_lossy(&name[..n as usize])
            .rsplit('\\')
            .next()?
            .to_lowercase(),
    )
}
pub unsafe fn allowed_source(h: HWND) -> bool {
    source(h).is_some_and(|name| {
        !EXCLUDE.with_borrow(|x| x.contains(&name))
            && !["keepass", "bitwarden", "1password"]
                .iter()
                .any(|x| name.contains(x))
    })
}
pub unsafe fn refresh() {
    InvalidateRect(PANEL.get(), null(), 1);
    InvalidateRect(CLOCK.get(), null(), 1);
}
pub unsafe fn privacy(on: bool) {
    if !on && LOCKED.get() {
        return;
    }
    PRIVATE.set(on);
    PREVIOUS.set(null_mut());
    battery();
    desktop::awareness(!on);
    show(false);
    HISTORY.set(History::default());
    DONE.set(0);
    if on {
        CAPTURE_PAUSED_UNTIL.set(None);
        RemoveClipboardFormatListener(CLOCK.get());
        CAPTURE.set(false);
        KillTimer(CLOCK.get(), 2);
        KillTimer(CLOCK.get(), 4);
    } else {
        SetTimer(CLOCK.get(), 2, 50, None);
    }
    STATUS.set("Drop a local file or folder");
    refresh()
}
pub unsafe fn clipboard() {
    let seq = GetClipboardSequenceNumber();
    if PRIVATE.get() || !CAPTURE.get() || SEQUENCE.replace(seq) == seq {
        return;
    }
    if let Some(v) = history::capture(CLOCK.get())
        && CAPTURE.get()
        && !PRIVATE.get()
        && seq == GetClipboardSequenceNumber()
    {
        EndMenu();
        STATUS.set(if HISTORY.with_borrow_mut(|x| x.add(v)) {
            "Click to copy   ·   Wheel to browse"
        } else {
            "History full • unpin or clear items"
        });
        refresh()
    }
}
pub fn current() -> Option<Item> {
    HISTORY.with_borrow(History::current)
}
pub fn select(delta: isize) {
    HISTORY.with_borrow_mut(|x| {
        x.index = (x.index as isize + delta).rem_euclid(x.list.len().max(1) as isize) as usize;
    })
}
pub unsafe fn valid(p: &[u16]) -> bool {
    if !local(p) || GetDriveTypeW([p[0], 58, 92, 0].as_ptr()) != DRIVE_FIXED {
        return false;
    }
    let mut buf = p.to_vec();
    for i in 3..buf.len() {
        if buf[i] == 92 || buf[i] == 0 {
            let old = buf[i];
            buf[i] = 0;
            let attr = GetFileAttributesW(buf.as_ptr());
            if attr & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) != 0 {
                return false;
            }
            buf[i] = old;
        }
    }
    true
}
pub unsafe fn save_as() {
    let Some(item) = current() else { return };
    let (default, ext) = match &*item.value {
        Content::Image(_) => ("Screenshot.png".into(), "png"),
        Content::Text(_) => ("Note.txt".into(), "txt"),
        Content::Path(p) => {
            if !valid(p) || !path(p).is_file() {
                STATUS.set("Select an available local file");
                return;
            }
            (item.value.title(), "")
        }
    };
    let mut buf = wide(&default);
    buf.resize(32768, 0);
    let extension = wide(ext);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as _,
        hwndOwner: PANEL.get(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: 32768,
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER,
        ..Default::default()
    };
    if GetSaveFileNameW(&mut ofn) == 0 || PRIVATE.get() {
        return;
    }
    buf.truncate(buf.iter().position(|&c| c == 0).unwrap_or(32767) + 1);
    let dest = path(&buf);
    let mut parent = wide(&dest.parent().unwrap_or(&dest).to_string_lossy());
    if parent.len() == 4 {
        parent.insert(3, 92);
    }
    if !valid(&parent) {
        STATUS.set("Choose a local folder");
        return;
    }
    STATUS.set(if history::save(&item.value, &dest).is_ok() {
        "Saved new copy"
    } else {
        "Save failed • choose a new name"
    });
}
fn duration(d: Duration) -> String {
    let n = d.as_secs();
    if n<3600{return format!("{:02}:{:02}",n/60,n%60)}
    format!("{:02}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
}
pub fn countdown_fraction()->f32{
    TIMERS.with_borrow(|v|v.iter().min_by_key(|t|t.left()).map_or(0.,|t|t.left().as_secs_f32()/t.total.as_secs_f32().max(1.)))
}
pub fn stopwatch_label()->String{
    let (d,t)=WATCH.get();
    if t.is_some(){format!("Pause {}",duration(watch()))}else if d.is_zero(){"Stopwatch".into()}else{format!("Start {}",duration(d))}
}
pub unsafe fn stopwatch_toggle(reset:bool){
    let next=if reset{(Duration::ZERO,None)}else if WATCH.get().1.is_some(){(watch(),None)}else{(watch(),Some(Instant::now()))};
    WATCH.set(next);
    SetTimer(CLOCK.get(),3,1000,None);
    refresh();
}
fn watch() -> Duration {
    let (d, t) = WATCH.get();
    d + t.map(|i| i.elapsed()).unwrap_or_default()
}
pub fn summary() -> String {
    if PRIVATE.get() {
        return "Privacy on".into();
    }
    if LOW.get() {
        return "Low battery".into();
    }
    if DONE.get() > 0 {
        return format!("{} finished", DONE.get());
    }
    if let Some(d) = TIMERS.with_borrow(|v| v.iter().map(Timer::left).min()) {
        return duration(d);
    }
    if WATCH.get().1.is_some() || !WATCH.get().0.is_zero() {
        return duration(watch());
    }
    String::new()
}
pub unsafe fn pulse() {
    let mut finished = Vec::new();
    TIMERS.with_borrow_mut(|v| {
        v.retain(|t| {
            if t.left().is_zero() {
                finished.push(t.label.clone());
                false
            } else {
                true
            }
        });
    });
    if !finished.is_empty() && !PRIVATE.get() {
        DONE.set(DONE.get() + finished.len());
        let message = if finished.len() == 1 {
            format!("{} finished", finished[0])
        } else {
            format!("{} timers finished", finished.len())
        };
        if settings::yes("alerts") {
            dashboard::toast(&message);
            crate::notch_notify(&message, 2800);
        }
    }
    if TIMERS.with_borrow(|v| v.is_empty())
        && WATCH.get().1.is_none()
        && (!SYSTEM.get() || IsWindowVisible(PANEL.get()) == 0)
    {
        KillTimer(CLOCK.get(), 3);
    }
    refresh()
}
pub unsafe fn readings() -> String {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as _,
        ..Default::default()
    };
    GlobalMemoryStatusEx(&mut m);
    let mut power = SYSTEM_POWER_STATUS::default();
    let battery = if GetSystemPowerStatus(&mut power) != 0 && power.BatteryLifePercent <= 100 {
        format!(
            "{}% {}",
            power.BatteryLifePercent,
            if power.ACLineStatus == 1 {
                "AC"
            } else {
                "battery"
            }
        )
    } else {
        "No battery".into()
    };
    let mut free = 0;
    GetDiskFreeSpaceExW(w!("C:\\"), &mut free, null_mut(), null_mut());
    format!(
        "RAM {}%   ·   C: {} GB free   ·   {}   ·   Up {}h",
        m.dwMemoryLoad,
        free / 1_000_000_000,
        battery,
        GetTickCount64() / 3600000
    )
}
pub unsafe fn open(s: &str) {
    ShellExecuteW(
        null_mut(),
        w!("open"),
        wide(s).as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    );
}
pub unsafe fn menu(_h: HWND){settings::launch();}
pub unsafe fn section(_h: HWND,shortcut:usize){
match shortcut{
1=>dashboard::open_tab(dashboard::Tab::Clipboard),
3=>dashboard::open_tab(dashboard::Tab::Timer),
4=>desktop::media(60),
5=>dashboard::open_tab(dashboard::Tab::System),
_=>settings::launch()
}}
pub unsafe fn expire() {
    let changed = HISTORY.with_borrow_mut(|x| {
        let n = x.list.len();
        x.expire(DURATION.get());
        n != x.list.len()
    });
    if changed {
        EndMenu();
        dashboard::dismiss_expired_preview();
        refresh()
    }
}
pub unsafe fn toggle_capture() -> &'static str {
    if PRIVATE.get() {
        return "Privacy mode is on";
    }
    let h = CLOCK.get();
    if CAPTURE_PAUSED_UNTIL.get().is_some() {
        return resume_timed_capture();
    }
    if CAPTURE.get() {
        RemoveClipboardFormatListener(h);
        CAPTURE.set(false);
        refresh();
        "Capture paused"
    } else if SESSION.get() {
        SEQUENCE.set(GetClipboardSequenceNumber());
        let ok = AddClipboardFormatListener(h) != 0;
        CAPTURE.set(ok);
        if ok {
            if let Some(v) = history::capture(h) {
                HISTORY.with_borrow_mut(|x| {
                    x.add(v);
                });
            }
            SetTimer(h, 4, 1000, None);
            refresh();
            "Capture on"
        } else {
            refresh();
            "Capture unavailable"
        }
    } else {
        "Capture unavailable (lock API)"
    }
}

pub fn capture_pause_seconds() -> Option<u64> {
    CAPTURE_PAUSED_UNTIL.get().map(|deadline| deadline.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64)
}

pub unsafe fn pause_capture(minutes: u64) -> bool {
    if PRIVATE.get() || !CAPTURE.get() {
        return false;
    }
    let clock = CLOCK.get();
    if SetTimer(clock, 4, 1000, None) == 0 {
        return false;
    }
    CAPTURE.set(false);
    RemoveClipboardFormatListener(clock);
    CAPTURE_PAUSED_UNTIL.set(Some(Instant::now() + Duration::from_secs(minutes * 60)));
    refresh();
    true
}

unsafe fn resume_timed_capture() -> &'static str {
    CAPTURE_PAUSED_UNTIL.set(None);
    let clock = CLOCK.get();
    let resumed = !PRIVATE.get() && SESSION.get() && AddClipboardFormatListener(clock) != 0;
    // Skip clipboard contents copied during the pause, even if they are still current.
    SEQUENCE.set(GetClipboardSequenceNumber());
    CAPTURE.set(resumed);
    refresh();
    if resumed {"Capture resumed"} else {"Capture unavailable"}
}

pub unsafe fn update_capture_pause() {
    if let Some(seconds) = capture_pause_seconds() {
        if seconds == 0 {
            let message = resume_timed_capture();
            dashboard::toast(message);
        }
        if dashboard::active() && dashboard::is_clipboard_tab() {
            InvalidateRect(PANEL.get(), null(), 0);
        }
    }
}

pub fn timer_status() -> Option<(String, String, bool)> {
    TIMERS.with_borrow(|v| {
        let (i, t) = v.iter().enumerate().min_by_key(|(_, t)| t.left())?;
        let _ = i;
        Some((t.label.clone(), duration(t.left()), t.since.is_some()))
    })
}

pub unsafe fn timer_toggle_first() {
    TIMERS.with_borrow_mut(|v| {
        if let Some((i, _)) = v.iter().enumerate().min_by_key(|(_, t)| t.left()) {
            v[i].toggle();
        }
    });
    SetTimer(CLOCK.get(), 3, 1000, None);
    refresh();
}

pub unsafe fn timer_cancel_first() {
    TIMERS.with_borrow_mut(|v| {
        if let Some((i, _)) = v.iter().enumerate().min_by_key(|(_, t)| t.left()) {
            v.remove(i);
        }
    });
    refresh();
}

pub unsafe fn timer_add_minutes(mins: u64) {
    TIMERS.with_borrow_mut(|v| {
        if let Some((i, _)) = v.iter().enumerate().min_by_key(|(_, t)| t.left()) {
            v[i].total+=Duration::from_secs(mins*60);
            v[i].remaining = v[i].remaining.saturating_add(Duration::from_secs(mins * 60));
        } else if v.len() < 12 {
            v.push(Timer {
                label: format!("{mins}m"),
                total: Duration::from_secs(mins * 60),
                remaining: Duration::from_secs(mins * 60),
                since: Some(Instant::now()),
            });
        }
    });
    SetTimer(CLOCK.get(), 3, 1000, None);
    refresh();
}

pub unsafe fn studio() {
    dashboard::open_tab(dashboard::Tab::Docs);
}
#[test]
fn paused_timer() {
    let mut t = Timer {
        label: "test".into(),
        total: Duration::from_secs(3),
        remaining: Duration::from_secs(3),
        since: Some(Instant::now() - Duration::from_secs(2)),
    };
    t.toggle();
    assert!(t.since.is_none());
    assert!(t.left() <= Duration::from_secs(1));
    assert_eq!(duration(Duration::from_secs(3601)), "01:00:01");
}

pub fn custom_timer(query: &str) -> bool {
    let Some(input) = query.strip_prefix('/') else {
        return false;
    };
    let (minutes, name) = input.split_once(' ').unwrap_or((input, ""));
    let Ok(n) = minutes.parse::<u64>() else {
        return false;
    };
    if !(1..=1440).contains(&n) {
        return false;
    }
    TIMERS.with_borrow_mut(|v| {
        if v.len() >= 12 {
            return false;
        }
        v.push(Timer {
            label: if name.trim().is_empty() {
                format!("{n} min")
            } else {
                name.trim().to_owned()
            },
            total: Duration::from_secs(n * 60),
            remaining: Duration::from_secs(n * 60),
            since: Some(Instant::now()),
        });
        DONE.set(0);
        true
    })
}
#[test]
fn custom_countdown() {
    assert!(!custom_timer("/0"));
    assert!(!custom_timer("/1441"));
    assert!(custom_timer("/45 Study"));
    assert_eq!(TIMERS.with_borrow(|v| v[0].label.clone()), "Study")
}
thread_local! {
static LOW:Cell<bool>=const{Cell::new(false)};
static PREVIOUS:Cell<HWND>=const{Cell::new(null_mut())};
static PREV_CHARGING:Cell<Option<bool>>=const{Cell::new(None)};
static NOTIFIED_FULL:Cell<bool>=const{Cell::new(false)};
static NOTIFIED_40:Cell<bool>=const{Cell::new(false)};
}
pub unsafe fn battery() {
    let mut p = SYSTEM_POWER_STATUS::default();
    if GetSystemPowerStatus(&mut p) == 0 || p.BatteryLifePercent > 100 {
        LOW.set(false);
        return;
    }
    let ac = p.ACLineStatus == 1;
    let pct = p.BatteryLifePercent;
    crate::CHARGING.set(ac && pct < 100);
    LOW.set(!PRIVATE.get() && pct <= 10 && !ac);
    if !PRIVATE.get() {
        match PREV_CHARGING.replace(Some(ac)) {
            Some(false) if ac => {
                NOTIFIED_40.set(false);
                if pct >= 100 {
                    NOTIFIED_FULL.set(true);
                    crate::notch_notify("Battery 100% · Full", 2200);
                } else {
                    crate::notch_notify("Charger connected", 1800);
                }
            }
            Some(true) if !ac => {
                NOTIFIED_FULL.set(false);
                crate::notch_notify("Charger removed", 1800);
            }
            _ => {}
        }
        if ac && pct >= 100 && !NOTIFIED_FULL.get() {
            NOTIFIED_FULL.set(true);
            crate::notch_notify("Battery 100% · Full", 2200);
        } else if pct < 99 {
            NOTIFIED_FULL.set(false);
        }
        if !ac && pct <= 40 && pct > 10 && !NOTIFIED_40.get() {
            NOTIFIED_40.set(true);
            crate::notch_notify(&format!("Low Battery       {pct}%"), 2200);
        } else if pct > 42 || ac {
            NOTIFIED_40.set(false);
        }
    }
}
pub unsafe fn keyboard() {
    if PRIVATE.get() {
        return;
    }
    let old = GetForegroundWindow();
    if old != PANEL.get() && old != CLOCK.get() {
        PREVIOUS.set(old)
    }
    dashboard::open_home();
    SetForegroundWindow(PANEL.get());
    SetFocus(PANEL.get());
}
pub unsafe fn escape() {
    let target = PREVIOUS.replace(null_mut());
    show(false);
    if !target.is_null() && IsWindowVisible(target) != 0 {
        SetForegroundWindow(target);
    }
}
