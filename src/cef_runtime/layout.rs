//! Layout engine: one apply function fed by separate state inputs
//! (layout mode, auto-hide, hover, drawer, transient reveal, PiP,
//! fullscreen) so transient states never overwrite persisted choices.

use std::sync::atomic::{AtomicI32, Ordering};

use cef::rc::Rc as _;
use cef::{
    AlphaType, AxisAlignment, BoxLayoutSettings, BrowserViewDelegate, Button, ButtonDelegate,
    ButtonState, CefString, ColorType, HorizontalAlignment, Image, ImplBoxLayout, ImplBrowser,
    ImplBrowserView, ImplBrowserViewDelegate, ImplButton, ImplButtonDelegate, ImplFrame, ImplImage,
    ImplLabelButton, ImplOverlayController, ImplPanel, ImplView, ImplViewDelegate, Insets,
    LabelButton, Rect, RuntimeStyle, Size, View, WrapBrowserViewDelegate, WrapButtonDelegate,
    image_create, label_button_create, wrap_browser_view_delegate, wrap_button_delegate,
};

use super::shell::Shell;

static SIDEBAR_TARGET_W: AtomicI32 = AtomicI32::new(248);
static TOPBAR_TARGET_H: AtomicI32 = AtomicI32::new(0);

const SIDEBAR_W: i32 = 248;
const COLLAPSED_W: i32 = 44;
const TOPBAR_H: i32 = 46;
/// Auto-hidden bars are completely gone (0px). A squished 6px strip of
/// chrome looked broken; edge hover is caught by invisible overlays.
const HIDDEN_STRIP: i32 = 0;
const HOVER_EDGE: i32 = 5;
/// Floating drawer overlay size (overlaps page content; never resizes
/// the sidebar/topbar — expanding the collapsed rail was the bug).
pub(crate) const DRAWER_OVERLAY_W: i32 = 340;
pub(crate) const DRAWER_OVERLAY_H: i32 = 500;

/// (topbar height, sidebar width, padding) for the current shell state.
fn compute_sizes(shell: &Shell) -> (i32, i32, i32) {
    if shell.pip || shell.fullscreen {
        return (0, 0, 0);
    }
    let (mut top_h, mut side_w) = match shell.layout.as_str() {
        "horizontal" => (TOPBAR_H, 0),
        "hybrid" => (TOPBAR_H, SIDEBAR_W),
        "collapsed" => (TOPBAR_H, COLLAPSED_W),
        _ => (0, SIDEBAR_W), // vertical
    };

    // The drawer is a floating overlay (see position_drawer): opening it
    // must never change sidebar/topbar sizes.
    // Auto-hide, unless hovered, drawer open, or transiently revealed
    // (Ctrl+L / find). Reveal never mutates the stored auto-hide mode.
    let keep_open = shell.drawer_open || shell.reveal;
    match shell.auto_hide.as_str() {
        "zen" if !keep_open => {
            top_h = 0;
            side_w = 0;
        }
        "sidebar" if side_w > 0 && !shell.hover_sidebar && !keep_open => {
            side_w = HIDDEN_STRIP;
        }
        "topbar" if top_h > 0 && !shell.hover_topbar && !keep_open => {
            top_h = HIDDEN_STRIP;
        }
        "all" if !keep_open => {
            if side_w > 0 && !shell.hover_sidebar {
                side_w = HIDDEN_STRIP;
            }
            if top_h > 0 && !shell.hover_topbar {
                top_h = HIDDEN_STRIP;
            }
        }
        _ => {}
    }

    if top_h > 0 {
        top_h += shell.suggest_h;
    }
    (top_h, side_w, 0)
}

