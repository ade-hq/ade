//! macOS's notices that a window goes into full screen or comes out of it (contract 8).

use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};

/// AppKit's names of the two notices, and whether the window goes into full screen.
const NOTICES: [(&str, bool); 2] = [
    ("NSWindowWillEnterFullScreenNotification", true),
    ("NSWindowWillExitFullScreenNotification", false),
];

/// Calls `tell` with a window of the app, as an address of its `NSWindow`, and whether it goes
/// into full screen, each time before macOS begins to change it. On the main thread, for as long
/// as the process lives.
pub fn on_full_screen(tell: impl Fn(*mut c_void, bool) + Clone + 'static) {
    let center = NSNotificationCenter::defaultCenter();
    for (name, enters) in NOTICES {
        let tell = tell.clone();
        let told = RcBlock::new(move |notice: NonNull<NSNotification>| {
            // SAFETY: the center passes a notice that lives for the call.
            if let Some(window) = unsafe { notice.as_ref() }.object() {
                tell(Retained::as_ptr(&window).cast_mut().cast(), enters);
            }
        });
        // SAFETY: AppKit posts both notices on the main thread, and without a queue the block runs
        // there at once, so it need not be sendable. The center keeps it and the observer it
        // returns, which only removes it.
        let _ = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&NSString::from_str(name)),
                None,
                None,
                &told,
            )
        };
    }
}
