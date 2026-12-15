//! The macOS notification center, which shows banners under Boo's name.
//!
//! `UNUserNotificationCenter` needs a bundle: a bare `cargo run` binary has
//! no bundle identifier, and the center throws when called from one. [`send`]
//! returns `false` there.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Once, OnceLock};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

define_class!(
    /// Shows banners while Boo is the active app. Without a delegate, macOS
    /// drops a notification whose app is frontmost, and the notifier still
    /// reports on tabs the user is not looking at.
    #[unsafe(super(NSObject))]
    #[name = "BooNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }
    }
);

impl Delegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Posts a notification as Boo, with the default sound when `sound`.
/// Returns `false` when the process runs outside an app bundle, where the
/// notification center is not available.
pub fn send(title: &str, body: &str, sound: bool) -> bool {
    // The bundle does not change while Boo runs.
    static BUNDLED: OnceLock<bool> = OnceLock::new();
    if !*BUNDLED.get_or_init(|| NSBundle::mainBundle().bundleIdentifier().is_some()) {
        return false;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        let delegate = Delegate::new();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center holds its delegate weakly: keep it for the whole run.
        std::mem::forget(delegate);
        // The first call shows the system's permission prompt; later calls
        // return the user's answer from System Settings › Notifications.
        let done = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &done,
        );
    });

    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    if sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    // A request that reuses an identifier replaces the earlier banner.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = format!("boo-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let request =
        UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, None);
    center.addNotificationRequest_withCompletionHandler(&request, None);
    true
}
