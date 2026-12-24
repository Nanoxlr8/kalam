//! Kalam for Windows. Each worker lives in its own module and thread, and reports by calling the closure it was given.
//! Workers never block the caller and never call each other.
#![cfg(windows)]
pub mod capture;
pub mod context;
pub mod input;
pub mod insert;
pub mod os;
pub mod pill;
#[cfg(feature = "rig")]
mod rig;
pub mod shell;
pub mod tray;
pub mod window;
