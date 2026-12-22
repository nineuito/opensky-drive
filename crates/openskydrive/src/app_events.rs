//! What macOS asks of the running app: to be opened again, and to quit.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
use objc2_foundation::{NSObject, NSObjectProtocol};
use std::rc::Rc;

/// What the app does then.
pub struct Events {
    /// The person opened the app although it runs already.
    pub on_reopen: Box<dyn Fn()>,
    /// Ends the app.
    pub on_quit: Rc<dyn Fn()>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and this class adds no `Drop` logic
    // beyond dropping its Rust fields. It is created and used on the main thread only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveAppDelegate"]
    #[ivars = Events]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _has_windows: bool) -> bool {
            (self.ivars().on_reopen)();
            false
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            (self.ivars().on_quit)();
            NSApplicationTerminateReply::TerminateNow
        }
    }
);

/// Has the app answer to `events` for as long as the returned delegate is kept.
pub fn listen(
    mtm: MainThreadMarker,
    app: &NSApplication,
    events: Events,
) -> Retained<ProtocolObject<dyn NSApplicationDelegate>> {
    let this = AppDelegate::alloc(mtm).set_ivars(events);
    // SAFETY: the designated initialiser of the superclass, called once on a freshly allocated
    // object whose fields are set.
    let delegate: Retained<AppDelegate> = unsafe { msg_send![super(this), init] };
    let delegate = ProtocolObject::from_retained(delegate);
    app.setDelegate(Some(&delegate));
    delegate
}
