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
    let font = |size: i32, name| CreateFontW(-px(size), 0, 0, 0, 500, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, name);
    let icon_face = wide(sysctrl::icon_font_name());
    let icons = font(19, icon_face.as_ptr());
    let labels = sysctrl::menu_text_font(desktop::dpi(h), 11, 500, &wide(sysctrl::ui_font_name()));
    let aa = sysctrl::AaCanvas::new(dc);
    let old = SelectObject(dc, icons);
    let brush = CreateSolidBrush(0x383333);
    for (i, (icon, label)) in BUTTONS.iter().enumerate() {
        let left = r.right * i as i32 / 7;
        let right = r.right * (i as i32 + 1) / 7;
        let hot = HOT.get() == i;
        if hot {
            let bx = left + px(if i == 0 { 6 } else { 2 });
            let br = right - px(if i == 6 { 6 } else { 2 });
            let bt = px(5);
            let bb = r.bottom - px(5);
            if let Some(a) = aa.as_ref() {
                a.fill_round_rect(bx as f32, bt as f32, (br - bx) as f32, (bb - bt) as f32, px(12) as f32, 0xff33_3338);
                a.stroke_round_rect(bx as f32, bt as f32, (br - bx) as f32, (bb - bt) as f32, px(12) as f32, 1.0, 0x28ff_ffff);
            } else {
                let box_rect = RECT { left: bx, right: br, top: bt, bottom: bb };
                FillRect(dc, &box_rect, brush);
            }
        }
        for (text, f, top, bottom, color) in [
            (*icon, icons, 6, 30, 0xffffff),
            (*label, labels, 31, 49, 0xc9c9c9),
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
