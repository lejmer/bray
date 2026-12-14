mod apply;
mod checks;
mod ends;
mod flags;
mod merge;
mod plan;
mod prune;
#[cfg(test)]
mod tests;

pub use apply::{MakeEndCalls, ReachOwnedTarget, elaborate_cleanup};
pub use checks::predicate_borrows;
pub use plan::{
    MirCleanupPlan, MirCleanupScalars, MirDropFlag, MirDropFlagStep, MirElementEnds, MirEndAction, MirExitCleanup,
    MirMatchedEnds, MirValueEnd,
};
pub use prune::{MirCleanupReport, MirCleanupReports, possible_routes, prune_cleanup};
