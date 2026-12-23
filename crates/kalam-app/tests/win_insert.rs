//! The decision tables are pure, so they are also tested where the rest of the crate does not compile.
#[cfg(not(windows))]
#[path = "../src/insert/rules.rs"]
#[allow(dead_code)]
mod rules;
