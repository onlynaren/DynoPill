use super::*;
const BUTTONS: [(&str, &str); 7] = [
    ("\u{E8B7}", "Shelf"),
    ("\u{E8C8}", "Clipboard"),
    ("\u{E8A5}", "Studio"),
    ("\u{E916}", "Timers"),
    ("\u{E8D6}", "Media"),
    ("\u{E770}", "System"),
    ("\u{E713}", "Settings"),
];
thread_local! {static HOT:Cell<usize>=const{Cell::new(usize::MAX)};}
fn slot(x: i32, width: i32) -> usize {
    (x * 7 / width.max(1)).clamp(0, 6) as usize
}
#[cfg(test)]
pub unsafe fn reveal() {
    if PRIVATE.get() {
        return;
    }
    PEEK.set(true);
    HOT.set(usize::MAX);
    let panel = PANEL.get();
    layout(panel, false);
    ShowWindow(panel, SW_SHOWNOACTIVATE);
    InvalidateRect(panel, null(), 1);
}
pub unsafe fn highlight(x: i32, width: i32) {
    let i = slot(x, width);
    if HOT.replace(i) != i {
        InvalidateRect(PANEL.get(), null(), 1);
    }
}
pub unsafe fn activate(h: HWND, x: i32) {
    let mut rect = RECT::default();
    GetClientRect(h, &mut rect);
    let i = slot(x, rect.right);
    show(false);
    match i {
        0 => keyboard(),
        2 => studio(),
        _ => section(CLOCK.get(), i),
    }
}
pub unsafe fn draw(h: HWND, dc: HDC, r: RECT) {
    let px = |v: i32| v * desktop::dpi(h) / 96;
    let font = |size: i32, name| CreateFontW(-px(size), 0, 0, 0, 500, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0, name);
    let icons = font(19, w!("Segoe MDL2 Assets"));
    let labels = sysctrl::menu_text_font(desktop::dpi(h), 11, 500, &wide(sysctrl::ui_font_name()));
    let old = SelectObject(dc, icons);
    let brush = CreateSolidBrush(0x292929);
    for (i, (icon, label)) in BUTTONS.iter().enumerate() {
        let left = r.right * i as i32 / 7;
        let right = r.right * (i as i32 + 1) / 7;
        let hot = HOT.get() == i;
        if hot {
            let box_rect = RECT {
                left: left + px(2),
                right: right - px(2),
                top: px(3),
                bottom: r.bottom - px(6),
            };
            FillRect(dc, &box_rect, brush);
        }
        for (text, f, top, bottom, color) in [
            (*icon, icons, 4, 34, 0xffffff),
            (*label, labels, 32, 51, 0xc9c9c9),
        ] {
            SelectObject(dc, f);
            SetTextColor(dc, if hot { settings::visible_accent() } else { color });
            let mut area = RECT {
                left,
                right,
                top: px(top),
                bottom: px(bottom),
            };
            DrawTextW(
                dc,
                wide(text).as_mut_ptr(),
                -1,
                &mut area,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER,
            );
        }
    }
    SelectObject(dc, old);
    DeleteObject(icons);
    DeleteObject(labels);
    DeleteObject(brush);
}
#[test]
fn buttons() {
    for i in 0..7 {
        assert_eq!(slot(28 + i * 56, 392), i as usize)
    }
}
