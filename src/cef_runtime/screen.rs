//! Sample a pixel from the X11 root window so a floating overlay can
//! paint its background the colour of the page beneath it.
//!
//! Windowed CEF BrowserViews are opaque: where the overlay page's
//! background is transparent, Blink paints a default canvas (#121212
//! for a dark colour-scheme document) instead of letting the page show
//! through, so CSS `border-radius` on the menu box can never round the
//! view itself. The corners therefore have to be painted the colour
//! of whatever is underneath the overlay. Sampling the real pixel at
//! the overlay's corner (before the overlay is shown, so the pixel is
//! still the page) makes the corners blend with any page — white, dark,
//! or an image — instead of a hardcoded guess.
//!
//! Returns `None` when X11 is unavailable (Wayland without XWayland,
//! headless); callers keep the previous behaviour in that case.

/// Sample the screen pixel at window coordinates `(x, y)`.
/// Returns `(r, g, b)` in 0..=255.
pub(crate) fn sample_screen_pixel(x: i32, y: i32) -> Option<(u8, u8, u8)> {
    use x11::xlib::*;
    unsafe {
        let display = XOpenDisplay(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let screen = XDefaultScreen(display);
        let root = XRootWindow(display, screen);
        let image = XGetImage(display, root, x, y, 1, 1, XAllPlanes(), ZPixmap);
        if image.is_null() {
            XCloseDisplay(display);
            return None;
        }
        let pixel = XGetPixel(image, 0, 0);
        let visual = XDefaultVisual(display, screen);
        let (r, g, b) = if visual.is_null() {
            // Standard 24-bit TrueColor layout.
            (
                ((pixel >> 16) & 0xff) as u8,
                ((pixel >> 8) & 0xff) as u8,
                (pixel & 0xff) as u8,
            )
        } else {
            (
                scale_channel(pixel, (*visual).red_mask),
                scale_channel(pixel, (*visual).green_mask),
                scale_channel(pixel, (*visual).blue_mask),
            )
        };
        XDestroyImage(image);
        XCloseDisplay(display);
        Some((r, g, b))
    }
}

fn scale_channel(pixel: u64, mask: u64) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = mask.count_ones();
    let raw = (pixel & mask) >> shift;
    if bits >= 8 {
        (raw & 0xff) as u8
    } else {
        // Scale e.g. a 5-bit channel up to 8 bits.
        ((raw * 255) / ((1u64 << bits) - 1)) as u8
    }
}

/// Format an `(r, g, b)` sample as a CSS hex colour (`#rrggbb`).
pub(crate) fn rgb_to_hex(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}
