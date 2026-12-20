//! The map and tag editor share a single staged save job.
use super::*;
use mca_selector::operations::Phase;

impl Studio {
    pub(super) fn can_cancel_save(&self) -> bool {
        self.writing
            .as_ref()
            .is_some_and(|p| p.phase().cancellable())
    }

    pub(super) fn save_status(&self) -> Option<String> {
        Some(match self.writing.as_ref()?.phase() {
            Phase::Waiting | Phase::Preparing => tr("Preparing copy…").into(),
            Phase::Writing { layer, done, total } if done < total => {
                let label = if layer == "script" {
                    tr("Script")
                } else {
                    layer
                };
                format!(
                    "{}   ·   {}   ·   {} / {}",
                    tr("Saving"),
                    label,
                    formatted(done as u64),
                    formatted(total as u64)
                )
            }
            Phase::Writing { .. } => tr("Finishing files…").into(),
            Phase::Cancelling => tr("Cancelling…").into(),
            Phase::Publishing | Phase::Finished => tr("Finishing save…").into(),
        })
    }
}
