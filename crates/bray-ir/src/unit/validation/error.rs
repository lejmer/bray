use std::fmt;

use bray_diagnostics::DiagnosticMirValidationRule;
use bray_runtime_interface::RuntimeAbiRole;

use crate::{MirBlockId, MirFrameStateId, MirOperationId, MirStorageId, MirValueId};

/// Exact structural rule that a MIR unit broke, with the place it broke it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirValidationError {
    rule: DiagnosticMirValidationRule,
    site: MirValidationSite,
    subject: Option<MirValidationSubject>,
}

const _: () = assert!(size_of::<MirValidationError>() <= 32);

impl MirValidationError {
    /// Returns the broken rule.
    pub const fn rule(self) -> DiagnosticMirValidationRule {
        self.rule
    }

    /// Returns the unit part whose check found the violation.
    pub const fn site(self) -> MirValidationSite {
        self.site
    }

    /// Returns the referenced entity that the violation concerns, when it differs from the site.
    pub const fn subject(self) -> Option<MirValidationSubject> {
        self.subject
    }

    pub(super) fn about(self, subject: impl Into<MirValidationSubject>) -> Self {
        Self { subject: Some(subject.into()), ..self }
    }

    pub(super) fn about_operand(self, position: usize) -> Self {
        let position = u32::try_from(position).expect("operand positions fit their compact representation");

        self.about(MirValidationSubject::Operand(position))
    }

    pub(super) fn about_case(self, position: usize) -> Self {
        let position = u32::try_from(position).expect("switch case positions fit their compact representation");

        self.about(MirValidationSubject::Case(position))
    }
}

impl fmt::Display for MirValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} at {}", self.rule.as_str(), self.site)?;

        if let Some(subject) = self.subject {
            write!(formatter, ", concerning {subject}")?;
        }

        Ok(())
    }
}

/// Unit part whose check found a validation failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirValidationSite {
    /// Unit-wide structure, such as its kind, entry, or frame descriptor.
    Unit,
    /// Block structure other than its operations and terminator.
    Block(MirBlockId),
    /// Terminator of a block.
    Terminator(MirBlockId),
    /// One operation.
    Operation(MirOperationId),
    /// Definition of a value.
    Value(MirValueId),
    /// Declaration of a storage.
    Storage(MirStorageId),
    /// One frame state of the frame descriptor.
    FrameState(MirFrameStateId),
}

impl MirValidationSite {
    pub(super) const fn error(self, rule: DiagnosticMirValidationRule) -> MirValidationError {
        MirValidationError { rule, site: self, subject: None }
    }
}

impl fmt::Display for MirValidationSite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => formatter.write_str("the unit"),
            Self::Block(block) => write!(formatter, "block {}", block.slot()),
            Self::Terminator(block) => write!(formatter, "the terminator of block {}", block.slot()),
            Self::Operation(operation) => write!(formatter, "operation {}", operation.slot()),
            Self::Value(value) => write!(formatter, "value {}", value.slot()),
            Self::Storage(storage) => write!(formatter, "storage {}", storage.slot()),
            Self::FrameState(state) => write!(formatter, "frame state {}", state.raw()),
        }
    }
}

/// Entity that a validation failure concerns, referenced from its site.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirValidationSubject {
    /// Referenced block.
    Block(MirBlockId),
    /// Referenced value.
    Value(MirValueId),
    /// Referenced storage.
    Storage(MirStorageId),
    /// Referenced operation.
    Operation(MirOperationId),
    /// Referenced frame state.
    FrameState(MirFrameStateId),
    /// Executable host entry slot.
    HostEntry(u32),
    /// Zero-based position among the operands or edge arguments of the site.
    Operand(u32),
    /// Zero-based position among the cases of a switch.
    Case(u32),
    /// Role of the runtime reference that the site uses.
    Role(RuntimeAbiRole),
}

impl fmt::Display for MirValidationSubject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block(block) => write!(formatter, "block {}", block.slot()),
            Self::Value(value) => write!(formatter, "value {}", value.slot()),
            Self::Storage(storage) => write!(formatter, "storage {}", storage.slot()),
            Self::Operation(operation) => write!(formatter, "operation {}", operation.slot()),
            Self::FrameState(state) => write!(formatter, "frame state {}", state.raw()),
            Self::HostEntry(entry) => write!(formatter, "host entry {entry}"),
            Self::Operand(position) => write!(formatter, "operand {position}"),
            Self::Case(position) => write!(formatter, "case {position}"),
            Self::Role(role) => write!(formatter, "runtime role {}", role.as_str()),
        }
    }
}

impl From<MirBlockId> for MirValidationSubject {
    fn from(block: MirBlockId) -> Self {
        Self::Block(block)
    }
}

impl From<MirValueId> for MirValidationSubject {
    fn from(value: MirValueId) -> Self {
        Self::Value(value)
    }
}

impl From<MirStorageId> for MirValidationSubject {
    fn from(storage: MirStorageId) -> Self {
        Self::Storage(storage)
    }
}

impl From<MirOperationId> for MirValidationSubject {
    fn from(operation: MirOperationId) -> Self {
        Self::Operation(operation)
    }
}

impl From<MirFrameStateId> for MirValidationSubject {
    fn from(state: MirFrameStateId) -> Self {
        Self::FrameState(state)
    }
}

impl From<RuntimeAbiRole> for MirValidationSubject {
    fn from(role: RuntimeAbiRole) -> Self {
        Self::Role(role)
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticMirValidationRule;

    use super::MirValidationSite;
    use crate::{MirBlockId, MirUnitId};

    #[test]
    fn display_names_the_rule_site_subject_and_description() {
        let unit = MirUnitId::new(4);

        let error = MirValidationSite::Terminator(MirBlockId::from_slot(unit, 3))
            .error(DiagnosticMirValidationRule::EdgeArgumentType)
            .about(MirBlockId::from_slot(unit, 7));

        assert_eq!(
            error.to_string(),
            "edge_argument_type at the terminator of block 3, concerning block 7"
        );

        let error = MirValidationSite::Unit.error(DiagnosticMirValidationRule::CleanupContinuationEmpty);

        assert_eq!(error.to_string(), "cleanup_continuation_empty at the unit");
    }
}
