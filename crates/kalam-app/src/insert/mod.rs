//! Puts text into the control the user was in: clipboard transaction, direct edit messages, typed characters. One at a time.
use kalam_core::settings::InsertMethod;
use kalam_core::{Field, InsertOutcome, JobId, Target};

#[derive(Clone, Debug)]
pub struct InsertRequest {
    pub id: JobId,
    pub text: String,
    pub target: Target,
    pub field: Field,
    pub method: InsertMethod,
    /// Paste into whatever is focused now instead of returning to `target` ("Insert here", "paste last").
    pub at_current_focus: bool,
}

#[derive(Clone, Debug)]
pub struct InsertDone {
    pub id: JobId,
    pub outcome: InsertOutcome,
    pub ms: f32,
}