/// Re-apply sizes/visibility/flex for the whole window.
pub(crate) fn apply_layout(shell: &mut Shell) {
    let (top_h, side_w, pad) = compute_sizes(shell);
    SIDEBAR_TARGET_W.store(side_w, Ordering::Relaxed);
    TOPBAR_TARGET_H.store(top_h, Ordering::Relaxed);

    let borderless = shell.pip || shell.fullscreen;
    let outer_settings = BoxLayoutSettings {
        horizontal: 0,
        inside_border_insets: Insets {
            top: pad,
            left: pad,
            bottom: pad,
            right: pad,
        },
        between_child_spacing: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let outer_layout = shell.window.set_to_box_layout(Some(&outer_settings));

    let body_settings = BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let body_layout = shell.body_panel.set_to_box_layout(Some(&body_settings));

    let split = shell.shown.len() > 1;
    // Zen style: sidebar/topbar flush with the window edges (no outer
    // margin/gaps); only the page content is inset, floating inside the
    // frame. Fullscreen/PiP get no inset at all.
    let content_inset = if borderless { 0 } else { 8 };
    let content_settings = BoxLayoutSettings {
        horizontal: 1,
        inside_border_insets: Insets {
            // Attached to sidebar/topbar: no strip on those sides.
            // Rounded-corner frame only on the free sides.
            top: if top_h > 0 { 0 } else { content_inset },
            left: if side_w > 0 { 0 } else { content_inset },
            bottom: content_inset,
            right: content_inset,
        },
        between_child_spacing: if split { 8 } else { 0 },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let content_layout = shell
        .content_panel
        .set_to_box_layout(Some(&content_settings));

    let bg = shell.frame_bg;
    let win_v: View = (&shell.window).into();
    win_v.set_background_color(bg);
    let body_v: View = (&shell.body_panel).into();
    body_v.set_background_color(bg);
    let content_v: View = (&shell.content_panel).into();
    content_v.set_background_color(bg);

    let mut top_v: View = (&shell.topbar_view).into();
    let mut body_v2: View = (&shell.body_panel).into();
    let mut chrome_v: View = (&shell.chrome_view).into();
    let mut content_v2: View = (&shell.content_panel).into();

    top_v.set_size(Some(&Size {
        width: 1400,
        height: top_h,
    }));
    top_v.set_visible(if top_h > 0 { 1 } else { 0 });
    chrome_v.set_size(Some(&Size {
        width: side_w,
        height: 860,
    }));
    chrome_v.set_visible(if side_w > 0 { 1 } else { 0 });

    if let Some(layout) = outer_layout {
        layout.set_flex_for_view(Some(&mut top_v), 0);
        layout.set_flex_for_view(Some(&mut body_v2), 1);
    }
    if let Some(layout) = body_layout {
        layout.set_flex_for_view(Some(&mut chrome_v), 0);
        layout.set_flex_for_view(Some(&mut content_v2), 1);
    }
    if let Some(layout) = content_layout {
        // Shown tabs share the content area; hidden (background) tabs
        // stay attached but invisible with flex 0 so they take no space
        // while their pages keep running.
        for (id, tab) in &shell.tabs {
            let mut view: View = (&tab.view).into();
            let flex = if shell.shown.contains(id) { 1 } else { 0 };
            layout.set_flex_for_view(Some(&mut view), flex);
        }
    }

    // Drawer overlay tracks the frame background and, while open, the
    // sidebar/topbar edge (layout changes, window resizes).
    let drawer_v: View = (&shell.drawer_view).into();
    drawer_v.set_background_color(0);
    let popup_v: View = (&shell.popup_view).into();
    popup_v.set_background_color(0);
    if shell.drawer_open {
        position_drawer(shell);
    }
    if !shell.popup_kind.is_empty() {
        position_popup(shell);
    }
    position_hover_strips(shell, top_h, side_w);
    position_corners(shell, top_h, side_w, borderless);

    top_v.invalidate_layout();
    chrome_v.invalidate_layout();
    body_v.invalidate_layout();
    shell.window.layout();
}

/// Position the floating drawer overlay bottom-anchored (popping up
/// from the footer), clear of the sidebar/rail, overlapping page
/// content, clamped to the window.
pub(crate) fn position_drawer(shell: &Shell) -> Option<cef::Rect> {
    let Some(overlay) = &shell.drawer_overlay else {
        return None;
    };
    let (_top_h, side_w, _pad) = compute_sizes(shell);
    let win = shell.window.bounds();
    // Bottom-anchored, popping up from the footer buttons, and always
    // clear of the sidebar/rail (never floating on top of it).
    let x = side_w;
    // Clamp to the window itself: the old forced 200px minimums made the
    // overlay overflow on tiny windows.
    let width = DRAWER_OVERLAY_W.min((win.width - x).max(0));
    // Size to the content the drawer measured (0 = the 500px
    // default); a short panel like "No bookmarks yet" must not
    // leave a tall empty drawer behind.
    let height = drawer_overlay_height(shell.drawer_h, win.height);
    let y = (win.height - height).max(0);
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    overlay.set_bounds(Some(&rect));
    Some(rect)
}

/// Sample the page colour under an overlay's top-left corner, a few
/// pixels inside the rounded-corner cutout, so the overlay page can
/// paint its background that colour and its corners blend with the
/// page. Must run while the overlay is still hidden (the pixel is the
/// page, not the overlay). Returns the `#rrggbb` string, or `None`
/// when sampling is unavailable.
fn sample_overlay_bg(rect: &cef::Rect) -> Option<String> {
    // A few px inside the overlay's top-left corner, on the page
    // rather than in the 8px content inset gap next to the sidebar
    // (which is dark frame, not the page). Sampled while the overlay
    // is still hidden, so the pixel is the page.
    let x = rect.x + 12;
    let y = rect.y + 12;
    let rgb = super::screen::sample_screen_pixel(x, y)?;
    Some(super::screen::rgb_to_hex(rgb))
}

/// Append the sampled background colour to an overlay page URL, so
/// the page can paint its background that colour on load (before
/// first paint, no flash of the dark canvas).
fn bg_param(bg: &Option<String>) -> String {
    match bg {
        Some(hex) => format!("&bg={}", hex.trim_start_matches('#')),
        None => String::new(),
    }
}

/// Floating popup (menu / suggestions) over the page, below the top bar.
/// Returns the bounds the overlay was given, so callers can sample the
/// page colour underneath before showing it.
pub(crate) fn position_popup(shell: &Shell) -> Option<cef::Rect> {
    let Some(overlay) = &shell.popup_overlay else {
        return None;
    };
    let (top_h, side_w, _pad) = compute_sizes(shell);
    let win = shell.window.bounds();
    let (x, width, height) = if shell.popup_kind == "tabsearch" {
        let width = 560.min((win.width - 32).max(200));
        // Honour the height the chrome measured (default 440); a short
        // list sizes down instead of leaving dead space below it.
        let h = if shell.popup_h > 0 {
            shell.popup_h.clamp(0, 440)
        } else {
            440
        };
        ((win.width - width).max(0) / 2, width, h)
    } else if shell.popup_kind == "menu" {
        // Honour the height the chrome asked for. The chrome posts
        // 580 first (a rough guess), then the popup view measures its
        // own content and re-posts the exact height; the no-reload
        // guard in set_popup_visible makes the correction cheap.
        let h = if shell.popup_h > 0 {
            shell.popup_h
        } else {
            580
        };
        ((win.width - 238).max(0), 238, h)
    } else if shell.popup_kind == "tabmenu" {
        // Tab context menu: anchored at the cursor, clamped inside
        // the window, same 238px width as the sidebar menu. Five
        // rows (Duplicate / Pin / Close / Reopen / Sleep).
        let width = 238;
        let height = 5 * 36 + 10;
        let x = shell.popup_x.clamp(8, (win.width - width - 8).max(8));
        (x, width, height)
    } else if shell.popup_kind == "shelf" {
        // Download shelf: a small pill anchored bottom-right of the
        // window, sized to its text by the chrome (self-measured).
        let width = shell.popup_w.clamp(200, 560);
        let height = shell.popup_h.clamp(30, 80);
        ((win.width - width - 14).max(8), width, height)
    } else {
        // Address-bar suggestions: anchor under the URL form the
        // chrome measured (posted x/width); fall back to the old
        // left-of-window placement when nothing was posted.
        let x = if shell.popup_x > 0 {
            shell.popup_x
        } else {
            side_w + 108
        };
        let h = if shell.popup_h > 0 {
            shell.popup_h
        } else {
            120
        };
        let width = if shell.popup_w > 0 {
            shell.popup_w.clamp(280, 980)
        } else {
            (win.width - x - 60).clamp(280, 980)
        };
        (x, width, h)
    };
    let rect = Rect {
        x,
        y: if shell.popup_kind == "tabsearch" {
            top_h + 24
        } else if shell.popup_kind == "tabmenu" {
            // Anchored at the cursor (inside the 46px topbar), never
            // above the top bar and never past the window bottom.
            shell.popup_y.clamp(top_h, (win.height - height).max(top_h))
        } else if shell.popup_kind == "shelf" {
            // Bottom-right pill, 14px clear of the window edges.
            (win.height - height - 14).max(top_h)
        } else {
            top_h
        },
        width,
        height: height.min((win.height - top_h).max(0)),
    };
    overlay.set_bounds(Some(&rect));
    Some(rect)
}

/// Drawer height from the content measurement the drawer view
/// posted (0 = not measured yet). A short panel sizes down to its
/// content instead of leaving a tall empty drawer; never smaller
/// than a usable panel and never taller than the window.
pub(crate) fn drawer_overlay_height(measured: i32, win_height: i32) -> i32 {
    if measured <= 0 {
        return DRAWER_OVERLAY_H.min(win_height).max(0);
    }
    measured.clamp(200, DRAWER_OVERLAY_H).min(win_height).max(0)
}

/// Open or close the topbar tab context menu. Unlike the other popup
/// kinds it carries the tab id + pinned state in the URL, so the
/// popup view can render the right actions without another round trip.
pub(crate) fn set_tabmenu_visible(
    shell: &mut Shell,
    tab_id: &str,
    pinned: bool,
    x: i32,
    y: i32,
    open: bool,
) {
    if open {
        shell.popup_kind = "tabmenu".to_string();
        shell.popup_x = x;
        shell.popup_y = y;
        let rect = position_popup(shell);
        // Sample the page colour under the menu's corner while it is
        // still hidden, so the corners blend with the page.
        shell.popup_bg = rect.and_then(|r| sample_overlay_bg(&r));
        if let Some(overlay) = &shell.popup_overlay {
            overlay.set_visible(1);
        }
        if let Some(frame) = shell.popup_view.browser().and_then(|b| b.main_frame()) {
            let bg = bg_param(&shell.popup_bg);
            frame.load_url(Some(&CefString::from(
                format!(
                    "http://127.0.0.1:{}/?role=popup&panel=tabmenu&tab={}&pinned={}{bg}",
                    super::CHROME_PORT,
                    tab_id,
                    if pinned { 1 } else { 0 }
                )
                .as_str(),
            )));
        }
    } else if let Some(overlay) = &shell.popup_overlay {
        overlay.set_visible(0);
    }
}

pub(crate) fn set_popup_visible(shell: &mut Shell, kind: &str, open: bool) {
    if open {
        // Re-posting the already-open kind (the chrome re-posts the
        // popup to correct its self-measured height) only re-positions
        // the overlay. Reloading the popup view on every post — the old
        // behaviour — rebuilt the menu on every keystroke while typing
        // in the address bar and looped the self-measure post.
        let already_open = shell.popup_kind == kind;
        shell.popup_kind = kind.to_string();
        let rect = position_popup(shell);
        // Fresh open only: sample the page colour under the overlay's
        // corner while it is still hidden, so the page can paint its
        // background that colour and its rounded corners blend with
        // the page instead of showing Blink's dark canvas.
        if !already_open {
            shell.popup_bg = rect.and_then(|r| sample_overlay_bg(&r));
        }
        if let Some(overlay) = &shell.popup_overlay {
            overlay.set_visible(1);
        }
        if kind == "suggest" {
            // Never steal focus from the address bar being typed in.
            let top_v: View = (&shell.topbar_view).into();
            top_v.request_focus();
        }
        if !already_open
            && let Some(frame) = shell.popup_view.browser().and_then(|b| b.main_frame())
        {
            let bg = bg_param(&shell.popup_bg);
            frame.load_url(Some(&CefString::from(
                format!(
                    "http://127.0.0.1:{}/?role=popup&panel={kind}{bg}",
                    super::CHROME_PORT
                )
                .as_str(),
            )));
        }
    } else if let Some(overlay) = &shell.popup_overlay {
        overlay.set_visible(0);
    }
}

/// Edge hover targets for auto-hide: when a bar is completely hidden,
/// an invisible 5px overlay along that window edge catches the mouse
/// and the chrome page inside posts hover-reveal. Revealed bars come
/// back at their layout size (collapsed rail stays collapsed).
fn position_hover_strips(shell: &Shell, top_h: i32, side_w: i32) {
    let win = shell.window.bounds();
    let borderless = shell.pip || shell.fullscreen;
    let has_sidebar = shell.layout != "horizontal";
    let has_topbar = shell.layout != "vertical";
    if let Some(overlay) = &shell.hover_sidebar_overlay {
        let show = !borderless && has_sidebar && side_w == 0 && shell.auto_hide != "none";
        overlay.set_bounds(Some(&Rect {
            x: 0,
            y: 0,
            width: HOVER_EDGE,
            height: win.height,
        }));
        overlay.set_visible(if show { 1 } else { 0 });
    }
    if let Some(overlay) = &shell.hover_topbar_overlay {
        let show = !borderless && has_topbar && top_h == 0 && shell.auto_hide != "none";
        overlay.set_bounds(Some(&Rect {
            x: 0,
            y: 0,
            width: win.width,
            height: HOVER_EDGE,
        }));
        overlay.set_visible(if show { 1 } else { 0 });
    }
}

/// Show/hide the floating drawer overlay. Opening focuses the drawer;
/// closing returns focus to the active tab.
pub(crate) fn set_drawer_visible(shell: &mut Shell, open: bool) {
    if open {
        let rect = position_drawer(shell);
        // Fresh open only: sample the page colour under the drawer's
        // corner while it is still hidden. Re-positioning an
        // already-open drawer must not re-sample — it would read the
        // drawer itself and paint the corners dark.
        if !shell.drawer_visible {
            shell.drawer_bg = rect.and_then(|r| sample_overlay_bg(&r));
        }
        shell.drawer_visible = true;
        if let Some(overlay) = &shell.drawer_overlay {
            overlay.set_visible(1);
        }
        let view: View = (&shell.drawer_view).into();
        view.request_focus();
    } else {
        shell.drawer_visible = false;
        if let Some(overlay) = &shell.drawer_overlay {
            overlay.set_visible(0);
        }
        shell.focus_active_content();
    }
}

wrap_browser_view_delegate! {
    pub(crate) struct SidebarDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: SIDEBAR_TARGET_W.load(Ordering::Relaxed),
                height: 860,
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(crate) struct TopbarDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: 1400,
                height: TOPBAR_TARGET_H.load(Ordering::Relaxed),
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(crate) struct ContentDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(crate) struct DrawerDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: DRAWER_OVERLAY_W,
                height: DRAWER_OVERLAY_H,
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    pub(crate) struct HoverDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: HOVER_EDGE, height: HOVER_EDGE }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

pub(crate) const CORNER_RADIUS: i32 = 16;

/// Build a 4x4-supersampled anti-aliased RGBA quarter-circle mask image
/// at 1x (`16x16`) and 2x (`32x32`) in the given ARGB frame colour.
/// Corner indices: 0 = tl, 1 = tr, 2 = bl, 3 = br.
pub(crate) fn build_corner_image(corner: usize, argb: u32) -> Option<Image> {
    let r = ((argb >> 16) & 0xff) as f32;
    let g = ((argb >> 8) & 0xff) as f32;
    let b = (argb & 0xff) as f32;
    let image = image_create()?;
    for scale in [1.0_f32, 2.0_f32] {
        let size = (CORNER_RADIUS as f32 * scale) as usize;
        let radius = size as f32;
        let (cx, cy) = match corner {
            0 => (radius, radius), // tl: transparent circle at bottom-right
            1 => (0.0, radius),    // tr: transparent circle at bottom-left
            2 => (radius, 0.0),    // bl: transparent circle at top-right
            _ => (0.0, 0.0),       // br: transparent circle at top-left
        };
        let mut pixels = vec![0u8; size * size * 4];
        for py in 0..size {
            for px in 0..size {
                let mut outside = 0u32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let dx = (px as f32 + (sx as f32 + 0.5) / 4.0) - cx;
                        let dy = (py as f32 + (sy as f32 + 0.5) / 4.0) - cy;
                        if dx * dx + dy * dy >= radius * radius {
                            outside += 1;
                        }
                    }
                }
                let a = (outside * 255 / 16) as f32 / 255.0;
                let idx = (py * size + px) * 4;
                pixels[idx] = (r * a).round() as u8;
                pixels[idx + 1] = (g * a).round() as u8;
                pixels[idx + 2] = (b * a).round() as u8;
                pixels[idx + 3] = (a * 255.0).round() as u8;
            }
        }
        let _ = image.add_bitmap(
            scale,
            size as i32,
            size as i32,
            ColorType::RGBA_8888,
            AlphaType::PREMULTIPLIED,
            Some(&pixels),
        );
    }
    Some(image)
}

