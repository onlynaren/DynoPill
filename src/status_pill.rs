use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use windows_sys::Win32::{
    NetworkManagement::WiFi::*,
    System::{
        Power::{
            HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
            UnregisterPowerSettingNotification,
        },
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
        SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Muted,
    SoundOn(i32),
    Volume(i32),
    Brightness(u32),
    WifiConnected,
    WifiOff,
    Airplane(bool),
    CapsLock(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wifi {
    Connected,
    Disconnected,
    Off,
}

thread_local! {
    static AUDIO: Cell<Option<(i32, bool)>> = const { Cell::new(None) };
    static BRIGHTNESS: Cell<Option<u32>> = const { Cell::new(None) };
    static WIFI: Cell<Option<Wifi>> = const { Cell::new(None) };
    static AIRPLANE: Cell<Option<bool>> = const { Cell::new(None) };
    static CAPS: Cell<Option<bool>> = const { Cell::new(None) };
    static WIFI_QUERY: RefCell<Option<Receiver<Option<Wifi>>>> = const { RefCell::new(None) };
    static METER: Cell<Option<(f32, f32, std::time::Instant)>> = const { Cell::new(None) };
}

pub fn reset() {
    AUDIO.set(None);
    BRIGHTNESS.set(None);
    WIFI.set(None);
    AIRPLANE.set(None);
    CAPS.set(None);
    WIFI_QUERY.set(None);
    METER.set(None);
    if STATUS_PILL.replace(None).is_some() {
        NOTCH_ALERT.set(None);
    }
}

fn audio_change(previous: (i32, bool), current: (i32, bool)) -> Option<Status> {
    let (volume, _) = current;
    match (previous, current) {
        ((_, false), (_, true)) => Some(Status::Muted),
        ((_, true), (_, false)) => Some(Status::SoundOn(volume)),
        ((old, false), (_, false)) if old != volume => Some(Status::Volume(volume)),
        _ => None,
    }
}

unsafe fn notify(status: Status) {
    if PRIVATE.get() || PASS_THROUGH.get() || HIDDEN_FOR_FS.get() || !settings::yes("alerts") {
        return;
    }
    if IsWindowVisible(PANEL.get()) != 0 {
        if dashboard::active() {
            dashboard::toast(&status.label());
            InvalidateRect(PANEL.get(), null(), 0);
        }
    } else {
        let duration = if matches!(status, Status::Airplane(_)) {
            2800
        } else {
            1400
        };
        show_notch_alert("", duration, Some(status));
    }
}

pub unsafe fn poll(tick: u32) {
    if !settings::yes("alerts") {
        reset();
        return;
    }
    {
        let on = (GetKeyState(VK_CAPITAL as i32) & 1) != 0;
        if let Some(old) = CAPS.replace(Some(on))
            && old != on
        {
            notify(Status::CapsLock(on));
        }
    }
    if tick % 6 == 0 {
        let current = airplane_mode();
        if let (Some(old), Some(new)) = (AIRPLANE.replace(current), current)
            && old != new
        {
            notify(Status::Airplane(new));
        }
    }
    if tick % 6 == 0 {
        let current = sysctrl::get_volume();
        let previous = AUDIO.replace(current);
        if let (Some(old), Some(new)) = (previous, current)
            && let Some(status) = audio_change(old, new)
            && (IsWindowVisible(PANEL.get()) == 0 || GetAsyncKeyState(VK_LBUTTON as i32) >= 0)
        {
            notify(status);
        }
    }

    let result = WIFI_QUERY.with_borrow_mut(|pending| {
        let query = pending.as_ref()?;
        let result = match query.try_recv() {
            Ok(value) => Some(value),
            Err(TryRecvError::Disconnected) => Some(None),
            Err(TryRecvError::Empty) => return None,
        };
        *pending = None;
        result
    });
    if let Some(current) = result {
        let previous = WIFI.replace(current);
        if !matches!(STATUS_PILL.get(), Some(Status::Airplane(_))) {
            match (previous, current) {
                (Some(old), Some(Wifi::Connected)) if old != Wifi::Connected => {
                    notify(Status::WifiConnected)
                }
                (Some(old), Some(Wifi::Off)) if old != Wifi::Off => notify(Status::WifiOff),
                _ => {}
            }
        }
    }
    if tick % 40 == 0 && WIFI_QUERY.with_borrow(|pending| pending.is_none()) {
        let (send, receive) = mpsc::channel();
        WIFI_QUERY.set(Some(receive));
        std::thread::spawn(move || {
            let _ = send.send(unsafe { wifi_state() });
        });
    }
}

fn airplane_mode() -> Option<bool> {
    let mut value = 0u32;
    let mut bytes = std::mem::size_of_val(&value) as u32;
    // Read the global switch state, which is independent of individual radios.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\RadioManagement\\SystemRadioState"),
            null(),
            RRF_RT_REG_DWORD,
            null_mut(),
            std::ptr::from_mut(&mut value).cast(),
            &mut bytes,
        )
    };
    match (result, value) {
        (0, 0) => Some(false),
        (0, 1) => Some(true),
        _ => None,
    }
}

unsafe fn wifi_state() -> Option<Wifi> {
    let mut handle = null_mut();
    let mut version = 0;
    if WlanOpenHandle(2, null(), &mut version, &mut handle) != 0 {
        return None;
    }
    let mut list = null_mut();
    let result = if WlanEnumInterfaces(handle, null(), &mut list) == 0 && !list.is_null() {
        let interfaces = std::slice::from_raw_parts(
            std::ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
            (*list).dwNumberOfItems as usize,
        );
        if interfaces
            .iter()
            .any(|info| info.isState == wlan_interface_state_connected)
        {
            Some(Wifi::Connected)
        } else if interfaces.is_empty() {
            None
        } else if interfaces
            .iter()
            .all(|info| radio_off(handle, &info.InterfaceGuid))
        {
            Some(Wifi::Off)
        } else {
            Some(Wifi::Disconnected)
        }
    } else {
        None
    };
    if !list.is_null() {
        WlanFreeMemory(list.cast());
    }
    WlanCloseHandle(handle, null());
    result
}

unsafe fn radio_off(handle: HANDLE, interface: &GUID) -> bool {
    let mut data = null_mut();
    let mut size = 0;
    if WlanQueryInterface(
        handle,
        interface,
        wlan_intf_opcode_radio_state,
        null(),
        &mut size,
        &mut data,
        null_mut(),
    ) != 0
        || data.is_null()
    {
        return false;
    }
    let off = radio_payload_is_off(data.cast(), size as usize);
    WlanFreeMemory(data);
    off
}

unsafe fn radio_payload_is_off(data: *const u8, size: usize) -> bool {
    let offset = std::mem::offset_of!(WLAN_RADIO_STATE, PhyRadioState);
    if size < offset {
        return false;
    }
    let count = data.cast::<u32>().read_unaligned() as usize;
    let available = (size - offset) / std::mem::size_of::<WLAN_PHY_RADIO_STATE>();
    count > 0
        && count <= WLAN_MAX_PHY_INDEX as usize
        && count <= available
        && (0..count).all(|i| {
            let phy = data
                .add(offset)
                .cast::<WLAN_PHY_RADIO_STATE>()
                .add(i)
                .read_unaligned();
            phy.dot11HardwareRadioState == dot11_radio_state_off
                || phy.dot11SoftwareRadioState == dot11_radio_state_off
        })
}

pub unsafe fn register_brightness(window: HWND) -> HPOWERNOTIFY {
    RegisterPowerSettingNotification(window, &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, 0)
}

pub unsafe fn unregister_brightness(handle: HPOWERNOTIFY) {
    if handle != 0 {
        UnregisterPowerSettingNotification(handle);
    }
}

pub unsafe fn power_setting(payload: LPARAM) {
    if payload == 0 || PRIVATE.get() {
        return;
    }
    let event = &*(payload as *const POWERBROADCAST_SETTING);
    let id = event.PowerSetting;
    let brightness = GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
    if id.data1 != brightness.data1
        || id.data2 != brightness.data2
        || id.data3 != brightness.data3
        || id.data4 != brightness.data4
    {
        return;
    }
    let p = std::ptr::addr_of!(event.Data).cast::<u8>();
    let percent = match event.DataLength {
        1 => u32::from(*p),
        4 => p.cast::<u32>().read_unaligned(),
        _ => return,
    };
    if percent <= 100
        && BRIGHTNESS
            .replace(Some(percent))
            .is_some_and(|old| old != percent)
    {
        notify(Status::Brightness(percent));
    }
}

impl Status {
    pub fn same_meter(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Volume(_), Self::Volume(_)) | (Self::Brightness(_), Self::Brightness(_))
        )
    }

    fn level(self) -> Option<u32> {
        match self {
            Self::Volume(pct) => Some(pct.clamp(0, 100) as u32),
            Self::Brightness(pct) => Some(pct.min(100)),
            _ => None,
        }
    }

    pub fn update_meter(previous: Option<Self>, next: Option<Self>) {
        if let (Some(old), Some(new)) = (previous, next)
            && old.same_meter(new)
            && let (Some(from), Some(to)) = (old.level(), new.level())
            && settings::yes("motion")
        {
            METER.set(Some((
                meter_fill(from),
                to as f32,
                std::time::Instant::now(),
            )));
        } else {
            METER.set(None);
        }
    }

    fn label(self) -> String {
        match self {
            Self::Muted => "Silent".into(),
            Self::SoundOn(pct) => format!("Sound On · {pct}%"),
            Self::Volume(pct) => format!("Volume · {pct}%"),
            Self::Brightness(pct) => format!("Brightness · {pct}%"),
            Self::WifiConnected => "Wi-Fi Connected".into(),
            Self::WifiOff => "Wi-Fi Off".into(),
            Self::Airplane(true) => "Airplane Mode On".into(),
            Self::Airplane(false) => "Airplane Mode Off".into(),
            Self::CapsLock(true) => "Caps Lock On".into(),
            Self::CapsLock(false) => "Caps Lock Off".into(),
        }
    }

    pub unsafe fn draw(self, dc: HDC, rect: RECT, dpi: i32, alpha: f32) {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha == 0.0 {
            return;
        }
        let s = |n: f32| n * dpi as f32 / 96.0;
        let cy = rect.bottom as f32 / 2.0;
        let cx = s(24.0);
        let color = match self {
            Self::Muted => 0xff7772,
            Self::WifiOff => 0x999ba3,
            Self::Airplane(true) => 0xffaa48,
            Self::Airplane(false) => 0xa8aab2,
            Self::CapsLock(false) => 0x999ba3,
            _ => 0xf5f5f7,
        };
        let tint = |rgb| ((alpha * 255.0).round() as u32) << 24 | rgb;
        let level = self.level();
        if let Some(canvas) = sysctrl::AaCanvas::new(dc) {
            let p = |x, y| (cx + s(x), cy + s(y));
            let line = |from, to| canvas.stroke_line(from, to, s(1.6), tint(color));
            match self {
                Self::CapsLock(on) => {
                    // Up-arrow + baseline bar (classic Caps Lock glyph)
                    line(p(0.0, -7.0), p(-6.0, -1.0));
                    line(p(0.0, -7.0), p(6.0, -1.0));
                    line(p(-6.0, -1.0), p(-2.5, -1.0));
                    line(p(6.0, -1.0), p(2.5, -1.0));
                    line(p(-2.5, -1.0), p(-2.5, 4.0));
                    line(p(2.5, -1.0), p(2.5, 4.0));
                    line(p(-2.5, 4.0), p(2.5, 4.0));
                    if on {
                        canvas.fill_round_rect(
                            cx - s(3.2),
                            cy + s(6.0),
                            s(6.4),
                            s(2.0),
                            s(1.0),
                            tint(color),
                        );
                    } else {
                        line(p(-3.2, 7.0), p(3.2, 7.0));
                    }
                    // Right-side status pill indicator matching the concept sheet
                    canvas.fill_round_rect(
                        rect.right as f32 - s(29.0),
                        cy - s(3.5),
                        s(14.0),
                        s(7.0),
                        s(3.5),
                        if on { tint(0xf5f5f7) } else { ((alpha * 64.0).round() as u32) << 24 | 0xffffff },
                    );
                }
                Self::Airplane(on) => {
                    let outline = [
                        (-10.0, 0.0),
                        (-8.0, -3.0),
                        (-5.0, -1.5),
                        (-1.0, -1.5),
                        (-4.0, -8.0),
                        (-1.0, -8.0),
                        (4.0, -1.5),
                        (8.0, -1.5),
                        (10.0, 0.0),
                        (8.0, 1.5),
                        (4.0, 1.5),
                        (-1.0, 8.0),
                        (-4.0, 8.0),
                        (-1.0, 1.5),
                        (-5.0, 1.5),
                        (-8.0, 3.0),
                        (-10.0, 0.0),
                    ];
                    for edge in outline.windows(2) {
                        line(p(edge[0].0, edge[0].1), p(edge[1].0, edge[1].1));
                    }
                    if !on {
                        line(p(-10.0, -8.0), p(10.0, 8.0));
                    }
                }
                Self::WifiConnected | Self::WifiOff => {
                    for radius in [5.0, 9.0, 13.0] {
                        canvas.stroke_arc(
                            cx,
                            cy + s(7.0),
                            s(radius),
                            227.0,
                            86.0,
                            s(1.6),
                            tint(color),
                        );
                    }
                    canvas.fill_circle(cx, cy + s(7.0), s(1.6), tint(color));
                    if self == Self::WifiOff {
                        line(p(-9.0, -8.0), p(9.0, 8.0));
                    } else {
                        canvas.stroke_arc(
                            rect.right as f32 - s(20.0),
                            cy,
                            s(5.0),
                            0.0,
                            359.0,
                            s(1.5),
                            tint(0x5cde8f),
                        );
                    }
                }
                Self::Brightness(_) => {
                    canvas.stroke_arc(cx, cy, s(4.5), 0.0, 359.0, s(1.5), tint(color));
                    for i in 0..8 {
                        let theta = i as f32 * std::f32::consts::FRAC_PI_4;
                        let (y, x) = theta.sin_cos();
                        line(p(x * 7.0, y * 7.0), p(x * 9.0, y * 9.0));
                    }
                }
                _ => {
                    if self == Self::Muted {
                        canvas.fill_round_rect(
                            s(9.0),
                            cy - s(12.0),
                            s(30.0),
                            s(24.0),
                            s(12.0),
                            ((alpha * 55.0) as u32) << 24 | 0xd9514c,
                        );
                    }
                    let outline = [
                        (-8.0, -3.0),
                        (-4.0, -3.0),
                        (1.0, -7.0),
                        (1.0, 7.0),
                        (-4.0, 3.0),
                        (-8.0, 3.0),
                        (-8.0, -3.0),
                    ];
                    for edge in outline.windows(2) {
                        line(p(edge[0].0, edge[0].1), p(edge[1].0, edge[1].1));
                    }
                    if self == Self::Muted {
                        line(p(-9.0, -8.0), p(9.0, 8.0));
                    } else {
                        for radius in [5.0, 9.0] {
                            canvas.stroke_arc(cx, cy, s(radius), -43.0, 86.0, s(1.4), tint(color));
                        }
                    }
                }
            }
            if let Some(pct) = level {
                let left = s(48.0);
                let width = (rect.right as f32 - s(62.0) - left).max(0.0);
                if width > 0.0 {
                    canvas.fill_round_rect(
                        left,
                        cy - s(3.0),
                        width,
                        s(6.0),
                        s(3.0),
                        tint(0x34343a),
                    );
                    let fill = meter_fill(pct);
                    if fill > 0.0 {
                        canvas.fill_round_rect(
                            left,
                            cy - s(3.0),
                            width * fill / 100.0,
                            s(6.0),
                            s(3.0),
                            tint(color),
                        );
                    }
                }
            }
        }
        let (label, left, right, align) = if let Some(pct) = level {
            (
                format!("{pct}%"),
                rect.right - s(58.0) as i32,
                rect.right - s(14.0) as i32,
                DT_RIGHT,
            )
        } else if self == Self::Muted {
            (
                self.label(),
                s(46.0) as i32,
                rect.right - s(17.0) as i32,
                DT_RIGHT,
            )
        } else {
            (
                self.label(),
                s(45.0) as i32,
                rect.right - s(33.0) as i32,
                DT_LEFT,
            )
        };
        let fade = |shift| (((color >> shift) & 255_u32) as f32 * alpha).round() as u32;
        let font = sysctrl::notch_text_font(dpi, 14, 500);
        let old = SelectObject(dc, font);
        SetTextColor(dc, fade(16) | fade(8) << 8 | fade(0) << 16);
        let mut text_rect = RECT {
            left,
            right,
            top: 0,
            bottom: rect.bottom,
        };
        DrawTextW(
            dc,
            wide(&label).as_mut_ptr(),
            -1,
            &mut text_rect,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        DeleteObject(font);
    }
}

