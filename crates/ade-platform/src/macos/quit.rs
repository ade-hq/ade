//! Quitting a macOS app (contract 8). Cmd+Q, «Quit» in the Dock's menu and the quit Apple event all
//! reach `terminate:`, which asks the app delegate's `applicationShouldTerminate:`. The delegate
//! of tao 0.38 has no such method, so the app would end at once; this adds one that asks first.

use std::ffi::CStr;
use std::ptr;
use std::sync::OnceLock;

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{ffi, msg_send, sel};

use crate::PlatformError;

/// `NSApplicationTerminateReply`.
const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;
/// `kAEQuitReason`: the attribute of a quit event that the end of the login session sends.
const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");
/// The method's types: it returns an unsigned long (`NSApplicationTerminateReply`) and takes self,
/// the selector and the application.
const SIGNATURE: &CStr = c"Q@:@";

const WHAT: &str = "asking before the app quits";

type MayQuit = Box<dyn Fn() -> bool + Send + Sync>;
static MAY_QUIT: OnceLock<MayQuit> = OnceLock::new();

/// Asks `may_quit` on the main thread whenever the app is told to quit: true ends it at once, false
/// keeps it and shows it, and the app ends itself later. The end of the login session asks nobody:
/// it ends the core and the agents too. Once per process, on the main thread after the app started.
/// Errors: `Conflict` for a second call, `Unsupported` without an app delegate that can be asked.
pub fn on_quit_request(
    may_quit: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<(), PlatformError> {
    let Some(application) = AnyClass::get(c"NSApplication") else {
        return Err(PlatformError::unsupported(WHAT));
    };
    // SAFETY: both methods take no argument and return an object or nil. The application and its
    // delegate live as long as the process, and this runs on the main thread, which owns them.
    let delegate = unsafe {
        let shared: *mut AnyObject = msg_send![application, sharedApplication];
        shared.as_ref().and_then(|shared| {
            let delegate: *mut AnyObject = msg_send![shared, delegate];
            delegate.as_ref()
        })
    };
    let Some(delegate) = delegate else {
        return Err(PlatformError::unsupported(WHAT));
    };
    MAY_QUIT
        .set(Box::new(may_quit))
        .map_err(|_| PlatformError::Conflict {
            what: WHAT,
            reason: "it is already set up".into(),
        })?;
    if add_should_terminate(delegate.class()) {
        Ok(())
    } else {
        Err(PlatformError::unsupported(WHAT))
    }
}

/// Whether the class now answers `applicationShouldTerminate:` with the function below; false when
/// it has its own.
fn add_should_terminate(class: &AnyClass) -> bool {
    let method: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize =
        should_terminate;
    // SAFETY: an `Imp` is any method's function, and the runtime calls it with the arguments that
    // SIGNATURE names, which are those of `should_terminate`. The runtime allows adding a method
    // to a registered class, and its own lock guards the class.
    unsafe {
        let method = std::mem::transmute::<
            unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(method);
        ffi::class_addMethod(
            ptr::from_ref(class).cast_mut(),
            sel!(applicationShouldTerminate:),
            method,
            SIGNATURE.as_ptr(),
        )
        .as_bool()
    }
}

/// `applicationShouldTerminate:`; AppKit calls it on the main thread.
unsafe extern "C-unwind" fn should_terminate(
    _delegate: *mut AnyObject,
    _command: Sel,
    application: *mut AnyObject,
) -> usize {
    if session_ends() || MAY_QUIT.get().is_none_or(|may_quit| may_quit()) {
        return TERMINATE_NOW;
    }
    // SAFETY: AppKit passes its live application, or nil from a sender of its own.
    if let Some(application) = unsafe { application.as_ref() } {
        let sender: *mut AnyObject = ptr::null_mut();
        // Also makes the app active, so that a question in its window is seen.
        // SAFETY: `unhide:` takes any sender or nil and returns nothing.
        let _: () = unsafe { msg_send![application, unhide: sender] };
    }
    TERMINATE_CANCEL.max(TERMINATE_NOW)
}

/// Whether the quit comes from a logout, a restart or a shutdown.
fn session_ends() -> bool {
    let Some(manager) = AnyClass::get(c"NSAppleEventManager") else {
        return false;
    };
    // SAFETY: the methods have these signatures and return an object or nil; the event and its
    // attribute are read before this returns to the run loop, which releases them.
    unsafe {
        let shared: *mut AnyObject = msg_send![manager, sharedAppleEventManager];
        let Some(shared) = shared.as_ref() else {
            return false;
        };
        let event: *mut AnyObject = msg_send![shared, currentAppleEvent];
        let Some(event) = event.as_ref() else {
            return false;
        };
        let reason: *mut AnyObject = msg_send![event, attributeDescriptorForKeyword: QUIT_REASON];
        !reason.is_null()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::class;
    use objc2::runtime::ClassBuilder;

    use super::*;

    #[test]
    fn a_quit_waits_for_the_app_to_allow_it() {
        let class = ClassBuilder::new(c"AdeQuitProbe", class!(NSObject))
            .expect("a new class name")
            .register();
        // SAFETY: NSObject's `new` takes no argument and returns an owned object, kept by the test.
        let delegate: *mut AnyObject = unsafe { msg_send![class, new] };
        // SAFETY: the object above was just made and is never released.
        let delegate = unsafe { delegate.as_ref() }.expect("a delegate");
        assert!(add_should_terminate(class));
        let ask = || -> usize {
            let application: *mut AnyObject = ptr::null_mut();
            // SAFETY: the method was added above with this signature and accepts a nil application.
            unsafe { msg_send![delegate, applicationShouldTerminate: application] }
        };
        assert_eq!(ask(), TERMINATE_NOW, "nobody asked to be asked");

        let allowed = Arc::new(AtomicBool::new(false));
        let answer = allowed.clone();
        assert!(
            MAY_QUIT
                .set(Box::new(move || answer.load(Ordering::Acquire)))
                .is_ok()
        );
        assert_eq!(ask(), TERMINATE_CANCEL);
        allowed.store(true, Ordering::Release);
        assert_eq!(ask(), TERMINATE_NOW);
        assert!(!add_should_terminate(class), "one method for each class");
    }
}
