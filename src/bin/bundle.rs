//! Builds Dim + its helper and assembles a runnable app bundle.
//!
//!   cargo run --bin bundle                    # debug  -> target/bundle/Dim.app
//!   cargo run --bin bundle -- --release       # optimized
//!   cargo run --bin bundle -- --release --dmg # + target/bundle/Dim.dmg
//!   cargo run --bin bundle -- --release --dmg --notarize
//!
//! Release bundles are signed component by component with the hardened
//! runtime: with your "Developer ID Application" certificate if one is in
//! the keychain (pick one with --identity "<name>"), otherwise ad-hoc.
//! --notarize submits the DMG to Apple and staples the ticket; it needs
//! credentials stored once with
//!   xcrun notarytool store-credentials dim-notary
//! (--notary-profile <name> to use a different profile).

#[cfg(target_os = "macos")]
fn main() {
    use cef::build_util::mac::{BundleInfo, bundle};
    use std::{path::PathBuf, process::Command};

    let release = std::env::args().any(|a| a == "--release");
    let dmg = std::env::args().any(|a| a == "--dmg");
    let sign = !std::env::args().any(|a| a == "--no-sign");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let profile = if release { "release" } else { "debug" };

    let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cargo.current_dir(&root).args(["build", "--bin", "dim", "--bin", "dim_helper"]);
    if release {
        cargo.arg("--release");
    }
    assert!(cargo.status().expect("cargo").success(), "build failed");

    let info = BundleInfo::new(
        "Dim",
        "dev.dim.browser",
        "Dim",
        "English",
        semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap(),
    );
    let out = root.join("target/bundle");
    // Always assemble from scratch: overwriting a signed binary in place makes
    // macOS SIGKILL the next launch (code-signature cache mismatch).
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let app = bundle(
        &out,
        &root.join("target").join(profile),
        "dim",
        "dim_helper",
        Some(root.join("resources")),
        info,
    )
        .expect("bundle");
    // Finder shows the bundle directory name; give it a proper one. Go via a
    // temp name: on case-insensitive APFS "dim.app" and "Dim.app" are the
    // same directory.
    let pretty = out.join("Dim.app");
    if app.file_name() != pretty.file_name() {
        let tmp = out.join("Dim.app.tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::rename(&app, &tmp).expect("rename bundle");
        let _ = std::fs::remove_dir_all(&pretty);
        std::fs::rename(&tmp, &pretty).expect("rename bundle");
    }
    let arg_value = |flag: &str| {
        let args: Vec<String> = std::env::args().collect();
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).cloned())
    };
    let notarize = std::env::args().any(|a| a == "--notarize");
    let developer_id = arg_value("--identity").or_else(find_developer_id);
    if !sign {
        // --no-sign: leave the bundle exactly as built.
    } else if release {
        let identity = developer_id.clone().unwrap_or_else(|| "-".to_string());
        println!("Signing (hardened runtime) with: {}", if identity == "-" { "ad-hoc identity" } else { &identity });
        sign_hardened(&pretty, &identity, &root.join("resources/mac/entitlements.plist"));
    } else {
        // Debug: a quick ad-hoc signature is enough.
        let ok = run(Command::new("codesign").args(["--force", "--deep", "--sign", "-"]).arg(&pretty));
        if !ok {
            eprintln!("warning: codesign failed; the app is unsigned");
        }
    }
    if dmg || notarize {
        let image = out.join("Dim.dmg");
        let _ = std::fs::remove_file(&image);
        let ok = run(Command::new("hdiutil")
            .args(["create", "-quiet", "-volname", "Dim", "-fs", "HFS+", "-format", "UDZO", "-srcfolder"])
            .arg(&pretty)
            .arg(&image));
        assert!(ok, "hdiutil failed");
        if let (true, Some(id)) = (sign && release, &developer_id) {
            assert!(run(Command::new("codesign").args(["--force", "--timestamp", "--sign", id]).arg(&image)), "signing the dmg failed");
        }
        if notarize {
            assert!(developer_id.is_some(), "--notarize needs a Developer ID Application certificate in the keychain");
            let profile = arg_value("--notary-profile").unwrap_or_else(|| "dim-notary".to_string());
            println!("Notarizing (this takes a few minutes)…");
            let ok = run(Command::new("xcrun")
                .args(["notarytool", "submit", "--keychain-profile", &profile, "--wait"])
                .arg(&image));
            assert!(ok, "notarization failed (see `xcrun notarytool log`)");
            assert!(run(Command::new("xcrun").args(["stapler", "staple"]).arg(&image)), "stapling failed");
            println!("Notarized and stapled.");
        }
        println!("Built {}", image.display());
    }
    println!("Built {}", pretty.display());
    println!("Run:  open {}", pretty.display());
}

#[cfg(target_os = "macos")]
fn run(cmd: &mut std::process::Command) -> bool {
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

/// The first "Developer ID Application" identity in the keychain, if any.
#[cfg(target_os = "macos")]
fn find_developer_id() -> Option<String> {
    let out = std::process::Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains("Developer ID Application"))
        .find_map(|l| l.split('"').nth(1).map(str::to_string))
}

/// Sign inside-out with the hardened runtime: Chromium's dylibs, the
/// framework, each helper app, then the app itself. (`--deep` is not
/// reliable for nested bundles and is rejected by notarization.)
#[cfg(target_os = "macos")]
fn sign_hardened(app: &std::path::Path, identity: &str, entitlements: &std::path::Path) {
    use std::process::Command;
    let sign = |target: &std::path::Path, with_entitlements: bool| {
        let mut c = Command::new("codesign");
        c.args(["--force", "--options", "runtime", "--sign", identity]);
        if identity != "-" {
            // A secure timestamp is required for notarization.
            c.arg("--timestamp");
        }
        if with_entitlements {
            c.arg("--entitlements").arg(entitlements);
        }
        c.arg(target);
        assert!(run(&mut c), "codesign failed for {}", target.display());
    };
    let frameworks = app.join("Contents/Frameworks");
    let cef = frameworks.join("Chromium Embedded Framework.framework");
    if let Ok(libs) = std::fs::read_dir(cef.join("Libraries")) {
        for lib in libs.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "dylib")) {
            sign(&lib, false);
        }
    }
    sign(&cef, false);
    if let Ok(entries) = std::fs::read_dir(&frameworks) {
        for helper in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "app")) {
            sign(&helper, true);
        }
    }
    sign(app, true);
    assert!(
        run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(app)),
        "signature verification failed"
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("bundle: only macOS is wired up so far");
}
