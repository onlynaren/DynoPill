use super::*;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};
use windows_sys::Win32::{
    System::Registry::{HKEY_CLASSES_ROOT, RegCloseKey, RegOpenKeyExW},
    UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW},
};

pub const WM_DOCS_DONE: u32 = WM_APP + 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const WORD_EXTS: &[&str] = &["doc", "docx", "docm", "dot", "dotx", "odt", "rtf", "txt"];
const OFFICE_EXTS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "odt", "rtf", "txt", "xls", "xlsx", "ods", "ppt", "pptx",
    "odp",
];

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Word,
    LibreOffice,
}

struct ResultMsg {
    ok: bool,
    status: String,
    output: Option<PathBuf>,
}

static PENDING: Mutex<Vec<ResultMsg>> = Mutex::new(Vec::new());

thread_local! {
    pub static OPEN: Cell<bool> = const { Cell::new(false) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static HOT_CARD: Cell<usize> = const { Cell::new(usize::MAX) };
    static STATUS_MSG: RefCell<String> = const { RefCell::new(String::new()) };
    static RECENT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static ENGINE: Cell<Option<Option<Engine>>> = const { Cell::new(None) };
}

fn has_word() -> bool {
    unsafe {
        let mut key = null_mut();
        let ok = RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            wide("Word.Application").as_ptr(),
            0,
            0x20019, // KEY_READ
            &mut key,
        ) == 0;
        if ok && !key.is_null() {
            RegCloseKey(key);
        }
        ok
    }
}

