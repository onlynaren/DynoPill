use super::*;
use std::{rc::Rc, time::Instant};
use windows_sys::Win32::System::{DataExchange::*, Memory::*};
const LIMIT: usize = 32 * 1024 * 1024;
#[derive(Clone, PartialEq)]
pub enum Content {
    Path(Vec<u16>),
    Text(String),
    Image(Vec<u8>),
}
#[derive(Clone)]
pub struct Item {
    pub value: Rc<Content>,
    pub pin: bool,
    pub(crate) created: Instant,
}
impl Content {
    pub fn title(&self) -> String {
        match self {
            Self::Path(p) => path(p)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Self::Text(s) => s
                .chars()
                .take(120)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
            Self::Image(b) => format!(
                "Screenshot   {} × {}",
                number(b, 4),
                number(b, 8).unsigned_abs()
            ),
        }
    }
    fn bytes(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Image(b) => b.len(),
            _ => 0,
        }
    }
}
pub fn path(p: &[u16]) -> PathBuf {
    OsString::from_wide(&p[..p.len() - 1]).into()
}
pub fn file(v: &Content) -> bool {
    matches!(v, Content::Path(_))
}
#[derive(Default)]
pub struct History {
    pub list: Vec<Item>,
    pub index: usize,
}
impl History {
    pub fn current(&self) -> Option<Item> {
        self.list.get(self.index).cloned()
    }
    pub fn clear_clips(&mut self) {
        self.list.retain(|x| file(&x.value));
        self.index = 0;
    }
    pub fn expire(&mut self, seconds: u64) {
        self.list
            .retain(|x| file(&x.value) || x.created.elapsed().as_secs() < seconds);
        self.index = self.index.min(self.list.len().saturating_sub(1))
    }
    pub fn add(&mut self, v: Content) -> bool {
        let is_file = file(&v);
        if v.bytes() > LIMIT {
            return false;
        }
        let mut next = self.list.clone();
        let mut pin = false;
        next.retain(|x| {
            if *x.value == v {
                pin = x.pin;
                false
            } else {
                true
            }
        });
        while next.iter().filter(|x| file(&x.value) == is_file).count()
            >= if is_file { 50 } else { 20 }
            || next.iter().map(|x| x.value.bytes()).sum::<usize>() + v.bytes() > LIMIT
        {
            let Some(i) = next
                .iter()
                .rposition(|x| !x.pin && file(&x.value) == is_file)
            else {
                return false;
            };
            next.remove(i);
        }
        next.insert(
            0,
            Item {
                value: Rc::new(v),
                pin,
                created: Instant::now(),
            },
        );
        self.list = next;
        self.index = 0;
        true
    }
}
fn number(b: &[u8], i: usize) -> i32 {
    i32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn valid_image(b: &[u8]) -> bool {
    if b.len() < 40
        || number(b, 0) != 40
        || number(b, 16) != 0
        || b[12..16] != [1, 0, 32, 0]
        || number(b, 32) != 0
    {
        return false;
    }
    let (w, h) = (number(b, 4), number(b, 8).unsigned_abs());
    w > 0
        && w <= 16384
        && h > 0
        && h <= 16384
        && 40 + w as usize * h as usize * 4 <= b.len()
        && b.len() <= LIMIT
}
fn sensitive(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    s.is_empty()
        || [
            "password",
            "token",
            "secret",
            "private key",
            "api_key",
            "api-key",
            "bearer ",
            "sk-",
            "ghp_",
            "github_pat_",
            "otp",
        ]
        .iter()
        .any(|k| s.contains(k))
        || (s.len() <= 12 && s.chars().filter(char::is_ascii_digit).count() >= 4)
        || (s.len() >= 24
            && !s.contains(char::is_whitespace)
            && !s.starts_with("https://")
            && !s.starts_with("http://"))
}
// Copy bounded clipboard bytes while the global allocation remains locked.
unsafe fn bytes(fmt: u32) -> Option<Vec<u8>> {
    let h = GetClipboardData(fmt);
    if h.is_null() {
        return None;
    }
    let n = GlobalSize(h);
    if !(1..=LIMIT).contains(&n) {
        return None;
    }
    let p = GlobalLock(h);
    if p.is_null() {
        return None;
    }
    let b = std::slice::from_raw_parts(p.cast::<u8>(), n).to_vec();
    GlobalUnlock(h);
    Some(b)
}
unsafe fn read() -> Option<Content> {
    let excl = RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
    if excl != 0 && IsClipboardFormatAvailable(excl) != 0 {
        return None;
    }
    if IsClipboardFormatAvailable(13) != 0 {
        let b = bytes(13)?;
        let units: Vec<_> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .take_while(|c| *c != 0)
            .collect();
        let s = String::from_utf16(&units).ok()?;
        if !sensitive(&s) {
            return Some(Content::Text(s));
        }
    } else if IsClipboardFormatAvailable(8) != 0 {
        let b = bytes(8)?;
        if valid_image(&b) {
            return Some(Content::Image(b));
        }
    } else if IsClipboardFormatAvailable(17) != 0 {
        let b = bytes(17)?;
        if valid_image(&b) {
            return Some(Content::Image(b));
        }
    }
    None
}
pub unsafe fn capture(h: HWND) -> Option<Content> {
    if GetClipboardOwner() == h || OpenClipboard(h) == 0 {
        return None;
    }
    let result = if allowed_source(GetClipboardOwner()) {
        read()
    } else {
        None
    };
    CloseClipboard();
    result
}
pub unsafe fn copy(h: HWND, v: &Content) -> bool {
    let tmp: Vec<u8>;
    let (fmt, b): (u32, &[u8]) = match v {
        Content::Image(b) => (8, b),
        Content::Text(s) => {
            tmp = wide(s).into_iter().flat_map(u16::to_le_bytes).collect();
            (13, &tmp)
        }
        Content::Path(_) => return false,
    };
    let mem = GlobalAlloc(GMEM_MOVEABLE, b.len());
    if mem.is_null() {
        return false;
    }
    let dst = GlobalLock(mem);
    if dst.is_null() {
        GlobalFree(mem);
        return false;
    }
    std::ptr::copy_nonoverlapping(b.as_ptr(), dst.cast(), b.len());
    GlobalUnlock(mem);
    let mut ok = false;
    if OpenClipboard(h) != 0 {
        ok = EmptyClipboard() != 0 && !SetClipboardData(fmt, mem).is_null();
        CloseClipboard();
    }
    if !ok {
        GlobalFree(mem);
    }
    ok
}
pub unsafe fn preview(dc: HDC, b: &[u8], r: RECT) {
    let (w, h) = (number(b, 4), number(b, 8).abs());
    let scale = ((r.right - r.left) as f64 / w as f64).min((r.bottom - r.top) as f64 / h as f64);
    let (a, d) = ((w as f64 * scale) as i32, (h as f64 * scale) as i32);
    StretchDIBits(
        dc,
        (r.left + r.right - a) / 2,
        r.top,
        a,
        d,
        0,
        0,
        w,
        h,
        b[40..].as_ptr().cast(),
        b.as_ptr().cast(),
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}
pub fn save(v: &Content, dest: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::fs::File::create_new(dest)?;
    match v {
        Content::Path(p) => {
            std::io::copy(&mut std::fs::File::open(path(p))?, &mut out)?;
        }
        Content::Text(s) => out.write_all(s.as_bytes())?,
        Content::Image(b) => {
            let (w, h) = (number(b, 4) as usize, number(b, 8));
            let mut pixels = Vec::new();
            for y in 0..h.unsigned_abs() as usize {
                let row = if h > 0 { h as usize - 1 - y } else { y };
                let start = 40 + row * w * 4;
                for px in b[start..start + w * 4].as_chunks::<4>().0 {
                    pixels.extend([px[2], px[1], px[0]])
                }
            }
            let mut enc = png::Encoder::new(&mut out, w as u32, h.unsigned_abs());
            enc.set_color(png::ColorType::Rgb);
            let mut writer = enc.write_header()?;
            writer.write_image_data(&pixels)?;
            writer.finish()?;
        }
    }
    out.sync_all()
}
#[test]
fn retention() {
    let mut h = History::default();
    for i in 0..25 {
        h.add(Content::Text(i.to_string()));
    }
    assert_eq!(h.list.len(), 20);
    h.add(Content::Text("12".into()));
    assert_eq!(h.list.len(), 20);
    h.list[0].pin = true;
    h.expire(0);
    assert!(h.list.is_empty());
}
#[test]
fn filtering() {
    assert!(sensitive("123456"));
    assert!(sensitive("Bearer abc"));
    assert!(!sensitive("shopping list"));
    assert!(!valid_image(&[0; 40]));
}

#[test]
fn pin_limit() {
    let mut h = History::default();
    for i in 0..20 {
        assert!(h.add(Content::Text(i.to_string())));
        h.list[0].pin = true;
    }
    assert!(!h.add(Content::Text("no room".into())));
    assert_eq!(h.list.len(), 20);
    assert!(h.add(Content::Path(wide(r"C:\example.txt"))));
    h.clear_clips();
    assert_eq!(h.list.len(), 1);
}
#[test]
fn dib_export() {
    let mut b = vec![0u8; 44];
    b[0] = 40;
    b[4] = 1;
    b[8] = 1;
    b[12] = 1;
    b[14] = 32;
    b[42] = 255;
    assert!(valid_image(&b));
    assert!(!valid_image(&b[..43]));
    let f = std::env::temp_dir().join(format!("island-{}-{}.png", std::process::id(), unsafe {
        GetTickCount64()
    }));
    save(&Content::Image(b), &f).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&f).unwrap()))
        .read_info()
        .unwrap();
    let mut pixels = [0; 3];
    reader.next_frame(&mut pixels).unwrap();
    assert_eq!(pixels, [255, 0, 0]);
    std::fs::remove_file(f).unwrap();
}
