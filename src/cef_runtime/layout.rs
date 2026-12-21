//! Layout engine: one apply function fed by separate state inputs
//! (layout mode, auto-hide, hover, drawer, transient reveal, PiP,
//! fullscreen) so transient states never overwrite persisted choices.

use std::sync::atomic::{AtomicI32, Ordering};

use cef::rc::Rc as _;
use cef::{
    AxisAlignment, BoxLayoutSettings, BrowserViewDelegate, ImplBoxLayout, ImplBrowserViewDelegate,
    ImplOverlayController, ImplPanel, ImplView, ImplViewDelegate, Insets, Rect, RuntimeStyle, Size,
    View, WrapBrowserViewDelegate, wrap_browser_view_delegate,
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
    drawer_v.set_background_color(bg);
    if shell.drawer_open {
        position_drawer(shell);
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
pub(crate) fn position_drawer(shell: &Shell) {
    let Some(overlay) = &shell.drawer_overlay else {
        return;
    };
    let (_top_h, side_w, _pad) = compute_sizes(shell);
    let win = shell.window.bounds();
    // Bottom-anchored, popping up from the footer buttons, and always
    // clear of the sidebar/rail (never floating on top of it).
    let x = if side_w > 0 { side_w + 8 } else { 8 };
    let width = DRAWER_OVERLAY_W.min((win.width - x - 8).max(200));
    let height = DRAWER_OVERLAY_H.min((win.height - 16).max(200));
    let y = (win.height - height - 8).max(8);
    overlay.set_bounds(Some(&Rect {
        x,
        y,
        width,
        height,
    }));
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
        position_drawer(shell);
        if let Some(overlay) = &shell.drawer_overlay {
            overlay.set_visible(1);
        }
        let view: View = (&shell.drawer_view).into();
        view.request_focus();
    } else {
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

pub(crate) const CORNER_R: i32 = 14;

wrap_browser_view_delegate! {
    pub(crate) struct CornerDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            // Must match the mask size: reusing HoverDelegate here
            // (preferred 5x5) shrank the masks to near-invisible.
            Size { width: CORNER_R, height: CORNER_R }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

/// Round the page content corners with 14px radial-gradient masks in
/// the frame colour (Zen style). Content rect mirrors the insets in
/// apply_layout: attached to sidebar/topbar, 8px frame on free sides.
fn position_corners(shell: &Shell, top_h: i32, side_w: i32, borderless: bool) {
    const R: i32 = CORNER_R;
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
        (x + w - R, y),
        (x, y + h - R),
        (x + w - R, y + h - R),
    ];
    for (overlay, (cx, cy)) in shell.corner_overlays.iter().zip(positions) {
        if let Some(overlay) = overlay {
            overlay.set_bounds(Some(&Rect {
                x: cx,
                y: cy,
                width: R,
                height: R,
            }));
            overlay.set_visible(if borderless { 0 } else { 1 });
        }
    }
}