fn libreoffice_path() -> Option<PathBuf> {
    for env in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(root) = std::env::var(env) {
            let p = PathBuf::from(root)
                .join("LibreOffice")
                .join("program")
                .join("soffice.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn detect_engine() -> Option<Engine> {
    ENGINE.with(|c| {
        if let Some(cached) = c.get() {
            return cached;
        }
        let e = if has_word() {
            Some(Engine::Word)
        } else if libreoffice_path().is_some() {
            Some(Engine::LibreOffice)
        } else {
            None
        };
        c.set(Some(e));
        e
    })
}

fn default_status() -> String {
    match detect_engine() {
        Some(Engine::Word) => {
            "Converting with Microsoft Word  ·  files stay on this PC  ·  results go next to the original".into()
        }
        Some(Engine::LibreOffice) => {
            "Converting with LibreOffice  ·  files stay on this PC  ·  results go next to the original".into()
        }
        None => "Install Microsoft Word or free LibreOffice to convert locally".into(),
    }
}

pub unsafe fn toggle() {
    if PRIVATE.get() {
        return;
    }
    let next = !OPEN.get() || IsWindowVisible(PANEL.get()) == 0;
    OPEN.set(next);
    PEEK.set(false);
    HOT_CARD.set(usize::MAX);
    if next {
        if STATUS_MSG.with_borrow(|s| s.is_empty()) {
            STATUS_MSG.set(default_status());
        }
        incoming::reset();
        let panel = PANEL.get();
        layout(panel, false);
        ShowWindow(panel, SW_SHOWNOACTIVATE);
        InvalidateRect(panel, null(), 0);
    } else {
        show(false);
    }
}

pub unsafe fn close() {
    OPEN.set(false);
    HOT_CARD.set(usize::MAX);
}

pub fn active() -> bool {
    OPEN.get() && !PRIVATE.get()
}

pub unsafe fn on_done() {
    let items: Vec<ResultMsg> = PENDING
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    if items.is_empty() {
        return;
    }
    BUSY.set(false);
    for m in items {
        STATUS_MSG.set(m.status);
        if m.ok
            && let Some(path) = m.output
        {
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("file").to_string();
            let msg = match ext_lower(&path).as_str() {
                "pdf" => format!("PDF Ready \u{00B7} {fname}"),
                "docx" | "doc" => format!("Word Ready \u{00B7} {fname}"),
                _ => format!("Saved \u{00B7} {fname}"),
            };
            crate::notch_notify(&msg, 2400);
            RECENT.with_borrow_mut(|list| {
                list.retain(|p| p != &path);
                list.insert(0, path);
                if list.len() > 6 {
                    list.truncate(6);
                }
            });
        }
    }
    InvalidateRect(PANEL.get(), null(), 0);
}

fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

fn unique_target(input: &Path, new_ext: &str) -> PathBuf {
    let dir = input.parent().unwrap_or_else(|| Path::new("."));
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("converted");
    let first = dir.join(format!("{stem}.{new_ext}"));
    if !first.exists() {
        return first;
    }
    for i in 2..=999 {
        let candidate = dir.join(format!("{stem} ({i}).{new_ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn run_word_com(input: &Path, output: &Path, to_pdf: bool) -> Result<(), String> {
    let in_s = ps_quote(&input.to_string_lossy());
    let out_s = ps_quote(&output.to_string_lossy());
    let action = if to_pdf {
        format!("$doc.ExportAsFixedFormat({out_s}, 17)")
    } else {
        format!("$doc.SaveAs2({out_s}, 16)")
    };
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $w = New-Object -ComObject Word.Application; \
         try {{ \
           $w.Visible = $false; \
           $w.DisplayAlerts = 0; \
           $w.ScreenUpdating = $false; \
           try {{ $w.Options.CheckSpellingAsYouType = $false; $w.Options.CheckGrammarAsYouType = $false; $w.Options.BackgroundSave = $false }} catch {{ }}; \
           $doc = $w.Documents.Open({in_s}, $false, $true, $false); \
           try {{ {action} }} finally {{ $doc.Close($false) }} \
         }} finally {{ \
           try {{ $w.Quit($false) }} catch {{ }}; \
           [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($w) \
         }}"
    );
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to start PowerShell: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Microsoft Word conversion failed".into()
        } else {
            err.lines().next().unwrap_or("Word error").into()
        });
    }
    if !output.is_file() {
        return Err("Converter finished without producing a file".into());
    }
    Ok(())
}

fn run_libreoffice(input: &Path, output: &Path, to_pdf: bool) -> Result<(), String> {
    let soffice = libreoffice_path()
        .ok_or_else(|| "LibreOffice not found".to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("dynopill-conv-{stamp}"));
    let profile_dir = std::env::temp_dir().join("dynopill-lo-profile");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("Temp folder error: {e}"))?;
    let profile_url = format!(
        "file:///{}",
        profile_dir.to_string_lossy().replace('\\', "/")
    );
    let mut cmd = Command::new(soffice);
    cmd.arg(format!("-env:UserInstallation={profile_url}"))
        .args(["--headless", "--norestore", "--nologo"]);
    if !to_pdf {
        cmd.arg("--infilter=writer_pdf_import")
            .args(["--convert-to", "docx:MS Word 2007 XML"]);
    } else {
        cmd.args(["--convert-to", "pdf"]);
    }
    cmd.arg("--outdir")
        .arg(&tmp_dir)
        .arg(input)
        .creation_flags(CREATE_NO_WINDOW);
    let res = cmd.output();
    let result = match res {
        Ok(out) if out.status.success() => {
            let produced = std::fs::read_dir(&tmp_dir)
                .ok()
                .and_then(|mut it| it.find_map(|e| e.ok().map(|e| e.path())))
                .filter(|p| p.is_file());
            match produced {
                Some(p) => std::fs::rename(&p, output)
                    .or_else(|_| -> std::io::Result<()> {
                        std::fs::copy(&p, output)?;
                        let _ = std::fs::remove_file(&p);
                        Ok(())
                    })
                    .map_err(|e| format!("Could not save output: {e}")),
                None => Err("LibreOffice didn't produce a file".into()),
            }
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() {
                "LibreOffice conversion failed".into()
            } else {
                err.lines().next().unwrap_or("LibreOffice error").into()
            })
        }
        Err(e) => Err(format!("Failed to start LibreOffice: {e}")),
    };
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

pub unsafe fn start_convert(input: PathBuf, to_pdf: bool) {
    if BUSY.get() {
        STATUS_MSG.set("Already converting a file… please wait".into());
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    }
    let ext = ext_lower(&input);
    let engine = if to_pdf {
        if WORD_EXTS.contains(&ext.as_str()) && has_word() {
            Some(Engine::Word)
        } else if OFFICE_EXTS.contains(&ext.as_str()) && libreoffice_path().is_some() {
            Some(Engine::LibreOffice)
        } else if !OFFICE_EXTS.contains(&ext.as_str()) {
            STATUS_MSG.set(format!("Unsupported file type: .{ext}"));
            InvalidateRect(PANEL.get(), null(), 0);
            return;
        } else {
            STATUS_MSG.set(default_status());
            InvalidateRect(PANEL.get(), null(), 0);
            return;
        }
    } else {
        if ext != "pdf" {
            STATUS_MSG.set("Drop a .pdf file for PDF → Word".into());
            InvalidateRect(PANEL.get(), null(), 0);
            return;
        }
        detect_engine()
    };
    let Some(engine) = engine else {
        STATUS_MSG.set(default_status());
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    };
    let output = unique_target(&input, if to_pdf { "pdf" } else { "docx" });
    let name = input
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let out_name = output
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output")
        .to_string();
    let eng_label = match engine {
        Engine::Word => "Word",
        Engine::LibreOffice => "LibreOffice",
    };
    BUSY.set(true);
    STATUS_MSG.set(format!("Converting {name} with {eng_label}…"));
    InvalidateRect(PANEL.get(), null(), 0);
    let panel = PANEL.get() as usize;
    std::thread::spawn(move || {
        let res = match engine {
            Engine::Word => run_word_com(&input, &output, to_pdf),
            Engine::LibreOffice => run_libreoffice(&input, &output, to_pdf),
        };
        let msg = match res {
            Ok(()) => ResultMsg {
                ok: true,
                status: format!("Done  ·  saved {out_name} next to the original"),
                output: Some(output),
            },
            Err(e) => ResultMsg {
                ok: false,
                status: format!("Failed: {e}"),
                output: None,
            },
        };
        if let Ok(mut q) = PENDING.lock() {
            q.push(msg);
        }
        PostMessageW(panel as HWND, WM_DOCS_DONE, 0, 0);
    });
}

pub unsafe fn open_editor() {
    if let Some(p) = pick_file("PDF files\0*.pdf\0All files\0*.*\0") {
        start_pdf_to_md(p);
    }
}

fn run_word_pdf_to_md(input: &Path, output: &Path) -> Result<(), String> {
    let in_s = ps_quote(&input.to_string_lossy());
    let out_s = ps_quote(&output.to_string_lossy());
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $w = New-Object -ComObject Word.Application; \
         $sb = New-Object System.Text.StringBuilder; \
         try {{ \
           $w.Visible = $false; \
           $w.DisplayAlerts = 0; \
           $w.ScreenUpdating = $false; \
           try {{ $w.Options.CheckSpellingAsYouType = $false; $w.Options.CheckGrammarAsYouType = $false; $w.Options.Pagination = $false }} catch {{ }}; \
           $doc = $w.Documents.Open({in_s}, $false, $true, $false); \
           try {{ \
             $all = $doc.Content.Text; \
             foreach ($raw in ($all -split \"[\\r\\n]+\")) {{ \
               $txt = ($raw -replace \"\\a\", '').Trim(); \
               if (-not $txt) {{ continue }}; \
               [void]$sb.AppendLine($txt + \"`n\") \
             }} \
           }} finally {{ $doc.Close($false) }} \
         }} finally {{ \
           try {{ $w.Quit($false) }} catch {{ }}; \
           [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($w) \
         }}; \
         [System.IO.File]::WriteAllText({out_s}, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))"
    );
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to start PowerShell: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "PDF to .md failed".into()
        } else {
            err.lines().next().unwrap_or("Word error").into()
        });
    }
    if !output.is_file() {
        return Err("Converter finished without producing a .md file".into());
    }
    Ok(())
}

fn run_lo_pdf_to_md(input: &Path, output: &Path) -> Result<(), String> {
    let soffice = libreoffice_path().ok_or_else(|| "Install Microsoft Word or LibreOffice".to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("dynopill-md-{stamp}"));
    let profile_dir = std::env::temp_dir().join("dynopill-lo-profile");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("Temp folder error: {e}"))?;
    let profile_url = format!("file:///{}", profile_dir.to_string_lossy().replace('\\', "/"));
    let res = Command::new(soffice)
        .arg(format!("-env:UserInstallation={profile_url}"))
        .args(["--headless", "--norestore", "--nologo", "--infilter=writer_pdf_import", "--convert-to", "txt:Text (encoded):UTF8", "--outdir"])
        .arg(&tmp_dir)
        .arg(input)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let result = match res {
        Ok(out) if out.status.success() => {
            let produced = std::fs::read_dir(&tmp_dir)
                .ok()
                .and_then(|mut it| it.find_map(|e| e.ok().map(|e| e.path())))
                .filter(|p| p.is_file());
            match produced {
                Some(p) => std::fs::read_to_string(&p)
                    .and_then(|text| std::fs::write(output, text))
                    .map_err(|e| format!("Could not save .md: {e}")),
                None => Err("LibreOffice didn't produce text".into()),
            }
        }
        Ok(_) => Err("LibreOffice PDF text extraction failed".into()),
        Err(e) => Err(format!("Failed to start LibreOffice: {e}")),
    };
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

pub unsafe fn start_pdf_to_md(input: PathBuf) {
    if BUSY.get() {
        STATUS_MSG.set("Already converting a file… please wait".into());
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    }
    if ext_lower(&input) != "pdf" {
        STATUS_MSG.set("Drop a .pdf file for PDF \u{2192} .md".into());
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    }
    let Some(engine) = detect_engine() else {
        STATUS_MSG.set(default_status());
        InvalidateRect(PANEL.get(), null(), 0);
        return;
    };
    let output = unique_target(&input, "md");
    let name = input.file_name().and_then(|s| s.to_str()).unwrap_or("file").to_string();
    let out_name = output.file_name().and_then(|s| s.to_str()).unwrap_or("output.md").to_string();
    BUSY.set(true);
    STATUS_MSG.set(format!("Extracting Markdown from {name}…"));
    InvalidateRect(PANEL.get(), null(), 0);
    let panel = PANEL.get() as usize;
    std::thread::spawn(move || {
        let res = match engine {
            Engine::Word => run_word_pdf_to_md(&input, &output),
            Engine::LibreOffice => run_lo_pdf_to_md(&input, &output),
        };
        let msg = match res {
            Ok(()) => ResultMsg {
                ok: true,
                status: format!("Done  ·  saved {out_name} next to the original"),
                output: Some(output),
            },
            Err(e) => ResultMsg {
                ok: false,
                status: format!("Failed: {e}"),
                output: None,
            },
        };
        if let Ok(mut q) = PENDING.lock() {
            q.push(msg);
        }
        PostMessageW(panel as HWND, WM_DOCS_DONE, 0, 0);
    });
}

unsafe fn open_studio_fallback() {
    open_editor();
}

unsafe fn pick_file(filter: &str) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut filter_w: Vec<u16> = filter.encode_utf16().collect();
    filter_w.push(0);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: PANEL.get(),
        lpstrFilter: filter_w.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut ofn) != 0 {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(OsString::from_wide(&buf[..len])))
    } else {
        None
    }
}

