//! Pure desktop window model: layout, hit testing, z-order, dragging and close.
//!
//! The text shell and GUI runtime stay separate from this module. Everything
//! here is pure and host-testable: it works on rectangles and window state,
//! not on the framebuffer or hardware.

use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::Rect;

/// Height of the desktop top bar in pixels.
pub const TOP_BAR_HEIGHT: i32 = 60;
/// Height of a window title bar in pixels.
pub const TITLE_BAR_HEIGHT: i32 = 44;
/// Width and height of a window close button in pixels.
pub const CLOSE_SIZE: i32 = 24;
/// Distance from the window's top and right edges to the close button.
pub const CLOSE_MARGIN: i32 = 10;

/// The built-in desktop windows and apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    About,
    System,
    Terminal,
    Files,
    Edit,
    Status,
}

impl WindowKind {
    /// Short name used in logs and labels.
    pub fn name(self) -> &'static str {
        match self {
            WindowKind::About => "About",
            WindowKind::System => "System",
            WindowKind::Terminal => "Terminal",
            WindowKind::Files => "Files",
            WindowKind::Edit => "Edit",
            WindowKind::Status => "Status",
        }
    }
}

/// Result of clicking a top-bar app button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    /// A new window was created with this id.
    Opened(u32),
    /// An existing window was brought to the front.
    Focused(u32),
}

impl OpenOutcome {
    pub fn id(self) -> u32 {
        match self {
            OpenOutcome::Opened(id) | OpenOutcome::Focused(id) => id,
        }
    }
}

/// Top-bar app buttons, left to right.
pub const APP_BUTTONS: [WindowKind; 6] = [
    WindowKind::Terminal,
    WindowKind::Files,
    WindowKind::Edit,
    WindowKind::About,
    WindowKind::System,
    WindowKind::Status,
];
/// Left edge of the first app button.
pub const APP_BUTTON_X: i32 = 300;
/// Top edge of the app buttons.
pub const APP_BUTTON_Y: i32 = 12;
/// Width of one app button.
pub const APP_BUTTON_W: i32 = 92;
/// Height of one app button.
pub const APP_BUTTON_H: i32 = 36;
/// Horizontal distance between app button left edges.
pub const APP_BUTTON_STRIDE: i32 = 100;

/// Rectangle of the top-bar button for `kind`.
pub fn app_button_rect(kind: WindowKind) -> Rect {
    let index = APP_BUTTONS
        .iter()
        .position(|entry| *entry == kind)
        .unwrap_or(0) as i32;
    Rect::new(
        APP_BUTTON_X + index * APP_BUTTON_STRIDE,
        APP_BUTTON_Y,
        APP_BUTTON_W,
        APP_BUTTON_H,
    )
}

/// What lies under a pointer position inside a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowHit {
    Close(u32),
    TitleBar(u32),
    Body(u32),
}

/// One open desktop window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub id: u32,
    pub kind: WindowKind,
    pub rect: Rect,
}

impl Window {
    /// Title shown in the window's title bar.
    pub fn title(&self) -> &'static str {
        self.kind.name()
    }

    /// The close button rectangle in screen coordinates.
    pub fn close_rect(&self) -> Rect {
        Rect::new(
            self.rect.x + self.rect.w - CLOSE_MARGIN - CLOSE_SIZE,
            self.rect.y + CLOSE_MARGIN,
            CLOSE_SIZE,
            CLOSE_SIZE,
        )
    }

    /// The title bar band at the top of the window.
    pub fn title_rect(&self) -> Rect {
        Rect::new(
            self.rect.x,
            self.rect.y,
            self.rect.w,
            TITLE_BAR_HEIGHT.min(self.rect.h).max(0),
        )
    }

    /// The content area below the title bar.
    pub fn body_rect(&self) -> Rect {
        let top = self.rect.y + TITLE_BAR_HEIGHT;
        Rect::new(
            self.rect.x,
            top,
            self.rect.w,
            (self.rect.bottom() - top).max(0),
        )
    }
}

