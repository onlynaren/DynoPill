use super::*;

pub unsafe fn present(h: HWND, rect: RECT) {
    if rect.right <= 0 || rect.bottom <= 0 {
        return;
    }
    let radius = if h == CLOCK.get() {
        rect.bottom as f32 / 2.0
    } else {
        24.0 * desktop::dpi(h) as f32 / 96.0
    };
    let opacity = if h != CLOCK.get() {
        255
    } else if PASS_THROUGH.get() {
        95
    } else {
        ALPHA.get()
    };
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = rect.right;
    info.bmiHeader.biHeight = -rect.bottom;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;

    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return;
    }
    let mut bits = null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bitmap.is_null() && !bits.is_null() {
        let old = SelectObject(dc, bitmap);
        paint_contents(h, dc, rect);
        GdiFlush();

        let width = rect.right as usize;
        let height = rect.bottom as usize;
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), width * height);
        round_pixels(pixels, width, height, radius);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = windows_sys::Win32::Foundation::SIZE {
            cx: rect.right,
            cy: rect.bottom,
        };
        let origin = POINT::default();
        let mut bounds = RECT::default();
        GetWindowRect(h, &mut bounds);
        let position = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        UpdateLayeredWindow(
            h,
            null_mut(),
            &position,
            &size,
            dc,
            &origin,
            0,
            &blend,
            ULW_ALPHA,
        );
        SelectObject(dc, old);
    }
    if !bitmap.is_null() {
        DeleteObject(bitmap);
    }
    DeleteDC(dc);
}

fn round_pixels(pixels: &mut [u32], width: usize, height: usize, radius: f32) {
    let radius = radius.min(width.min(height) as f32 / 2.0);
    let edge = radius.ceil() as usize;
    for pixel in pixels.iter_mut() {
        *pixel |= 0xff00_0000;
    }
    for y in 0..edge {
        let dy = radius - y as f32 - 0.5;
        for x in 0..edge {
            let dx = radius - x as f32 - 0.5;
            let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
            let alpha = (coverage * 255.0).round() as u32;
            if alpha == 255 {
                continue;
            }
            for row in [y, height - y - 1] {
                for col in [x, width - x - 1] {
                    let pixel = &mut pixels[row * width + col];
                    let channel = |shift: u32| (((*pixel >> shift) & 255) * alpha + 127) / 255;
                    *pixel = alpha << 24 | channel(16) << 16 | channel(8) << 8 | channel(0);
                }
            }
        }
    }
}

#[test]
fn corners_are_antialiased_and_color_is_premultiplied() {
    let (width, height) = (64, 28);
    let mut pixels = vec![0x00ff_ffff; width * height];
    round_pixels(&mut pixels, width, height, 14.0);
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[width / 2], 0xffff_ffff);
    assert!(
        pixels
            .iter()
            .any(|&pixel| (1..255).contains(&(pixel >> 24)))
    );
    assert!(pixels.iter().all(|pixel| pixel & 255 == pixel >> 24));
    assert_eq!(pixels[5], pixels[width * height - 6]);
}
