use super::*;
use std::{rc::Rc, time::Instant};
use windows_sys::Win32::System::{DataExchange::*, Memory::*};
const LIMIT: usize = 32 * 1024 * 1024;
#[derive(Clone)]
pub struct TempImage(PathBuf);
impl Drop for TempImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
#[derive(Clone)]
pub struct StoredImage {
    pub width: i32,
    pub height: i32,
    pub len: usize,
    file: Rc<TempImage>,
}
impl PartialEq for StoredImage {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.len == other.len
            && (Rc::ptr_eq(&self.file, &other.file)
                || matches!(
                    (std::fs::read(&self.file.0), std::fs::read(&other.file.0)),
                    (Ok(a), Ok(b)) if a == b
                ))
    }
}
fn cache_dir() -> Option<PathBuf> {
    settings::data_dir().map(|dir| dir.join("cache"))
}
pub fn cleanup_stale_images() {
    // DynoPill is single-instance, so any other pid's cached DIB is leftover from a crash/force-kill.
    let prefix = "dynopill-clip-";
    let mine = format!("dynopill-clip-{}-", std::process::id());
    let Some(dir) = cache_dir() else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(prefix) && name.ends_with(".dib") && !name.starts_with(&mine) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
impl StoredImage {
    pub fn from_dib(bytes: Vec<u8>) -> Option<Self> {
        use std::io::Write;
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if bytes.len() < 40 {
            return None;
        }
        let dir = cache_dir()?;
        std::fs::create_dir_all(&dir).ok()?;
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("dynopill-clip-{}-{seq}.dib", std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
        file.write_all(&bytes).ok()?;
        Some(Self {
            width: number(&bytes, 4),
            height: number(&bytes, 8),
            len: bytes.len(),
            file: Rc::new(TempImage(path)),
        })
    }
    pub fn load(&self) -> Option<Vec<u8>> {
        std::fs::read(&self.file.0).ok()
    }
    /// Downsample to a tiny 24x24 32-bit DIB (~2.3 KB) so thumbnail caching never bloats RAM.
    pub fn load_thumb(&self) -> Option<Vec<u8>> {
        let src = self.load()?;
        let (sw, sh_raw) = (number(&src, 4), number(&src, 8));
        let sh = sh_raw.abs();
        if sw <= 0 || sh <= 0 || src.len() < 40 + (sw as usize) * (sh as usize) * 4 {
            return None;
        }
        const T: i32 = 24;
        let mut dst = vec![0u8; 40 + (T * T * 4) as usize];
        dst[0..4].copy_from_slice(&40u32.to_le_bytes());
        dst[4..8].copy_from_slice(&T.to_le_bytes());
        dst[8..12].copy_from_slice(&(-T).to_le_bytes()); // top-down
        dst[12..14].copy_from_slice(&1u16.to_le_bytes());
        dst[14..16].copy_from_slice(&32u16.to_le_bytes());
        for dy in 0..T {
            let sy = (dy as i64 * sh as i64 / T as i64) as i32;
            let src_row = if sh_raw > 0 { sh - 1 - sy } else { sy } as usize;
            for dx in 0..T {
                let sx = (dx as i64 * sw as i64 / T as i64) as usize;
                let si = 40 + (src_row * sw as usize + sx) * 4;
                let di = 40 + ((dy * T + dx) as usize) * 4;
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
        Some(dst)
    }
}
#[derive(Clone, PartialEq)]
pub enum Content {
    Path(Vec<u16>),
    Text(String),
    Image(StoredImage),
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
            Self::Image(img) => format!(
                "Screenshot   {} × {}",
                img.width,
                img.height.unsigned_abs()
            ),
        }
    }
    fn bytes(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Image(img) => img.len,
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
    removed: Vec<(usize, Item)>,
}

#[test]
fn undo_restores_only_the_last_removal_without_duplicates() {
    let mut history = History::default();
    history.add(Content::Text("first".into()));
    history.add(Content::Text("second".into()));
    history.clear_clips();
    history.add(Content::Text("second".into()));
    assert_eq!(history.undo(60), 1);
    assert_eq!(history.list[0].value.title(), "second");
    assert_eq!(history.list[1].value.title(), "first");
    assert!(!history.can_undo());
}
impl History {
    pub fn current(&self) -> Option<Item> {
        self.list.get(self.index).cloned()
    }
    pub fn clear_clips(&mut self) {
        self.remove_matching(|item| !file(&item.value));
    }
    pub fn clear_shelf(&mut self) {
        self.remove_matching(|item| file(&item.value));
    }
    fn remove_matching(&mut self, mut matches: impl FnMut(&Item) -> bool) {
        let mut index = 0;
        let mut removed = Vec::new();
        self.list.retain(|item| {
            let take = matches(item);
            if take {
                removed.push((index, item.clone()));
            }
            index += 1;
            !take
        });
        if !removed.is_empty() {
            self.removed = removed;
        }
        self.index = 0;
    }
    pub fn remove(&mut self, index: usize) {
        if index < self.list.len() {
            self.removed = vec![(index, self.list.remove(index))];
            self.index = 0;
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.removed.is_empty()
    }
    pub fn undo(&mut self, lifetime: u64) -> usize {
        let mut restored = 0;
        for (index, item) in std::mem::take(&mut self.removed) {
            let is_file = file(&item.value);
            if (!is_file && item.created.elapsed().as_secs() >= lifetime)
                || self.list.iter().any(|entry| entry.value == item.value)
                || self.list.iter().filter(|entry| file(&entry.value) == is_file).count()
                    >= if is_file { 50 } else { 20 }
                || self.list.iter().map(|entry| entry.value.bytes()).sum::<usize>()
                    + item.value.bytes() > LIMIT
            {
                continue;
            }
            self.list.insert(index.min(self.list.len()), item);
            restored += 1;
        }
        self.index = 0;
        restored
    }
    pub fn expire(&mut self, seconds: u64) {
        self.list
            .retain(|x| file(&x.value) || x.created.elapsed().as_secs() < seconds);
        self.removed.retain(|(_, x)| file(&x.value) || x.created.elapsed().as_secs() < seconds);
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
// Keep one internal format for the existing thumbnail, paste, and PNG export code.
pub(crate) fn image_buffer(width: i32, height: i32) -> Option<Vec<u8>> {
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height.unsigned_abs()) {
        return None;
    }
    let len = 40 + width as usize * height.unsigned_abs() as usize * 4;
    if len > LIMIT {
        return None;
    }
    let mut image = vec![0; len];
    image[0..4].copy_from_slice(&40u32.to_le_bytes());
    image[4..8].copy_from_slice(&width.to_le_bytes());
    image[8..12].copy_from_slice(&height.to_le_bytes());
    image[12] = 1;
    image[14] = 32;
    Some(image)
}

fn normalize_dib(bytes: Vec<u8>) -> Option<Vec<u8>> {
    if valid_image(&bytes) {
        return Some(bytes);
    }
    if bytes.len() < 40 {
        return None;
    }
    let header = number(&bytes, 0) as usize;
    let compression = number(&bytes, 16);
    let depth = u16::from_le_bytes(bytes[14..16].try_into().ok()?);
    if !matches!(header, 40 | 52 | 56 | 108 | 124)
        || header > bytes.len()
        || bytes[12..14] != [1, 0]
        || !matches!((compression, depth), (0, 24 | 32) | (3, 32))
    {
        return None;
    }
    let width = number(&bytes, 4);
    let height = number(&bytes, 8);
    let mut image = image_buffer(width, height)?;
    let mut offset = header;
    let masks = if compression == 3 {
        if bytes.len() < 52 {
            return None;
        }
        offset = offset.max(52);
        let masks = [
            number(&bytes, 48) as u32,
            number(&bytes, 44) as u32,
            number(&bytes, 40) as u32,
        ];
        if masks.contains(&0)
            || masks[0] & masks[1] != 0
            || masks[0] & masks[2] != 0
            || masks[1] & masks[2] != 0
        {
            return None;
        }
        Some(masks)
    } else {
        None
    };
    let entries = u32::try_from(number(&bytes, 32)).ok()? as usize;
    offset = offset.checked_add(entries.checked_mul(4)?)?;
    let pixel_bytes = usize::from(depth / 8);
    let stride = (width as usize * pixel_bytes + 3) & !3;
    let end = offset.checked_add(stride * height.unsigned_abs() as usize)?;
    let pixels = bytes.get(offset..end)?;
    // A packed V5 profile follows the pixel array. Skip unusual layouts.
    if header == 124 && number(&bytes, 116) != 0 && (number(&bytes, 112) as usize) < end {
        return None;
    }
    for (row, dst) in pixels
        .chunks_exact(stride)
        .zip(image[40..].chunks_exact_mut(width as usize * 4))
    {
        for (src, dst) in row.chunks_exact(pixel_bytes).zip(dst.chunks_exact_mut(4)) {
            if let Some(masks) = masks {
                let pixel = u32::from_le_bytes(src.try_into().ok()?);
                for (channel, mask) in dst.iter_mut().zip(masks) {
                    let shift = mask.trailing_zeros();
                    let max = mask >> shift;
                    let value = (pixel & mask) >> shift;
                    *channel =
                        ((u64::from(value) * 255 + u64::from(max) / 2) / u64::from(max)) as u8;
                }
            } else {
                dst[..3].copy_from_slice(&src[..3]);
            }
            dst[3] = 255;
        }
    }
    Some(image)
}

fn normalize_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits { bytes: LIMIT });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let width = i32::try_from(reader.info().width).ok()?;
    let height = i32::try_from(reader.info().height).ok()?;
    let mut image = image_buffer(width, -height)?;
    let size = reader.output_buffer_size()?;
    if size > LIMIT {
        return None;
    }
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).ok()?;
    if frame.width != width as u32 || frame.height != height as u32 {
        return None;
    }
    let channels = frame.color_type.samples();
    for (src, dst) in pixels[..frame.buffer_size()]
        .chunks_exact(channels)
        .zip(image[40..].chunks_exact_mut(4))
    {
        match src {
            [r, g, b] | [r, g, b, _] => dst.copy_from_slice(&[*b, *g, *r, 255]),
            [gray] | [gray, _] => dst.copy_from_slice(&[*gray, *gray, *gray, 255]),
            _ => return None,
        }
    }
    Some(image)
}

unsafe fn read() -> Option<Content> {
    let excl =
        RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
    if excl != 0 && IsClipboardFormatAvailable(excl) != 0 {
        return None;
    }
    for name in ["PNG", "image/png"] {
        let format = RegisterClipboardFormatW(wide(name).as_ptr());
        if format != 0
            && IsClipboardFormatAvailable(format) != 0
            && let Some(image) = bytes(format).and_then(|b| normalize_png(&b)).and_then(StoredImage::from_dib)
        {
            return Some(Content::Image(image));
        }
    }
    for format in [CF_DIBV5, CF_DIB].map(u32::from) {
        if IsClipboardFormatAvailable(format) != 0
            && let Some(image) = bytes(format).and_then(normalize_dib).and_then(StoredImage::from_dib)
        {
            return Some(Content::Image(image));
        }
    }
    let b = bytes(u32::from(CF_UNICODETEXT))?;
    let units: Vec<_> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
        .take_while(|c| *c != 0)
        .collect();
    let text = String::from_utf16(&units).ok()?;
    (!sensitive(&text)).then_some(Content::Text(text))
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
        Content::Image(img) => {
            let Some(bytes) = img.load() else { return false };
            tmp = bytes;
            (u32::from(CF_DIB), &tmp)
        }
        Content::Text(s) => {
            tmp = wide(s).into_iter().flat_map(u16::to_le_bytes).collect();
            (u32::from(CF_UNICODETEXT), &tmp)
        }
        Content::Path(path) => {
            // DROPFILES followed by a UTF-16 file list, terminated with a second NUL.
            let mut drop = vec![0; 20];
            drop[0] = 20;
            drop[16] = 1;
            drop.extend(path.iter().chain(std::iter::once(&0)).flat_map(|unit| unit.to_le_bytes()));
            tmp = drop;
            (u32::from(CF_HDROP), &tmp)
        }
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
    if scale <= 0.0 {
        return;
    }
    let (a, d) = (
        (w as f64 * scale).round().max(1.0) as i32,
        (h as f64 * scale).round().max(1.0) as i32,
    );
    let x = r.left + (r.right - r.left - a) / 2;
    let y = r.top + (r.bottom - r.top - d) / 2;
    let mut origin = POINT::default();
    let previous_mode = SetStretchBltMode(dc, HALFTONE as i32);
    let restore_origin = previous_mode != 0 && SetBrushOrgEx(dc, x, y, &mut origin) != 0;
    StretchDIBits(
        dc,
        x,
        y,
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
    if restore_origin {
        SetBrushOrgEx(dc, origin.x, origin.y, null_mut());
    }
    if previous_mode != 0 {
        SetStretchBltMode(dc, previous_mode);
    }
}
#[cfg(test)]
pub fn save(v: &Content, dest: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::fs::File::create_new(dest)?;
    match v {
        Content::Path(p) => {
            std::io::copy(&mut std::fs::File::open(path(p))?, &mut out)?;
        }
        Content::Text(s) => out.write_all(s.as_bytes())?,
        Content::Image(img) => {
            let b = img.load().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "cached screenshot missing"))?;
            let (w, h) = (number(&b, 4) as usize, number(&b, 8));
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
    save(&Content::Image(StoredImage::from_dib(b).unwrap()), &f).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&f).unwrap()))
        .read_info()
        .unwrap();
    let mut pixels = [0; 3];
    reader.next_frame(&mut pixels).unwrap();
    assert_eq!(pixels, [255, 0, 0]);
    std::fs::remove_file(f).unwrap();
}

#[test]
fn screenshot_formats_normalize_to_preview_bitmap() {
    let mut dib = vec![0; 128];
    dib[0..4].copy_from_slice(&124u32.to_le_bytes());
    dib[4..8].copy_from_slice(&1u32.to_le_bytes());
    dib[8..12].copy_from_slice(&(-1i32).to_le_bytes());
    dib[12] = 1;
    dib[14] = 32;
    dib[16] = 3;
    dib[40..44].copy_from_slice(&0x00ff0000u32.to_le_bytes());
    dib[44..48].copy_from_slice(&0x0000ff00u32.to_le_bytes());
    dib[48..52].copy_from_slice(&0x000000ffu32.to_le_bytes());
    dib[124..].copy_from_slice(&[40, 120, 220, 0]);
    assert!(normalize_dib(dib[..127].to_vec()).is_none());
    let image = normalize_dib(dib).unwrap();
    assert!(valid_image(&image));
    assert_eq!(&image[40..], &[40, 120, 220, 255]);

    let mut png_data = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_data, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[220, 120, 40, 255]).unwrap();
    writer.finish().unwrap();
    assert_eq!(normalize_png(&png_data).unwrap(), image);
}