pub unsafe fn receive(drop: HDROP) {
    receive_offset(drop, 0, 0);
}

pub unsafe fn receive_offset(drop: HDROP, ox: i32, oy: i32) {
    let mut pt = POINT::default();
    DragQueryPoint(drop, &mut pt);
    let dpi = desktop::dpi(PANEL.get());
    let x = pt.x * 96 / dpi - ox;
    let y = pt.y * 96 / dpi - oy;
    let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
    let mut first = None;
    if n > 0 && !PRIVATE.get() {
        let mut p = vec![0u16; 32768];
        let len = DragQueryFileW(drop, 0, p.as_mut_ptr(), 32768) as usize;
        p.truncate(len);
        first = Some(PathBuf::from(OsString::from_wide(&p)));
    }
    DragFinish(drop);
    let Some(path) = first else { return };
    if y <= 116 {
        let card = card_at(x);
        match card {
            0 => start_convert(path, true),
            1 => start_convert(path, false),
            2 => open_studio_fallback(),
            _ => {}
        }
    } else {
        let ext = ext_lower(&path);
        if ext == "pdf" {
            start_convert(path, false);
        } else {
            start_convert(path, true);
        }
    }
}

fn card_at(x: i32) -> usize {
    if (16..188).contains(&x) {
        0
    } else if (194..366).contains(&x) {
        1
    } else if (372..544).contains(&x) {
        2
    } else {
        usize::MAX
    }
}

