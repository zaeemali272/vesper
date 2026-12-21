//! Layout engine: one apply function fed by separate state inputs
//! (layout mode, auto-hide, hover, drawer, transient reveal, PiP,
//! fullscreen) so transient states never overwrite persisted choices.

use std::sync::atomic::{AtomicI32, Ordering};

use cef::rc::Rc as _;
use cef::{
    AxisAlignment, BoxLayoutSettings, BrowserViewDelegate, ImplBoxLayout, ImplBrowserViewDelegate,
    ImplPanel, ImplView, ImplViewDelegate, Insets, RuntimeStyle, Size, View,
    WrapBrowserViewDelegate, wrap_browser_view_delegate,
};

use super::shell::Shell;

static SIDEBAR_TARGET_W: AtomicI32 = AtomicI32::new(248);
static TOPBAR_TARGET_H: AtomicI32 = AtomicI32::new(0);

const SIDEBAR_W: i32 = 248;
const COLLAPSED_W: i32 = 44;
const DRAWER_W: i32 = 288;
const TOPBAR_H: i32 = 46;
const DRAWER_TOP_H: i32 = TOPBAR_H + 380;
const HIDDEN_STRIP: i32 = 6;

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

    // Drawer needs room: expand the collapsed rail / horizontal top bar
    // transiently. Restored when the drawer closes; layout is untouched.
    if shell.drawer_open {
        match shell.layout.as_str() {
            "collapsed" => side_w = DRAWER_W,
            "horizontal" => top_h = DRAWER_TOP_H,
            _ => {}
        }
    }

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

    (top_h, side_w, 4)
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
        between_child_spacing: if top_h > 0 && !borderless { 4 } else { 0 },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let outer_layout = shell.window.set_to_box_layout(Some(&outer_settings));

    let body_settings = BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: if side_w > 0 && !borderless { 4 } else { 0 },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let body_layout = shell.body_panel.set_to_box_layout(Some(&body_settings));

    let split = shell.shown.len() > 1;
    let content_settings = BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: if split { 4 } else { 0 },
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

    top_v.invalidate_layout();
    chrome_v.invalidate_layout();
    body_v.invalidate_layout();
    shell.window.layout();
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
