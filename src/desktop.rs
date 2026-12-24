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
type Response = (String, Option<String>, Option<Vec<u8>>);
#[derive(Clone, Copy, Default)]
struct Playback {
    position: i64,
    length: i64,
    playing: bool,
    sampled: Option<Instant>,
    rate: f64,
}
thread_local!{static PLAYBACK:Cell<Playback>=Cell::new(Playback::default());}
pub fn playback()->(i64,i64,bool){
    let state = PLAYBACK.get();
    let elapsed = state.sampled.map_or(0.0, |when| when.elapsed().as_secs_f64());
    let advance = if state.playing { elapsed * state.rate } else { 0.0 };
    let position = (state.position as f64 / 10_000_000.0 + advance) as i64;
    let length = state.length / 10_000_000;
    (position.clamp(0, length), length, state.playing)
}
#[test]
fn playback_position_advances_only_while_playing() {
    let sampled = Some(Instant::now() - std::time::Duration::from_millis(2500));
    PLAYBACK.set(Playback {
        position: 460_000_000,
        length: 1_370_000_000,
        playing: true,
        sampled,
        rate: 1.0,
    });
    assert_eq!(playback(), (48, 137, true));
    let state = PLAYBACK.get();
    PLAYBACK.set(Playback { playing: false, ..state });
    assert_eq!(playback(), (46, 137, false));
    PLAYBACK.set(Playback { playing: true, ..Default::default() });
    assert_eq!(playback(), (0, 0, true));
}
thread_local! {
static HOOK:Cell<HWINEVENTHOOK>=const{Cell::new(null_mut())};
static PLAYER:RefCell<Option<String>>=const{RefCell::new(None)};
static MEDIA:RefCell<Option<Receiver<(Response,Playback)>>>=const{RefCell::new(None)};
static TRACK:RefCell<String>=const{RefCell::new(String::new())};
static ARTWORK:RefCell<Option<Vec<u8>>>=const{RefCell::new(None)};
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
    PLAYBACK.set(Playback::default());
    TRACK.set(String::new());
    ARTWORK.set(None);
    SEARCH.set(String::new());
    LAST.set(None);
}
pub fn track() -> String {
    TRACK.with_borrow(Clone::clone)
}
pub unsafe fn draw_artwork(dc: HDC, rect: RECT) -> bool {
    ARTWORK.with_borrow(|image| {
        if let Some(image) = image {
            history::preview(dc, image, rect);
            true
        } else {
            false
        }
    })
}

fn media_artwork(properties: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform,
        ColorManagementMode, ExifOrientationMode,
    };
    let stream = properties.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    if !(1..=8 * 1024 * 1024).contains(&stream.Size().ok()?) {
        return None;
    }
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    let (width, height) = (decoder.PixelWidth().ok()?, decoder.PixelHeight().ok()?);
    let longest = width.max(height);
    if width == 0 || height == 0 || longest > 8192 {
        return None;
    }
    let scale = 128.min(longest);
    let width = (width * scale / longest).max(1);
    let height = (height * scale / longest).max(1);
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(width).ok()?;
    transform.SetScaledHeight(height).ok()?;
    let pixels = decoder.GetPixelDataTransformedAsync(
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Ignore,
        &transform,
        ExifOrientationMode::IgnoreExifOrientation,
        ColorManagementMode::ColorManageToSRgb,
    ).ok()?.join().ok()?.DetachPixelData().ok()?;
    let mut image = history::image_buffer(width as i32, -(height as i32))?;
    if image.len() - 40 != pixels.len() {
        return None;
    }
    image[40..].copy_from_slice(&pixels);
    Some(image)
}

fn command(action: i32, chosen: Option<String>, artwork: bool) -> windows::core::Result<Response> {
    let m = Manager::RequestAsync()?.join()?;
    let mut session = m.GetCurrentSession()?;
    let mut player = chosen;
    if action == 66 || player.is_some() {
        let sessions = m.GetSessions()?;
        let count = sessions.Size()?;
        if count == 0 {
            return Ok(("No available player".into(), None, None));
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
            return Ok(("Player disconnected".into(), None, None));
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
        return Ok(("Control unavailable for this player".into(), player, None));
    }
    let info = session.GetPlaybackInfo().ok();
    let playing = info.as_ref().and_then(|p| p.PlaybackStatus().ok())
        == Some(windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
    let mut state = Playback { playing, ..Default::default() };
    if let Ok(t) = session.GetTimelineProperties()
        && let (Ok(pos), Ok(end)) = (t.Position(), t.EndTime())
        && end.Duration > 0
    {
        let rate = info.and_then(|p| p.PlaybackRate().ok())
            .and_then(|rate| rate.Value().ok())
            .filter(|rate| rate.is_finite() && *rate > 0.0).unwrap_or(1.0);
        let mut now = FILETIME::default();
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        let now = (i64::from(now.dwHighDateTime) << 32) | i64::from(now.dwLowDateTime);
        let age = t.LastUpdatedTime().ok().filter(|time| time.UniversalTime > 0)
            .map_or(0.0, |time| now.saturating_sub(time.UniversalTime).max(0) as f64);
        state.position = pos.Duration.max(0);
        state.length = end.Duration;
        state.sampled = Some(Instant::now());
        state.rate = rate;
        if playing {
            state.position = state.position.saturating_add((age * rate) as i64).min(state.length);
        }
    }
    PLAYBACK.set(state);
    let p = session.TryGetMediaPropertiesAsync()?.join()?;
    Ok((
        format!("{}   ·   {}", p.Title()?, p.Artist()?)
            .chars()
            .take(120)
            .collect(),
        player,
        if artwork { media_artwork(&p) } else { None },
    ))
}
pub unsafe fn media(action: i32) {
    if MEDIA.with_borrow(|x| x.is_some()) {
        return;
    }
    let (tx, rx) = mpsc::channel();
    MEDIA.set(Some(rx));
    if action != 60 {
        TRACK.set("Reading current media session…".into());
    }
    let chosen = PLAYER.with_borrow(Clone::clone);
    let artwork = dashboard::showing_home();
    std::thread::spawn(move || unsafe {
        let result = RoInitialize(RO_INIT_MULTITHREADED).and_then(|_| {
            let text = command(action, chosen, artwork);
            RoUninitialize();
            text
        });
        let _ = tx.send((result.unwrap_or_else(|_| ("Nothing playing".into(), None, None)),PLAYBACK.get()));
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
    if let Some(Ok(((s, player, artwork),state))) = result
        && !PRIVATE.get()
    {
        PLAYBACK.set(state);
        PLAYER.set(player);
        TRACK.set(s);
        ARTWORK.set(artwork);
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