wrap_button_delegate! {
    struct CornerDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: CORNER_RADIUS,
                height: CORNER_RADIUS,
            }
        }
    }

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {}
    }
}

/// Create a native non-interactive LabelButton displaying one corner mask.
pub(crate) fn create_corner_button(corner: usize, argb: u32) -> Option<LabelButton> {
    let mut delegate = CornerDelegate::new();
    let btn = label_button_create(Some(&mut delegate), Some(&CefString::from("")))?;
    let v: View = (&btn).into();
    v.set_background_color(0);
    v.set_enabled(0);
    v.set_focusable(0);
    btn.set_ink_drop_enabled(0);
    btn.set_horizontal_alignment(HorizontalAlignment::CENTER);
    if let Some(mut img) = build_corner_image(corner, argb) {
        btn.set_image(ButtonState::NORMAL, Some(&mut img));
        btn.set_image(ButtonState::DISABLED, Some(&mut img));
    }
    Some(btn)
}

/// Regenerate all 4 corner-mask bitmaps when the frame theme colour changes.
pub(crate) fn update_corner_images(shell: &Shell) {
    for (i, btn) in shell.corner_buttons.iter().enumerate() {
        if let Some(btn) = btn
            && let Some(mut img) = build_corner_image(i, shell.frame_bg)
        {
            btn.set_image(ButtonState::NORMAL, Some(&mut img));
            btn.set_image(ButtonState::DISABLED, Some(&mut img));
        }
    }
}

