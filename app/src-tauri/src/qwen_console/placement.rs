use std::path::Path;

use tauri::WebviewWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Placement {
    VirtualDesktop,
    Hidden,
    Foreground,
}

/// The console scheduler does not know how the window manager places a window.
trait PlatformWindow {
    async fn virtual_desktop(&self, park: bool) -> bool;
    fn hide(&self) -> bool;
    fn show(&self) -> bool;
}

pub(super) struct ConsoleWindow<'a> {
    pub(super) window: &'a WebviewWindow,
    pub(super) directory: &'a Path,
}

impl PlatformWindow for ConsoleWindow<'_> {
    async fn virtual_desktop(&self, park: bool) -> bool {
        let Ok(title) = self.window.title() else {
            return false;
        };
        ade_platform::place_qwen_window(self.directory, &title, park).await
    }

    fn hide(&self) -> bool {
        self.window.hide().is_ok()
    }

    fn show(&self) -> bool {
        if self.window.show().is_err() {
            return false;
        }
        // An activation request can be declined on Wayland.
        let _ = self.window.unminimize();
        let _ = self.window.set_focus();
        true
    }
}

impl ConsoleWindow<'_> {
    pub(super) async fn park(&self) -> Placement {
        park(self).await
    }

    pub(super) async fn reveal(&self, placement: Option<Placement>) -> bool {
        reveal(self, placement).await
    }
}

async fn park(window: &impl PlatformWindow) -> Placement {
    if window.virtual_desktop(true).await {
        Placement::VirtualDesktop
    } else if window.hide() {
        Placement::Hidden
    } else {
        Placement::Foreground
    }
}

async fn reveal(window: &impl PlatformWindow, placement: Option<Placement>) -> bool {
    if placement == Some(Placement::VirtualDesktop) && !window.virtual_desktop(false).await {
        return false;
    }
    window.show()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct Window {
        compositor_allows_move: bool,
        calls: RefCell<Vec<&'static str>>,
    }

    impl PlatformWindow for Window {
        async fn virtual_desktop(&self, park: bool) -> bool {
            self.calls
                .borrow_mut()
                .push(if park { "park" } else { "bring back" });
            self.compositor_allows_move
        }

        fn hide(&self) -> bool {
            self.calls.borrow_mut().push("hide");
            true
        }

        fn show(&self) -> bool {
            self.calls.borrow_mut().push("show");
            true
        }
    }

    #[tokio::test]
    async fn moves_back_to_the_current_desktop_before_showing() {
        let window = Window {
            compositor_allows_move: true,
            ..Window::default()
        };
        let placement = park(&window).await;
        assert_eq!(placement, Placement::VirtualDesktop);
        assert!(reveal(&window, Some(placement)).await);
        assert_eq!(window.calls.into_inner(), ["park", "bring back", "show"]);
    }

    #[tokio::test]
    async fn hides_when_the_compositor_cannot_move_the_window_and_can_show_it_again() {
        let window = Window::default();
        let placement = park(&window).await;
        assert_eq!(placement, Placement::Hidden);
        assert!(reveal(&window, Some(placement)).await);
        assert_eq!(window.calls.into_inner(), ["park", "hide", "show"]);
    }
}