/// Active title-bar drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragState {
    pub id: u32,
    pub offset_x: i32,
    pub offset_y: i32,
}

/// Desktop state: open windows in bottom-to-top z-order and the active drag.
pub struct Desktop {
    screen_w: i32,
    screen_h: i32,
    windows: Vec<Window>,
    next_id: u32,
    drag: Option<DragState>,
}

impl Desktop {
    /// Creates the desktop with the About and System windows. System starts in
    /// front of About. Window sizes and positions are clamped to the screen.
    pub fn new(screen_w: i32, screen_h: i32) -> Self {
        let screen_w = screen_w.max(1);
        let screen_h = screen_h.max(1);
        let about = fit_window(1, WindowKind::About, screen_w, screen_h);
        let system = fit_window(2, WindowKind::System, screen_w, screen_h);
        Self {
            screen_w,
            screen_h,
            windows: vec![about, system],
            next_id: 3,
            drag: None,
        }
    }

    pub fn screen_width(&self) -> i32 {
        self.screen_w
    }

    pub fn screen_height(&self) -> i32 {
        self.screen_h
    }

    /// Open windows in bottom-to-top order (last window is in front).
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// Id of the front window, if any window is open.
    pub fn active_id(&self) -> Option<u32> {
        self.windows.last().map(|window| window.id)
    }

    pub fn window(&self, id: u32) -> Option<&Window> {
        self.windows.iter().find(|window| window.id == id)
    }

    pub fn close_rect(&self, id: u32) -> Option<Rect> {
        self.window(id).map(Window::close_rect)
    }

    /// The open window for an app kind, if any.
    pub fn window_for_kind(&self, kind: WindowKind) -> Option<&Window> {
        self.windows.iter().find(|window| window.kind == kind)
    }

    /// Kind of the focused (frontmost) window, if any.
    pub fn focused_kind(&self) -> Option<WindowKind> {
        self.windows.last().map(|window| window.kind)
    }

    /// Top-bar app button under `(x, y)`, if any.
    pub fn app_button_at(&self, x: i32, y: i32) -> Option<WindowKind> {
        APP_BUTTONS
            .iter()
            .copied()
            .find(|kind| app_button_rect(*kind).contains(x, y))
    }

    /// Opens the app's window, or brings its existing window to the front.
    /// There is at most one window per app kind.
    pub fn open_or_focus(&mut self, kind: WindowKind) -> OpenOutcome {
        if let Some(existing) = self.window_for_kind(kind) {
            let id = existing.id;
            self.bring_to_front(id);
            return OpenOutcome::Focused(id);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let window = fit_window(id, kind, self.screen_w, self.screen_h);
        self.windows.push(window);
        OpenOutcome::Opened(id)
    }

    /// Hit-tests the topmost window at screen position `(x, y)`.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<WindowHit> {
        for window in self.windows.iter().rev() {
            if !window.rect.contains(x, y) {
                continue;
            }
            if window.close_rect().contains(x, y) {
                return Some(WindowHit::Close(window.id));
            }
            if y < window.rect.y + TITLE_BAR_HEIGHT {
                return Some(WindowHit::TitleBar(window.id));
            }
            return Some(WindowHit::Body(window.id));
        }
        None
    }

    /// Handles a left-button press at `(x, y)`. Returns true when the visible
    /// desktop state changed. A press on a top-bar app button opens or focuses
    /// that app's window.
    pub fn pointer_down(&mut self, x: i32, y: i32) -> bool {
        if let Some(kind) = self.app_button_at(x, y) {
            self.drag = None;
            self.open_or_focus(kind);
            return true;
        }
        match self.hit_test(x, y) {
            None => {
                self.drag = None;
                false
            }
            Some(WindowHit::Close(id)) => {
                self.close(id);
                self.drag = None;
                true
            }
            Some(WindowHit::TitleBar(id)) => {
                let raised = self.bring_to_front(id);
                if let Some(window) = self.window(id) {
                    let offset_x = x - window.rect.x;
                    let offset_y = y - window.rect.y;
                    self.drag = Some(DragState {
                        id,
                        offset_x,
                        offset_y,
                    });
                    // Starting a drag may also raise the window.
                    true
                } else {
                    self.drag = None;
                    raised
                }
            }
            Some(WindowHit::Body(id)) => {
                let raised = self.bring_to_front(id);
                self.drag = None;
                raised
            }
        }
    }

