//! The element, made of winit's content view through the public
//! NSAccessibility methods. A text area gets its spaces typed where the value,
//! the selected text and the selected range can all be set (tried on macOS
//! 27.3), which AppKit answers by whether the view's own class has the
//! setters: they are added to winit's class at run time.
//!
//! AppKit may call the added methods at any time on the main thread, also
//! while the app's or the toolkit's state is borrowed: they touch neither,
//! always answer "empty" and drop what they are given.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::sync::{Once, OnceLock};

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObjectProtocol, Sel};
use objc2::{AnyThread, MainThreadMarker, ffi, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityCreatedNotification,
    NSAccessibilityFocusedUIElementChangedNotification, NSAccessibilityNotificationName,
    NSAccessibilityPostNotification, NSAccessibilityTextAreaRole, NSApplication, NSView,
    NSWorkspace,
};
use objc2_foundation::{NSRange, NSString, NSUserDefaults, ns_string};

use super::{Step, View, step};

thread_local! {
    /// The view the element was made of.
    static ELEMENT: RefCell<Option<Weak<NSView>>> = const { RefCell::new(None) };
}

fn element() -> Option<Retained<NSView>> {
    ELEMENT.with_borrow(|e| e.as_ref().and_then(Weak::load))
}

/// The class of the content view of winit's windows, and of no other view.
fn view_class() -> Option<&'static AnyClass> {
    AnyClass::get(c"WinitView")
}

/// The content view of the app's window; panels and the tray have others.
fn content_view(mtm: MainThreadMarker) -> Option<Retained<NSView>> {
    let class = view_class()?;
    let app = NSApplication::sharedApplication(mtm);
    app.keyWindow()
        .into_iter()
        .chain(app.windows())
        .filter_map(|w| w.contentView())
        .find(|v| v.isKindOfClass(class))
}

/// The setting as it is now; off when it is absent or cannot be read.
fn setting_on() -> bool {
    let domain = ns_string!("com.apple.universalaccess");
    NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(domain)).is_some_and(|d| {
        // Another program changes it while the app runs.
        d.synchronize();
        d.boolForKey(ns_string!("keyboardAccessEnabled"))
    })
}

/// The window got the focus. Whether its element is there.
pub fn focused() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let view = content_view(mtm);
    let state = match &view {
        None => View::Missing,
        Some(v) if element().is_some_and(|e| Retained::as_ptr(&e) == Retained::as_ptr(v)) => {
            View::Element
        }
        Some(_) => View::Plain,
    };
    let voice_over = || NSWorkspace::sharedWorkspace().isVoiceOverEnabled();
    match (step(state, setting_on, voice_over), view) {
        (Step::Make, Some(view)) => make(&view),
        (Step::Tell, Some(view)) => {
            tell_focus(&view);
            true
        }
        (Step::NoView, _) => {
            static LOGGED: Once = Once::new();
            LOGGED.call_once(|| {
                tracing::warn!("Full Keyboard Access: the window's view was not found");
            });
            false
        }
        _ => false,
    }
}

/// A mouse button was pressed in the window: the focused element is the same
/// as before, so AppKit does not tell the setting.
pub fn pressed() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    if let Some(view) = element() {
        tell_focus(&view);
    }
}

fn make(view: &Retained<NSView>) -> bool {
    static ADDED: OnceLock<bool> = OnceLock::new();
    if !*ADDED.get_or_init(add_methods) {
        return false;
    }
    view.setAccessibilityElement(true);
    // SAFETY: a constant of AppKit, never written.
    view.setAccessibilityRole(Some(unsafe { NSAccessibilityTextAreaRole }));
    view.setAccessibilityNumberOfCharacters(0);
    ELEMENT.set(Some(Weak::from_retained(view)));
    // SAFETY: as above.
    post(view, unsafe { NSAccessibilityCreatedNotification });
    tell_focus(view);
    tracing::info!("Full Keyboard Access is on: the window is shown as a text area");
    true
}

fn tell_focus(view: &NSView) {
    // SAFETY: a constant of AppKit, never written.
    post(view, unsafe {
        NSAccessibilityFocusedUIElementChangedNotification
    });
}

fn post(view: &NSView, name: &NSAccessibilityNotificationName) {
    // SAFETY: the element is a view, which implements NSAccessibility; every
    // caller is on the main thread.
    unsafe { NSAccessibilityPostNotification(view, name) }
}

extern "C-unwind" fn empty_text(_: *const AnyObject, _: Sel) -> *const NSString {
    // Lives for the rest of the process: nothing to autorelease.
    ns_string!("")
}

extern "C-unwind" fn empty_range(_: *const AnyObject, _: Sel) -> NSRange {
    NSRange::new(0, 0)
}

extern "C-unwind" fn ignore_object(_: *const AnyObject, _: Sel, _: *const AnyObject) {}

extern "C-unwind" fn ignore_range(_: *const AnyObject, _: Sel, _: NSRange) {}

/// Adds the value and the selection to winit's view class: all of them, or
/// none when the class has one of its own.
fn add_methods() -> bool {
    let text = (empty_text as *const (), c"@@:");
    let ignore = (ignore_object as *const (), c"v@:@");
    let methods = [
        (sel!(accessibilityValue), text),
        (sel!(setAccessibilityValue:), ignore),
        (sel!(accessibilitySelectedText), text),
        (sel!(setAccessibilitySelectedText:), ignore),
        (
            sel!(accessibilitySelectedTextRange),
            (empty_range as *const (), c"{_NSRange=QQ}@:"),
        ),
        (
            sel!(setAccessibilitySelectedTextRange:),
            (ignore_range as *const (), c"v@:{_NSRange=QQ}"),
        ),
    ];
    let added = view_class().is_some_and(|class| {
        let own = class.instance_methods();
        let free = methods
            .iter()
            .all(|(name, _)| own.iter().all(|m| m.name() != *name));
        free && methods.iter().all(|&(name, (function, types))| {
            // SAFETY: `function` is one of the four functions above, and its
            // signature is the one of `types` and of the method in AppKit's
            // NSAccessibility protocol (`NSRange` is `repr(C)`, two
            // `NSUInteger`s). The class is registered and stays, and the
            // runtime takes its own lock and copies `types`.
            unsafe {
                let function = std::mem::transmute::<*const (), Imp>(function);
                let class = std::ptr::from_ref(class).cast_mut();
                ffi::class_addMethod(class, name, function, types.as_ptr()).as_bool()
            }
        })
    });
    if !added {
        tracing::warn!("Full Keyboard Access: the window's view cannot be shown as a text area");
    }
    added
}
