//! One Dim per profile. Two would write over each other's files.
//!
//! macOS normally sees to that itself; a second copy of the app, or one
//! started from a terminal, gets past it.

use crate::app::addresses;
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSDate, NSError, NSRunLoop, NSString, NSURL};
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{Read, Seek, Write},
    path::Path,
    time::Duration,
};

/// Take this profile, or if another Dim has it, bring that one to the front
/// and end. The lock goes when its process does, however that ends, so there
/// is never one left over.
pub fn claim(_mtm: MainThreadMarker, dir: &Path) {
    let Ok(mut file) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("dim.lock")) else { return };
    // The one before may still be quitting: an update starts the new one
    // right after.
    for _ in 0..30 {
        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0).and_then(|_| write!(file, "{}", std::process::id()));
                // Held for as long as Dim runs.
                std::mem::forget(file);
                return;
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            // Not every disk has locks; Dim starts without one.
            Err(TryLockError::Error(_)) => return,
        }
    }
    // If the holder is not an app the user could go to, start all the same.
    let Some(other) = holder(&mut file).and_then(NSRunningApplication::runningApplicationWithProcessIdentifier) else { return };
    eprintln!("dim: already open with this profile (process {})", other.processIdentifier());
    if std::env::var_os("DIM_TEST").is_some() {
        std::process::exit(1);
    }
    other.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    hand_over(&other);
    std::process::exit(0);
}

/// The process that wrote its number in the lock file.
fn holder(file: &mut File) -> Option<i32> {
    let mut text = String::new();
    file.rewind().ok()?;
    file.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

/// Open the addresses this process was started with in the other one.
fn hand_over(other: &NSRunningApplication) {
    let urls: Vec<_> = addresses().iter().filter_map(|a| NSURL::URLWithString(&NSString::from_str(&crate::omnibox::classify(a).to_url()))).collect();
    let app = other.bundleURL().filter(|u| u.pathExtension().is_some_and(|e| e.to_string() == "app"));
    let (Some(app), false) = (app, urls.is_empty()) else { return };
    let (done, answered) = std::sync::mpsc::channel();
    let block = RcBlock::new(move |_app: *mut NSRunningApplication, _err: *mut NSError| {
        let _ = done.send(());
    });
    NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(&NSArray::from_retained_slice(&urls), &app, &NSWorkspaceOpenConfiguration::configuration(), Some(&block));
    for _ in 0..50 {
        if answered.try_recv().is_ok() {
            return;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.1));
    }
}
