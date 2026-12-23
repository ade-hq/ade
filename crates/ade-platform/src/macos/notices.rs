//! Notices through the system's notification center, and the way back from a press to the window
//! (platform.md 17.1). The core and the window share the app bundle's identifier: the core adds
//! the notice, the system gives its press to the delegate the window set.

use std::sync::Mutex;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSBundle, NSDictionary, NSError, NSString, NSUUID};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::desktop::Opening;

/// How long the core waits for the center's answer, as on Linux.
const BOUND: Duration = Duration::from_secs(3);
/// The key of the notice's `userInfo` that holds the row's address.
const ADDRESS: &str = "address";

/// The core's notices and the window they open.
pub struct DesktopLink {
    /// A test instance leaves the address out: the user's own window could not know the row.
    instance: bool,
}

impl DesktopLink {
    pub(crate) fn new(instance: Option<&str>) -> Self {
        Self {
            instance: instance.is_some(),
        }
    }

    /// Shows a notice whose press opens `address` in the window. `label` is not shown: the press
    /// on the notice itself opens the row (platform.md 17.1).
    pub async fn notify(
        &self,
        title: &str,
        body: &str,
        link: Option<&str>,
        _label: &str,
        address: &str,
    ) -> bool {
        let address = (!self.instance).then_some(address);
        post(title, &text(body, link), address).await
    }

    /// Sets the delegate that takes each press for `open`, and asks once for the permission to
    /// show notices. Always `false`: Launch Services keeps one process of the app, so there is no
    /// other window to hand `started_on` to.
    pub async fn serve_window(
        &self,
        _started_on: Option<&Opening>,
        open: impl Fn(Opening) -> bool + Send + Sync + 'static,
    ) -> bool {
        let Some(center) = center() else {
            return false;
        };
        let delegate = Presses::new(Box::new(open));
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center holds its delegate weakly; this one serves for the life of the process.
        let _ = Retained::into_raw(delegate);
        // The answer matters only to the core's next notice.
        let _ = ask();
        false
    }
}

/// Show an owner notification that opens nothing in ADE's window. `link` is an address and the
/// words that name it.
pub async fn desktop_notification(title: &str, body: &str, link: Option<(&str, &str)>) -> bool {
    post(title, &text(body, link.map(|(link, _)| link)), None).await
}

/// The body with the link on a line of its own. The center shows plain text.
fn text(body: &str, link: Option<&str>) -> String {
    match link {
        Some(link) => format!("{body} {link}"),
        None => body.into(),
    }
}

/// The center of this app, or `None` outside an app bundle, where asking for it raises an
/// Objective-C exception that ends the process (platform.md 17.1).
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    NSBundle::mainBundle().bundleIdentifier()?;
    Some(UNUserNotificationCenter::currentNotificationCenter())
}

fn options() -> UNAuthorizationOptions {
    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge
}

/// Whether the center accepted the notice, after the person allowed notices for the app. The
/// Objective-C objects stay in the two steps, so the future can move between threads.
async fn post(title: &str, body: &str, address: Option<&str>) -> bool {
    let Some(permitted) = ask() else {
        return true;
    };
    if !matches!(timeout(BOUND, permitted).await, Ok(Ok(true))) {
        return false;
    }
    let Some(accepted) = add(title, body, address) else {
        return false;
    };
    matches!(timeout(BOUND, accepted).await, Ok(Ok(true)))
}

/// Asks for the permission; the system asks the person only the first time.
fn ask() -> Option<oneshot::Receiver<bool>> {
    let center = center()?;
    let (allowed, permitted) = answer();
    let allowed = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        allowed(granted.as_bool() && error.is_null());
    });
    center.requestAuthorizationWithOptions_completionHandler(options(), &allowed);
    Some(permitted)
}

fn add(title: &str, body: &str, address: Option<&str>) -> Option<oneshot::Receiver<bool>> {
    let center = center()?;
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    if let Some(address) = address {
        // SAFETY: the dictionary maps strings to strings, which `userInfo` takes.
        unsafe { content.setUserInfo(&user_info(address)) };
    }
    let identifier = NSUUID::new().UUIDString();
    let request =
        UNNotificationRequest::requestWithIdentifier_content_trigger(&identifier, &content, None);
    let (added, accepted) = answer();
    let added = RcBlock::new(move |error: *mut NSError| added(error.is_null()));
    center.addNotificationRequest_withCompletionHandler(&request, Some(&added));
    Some(accepted)
}