pub unsafe fn hover(x_px: i32, y_px: i32) {
    let dpi = desktop::dpi(PANEL.get());
    let x = x_px * 96 / dpi;
    let y = y_px * 96 / dpi;
    let hit = if (16..=114).contains(&y) {
        card_at(x)
    } else {
        usize::MAX
    };
    if HOT_CARD.replace(hit) != hit {
        InvalidateRect(PANEL.get(), null(), 0);
    }
}

pub unsafe fn click(h: HWND, x_px: i32, y_px: i32) {
    click_offset(h, x_px, y_px, 0, 0);
}

pub unsafe fn click_offset(h: HWND, x_px: i32, y_px: i32, ox: i32, oy: i32) {
    let dpi = desktop::dpi(h);
    let x = x_px * 96 / dpi - ox;
    let y = y_px * 96 / dpi - oy;
    // Card row
    if (16..=114).contains(&y) {
        match card_at(x) {
            0 => {
                if let Some(p) = pick_file(
                    "Documents\0*.doc;*.docx;*.docm;*.dot;*.dotx;*.odt;*.rtf;*.txt;*.xls;*.xlsx;*.ods;*.ppt;*.pptx;*.odp\0All files\0*.*\0",
                ) {
                    start_convert(p, true);
                }
            }
            1 => {
                if let Some(p) = pick_file("PDF files\0*.pdf\0All files\0*.*\0") {
                    start_convert(p, false);
                }
            }
            2 => open_studio_fallback(),
            _ => {}
        }
        return;
    }
    // Clear button (right side of RECENT header)
    if (146..=178).contains(&y) && (490..=546).contains(&x) {
        RECENT.with_borrow_mut(Vec::clear);
        STATUS_MSG.set(default_status());
        InvalidateRect(h, null(), 0);
        return;
    }
    // Back to Shelf link (left side of header? No, let user right-click or click top-left area; also check recent items)
    if (180..=240).contains(&y) {
        let idx = ((x - 16) / 86).max(0) as usize;
        if let Some(path) = RECENT.with_borrow(|list| list.get(idx).cloned()) {
            if path.is_file() {
                open(&path.to_string_lossy());
            } else {
                STATUS_MSG.set("File moved or deleted".into());
                InvalidateRect(h, null(), 0);
            }
        }
        return;
    }
    // Clicking the status bar switches back to Shelf? No, Esc/Ctrl+Alt+O closes; right-click opens menu.
    if y < 14 {
        toggle();
    }
}

pub unsafe fn draw(h: HWND, dc: HDC, rect: RECT) {
    draw_offset(h, dc, rect, 0, 0);
}

