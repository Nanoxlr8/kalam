//! The pill and the tray on a real Windows desktop.
//!
//! * `gallery_*` draw every state in every look into contact sheets. With `KALAM_SHOTS=<folder>` they are written there; on
//!   CI they are printed as `@@IMG` lines.
//! * `desk_*` use the real mouse and Notepad. They run one after the other: `--test-threads=1`.
#![cfg(windows)]

#[path = "win_pill/desk.rs"]
mod desk;
#[path = "win_pill/gallery.rs"]
mod gallery;
#[path = "win_pill/shots.rs"]
mod shots;
