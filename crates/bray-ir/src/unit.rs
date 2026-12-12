mod builder;
mod elaboration;
mod error;
mod kind;
pub(crate) mod local_id_remap;
mod model;
pub(crate) mod reconstruction;
mod splice;
mod substitution;
mod validation;

pub use builder::MirUnitBuilder;
pub use elaboration::{MirCleanupPlan, MirEndAction, MirExitCleanup, MirValueEnd, elaborate_cleanup};
pub use error::MirCapacityError;
pub use kind::MirUnitKind;
pub use model::{
    MirExecutableTemplateId, MirGeneratedLifecycleKey, MirGeneratedLifecycleRole, MirImportedExecutableKey, MirUnit,
    MirUnitKey,
};
pub use reconstruction::{MirReconstructionMappings, reachable_blocks, reconstruct_reachable, reconstruct_with_edits};
pub use splice::{MirInlineParameters, append_cleanup_continuation, inline_call};
pub use validation::{MirValidationError, MirValidationSite, MirValidationSubject};