/// A callback that the center may call from any thread, at most once, and the answer it gives.
fn answer() -> (impl Fn(bool) + 'static, oneshot::Receiver<bool>) {
    let (sender, receiver) = oneshot::channel();
    let sender = Mutex::new(Some(sender));
    let give = move |answer: bool| {
        let sender = sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(sender) = sender {
            let _ = sender.send(answer);
        }
    };
    (give, receiver)
}

/// The notice's `userInfo` for the row at `address`.
fn user_info(address: &str) -> Retained<NSDictionary> {
    let info = NSDictionary::from_slices(
        &[&*NSString::from_str("row")],
        &[&*NSString::from_str(address)],
    );
    // SAFETY: an `NSDictionary` of strings is an `NSDictionary` of objects.
    unsafe { Retained::cast_unchecked(info) }
}

/// What a press on a notice with this `userInfo` opens.
fn opening_of(info: &NSDictionary) -> Option<Opening> {
    let key: Retained<AnyObject> = NSString::from_str(ADDRESS).into();
    let address = info
        .objectForKey(&key)
        .and_then(|object| object.downcast::<NSString>().ok())
        .map(|address| address.to_string())
        .unwrap_or_default();
    Some(Opening {
        address,
        token: None,
    })
}

type Open = Box<dyn Fn(Opening) -> bool + Send + Sync>;

define_class!(
    /// The center's delegate in the window: a press opens the notice's row.
    #[unsafe(super(NSObject))]
    #[name = "AdehqNoticePresses"]
    #[ivars = Open]
    struct Presses;

    unsafe impl NSObjectProtocol for Presses {}

    unsafe impl UNUserNotificationCenterDelegate for Presses {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn pressed(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &block2::DynBlock<dyn Fn()>,
        ) {
            // SAFETY: the system's constant, read after the framework is loaded.
            let default = unsafe { UNNotificationDefaultActionIdentifier };
            if &*response.actionIdentifier() == default {
                let info = response.notification().request().content().userInfo();
                if let Some(opening) = opening_of(&info) {
                    (self.ivars())(opening);
                }
            }
            done.call(());
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn in_front(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            // The notice comes also while its tab is open (waiting.md 4).
            done.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }
    }
);

impl Presses {
    fn new(open: Open) -> Retained<Self> {
        let this = Self::alloc().set_ivars(open);
        // SAFETY: `NSObject`'s `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = "?section=overview&waiting=01a254bc&wait=7";

    #[test]
    fn a_press_opens_the_address_the_notice_was_sent_with() {
        assert_eq!(
            opening_of(&user_info(ROW)),
            Some(Opening {
                address: ROW.into(),
                token: None,
            })
        );
    }

    #[test]
    fn a_notice_without_an_address_opens_no_row() {
        assert_eq!(opening_of(&NSDictionary::new()), None);
        let number = objc2_foundation::NSNumber::new_u32(7);
        let info = NSDictionary::from_slices(&[&*NSString::from_str(ADDRESS)], &[&*number]);
        // SAFETY: an `NSDictionary` of numbers by strings is an `NSDictionary` of objects.
        let info: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(info) };
        assert_eq!(opening_of(&info), None, "only a string is an address");
    }

    #[test]
    fn the_link_follows_the_body_on_a_line_of_its_own() {
        assert_eq!(
            text("Asks", Some("https://example.org/?a=1&b=2")),
            "Asks\nhttps://example.org/?a=1&b=2"
        );
        assert_eq!(text("Asks", None), "Asks");
    }

    #[tokio::test]
    async fn a_process_outside_an_app_bundle_shows_no_notice() {
        // A test binary has no bundle identifier; the center would end the process.
        assert!(NSBundle::mainBundle().bundleIdentifier().is_none());
        let link = DesktopLink::new(None);
        assert!(!link.notify("Shop · Lead", "Asks", None, "Open", ROW).await);
        assert!(!desktop_notification("adehq", "Done", None).await);
        assert!(!link.serve_window(None, |_| true).await);
    }
}
