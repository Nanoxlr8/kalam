//! What is the user standing on? Win32 facts at once, UI Automation on a thread that may be abandoned if an app hangs it.
use kalam_core::{Field, JobId, Target};

#[derive(Clone, Debug)]
pub struct ContextReady {
    pub id: JobId,
    pub target: Target,
    pub field: Field,
}