    /// Moves the dragged window to follow pointer position `(x, y)`.
    /// Returns true when the window position changed.
    pub fn pointer_move(&mut self, x: i32, y: i32) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let Some(index) = self
            .windows
            .iter()
            .position(|window| window.id == drag.id)
        else {
            self.drag = None;
            return false;
        };
        let width = self.windows[index].rect.w;
        let height = self.windows[index].rect.h;
        let max_x = (self.screen_w - width).max(0);
        let max_y = (self.screen_h - height).max(TOP_BAR_HEIGHT);
        let new_x = (x - drag.offset_x).clamp(0, max_x);
        let new_y = (y - drag.offset_y).clamp(TOP_BAR_HEIGHT, max_y);
        let rect = &mut self.windows[index].rect;
        if rect.x == new_x && rect.y == new_y {
            return false;
        }
        rect.x = new_x;
        rect.y = new_y;
        true
    }

    /// Ends any active drag. Returns true when a drag was active.
    pub fn pointer_up(&mut self) -> bool {
        self.drag.take().is_some()
    }

    /// Closes a window by id. Returns true when the window was open.
    pub fn close(&mut self, id: u32) -> bool {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| window.id == id)
        else {
            return false;
        };
        self.windows.remove(index);
        if self.drag.is_some_and(|drag| drag.id == id) {
            self.drag = None;
        }
        true
    }

    /// Raises a window to the front. Returns true when z-order changed.
    pub fn bring_to_front(&mut self, id: u32) -> bool {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| window.id == id)
        else {
            return false;
        };
        if index + 1 == self.windows.len() {
            return false;
        }
        let window = self.windows.remove(index);
        self.windows.push(window);
        true
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn drag_id(&self) -> Option<u32> {
        self.drag.map(|drag| drag.id)
    }
}

/// Default window rectangle at 1280x720 for each app kind.
pub fn default_rect(kind: WindowKind) -> (i32, i32, i32, i32) {
    match kind {
        WindowKind::About => (130, 130, 460, 260),
        WindowKind::System => (540, 220, 480, 300),
        WindowKind::Terminal => (70, 100, 650, 430),
        WindowKind::Files => (740, 140, 470, 450),
        WindowKind::Edit => (100, 80, 640, 500),
        WindowKind::Status => (40, 140, 560, 420),
    }
}

