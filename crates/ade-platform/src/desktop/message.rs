//! The message of a start that failed, and GDK's own way of ending a process (ADE-480).

use gtk::glib::{self, LogLevel};
use gtk::prelude::*;

/// The package's desktop file without `.desktop`: the `productName` that `scripts/bundle-linux.sh`
/// gives the bundler.
const DESKTOP_ENTRY: &str = "ADE";

/// Gives this process's windows the name of the desktop file. On Wayland KWin takes a window's icon
/// from `<name>.desktop` and looks nowhere else, and GTK's own name is the executable's. Call it
/// once, before GTK starts.
pub fn name_windows() {
    glib::set_prgname(Some(DESKTOP_ENTRY));
}

/// Shows one message with one button and waits for it. Runs on the main thread of a process that
/// does nothing else with GTK. `false`: there is no display.
pub fn system_message(title: &str, text: &str, detail: &str, button: &str) -> bool {
    if gtk::init().is_err() {
        return false;
    }
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::empty(),
        gtk::MessageType::Error,
        gtk::ButtonsType::None,
        text,
    );
    dialog.set_title(title);
    dialog.set_secondary_text(Some(detail));
    dialog.add_button(button, gtk::ResponseType::Close);
    dialog.run();
    true
}

/// Calls `ended` with the last words of a toolkit that is about to end this process without a
/// panic. A broken connection to the compositor or the X server makes GDK 3 call `_exit(1)` right
/// after a message, which is how WebKitGTK's rendering fails on some graphics drivers; a GLib
/// error aborts. Call it once, before GTK starts.
pub fn on_toolkit_end(ended: impl Fn(&str) + Send + Sync + 'static) {
    glib::log_set_writer_func(move |level, fields| {
        let field = |name| {
            fields
                .iter()
                .find(|field| field.key() == name)
                .and_then(|field| field.value_str())
        };
        if let Some(message) = field("MESSAGE")
            && ends_process(level, field("GLIB_DOMAIN"), message)
        {
            ended(message);
        }
        glib::log_writer_default(level, fields)
    });
}

/// The messages before every `_exit` in GDK 3.24's `gdkeventsource.c`, `gdkdisplay-wayland.c` and
/// `gdkmain-x11.c`.
const LAST_WORDS: [&str; 5] = [
    "Lost connection to Wayland compositor",
    "Error flushing display",
    "Error reading events from display",
    "dispatching to Wayland display",
    "Fatal IO error",
];

fn ends_process(level: LogLevel, domain: Option<&str>, message: &str) -> bool {
    level == LogLevel::Error
        || (domain == Some("Gdk") && LAST_WORDS.iter().any(|words| message.contains(words)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_message_that_ends_the_process_counts() {
        let protocol = "Error 71 (Protocol error) dispatching to Wayland display.";
        assert!(ends_process(LogLevel::Message, Some("Gdk"), protocol));
        assert!(ends_process(
            LogLevel::Message,
            Some("Gdk"),
            "ade-desktop: Fatal IO error 11 (Resource temporarily unavailable) on X server :0."
        ));
        assert!(ends_process(LogLevel::Error, None, "anything"));
        assert!(!ends_process(LogLevel::Message, Some("Gtk"), protocol));
        assert!(!ends_process(
            LogLevel::Warning,
            Some("Gdk"),
            "Theme parsing error"
        ));
    }
}
