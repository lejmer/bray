mod reference;
mod requirement;
mod stored;
mod subject;
mod template;

pub use reference::{DependencyBorrowRelation, DependencyReferenceKind, DependencyReferenceProvenance};
pub use requirement::{
    DependencyCallInput, DependencyCallOutput, DependencyGuard, DependencyRequirement, DependencyRequirementKind,
    GuardedDependencyRequirement, LifecycleObligationKind, ReportRequirement,
};
pub use stored::{DependencyStoredValue, DependencyStoredValuePath};
pub use subject::{DependencyProjection, DependencySubject, DependencySubjectRoot};
pub use template::DependencyContractTemplateData;
