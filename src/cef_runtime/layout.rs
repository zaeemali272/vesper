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
    let drawer_rect = if shell.drawer_open {
        position_drawer(shell)
    } else {
        None
    };
    let popup_rect = if !shell.popup_kind.is_empty() {
        position_popup(shell)
    } else {
        None
    };
    position_hover_strips(shell, top_h, side_w);
    // A corner mask whose painted square is covered by an open
    // overlay is hidden: the overlay is opaque and paints over the
    // mask anyway, so a visible mask would draw its dark frame colour
    // across the popup's corner (Round 7: black wedge in the menu's
    // top-right corner). The masks come back when the overlay closes
    // (see refresh_corners).
    position_corners(shell, top_h, side_w, borderless, &[drawer_rect, popup_rect]);

    top_v.invalidate_layout();
    chrome_v.invalidate_layout();
    body_v.invalidate_layout();
    shell.window.layout();
}

/// Room (px) inside an overlay view around the floating panel: the
/// panel sits this far inside its (opaque) view so its CSS drop shadow
/// has somewhere to paint, over the sampled page colour. Without it
/// the shadow is clipped at the view bounds and the panel reads as
/// docked, not floating (Rounds 5–6).
pub(crate) const POPUP_SHADOW: i32 = 12;
/// Gap (px) between an overlay view and the window edges / topbar.
/// Page must be visible behind all four of the panel's corners, or
/// the radius cannot be seen at all — Round 6's menu was flush
/// against the right edge and the topbar, so its right-hand corners
/// had nothing behind them and read as square.
pub(crate) const POPUP_EDGE: i32 = 10;
/// Fixed panel widths (px) for the menu kinds that do not size
/// themselves; the view is the panel plus `POPUP_SHADOW` on each side.
const MENU_PANEL_W: i32 = 238;
const TABSEARCH_PANEL_W: i32 = 560;

