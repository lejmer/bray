mod apply;
mod ends;
mod flags;
mod plan;
#[cfg(test)]
mod tests;

pub use apply::elaborate_cleanup;
pub use plan::{
    MirCleanupPlan, MirCleanupScalars, MirDropFlag, MirDropFlagStep, MirElementEnds, MirEndAction, MirExitCleanup,
    MirMatchedEnds, MirValueEnd,
};
