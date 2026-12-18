//! Builds Dim + its helper and assembles a runnable app bundle.
//!
//!   cargo run --bin bundle                    # debug  -> target/bundle/Dim.app
//!   cargo run --bin bundle -- --release       # optimized
//!   cargo run --bin bundle -- --release --dmg # + target/bundle/Dim.dmg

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
    // Ad-hoc signature: a stable identity for Gatekeeper/keychain on this
    // machine (distribution would use a Developer ID + notarization).
    let signed = !sign || Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(&pretty)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !signed {
        eprintln!("warning: codesign failed; the app is unsigned");
    }
    if dmg {
        let image = out.join("Dim.dmg");
        let _ = std::fs::remove_file(&image);
        let ok = Command::new("hdiutil")
            .args(["create", "-quiet", "-volname", "Dim", "-fs", "HFS+", "-format", "UDZO", "-srcfolder"])
            .arg(&pretty)
            .arg(&image)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "hdiutil failed");
        println!("Built {}", image.display());
    }
    println!("Built {}", pretty.display());
    println!("Run:  open {}", pretty.display());
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("bundle: only macOS is wired up so far");
}