/// Round the page content corners with native 16px RGBA anti-aliased
/// mask overlays in the frame colour (Zen style). Content rect mirrors
/// the insets in apply_layout: attached to sidebar/topbar, 8px frame on
/// free sides.
/// `LabelButton` has a ~6px horizontal internal border, so we widen the
/// transparent overlay by `HPAD` on each side (shifted left by `HPAD`)
/// and center-align the button so the 16x16 image renders unclipped at
/// the exact corner.
fn position_corners(shell: &Shell, top_h: i32, side_w: i32, borderless: bool) {
    const HPAD: i32 = 8;
    let win = shell.window.bounds();
    let left = if side_w > 0 || borderless { 0 } else { 8 };
    let top = if top_h > 0 || borderless { 0 } else { 8 };
    let frame = if borderless { 0 } else { 8 };
    let x = side_w + left;
    let y = top_h + top;
    let w = (win.width - x - frame).max(0);
    let h = (win.height - y - frame).max(0);
    let positions = [
        (x, y),
        (x + w - CORNER_RADIUS, y),
        (x, y + h - CORNER_RADIUS),
        (x + w - CORNER_RADIUS, y + h - CORNER_RADIUS),
    ];
    for (overlay, (cx, cy)) in shell.corner_overlays.iter().zip(positions) {
        if let Some(overlay) = overlay {
            overlay.set_bounds(Some(&Rect {
                x: cx - HPAD,
                y: cy,
                width: CORNER_RADIUS + HPAD * 2,
                height: CORNER_RADIUS,
            }));
            overlay.set_visible(if borderless { 0 } else { 1 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawer_height_uses_measured_content() {
        // A short panel sizes down; the 500px default only applies
        // when nothing was measured yet.
        assert_eq!(drawer_overlay_height(0, 860), 500);
        assert_eq!(drawer_overlay_height(300, 860), 300);
        assert_eq!(drawer_overlay_height(480, 860), 480);
        // Never smaller than a usable panel, never taller than the
        // window or the 500px cap.
        assert_eq!(drawer_overlay_height(80, 860), 200);
        assert_eq!(drawer_overlay_height(900, 860), 500);
        assert_eq!(drawer_overlay_height(600, 400), 400);
    }
}