pub unsafe fn draw_offset(h: HWND, dc: HDC, _rect: RECT, ox: i32, oy: i32) {
    let dpi = desktop::dpi(h);
    let px = |v: i32| v * dpi / 96;
    let mut old_origin = POINT::default();
    SetWindowOrgEx(dc, -px(ox), -px(oy), &mut old_origin);
    let rect = RECT { left: 0, top: 0, right: px(560), bottom: px(248) };
    let mkfont = |size: i32, weight: i32, name| {
        CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0, name)
    };
    let icon_font = mkfont(20, 400, w!("Segoe MDL2 Assets"));
    let title_font = mkfont(15, 600, w!("Segoe UI"));
    let sub_font = mkfont(10, 400, w!("Segoe UI"));
    let status_font = mkfont(11, 400, w!("Segoe UI"));
    let label_font = mkfont(10, 600, w!("Segoe UI"));
    let tile_font = mkfont(10, 400, w!("Segoe UI"));

    let card_brush = CreateSolidBrush(0x161618);
    let card_hot_brush = CreateSolidBrush(0x232327);
    let card_pen = CreatePen(PS_SOLID as i32, 1, 0x2E2E32);
    let card_hot_pen = CreatePen(PS_SOLID as i32, 1, settings::visible_accent());
    let btn_brush = CreateSolidBrush(0x1C1C1F);
    let badge_pdf = CreateSolidBrush(0x291E8A); // RGB(138,30,41) deep crimson-ish in BGR
    let badge_doc = CreateSolidBrush(0x9C4E1B); // RGB(27,78,156) Word blue in BGR

    let old_font = SelectObject(dc, title_font);
    let old_pen = SelectObject(dc, card_pen);
    let old_brush = SelectObject(dc, card_brush);

    let cards: [(&str, &str, &str); 3] = [
        (
            "\u{E8A5}",
            "Word \u{2192} PDF",
            "Drop .docx, .doc, .odt, .rtf,\n.txt, Excel or PowerPoint",
        ),
        (
            "\u{E70F}",
            "PDF \u{2192} Word",
            "Drop a PDF to get an\neditable .docx",
        ),
        (
            "\u{E8A1}",
            "PDF \u{2192} .md",
            "Drop a PDF to extract\nclean local Markdown (.md)",
        ),
    ];

    for (i, (glyph, title, desc)) in cards.iter().enumerate() {
        let left = px(16 + i as i32 * 178);
        let right = left + px(172);
        let top = px(16);
        let bottom = px(114);
        let hot = HOT_CARD.get() == i;
        SelectObject(dc, if hot { card_hot_brush } else { card_brush });
        SelectObject(dc, if hot { card_hot_pen } else { card_pen });
        RoundRect(dc, left, top, right, bottom, px(12), px(12));

        // Icon
        SelectObject(dc, icon_font);
        SetTextColor(dc, if hot { settings::visible_accent() } else { 0xE8E8EC });
        let mut r_icon = RECT {
            left,
            right,
            top: top + px(12),
            bottom: top + px(38),
        };
        let mut g = wide(glyph);
        DrawTextW(dc, g.as_mut_ptr(), -1, &mut r_icon, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // Title
        SelectObject(dc, title_font);
        SetTextColor(dc, 0xFFFFFF);
        let mut r_title = RECT {
            left: left + px(6),
            right: right - px(6),
            top: top + px(38),
            bottom: top + px(60),
        };
        let mut t = wide(title);
        DrawTextW(dc, t.as_mut_ptr(), -1, &mut r_title, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // Description
        SelectObject(dc, sub_font);
        SetTextColor(dc, 0xA8A8B0);
        let mut r_desc = RECT {
            left: left + px(8),
            right: right - px(8),
            top: top + px(62),
            bottom: bottom - px(8),
        };
        let mut d = wide(desc);
        DrawTextW(dc, d.as_mut_ptr(), -1, &mut r_desc, DT_CENTER | DT_WORDBREAK);
    }

    // Status line
    let status = STATUS_MSG.with_borrow(|s| {
        if s.is_empty() {
            default_status()
        } else {
            s.clone()
        }
    });
    SelectObject(dc, status_font);
    SetTextColor(dc, if BUSY.get() { settings::visible_accent() } else { 0xD2D2D8 });
    let mut r_status = RECT {
        left: px(18),
        right: rect.right - px(18),
        top: px(124),
        bottom: px(144),
    };
    let mut st = wide(&status);
    DrawTextW(
        dc,
        st.as_mut_ptr(),
        -1,
        &mut r_status,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );

    // RECENT label
    SelectObject(dc, label_font);
    SetTextColor(dc, 0x8E8E98);
    let mut r_lbl = RECT {
        left: px(18),
        right: px(200),
        top: px(152),
        bottom: px(172),
    };
    let mut lbl = wide("RECENT");
    DrawTextW(dc, lbl.as_mut_ptr(), -1, &mut r_lbl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Clear button
    SelectObject(dc, btn_brush);
    SelectObject(dc, card_pen);
    let r_clear_box = RECT {
        left: px(492),
        right: px(544),
        top: px(148),
        bottom: px(174),
    };
    RoundRect(
        dc,
        r_clear_box.left,
        r_clear_box.top,
        r_clear_box.right,
        r_clear_box.bottom,
        px(13),
        px(13),
    );
    SelectObject(dc, status_font);
    SetTextColor(dc, 0xFFFFFF);
    let mut r_clr = r_clear_box;
    let mut clr = wide("Clear");
    DrawTextW(dc, clr.as_mut_ptr(), -1, &mut r_clr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // Recent files row
    RECENT.with_borrow(|list| {
        if list.is_empty() {
            SelectObject(dc, sub_font);
            SetTextColor(dc, 0x6E6E78);
            let mut r_empty = RECT {
                left: px(18),
                right: rect.right - px(18),
                top: px(186),
                bottom: px(228),
            };
            let mut em = wide("Drop a document above or click a card — recent outputs appear here.");
            DrawTextW(dc, em.as_mut_ptr(), -1, &mut r_empty, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            return;
        }
        for (i, path) in list.iter().take(6).enumerate() {
            let x0 = px(16 + i as i32 * 86);
            let cx = x0 + px(40);
            let ext = ext_lower(path);
            let is_pdf = ext == "pdf";
            SelectObject(dc, if is_pdf { badge_pdf } else { badge_doc });
            SelectObject(dc, card_pen);
            RoundRect(dc, cx - px(18), px(182), cx + px(18), px(218), px(8), px(8));

            SelectObject(dc, label_font);
            SetTextColor(dc, 0xFFFFFF);
            let mut r_ext = RECT {
                left: cx - px(18),
                right: cx + px(18),
                top: px(182),
                bottom: px(218),
            };
            let mut ex = wide(if is_pdf { "PDF" } else { "DOCX" });
            DrawTextW(dc, ex.as_mut_ptr(), -1, &mut r_ext, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            SelectObject(dc, tile_font);
            SetTextColor(dc, 0xD8D8DE);
            let mut r_name = RECT {
                left: x0,
                right: x0 + px(80),
                top: px(220),
                bottom: px(238),
            };
            let mut fn_w = wide(fname);
            DrawTextW(
                dc,
                fn_w.as_mut_ptr(),
                -1,
                &mut r_name,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
    });

    SelectObject(dc, old_font);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    for obj in [
        icon_font as HGDIOBJ,
        title_font as HGDIOBJ,
        sub_font as HGDIOBJ,
        status_font as HGDIOBJ,
        label_font as HGDIOBJ,
        tile_font as HGDIOBJ,
        card_brush as HGDIOBJ,
        card_hot_brush as HGDIOBJ,
        card_pen as HGDIOBJ,
        card_hot_pen as HGDIOBJ,
        btn_brush as HGDIOBJ,
        badge_pdf as HGDIOBJ,
        badge_doc as HGDIOBJ,
    ] {
        DeleteObject(obj);
    }
    SetWindowOrgEx(dc, old_origin.x, old_origin.y, null_mut());
}

// ---------------- Apple Liquid Glass embedded view (full 14..606 width, y = 60..302) ----------------

fn embedded_card_at(x: i32) -> usize {
    if (14..=204).contains(&x) {
        0
    } else if (216..=406).contains(&x) {
        1
    } else if (418..=606).contains(&x) {
        2
    } else {
        usize::MAX
    }
}

pub unsafe fn hover_embedded(x: i32, y: i32) -> bool {
    let hit = if (60..=168).contains(&y) {
        embedded_card_at(x)
    } else if (204..=228).contains(&y) && (540..=594).contains(&x) {
        3 // Clear pill
    } else {
        usize::MAX
    };
    HOT_CARD.replace(hit) != hit
}

pub unsafe fn receive_embedded(drop: HDROP) {
    let mut pt = POINT::default();
    DragQueryPoint(drop, &mut pt);
    let dpi = desktop::dpi(PANEL.get());
    let x = pt.x * 96 / dpi;
    let y = pt.y * 96 / dpi;
    let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
    let mut first = None;
    if n > 0 && !PRIVATE.get() {
        let mut p = vec![0u16; 32768];
        let len = DragQueryFileW(drop, 0, p.as_mut_ptr(), 32768) as usize;
        p.truncate(len);
        first = Some(PathBuf::from(OsString::from_wide(&p)));
    }
    DragFinish(drop);
    let Some(path) = first else { return };
    if (60..=168).contains(&y) {
        match embedded_card_at(x) {
            0 => start_convert(path, true),
            1 => start_convert(path, false),
            2 => start_pdf_to_md(path),
            _ => {}
        }
    } else {
        let is_pdf = ext_lower(&path) == "pdf";
        start_convert(path, !is_pdf);
    }
}

pub unsafe fn click_embedded(h: HWND, x: i32, y: i32) {
    if (60..=178).contains(&y) {
        match embedded_card_at(x) {
            0 => {
                if let Some(p) = pick_file(
                    "Documents\0*.doc;*.docx;*.docm;*.dot;*.dotx;*.odt;*.rtf;*.txt;*.xls;*.xlsx;*.ods;*.ppt;*.pptx;*.odp\0All files\0*.*\0",
                ) {
                    start_convert(p, true);
                }
            }
            1 => {
                if let Some(p) = pick_file("PDF files\0*.pdf\0All files\0*.*\0") {
                    start_convert(p, false);
                }
            }
            2 => open_studio_fallback(),
            _ => {}
        }
        return;
    }
    if (204..=228).contains(&y) && (540..=594).contains(&x) {
        RECENT.with_borrow_mut(Vec::clear);
        STATUS_MSG.set(default_status());
        dashboard::toast("Recent cleared");
        InvalidateRect(h, null(), 0);
        return;
    }
    if (228..=298).contains(&y) && (26..=594).contains(&x) {
        let idx = ((x - 26) / 94).max(0) as usize;
        if let Some(path) = RECENT.with_borrow(|list| list.get(idx).cloned()) {
            if path.is_file() {
                open(&path.to_string_lossy());
            } else {
                dashboard::toast("File moved or deleted");
                InvalidateRect(h, null(), 0);
            }
        }
    }
}

pub unsafe fn draw_embedded(h: HWND, dc: HDC, aa: Option<&sysctrl::AaCanvas>) {
    let dpi = desktop::dpi(h);
    let px = |v: i32| v * dpi / 96;
    let pxf = |v: f32| v * dpi as f32 / 96.0;
    let argb = |a: u32, r: u32, g: u32, b: u32| (a << 24) | (r << 16) | (g << 8) | b;
    let bgr = |r: u32, g: u32, b: u32| (b << 16) | (g << 8) | r;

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
    let f_icon = mkfont(17, 400, &icon_face);
    let f_icon_sm = mkfont(14, 400, &icon_face);
    let f_title = mkfont(14, 600, &disp_face);
    let f_sub = mkfont(10, 400, &ui_face);
    let f_status = mkfont(10, 400, &ui_face);
    let f_label = mkfont(10, 600, &ui_face);
    let f_badge = mkfont(10, 700, &disp_face);

    let hot = HOT_CARD.get();

    let cards: [(i32, i32, &str, &str, &str, u32, u32, u32); 3] = [
        (
            14, 204, "\u{E8A5}", "Word \u{2192} PDF",
            "Drop .docx, .doc, .odt, .rtf",
            bgr(255, 150, 144), argb(27, 242, 91, 84), argb(100, 242, 91, 84),
        ),
        (
            216, 406, "\u{E70F}", "PDF \u{2192} Word",
            "Drop a PDF for editable .docx",
            bgr(145, 192, 255), argb(28, 82, 146, 255), argb(105, 82, 146, 255),
        ),
        (
            418, 606, "\u{E8A1}", "PDF \u{2192} .md",
            "Drop a PDF for local Markdown",
            bgr(205, 177, 255), argb(25, 171, 122, 247), argb(100, 171, 122, 247),
        ),
    ];

    for (i, (left, right, glyph, title, desc, icon_fg, hover_tint, hover_rim)) in cards.iter().enumerate() {
        let is_hot = hot == i;
        let top_c = if is_hot { argb(255, 30, 30, 30) } else { argb(255, 18, 18, 18) };
        let bot_c = if is_hot { argb(255, 16, 16, 16) } else { argb(255, 18, 18, 20) };
        let rim = if is_hot { Some(*hover_rim) } else { Some(argb(38, 255, 255, 255)) };
        if let Some(a) = aa.as_ref() {
            a.fill_glass_rect(pxf(*left as f32), pxf(60.0), pxf((right - left) as f32), pxf(106.0), pxf(10.0), top_c, bot_c, None);
            if is_hot {
                a.fill_round_rect(pxf(*left as f32), pxf(60.0), pxf((right - left) as f32), pxf(106.0), pxf(10.0), *hover_tint);
            }
            if let Some(rim) = rim {
                a.stroke_round_rect(pxf(*left as f32), pxf(60.0), pxf((right - left) as f32), pxf(106.0), pxf(10.0), 1.0, rim);
            }
        }

        SelectObject(dc, f_icon);
        SetTextColor(dc, *icon_fg);
        let mut rg = RECT { left: px(*left), right: px(*right), top: px(72), bottom: px(106) };
        let mut gw = wide(glyph);
        DrawTextW(dc, gw.as_mut_ptr(), -1, &mut rg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        SelectObject(dc, f_title);
        SetTextColor(dc, bgr(255, 255, 255));
        let mut rt = RECT { left: px(*left + 8), right: px(*right - 8), top: px(109), bottom: px(130) };
        let mut tw = wide(title);
        DrawTextW(dc, tw.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        SelectObject(dc, f_sub);
        SetTextColor(dc, bgr(185, 185, 185));
        let mut rd = RECT { left: px(*left + 10), right: px(*right - 10), top: px(131), bottom: px(162) };
        let mut dw = wide(desc);
        DrawTextW(dc, dw.as_mut_ptr(), -1, &mut rd, DT_CENTER | DT_WORDBREAK);
    }

    // Compact privacy status strip
    let status = STATUS_MSG.with_borrow(|s| {
        if s.is_empty() {
            match detect_engine() {
                Some(Engine::Word) => "Microsoft Word  ·  100% local  ·  results save next to the original".into(),
                Some(Engine::LibreOffice) => "LibreOffice  ·  100% local  ·  results save next to the original".into(),
                None => "Install Microsoft Word or LibreOffice to convert locally".into(),
            }
        } else {
            s.clone()
        }
    });
    SelectObject(dc, f_status);
    SetTextColor(dc, if BUSY.get() { bgr(236, 236, 236) } else { bgr(142, 142, 142) });
    let mut rs = RECT { left: px(32), right: px(604), top: px(172), bottom: px(192) };
    let mut sw = wide(&status);
    DrawTextW(dc, sw.as_mut_ptr(), -1, &mut rs, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);

    // RECENT dark black glass tray with LARGE ICON VIEW tiles
    SelectObject(dc, f_label);
    SetTextColor(dc, bgr(185, 185, 185));
    let mut rl = RECT { left: px(28), right: px(200), top: px(205), bottom: px(225) };
    let mut lw = wide("RECENT");
    DrawTextW(dc, lw.as_mut_ptr(), -1, &mut rl, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Clear pill
    if let Some(a) = aa.as_ref() {
        a.fill_round_rect(pxf(540.0), pxf(205.0), pxf(54.0), pxf(20.0), pxf(10.0), if hot == 3 { argb(255, 48, 48, 56) } else { argb(255, 30, 30, 36) });
    }
    SelectObject(dc, f_sub);
    SetTextColor(dc, bgr(216, 216, 226));
    let mut rc = RECT { left: px(540), right: px(594), top: px(205), bottom: px(225) };
    let mut cw = wide("Clear");
    DrawTextW(dc, cw.as_mut_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    RECENT.with_borrow(|list| {
        if list.is_empty() {
            SelectObject(dc, f_icon_sm);
            SetTextColor(dc, bgr(185, 185, 185));
            let mut ri = RECT { left: px(160), right: px(200), top: px(244), bottom: px(284) };
            let mut iw = wide("\u{E8A5}");
            DrawTextW(dc, iw.as_mut_ptr(), -1, &mut ri, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            SelectObject(dc, f_sub);
            SetTextColor(dc, bgr(185, 185, 185));
            let mut re = RECT { left: px(208), right: px(520), top: px(244), bottom: px(284) };
            let mut ew = wide("Converted outputs will appear here");
            DrawTextW(dc, ew.as_mut_ptr(), -1, &mut re, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            return;
        }
        // Real Windows shell file icons (44×44) with monochrome badge fallback
        for (i, path) in list.iter().take(6).enumerate() {
            let x0 = 26 + i as i32 * 94;
            let cx = x0 as f32 + 44.0;
            if !crate::sysctrl::draw_shell_icon(dc, path, px((cx - 14.0) as i32), px(231), px(28)) {
                let ext = ext_lower(path);
                let badge = match ext.as_str() {
                    "pdf" => "PDF",
                    "md" => "MD",
                    _ => "DOCX",
                };
                let (bg, fg) = (argb(255, 34, 34, 34), bgr(232, 232, 232));
                if let Some(a) = aa.as_ref() {
                    a.fill_glass_rect(pxf(cx - 24.0), pxf(229.0), pxf(48.0), pxf(32.0), pxf(13.0), bg, argb(24, 255, 255, 255), Some(argb(28, 255, 255, 255)));
                }
                SelectObject(dc, f_badge);
                SetTextColor(dc, fg);
                let mut rx = RECT { left: px((cx - 24.0) as i32), right: px((cx + 24.0) as i32), top: px(229), bottom: px(261) };
                let mut xw = wide(badge);
                DrawTextW(dc, xw.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
            SelectObject(dc, f_sub);
            SetTextColor(dc, bgr(212, 212, 222));
            let mut rn = RECT { left: px(x0), right: px(x0 + 88), top: px(266), bottom: px(282) };
            let mut nw = wide(fname);
            DrawTextW(dc, nw.as_mut_ptr(), -1, &mut rn, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    });

    for obj in [
        f_icon as HGDIOBJ, f_icon_sm as HGDIOBJ, f_title as HGDIOBJ, f_sub as HGDIOBJ,
        f_status as HGDIOBJ, f_label as HGDIOBJ, f_badge as HGDIOBJ,
    ] {
        DeleteObject(obj);
    }
}

#[test]
fn card_hit_zones() {
    assert_eq!(card_at(100), 0);
    assert_eq!(card_at(280), 1);
    assert_eq!(card_at(450), 2);
    assert_eq!(card_at(5), usize::MAX);
}
