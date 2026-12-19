//! In-app updates through Sparkle.
//!
//! Sparkle.framework is only bundled in release builds (scripts/bundle.sh
//! --release), which also put the feed address and the public half of the
//! update-signing key in Info.plist. Anywhere else there is no updater.
//!
//! Sparkle downloads an update, checks it against that key and the app's
//! Developer ID signature, replaces the app and relaunches.

use crate::handler::Handler;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::{NSBundle, NSString, ns_string};

pub struct Updater {
    controller: Retained<AnyObject>,
}

/// Start Sparkle if this build has it. `automatic` false turns off the
/// scheduled checks (the "check_for_updates" setting).
pub fn start(handler: &Handler, automatic: bool) -> Option<Updater> {
    let main = NSBundle::mainBundle();
    main.objectForInfoDictionaryKey(ns_string!("SUFeedURL"))?;
    let frameworks = main.privateFrameworksPath()?;
    let path = format!("{frameworks}/Sparkle.framework");
    let framework = NSBundle::bundleWithPath(&NSString::from_str(&path))?;
    if !unsafe { framework.load() } {
        eprintln!("dim: could not load {path}");
        return None;
    }
    let class = AnyClass::get(c"SPUStandardUpdaterController")?;
    let controller: Retained<AnyObject> = unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let none: *const AnyObject = std::ptr::null();
        // The delegate tells the status line when an update exists.
        msg_send![alloc, initWithStartingUpdater: true, updaterDelegate: handler, userDriverDelegate: none]
    };
    if !automatic {
        unsafe {
            let updater: *mut AnyObject = msg_send![&*controller, updater];
            if let Some(updater) = updater.as_ref() {
                let _: () = msg_send![updater, setAutomaticallyChecksForUpdates: false];
            }
        }
    }
    Some(Updater { controller })
}

impl Updater {
    /// Ask the feed whether an update exists without showing any window.
    /// The answer arrives through the delegate.
    pub fn probe(&self) {
        unsafe {
            let updater: *mut AnyObject = msg_send![&*self.controller, updater];
            if let Some(updater) = updater.as_ref() {
                let _: () = msg_send![updater, checkForUpdateInformation];
            }
        }
    }

    /// Turn the scheduled checks on or off (Sparkle remembers this).
    pub fn set_automatic(&self, automatic: bool) {
        unsafe {
            let updater: *mut AnyObject = msg_send![&*self.controller, updater];
            if let Some(updater) = updater.as_ref() {
                let _: () = msg_send![updater, setAutomaticallyChecksForUpdates: automatic];
            }
        }
    }

    /// Show Sparkle's "check for updates" flow.
    pub fn check(&self) {
        let none: *const AnyObject = std::ptr::null();
        let _: () = unsafe { msg_send![&*self.controller, checkForUpdates: none] };
    }
}
