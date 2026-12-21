use super::*;
use std::{
    sync::mpsc::{self, Receiver},
    time::Instant,
};
use windows::{
    Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::Win32::{
    NetworkManagement::IpHelper::*, System::Threading::GetSystemTimes, UI::Accessibility::*,
};
type Response = (String, Option<String>);
thread_local!{static PLAYBACK:Cell<(i64,i64,bool)>=const{Cell::new((0,0,false))};}
pub fn playback()->(i64,i64,bool){PLAYBACK.get()}
thread_local! {
static HOOK:Cell<HWINEVENTHOOK>=const{Cell::new(null_mut())};
static PLAYER:RefCell<Option<String>>=const{RefCell::new(None)};
static MEDIA:RefCell<Option<Receiver<(Response,(i64,i64,bool))>>>=const{RefCell::new(None)};
static TRACK:RefCell<String>=const{RefCell::new(String::new())};
static LAST:Cell<Option<(u64,u64,u64,Instant)>>=const{Cell::new(None)};
pub static SEARCH:RefCell<String>=const{RefCell::new(String::new())};
pub static AWARE:Cell<bool>=const{Cell::new(true)};
}
pub unsafe fn awareness(on: bool) {
    let hook = HOOK.replace(null_mut());
    if !hook.is_null() {
        UnhookWinEvent(hook);
    }
    if on && AWARE.get() {
        HOOK.set(SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        ));
        evaluate(GetForegroundWindow())
    } else {
        ShowWindow(CLOCK.get(), SW_SHOWNOACTIVATE);
    }
}
unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    _: u32,
    h: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if !PRIVATE.get() && AWARE.get() {
        evaluate(h)
    }
}
unsafe fn evaluate(h: HWND) {
    let mut r = RECT::default();
    let mut class = [0; 64];
    let n = GetClassNameW(h, class.as_mut_ptr(), 64);
    let class = String::from_utf16_lossy(&class[..n as usize]);
    let screen = display().0;
    let full = GetWindowRect(h, &mut r) != 0
        && r.left == screen.left
        && r.top == screen.top
        && r.right == screen.right
        && r.bottom == screen.bottom
        && !matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd")
        && GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION == 0;
    let excluded =
        EXCLUDE.with_borrow(|x| !x.is_empty() && source(h).is_some_and(|s| x.contains(&s)));
    if full || excluded {
        show(false);
        ShowWindow(CLOCK.get(), SW_HIDE);
    } else {
        ShowWindow(CLOCK.get(), SW_SHOWNOACTIVATE);
    }
}
pub fn clear() {
    PLAYER.set(None);
    MEDIA.set(None);
    PLAYBACK.set((0,0,false));
    TRACK.set(String::new());
    SEARCH.set(String::new());
    LAST.set(None);
}
pub fn track() -> String {
    TRACK.with_borrow(Clone::clone)
}
fn command(action: i32, chosen: Option<String>) -> windows::core::Result<Response> {
    let m = Manager::RequestAsync()?.join()?;
    let mut session = m.GetCurrentSession()?;
    let mut player = chosen;
    if action == 66 || player.is_some() {
        let sessions = m.GetSessions()?;
        let count = sessions.Size()?;
        if count == 0 {
            return Ok(("No available player".into(), None));
        }
        let name = player
            .clone()
            .unwrap_or(session.SourceAppUserModelId()?.to_string());
        let mut index = None;
        for i in 0..count {
            if sessions.GetAt(i)?.SourceAppUserModelId()? == name {
                index = Some(i);
                break;
            }
        }
        if index.is_none() && action != 66 {
            return Ok(("Player disconnected".into(), None));
        }
        let i = if action == 66 {
            (index.unwrap_or(0) + 1) % count
        } else {
            index.unwrap_or(0)
        };
        session = sessions.GetAt(i)?;
        player = Some(session.SourceAppUserModelId()?.to_string());
    }
    let ok = match action {
        61 => session.TrySkipPreviousAsync()?.join()?,
        62 => session.TryTogglePlayPauseAsync()?.join()?,
        63 => session.TrySkipNextAsync()?.join()?,
        64 | 65 => {
            let t = session.GetTimelineProperties()?;
            let pos = t.Position()?.Duration + if action == 64 { -100000000 } else { 100000000 };
            session
                .TryChangePlaybackPositionAsync(pos.max(0).min(t.EndTime()?.Duration))?
                .join()?
        }
        _ => true,
    };
    if !ok {
        return Ok(("Control unavailable for this player".into(), player));
    }
    if let Ok(t)=session.GetTimelineProperties(){
        let playing=session.GetPlaybackInfo().and_then(|p|p.PlaybackStatus()).is_ok_and(|s|s==windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
        PLAYBACK.set((t.Position()?.Duration.max(0)/10000000,t.EndTime()?.Duration.max(0)/10000000,playing));
    }
    let p = session.TryGetMediaPropertiesAsync()?.join()?;
    Ok((
        format!("{}   ·   {}", p.Title()?, p.Artist()?)
            .chars()
            .take(120)
            .collect(),
        player,
    ))
}
pub unsafe fn media(action: i32) {
    if MEDIA.with_borrow(|x| x.is_some()) {
        return;
    }
    let (tx, rx) = mpsc::channel();
    MEDIA.set(Some(rx));
    TRACK.set("Reading current media session…".into());
    let chosen = PLAYER.with_borrow(Clone::clone);
    std::thread::spawn(move || unsafe {
        let result = RoInitialize(RO_INIT_MULTITHREADED).and_then(|_| {
            let text = command(action, chosen);
            RoUninitialize();
            text
        });
        let _ = tx.send((result.unwrap_or_else(|_| ("Nothing playing".into(), None)),playback()));
    });
    SetTimer(CLOCK.get(), 6, 200, None);
    InvalidateRect(PANEL.get(),null(),0);
}
pub unsafe fn poll() {
    let result = MEDIA.with_borrow(|r| r.as_ref().map(|rx| rx.try_recv()));
    if matches!(result, Some(Err(mpsc::TryRecvError::Empty))) {
        return;
    }
    MEDIA.set(None);
    KillTimer(CLOCK.get(), 6);
    if let Some(Ok(((s, player),state))) = result
        && !PRIVATE.get()
    {
        PLAYBACK.set(state);
        PLAYER.set(player);
        TRACK.set(s);
        refresh()
    }
}
pub unsafe fn agent_windows() -> Vec<(HWND, String)> {
    unsafe extern "system" fn add(h: HWND, l: LPARAM) -> i32 {
        if IsWindowVisible(h) != 0
            && let Some(s) = source(h)
            && matches!(
                s.as_str(),
                "claude.exe" | "codex.exe" | "antigravity.exe" | "opencode.exe"
            )
        {
            let v = &mut *(l as *mut Vec<(HWND, String)>);
            v.push((h, s));
            return (v.len() < 20) as i32;
        }
        1
    }
    let mut results = Vec::new();
    EnumWindows(
        Some(add),
        (&mut results as *mut Vec<(HWND, String)>) as isize,
    );
    results
}
pub unsafe fn system_rate() -> String {
    fn value(t: FILETIME) -> u64 {
        ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
    }
    let (mut i, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if GetSystemTimes(&mut i, &mut k, &mut u) == 0 {
        return String::new();
    }
    let idle = value(i);
    let total = value(k) + value(u);
    let mut table = null_mut();
    let mut bytes = 0;
    if GetIfTable2(&mut table) == 0 {
        for row in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
        {
            if row.Type != 24 {
                bytes += row.InOctets + row.OutOctets;
            }
        }
        FreeMibTable(table.cast());
    }
    let now = Instant::now();
    let Some((a, b, c, t)) = LAST.get() else {
        LAST.set(Some((idle, total, bytes, now)));
        return "Sampling…".into();
    };
    let seconds = t.elapsed().as_secs_f64();
    if seconds >= 0.8 {
        LAST.set(Some((idle, total, bytes, now)));
    }
    let cpu = 100.0 * (1.0 - idle.saturating_sub(a) as f64 / total.saturating_sub(b).max(1) as f64);
    format!(
        "CPU {:.0}%  ·  I/O {:.1} MB/s",
        cpu.max(0.),
        bytes.saturating_sub(c) as f64 / seconds.max(0.01) / 1e6
    )
}
thread_local! {
pub static SCREEN:Cell<usize>=const{Cell::new(0)};
pub static SCALE:Cell<i32>=const{Cell::new(100)};
pub static ACCENT:Cell<u32>=const{Cell::new(0xD8D8D8)};
}
pub unsafe fn screens() -> Vec<(RECT, i32)> {
    unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> i32 {
        let mut m = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        if GetMonitorInfoW(h, &mut m) != 0 {
            let mut dpi = GetDpiForSystem();
            let mut dy = 0;
            GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let out = &mut *(l as *mut Vec<(RECT, i32)>);
            let pair = (m.rcMonitor, dpi.max(96) as i32);
            if m.dwFlags & 1 != 0 {
                out.insert(0, pair)
            } else {
                out.push(pair)
            }
        }
        1
    }
    let mut out = vec![];
    EnumDisplayMonitors(
        null_mut(),
        null(),
        Some(collect),
        (&mut out as *mut Vec<(RECT, i32)>) as isize,
    );
    if out.is_empty() {
        out.push((
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            },
            GetDpiForSystem() as i32,
        ))
    }
    out
}
pub unsafe fn display() -> (RECT, i32) {
    let v = screens();
    v.get(SCREEN.get()).copied().unwrap_or(v[0])
}
pub unsafe fn dpi(h: HWND) -> i32 {
    let base=GetDpiForWindow(h).max(96) as i32 * SCALE.get() / 100;
    if h==PANEL.get() && incoming::active(){let (r,_)=display();incoming::panel_dpi(base,r.right-r.left)}else if h==PANEL.get() && dashboard::active(){let (r,_)=display();dashboard::panel_dpi(base,r.right-r.left)}else{base}
}
