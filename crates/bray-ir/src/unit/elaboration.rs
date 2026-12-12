mod apply;
mod ends;
mod flags;
mod merge;
mod plan;
mod prune;
#[cfg(test)]
mod tests;

pub use apply::{ReachOwnedTarget, elaborate_cleanup};
pub use plan::{
    MirCleanupPlan, MirCleanupScalars, MirDropFlag, MirDropFlagStep, MirElementEnds, MirEndAction, MirExitCleanup,
    MirMatchedEnds, MirValueEnd,
};
pub use prune::{MirCleanupReport, MirCleanupReports, prune_cleanup};
