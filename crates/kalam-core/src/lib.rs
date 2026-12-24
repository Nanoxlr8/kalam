//! Kalam core: pure logic. Nothing here touches the network or a Windows API, so all of it is tested on any OS.
pub mod audio;
pub mod data;
pub mod orchestrator;
pub mod settings;
pub mod text;
pub mod types;

pub use settings::Settings;
pub use types::*;