fn meter_fill(level: u32) -> f32 {
    METER.get().map_or(level as f32, |(from, to, start)| {
        let t = (start.elapsed().as_secs_f32() / 0.12).clamp(0.0, 1.0);
        from + (to - from) * (1.0 - (1.0 - t).powi(3))
    })
}

#[test]
fn audio_status_distinguishes_mute_and_volume() {
    assert_eq!(audio_change((40, false), (40, true)), Some(Status::Muted));
    assert_eq!(
        audio_change((40, true), (67, false)),
        Some(Status::SoundOn(67))
    );
    assert_eq!(
        audio_change((40, false), (75, false)),
        Some(Status::Volume(75))
    );
    assert_eq!(audio_change((40, true), (75, true)), None);
    assert_eq!(audio_change((40, false), (40, false)), None);
}

#[test]
fn status_pill_previews() {
    let statuses = [
        Status::Muted,
        Status::SoundOn(67),
        Status::Volume(75),
        Status::Brightness(60),
        Status::WifiConnected,
        Status::WifiOff,
        Status::Airplane(true),
        Status::Airplane(false),
        Status::CapsLock(true),
        Status::CapsLock(false),
    ];
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        assert!(!dc.is_null());
        for dpi in [96, 144] {
            let (width, height) = (284 * dpi / 96, 42 * dpi / 96);
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            assert!(!bitmap.is_null());
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let rect = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let mut preview = Vec::new();
            for status in statuses {
                let previous = SelectObject(dc, bitmap);
                FillRect(dc, &rect, GetStockObject(BLACK_BRUSH));
                SetBkMode(dc, TRANSPARENT as i32);
                status.draw(dc, rect, dpi, 1.0);
                SelectObject(dc, previous);
                let mut pixels = vec![0u8; (width * height * 4) as usize];
                assert_eq!(
                    GetDIBits(
                        dc,
                        bitmap,
                        0,
                        height as u32,
                        pixels.as_mut_ptr().cast(),
                        &mut info,
                        DIB_RGB_COLORS
                    ),
                    height
                );
                let mut icon = false;
                let mut label = false;
                for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
                    if pixel[..3].iter().any(|&value| value > 70) {
                        if i % (width as usize) < (44 * dpi / 96) as usize {
                            icon = true;
                        } else {
                            label = true;
                        }
                    }
                    pixel.swap(0, 2);
                    pixel[3] = 255;
                }
                assert!(icon && label, "{status:?} at {dpi} DPI");
                preview.extend(pixels);
            }
            DeleteObject(bitmap);
            let mut encoder = png::Encoder::new(
                std::fs::File::create(format!("target/status-pills-{dpi}.png")).unwrap(),
                width as u32,
                height as u32 * statuses.len() as u32,
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&preview)
                .unwrap();
        }
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
}

#[test]
fn compact_wifi_radio_payload_distinguishes_off_from_unknown() {
    #[repr(C)]
    struct RadioSample {
        count: u32,
        phy: WLAN_PHY_RADIO_STATE,
    }
    let mut sample = RadioSample {
        count: 1,
        phy: WLAN_PHY_RADIO_STATE {
            dwPhyIndex: 0,
            dot11SoftwareRadioState: dot11_radio_state_off,
            dot11HardwareRadioState: dot11_radio_state_on,
        },
    };
    let size = std::mem::size_of::<RadioSample>();
    unsafe {
        assert!(radio_payload_is_off(
            std::ptr::from_ref(&sample).cast(),
            size
        ));
        assert!(!radio_payload_is_off(
            std::ptr::from_ref(&sample).cast(),
            size - 1
        ));
        sample.phy.dot11SoftwareRadioState = dot11_radio_state_unknown;
        assert!(!radio_payload_is_off(
            std::ptr::from_ref(&sample).cast(),
            size
        ));
    }
}