/// View rect for a floating popup: the panel rect grown by
/// `POPUP_SHADOW` on every side, then clamped inside the window so at
/// least `POPUP_EDGE` of page stays visible around the view. Pure, so
/// the geometry is unit-testable without a CEF window.
fn float_view_rect(
    panel_x: i32,
    panel_y: i32,
    panel_w: i32,
    panel_h: i32,
    win_w: i32,
    win_h: i32,
) -> Rect {
    let width = (panel_w + 2 * POPUP_SHADOW).min((win_w - 2 * POPUP_EDGE).max(0));
    let height = (panel_h + 2 * POPUP_SHADOW).min((win_h - 2 * POPUP_EDGE).max(0));
    let x =
        (panel_x - POPUP_SHADOW).clamp(POPUP_EDGE, (win_w - width - POPUP_EDGE).max(POPUP_EDGE));
    let y =
        (panel_y - POPUP_SHADOW).clamp(POPUP_EDGE, (win_h - height - POPUP_EDGE).max(POPUP_EDGE));
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Three-dot menu: panel anchored 12px below the topbar (so the view's
/// top edge lands exactly on the topbar's bottom edge, never over it)
/// and 10px off the right window edge (never flush, Round 6's bug).
/// `panel_h` is the height the menu page measured for its own content.
/// Clamped to the space below the topbar: on a short window the menu
/// must shrink and scroll internally, never run off the bottom edge
/// (laptop shot 4: 'Fullscreen' half cut off, scrollbar showing).
fn menu_view_rect(win_w: i32, win_h: i32, top_h: i32, panel_h: i32) -> Rect {
    let panel_x = (win_w - MENU_PANEL_W - POPUP_EDGE).max(POPUP_EDGE);
    let panel_y = top_h + POPUP_SHADOW;
    let max_h = (win_h - panel_y - POPUP_EDGE - POPUP_SHADOW).max(0);
    float_view_rect(
        panel_x,
        panel_y,
        MENU_PANEL_W,
        panel_h.min(max_h),
        win_w,
        win_h,
    )
}

/// Tab context menu: panel anchored at the cursor, clamped inside the
/// window with the edge gap — opening upward from the cursor when the
/// cursor is low. Five rows (Duplicate / Pin / Close / Reopen / Sleep),
/// 36px each plus 10px of panel padding; the height is clamped to the
/// tallest panel the window can hold, so the rows never run off the
/// bottom edge.
fn tabmenu_view_rect(win_w: i32, win_h: i32, top_h: i32, cursor_x: i32, cursor_y: i32) -> Rect {
    let max_h = (win_h - (top_h + POPUP_SHADOW) - POPUP_EDGE - POPUP_SHADOW).max(0);
    let panel_h = (5 * 36 + 10).min(max_h);
    let panel_x = cursor_x.clamp(
        POPUP_EDGE,
        (win_w - MENU_PANEL_W - POPUP_EDGE).max(POPUP_EDGE),
    );
    let panel_y = cursor_y.clamp(
        top_h + POPUP_SHADOW,
        (win_h - panel_h - POPUP_EDGE - POPUP_SHADOW).max(top_h + POPUP_SHADOW),
    );
    float_view_rect(panel_x, panel_y, MENU_PANEL_W, panel_h, win_w, win_h)
}

/// Tab search: centred panel, 12px below the topbar (view top on the
/// topbar's bottom edge). `panel_h` is the height the page computed
/// for its rows (capped at 440 by the page); clamped to the space
/// below the topbar like the menu.
fn tabsearch_view_rect(win_w: i32, win_h: i32, top_h: i32, panel_h: i32) -> Rect {
    let panel_x = ((win_w - TABSEARCH_PANEL_W).max(0) / 2).max(POPUP_EDGE);
    let panel_y = top_h + POPUP_SHADOW;
    let max_h = (win_h - panel_y - POPUP_EDGE - POPUP_SHADOW).max(0);
    float_view_rect(
        panel_x,
        panel_y,
        TABSEARCH_PANEL_W,
        panel_h.min(max_h),
        win_w,
        win_h,
    )
}

/// Download shelf: small pill anchored bottom-right; the view stays
/// 14px clear of the window edges (as before), the panel 12px further
/// in for its shadow.
fn shelf_view_rect(win_w: i32, win_h: i32, panel_w: i32, panel_h: i32) -> Rect {
    let panel_x = (win_w - panel_w - 14 - POPUP_SHADOW).max(POPUP_EDGE);
    let panel_y = (win_h - panel_h - 14 - POPUP_SHADOW).max(POPUP_EDGE);
    float_view_rect(panel_x, panel_y, panel_w, panel_h, win_w, win_h)
}

/// Address-bar suggestions: panel anchored under the URL form the
/// chrome measured (posted x/width); the view's top edge sits on the
/// topbar's bottom edge, so the panel itself floats 12px below it.
fn suggest_view_rect(
    win_w: i32,
    win_h: i32,
    top_h: i32,
    side_w: i32,
    posted_x: i32,
    panel_w: i32,
    panel_h: i32,
) -> Rect {
    let panel_x = if posted_x > 0 { posted_x } else { side_w + 108 };
    let panel_y = top_h + POPUP_SHADOW;
    let max_h = (win_h - panel_y - POPUP_EDGE - POPUP_SHADOW).max(0);
    float_view_rect(panel_x, panel_y, panel_w, panel_h.min(max_h), win_w, win_h)
}

/// Permission prompt: a floating card centred under the topbar, over
/// the page — Chrome-style. It must NOT push the page down: the old
/// strip/pill grew the topbar view and moved the content (Rounds 6–7
/// only measured its height). The card's width/height are the ones
/// the chrome measured for its text; clamped to the window so a long
/// origin/label wraps inside the card instead of running off an edge.
fn permission_view_rect(win_w: i32, win_h: i32, top_h: i32, panel_w: i32, panel_h: i32) -> Rect {
    let panel_x = ((win_w - panel_w).max(0) / 2).max(POPUP_EDGE);
    let panel_y = top_h + POPUP_SHADOW;
    let max_h = (win_h - panel_y - POPUP_EDGE - POPUP_SHADOW).max(0);
    float_view_rect(panel_x, panel_y, panel_w, panel_h.min(max_h), win_w, win_h)
}

/// Drawer: panel 10px clear of the sidebar/rail on the left and 10px
/// off the bottom (view edges), bottom-anchored as before. `content_h`
/// is the measured panel height (see `drawer_overlay_height`); clamped
/// to the tallest panel the window can hold so it never runs off the top.
fn drawer_view_rect(win_w: i32, win_h: i32, side_w: i32, content_h: i32) -> Rect {
    let panel_w = DRAWER_OVERLAY_W;
    let panel_x = side_w + POPUP_EDGE + POPUP_SHADOW;
    let max_h = (win_h - 2 * POPUP_EDGE - 2 * POPUP_SHADOW).max(0);
    let content_h = content_h.min(max_h);
    let panel_y = (win_h - content_h - POPUP_EDGE - POPUP_SHADOW).max(POPUP_EDGE);
    float_view_rect(panel_x, panel_y, panel_w, content_h, win_w, win_h)
}

/// Position the floating drawer overlay bottom-anchored (popping up
/// from the footer), clear of the sidebar/rail, overlapping page
/// content, clamped to the window. The view is inset from the window
/// edges and the panel sits 12px inside it (see `POPUP_SHADOW`), so
/// the drawer floats with a shadow instead of docking against the
/// sidebar and the bottom edge.
pub(crate) fn position_drawer(shell: &Shell) -> Option<cef::Rect> {
    let Some(overlay) = &shell.drawer_overlay else {
        return None;
    };
    let (_top_h, side_w, _pad) = compute_sizes(shell);
    let win = shell.window.bounds();
    // Size to the content the drawer measured (0 = the 500px
    // default); a short panel like "No bookmarks yet" must not
    // leave a tall empty drawer behind.
    let content_h = drawer_overlay_height(shell.drawer_h, win.height);
    let rect = drawer_view_rect(win.width, win.height, side_w, content_h);
    overlay.set_bounds(Some(&rect));
    Some(rect)
}

/// Sample the page colour under an overlay's top-left corner, a few
/// pixels inside the rounded-corner cutout, so the overlay page can
/// paint its background that colour and its corners blend with the
/// page. Must run while the overlay is still hidden (the pixel is the
/// page, not the overlay).
///
/// When sampling is unavailable — no X11 display, e.g. Wayland
/// without XWayland — it falls back to the theme background
/// (`fallback_argb`, the shell's `frame_bg`) instead of returning
/// nothing. The old `None` path left the overlay page transparent,
/// so Blink painted its dark canvas and the corners read as square
/// dark blocks on a light page. The theme colour is only a guess
/// about the page (right for dark pages and Vesper's own pages, wrong
/// on a light page in dark theme), but it is never worse than the
/// dark canvas, and the geometry + shadow + border still make the
/// panel read as a floating rounded card. The failure is logged once
/// per process so it is diagnosable instead of silent.
///
/// Honest scope note: this is colour-matching, not transparency —
/// windowed CEF surfaces are opaque, so the page never literally
/// shows through. What makes the corners *read* as rounded is not
/// this sample alone but the geometry around it: the view is inset
/// from the window edges (`POPUP_EDGE`), the panel sits 12px inside
/// the view (`POPUP_SHADOW`) with a real drop shadow, and the panel
/// has a visible border and 16px radius. On a busy image background
/// a single sampled colour can still be a shade off at one corner.
fn sample_overlay_bg(rect: &cef::Rect, fallback_argb: u32) -> String {
    // A few px inside the overlay's top-left corner, on the page
    // rather than in the 8px content inset gap next to the sidebar
    // (which is dark frame, not the page). Sampled while the overlay
    // is still hidden, so the pixel is the page.
    let x = rect.x + 12;
    let y = rect.y + 12;
    if let Some(rgb) = super::screen::sample_screen_pixel(x, y) {
        return super::screen::rgb_to_hex(rgb);
    }
    static SAMPLE_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAMPLE_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!(
            "Vesper: overlay colour sampling unavailable (no X11 display — Wayland without XWayland?); using theme background {} for popup corners",
            argb_to_hex(fallback_argb)
        );
    }
    argb_to_hex(fallback_argb)
}

/// `0xAARRGGBB` (as stored in `Shell::frame_bg`) to a CSS `#rrggbb`.
fn argb_to_hex(argb: u32) -> String {
    format!("#{:06x}", argb & 0x00ff_ffff)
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
/// The view rect comes from the `*_view_rect` helpers: the panel plus
/// 12px of shadow room on every side, inset 10px from the window edges
/// so page shows behind all four corners. Returns the bounds the
/// overlay was given, so callers can sample the page colour underneath
/// before showing it.
pub(crate) fn position_popup(shell: &Shell) -> Option<cef::Rect> {
    let Some(overlay) = &shell.popup_overlay else {
        return None;
    };
    let (top_h, side_w, _pad) = compute_sizes(shell);
    let win = shell.window.bounds();
    let rect = if shell.popup_kind == "tabsearch" {
        // Honour the height the chrome measured (default 440); a short
        // list sizes down instead of leaving dead space below it.
        let h = if shell.popup_h > 0 {
            shell.popup_h.clamp(0, 440)
        } else {
            440
        };
        tabsearch_view_rect(win.width, win.height, top_h, h)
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
        menu_view_rect(win.width, win.height, top_h, h)
    } else if shell.popup_kind == "tabmenu" {
        // Tab context menu: anchored at the cursor, clamped inside
        // the window with the edge gap.
        tabmenu_view_rect(win.width, win.height, top_h, shell.popup_x, shell.popup_y)
    } else if shell.popup_kind == "shelf" {
        // Download shelf: a small pill anchored bottom-right of the
        // window, sized to its text by the chrome (self-measured).
        let width = shell.popup_w.clamp(200, 560);
        let height = shell.popup_h.clamp(30, 80);
        shelf_view_rect(win.width, win.height, width, height)
    } else if shell.popup_kind == "permission" {
        // Permission prompt: a floating card centred under the topbar,
        // sized to its text by the chrome (self-measured). Defaults
        // cover the first open before the card has measured itself.
        let width = if shell.popup_w > 0 {
            shell.popup_w.clamp(320, 640)
        } else {
            420
        };
        let height = if shell.popup_h > 0 {
            shell.popup_h.clamp(60, 420)
        } else {
            120
        };
        permission_view_rect(win.width, win.height, top_h, width, height)
    } else {
        // Address-bar suggestions: anchor under the URL form the
        // chrome measured (posted x/width); fall back to the old
        // left-of-window placement when nothing was posted.
        let h = if shell.popup_h > 0 {
            shell.popup_h
        } else {
            120
        };
        let width = if shell.popup_w > 0 {
            shell.popup_w.clamp(280, 980)
        } else {
            (win.width - (side_w + 108) - 60).clamp(280, 980)
        };
        suggest_view_rect(
            win.width,
            win.height,
            top_h,
            side_w,
            shell.popup_x,
            width,
            h,
        )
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
        shell.popup_bg = rect.as_ref().map(|r| sample_overlay_bg(r, shell.frame_bg));
        if let Some(overlay) = &shell.popup_overlay {
            overlay.set_visible(1);
        }
        refresh_corners(shell, &[None, rect]);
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
        refresh_corners(shell, &[]);
    }
}

/// Deny the permission prompt the open card is showing, but only if
/// it is still the pending one. The user may already have answered
/// it — Allow/Block posts the decision, then closes the card — in
/// which case the slot now holds the NEXT queued prompt or nothing,
/// and denying that would answer a question nobody was asked.
/// Also clears a pending extension install the card was showing, so
/// it is not re-presented on the next poll. Resolving an already
/// answered prompt is a no-op in `resolve_permission`, so this is
/// safe to call from every close path (outside click, Escape, the
/// card's own dismiss button).
fn deny_shown_permission_prompt(shell: &mut Shell) {
    let still_pending = crate::ipc::PENDING_PERMISSION
        .lock()
        .map(|p| *p == shell.permission_prompt)
        .unwrap_or(false);
    if still_pending && shell.permission_prompt.is_some() {
        // Dismiss remembers the denial, exactly like the card's own
        // Block/dismiss buttons (which post /api/permission with
        // allow:false): the site stays blocked until the user revokes
        // it in Site permissions. A one-time deny would re-prompt on
        // the site's next request, which is not what the old banner
        // did — only the presentation changed here.
        if let Some((origin, label)) = &shell.permission_prompt {
            crate::ipc::remember_permission(origin, label, false);
        }
        super::handlers::resolve_permission(false);
    }
    let ext_still_pending = crate::ipc::PENDING_EXTENSION_INSTALL
        .lock()
        .map(|p| *p == shell.permission_ext_install)
        .unwrap_or(false);
    if ext_still_pending
        && shell.permission_ext_install.is_some()
        && let Ok(mut slot) = crate::ipc::PENDING_EXTENSION_INSTALL.lock()
    {
        *slot = None;
    }
    shell.permission_prompt = None;
    shell.permission_ext_install = None;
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
            shell.popup_bg = rect.as_ref().map(|r| sample_overlay_bg(r, shell.frame_bg));
            // Remember which prompt this card is showing, so closing
            // it can deny exactly that prompt (see the close branch).
            if kind == "permission" {
                shell.permission_prompt = crate::ipc::PENDING_PERMISSION
                    .lock()
                    .ok()
                    .and_then(|p| p.clone());
                shell.permission_ext_install = crate::ipc::PENDING_EXTENSION_INSTALL
                    .lock()
                    .ok()
                    .and_then(|p| p.clone());
            }
        }
        if let Some(overlay) = &shell.popup_overlay {
            overlay.set_visible(1);
        }
        // Hide any content corner mask this overlay covers (see
        // position_corners); a re-post only re-positions, so refresh
        // on every open.
        refresh_corners(shell, &[None, rect]);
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
    } else {
        // Closing a permission card dismisses the prompt it showed:
        // fail closed (deny), never silently allow, and never leave
        // it pending — a pending prompt would make the chrome re-open
        // the card on its next poll, so the card could never be
        // dismissed by clicking the page. Identity-guarded (see
        // `deny_shown_permission_prompt`): an already-answered prompt
        // must not turn into a denial of the next queued one. This
        // runs before the overlay borrow below (it needs `&mut Shell`).
        if shell.popup_kind == "permission" {
            deny_shown_permission_prompt(shell);
        }
        if let Some(overlay) = &shell.popup_overlay {
            overlay.set_visible(0);
            refresh_corners(shell, &[]);
        }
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
            shell.drawer_bg = rect.as_ref().map(|r| sample_overlay_bg(r, shell.frame_bg));
        }
        shell.drawer_visible = true;
        if let Some(overlay) = &shell.drawer_overlay {
            overlay.set_visible(1);
        }
        refresh_corners(shell, &[rect, None]);
        let view: View = (&shell.drawer_view).into();
        view.request_focus();
    } else {
        shell.drawer_visible = false;
        if let Some(overlay) = &shell.drawer_overlay {
            overlay.set_visible(0);
        }
        refresh_corners(shell, &[]);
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
/// True when two rects share at least one pixel.
fn rects_overlap(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Re-evaluate the content corner masks against the given overlay
/// rects (see `position_corners`). The open paths call this with the
/// overlay they just showed; the close branches call it with `&[]`
/// to bring the masks back — those paths do not run a full
/// `apply_layout`, and without it a content corner would stay square
/// after its menu closed.
pub(crate) fn refresh_corners(shell: &Shell, covered: &[Option<Rect>]) {
    let (top_h, side_w, _pad) = compute_sizes(shell);
    let borderless = shell.pip || shell.fullscreen;
    position_corners(shell, top_h, side_w, borderless, covered);
}

fn position_corners(
    shell: &Shell,
    top_h: i32,
    side_w: i32,
    borderless: bool,
    covered: &[Option<Rect>],
) {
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
            // The mask's painted square is the 16x16 image at (cx, cy).
            // Hide it when an open overlay covers that square: the
            // overlay is opaque and paints over the mask anyway, so a
            // visible mask would draw its dark frame colour across the
            // popup's own corner (Round 7: black wedge in the menu's
            // top-right corner). The content corner underneath is
            // hidden behind the overlay, so nothing is lost; the mask
            // comes back via refresh_corners when the overlay closes.
            let painted = Rect {
                x: cx,
                y: cy,
                width: CORNER_RADIUS,
                height: CORNER_RADIUS,
            };
            let hidden_by_overlay = covered
                .iter()
                .flatten()
                .any(|rect| rects_overlap(&painted, rect));
            overlay.set_visible(if borderless || hidden_by_overlay {
                0
            } else {
                1
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_views_float_inside_the_window() {
        // 1400x860 window, 46px topbar, 44px collapsed rail — the
        // geometry the screenshots use.
        // Menu: 238px panel, view 262 wide, 10px off the right edge,
        // view top exactly on the topbar's bottom edge (never over it),
        // panel 12px below the topbar.
        let m = menu_view_rect(1400, 860, 46, 580);
        assert_eq!((m.x, m.y, m.width, m.height), (1128, 46, 262, 604));
        assert_eq!(m.x + m.width, 1400 - POPUP_EDGE);
        // Tab search: centred, same top treatment.
        let t = tabsearch_view_rect(1400, 860, 46, 300);
        assert_eq!((t.x, t.y, t.width, t.height), (408, 46, 584, 324));
        // Tab menu at the cursor: panel 12px below the topbar at
        // minimum, view inside the window on every side.
        let tm = tabmenu_view_rect(1400, 860, 46, 1300, 20);
        assert_eq!((tm.x, tm.y, tm.width, tm.height), (1128, 46, 262, 214));
        assert!(tm.x + tm.width <= 1400 - POPUP_EDGE);
        // Shelf: view 14px clear of the right and bottom edges.
        let s = shelf_view_rect(1400, 860, 320, 40);
        assert_eq!((s.x, s.y, s.width, s.height), (1042, 782, 344, 64));
        assert_eq!(s.x + s.width, 1400 - 14);
        assert_eq!(s.y + s.height, 860 - 14);
        // Suggestions: view top on the topbar's bottom edge, panel
        // 12px below it; posted anchor honoured.
        let sg = suggest_view_rect(1400, 860, 46, 44, 200, 500, 120);
        assert_eq!((sg.x, sg.y, sg.width, sg.height), (188, 46, 524, 144));
        // Drawer: view 10px clear of the rail (44px) and the bottom.
        let d = drawer_view_rect(1400, 860, 44, 400);
        assert_eq!((d.x, d.y, d.width, d.height), (54, 426, 364, 424));
        assert_eq!(d.y + d.height, 860 - POPUP_EDGE);
        // Short windows (laptop shot 4): the menu height clamps to the
        // space below the topbar and the view never runs off the bottom
        // edge — the panel scrolls internally instead of clipping.
        // 700px tall: the 592px menu still fits whole, no scroll.
        let m700 = menu_view_rect(1400, 700, 46, 592);
        assert_eq!(
            (m700.x, m700.y, m700.width, m700.height),
            (1128, 46, 262, 616)
        );
        assert!(m700.y + m700.height <= 700 - POPUP_EDGE);
        // 600px tall: the panel clamps to 520, view bottom on the edge gap.
        let m600 = menu_view_rect(1400, 600, 46, 592);
        assert_eq!(
            (m600.x, m600.y, m600.width, m600.height),
            (1128, 46, 262, 544)
        );
        assert_eq!(m600.y + m600.height, 600 - POPUP_EDGE);
        // Tab menu near the bottom opens upward from the cursor.
        let tm_low = tabmenu_view_rect(1400, 860, 46, 700, 800);
        assert_eq!(
            (tm_low.x, tm_low.y, tm_low.width, tm_low.height),
            (688, 636, 262, 214)
        );
        assert_eq!(tm_low.y + tm_low.height, 860 - POPUP_EDGE);
        // Tiny window: nothing escapes the window or goes negative.
        let tiny = menu_view_rect(300, 200, 46, 580);
        assert!(tiny.x >= 0 && tiny.y >= 0);
        assert!(tiny.x + tiny.width <= 300 && tiny.y + tiny.height <= 200);
    }

    #[test]
    fn permission_card_floats_centred_under_the_topbar() {
        // 1400x860, 46px topbar: 420px card centred, view top exactly
        // on the topbar's bottom edge, page visible on every side.
        let p = permission_view_rect(1400, 860, 46, 420, 120);
        assert_eq!((p.x, p.y, p.width, p.height), (478, 46, 444, 144));
        assert_eq!(p.x, (1400 - p.width) / 2);
        assert!(p.y + p.height <= 860 - POPUP_EDGE);
        // A tall card clamps to the space below the topbar instead of
        // running off the bottom edge.
        let tall = permission_view_rect(1400, 400, 46, 420, 500);
        assert_eq!(tall.y + tall.height, 400 - POPUP_EDGE);
        // No topbar (vertical layout): the card sits 12px below the
        // window top, still centred and inside the window.
        let no_top = permission_view_rect(1400, 860, 0, 420, 120);
        assert_eq!((no_top.x, no_top.y), (478, 10));
    }

    #[test]
    fn argb_to_hex_drops_alpha() {
        assert_eq!(argb_to_hex(0xff0c0f10), "#0c0f10");
        assert_eq!(argb_to_hex(0xffeef1ef), "#eef1ef");
    }

    #[test]
    fn rects_overlap_detects_shared_pixels() {
        let a = Rect {
            x: 0,
            y: 0,
            width: 16,
            height: 16,
        };
        assert!(rects_overlap(
            &a,
            &Rect {
                x: 15,
                y: 15,
                width: 10,
                height: 10
            }
        ));
        assert!(!rects_overlap(
            &a,
            &Rect {
                x: 16,
                y: 0,
                width: 10,
                height: 10
            }
        ));
        assert!(!rects_overlap(
            &a,
            &Rect {
                x: 0,
                y: 16,
                width: 10,
                height: 10
            }
        ));
    }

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
