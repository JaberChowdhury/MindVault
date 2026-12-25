//! Binary entry: iOS runs the app; Android enters via `android_main` in the
//! cdylib; the host build exists so `cargo check`/tests run anywhere.

#[cfg(target_os = "ios")]
fn main() {
    mindvault_mobile::ios_main();
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!(
        "MindVault mobile runs on Android (cargo-ndk + Gradle) and iOS \
         (XcodeGen + Xcode). See mobile/README.md."
    );
}