fn fit_window(id: u32, kind: WindowKind, screen_w: i32, screen_h: i32) -> Window {
    let (base_x, base_y, base_w, base_h) = default_rect(kind);
    let max_w = (screen_w - 20).max(1);
    let max_h = (screen_h - TOP_BAR_HEIGHT - 20).max(1);
    let w = base_w.min(max_w).max(1).min(screen_w);
    let h = base_h.min(max_h).max(1).min((screen_h - TOP_BAR_HEIGHT).max(1));
    let max_x = (screen_w - w).max(0);
    let max_y = (screen_h - h).max(TOP_BAR_HEIGHT);
    let x = base_x.clamp(0, max_x);
    let y = base_y.clamp(TOP_BAR_HEIGHT, max_y);
    Window {
        id,
        kind,
        rect: Rect::new(x, y, w, h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_inside(desktop: &Desktop, window: &Window) {
        let r = window.rect;
        assert!(r.w > 0 && r.h > 0);
        assert!(r.x >= 0, "window left edge is off screen: {:?}", r);
        assert!(r.y >= TOP_BAR_HEIGHT, "window is under the top bar: {:?}", r);
        assert!(r.right() <= desktop.screen_width(), "window right edge is off screen: {:?}", r);
        assert!(
            r.bottom() <= desktop.screen_height(),
            "window bottom edge is off screen: {:?}",
            r
        );
    }

    #[test]
    fn initial_layout_has_about_below_system() {
        let desktop = Desktop::new(1280, 720);
        let windows = desktop.windows();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, 1);
        assert_eq!(windows[0].kind, WindowKind::About);
        assert_eq!(windows[0].title(), "About");
        assert_eq!(windows[0].rect, Rect::new(130, 130, 460, 260));
        assert_eq!(windows[1].id, 2);
        assert_eq!(windows[1].kind, WindowKind::System);
        assert_eq!(windows[1].title(), "System");
        assert_eq!(windows[1].rect, Rect::new(540, 220, 480, 300));
        assert_eq!(desktop.active_id(), Some(2));
        assert_eq!(desktop.screen_width(), 1280);
        assert_eq!(desktop.screen_height(), 720);
        assert!(!desktop.is_dragging());
        assert_eq!(desktop.drag_id(), None);
    }

    #[test]
    fn hit_test_finds_close_title_body_outside_and_topmost() {
        let desktop = Desktop::new(1280, 720);
        let system = desktop.window(2).unwrap();
        let close = system.close_rect();
        assert_eq!(close, Rect::new(986, 230, 24, 24));
        assert_eq!(
            desktop.hit_test(close.x + 4, close.y + 4),
            Some(WindowHit::Close(2))
        );
        assert_eq!(desktop.hit_test(700, 242), Some(WindowHit::TitleBar(2)));
        assert_eq!(desktop.hit_test(700, 400), Some(WindowHit::Body(2)));
        assert_eq!(desktop.hit_test(300, 250), Some(WindowHit::Body(1)));
        assert_eq!(desktop.hit_test(300, 150), Some(WindowHit::TitleBar(1)));
        assert_eq!(desktop.hit_test(10, 10), None);
        assert_eq!(desktop.hit_test(1270, 710), None);

        // In the overlap, the front window (System) wins.
        assert_eq!(desktop.hit_test(560, 240), Some(WindowHit::TitleBar(2)));
        assert_eq!(desktop.hit_test(560, 300), Some(WindowHit::Body(2)));

        let about_close = desktop.close_rect(1).unwrap();
        assert_eq!(
            desktop.hit_test(about_close.x + 2, about_close.y + 2),
            Some(WindowHit::Close(1))
        );
        // The hidden overlap belongs to the front window, not About behind it.
        assert_eq!(desktop.hit_test(500, 150), Some(WindowHit::TitleBar(1)));
        assert_eq!(desktop.hit_test(560, 150), Some(WindowHit::Close(1)));
    }

    #[test]
    fn clicking_a_body_brings_that_window_to_front() {
        let mut desktop = Desktop::new(1280, 720);
        assert_eq!(desktop.hit_test(560, 300), Some(WindowHit::Body(2)));

        assert!(desktop.pointer_down(300, 250));
        assert_eq!(desktop.active_id(), Some(1));
        assert_eq!(desktop.windows()[0].id, 2);
        assert_eq!(desktop.windows()[1].id, 1);
        assert!(!desktop.is_dragging());
        assert_eq!(desktop.hit_test(560, 300), Some(WindowHit::Body(1)));
        assert_eq!(desktop.hit_test(560, 240), Some(WindowHit::Body(1)));

        // Clicking the already front window leaves z-order unchanged.
        assert!(!desktop.pointer_down(300, 250));
        assert_eq!(desktop.active_id(), Some(1));
        assert_eq!(desktop.pointer_up(), false);

        assert!(desktop.bring_to_front(2));
        assert_eq!(desktop.active_id(), Some(2));
        assert_eq!(desktop.windows()[0].id, 1);
        assert!(!desktop.bring_to_front(2));
        assert!(!desktop.bring_to_front(99));
    }

    #[test]
    fn close_button_closes_the_hit_window_and_activates_the_lower_one() {
        let mut desktop = Desktop::new(1280, 720);
        let close = desktop.close_rect(2).unwrap();
        assert!(desktop.pointer_down(close.x + 5, close.y + 5));
        assert!(desktop.window(2).is_none());
        assert_eq!(desktop.windows().len(), 1);
        assert_eq!(desktop.active_id(), Some(1));
        assert!(!desktop.is_dragging());
        assert_eq!(desktop.hit_test(700, 242), None);
        assert!(!desktop.close(2));
        assert!(desktop.close(1));
        assert!(desktop.windows().is_empty());
        assert_eq!(desktop.active_id(), None);
        assert_eq!(desktop.hit_test(300, 250), None);
        assert!(!desktop.pointer_down(300, 250));
    }

    #[test]
    fn dragging_by_title_bar_moves_window() {
        let mut desktop = Desktop::new(1280, 720);
        assert_eq!(desktop.hit_test(700, 242), Some(WindowHit::TitleBar(2)));
        assert!(desktop.pointer_down(700, 242));
        assert!(desktop.is_dragging());
        assert_eq!(desktop.drag_id(), Some(2));

        // Moving without a press does nothing.
        let mut idle = Desktop::new(1280, 720);
        assert!(!idle.pointer_move(800, 312));
        assert_eq!(idle.window(2).unwrap().rect, Rect::new(540, 220, 480, 300));

        assert!(desktop.pointer_move(800, 312));
        assert_eq!(desktop.window(2).unwrap().rect, Rect::new(640, 290, 480, 300));
        // Same position again reports no change.
        assert!(!desktop.pointer_move(800, 312));
        assert!(desktop.pointer_up());
        assert!(!desktop.is_dragging());
        assert!(!desktop.pointer_up());
        assert!(!desktop.pointer_move(900, 400));
        assert_eq!(desktop.window(2).unwrap().rect, Rect::new(640, 290, 480, 300));
    }

    #[test]
    fn dragging_clamps_window_to_screen_and_below_top_bar() {
        let mut desktop = Desktop::new(1280, 720);
        assert!(desktop.pointer_down(700, 242));
        assert!(desktop.pointer_move(-1000, -1000));
        assert_eq!(desktop.window(2).unwrap().rect, Rect::new(0, TOP_BAR_HEIGHT, 480, 300));
        assert!(desktop.pointer_move(5000, 5000));
        assert_eq!(desktop.window(2).unwrap().rect, Rect::new(800, 420, 480, 300));
        assert!(desktop.pointer_up());
        let window = desktop.window(2).unwrap();
        assert_inside(&desktop, window);
    }

    #[test]
    fn closing_other_windows_keeps_order_and_clears_drag_when_needed() {
        let mut desktop = Desktop::new(1280, 720);
        // About is behind System. Close it; System stays active.
        assert!(desktop.close(1));
        assert_eq!(desktop.windows().len(), 1);
        assert_eq!(desktop.active_id(), Some(2));

        // Re-open a desktop, raise About and close the now-lower System.
        let mut desktop = Desktop::new(1280, 720);
        assert!(desktop.bring_to_front(1));
        assert_eq!(desktop.active_id(), Some(1));
        assert_eq!(desktop.windows()[0].id, 2);
        assert!(desktop.close(2));
        assert_eq!(desktop.windows().len(), 1);
        assert_eq!(desktop.active_id(), Some(1));

        // Closing the window being dragged clears the drag.
        let mut desktop = Desktop::new(1280, 720);
        assert!(desktop.pointer_down(700, 242));
        assert_eq!(desktop.drag_id(), Some(2));
        assert!(desktop.close(2));
        assert!(!desktop.is_dragging());
        assert_eq!(desktop.drag_id(), None);
        assert_eq!(desktop.active_id(), Some(1));
    }

    #[test]
    fn small_resolutions_keep_windows_on_screen() {
        for (width, height) in [(800, 600), (640, 480), (320, 240)] {
            let mut desktop = Desktop::new(width, height);
            for kind in APP_BUTTONS {
                desktop.open_or_focus(kind);
            }
            for window in desktop.windows() {
                assert_inside(&desktop, window);
                let close = window.close_rect();
                assert!(close.w > 0 && close.h > 0);
                assert!(close.x >= 0 && close.x + close.w <= width);
                assert!(close.y >= TOP_BAR_HEIGHT && close.y + close.h <= height);
            }
            // The close button is still reachable and closes its top window.
            let active = desktop.active_id().unwrap();
            let close = desktop.close_rect(active).unwrap();
            assert!(desktop.pointer_down(close.x + 2, close.y + 2));
            assert!(desktop.window(active).is_none());
        }
    }

    #[test]
    fn app_buttons_open_and_focus_terminal_files_and_edit() {
        let mut desktop = Desktop::new(1280, 720);
        assert_eq!(
            app_button_rect(WindowKind::Terminal),
            Rect::new(300, 12, 92, 36)
        );
        assert_eq!(
            app_button_rect(WindowKind::Files),
            Rect::new(400, 12, 92, 36)
        );
        assert_eq!(
            app_button_rect(WindowKind::Edit),
            Rect::new(500, 12, 92, 36)
        );
        assert_eq!(
            app_button_rect(WindowKind::About),
            Rect::new(600, 12, 92, 36)
        );
        assert_eq!(
            app_button_rect(WindowKind::System),
            Rect::new(700, 12, 92, 36)
        );
        assert_eq!(desktop.app_button_at(346, 30), Some(WindowKind::Terminal));
        assert_eq!(desktop.app_button_at(446, 30), Some(WindowKind::Files));
        assert_eq!(desktop.app_button_at(546, 30), Some(WindowKind::Edit));
        assert_eq!(desktop.app_button_at(646, 30), Some(WindowKind::About));
        assert_eq!(desktop.app_button_at(746, 30), Some(WindowKind::System));
        assert_eq!(desktop.app_button_at(299, 30), None);
        assert_eq!(desktop.app_button_at(392, 30), None);
        assert_eq!(desktop.app_button_at(346, 10), None);
        assert_eq!(desktop.app_button_at(10, 10), None);

        // Clicking the Terminal button opens a new Terminal window on top.
        assert!(desktop.pointer_down(346, 30));
        assert_eq!(desktop.windows().len(), 3);
        let terminal = desktop.window_for_kind(WindowKind::Terminal).unwrap();
        assert_eq!(terminal.id, 3);
        assert_eq!(terminal.title(), "Terminal");
        assert_eq!(terminal.rect, Rect::new(70, 100, 650, 430));
        assert_eq!(desktop.active_id(), Some(3));
        assert_eq!(desktop.focused_kind(), Some(WindowKind::Terminal));

        // Clicking the same button again focuses the existing window.
        assert_eq!(
            desktop.open_or_focus(WindowKind::Terminal),
            OpenOutcome::Focused(3)
        );
        assert_eq!(desktop.windows().len(), 3);
        assert!(!desktop.pointer_up());

        // Hit testing inside Terminal still finds title, body and close.
        assert_eq!(desktop.hit_test(650, 150), Some(WindowHit::Body(3)));
        assert_eq!(desktop.hit_test(650, 120), Some(WindowHit::TitleBar(3)));
        let close = desktop.close_rect(3).unwrap();
        assert!(desktop.hit_test(close.x + 2, close.y + 2) == Some(WindowHit::Close(3)));

        // Clicking the Files button opens Files in front of Terminal.
        assert_eq!(
            desktop.open_or_focus(WindowKind::Files),
            OpenOutcome::Opened(4)
        );
        let files = desktop.window_for_kind(WindowKind::Files).unwrap();
        assert_eq!(files.title(), "Files");
        assert_eq!(files.rect, Rect::new(740, 140, 470, 450));
        assert_eq!(desktop.active_id(), Some(4));
        assert_eq!(desktop.focused_kind(), Some(WindowKind::Files));

        // Clicking the Edit button opens the new empty editor in front.
        assert!(desktop.pointer_down(546, 30));
        let edit = desktop.window_for_kind(WindowKind::Edit).unwrap();
        assert_eq!(edit.id, 5);
        assert_eq!(edit.title(), "Edit");
        assert_eq!(edit.rect, Rect::new(100, 80, 640, 500));
        assert_eq!(desktop.active_id(), Some(5));
        assert_eq!(desktop.focused_kind(), Some(WindowKind::Edit));
        assert_eq!(desktop.windows().len(), 5);
        // Clicking the Edit button again focuses the existing window.
        assert_eq!(
            desktop.open_or_focus(WindowKind::Edit),
            OpenOutcome::Focused(5)
        );
        assert_eq!(desktop.windows().len(), 5);
        assert!(!desktop.pointer_up());

        // The About button focuses the existing About window (id 1).
        assert!(desktop.pointer_down(646, 30));
        assert_eq!(desktop.active_id(), Some(1));
        assert_eq!(desktop.focused_kind(), Some(WindowKind::About));
        assert_eq!(desktop.windows().len(), 5);

        // Closing the editor window lets its button open it again.
        let edit_close = desktop.close_rect(5).unwrap();
        assert!(desktop.bring_to_front(5));
        assert!(desktop.pointer_down(edit_close.x + 2, edit_close.y + 2));
        assert!(desktop.window_for_kind(WindowKind::Edit).is_none());
        assert_eq!(
            desktop.open_or_focus(WindowKind::Edit),
            OpenOutcome::Opened(6)
        );
    }

    #[test]
    fn closing_an_app_window_lets_the_button_reopen_it() {
        let mut desktop = Desktop::new(1280, 720);
        assert_eq!(
            desktop.open_or_focus(WindowKind::Terminal),
            OpenOutcome::Opened(3)
        );
        let close = desktop.close_rect(3).unwrap();
        assert!(desktop.pointer_down(close.x + 4, close.y + 4));
        assert!(desktop.window_for_kind(WindowKind::Terminal).is_none());
        assert_eq!(desktop.focused_kind(), Some(WindowKind::System));

        // Reopening gives a new id and the default rectangle.
        assert_eq!(
            desktop.open_or_focus(WindowKind::Terminal),
            OpenOutcome::Opened(4)
        );
        assert_eq!(desktop.window(4).unwrap().kind, WindowKind::Terminal);
        assert_eq!(desktop.window(4).unwrap().rect, Rect::new(70, 100, 650, 430));

        // The About button reopens About after it was closed.
        let about_close = desktop.close_rect(1).unwrap();
        assert!(desktop.bring_to_front(1));
        assert!(desktop.pointer_down(about_close.x + 2, about_close.y + 2));
        assert!(desktop.window_for_kind(WindowKind::About).is_none());
        assert_eq!(
            desktop.open_or_focus(WindowKind::About),
            OpenOutcome::Opened(5)
        );
    }

    #[test]
    fn app_windows_clamp_to_small_screens_and_drag_inside() {
        for (width, height) in [(800, 600), (640, 480), (320, 240)] {
            let mut desktop = Desktop::new(width, height);
            desktop.open_or_focus(WindowKind::Terminal);
            desktop.open_or_focus(WindowKind::Files);
            for kind in [WindowKind::Terminal, WindowKind::Files] {
                let window = desktop.window_for_kind(kind).unwrap();
                assert_inside(&desktop, window);
                assert!(window.rect.w > 0 && window.rect.h > 0);
            }
            // Bring Terminal back to the front before dragging its title bar;
            // on a small screen Files may cover it completely.
            desktop.open_or_focus(WindowKind::Terminal);
            let terminal = desktop.window_for_kind(WindowKind::Terminal).unwrap().rect;
            let terminal_id = desktop.window_for_kind(WindowKind::Terminal).unwrap().id;
            assert!(desktop.pointer_down(terminal.x + 8, terminal.y + 8));
            assert!(desktop.pointer_move(-5000, -5000));
            assert_eq!(
                desktop.window(terminal_id).unwrap().rect,
                Rect::new(0, TOP_BAR_HEIGHT, terminal.w, terminal.h)
            );
            assert!(desktop.pointer_move(5000, 5000));
            let moved = desktop.window(terminal_id).unwrap().rect;
            assert_inside(&desktop, desktop.window(terminal_id).unwrap());
            assert!(moved.x + moved.w <= width);
            assert!(moved.bottom() <= height);
            assert!(desktop.pointer_up());
        }
    }
}
