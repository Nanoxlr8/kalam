//! Whole dictations with the real Kalam.exe: the hotkey is pressed with SendInput, the microphone plays a file, a server on
//! this PC imitates the speech service, and the text is looked for in the window it was meant for.
//!
//! `KALAM_GUI_TESTS=1 cargo test --release -p kalam-app --features rig --test win_e2e -- --test-threads=1 --nocapture`
#![cfg(windows)]
mod support;

#[path = "win_e2e/app.rs"]
mod app;
#[path = "win_e2e/dictation.rs"]
mod dictation;
#[path = "win_e2e/numbers.rs"]
mod numbers;
#[path = "win_pill/shots.rs"]
#[allow(dead_code)] // the contact sheets are only for the pill's own tests
mod shots;
#[path = "win_e2e/trouble.rs"]
mod trouble;

#[test]
fn helper_process() {
    support::helper_main();
}
