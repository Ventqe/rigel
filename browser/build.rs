//! Build guard for Rigel Browser backends.
//!
//! The default backend is WebKitGTK 4.1 (crate `webkit2gtk` 2.x + `gtk` 0.18).
//! The Servo backend is kept behind the `servo-backend` feature flag but is
//! NOT buildable yet. Its blocker is written down in docs/ROUND-BROWSER.md:
//! the `servo` crate 0.9.0 has no prebuilt library, there is no embeddable
//! Servo package in Arch, and a cold release build takes hours and several GB.
//! This guard fails loudly instead of silently building the wrong engine.

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_SERVO_BACKEND");
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_WEBKIT_BACKEND");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/home.html");
    println!("cargo:rerun-if-changed=src/offline.html");

    if std::env::var_os("CARGO_FEATURE_SERVO_BACKEND").is_some() {
        panic!(
            "Rigel Browser: the `servo-backend` feature is blocked and not buildable yet. \
             Servo 0.9.0 has no prebuilt embeddable library, Arch only packages the servoshell \
             demo (`servo`), and a cold Servo build takes hours on 4 cores. \
             See docs/ROUND-BROWSER.md. Build with the default WebKitGTK backend instead."
        );
    }
    if std::env::var_os("CARGO_FEATURE_WEBKIT_BACKEND").is_none() {
        panic!(
            "Rigel Browser: no engine selected. The default `webkit-backend` feature is the \
             working backend (WebKitGTK 4.1). See docs/ROUND-BROWSER.md."
        );
    }
}
